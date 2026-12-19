# Open VM Lite — User Guide

**Windows x64 · Debian 12 · Native Rust CLI**

This guide covers the current native HCS/HCN implementation, including the one-command runner introduced in the December 2026 builds. It is intended for trusted local development workloads. It does not describe a certified security sandbox.

See [README](README.md) for architecture and compatibility evidence, and [release notes](RELEASE-NOTES.md) for the change history.

## Contents

1. [Requirements and download](#1-requirements-and-download)
2. [Prepare Windows once](#2-prepare-windows-once)
3. [Create and run your first VM](#3-create-and-run-your-first-vm)
4. [Daily terminal workflow](#4-daily-terminal-workflow)
5. [Network and Internet](#5-network-and-internet)
6. [RAM and storage](#6-ram-and-storage)
7. [VS Code Remote SSH](#7-vs-code-remote-ssh)
8. [Share Windows directories](#8-share-windows-directories)
9. [Forward local development ports](#9-forward-local-development-ports)
10. [Serial console and recovery](#10-serial-console-and-recovery)
11. [Stop, backup, update and remove](#11-stop-backup-update-and-remove)
12. [Troubleshooting](#12-troubleshooting)
13. [Command reference](#13-command-reference)
14. [Validation checklist](#14-validation-checklist)

## 1. Requirements and download

| Item | Requirement |
| --- | --- |
| Host | Windows x64, build 17763 or newer at preflight |
| CPU | Hardware virtualization enabled in BIOS/UEFI |
| Windows features | VirtualMachinePlatform and OpenSSH Client |
| Services | vmcompute and, for networked guests, hns |
| Permissions | Administrator for VM lifecycle and host networking |
| VM resources | One vCPU; 256–2048 MiB configured RAM cap (default 512) |
| Disk | Base image, writable VM copy and room for guest growth |
| Optional editor | Compatible VS Code with Remote - SSH |

The core runtime was observed on Windows 10 Pro build 19045 and Windows 10 Enterprise LTSC 2019 build 17763. On the tested LTSC 2019 machine, HNS NAT worked despite an unavailable standalone WinNAT CIM provider. Compatibility is not guaranteed on every Windows installation. The Windows hypervisor is required; WSL2, Docker, WHP and full Hyper-V management tools are not required.

Download the current [release](https://github.com/hdsme/open-vm-lite/releases/tag/v1.0.0):

- Portable ZIP or [open-vm-lite.exe](https://github.com/hdsme/open-vm-lite/releases/download/v1.0.0/open-vm-lite.exe).
- [debian12.vhdx](https://github.com/hdsme/open-vm-lite/releases/download/v1.0.0/debian12.vhdx), the separate prepared guest image.
- [Windows SHA-256 checksums](https://github.com/hdsme/open-vm-lite/releases/download/v1.0.0/SHA256SUMS-windows.txt).
- [deploy.ps1](https://github.com/hdsme/open-vm-lite/releases/download/v1.0.0/deploy.ps1) if using scripted host setup.

Extract into a local directory, for example:

```text
C:\Tools\OpenVMLite\
  open-vm-lite.exe
  debian12.vhdx
  deploy.ps1
  enable-host.ps1
  SHA256SUMS-windows.txt
  README.md
  USER-GUIDE.md
```

From that directory, verify hashes before use:

```powershell
Get-FileHash .\open-vm-lite.exe -Algorithm SHA256
Get-Content .\SHA256SUMS-windows.txt
Get-FileHash .\debian12.vhdx -Algorithm SHA256
```

The pinned published image's SHA-256 is:

```text
f35128f99276bc4201e89e2f312d0be06581bbce60764a905b7326b712570368
```

Windows assets may be refreshed under the same v1.0.0 tag. Check the release's source commit and current checksums, not the version string alone. The executable is not Authenticode signed. The published image is approximately 1.55 GiB on disk with a 3 GiB virtual capacity; allow substantially more host disk space for a writable copy and development tools.

## 2. Prepare Windows once

Open **Windows PowerShell as Administrator** under your own Windows account, then change to the directory containing the executable. All Windows examples below are separate, single-line PowerShell commands.

```powershell
Set-Location C:\Tools\OpenVMLite
.\open-vm-lite.exe doctor
.\open-vm-lite.exe hcs-check
```

Check for administrator=true, hypervisor=true, vmcompute=Running, hns=Running (networked mode), ssh=true, ssh_keygen=true and the required API exports. The doctor reports available RAM. The export check does not itself create or boot a VM; runtime_tested=false is expected.

If features are missing, use the supplied host setup helper from the portable ZIP:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\enable-host.ps1
```

Inspect the script before running it. It enables VirtualMachinePlatform and OpenSSH Client where necessary, and sets hypervisorlaunchtype to auto. Restart Windows manually if required. It does not install WSL2, Docker or Hyper-V-All.

Alternatively, prepare Windows and deploy in one operation:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\deploy.ps1 -Memory 1024 -SkipCode -OpenShell
```

The deployment script starts services, checks the host, creates or reuses a VM, verifies the guest, and optionally registers VS Code. Exit code 3010 means a manual reboot is required; rerun the same command afterward. The execution-policy option applies to that PowerShell invocation, not a permanent machine-wide policy change.

On a prepared host, the native runner starts existing services as needed. It does not install missing optional features, change boot settings or reboot Windows.

## 3. Create and run your first VM

Use the native runner:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite run --memory 1024
```

The command:

1. Checks the host and saved sandbox settings.
2. For a new sandbox, chooses a private subnet and NAT backend, copies the VHDX, generates SSH identities and a NoCloud seed, and saves serial credentials.
3. Starts the VM when stopped, or connects to the running VM.
4. Waits for authenticated SSH and guest provisioning.
5. Opens Bash as developer in /workspace.

On the first successful run the prompt looks like:

```text
developer@open-vm-lite:/workspace$
```

The first boot can take several minutes. Guest readiness allows up to 720 seconds of polling. Use a second elevated terminal to inspect console output instead of launching another lifecycle operation.

For a smaller terminal-only workload use --memory 512 on a **new** sandbox. A custom image can be supplied with --image:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite run --memory 512 --image D:\Images\debian12.vhdx
```

These examples are alternatives for fresh sandboxes, not commands to resize an existing one. The current runner preserves existing RAM, network and disk settings and rejects conflicting initialization options.

### Choosing the state directory

Use --home explicitly when creating a VM, and keep using that exact directory. The environment variable OPEN_VM_LITE_HOME is another way to select it:

```powershell
$env:OPEN_VM_LITE_HOME = Join-Path (Get-Location).Path 'OpenVMLite'
.\open-vm-lite.exe run
```

The variable applies to the current terminal and its children. Without an explicit selection, the CLI reuses an existing OpenVMLite state next to the EXE, otherwise defaults to %LOCALAPPDATA%\OpenVMLite-HCS. If both contain state, choose --home explicitly. deploy.ps1 defaults to OpenVMLite beside the script. Do not overwrite PowerShell's built-in $HOME variable.

### Manual initialization (advanced)

If you prefer separate steps:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite init --memory 1024
.\open-vm-lite.exe --home .\OpenVMLite start --boot-timeout 90
.\open-vm-lite.exe --home .\OpenVMLite shell
```

For the manual init sequence, ensure HNS and vmcompute are running first (Start-Service hns and Start-Service vmcompute in elevated PowerShell). Do not repeat init for an existing nonempty state directory. The original downloaded VHDX is a template; guest writes go to the VM's linux.vhdx copy.

## 4. Daily terminal workflow

From elevated PowerShell:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite run
.\open-vm-lite.exe --home .\OpenVMLite run -- ls -la
.\open-vm-lite.exe --home .\OpenVMLite run -- git --version
.\open-vm-lite.exe --home .\OpenVMLite exec uname -a
.\open-vm-lite.exe --home .\OpenVMLite stats
```

run without a command opens Bash; arguments after -- run a Linux command instead. exec is another command-execution interface for initialized sandboxes. Both normally check readiness and start the VM if necessary. run command mode propagates the SSH/guest exit code; verify $LASTEXITCODE when scripting. For pipelines or shell expansions, use a Linux shell explicitly:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite run -- bash -c 'pwd; git --version'
```

Inside Debian:

```bash
whoami
pwd
mkdir -p ~/projects
git --version
sudo apt-get update
df -h /
free -m
```

The developer account has passwordless sudo. Keep projects under /workspace or your guest home; files there persist in linux.vhdx. Exit from Bash with exit; this disconnects SSH and normally leaves the VM running.

After VM start, ordinary non-elevated SSH and VS Code can connect under the same Windows user account. Native lifecycle and commands that invoke lifecycle checks should still run elevated.

## 5. Network and Internet

### Network modes

| Mode | Native run option | deploy.ps1 option |
| --- | --- | --- |
| Auto (recommended on prepared single-VM host) | No network flag | -Network Auto |
| Standalone WinNAT only | --win-nat | -Network WinNat |
| HNS-managed NAT | --hns-nat | -Network HnsNat |
| Private SSH without configured outbound NAT | --offline | -Network Offline |
| No NIC, serial access only | --console-only | -Network ConsoleOnly |

Choose a mode at initialization. Auto prefers standalone WinNAT and falls back to HNS NAT only for NetNat provider-load failure 0x80041013. The fallback was observed working on the tested LTSC 2019 machine. It remains experimental across other host configurations. No silent offline fallback is performed.

The CLI allocates a nonoverlapping private /24 from host routes, assigned addresses, HCN networks and readable NAT prefixes. It prefers 192.168.230.0/24 if free; another subnet may be selected. The chosen subnet remains in state.json.

For example, the verified LTSC guest used:

| Address | Example |
| --- | --- |
| Subnet | 192.168.230.0/24 |
| Host / gateway | 192.168.230.1 |
| Guest | 192.168.230.2 |
| DNS servers | 1.1.1.1 and 9.9.9.9 |
| SSH | TCP 22 |

Never assume these addresses on another VM. Inspect actual values:

```powershell
.\open-vm-lite.exe network-doctor
.\open-vm-lite.exe --home .\OpenVMLite network-info
$info = .\open-vm-lite.exe --home .\OpenVMLite network-info | ConvertFrom-Json
Test-NetConnection $info.guest_ip -Port 22
```

The host inventory is read-only. When NetNat CIM is unavailable, a diagnostic can report the provider failure even though the VM has functioning HNS NAT.

Inside a networked guest:

```bash
ip -br addr
ip -4 route
ping -c 3 8.8.8.8
getent ahostsv4 github.com
curl -I --max-time 15 https://github.com
sudo cloud-init status --long
```

Successful ping confirms IP reachability, DNS lookup confirms name resolution, and HTTP/2 200 or another valid HTTPS response confirms that particular HTTPS connection. A guest may have network access even if ICMP is blocked. The VM does not automatically inherit all Windows VPN, proxy or private DNS settings. IPv6 Internet and automatic inbound publishing are not configured.

### Enable Internet for an existing offline VM

Run the following for the **same offline networked VM**, not a console-only VM:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite internet
```

For an explicit HNS-managed migration, first unmount session shares and stop the VM:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite stop
.\open-vm-lite.exe --home .\OpenVMLite internet --hns-nat
```

Migration is implemented but has not completed its LTSC end-to-end regression. It preserves disk and keys. Switching an already Internet-enabled standalone WinNAT sandbox to HNS NAT is not supported in place. Console-only guests have no NIC and cannot use this migration.

**Important:** simultaneous Internet-enabled sandboxes/shared NAT are not supported. Do not remove another application's NAT, HCN network, adapter or routes. If the standalone provider is unavailable, its independent NAT instances cannot be enumerated; use HNS NAT only on a host without competing NAT workloads. Offline mode is not a hardened network isolation boundary.

## 6. RAM and storage

### Memory policy

The persistent VM uses HCS AllowOvercommit and EnableDeferredCommit. --memory is the configured guest-visible cap; it is not a target for host idle memory consumption, and does not guarantee that all pages are reclaimed when Linux frees them. Hypervisor overhead, Windows commit and pagefile usage are additional considerations.

| New VM RAM cap | Suggested workload (not a measured guarantee) |
| --- | --- |
| 256 MiB | Minimal diagnostics; provisioning may be constrained |
| 512 MiB | Light terminal and Git workflows |
| 1024 MiB | General development and an initial VS Code trial |
| 2048 MiB | More editor/compilation headroom when host resources allow |

At VM creation/start, the host checks available physical RAM against min(cap, 512 MiB) + 1152 MiB and available commit capacity against cap + 1152 MiB. For a 1024 MiB cap, these admission thresholds are 1664 MiB physical and 2176 MiB commit. They are heuristics, not predicted working-set sizes. Keep a Windows pagefile available.

Live RAM resizing, balloon-based memory reclaim and idle auto-shutdown are not implemented. An existing VM retains the recorded cap even after stop/start. Do not edit state.json to change memory or network identity.

### Measure a single VM

First identify any other running VMs (including a separate console-only test). Stop only the extra sandbox you own, using its actual home. Do not stop unrelated virtualization workloads.

In elevated Windows PowerShell:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite stats
Get-Process -Name 'vmmem*','vmwp','open-vm-lite' -ErrorAction SilentlyContinue | Select-Object Name,Id,@{N='RAM_MiB';E={[math]::Round($_.WorkingSet64/1MB,2)}}
Get-CimInstance Win32_OperatingSystem | Select-Object TotalVisibleMemorySize,FreePhysicalMemory
```

Inside Debian:

```bash
free -m
df -h /dev/shm
```

Record idle values, then optionally test a bounded 128 MiB allocation when sufficient guest and host memory is available. Ensure /dev/shm/ovml-ram-test does not already exist:

```bash
dd if=/dev/zero of=/dev/shm/ovml-ram-test bs=1M count=128
free -m
```

Measure host working sets again. Remove only the test file, then measure after an idle interval:

```bash
rm -f /dev/shm/ovml-ram-test
free -m
```

Record timestamps, guest cap, process IDs, Windows available memory, workload and whether other VMs are running. Host working set alone does not fully represent virtualization memory; a decrease after freeing data is not guaranteed. Avoid load testing a memory-constrained host.

The December 12, 2026 LTSC logs showed two vmmem working sets of 479.10 and 806.11 MiB, plus two vmwp processes of 17.20 and 15.88 MiB. They were not mapped to particular VM IDs, so there is no verified single-VM idle number or percentage saving yet.

### Storage

The image has limited virtual capacity. Check free space before installing language runtimes, VS Code Server or large dependencies:

```bash
df -h /
du -sh /workspace ~/.cache 2>/dev/null
```

Do not delete linux.vhdx to free space unless permanently removing that VM. No supported online disk expansion or snapshot command is provided. Keep backups and avoid storing large build caches in a tiny image.

## 7. VS Code Remote SSH

VS Code Server is an optional guest workload, not a runtime requirement. Use a VS Code version compatible with your Windows host and the Debian guest; a successful SSH connection alone does not prove full server installation.

1. Start the VM from an elevated terminal.
2. Open VS Code or normal PowerShell under the same Windows account.
3. Install Microsoft Remote - SSH and register the VM.

```powershell
code --install-extension ms-vscode-remote.remote-ssh
.\open-vm-lite.exe --home .\OpenVMLite code
.\open-vm-lite.exe --home .\OpenVMLite code --status
```

The registered alias is normally open-vm-lite, but the CLI chooses a collision-free VM-specific alias when necessary. Use the actual alias from the status JSON:

```powershell
$registration = .\open-vm-lite.exe --home .\OpenVMLite code --status | ConvertFrom-Json
ssh $registration.alias
```

In VS Code, open Remote Explorer > SSH, refresh, select that alias, connect and open /workspace. Alternatively:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite code --open
```

To choose a specific unused alias:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite code --alias ovml-dev
```

For a custom SSH config, pass an absolute path using --config and point VS Code's remote.SSH.configFile to it. Registration preserves unrelated config text and existing ACLs. Include files are not recursively checked: inspect effective SSH settings with ssh -G <alias> when using complex configs.

For an offline guest, or a slow guest-side server download, try this VS Code user setting:

```json
{
  "remote.SSH.localServerDownload": "always"
}
```

For normal Internet access, auto is also available. Inspect Remote - SSH output for server download/extraction problems. Ensure sufficient guest disk space and RAM. This setting is not a guarantee of successful server setup.

Unregister only your VM's managed alias using code --unregister or the original explicit --alias and --config options. Unregistering does not delete the VM.

## 8. Share Windows directories

The mount command uses encrypted SMB/CIFS rather than a hypervisor shared-folder driver. This feature is implemented; real Windows SMB and firewall behavior still requires runtime regression testing.

Create a dedicated **non-administrator** local Windows account with a password and NTFS permission only on the intended project directory. Do not use your administrator account, share a whole drive or expose the VM state directory. Ensure the Windows SMB Server service is available. Replace COMPUTER and sandboxshare below with the actual machine and restricted account.

From elevated PowerShell:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite mount D:\Projects\app /workspace/app --account 'COMPUTER\sandboxshare'
```

Enter the SMB password at the guest prompt. It is not written to the state by the CLI. For read-only source access:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite mount D:\Projects\docs /mnt/docs --account 'COMPUTER\sandboxshare' --readonly
```

Inside Debian, verify:

```bash
findmnt /workspace/app
ls -la /workspace/app
```

Unmount from Windows when finished:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite unmount /workspace/app
```

Mount targets are /workspace or its safe descendants, or safe descendants of /mnt. Mounting directly onto /workspace hides the guest's existing files until unmounted. Writes to a writable mount change the host directory, and deletions there can delete host files. Session shares are removed on stop/down; mount again for a new session. Use unmount to clear stale recorded mounts after an external guest shutdown. Keep build caches, node_modules, Python environments and compiler output on Linux ext4 when appropriate; CIFS semantics and filesystem watching differ from local Linux.

## 9. Forward local development ports

Suppose your guest application listens on 127.0.0.1:3000. In a separate elevated Windows terminal run:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite forward 3000 3000
```

Open http://127.0.0.1:3000 on Windows. The first port is the Windows listening port, the second the guest destination port. Use a different host port if occupied:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite forward 8080 3000
```

The SSH tunnel binds to host loopback only. Keep that forwarding terminal open; Ctrl+C ends the tunnel without intentionally stopping the guest. For verification, check the guest application locally first, then the Windows forwarded URL. Port forwarding is implemented but has not yet been runtime-certified on LTSC 2019.

## 10. Serial console and recovery

When SSH or provisioning fails, observe COM1 output from a second elevated terminal:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite console --seconds 120
```

For an interactive serial session:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite console --interactive
```

Press Enter if the login prompt is not visible. New VMs use developer and the randomly generated serial password stored in account.txt. Read this file privately, not while recording or sharing a screen. Ctrl+] detaches the serial console. SSH password login remains disabled; serial credentials are not SSH credentials.

If SSH works but readiness fails:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite shell --recovery
```

Recovery connects only to an already-running networked VM and bypasses the provisioning wait, not host-key authentication. Inspect guest logs before attempting repair.

### Separate console-only VM

For diagnosis without any HCN networking, stop the existing test VM first if memory is limited. Use a distinct, unused home:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite-Console run --memory 512 --console-only
```

This mode opens COM1; it has no SSH, NAT, remote command execution, VS Code Remote SSH, mount or forwarding support. An older base image may wait about two minutes for network-online during the first boot despite having no NIC. The current console-only seed masks the wait-online unit at cloud-init's final stage for later boots. For an existing console-only VM, once logged in:

```bash
sudo systemctl mask systemd-networkd-wait-online.service
```

Do not use that workaround on a normal networked VM. Missing regulatory.db Wi-Fi firmware is not relevant to the virtual Ethernet device.

## 11. Stop, backup, update and remove

### Disconnect, stop and down

| Action | Meaning |
| --- | --- |
| Bash exit | Disconnect the terminal; normally keep the VM running |
| stop | Graceful guest shutdown and session-share cleanup; retain network and disk |
| down | Stop and remove verified owned networking and shares; retain disk, state and keys |
| stop --force | Emergency termination; unsaved guest data may be lost |

Close guest applications and save work before stopping.

```powershell
.\open-vm-lite.exe --home .\OpenVMLite stop
.\open-vm-lite.exe --home .\OpenVMLite stats
```

When releasing networking for another sandbox:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite down
```

Do not run lifecycle commands concurrently against the same VM. Do not delete files while the VM is active. A foreground compatibility VM is tied to its handle; closing that terminal can terminate it.

### Backup

After a successful graceful stop (prefer down if moving to a different host), securely copy the entire VM state directory to a private backup destination outside the source directory. Preserve the original intact. This is a cold file-copy backup, not an application-consistent snapshot or a supported migration mechanism.

The state includes:

| File | Purpose |
| --- | --- |
| state.json | VM identity, configured RAM, network IDs, recorded mounts |
| linux.vhdx | Writable guest filesystem and project data |
| seed.iso | Initial cloud-init data, including sensitive provisioning material |
| id_ed25519 / .pub | Client SSH identity |
| known_hosts | Pinned guest SSH identity |
| host_ed25519.pub | Guest public host key |
| account.txt | Secret local serial credentials |

The state is ACL-restricted to the initializing account and SYSTEM. Protect backups equivalently. Do not commit or upload keys, seed or account.txt to public storage. There is no dedicated restore/snapshot command; verify network ownership, local ACLs and state paths before reusing a cold copy. Never run a copied state and the original at the same time because they share VM/network IDs. A different host or subnet may require a fresh sandbox and explicit data transfer.

### Update the executable

Stop the guest and close CLI sessions, download and verify the new Windows assets, then replace the executable and matching helper scripts. Use the same --home. The existing guest disk, seed and keys are not regenerated by updating the EXE. Check the release's build information even when its version tag has not changed.

### Permanently delete a VM and create it again

**Destructive operation:** this removes the VM's guest files, private keys and serial credentials. Back up anything needed first. Close VS Code and shell sessions. For a networked VM, unregister its managed SSH alias under the same Windows user account:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite code --unregister
```

If multiple aliases were explicitly registered, unregister each using its original alias/config. Skip SSH unregister for console-only VMs. Resolve any cleanup errors before deletion.

Run down and check success:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite down
$LASTEXITCODE
.\open-vm-lite.exe --home .\OpenVMLite stats
```

Only continue if down returned 0 and stats confirms Stopped. Check that the directory below is exactly the intended VM state, not the base image or your project directory:

```powershell
Remove-Item -LiteralPath .\OpenVMLite -Recurse -Force
```

Then create a new VM with the desired cap:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite run --memory 1024
```

There is no destructive reset subcommand. A failed partial init without state.json is different from an initialized VM: inspect it first, keep any existing data, and use an unused state directory rather than blindly deleting files or network resources.

## 12. Troubleshooting

| Symptom | First response |
| --- | --- |
| PowerShell script blocked | Use the per-invocation -ExecutionPolicy Bypass form; do not weaken machine policy |
| HCS_E_ACCESS_DENIED / 0x8037011B | Run lifecycle commands elevated; check doctor |
| Missing hypervisor or services | Prepare Windows once, restart if needed, then retry |
| NetNat 0x80041013 | Use the Auto/HNS path on a suitable host; a fallback warning alone is not a failure |
| Foreign/duplicate NAT or overlapping route | Identify the original owner; use its home and down only if it is your VM |
| Native 0xC0000005 / -1073741819 | Use the updated EXE and inspect worker diagnostics / Windows event logs |
| SSH alias belongs to another VM | Omit --alias for automatic selection, or choose a free alias |
| Waiting for authenticated SSH and cloud-init | Inspect stats, console and port 22; do not recreate the VM while waiting |
| Provisioning failed but SSH responds | Use shell --recovery and inspect cloud-init / firstboot journals |
| Console-only network-online wait | Allow first-boot timeout; mask the unit only after login to a console-only guest |
| Low RAM or disk | Stop unnecessary owned VMs; inspect Windows commit and guest df/free |

### Host and network inventory

```powershell
.\open-vm-lite.exe doctor
.\open-vm-lite.exe hcs-check
.\open-vm-lite.exe network-doctor
.\open-vm-lite.exe --home .\OpenVMLite stats
.\open-vm-lite.exe --home .\OpenVMLite network-info
Get-NetAdapter -IncludeHidden
Get-NetRoute -AddressFamily IPv4
```

Check $LASTEXITCODE immediately after a failing native command. The latest read-only worker timeouts are 30 seconds for HCN inventory, 45 seconds for WinNAT inventory and 20 seconds for legacy HNS lookup. A failed worker is not an empty inventory. Never manually reset HNS, remove all NATs or copy random provider DLLs to repair compatibility. A foreign NAT error is a safety check, not an invitation to forcibly delete host networking.

For a crash, retrieve recent Windows application error information:

```powershell
Get-WinEvent -FilterHashtable @{LogName='Application';Id=1000} -MaxEvents 20 | Where-Object {$_.Message -match 'open-vm-lite.exe'} | Select-Object -First 1 -ExpandProperty Message
```

Older error 206 from a too-long PowerShell command line was addressed by the native host rewrite. Update the executable rather than editing long-path policy.

### Guest boot and provisioning

From an interactive shell or recovery console:

```bash
sudo cloud-init status --long
sudo journalctl -u codesandbox-firstboot.service -b --no-pager -n 100
sudo journalctl -u cloud-final.service -b --no-pager -n 100
sudo dpkg --audit
df -h /
ip -br addr
```

The normal runner requires authenticated SSH, boot-finished, a packages-ready marker, /workspace, Git and mount.cifs. An HCS Running state alone is not proof of readiness. Do not fake the packages-ready marker or reset cloud-init to clear an error. See [README troubleshooting](README.md#troubleshooting) for the older staged-package repair path.

### Advanced HCS diagnostics

Use the following only when troubleshooting, with adequate memory and no other competing test VM:

```powershell
.\open-vm-lite.exe hcs-probe --memory 256
.\open-vm-lite.exe hcs-probe --memory 512 --image .\debian12.vhdx --start --boot-timeout 90
.\open-vm-lite.exe --home .\OpenVMLite hcs-diagnose
```

The disposable probe retains a physical-memory baseline; persistent VMs use deferred commit. hcs-diagnose checks creation profiles against disposable resources rather than proving a full guest boot. If a diagnostic leaves resources behind, retain the reported IDs and inspect before retrying.

For a verified stopped networked VM, a compatibility attempt with start --foreground may be useful only if diagnostics point to handle lifetime. Closing its last handle may terminate the VM. Do not use --no-serial on a console-only VM.

When reporting a problem, include the source commit/release build, host build, doctor and network-doctor output, exact command, exit code and relevant guest logs. Remove serial passwords, private keys, cookies, tokens and personal paths before sharing.

## 13. Command reference

The executable's --help and subcommand --help are authoritative. All commands accept global --home.

| Command | Purpose |
| --- | --- |
| doctor | Host readiness and memory inventory |
| hcs-check | HCS/HCN API export checks |
| network-doctor | Read-only host NAT/HCN inventory |
| init | Create state from VHDX |
| run [--memory N] [-- command args...] | Initialize/reuse, start, then Bash or Linux command |
| start [--no-wait] [--boot-timeout N] | Boot existing VM |
| shell [--recovery] | Interactive SSH or serial shell |
| exec command [args...] | Execute a Linux command |
| stats | HCS state and memory configuration |
| network-info | Recorded and current HCN network/endpoint details |
| internet [--hns-nat] | Upgrade existing offline networked VM |
| code [--alias NAME] [--open] | Register SSH alias and optionally open VS Code |
| code --status / --unregister | Inspect/remove owned SSH registration |
| mount SOURCE TARGET --account ACCOUNT [--readonly] | Mount restricted host directory |
| unmount TARGET | Remove mount/share |
| forward HOST_PORT GUEST_PORT | Loopback SSH forwarding |
| console --seconds N / --interactive | COM1 boot logs or serial login |
| stop [--force] | Shut down; retain network and data |
| down [--force] | Shut down; remove owned networking; retain data |
| hcs-schema [--console-only] | Print example JSON schema |
| hcs-probe | Disposable capability probe |
| hcs-diagnose | Disposable create-only diagnostic profiles |

Example:

```powershell
.\open-vm-lite.exe run --help
.\open-vm-lite.exe mount --help
```

Common deploy.ps1 parameters: -Exe, -Image, -HomePath, -Memory (256–2048), -Network (Auto, WinNat, HnsNat, Offline, ConsoleOnly), -BootTimeout (0–300), -SkipCode and -OpenShell. Existing settings are retained unless a supported migration is explicitly requested.

## 14. Validation checklist

The baseline below is from maintainer terminal evidence dated December 12, 2026, source commit a9b84e5. It is not an independent benchmark or full compatibility certification.

| Validation | Status on tested LTSC 2019 host |
| --- | --- |
| Native HCS startup with VMP | Observed |
| Automatic HNS fallback and legacy worker | Observed |
| Private subnet allocation (legacy /24 was free) | Observed |
| Debian startup with 1024 MiB demand-commit configuration | Observed |
| Native run and authenticated Bash in /workspace | Observed |
| cloud-init status: done, NoCloud | Observed |
| Git 2.39.5 | Observed |
| IPv4 ping 8.8.8.8, 3/3 replies | Observed |
| DNS and HTTPS to github.com, HTTP/2 200 | Observed |
| Single-VM idle/load/release RAM measurements | Pending |
| Stop/start and Windows reboot persistence | Pending |
| Full VS Code Server installation and UI | Pending |
| SMB/CIFS mount and teardown | Pending |
| SSH forwarding and guest exit code regression | Pending |
| Offline-to-HNS Internet migration | Pending |

For a safe persistence test on your existing VM, create a disposable marker inside the guest, exit, stop, start and read it:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite run -- touch /workspace/.ovml-persistence-test
.\open-vm-lite.exe --home .\OpenVMLite stop
.\open-vm-lite.exe --home .\OpenVMLite start
.\open-vm-lite.exe --home .\OpenVMLite run -- ls -l /workspace/.ovml-persistence-test
.\open-vm-lite.exe --home .\OpenVMLite run -- rm /workspace/.ovml-persistence-test
```

Check each exit code before continuing. Use the marker only if it does not already exist; the last command deletes only that disposable test file. For a separate full smoke test, see [README testing](README.md#testing-and-releases). That script needs an unused home and a suitable host without competing NAT workloads.
