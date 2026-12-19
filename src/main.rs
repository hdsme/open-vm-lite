mod compose;
mod hcs;
mod host;
mod runtime;
mod seed;
mod vscode;
use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Parser)]
#[command(
    name = "open-vm-lite",
    version,
    about = "Open VM Lite — standalone Linux coding sandbox (native HCS, no WSL or Docker)"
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
    #[cfg(windows)]
    #[command(hide = true)]
    InternalHnsQuery,
    #[cfg(windows)]
    #[command(hide = true)]
    InternalHcnQuery,
    #[cfg(windows)]
    #[command(hide = true)]
    InternalNatQuery,
    /// Check native ComputeCore.dll exports without creating a VM.
    HcsCheck,
    /// Create-only compatibility tests using a disposable disk copy and a dummy seed.
    HcsDiagnose,
    /// Inspect only the HCN network and endpoint recorded in this sandbox.
    NetworkInfo,
    /// Read-only inventory of host HCN networks and standalone WinNAT instances.
    NetworkDoctor,
    /// Enable persistent outbound Internet for an existing networked sandbox.
    Internet {
        /// Experimental HNS-managed NAT; migrate an offline stopped VM.
        #[arg(long)]
        hns_nat: bool,
    },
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
        /// Observe COM1 boot output for up to N seconds (5–300; 0 disables).
        #[arg(long, default_value_t = 0)]
        boot_timeout: u32,
    },
    /// Import a prepared Debian cloud VHDX; automatically saves serial credentials to account.txt.
    Init {
        #[arg(long)]
        /// Defaults to debian12.vhdx next to the executable.
        image: Option<PathBuf>,
        /// Maximum guest RAM in MiB, demand-committed (256–2048).
        #[arg(long, default_value_t = 512)]
        memory: u32,
        /// Enable Internet NAT (default; retained for backward compatibility).
        #[arg(long, conflicts_with = "offline")]
        internet: bool,
        /// Disable Internet NAT; keep the private SSH network.
        #[arg(long)]
        offline: bool,
        /// Experimental NAT managed by HNS instead of NetNat CIM.
        #[arg(long, conflicts_with_all = ["offline", "console_only"])]
        hns_nat: bool,
        /// Require standalone WinNAT, without automatic HNS NAT fallback.
        #[arg(long, conflicts_with_all = ["offline", "console_only", "hns_nat"])]
        win_nat: bool,
        // Accept old automation flags silently; all new VMs now save credentials.
        #[arg(long, hide = true)]
        serial_login: bool,
        #[arg(long, hide = true)]
        save_account: bool,
        /// Skip HCN entirely; use local serial Linux shell.
        #[arg(long, conflicts_with = "internet")]
        console_only: bool,
    },
    /// Print the complete HCS/HCN/NoCloud device schema without creating resources.
    HcsSchema {
        #[arg(long)]
        console_only: bool,
    },
    /// Start persistent Debian VM; wait for SSH and cloud-init by default.
    Start {
        #[arg(long)]
        no_wait: bool,
        /// Keep the HCS handle alive in this terminal (VM stops if last handle closes).
        #[arg(long)]
        foreground: bool,
        /// Omit COM1 if the host cannot create serial devices; use SSH.
        #[arg(long, conflicts_with = "boot_timeout")]
        no_serial: bool,
        /// Show live COM1 boot logs for this many seconds (0 disables).
        #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u32).range(0..=300))]
        boot_timeout: u32,
    },
    /// Stop the guest gracefully; --force may lose unsaved data.
    Stop {
        #[arg(long)]
        force: bool,
    },
    /// Stop and remove owned network/shares; preserve VHDX and SSH identity.
    Down {
        #[arg(long)]
        force: bool,
    },
    /// Read live COM1 logs or connect to a local interactive serial login.
    Console {
        #[arg(long, default_value_t=90,value_parser=clap::value_parser!(u32).range(5..=300))]
        seconds: u32,
        #[arg(long)]
        interactive: bool,
    },
    Stats,
    /// Initialize if missing, start if stopped, then open Bash or run a command.
    /// Requires a prepared Windows host (VMP, active hypervisor, OpenSSH).
    Run {
        /// Image used only for a fresh sandbox; defaults beside the executable.
        #[arg(long)]
        image: Option<PathBuf>,
        /// Maximum RAM in MiB for a fresh VM; existing VM settings are retained.
        #[arg(long,value_parser=clap::value_parser!(u32).range(256..=2048))]
        memory: Option<u32>,
        /// Private host/guest network without outbound NAT.
        #[arg(long,conflicts_with_all=["hns_nat","win_nat","console_only"])]
        offline: bool,
        /// Explicitly use experimental HNS-managed NAT.
        #[arg(long,conflicts_with_all=["win_nat","console_only"])]
        hns_nat: bool,
        /// Require standalone WinNAT, without fallback.
        #[arg(long, conflicts_with = "console_only")]
        win_nat: bool,
        /// Serial-only VM; no SSH or command execution.
        #[arg(long)]
        console_only: bool,
        /// Optional Linux command and arguments, after --.
        #[arg(last = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    Shell {
        /// Connect with pinned SSH keys even if cloud-init/package provisioning failed.
        #[arg(long)]
        recovery: bool,
    },
    Exec {
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Register this sandbox with VS Code Remote Explorer (standard Remote - SSH).
    Code {
        /// Automatically reuse or choose a collision-free alias if omitted.
        #[arg(long)]
        alias: Option<String>,
        /// Open /workspace in a new VS Code window after registration.
        #[arg(long, conflicts_with_all=["unregister","status"])]
        open: bool,
        /// Remove only this sandbox's managed SSH block.
        #[arg(long, conflicts_with = "status")]
        unregister: bool,
        /// Read-only registration status as JSON.
        #[arg(long)]
        status: bool,
        /// SSH config used by Remote SSH; defaults to %USERPROFILE%/.ssh/config.
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Forward one or more local ports to the guest over SSH (-L).
    Forward {
        #[arg(value_parser = clap::value_parser!(u16).range(1..))]
        host: Option<u16>,
        #[arg(value_parser = clap::value_parser!(u16).range(1..))]
        guest: Option<u16>,
        /// Port mapping(s): <host_port>:<guest_port> or <port>
        #[arg(short = 'p', long = "port")]
        port: Vec<String>,
    },
    /// Export an existing host directory using a dedicated, restricted Windows account.
    Mount {
        source: Option<PathBuf>,
        target: Option<String>,
        /// Docker Compose style bind mount: <host_path>:<guest_path>[:ro|:rw]
        #[arg(short = 'v', long = "volume")]
        volume: Vec<String>,
        #[arg(long)]
        account: String,
        #[arg(long)]
        readonly: bool,
    },
    /// Re-mount all previously saved host directory mounts after a VM restart.
    Remount,
    Unmount {
        target: String,
    },
    /// Validate and print the resolved composer.yml configuration as JSON.
    Config {
        #[arg(short = 'f', long = "file", default_value = "composer.yml")]
        file: PathBuf,
    },
    /// Initialize (if needed), start, mount volumes, apply env/hooks, and forward ports from composer.yml.
    Up {
        #[arg(short = 'f', long = "file", default_value = "composer.yml")]
        file: PathBuf,
        /// Skip blocking SSH port forwarding even if ports are declared.
        #[arg(long)]
        no_forward: bool,
        /// Skip VS Code Remote - SSH registration even if enabled in composer.yml.
        #[arg(long)]
        no_vscode: bool,
    },
}
#[derive(Serialize, Deserialize)]
struct State {
    name: String,
    memory: u32,
    network: hcs::network::Network,
    #[serde(default)]
    console_only: bool,
    mounts: Vec<Mount>,
    #[serde(default)]
    saved_mounts: Vec<SavedMount>,
}
#[derive(Serialize, Deserialize)]
struct Mount {
    target: String,
    share: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SavedMount {
    source: PathBuf,
    target: String,
    account: String,
    #[serde(default)]
    readonly: bool,
}
use hcs::network::Network;
#[cfg(test)]
use hcs::network::GUEST;
fn normal_path(path: &Path) -> Result<PathBuf> {
    let full = fs::canonicalize(path)?;
    let text = full.to_str().context("path is not Unicode")?;
    if text.starts_with(r"\\?\UNC\") || text.starts_with(r"\\") && !text.starts_with(r"\\?\") {
        bail!("Use a local Windows drive path");
    }
    Ok(PathBuf::from(text.trim_start_matches(r"\\?\")))
}
fn state(home: &Path) -> Result<State> {
    let s: State = serde_json::from_slice(
        &fs::read(home.join("state.json")).context("run open-vm-lite init first")?,
    )
    .context("Invalid or legacy state; initialize a separate HCS home")?;
    if !s
        .name
        .strip_prefix("OpenVMLite-")
        .is_some_and(hcs::network::valid_guid)
        || !s.network.valid()
        || !(256..=2048).contains(&s.memory)
        || s.mounts.iter().any(|m| {
            validate_target(&m.target).is_err()
                || !m
                    .share
                    .strip_prefix(&format!("{}-", s.network.name))
                    .is_some_and(|x| x.parse::<u32>().is_ok())
        })
    {
        bail!("Invalid HCS state");
    }
    Ok(s)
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
// Embedded shell files may be checked out with Windows CRLF. Never send CR
// characters to POSIX sh or write a CRLF script into a Linux guest.
fn guest_script_lf(script: &str) -> String {
    script
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}
fn guest_script_command(script: &str) -> String {
    format!("sudo -n /bin/sh -c {}", quote(&guest_script_lf(script)))
}
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
fn ssh(home: &Path) -> Command {
    let mut c = Command::new("ssh");
    c.args(["-F", "NUL"])
        .arg("-i")
        .arg(home.join("id_ed25519"))
        .arg("-o")
        .arg(format!(
            "UserKnownHostsFile=\"{}\"",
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
            "-o",
            "GlobalKnownHostsFile=NUL",
        ]);
    c
}
fn remote(home: &Path, command: &str) -> Result<()> {
    let guest = state(home)?.network.guest_ip();
    checked(ssh(home).arg(format!("developer@{guest}")).arg(command))
}
fn ready(home: &Path) -> Result<()> {
    let s = state(home)?;
    if s.console_only {
        bail!("This operation needs networking; use shell or console --interactive for console-only VM")
    }
    runtime::start(home, &s, 0, false, true)?;
    wait_ready(home)
}
fn wait_ready(home: &Path) -> Result<()> {
    let guest = state(home)?.network.guest_ip();
    eprintln!("Waiting for authenticated SSH and cloud-init...");
    // Initial provisioning may install staged Debian packages on slow hosts.
    let until = Instant::now() + Duration::from_secs(720);
    loop {
        let status = ssh(home)
            .arg(format!("developer@{guest}"))
            .arg("if systemctl is-failed --quiet codesandbox-firstboot.service || systemctl is-failed --quiet cloud-final.service; then exit 42; fi; test -f /var/lib/cloud/instance/boot-finished && test -f /var/lib/codesandbox/packages-ready && test -d /workspace && command -v git >/dev/null && test -x /sbin/mount.cifs")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if status.success() {
            return Ok(());
        }
        if status.code() == Some(42) {
            bail!("Authenticated SSH works, but guest provisioning failed. VM remains running; use shell --recovery or console --interactive and inspect journalctl -u codesandbox-firstboot.service -b.");
        }
        if Instant::now() >= until {
            bail!("SSH/cloud-init not ready; VM remains available. Check open-vm-lite console and stats");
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
// Called only after the state directory has been restricted by init.
// CreateNew refuses existing files, including existing symlinks. The password
// is never passed through an external process or printed by init.
fn write_serial_account(
    home: &Path,
    password: &str,
    console_only: bool,
    network: &Network,
) -> Result<()> {
    if password.len() != 32
        || !password
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        bail!("Invalid generated serial credential");
    }
    let path = home.join("account.txt");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .context("Create account.txt in protected state directory")?;
    writeln!(file, "Username: developer")?;
    writeln!(file, "Serial password: {password}")?;
    writeln!(file, "SSH password authentication: disabled")?;
    writeln!(file, "VM home: {}", home.display())?;
    if !console_only {
        writeln!(file, "SSH: developer@{}:22", network.guest_ip())?;
        writeln!(
            file,
            "SSH private key path: {}",
            home.join("id_ed25519").display()
        )?;
        writeln!(
            file,
            "Pinned known_hosts: {}",
            home.join("known_hosts").display()
        )?;
    }
    file.sync_all().context("Flush account.txt")?;
    Ok(())
}

fn init(
    home: &Path,
    image: &Path,
    memory: u32,
    internet: bool,
    hns_nat: bool,
    console_only: bool,
    win_nat: bool,
) -> Result<()> {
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
    host::preflight_deferred(memory)?;
    hcs::check()?;
    let (name, mut network) = runtime::identity(internet)?;
    network.hns_nat = hns_nat;
    if !console_only {
        host::allocate_network(&mut network, !win_nat)?;
    }
    let s = State {
        name,
        memory,
        network,
        console_only,
        mounts: vec![],
        saved_mounts: vec![],
    };
    if !console_only {
        runtime::net_host("network_preflight", &s)?;
    } else {
        host::ssh_preflight()?;
    }
    let password = runtime::password()?;
    fs::create_dir_all(home)?;
    let home = normal_path(home)?;
    // Restrict access to the current account and SYSTEM before generating keys.
    let who = Command::new("whoami.exe").output()?;
    if !who.status.success() {
        bail!("cannot determine current Windows account");
    }
    let user = String::from_utf8_lossy(&who.stdout).trim().to_owned();
    // A caller may supply an existing empty directory with explicit ACEs.
    // Reset those ACEs before dropping inherited access and granting our SID
    // and SYSTEM. Both operations precede creation of any secret.
    checked(Command::new("icacls.exe").arg(&home).arg("/reset"))?;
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
    fs::write(
        home.join("known_hosts"),
        format!("{} {server}\n", s.network.guest_ip()),
    )?;
    let private = fs::read_to_string(home.join("host_ed25519"))?;
    let mut user_data = guest_user_data(&client, &server, &private, Some(&password))?;
    if console_only {
        user_data = console_seed(user_data);
    }
    let net = guest_network_config(&s.network, console_only);
    let disk = home.join("linux.vhdx");
    let seedfile = home.join("seed.iso");
    fs::copy(image, &disk)?;
    fs::write(
        &seedfile,
        seed::build(
            &user_data,
            &format!("instance-id: {}\nlocal-hostname: open-vm-lite\n", s.name),
            &net,
        )?,
    )?;
    fs::remove_file(home.join("host_ed25519"))?;
    write_serial_account(&home, &password, console_only, &s.network)?;
    save(&home, &s)?;
    println!("Initialized HCS sandbox ({}). Run open-vm-lite start --boot-timeout 90, then open-vm-lite shell.", if console_only {"console-only"} else if s.network.hns_nat {"experimental HNS NAT"} else if internet {"Internet NAT enabled"} else {"private network only"});
    println!(
        "Local serial credentials saved to {}",
        home.join("account.txt").display()
    );
    eprintln!("Keep account.txt and seed.iso private. SSH password authentication stays disabled.");
    Ok(())
}
fn internet_default(offline: bool, console_only: bool) -> bool {
    !offline && !console_only
}

fn guest_network_config(network: &Network, console_only: bool) -> String {
    if console_only {
        return "version: 2\nethernets: {}\n".into();
    }
    let route = if network.internet {
        format!("    routes:\n      - to: default\n        via: {}\n    nameservers:\n      addresses: [1.1.1.1, 9.9.9.9]\n",network.host_ip())
    } else {
        String::new()
    };
    format!("version: 2\nethernets:\n  sandbox:\n    match:\n      macaddress: '00:15:5d:7a:23:02'\n    dhcp4: false\n    dhcp6: false\n    addresses: ['{}/24']\n{route}",network.guest_ip())
}

fn guest_internet_script(network: &Network) -> String {
    include_str!("../guest/enable-internet.sh")
        .replace(
            "gateway=192.168.230.1",
            &format!("gateway={}", network.host_ip()),
        )
        .replace(
            "address=192.168.230.2/24",
            &format!("address={}/24", network.guest_ip()),
        )
}

// Existing initialized disks keep their original seed and instance identity.
// Enable host NAT in-place, then configure persistent guest routing via pinned SSH.
fn enable_internet(home: &Path, hns_nat: bool) -> Result<()> {
    let mut s = state(home)?;
    if s.console_only {
        bail!("Console-only VM has no NIC; use a network-enabled sandbox");
    }
    let migrating_hns = hns_nat && !s.network.hns_nat;
    if migrating_hns {
        if s.network.internet {
            bail!("Switching an existing WinNAT-enabled sandbox to HNS NAT is not supported; use a separate sandbox");
        }
        if runtime::status(&s)?["State"] != "Stopped" || !s.mounts.is_empty() {
            bail!("Stop the offline VM and remove session mounts before HNS NAT migration");
        }
        // Remove only the old recorded internal network before changing its type.
        // The disk, seed, SSH keys and VM identity are preserved.
        runtime::remove_network(&s)?;
        s.network.internet = true;
        s.network.hns_nat = true;
        runtime::net_host("network_preflight", &s)?;
        save(home, &s)?;
    }
    // Starting an old offline sandbox first allows the migration to work even
    // when its cloud-init seed lacks a default route. No new keys are generated.
    if let Err(error) = ready(home) {
        // If the experimental network could not even start the VM, restore the
        // prior offline mode only after verified cleanup. Never change state
        // back under a running VM or after an uncertain cleanup.
        if migrating_hns && runtime::status(&s).is_ok_and(|p| p["State"] == "Stopped") {
            let rollback = (|| -> Result<()> {
                runtime::remove_network(&s)?;
                s.network.internet = false;
                s.network.hns_nat = false;
                save(home, &s)
            })();
            match rollback {
                Ok(()) => {
                    return Err(error).context(
                        "HNS NAT start failed; restored offline mode; disk and keys preserved",
                    )
                }
                Err(e) => {
                    return Err(error).context(format!(
                    "HNS NAT start failed; offline rollback failed: {e}; inspect before retrying"
                ))
                }
            }
        }
        return Err(error);
    }
    s = state(home)?;
    s.network.internet = true;
    runtime::net_host("network_preflight", &s)?;
    // Record desired NAT ownership before creating any host resources so down
    // can always clean up an owned NAT, even if migration is interrupted.
    save(home, &s)?;
    runtime::net_host("network_host", &s)
        .context("Host NAT setup failed; retry internet after resolving the host error")?;
    let script = guest_internet_script(&s.network);
    remote(home, &guest_script_command(&script))
        .context("Host NAT enabled; guest network migration failed. Retry internet; VHDX and SSH keys are preserved")?;
    println!("Internet enabled. Test with: open-vm-lite exec curl -I --max-time 20 https://update.code.visualstudio.com/");
    Ok(())
}

// Render the exact same seed configuration in init and offline tests.
fn guest_user_data(
    client: &str,
    server: &str,
    private: &str,
    password: Option<&str>,
) -> Result<String> {
    let mut user_data = format!("#cloud-config\nusers:\n  - name: developer\n    shell: /bin/bash\n    uid: 1000\n    sudo: 'ALL=(ALL) NOPASSWD:ALL'\n    lock_passwd: true\n    ssh_authorized_keys: ['{client}']\nssh_pwauth: false\ndisable_root: true\nssh_deletekeys: true\nssh_keys:\n  ed25519_private: |\n{}\n  ed25519_public: '{server}'\nwrite_files:\n  - path: /etc/ssh/sshd_config.d/00-sandbox.conf\n    content: |\n      PasswordAuthentication no\n      PermitRootLogin no\n      AllowAgentForwarding no\n      X11Forwarding no\nruncmd:\n  - [mkdir, -p, /workspace]\n  - [chown, 'developer:developer', /workspace]\n  - [systemctl, restart, ssh]\n", private.lines().map(|l| format!("    {l}\n")).collect::<String>());
    // Override the staged installer on existing release images at first boot.
    // No guest image rebuild is required for newly initialized sandboxes.
    let installer = include_str!("../guest/firstboot.sh");
    user_data = with_guest_installer(&user_data, installer)?;
    if let Some(password) = password {
        user_data = user_data.replace("lock_passwd: true", "lock_passwd: false");
        user_data.push_str(&format!("chpasswd:\n  expire: false\n  users:\n    - name: developer\n      password: '{password}'\n      type: text\n"));
    }
    Ok(user_data)
}
fn console_seed(config: String) -> String {
    config.replacen(
        "\nruncmd:\n",
        "\nruncmd:\n  - [systemctl, mask, systemd-networkd-wait-online.service]\n",
        1,
    )
}
fn with_guest_installer(config: &str, installer: &str) -> Result<String> {
    let (before, after) = config
        .split_once("\nruncmd:\n")
        .context("cloud-init template is missing runcmd")?;
    if !before.contains("\nwrite_files:\n") {
        bail!("cloud-init template is missing write_files");
    }
    let content = guest_script_lf(installer)
        .lines()
        .map(|line| format!("      {line}\n"))
        .collect::<String>();
    Ok(format!("{before}\n  - path: /usr/local/share/codesandbox/firstboot.sh\n    owner: root:root\n    permissions: '0755'\n    content: |\n{content}runcmd:\n{after}"))
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct VolumeSpec {
    pub(crate) source: PathBuf,
    pub(crate) target: String,
    pub(crate) readonly: bool,
}
fn host_path_from_spec(raw: &str) -> PathBuf {
    let bytes = raw.as_bytes();
    if bytes.len() >= 6
        && raw.starts_with("/mnt/")
        && bytes[5].is_ascii_alphabetic()
        && (bytes.len() == 6 || bytes[6] == b'/')
    {
        let drive = (bytes[5] as char).to_ascii_uppercase();
        let rest = if bytes.len() > 6 { &raw[7..] } else { "" };
        let win_rest = rest.replace('/', "\\");
        return PathBuf::from(format!("{drive}:\\{win_rest}"));
    }
    PathBuf::from(raw)
}
pub(crate) fn parse_volume_spec(spec: &str, default_ro: bool) -> Result<VolumeSpec> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        bail!("volume spec must not be empty");
    }
    let (body, readonly) = if let Some(prefix) = trimmed.strip_suffix(":ro") {
        (prefix, true)
    } else if let Some(prefix) = trimmed.strip_suffix(":rw") {
        (prefix, false)
    } else {
        (trimmed, default_ro)
    };
    let (raw_source, raw_target) = body
        .rsplit_once(':')
        .context("volume spec must be <host_path>:<guest_path>[:ro|:rw]")?;
    if raw_source.is_empty() || raw_target.is_empty() {
        bail!("volume spec must include both host path and guest target");
    }
    let target = raw_target.to_string();
    validate_target(&target)?;
    Ok(VolumeSpec {
        source: host_path_from_spec(raw_source),
        target,
        readonly,
    })
}
pub(crate) fn parse_port_mapping(spec: &str) -> Result<(u16, u16)> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        bail!("port mapping must not be empty");
    }
    let (h, g) = match trimmed.split_once(':') {
        Some((h, g)) => (h.trim(), g.trim()),
        None => (trimmed, trimmed),
    };
    let host: u16 = h
        .parse()
        .with_context(|| format!("invalid host port '{h}'"))?;
    let guest: u16 = g
        .parse()
        .with_context(|| format!("invalid guest port '{g}'"))?;
    if host == 0 || guest == 0 {
        bail!("ports must be in range 1..=65535");
    }
    Ok((host, guest))
}
fn forward_ports(home: &Path, ports: &[(u16, u16)]) -> Result<()> {
    if ports.is_empty() {
        bail!("specify at least one port mapping");
    }
    ready(home)?;
    let mut cmd = ssh(home);
    cmd.args(["-N", "-o", "ExitOnForwardFailure=yes"]);
    for (host_port, guest_port) in ports {
        cmd.args([
            "-L",
            &format!("127.0.0.1:{host_port}:127.0.0.1:{guest_port}"),
        ]);
    }
    cmd.arg(format!("developer@{}", state(home)?.network.guest_ip()));
    checked(&mut cmd)
}
fn apply_guest_environment(
    home: &Path,
    env_map: &std::collections::BTreeMap<String, String>,
) -> Result<()> {
    if env_map.is_empty() {
        return Ok(());
    }
    let mut script = String::from("# Managed by open-vm-lite composer.yml\n");
    for (k, v) in env_map {
        script.push_str(&format!("export {k}={}\n", quote(v)));
    }
    let cmd = format!(
        "printf '%s' {} | sudo tee /etc/profile.d/open-vm-lite.sh >/dev/null && sudo chmod 0644 /etc/profile.d/open-vm-lite.sh",
        quote(&script)
    );
    remote(home, &cmd)
}
fn run_lifecycle_hooks(home: &Path, working_dir: Option<&str>, hooks: &[String]) -> Result<()> {
    let dir = working_dir.unwrap_or("/workspace");
    for hook in hooks {
        let cmd = format!(
            "cd {} 2>/dev/null || cd /workspace; {}",
            quote(dir),
            hook
        );
        remote(home, &cmd)?;
    }
    Ok(())
}
fn remount_saved(home: &Path) -> Result<()> {
    let s = state(home)?;
    if s.saved_mounts.is_empty() {
        println!("No saved mounts recorded in state.");
        return Ok(());
    }
    for saved in s.saved_mounts {
        let current = state(home)?;
        if current.mounts.iter().any(|m| m.target == saved.target) {
            continue;
        }
        mount(home, saved.source, saved.target, saved.account, saved.readonly)?;
    }
    Ok(())
}
fn compose_up(home: &Path, file: &Path, no_forward: bool, no_vscode: bool) -> Result<()> {
    let cfg = compose::load(file)?;
    let console_only = cfg.sandbox.network.mode == compose::NetworkMode::ConsoleOnly;
    let offline = cfg.sandbox.network.mode == compose::NetworkMode::Offline;
    let internet = internet_default(offline, console_only);
    let hns_nat = cfg.sandbox.network.nat == compose::NatMode::HnsNat;
    let win_nat = cfg.sandbox.network.nat == compose::NatMode::Winnat;

    let mut freshly_created = false;
    if !home.join("state.json").exists() {
        let image = match cfg.sandbox.image.clone() {
            Some(path) => path,
            None => std::env::current_exe()?
                .parent()
                .context("missing executable directory")?
                .join("debian12.vhdx"),
        };
        init(
            home,
            &image,
            cfg.sandbox.memory,
            internet,
            hns_nat,
            console_only,
            win_nat,
        )?;
        freshly_created = true;
    }

    let s = state(home)?;
    if runtime::status(&s)?["State"] != "Running" {
        runtime::start(
            home,
            &s,
            cfg.sandbox.boot.boot_timeout,
            false,
            cfg.sandbox.boot.serial,
        )?;
    }
    if cfg.sandbox.boot.wait_ready && !s.console_only {
        wait_ready(home)?;
    }
    if s.console_only {
        println!("Console-only sandbox is up. Use open-vm-lite shell for interactive serial login.");
        return Ok(());
    }

    if !cfg.sandbox.volumes.is_empty() {
        let account = cfg
            .sandbox
            .smb
            .account
            .as_deref()
            .context("sandbox.smb.account is required for volumes")?;
        for vol in &cfg.sandbox.volumes {
            let spec = parse_volume_spec(vol, false)?;
            let current = state(home)?;
            if !current.mounts.iter().any(|m| m.target == spec.target) {
                mount(
                    home,
                    spec.source,
                    spec.target,
                    account.to_string(),
                    spec.readonly,
                )?;
            }
        }
    }

    apply_guest_environment(home, &cfg.sandbox.environment)?;

    let post_create_marker = home.join(".post_create_done");
    if (freshly_created || !post_create_marker.exists())
        && !cfg.sandbox.lifecycle.post_create.is_empty()
    {
        run_lifecycle_hooks(
            home,
            cfg.sandbox.working_dir.as_deref(),
            &cfg.sandbox.lifecycle.post_create,
        )?;
        fs::write(&post_create_marker, b"ok\n")?;
    }

    if !cfg.sandbox.lifecycle.post_start.is_empty() {
        run_lifecycle_hooks(
            home,
            cfg.sandbox.working_dir.as_deref(),
            &cfg.sandbox.lifecycle.post_start,
        )?;
    }

    if cfg.sandbox.vscode.enabled && !no_vscode && cfg!(windows) {
        code(
            home,
            Some(&cfg.sandbox.vscode.alias),
            cfg.sandbox.vscode.open_on_up,
            false,
            false,
            None,
        )?;
    }

    let ports: Vec<(u16, u16)> = cfg
        .sandbox
        .ports
        .iter()
        .map(|p| parse_port_mapping(p))
        .collect::<Result<Vec<_>>>()?;

    println!(
        "Sandbox '{}' is up.",
        cfg.name.as_deref().unwrap_or("open-vm-lite")
    );

    if !ports.is_empty() && !no_forward {
        println!("Forwarding {} port(s) over SSH (Ctrl+C to stop forwarding)...", ports.len());
        forward_ports(home, &ports)?;
    }
    Ok(())
}
pub(crate) fn validate_target(target: &str) -> Result<()> {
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
    if s.console_only {
        bail!("Mount requires HCN networking")
    }
    if s.mounts.iter().any(|m| m.target == target) {
        bail!("target already mounted");
    }
    let source = normal_path(&source)?;
    let root = normal_path(home)?;
    if source.starts_with(&root) || root.starts_with(&source) {
        bail!("Refusing to share the sandbox state or a parent containing its credentials");
    }
    if !source.is_dir() || source.parent().is_none() {
        bail!("mount an explicit directory, not a drive root");
    }
    ready(home)?;
    let share = format!(
        "{}-{}",
        s.network.name,
        s.mounts
            .iter()
            .filter_map(|m| m.share.rsplit('-').next()?.parse::<u32>().ok())
            .max()
            .unwrap_or(0)
            + 1
    );
    let adapter_guid = runtime::adapter_guid(&s)?;
    if adapter_guid.is_empty() {
        bail!("HCN management interface missing");
    }
    host::share(
        &s.network,
        &adapter_guid,
        &share,
        &account,
        source.to_str().context("source path")?,
        ro,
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
        quote(&format!("//{}/{share}", s.network.host_ip())),
        quote(&target),
        quote(&options)
    );
    let result = checked(
        ssh(home)
            .arg("-tt")
            .arg(format!("developer@{}", s.network.guest_ip()))
            .arg(command),
    );
    if let Err(e) = result {
        let _ = host::unshare(&s.network, &share);
        return Err(e);
    }
    s.mounts.push(Mount {
        target: target.clone(),
        share,
    });
    if let Some(existing) = s.saved_mounts.iter_mut().find(|m| m.target == target) {
        existing.source = source;
        existing.account = account;
        existing.readonly = ro;
    } else {
        s.saved_mounts.push(SavedMount {
            source,
            target,
            account,
            readonly: ro,
        });
    }
    save(home, &s)
}
fn code(
    home: &Path,
    requested_alias: Option<&str>,
    open: bool,
    unregister: bool,
    status: bool,
    config: Option<PathBuf>,
) -> Result<()> {
    if !cfg!(windows) {
        bail!("VS Code integration requires Windows");
    }
    let s = state(home)?;
    let home = normal_path(home)?;
    let config = match config {
        Some(p) => p,
        None => vscode::default_config()?,
    };
    let selected_alias = vscode::resolve_alias(&config, &s.name, requested_alias, unregister)?;
    let alias = selected_alias.as_str();
    if status {
        println!(
            "{}",
            serde_json::to_string_pretty(&vscode::status(
                &config,
                &home,
                alias,
                &s.name,
                &s.network.guest_ip().to_string()
            )?)?
        );
        return Ok(());
    }
    if !unregister {
        if s.console_only {
            bail!("Console-only sandbox has no SSH networking");
        }
        for file in ["id_ed25519", "known_hosts"] {
            if !home.join(file).is_file() {
                bail!("Missing sandbox SSH file: {file}");
            }
        }
    }
    let changed = vscode::update(
        &config,
        &home,
        alias,
        &s.name,
        unregister,
        &s.network.guest_ip().to_string(),
    )?;
    if unregister {
        println!(
            "SSH registration {}: {alias} ({})",
            if changed { "removed" } else { "not present" },
            config.display()
        );
        return Ok(());
    }
    println!(
        "SSH host {}: {alias} ({})",
        if changed {
            "registered"
        } else {
            "already registered"
        },
        config.display()
    );
    println!("VS Code Remote Explorer > SSH: refresh and select {alias}. Start the VM separately if stopped.");
    println!("If remote.SSH.configFile was customized, set it to this file or reset it for the default config.");
    println!("For guests without internet, set remote.SSH.localServerDownload to always.");
    if vscode::status(
        &config,
        &home,
        alias,
        &s.name,
        &s.network.guest_ip().to_string(),
    )?["includes_present"]
        == true
    {
        eprintln!("SSH config contains Include directives; check ssh -G {alias} for conflicts with included hosts/options.");
    }
    if open {
        vscode::open(alias)?;
    }
    Ok(())
}
fn shell(home: &Path, recovery: bool) -> Result<()> {
    let s = state(home)?;
    if s.console_only {
        runtime::start(home, &s, 0, false, true)?;
        runtime::interactive(&s)?;
        return Ok(());
    }
    if recovery {
        // Recovery is intentionally limited to the already-running VM.
        if runtime::status(&s)?["State"] != "Running" {
            bail!("VM is not running; start --no-wait first");
        }
    } else {
        ready(home)?;
    }
    let status = ssh(home)
        .arg("-tt")
        .arg(format!("developer@{}", s.network.guest_ip()))
        .arg(if recovery {
            "cd /workspace 2>/dev/null || cd ~; exec bash -l"
        } else {
            "cd /workspace && exec bash -l"
        })
        .status()
        .context("launch interactive SSH")?;
    if !status.success() && status.code() != Some(130) {
        bail!("Interactive SSH failed: {status}");
    }
    Ok(())
}

fn default_image(image: Option<PathBuf>) -> Result<PathBuf> {
    match image {
        Some(path) => Ok(path),
        None => Ok(std::env::current_exe()?
            .parent()
            .context("Missing executable directory")?
            .join("debian12.vhdx")),
    }
}

fn default_home(local: PathBuf, portable: PathBuf) -> Result<PathBuf> {
    // Reuse the deployment script's portable state when present; never
    // accidentally initialize a second NAT just because --home was omitted.
    let local_exists = local.join("state.json").exists();
    let portable_exists = portable.join("state.json").exists();
    if local_exists && portable_exists && fs::canonicalize(&local)? != fs::canonicalize(&portable)?
    {
        bail!("Both portable and LocalAppData sandboxes exist. Select --home explicitly; no VM changed.");
    }
    Ok(if portable_exists { portable } else { local })
}

#[allow(clippy::too_many_arguments)]
fn run_existing_options(
    s: &State,
    memory: Option<u32>,
    image_supplied: bool,
    offline: bool,
    hns_nat: bool,
    win_nat: bool,
    console_only: bool,
    has_command: bool,
) -> Result<()> {
    if memory.is_some_and(|m| m != s.memory) || image_supplied {
        bail!("Existing sandbox retains its RAM limit and disk. Omit --memory/--image or select a different --home.");
    }
    if (console_only && !s.console_only)
        || (offline && (s.console_only || s.network.internet))
        || (hns_nat && (s.console_only || !s.network.hns_nat))
        || (win_nat && (s.console_only || !s.network.internet || s.network.hns_nat))
    {
        bail!(
            "Existing sandbox retains its network mode. Use internet or select a different --home."
        );
    }
    if s.console_only && has_command {
        bail!("Console-only VM cannot execute SSH commands; run without a command");
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_vm(
    home: &Path,
    image: Option<PathBuf>,
    memory: Option<u32>,
    offline: bool,
    hns_nat: bool,
    win_nat: bool,
    console_only: bool,
    args: Vec<String>,
) -> Result<()> {
    if console_only && !args.is_empty() {
        bail!("Console-only mode cannot execute SSH commands");
    }
    if !cfg!(windows) {
        bail!("run requires Windows");
    }
    if home.join("state.json").exists() {
        let s = state(home)?;
        run_existing_options(
            &s,
            memory,
            image.is_some(),
            offline,
            hns_nat,
            win_nat,
            console_only,
            !args.is_empty(),
        )?;
        host::prepare_runtime(!s.console_only)?;
    } else {
        host::prepare_runtime(!console_only)?;
        init(
            home,
            &default_image(image)?,
            memory.unwrap_or(512),
            internet_default(offline, console_only),
            hns_nat,
            console_only,
            win_nat,
        )?;
    }
    eprintln!("VM home: {}", home.display());
    if args.is_empty() {
        return shell(home, false);
    }
    ready(home)?;
    let guest = state(home)?.network.guest_ip();
    let command = format!(
        "cd /workspace && exec {}",
        args.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
    );
    let status = ssh(home)
        .arg(format!("developer@{guest}"))
        .arg(command)
        .status()
        .context("Execute Linux command")?;
    // Propagate the guest's exit status, like a normal command runner.
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    #[cfg(windows)]
    match cli.command {
        Action::InternalHnsQuery => return host::legacy_worker(),
        Action::InternalHcnQuery => return hcs::network::inventory_worker(),
        Action::InternalNatQuery => return host::nat_worker(),
        _ => {}
    }
    let local = std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("OpenVMLite-HCS"))
        .unwrap_or_else(|| PathBuf::from(".open-vm-lite-hcs"));
    let home = match cli.home {
        Some(home) => home,
        None if matches!(
            cli.command,
            Action::Doctor
                | Action::HcsCheck
                | Action::HcsSchema { .. }
                | Action::HcsProbe { .. }
                | Action::NetworkDoctor
        ) =>
        {
            local
        }
        None => {
            let portable = std::env::current_exe()?
                .parent()
                .context("Missing executable directory")?
                .join("OpenVMLite");
            default_home(local, portable)?
        }
    };
    match cli.command {
        #[cfg(windows)]
        Action::InternalHnsQuery | Action::InternalHcnQuery | Action::InternalNatQuery => {
            unreachable!()
        }
        Action::Doctor => println!("{}", host::doctor()?),
        Action::NetworkDoctor => println!(
            "{}",
            serde_json::to_string_pretty(&host::network_diagnostics()?)?
        ),
        Action::HcsSchema { console_only } => println!(
            "{}",
            serde_json::to_string_pretty(&hcs::schema_example(console_only)?)?
        ),
        Action::NetworkInfo => println!(
            "{}",
            serde_json::to_string_pretty(&runtime::network_info(&state(&home)?)?)?
        ),
        Action::Internet { hns_nat } => enable_internet(&home, hns_nat)?,
        Action::HcsDiagnose => println!(
            "{}",
            serde_json::to_string_pretty(&runtime::diagnose(&home, &state(&home)?)?)?
        ),
        Action::HcsCheck => println!("{}", serde_json::to_string_pretty(&hcs::check()?)?),
        Action::HcsProbe {
            memory,
            image,
            start,
            schema_only,
            boot_timeout,
        } => hcs::probe(memory, image.as_deref(), start, schema_only, boot_timeout)?,
        Action::Init {
            image,
            memory,
            internet: _,
            offline,
            hns_nat,
            win_nat,
            serial_login: _,
            save_account: _,
            console_only,
        } => {
            let internet = internet_default(offline, console_only);
            let image = default_image(image)?;
            init(
                &home,
                &image,
                memory,
                internet,
                hns_nat,
                console_only,
                win_nat,
            )?;
        }
        Action::Start {
            no_wait,
            foreground,
            no_serial,
            boot_timeout,
        } => {
            let s = state(&home)?;
            if s.console_only && no_serial {
                bail!("Console-only sandbox requires COM1")
            }
            runtime::start(&home, &s, boot_timeout, foreground, !no_serial)?;
            if foreground {
                return Ok(());
            }
            if !no_wait && !s.console_only {
                wait_ready(&home)?;
            }
            println!("HCS VM started. Use open-vm-lite shell for interactive Linux.");
        }
        Action::Stop { force } | Action::Down { force } => {
            let down = matches!(cli.command, Action::Down { .. });
            let mut s = state(&home)?;
            runtime::stop(&s, force)?;
            // Remove session-only shares after stopping; retain failed records for retry.
            while let Some(m) = s.mounts.last() {
                host::unshare(&s.network, &m.share)?;
                s.mounts.pop();
                save(&home, &s)?;
            }
            if down {
                runtime::remove_network(&s)?;
            }
            println!("VM stopped; persistent VHDX retained.");
        }
        Action::Stats => {
            let s = state(&home)?;
            let mut status = runtime::status(&s)?;
            status["ConfiguredMemoryLimitMiB"] = s.memory.into();
            status["NextStartMemoryPolicy"] = "pagefile-backed deferred commit".into();
            if !s.console_only {
                status["ConfiguredSubnet"] = s.network.subnet.clone().into();
                status["ConfiguredGuestIp"] = s.network.guest_ip().to_string().into();
            }
            println!("{}", serde_json::to_string_pretty(&status)?);
        }
        Action::Console {
            seconds,
            interactive,
        } => {
            let s = state(&home)?;
            if interactive {
                runtime::interactive(&s)?;
            } else {
                runtime::console(&s, seconds)?;
            }
        }
        Action::Run {
            image,
            memory,
            offline,
            hns_nat,
            win_nat,
            console_only,
            args,
        } => run_vm(
            &home,
            image,
            memory,
            offline,
            hns_nat,
            win_nat,
            console_only,
            args,
        )?,
        Action::Shell { recovery } => shell(&home, recovery)?,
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
        Action::Code {
            alias,
            open,
            unregister,
            status,
            config,
        } => code(&home, alias.as_deref(), open, unregister, status, config)?,
        Action::Forward { host, guest, port } => {
            let mut pairs = Vec::new();
            match (host, guest) {
                (Some(h), Some(g)) => pairs.push((h, g)),
                (None, None) => {}
                _ => bail!("provide both <host> and <guest>, or use -p/--port <host>:<guest>"),
            }
            for p in &port {
                pairs.push(parse_port_mapping(p)?);
            }
            if pairs.is_empty() {
                bail!("provide <host> <guest> or at least one -p <host>:<guest>");
            }
            forward_ports(&home, &pairs)?;
        }
        Action::Mount {
            source,
            target,
            volume,
            account,
            readonly,
        } => {
            let mut specs = Vec::new();
            match (source, target) {
                (Some(s), Some(t)) => specs.push(VolumeSpec {
                    source: s,
                    target: t,
                    readonly,
                }),
                (None, None) => {}
                _ => bail!("provide both <source> and <target>, or use -v/--volume"),
            }
            for v in &volume {
                specs.push(parse_volume_spec(v, readonly)?);
            }
            if specs.is_empty() {
                bail!("provide <source> <target> or at least one -v <host_path>:<guest_path>[:ro|:rw]");
            }
            for spec in specs {
                mount(&home, spec.source, spec.target, account.clone(), spec.readonly)?;
            }
        }
        Action::Unmount { target } => {
            let mut s = state(&home)?;
            let i = s
                .mounts
                .iter()
                .position(|m| m.target == target)
                .context("unknown mount")?;
            if runtime::status(&s)?["State"] == "Running" {
                remote(
                    &home,
                    &format!(
                        "if mountpoint -q -- {}; then sudo umount -- {}; fi",
                        quote(&target),
                        quote(&target)
                    ),
                )?;
            }
            host::unshare(&s.network, &s.mounts[i].share)?;
            s.mounts.remove(i);
            s.saved_mounts.retain(|m| m.target != target);
            save(&home, &s)?;
        }
        Action::Remount => remount_saved(&home)?,
        Action::Config { file } => {
            let cfg = compose::load(&file)?;
            println!("{}", serde_json::to_string_pretty(&cfg)?);
        }
        Action::Up {
            file,
            no_forward,
            no_vscode,
        } => compose_up(&home, &file, no_forward, no_vscode)?,
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn test_network(internet: bool) -> Network {
        Network {
            network_id: "abcdef12-3456-4789-8123-abcdef123456".into(),
            endpoint_id: "faa0c1ae-a47c-4ade-bbb3-9c489df14182".into(),
            name: "OpenVMLite-abcdef12".into(),
            internet,
            hns_nat: false,
            subnet: hcs::network::legacy_subnet(),
        }
    }

    #[test]
    fn console_seed_masks_wait_online_only_for_console_mode() {
        let config = "#cloud-config\nruncmd:\n  - [true]\n".to_owned();
        let masked = console_seed(config.clone());
        assert!(masked.contains("systemctl, mask, systemd-networkd-wait-online.service"));
        assert!(!config.contains("wait-online"));
        assert!(masked.contains("  - [true]"));
    }
    #[test]
    fn default_home_reuses_portable_vm_and_refuses_ambiguity() {
        let dir = std::env::temp_dir().join(format!(
            "ovml-home-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let portable = dir.join("portable");
        let local = dir.join("local");
        fs::create_dir_all(&portable).unwrap();
        fs::create_dir_all(&local).unwrap();
        assert_eq!(
            default_home(local.clone(), portable.clone()).unwrap(),
            local
        );
        fs::write(portable.join("state.json"), "{}").unwrap();
        assert_eq!(
            default_home(local.clone(), portable.clone()).unwrap(),
            portable
        );
        fs::write(local.join("state.json"), "{}").unwrap();
        assert!(default_home(local, portable).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn native_run_cli_and_legacy_state_options() {
        let cli =
            Cli::try_parse_from(["open-vm-lite", "run", "--memory", "1024", "--", "ls", "-la"])
                .unwrap();
        assert!(matches!(cli.command,Action::Run{memory:Some(1024),args,..} if args==["ls","-la"]));
        assert!(Cli::try_parse_from(["open-vm-lite", "run", "--offline", "--hns-nat"]).is_err());
        assert!(Cli::try_parse_from(["open-vm-lite", "run", "--memory", "99"]).is_err());
        let s = State {
            name: "OpenVMLite-11111111-1111-4111-8111-111111111111".into(),
            memory: 512,
            network: test_network(true),
            console_only: false,
            mounts: vec![],
            saved_mounts: vec![],
        };
        assert!(run_existing_options(&s, None, false, false, false, false, false, true).is_ok());
        assert!(
            run_existing_options(&s, Some(1024), false, false, false, false, false, false).is_err()
        );
        assert!(run_existing_options(&s, None, true, false, false, false, false, false).is_err());
        assert!(run_existing_options(&s, None, false, true, false, false, false, false).is_err());
        let cli = Cli::try_parse_from(["open-vm-lite", "code"]).unwrap();
        assert!(matches!(cli.command, Action::Code { alias: None, .. }));
    }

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
    fn guest_shell_scripts_survive_windows_checkout() {
        let lf = include_str!("../guest/enable-internet.sh").replace("\r\n", "\n");
        let crlf = format!("\u{feff}{}", lf.replace('\n', "\r\n"));
        assert_eq!(guest_script_lf(&crlf), lf);
        assert_eq!(guest_script_command(&crlf), guest_script_command(&lf));
        assert!(!guest_script_command(&crlf).contains('\r'));
        let template="#cloud-config\nwrite_files:\n  - path: /etc/example\n    content: test\nruncmd:\n  - [true]\n";
        assert_eq!(
            with_guest_installer(template, &crlf).unwrap(),
            with_guest_installer(template, &lf).unwrap()
        );
        #[cfg(unix)]
        {
            // No root or network: reproduce the failing dash command and verify
            // the same quote + normalization path used by the real SSH command.
            let fixture = "set -eu\r\nprintf '%s\\n' 'guest ready'\r\n";
            let bad = Command::new("/bin/sh")
                .args(["-c", fixture])
                .output()
                .unwrap();
            assert!(!bad.status.success());
            let cmd = guest_script_command(fixture);
            let output = Command::new("/bin/sh")
                .args(["-c", cmd.strip_prefix("sudo -n ").unwrap()])
                .output()
                .unwrap();
            assert!(output.status.success(), "{:?}", output);
            assert_eq!(output.stdout, b"guest ready\n");
            let syntax = Command::new("/bin/sh")
                .args(["-n", "-c", &guest_script_lf(&crlf)])
                .output()
                .unwrap();
            assert!(syntax.status.success(), "{:?}", syntax);
        }
    }
    #[test]
    fn shell_escape() {
        assert_eq!(quote("a'b"), "'a'\\''b'");
    }
    #[test]
    fn seed_overrides_legacy_offline_installer() {
        let template = "#cloud-config\nwrite_files:\n  - path: /etc/example\n    content: example\nruncmd:\n  - [true]\n";
        let result = with_guest_installer(template, include_str!("../guest/firstboot.sh")).unwrap();
        assert!(result.contains("    permissions: '0755'\n    content: |\n      #!/bin/sh"));
        assert!(result.contains("      dpkg --install \"$@\""));
        assert!(result.contains("\nruncmd:\n  - [true]"));
        assert_eq!(result.matches("\nwrite_files:\n").count(), 1);
        assert!(with_guest_installer("#cloud-config\nruncmd:\n", "").is_err());
    }
    #[test]
    fn fresh_init_seed_fixture() {
        // Deliberately fake credentials. This is the production template, not user data.
        let client = "ssh-ed25519 AAAATESTCLIENT";
        let server = "ssh-ed25519 AAAATESTSERVER";
        let private =
            "-----BEGIN OPENSSH PRIVATE KEY-----\nTESTONLY\n-----END OPENSSH PRIVATE KEY-----\n";
        for (name, password) in [
            ("ssh-only", None),
            ("serial-login", Some("fixture-only-password")),
        ] {
            let user = guest_user_data(client, server, private, password).unwrap();
            assert!(user.contains("sudo: 'ALL=(ALL) NOPASSWD:ALL'"));
            assert!(user.contains("ssh_pwauth: false"));
            assert_eq!(
                user.matches("  - path: /usr/local/share/codesandbox/firstboot.sh")
                    .count(),
                1
            );
            assert_eq!(user.contains("chpasswd:"), password.is_some());
            let iso = seed::build(
                &user,
                "instance-id: fixture\nlocal-hostname: open-vm-lite\n",
                "version: 2\nethernets: {}\n",
            )
            .unwrap();
            // Extract user-data using the Joliet directory record, not an arbitrary byte search.
            let dir = &iso[24 * 2048..25 * 2048];
            let mut at = 0;
            let mut actual = None;
            while dir[at] != 0 {
                let rec = &dir[at..at + dir[at] as usize];
                let name_len = rec[32] as usize;
                let filename = rec[33..33 + name_len]
                    .chunks_exact(2)
                    .map(|v| u16::from_be_bytes([v[0], v[1]]))
                    .collect::<Vec<_>>();
                if String::from_utf16_lossy(&filename) == "user-data" {
                    let lba = u32::from_le_bytes(rec[2..6].try_into().unwrap()) as usize;
                    let len = u32::from_le_bytes(rec[10..14].try_into().unwrap()) as usize;
                    actual = Some(&iso[lba * 2048..lba * 2048 + len]);
                    break;
                }
                at += rec.len();
            }
            assert_eq!(actual, Some(user.as_bytes()));
            // Optional fixture export for validation against the exact Debian schema.
            if let Some(path) = std::env::var_os("OVML_TEST_SEED_DIR") {
                let path = PathBuf::from(path);
                fs::create_dir_all(&path).unwrap();
                fs::write(path.join(format!("{name}.yaml")), user).unwrap();
                fs::write(path.join(format!("{name}.iso")), iso).unwrap();
            }
        }
    }
    #[test]
    fn internet_defaults_and_seed_network() {
        for (args, expected) in [
            (vec!["open-vm-lite", "init"], true),
            (vec!["open-vm-lite", "init", "--internet"], true),
            (vec!["open-vm-lite", "init", "--offline"], false),
            (vec!["open-vm-lite", "init", "--console-only"], false),
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            let Action::Init {
                offline,
                console_only,
                ..
            } = cli.command
            else {
                panic!("init expected")
            };
            assert_eq!(internet_default(offline, console_only), expected);
            let net = guest_network_config(&test_network(expected), console_only);
            assert_eq!(net.contains("via: 192.168.230.1"), expected);
            assert_eq!(net.contains("nameservers:"), expected);
            assert_eq!(net.contains(GUEST), !console_only);
        }
        assert!(Cli::try_parse_from(["open-vm-lite", "init", "--internet", "--offline"]).is_err());
        assert!(
            Cli::try_parse_from(["open-vm-lite", "init", "--internet", "--console-only"]).is_err()
        );
        assert!(Cli::try_parse_from(["open-vm-lite", "internet"]).is_ok());
        assert!(Cli::try_parse_from(["open-vm-lite", "internet", "--hns-nat"]).is_ok());
        assert!(Cli::try_parse_from(["open-vm-lite", "init", "--hns-nat"]).is_ok());
        assert!(Cli::try_parse_from(["open-vm-lite", "init", "--hns-nat", "--offline"]).is_err());
        assert!(
            Cli::try_parse_from(["open-vm-lite", "init", "--hns-nat", "--console-only"]).is_err()
        );
    }
    #[test]
    fn dynamic_guest_seed_uses_allocated_addresses() {
        let mut n = test_network(true);
        n.subnet = "172.29.100.0/24".into();
        let config = guest_network_config(&n, false);
        assert!(config.contains("172.29.100.2/24"));
        assert!(config.contains("via: 172.29.100.1"));
        assert!(!config.contains("192.168.230"));
        let script = guest_internet_script(&n);
        assert!(script.contains("gateway=172.29.100.1"));
        assert!(script.contains("address=172.29.100.2/24"));
        assert!(!script.contains("192.168.230"));
        assert!(Cli::try_parse_from(["open-vm-lite", "init", "--win-nat"]).is_ok());
        assert!(Cli::try_parse_from(["open-vm-lite", "init", "--win-nat", "--hns-nat"]).is_err());
    }
    #[test]
    fn account_file_creation_and_legacy_cli_compatibility() {
        use clap::CommandFactory;
        for args in [
            vec!["open-vm-lite", "init"],
            vec!["open-vm-lite", "init", "--offline"],
            vec!["open-vm-lite", "init", "--hns-nat"],
            vec!["open-vm-lite", "init", "--console-only"],
            vec!["open-vm-lite", "init", "--serial-login"],
            vec!["open-vm-lite", "init", "--save-account"],
        ] {
            assert!(Cli::try_parse_from(args).is_ok());
        }
        let mut cmd = Cli::command();
        let help = cmd
            .find_subcommand_mut("init")
            .unwrap()
            .render_long_help()
            .to_string();
        assert!(!help.contains("--save-account"));
        assert!(!help.contains("--serial-login"));
        let home = std::env::temp_dir().join(format!(
            "ovml-account-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&home).unwrap();
        let password = "A".repeat(32);
        assert!(write_serial_account(&home, "invalid", false, &test_network(true)).is_err());
        assert!(!home.join("account.txt").exists());
        write_serial_account(&home, &password, false, &test_network(true)).unwrap();
        let saved = fs::read_to_string(home.join("account.txt")).unwrap();
        assert!(saved.contains(&format!("Serial password: {password}")));
        assert!(saved.contains("SSH password authentication: disabled"));
        assert!(saved.contains("SSH: developer@192.168.230.2:22"));
        assert!(write_serial_account(&home, &"B".repeat(32), false, &test_network(true)).is_err());
        assert_eq!(fs::read_to_string(home.join("account.txt")).unwrap(), saved);
        fs::remove_file(home.join("account.txt")).unwrap();
        write_serial_account(&home, &password, true, &test_network(true)).unwrap();
        let console = fs::read_to_string(home.join("account.txt")).unwrap();
        assert!(!console.contains("SSH private key path:"));
        assert!(!console.contains("SSH: developer@"));
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn volume_spec_parsing() {
        assert_eq!(
            parse_volume_spec("/mnt/c/Workspace/SourceCode/mgm-game:/workspace/mgm-game", false)
                .unwrap(),
            VolumeSpec {
                source: PathBuf::from(r"C:\Workspace\SourceCode\mgm-game"),
                target: "/workspace/mgm-game".to_string(),
                readonly: false,
            }
        );
        assert_eq!(
            parse_volume_spec("/mnt/d/proj:/workspace/proj:ro", false).unwrap(),
            VolumeSpec {
                source: PathBuf::from(r"D:\proj"),
                target: "/workspace/proj".to_string(),
                readonly: true,
            }
        );
        assert_eq!(
            parse_volume_spec(r"C:\Workspace\SourceCode\mgm-game:/workspace/mgm-game:rw", true)
                .unwrap(),
            VolumeSpec {
                source: PathBuf::from(r"C:\Workspace\SourceCode\mgm-game"),
                target: "/workspace/mgm-game".to_string(),
                readonly: false,
            }
        );
        assert!(parse_volume_spec("/mnt/c/proj:/etc/passwd", false).is_err());
        assert!(parse_volume_spec("/mnt/c/proj", false).is_err());
        assert!(parse_volume_spec("", false).is_err());
    }

    #[test]
    fn port_mapping_parsing() {
        assert_eq!(parse_port_mapping("3000:3000").unwrap(), (3000, 3000));
        assert_eq!(parse_port_mapping("8080:80").unwrap(), (8080, 80));
        assert_eq!(parse_port_mapping("5173").unwrap(), (5173, 5173));
        assert!(parse_port_mapping("0:80").is_err());
        assert!(parse_port_mapping("80:0").is_err());
        assert!(parse_port_mapping("abc:80").is_err());
        assert!(parse_port_mapping("").is_err());
    }

    #[test]
    fn cli_parse() {
        assert!(Cli::try_parse_from(["open-vm-lite", "exec", "python", "--version"]).is_ok());
        assert!(Cli::try_parse_from(["open-vm-lite", "shell", "--recovery"]).is_ok());
        assert!(
            Cli::try_parse_from(["open-vm-lite", "code", "--alias", "debian-dev", "--open"])
                .is_ok()
        );
        assert!(Cli::try_parse_from([
            "open-vm-lite",
            "mount",
            "-v",
            "/mnt/c/Workspace/SourceCode/mgm-game:/workspace/mgm-game",
            "--account",
            "sandbox-smb"
        ])
        .is_ok());
        assert!(Cli::try_parse_from(["open-vm-lite", "forward", "3000", "3000"]).is_ok());
        assert!(Cli::try_parse_from([
            "open-vm-lite",
            "forward",
            "-p",
            "3000:3000",
            "-p",
            "8080:8080"
        ])
        .is_ok());
        assert!(Cli::try_parse_from(["open-vm-lite", "remount"]).is_ok());
        assert!(Cli::try_parse_from(["open-vm-lite", "config", "-f", "composer.yml"]).is_ok());
        assert!(Cli::try_parse_from([
            "open-vm-lite",
            "up",
            "-f",
            "composer.yml",
            "--no-forward",
            "--no-vscode"
        ])
        .is_ok());
        assert!(Cli::try_parse_from(["open-vm-lite", "code", "--status", "--unregister"]).is_err());
        assert!(Cli::try_parse_from(["open-vm-lite", "code", "--open", "--unregister"]).is_err());
    }
}
