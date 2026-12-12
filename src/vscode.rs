//! Remote Explorer integration through the standard OpenSSH configuration.
//! No VS Code extension, service, or modification of settings.json.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const BEGIN: &str = "# BEGIN OPEN VM LITE ";
const END: &str = "# END OPEN VM LITE ";
const BOM: &str = "\u{feff}";

pub fn validate_alias(alias: &str) -> Result<()> {
    if alias.is_empty()
        || alias.len() > 63
        || !alias.as_bytes()[0].is_ascii_alphanumeric()
        || !alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        bail!("SSH alias must be 1–63 ASCII letters, digits, dots, underscores or hyphens; start with a letter/digit");
    }
    Ok(())
}

fn validate_owner(owner: &str) -> Result<()> {
    let id = owner.strip_prefix("OpenVMLite-").unwrap_or("");
    if !crate::hcs::network::valid_guid(id) {
        bail!("Invalid Open VM Lite owner ID");
    }
    Ok(())
}

pub fn default_config() -> Result<PathBuf> {
    let profile =
        std::env::var_os("USERPROFILE").context("USERPROFILE not set; use code --config <path>")?;
    Ok(PathBuf::from(profile).join(".ssh").join("config"))
}

fn ssh_path(path: &Path) -> Result<String> {
    let p = path
        .to_str()
        .context("SSH path is not Unicode")?
        .replace('\\', "/");
    // OpenSSH expands % tokens and environment variables in these directives.
    if !path.is_absolute()
        || p.starts_with("//")
        || p.contains(['"', '%', '$'])
        || p.chars().any(char::is_control)
    {
        bail!("Unsupported SSH key/config path: {}", path.display());
    }
    Ok(format!("\"{p}\""))
}

fn host_entry(home: &Path, alias: &str, eol: &str, guest: &str) -> Result<String> {
    validate_alias(alias)?;
    let identity = ssh_path(&home.join("id_ed25519"))?;
    let known = ssh_path(&home.join("known_hosts"))?;
    let guest: std::net::Ipv4Addr = guest.parse().context("Invalid guest IP")?;
    Ok([
        format!("Host {alias}"),
        format!("    HostName {guest}"),
        "    Port 22".into(),
        "    User developer".into(),
        format!("    IdentityFile {identity}"),
        format!("    UserKnownHostsFile {known}"),
        // The pinned per-sandbox host key is authoritative, not global keys.
        format!(
            "    GlobalKnownHostsFile {}",
            if cfg!(windows) { "NUL" } else { "/dev/null" }
        ),
        format!("    HostKeyAlias {guest}"),
        "    StrictHostKeyChecking yes".into(),
        "    IdentitiesOnly yes".into(),
        "    BatchMode yes".into(),
        "    PasswordAuthentication no".into(),
        "    ForwardAgent no".into(),
        "    ForwardX11 no".into(),
        "    ProxyCommand none".into(),
        "    ProxyJump none".into(),
        "    CanonicalizeHostname no".into(),
        "    UpdateHostKeys no".into(),
        String::new(),
    ]
    .join(eol))
}

#[derive(Debug)]
struct Block<'a> {
    alias: &'a str,
    owner: &'a str,
    start: usize,
    end: usize,
}

fn marker_parts(s: &str) -> Result<(&str, &str)> {
    let (alias, owner) = s
        .split_once(' ')
        .context("Malformed Open VM Lite SSH config marker")?;
    validate_alias(alias)?;
    validate_owner(owner)?;
    Ok((alias, owner))
}

fn blocks(config: &str) -> Result<Vec<Block<'_>>> {
    let mut result: Vec<Block<'_>> = Vec::new();
    let mut pending = None;
    let mut offset = if config.starts_with(BOM) {
        BOM.len()
    } else {
        0
    };
    for line in config[offset..].split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some(m) = trimmed.strip_prefix(BEGIN) {
            if pending.is_some() {
                bail!("Nested Open VM Lite SSH config markers");
            }
            let (alias, owner) = marker_parts(m)?;
            pending = Some((alias, owner, offset));
        } else if let Some(m) = trimmed.strip_prefix(END) {
            let (alias, owner) = marker_parts(m)?;
            let (expected_alias, expected_owner, start) = pending
                .take()
                .context("Orphan Open VM Lite SSH end marker")?;
            if alias != expected_alias || owner != expected_owner {
                bail!("Mismatched Open VM Lite SSH config markers");
            }
            if result.iter().any(|b| b.alias.eq_ignore_ascii_case(alias)) {
                bail!("Duplicate managed SSH alias: {alias}");
            }
            result.push(Block {
                alias,
                owner,
                start,
                end: offset + line.len(),
            });
        }
        offset += line.len();
    }
    if pending.is_some() {
        bail!("Unterminated Open VM Lite SSH config block");
    }
    Ok(result)
}

