mod hcs;
mod seed;
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Parser)]
#[command(
    name = "open-vm-lite",
    version,
    about = "Open VM Lite — standalone Linux coding sandbox (Hyper-V, no WSL or Docker)"
)]
struct Cli {
    #[arg(long, global = true, env = "OPEN_VM_LITE_HOME")]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    Doctor,
    /// Check native ComputeCore.dll exports without creating a VM.
    HcsCheck,
    /// Experimental ephemeral HCS VM; does not require the Hyper-V module.
    HcsProbe {
        #[arg(long, default_value_t = 256)]
        memory: u32,
        #[arg(long)]
        image: Option<PathBuf>,
        #[arg(long)]
        start: bool,
        #[arg(long)]
        schema_only: bool,
    },
    /// Import a prepared Debian cloud VHDX (original is never modified).
    Init {
        #[arg(long)]
        /// Defaults to debian12.vhdx next to the executable.
        image: Option<PathBuf>,
        #[arg(long, default_value_t = 512)]
        memory: u32,
        #[arg(long)]
        internet: bool,
    },
    Start,
    Stop,
    Stats,
    Shell,
    Exec {
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    Code,
    Forward {
        #[arg(value_parser = clap::value_parser!(u16).range(1..))]
        host: u16,
        #[arg(value_parser = clap::value_parser!(u16).range(1..))]
        guest: u16,
    },
    /// Export an existing host directory using a dedicated, restricted Windows account.
    Mount {
        source: PathBuf,
        target: String,
        #[arg(long)]
        account: String,
        #[arg(long)]
        readonly: bool,
    },
    Unmount {
        target: String,
    },
}
#[derive(Serialize, Deserialize)]
struct State {
    name: String,
    memory: u32,
    mounts: Vec<Mount>,
}
#[derive(Serialize, Deserialize)]
struct Mount {
    target: String,
    share: String,
}
const GUEST: &str = "192.168.230.2";
const HOST: &str = "192.168.230.1";
const NAME: &str = "OpenVMLite";
fn host(action: &str, vars: &[(&str, &str)]) -> Result<String> {
    if !cfg!(windows) {
        bail!("Hyper-V operations require Windows; this build is for CLI/unit testing only");
    }
    let encoded = STANDARD.encode(
        include_str!("host.ps1")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
        .env("CS_ACTION", action)
        .env("CS_NAME", NAME)
        .envs(vars.iter().copied())
        .output()
        .context("launch Windows PowerShell")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
fn state(home: &Path) -> Result<State> {
    Ok(serde_json::from_slice(
        &fs::read(home.join("state.json")).context("run open-vm-lite init first")?,
    )?)
}
fn save(home: &Path, s: &State) -> Result<()> {
    // Preserve a readable prior state if writing the temporary file fails.
    let temp = home.join("state.tmp");
    fs::write(&temp, serde_json::to_vec_pretty(s)?)?;
    fs::rename(temp, home.join("state.json"))?;
    Ok(())
}
fn checked(cmd: &mut Command) -> Result<()> {
    let status = cmd.status().context("launch external command")?;
    if !status.success() {
        bail!("command failed: {status}");
    }
    Ok(())
}
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
fn ssh(home: &Path) -> Command {
    let mut c = Command::new("ssh");
    c.arg("-i")
        .arg(home.join("id_ed25519"))
        .arg("-o")
        .arg(format!(
            "UserKnownHostsFile={}",
            home.join("known_hosts").display()
        ))
        .args([
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "IdentitiesOnly=yes",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=5",
            "-o",
            "ForwardAgent=no",
        ]);
    c
}
fn remote(home: &Path, command: &str) -> Result<()> {
    checked(ssh(home).arg(format!("developer@{GUEST}")).arg(command))
}
fn ready(home: &Path) -> Result<()> {
    host("start", &[])?;
    // Initial provisioning may install staged Debian packages on slow hosts.
    let until = Instant::now() + Duration::from_secs(720);
    loop {
        if ssh(home)
            .arg(format!("developer@{GUEST}"))
            .arg("test -f /var/lib/cloud/instance/boot-finished")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success()
        {
            return Ok(());
        }
        if Instant::now() >= until {
            bail!("SSH/cloud-init not ready; check VM console and pinned host key");
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}
fn keygen(path: &Path) -> Result<()> {
    checked(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(path),
    )
}
fn pubkey(path: &Path) -> Result<String> {
    let p = fs::read_to_string(path)?;
    let mut parts = p.split_whitespace();
    let ty = parts.next().context("missing key type")?;
    let key = parts.next().context("missing key data")?;
    if ty != "ssh-ed25519"
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
    {
        bail!("invalid SSH public key");
    }
    Ok(format!("{ty} {key}"))
}
fn init(home: &Path, image: &Path, memory: u32, internet: bool) -> Result<()> {
    if !cfg!(windows) {
        bail!("init requires Windows");
    }
    if !(256..=2048).contains(&memory) {
        bail!("memory must be 256–2048 MiB");
    }
    if home.exists() && fs::read_dir(home)?.next().is_some() {
        bail!("state directory is not empty; refusing to overwrite");
    }
    if image
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        != Some("vhdx".into())
    {
        bail!("provide a prepared Debian Gen2 VHDX");
    }
    if !image.is_file() {
        bail!("Debian VHDX not found: {}", image.display());
    }
    // Fail before generating keys, touching state or copying the guest disk.
    host(
        "preflight",
        &[
            ("CS_MEMORY", &memory.to_string()),
            ("CS_INTERNET", if internet { "1" } else { "0" }),
        ],
    )?;
    fs::create_dir_all(home)?;
    let home = fs::canonicalize(home)?;
    let home = PathBuf::from(home.to_string_lossy().trim_start_matches(r"\\?\"));
    // Restrict access to the current account and SYSTEM before generating keys.
    let who = Command::new("whoami.exe").output()?;
    if !who.status.success() {
        bail!("cannot determine current Windows account");
    }
    let user = String::from_utf8_lossy(&who.stdout).trim().to_owned();
    checked(Command::new("icacls.exe").arg(&home).args([
        "/inheritance:r",
        "/grant:r",
        &format!("{user}:(OI)(CI)F"),
        "*S-1-5-18:(OI)(CI)F",
    ]))?;
    keygen(&home.join("id_ed25519"))?;
    keygen(&home.join("host_ed25519"))?;
    let client = pubkey(&home.join("id_ed25519.pub"))?;
    let server = pubkey(&home.join("host_ed25519.pub"))?;
    fs::write(home.join("known_hosts"), format!("{GUEST} {server}\n"))?;
    let private = fs::read_to_string(home.join("host_ed25519"))?;
    let user_data = format!("#cloud-config\nusers:\n  - name: developer\n    shell: /bin/bash\n    sudo: ['ALL=(ALL) NOPASSWD:ALL']\n    lock_passwd: true\n    ssh_authorized_keys: ['{client}']\nssh_pwauth: false\ndisable_root: true\nssh_deletekeys: true\nssh_keys:\n  ed25519_private: |\n{}\n  ed25519_public: '{server}'\nwrite_files:\n  - path: /etc/ssh/sshd_config.d/00-sandbox.conf\n    content: |\n      PasswordAuthentication no\n      PermitRootLogin no\n      AllowAgentForwarding no\n      X11Forwarding no\nruncmd:\n  - [mkdir, -p, /workspace]\n  - [chown, 'developer:developer', /workspace]\n  - [systemctl, restart, ssh]\n", private.lines().map(|l| format!("    {l}\n")).collect::<String>());
    let net = format!("version: 2\nethernets:\n  sandbox:\n    match:\n      macaddress: '00:15:5d:7a:23:02'\n    dhcp4: false\n    dhcp6: false\n    addresses: ['{GUEST}/24']\n{}", if internet { "    routes:\n      - to: default\n        via: 192.168.230.1\n    nameservers:\n      addresses: [1.1.1.1, 9.9.9.9]\n" } else { "" });
    let disk = home.join("linux.vhdx");
    let seedfile = home.join("seed.iso");
    fs::copy(image, &disk)?;
    fs::write(
        &seedfile,
        seed::build(
            &user_data,
            "instance-id: codesandbox-01\nlocal-hostname: codesandbox\n",
            &net,
        )?,
    )?;
    fs::remove_file(home.join("host_ed25519"))?;
    save(
        &home,
        &State {
            name: NAME.into(),
            memory,
            mounts: vec![],
        },
    )?;
    host(
        "create",
        &[
            ("CS_MEMORY", &memory.to_string()),
            ("CS_DISK", disk.to_str().context("disk path")?),
            ("CS_ROOT", home.to_str().context("home path")?),
            ("CS_SEED", seedfile.to_str().context("seed path")?),
            ("CS_MAC", "00155D7A2302"),
            ("CS_INTERNET", if internet { "1" } else { "0" }),
        ],
    )?;
    println!("Created VM. Run open-vm-lite start, then open-vm-lite shell.");
    Ok(())
}
fn validate_target(target: &str) -> Result<()> {
    // Only explicit descendants of /workspace or /mnt; never system paths.
    if !(target == "/workspace" || target.starts_with("/workspace/") || target.starts_with("/mnt/"))
        || target.split('/').skip(1).any(|s| {
            s.is_empty()
                || s == "."
                || s == ".."
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
    {
        bail!("mount target must be /workspace or a safe descendant of /workspace or /mnt");
    }
    Ok(())
}
fn mount(home: &Path, source: PathBuf, target: String, account: String, ro: bool) -> Result<()> {
    validate_target(&target)?;
    if account.is_empty() || account.contains(['\n', '\r', ',']) {
        bail!("invalid SMB account");
    }
    let mut s = state(home)?;
    if s.mounts.iter().any(|m| m.target == target) {
        bail!("target already mounted");
    }
    let source = fs::canonicalize(source)?;
    let source = PathBuf::from(source.to_string_lossy().trim_start_matches(r"\\?\"));
    if !source.is_dir() || source.parent().is_none() {
        bail!("mount an explicit directory, not a drive root");
    }
    ready(home)?;
    let share = format!(
        "{NAME}-{}",
        s.mounts
            .iter()
            .filter_map(|m| m.share.rsplit('-').next()?.parse::<u32>().ok())
            .max()
            .unwrap_or(0)
            + 1
    );
    host(
        "share",
        &[
            ("CS_SHARE", &share),
            ("CS_ACCOUNT", &account),
            ("CS_SOURCE", source.to_str().context("source path")?),
            ("CS_RO", if ro { "1" } else { "0" }),
        ],
    )?;
    // Password entered directly at the guest CIFS prompt, never stored by host CLI.
    let (domain, username) = account.split_once('\\').unwrap_or(("", &account));
    let options = format!(
        "vers=3.1.1,seal,uid=1000,gid=1000,nosuid,nodev,{},username={},domain={}",
        if ro { "ro" } else { "rw" },
        username,
        domain
    );
    if options.contains(['\n', '\r']) || account.contains(',') {
        bail!("invalid SMB account");
    }
    let command = format!(
        "sudo mkdir -p -- {} && ! mountpoint -q -- {} && sudo mount -t cifs {} {} -o {}",
        quote(&target),
        quote(&target),
        quote(&format!("//{HOST}/{share}")),
        quote(&target),
        quote(&options)
    );
    let result = checked(
        ssh(home)
            .arg("-tt")
            .arg(format!("developer@{GUEST}"))
            .arg(command),
    );
    if let Err(e) = result {
        let _ = host("unshare", &[("CS_SHARE", &share)]);
        return Err(e);
    }
    s.mounts.push(Mount { target, share });
    save(home, &s)
}
fn code(home: &Path) -> Result<()> {
    ready(home)?;
    // Dedicated SSH config: do not overwrite the user's existing configuration.
    let config = home.join("ssh_config");
    fs::write(&config, format!("Host open-vm-lite\n    HostName {GUEST}\n    User developer\n    IdentityFile \"{}\"\n    UserKnownHostsFile \"{}\"\n    StrictHostKeyChecking yes\n    IdentitiesOnly yes\n    ForwardAgent no\n", home.join("id_ed25519").display(), home.join("known_hosts").display()))?;
    println!(
        "VS Code Remote SSH: set remote.SSH.configFile to {}",
        config.display()
    );
    println!("Then connect to open-vm-lite and open /workspace.");
    // VS Code uses its configured SSH config; avoid changing global settings.
    Ok(())
}
fn main() -> Result<()> {
    let cli = Cli::parse();
    let home = cli
        .home
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("OpenVMLite")))
        .unwrap_or_else(|| PathBuf::from(".open-vm-lite"));
    match cli.command {
        Action::Doctor => println!("{}", host("doctor", &[])?),
        Action::HcsCheck => println!("{}", serde_json::to_string_pretty(&hcs::check()?)?),
        Action::HcsProbe {
            memory,
            image,
            start,
            schema_only,
        } => hcs::probe(memory, image.as_deref(), start, schema_only)?,
        Action::Init {
            image,
            memory,
            internet,
        } => {
            let image = match image {
                Some(path) => path,
                None => std::env::current_exe()?
                    .parent()
                    .context("missing executable directory")?
                    .join("debian12.vhdx"),
            };
            init(&home, &image, memory, internet)?;
        }
        Action::Start => {
            state(&home)?;
            ready(&home)?;
            println!("Ready. CIFS mounts are session-only; reattach after reboot if needed.");
        }
        Action::Stop => {
            state(&home)?;
            println!("{}", host("stop", &[])?);
        }
        Action::Stats => {
            state(&home)?;
            println!("{}", host("status", &[])?);
        }
        Action::Shell => {
            ready(&home)?;
            checked(
                ssh(&home)
                    .arg("-t")
                    .arg(format!("developer@{GUEST}"))
                    .arg("cd /workspace && exec bash -l"),
            )?;
        }
        Action::Exec { args } => {
            ready(&home)?;
            remote(
                &home,
                &format!(
                    "cd /workspace && exec {}",
                    args.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
                ),
            )?;
        }
        Action::Code => code(&home)?,
        Action::Forward { host: port, guest } => {
            ready(&home)?;
            checked(ssh(&home).args([
                "-N",
                "-o",
                "ExitOnForwardFailure=yes",
                "-L",
                &format!("127.0.0.1:{port}:127.0.0.1:{guest}"),
                &format!("developer@{GUEST}"),
            ]))?;
        }
        Action::Mount {
            source,
            target,
            account,
            readonly,
        } => mount(&home, source, target, account, readonly)?,
        Action::Unmount { target } => {
            let mut s = state(&home)?;
            let i = s
                .mounts
                .iter()
                .position(|m| m.target == target)
                .context("unknown mount")?;
            ready(&home)?;
            remote(
                &home,
                &format!(
                    "if mountpoint -q -- {}; then sudo umount -- {}; fi",
                    quote(&target),
                    quote(&target)
                ),
            )?;
            host("unshare", &[("CS_SHARE", &s.mounts[i].share)])?;
            s.mounts.remove(i);
            save(&home, &s)?;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn targets() {
        for p in ["/workspace", "/workspace/src", "/mnt/data"] {
            assert!(validate_target(p).is_ok());
        }
        for p in [
            "/etc",
            "/workspace/../etc",
            "/workspace//x",
            "/mnt",
            "/workspace/a;id",
            "/workspace/",
        ] {
            assert!(validate_target(p).is_err());
        }
    }
    #[test]
    fn shell_escape() {
        assert_eq!(quote("a'b"), "'a'\\''b'");
    }
    #[test]
    fn cli_parse() {
        assert!(Cli::try_parse_from(["open-vm-lite", "exec", "python", "--version"]).is_ok());
    }
}