fn exact_host_alias(config: &str, alias: &str) -> bool {
    config.trim_start_matches(BOM).lines().any(|line| {
        // OpenSSH permits both Host foo and Host=foo.
        let line = line.split('#').next().unwrap_or("").trim();
        let mut tokens = line
            .split(|c: char| c.is_whitespace() || c == '=')
            .filter(|s| !s.is_empty());
        tokens
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("host"))
            && tokens.any(|s| s.trim_matches(['"', '\'']).eq_ignore_ascii_case(alias))
    })
}

/// Prefer an already-owned registration. Automatic aliases never take over
/// another sandbox's block or an exact unmanaged Host entry.
fn choose_alias(
    config: &str,
    owner: &str,
    requested: Option<&str>,
    remove: bool,
) -> Result<String> {
    validate_owner(owner)?;
    if let Some(alias) = requested {
        validate_alias(alias)?;
        return Ok(alias.to_owned());
    }
    let entries = blocks(config)?;
    let mut owned: Vec<_> = entries
        .iter()
        .filter(|b| b.owner == owner)
        .map(|b| b.alias)
        .collect();
    owned.sort_unstable();
    if remove && owned.len() > 1 {
        bail!("Multiple SSH aliases belong to this sandbox; specify --alias to unregister");
    }
    if let Some(alias) = owned
        .iter()
        .find(|alias| alias.eq_ignore_ascii_case("open-vm-lite"))
        .or_else(|| owned.first())
    {
        return Ok((*alias).to_owned());
    }
    let id = owner.strip_prefix("OpenVMLite-").context("Invalid owner")?;
    let mut candidates = vec![
        "open-vm-lite".to_owned(),
        format!("open-vm-lite-{}", &id[..8]),
        format!("open-vm-lite-{id}"),
    ];
    candidates.extend((2..=99).map(|i| format!("open-vm-lite-{id}-{i}")));
    for alias in candidates {
        if !entries.iter().any(|b| b.alias.eq_ignore_ascii_case(&alias))
            && !exact_host_alias(config, &alias)
        {
            return Ok(alias);
        }
    }
    bail!("No available automatic SSH alias; specify --alias")
}

pub fn resolve_alias(
    path: &Path,
    owner: &str,
    requested: Option<&str>,
    remove: bool,
) -> Result<String> {
    choose_alias(
        &read_config(path)?.unwrap_or_default(),
        owner,
        requested,
        remove,
    )
}

fn managed_block(home: &Path, alias: &str, owner: &str, eol: &str, guest: &str) -> Result<String> {
    validate_owner(owner)?;
    // Reset the host scope before the original config. Original leading
    // global options still apply to all hosts; specific settings above win.
    Ok(format!(
        "{BEGIN}{alias} {owner}{eol}{}Host *{eol}{END}{alias} {owner}{eol}",
        host_entry(home, alias, eol, guest)?
    ))
}

fn edit_config(
    config: &str,
    home: &Path,
    alias: &str,
    owner: &str,
    remove: bool,
    guest: &str,
) -> Result<String> {
    validate_alias(alias)?;
    validate_owner(owner)?;
    let existing = blocks(config)?;
    let block = existing
        .iter()
        .find(|b| b.alias.eq_ignore_ascii_case(alias));
    if let Some(b) = block {
        if b.owner != owner {
            bail!("SSH alias {alias} belongs to another Open VM Lite sandbox; use --alias with a different name or unregister from its original --home");
        }
    }
    let mut remaining = config.to_owned();
    if let Some(b) = block {
        remaining.replace_range(b.start..b.end, "");
    }
    if remove {
        return Ok(remaining);
    }
    if exact_host_alias(&remaining, alias) {
        bail!("SSH alias {alias} already exists outside its managed block; choose a different --alias");
    }
    let eol = if block.map_or_else(
        || config.contains("\r\n") || (config.is_empty() && cfg!(windows)),
        |b| config[b.start..b.end].contains("\r\n"),
    ) {
        "\r\n"
    } else {
        "\n"
    };
    let insert_at = block.map_or_else(
        || {
            if remaining.starts_with(BOM) {
                BOM.len()
            } else {
                0
            }
        },
        |b| b.start,
    );
    remaining.insert_str(insert_at, &managed_block(home, alias, owner, eol, guest)?);
    Ok(remaining)
}

fn read_config(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_file() || meta.file_type().is_symlink() {
                bail!("SSH config must be a regular file: {}", path.display());
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    bail!(
                        "Refusing to replace SSH config reparse point: {}",
                        path.display()
                    );
                }
            }
            Ok(Some(fs::read_to_string(path).with_context(|| {
                format!("Read UTF-8 SSH config: {}", path.display())
            })?))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(windows)]
fn replace_existing(path: &Path, temp: &Path) -> Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn ReplaceFileW(
            replaced: *const u16,
            replacement: *const u16,
            backup: *const u16,
            flags: u32,
            exclude: *mut c_void,
            reserved: *mut c_void,
        ) -> i32;
    }
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>()
    };
    // ReplaceFileW preserves existing file ACLs; never ignore merge errors.
    let ok = unsafe {
        ReplaceFileW(
            wide(path).as_ptr(),
            wide(temp).as_ptr(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error())
            .context("Replace SSH config while preserving ACLs");
    }
    Ok(())
}
#[cfg(not(windows))]
fn replace_existing(path: &Path, temp: &Path) -> Result<()> {
    fs::set_permissions(temp, fs::metadata(path)?.permissions())?;
    fs::rename(temp, path)?;
    Ok(())
}

fn write_config(path: &Path, original: Option<&str>, updated: &str) -> Result<()> {
    let parent = path.parent().context("SSH config has no parent")?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temp_path = parent.join(format!(".ovml-{}-{nonce}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)?;
    let temp = TempFile(temp_path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(updated.as_bytes())?;
    file.sync_all()?;
    drop(file);
    if read_config(path)?.as_deref() != original {
        bail!("SSH config changed while editing; retry without concurrent edits");
    }
    if original.is_some() {
        replace_existing(path, &temp.0)?;
    } else {
        // Publish without overwriting a file created by another process.
        fs::hard_link(&temp.0, path).context("Create new SSH config without overwriting")?;
    }
    Ok(())
}

pub fn update(
    path: &Path,
    home: &Path,
    alias: &str,
    owner: &str,
    remove: bool,
    guest: &str,
) -> Result<bool> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .context("Use an absolute SSH config path")?;
    if !path.is_absolute() {
        bail!("Use an absolute SSH config path")
    }
    if remove && read_config(path)?.is_none() {
        return Ok(false);
    }
    fs::create_dir_all(parent)?;
    let lock_path = parent.join(".open-vm-lite-config.lock");
    let lock=OpenOptions::new().write(true).create_new(true).open(&lock_path)
        .context("SSH config is locked by another Open VM Lite edit; if no edit is running, inspect/remove .open-vm-lite-config.lock")?;
    drop(lock);
    let _lock = TempFile(lock_path);
    let original = read_config(path)?;
    let updated = edit_config(
        original.as_deref().unwrap_or(""),
        home,
        alias,
        owner,
        remove,
        guest,
    )?;
    if updated == original.as_deref().unwrap_or("") {
        return Ok(false);
    }
    write_config(path, original.as_deref(), &updated)?;
    Ok(true)
}

fn contains_include(config: &str) -> bool {
    config.trim_start_matches(BOM).lines().any(|line| {
        line.trim_start()
            .split(|c: char| c.is_whitespace() || c == '=')
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("include"))
    })
}

pub fn status(path: &Path, home: &Path, alias: &str, owner: &str, guest: &str) -> Result<Value> {
    validate_alias(alias)?;
    validate_owner(owner)?;
    let config = read_config(path)?.unwrap_or_default();
    let existing = blocks(&config)?;
    let block = existing
        .iter()
        .find(|b| b.alias.eq_ignore_ascii_case(alias));
    let owned = block.is_some_and(|b| b.owner == owner);
    let matches = if owned {
        edit_config(&config, home, alias, owner, false, guest).is_ok_and(|new| new == config)
    } else {
        false
    };
    Ok(
        json!({"config":path,"alias":alias,"registered":owned,"matches_expected":matches,
        "registered_owner":block.map(|b|b.owner),"unmanaged_alias_exists":block.is_none() && exact_host_alias(&config,alias),"includes_present":contains_include(&config)}),
    )
}

pub fn open(alias: &str) -> Result<()> {
    validate_alias(alias)?;
    let cli = if cfg!(windows) { "code.cmd" } else { "code" };
    let out = Command::new(cli)
        .arg("--list-extensions")
        .output()
        .context("VS Code CLI not found in PATH; open VS Code Remote Explorer manually")?;
    if !out.status.success() {
        bail!("VS Code extension check failed: {}", out.status)
    }
    if !String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|s| s.trim().eq_ignore_ascii_case("ms-vscode-remote.remote-ssh"))
    {
        bail!("Install the Microsoft Remote - SSH extension first: code --install-extension ms-vscode-remote.remote-ssh");
    }
    let status = Command::new(cli)
        .args([
            "--new-window",
            "--remote",
            &format!("ssh-remote+{alias}"),
            "/workspace",
        ])
        .status()?;
    if !status.success() {
        bail!("VS Code CLI exited with {status}")
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const OWNER: &str = "OpenVMLite-61f5e6f5-ef4b-4a31-b7c7-fa78d63e91f8";
    const OTHER: &str = "OpenVMLite-11111111-1111-4111-8111-111111111111";
    fn home() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\VM Files\sandbox")
        } else {
            PathBuf::from("/tmp/VM Files/sandbox")
        }
    }
    #[test]
    fn automatic_alias_preserves_foreign_config_and_reuses_owner() {
        let original = edit_config(
            "Host personal\n User me\n",
            &home(),
            "open-vm-lite",
            OWNER,
            false,
            "192.168.230.2",
        )
        .unwrap();
        let alias = choose_alias(&original, OTHER, None, false).unwrap();
        assert_ne!(alias, "open-vm-lite");
        let updated =
            edit_config(&original, &home(), &alias, OTHER, false, "172.29.100.2").unwrap();
        assert_eq!(choose_alias(&updated, OTHER, None, false).unwrap(), alias);
        assert_eq!(choose_alias(&updated, OTHER, None, true).unwrap(), alias);
        assert_eq!(
            choose_alias(&updated, OWNER, None, false).unwrap(),
            "open-vm-lite"
        );
        assert_eq!(
            edit_config(&updated, &home(), &alias, OTHER, true, "172.29.100.2").unwrap(),
            original
        );
        assert_ne!(
            choose_alias("Host open-vm-lite\n User someone\n", OWNER, None, false).unwrap(),
            "open-vm-lite"
        );
        assert_eq!(
            choose_alias(&original, OTHER, Some("manual-alias"), false).unwrap(),
            "manual-alias"
        );
        assert!(edit_config(
            &original,
            &home(),
            "open-vm-lite",
            OTHER,
            false,
            "172.29.100.2"
        )
        .is_err());
    }

    #[test]
    fn dynamic_host_and_key_alias() {
        let config =
            edit_config("", &home(), "open-vm-lite", OWNER, false, "172.29.100.2").unwrap();
        assert!(config.contains("HostName 172.29.100.2"));
        assert!(config.contains("HostKeyAlias 172.29.100.2"));
        assert!(!config.contains("192.168.230.2"));
    }

    #[test]
    fn roundtrip_and_idempotency() {
        for original in [
            "",
            "Host github.com\n    User git",
            "\u{feff}# user\r\nHost *\r\n    ServerAliveInterval 20\r\n",
            "User someone\nInclude extra.conf\n",
        ] {
            let updated = edit_config(
                original,
                &home(),
                "open-vm-lite",
                OWNER,
                false,
                "192.168.230.2",
            )
            .unwrap();
            assert!(updated.contains("Host open-vm-lite"));
            assert!(updated.contains("StrictHostKeyChecking yes"));
            assert_eq!(
                updated,
                edit_config(
                    &updated,
                    &home(),
                    "open-vm-lite",
                    OWNER,
                    false,
                    "192.168.230.2"
                )
                .unwrap()
            );
            assert_eq!(
                original,
                edit_config(
                    &updated,
                    &home(),
                    "open-vm-lite",
                    OWNER,
                    true,
                    "192.168.230.2"
                )
                .unwrap()
            );
        }
    }
    #[test]
    fn refuses_conflicts_and_corrupt_blocks() {
        assert!(edit_config(
            "Host=\"OPEN-VM-LITE\" other\n User someone\n",
            &home(),
            "open-vm-lite",
            OWNER,
            false,
            "192.168.230.2"
        )
        .is_err());
        let managed =
            edit_config("", &home(), "open-vm-lite", OWNER, false, "192.168.230.2").unwrap();
        assert!(edit_config(
            &managed,
            &home(),
            "open-vm-lite",
            OTHER,
            false,
            "192.168.230.2"
        )
        .is_err());
        assert!(edit_config(
            &managed,
            &home(),
            "open-vm-lite",
            OTHER,
            true,
            "192.168.230.2"
        )
        .is_err());
        assert!(edit_config(
            &managed.replace(END, "# removed "),
            &home(),
            "open-vm-lite",
            OWNER,
            false,
            "192.168.230.2"
        )
        .is_err());
        assert!(validate_alias("evil\nHost *").is_err());
        assert!(validate_alias("-oProxyCommand").is_err());
    }
    #[test]
    fn multiple_aliases_preserve_each_other() {
        let first = edit_config(
            "Host old\n User old\n",
            &home(),
            "one",
            OWNER,
            false,
            "192.168.230.2",
        )
        .unwrap();
        let both = edit_config(&first, &home(), "two", OTHER, false, "192.168.230.2").unwrap();
        assert_eq!(
            first,
            edit_config(&both, &home(), "two", OTHER, true, "192.168.230.2").unwrap()
        );
        assert_eq!(
            both,
            edit_config(&both, &home(), "one", OWNER, false, "192.168.230.2").unwrap()
        );
        assert_eq!(
            both,
            edit_config(&both, &home(), "two", OTHER, false, "192.168.230.2").unwrap()
        );
    }
    #[test]
    fn openssh_effective_config() {
        let path = std::env::temp_dir().join(format!(
            "ovml-ssh-g-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        let config = path.join("config");
        let original="User otheruser\nServerAliveInterval 20\nHost github.com\n    HostName github.com\n    Port 2222\nHost *\n    StrictHostKeyChecking no\n    ForwardAgent yes\n";
        let result = (|| -> Result<()> {
            fs::write(&config, original)?;
            let evaluate = |alias: &str| -> Result<String> {
                let out = Command::new("ssh")
                    .arg("-G")
                    .arg("-F")
                    .arg(&config)
                    .arg(alias)
                    .output()?;
                if !out.status.success() {
                    bail!("ssh -G: {}", String::from_utf8_lossy(&out.stderr));
                }
                Ok(String::from_utf8(out.stdout)?)
            };
            let before = match evaluate("github.com") {
                Ok(v) => v,
                Err(e)
                    if e.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == ErrorKind::NotFound) =>
                {
                    eprintln!("OpenSSH unavailable; skipping executable config evaluation");
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            update(
                &config,
                &home(),
                "open-vm-lite",
                OWNER,
                false,
                "192.168.230.2",
            )?;
            let managed = evaluate("open-vm-lite")?;
            for expected in [
                "hostname 192.168.230.2",
                "port 22",
                "user developer",
                "hostkeyalias 192.168.230.2",
                "identitiesonly yes",
                "forwardagent no",
                "batchmode yes",
                "passwordauthentication no",
            ] {
                assert!(
                    managed.lines().any(|line| line.trim() == expected),
                    "missing {expected}: {managed}"
                );
            }
            assert!(managed.lines().any(|line| matches!(
                line.trim(),
                "stricthostkeychecking yes" | "stricthostkeychecking true"
            )));
            assert!(managed.lines().any(|line| line.starts_with("identityfile ")
                && line.ends_with("VM Files/sandbox/id_ed25519")));
            assert_eq!(
                before,
                evaluate("github.com")?,
                "unrelated host effective config changed"
            );
            update(
                &config,
                &home(),
                "open-vm-lite",
                OWNER,
                true,
                "192.168.230.2",
            )?;
            assert_eq!(fs::read_to_string(&config)?, original);
            Ok(())
        })();
        fs::remove_dir_all(path).unwrap();
        result.unwrap();
    }
    #[test]
    fn filesystem_registration_status_and_removal() {
        let path = std::env::temp_dir().join(format!(
            "ovml-config-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        let config = path.join("config");
        let result = (|| -> Result<()> {
            assert!(!update(
                &config,
                &home(),
                "open-vm-lite",
                OWNER,
                true,
                "192.168.230.2"
            )?);
            assert!(update(
                &config,
                &home(),
                "open-vm-lite",
                OWNER,
                false,
                "192.168.230.2"
            )?);
            assert!(!update(
                &config,
                &home(),
                "open-vm-lite",
                OWNER,
                false,
                "192.168.230.2"
            )?);
            assert_eq!(
                status(&config, &home(), "open-vm-lite", OWNER, "192.168.230.2")?
                    ["matches_expected"],
                true
            );
            assert!(update(
                &config,
                &home(),
                "open-vm-lite",
                OWNER,
                true,
                "192.168.230.2"
            )?);
            assert_eq!(fs::read_to_string(&config)?, "");
            fs::write(&config, "Host other\n User git\n")?;
            assert!(update(
                &config,
                &home(),
                "open-vm-lite",
                OWNER,
                false,
                "192.168.230.2"
            )?);
            assert!(update(
                &config,
                &home(),
                "open-vm-lite",
                OWNER,
                true,
                "192.168.230.2"
            )?);
            assert_eq!(fs::read_to_string(&config)?, "Host other\n User git\n");
            Ok(())
        })();
        fs::remove_dir_all(path).unwrap();
        result.unwrap();
    }
}
