# Open VM Lite

A portable Rust CLI for a persistent Debian Linux coding sandbox on Windows x64. Uses native Host Compute System (HCS) and Host Compute Network (HCN) APIs, not Hyper-V PowerShell management, WSL, Docker, QEMU or a custom VMM. No application daemon or GUI is needed. The executable dynamically loads system ComputeCore.dll and ComputeNetwork.dll. PowerShell is used only for host diagnostics, network IP/NAT and SMB/firewall configuration.

**Experimental pre-release.** Windows 10 Pro 19045 runtime testing confirmed clean init, persistent VM start, Debian userspace boot, HCN networking, serial login, automatic offline packages, valid cloud-init, SSH shell and remote exec (512 MiB, 1 vCPU) with VirtualMachinePlatform enabled and Hyper-V management disabled. Stop/restart persistence, SMB, NAT and VS Code UI still require end-to-end runtime verification. Windows 10 LTSC 2019 (17763) remains a compatibility target, not a certified platform. Do not use for adversarial workloads.

## Requirements

- Windows x64 with a running hypervisor and Host Compute Service (vmcompute). HCN networking additionally needs Host Network Service (hns).
- VirtualMachinePlatform enabled where supported. No additional Hyper-V Management module, VMMS, WHP or WSL installation is requested.
- Windows OpenSSH Client and ssh-keygen for guest provisioning and SSH.
- Administrator PowerShell for VM/network lifecycle; the CLI never enables features automatically.
- Prepared Debian VHDX next to the EXE (download link in GitHub Release Notes).

Only if required, inspect/run enable-host.ps1 as Administrator to enable VirtualMachinePlatform and OpenSSH. Reboot if Windows requests it. The script does not enable Hyper-V-All. On an OS where VirtualMachinePlatform is unavailable, it fails explicitly.

## Quick start (SSH coding shell)

In elevated PowerShell, alongside open-vm-lite.exe and debian12.vhdx:

    .\open-vm-lite.exe doctor
    .\open-vm-lite.exe hcs-check
    .\open-vm-lite.exe init --memory 512 --serial-login
    .\open-vm-lite.exe start --boot-timeout 90
    .\open-vm-lite.exe shell

The shell opens a full SSH PTY in /workspace. Exit the shell with exit; the VM remains running. Without --serial-login, only SSH key login is provisioned. --serial-login additionally generates a random local serial login credential; save the password shown at init. SSH password authentication remains disabled. The password is present in the ACL-restricted seed ISO and guest cloud-init data; treat those files as secrets. Use only if local console access is wanted.

Network-enabled VMs use Windows WinNAT and a guest default route by default. No application-level outbound allowlist or proxy is required. Use init --offline for private SSH-only networking; --internet remains a backward-compatible explicit option. Console-only mode has no NIC. Existing overlapping IPv4 routes or foreign WinNAT configurations are rejected rather than modified. The sandbox uses a dedicated HCN Internal network with 192.168.230.0/24, host .1, guest .2, and a named HCN endpoint; it does not reuse WSL/Docker adapters. HCN adapter naming and behavior need verification on actual Windows. One networked sandbox at a time on this subnet.

## Internet access (including existing sandboxes)

New init defaults to Internet. An existing offline sandbox can be migrated without reinitializing, replacing its VHDX, or changing SSH keys:

    .\open-vm-lite.exe --home $vmHome internet
    .\open-vm-lite.exe --home $vmHome exec ip -4 route
    .\open-vm-lite.exe --home $vmHome exec getent ahostsv4 update.code.visualstudio.com
    .\open-vm-lite.exe --home $vmHome exec curl -I --max-time 20 https://update.code.visualstudio.com/

Run internet in Administrator PowerShell with the same --home used at init. It starts the VM if stopped, verifies existing network ownership, creates/reuses its named WinNAT, records the Internet setting, and installs persistent exact-MAC systemd-networkd configuration inside the guest using pinned SSH and sudo. It applies the route and DNS live without restarting the NIC. The guest uses public IPv4 DNS (1.1.1.1, 9.9.9.9); VPN, host proxy, private DNS and firewall restrictions are not bypassed or automatically inherited. No inbound Internet ports are opened. If migration fails, retry internet after resolving the reported problem; down removes only the owned NAT. Do not run lifecycle commands concurrently.

The smoke test defaults to Internet and checks DNS and HTTPS before/after restart. Use -Offline to test isolated SSH, or -InternetMigration to test the upgrade of an offline guest including repeated enable. These Windows tests must be run on a host that supports WinNAT and has Internet access.

## Serial console / network-free Linux shell

    .\open-vm-lite.exe start --no-wait
    .\open-vm-lite.exe console --seconds 90
    .\open-vm-lite.exe console --interactive

The first console mode streams COM1 logs. The interactive mode connects a duplex named pipe to the Linux serial terminal; press Enter for the login prompt, then enter developer and the local password generated by --serial-login. Ctrl+] detaches without stopping the VM. Local serial login is locked by default; alternatively set a password in an already authenticated SSH shell using sudo passwd developer.

If HCN networking fails, test in an independent home with no NIC, no HCN network, and a random local console password:

    $vmHome = "$env:LOCALAPPDATA\OpenVMLite-Console"
    .\open-vm-lite.exe --home $vmHome init --console-only --memory 512
    .\open-vm-lite.exe --home $vmHome shell
    .\open-vm-lite.exe --home $vmHome stop

In console-only mode shell starts the VM and attaches the serial terminal, with no SSH readiness wait. Login may appear only after Debian boots and cloud-init provisions the account. No exec, mount, forward or VS Code SSH in console-only mode. Serial terminal is a diagnostic/rescue path; SSH is preferred for full terminal applications, resizing and interactive development.

## VM lifecycle and coding commands

    .\open-vm-lite.exe stats
    .\open-vm-lite.exe exec uname -a
    .\open-vm-lite.exe exec git --version
    .\open-vm-lite.exe forward 3000 3000
    .\open-vm-lite.exe code
    .\open-vm-lite.exe stop
    .\open-vm-lite.exe down

start waits up to 720 seconds for authenticated SSH, cloud-init boot-finished, /workspace, Git and CIFS tools. --no-wait returns after HCS start. A running HCS VM is not proof of guest boot. On readiness failure the VM remains available for console troubleshooting. stop requests graceful HCS shutdown; stop --force is explicit hard power-off and may lose data. down stops and removes only recorded shares, owned NAT/HCN network and endpoint, preserving disk and SSH identity. If graceful shutdown fails, use sudo poweroff inside the guest before down; force only if necessary.

State lives in %LOCALAPPDATA%\OpenVMLite-HCS (new location to avoid old Hyper-V state). Use --home or OPEN_VM_LITE_HOME consistently for a separate sandbox. Do not delete state while its VM exists. Init copies the image once and generates a NoCloud seed ISO with a pinned SSH host key. State and keys are ACL restricted. Existing legacy state is never automatically migrated or deleted. A failed init may leave a partial directory; inspect and rename it before retrying.

Fixed guest RAM: 256–2048 MiB, default 512 MiB, one vCPU (no optional CPU scheduling cap in compatibility mode). Startup checks guest RAM + 1152 MiB free host RAM. No idle shutdown, live resize or disk quota yet. For VS Code Remote use at least 1024 MiB if host RAM allows. The current image has a small 3 GiB virtual disk; larger coding workloads need a separately enlarged/prepared image.

## Host source directory mount

Create a dedicated, non-admin local Windows account with only the required NTFS access. Run:

    .\open-vm-lite.exe mount D:\Projects\app /workspace --account "COMPUTER\sandboxshare"
    .\open-vm-lite.exe unmount /workspace

Use --readonly to request a read-only share/mount. CIFS prompts for the account password inside the guest; it is not stored by the CLI. Share permissions and an IP/interface-scoped inbound SMB firewall rule are created. Existing Windows shares, services and firewall rules are not changed. SMB shares are not inherently bound to only one interface. Mounts are session-only and stop/down remove recorded shares; after an external guest shutdown, unmount stale metadata before remounting. Native Linux permissions, symlinks and file watchers can differ on CIFS. Keep node_modules, Python venvs, build caches and VS Code Server on ext4 when possible.

## VS Code Remote SSH

Use Microsoft's existing Remote - SSH extension (ms-vscode-remote.remote-ssh); no Open VM Lite extension is required.

    .\open-vm-lite.exe code
    .\open-vm-lite.exe code --status
    .\open-vm-lite.exe code --open
    .\open-vm-lite.exe code --alias debian-dev
    .\open-vm-lite.exe code --alias debian-dev --unregister

Use the same --home for all commands as init. code registers the alias in %USERPROFILE%\.ssh\config without starting/stopping the VM. It adds an owned, delimited host block, refuses an existing exact Host alias or an alias owned by another sandbox, preserves unrelated config contents and existing Windows ACLs, and updates idempotently. --status is read-only, --unregister removes only that sandbox's selected managed block. Use --config with an absolute path if Remote SSH uses a custom SSH config (including a prior dedicated ssh_config). Included config files are not rewritten or recursively checked for duplicate aliases; an Include warning is emitted. Check ssh -G <alias> if using complex Include/Match/wildcard rules. Do not edit the SSH config concurrently.

Start the VM separately in elevated PowerShell if stopped. Then run code or code --open under the same normal Windows account as VS Code, not an elevated editor. --open checks that the VS Code CLI (code.cmd in PATH) and Microsoft's extension are installed, then requests a new remote /workspace window. It does not install software or modify VS Code settings. Remote Explorer > SSH lists the alias; refresh if needed. If you previously set remote.SSH.configFile to a dedicated sandbox file, reset that setting to the default, or use --config with that file (remove any old unmanaged conflicting Host alias yourself). In offline guests set remote.SSH.localServerDownload to always; the Windows host must be able to download VS Code Server. Use a VS Code version compatible with the host; Microsoft requires at least 1 GB guest RAM for Remote SSH (2 GB recommended). VM lifecycle remains in the Rust CLI. Only one networked sandbox can run at a time with the current fixed subnet.

## Diagnostics and tests

    .\open-vm-lite.exe hcs-probe --memory 256
    .\open-vm-lite.exe hcs-probe --memory 512 --image .\debian12.vhdx --start --boot-timeout 90
    .\open-vm-lite.exe hcs-schema
    .\open-vm-lite.exe hcs-schema --console-only

The ephemeral probe uses a uniquely named VM, grants disk access only to its disposable VHDX copy, and requests termination on last handle closure. It revokes access and deletes the copy after closing the VM. Boot evidence distinguishes kernel output, userspace login/multi-user target, cloud-init output and kernel panic. HCS Running alone is not counted as Debian boot. Missing serial output is unverified.

Real end-to-end Windows test with a separate home (requires an existing image, no download):

    .\smoke-hcs.ps1 -Exe .\open-vm-lite.exe -Image .\debian12.vhdx

The script tests init/start/SSH/guest packages/persistent disk across stop-start/SSH config/down. It retains test state and attempts graceful cleanup. Mount and VS Code UI still require separate verification.

## Image provenance

Existing image: Debian 12 generic amd64 official cloud build 20261209-2687, dynamic VHDX, 3 GiB virtual disk. Generic kernel includes Hyper-V drivers, CIFS and serial console (GRUB and kernel ttyS0 115200). Offline Debian packages (Git, CIFS utilities and dependencies) are staged for first-boot installation before cloud-final. Package/source manifests are in guest/. The original VHDX is never modified.

To rebuild locally only, with verified cached sources:

    python3 scripts/build-release-image.py --output dist/debian12.vhdx --cached-image artifacts/debian-12-generic-amd64.qcow2 --cached-packages /path/to/verified-debs

## Windows portable release

GitHub Actions builds and tests Windows x64 MSVC static CRT, validates HCS/HCN and offline schemas, PowerShell syntax and CLI help, then publishes EXE, portable ZIP and SHA256SUMS-windows.txt. Default-branch pushes and matching version tags publish the Cargo.toml version; an existing release is updated using gh release upload --clobber. PR/non-default branches build only. Optional hcs_runtime_probe input attempts actual empty VM creation on the hosted runner; no hosted-runner success is claimed in advance.

No CI guest image build/download/upload. The existing VHDX and its checksum are preserved; the download link lives in the release notes. Existing tags are not moved, actual build commit is recorded in release notes. Old tag reruns can overwrite newer same-version binaries; avoid them. Immutable releases cannot be overwritten, and asset replacement is not atomic.

## References

- https://learn.microsoft.com/en-us/virtualization/api/hcs/reference/apioverview
- https://learn.microsoft.com/en-us/virtualization/api/hcs/schemareference
- https://learn.microsoft.com/en-us/virtualization/api/hcn/hns_schema
- https://learn.microsoft.com/en-us/windows-server/networking/technologies/hcn/hcn-scenarios
- https://github.com/microsoft/hcsshim
- https://code.visualstudio.com/docs/remote/ssh


### HCN endpoint troubleshooting (Windows 19045)

If start reports an endpoint network mismatch, keep the existing state and VHDX. The updated HCN query explicitly requests schema 2.0 and recognizes the legacy VirtualNetwork field as well as HostComputeNetwork. Missing, malformed or contradictory GUIDs still fail closed. Use open-vm-lite network-info to inspect only the recorded network and endpoint; it does not modify them. Retry start with the updated executable; an existing valid network/endpoint is reused. If necessary, down removes only verified owned resources and preserves the disk. No HNS reset or WSL network deletion is needed. Actual runtime retest is required.


### Existing network route compatibility

Windows may truncate the HCN management NIC friendly name. Open VM Lite now identifies its host adapter from the verified HCN network's management-port InterfaceGuid, resolves the Windows interface index, and excludes only that adapter's routes from overlap checks. A foreign overlapping LAN/VPN route still blocks start and is printed with its prefix, interface alias and index. Host IP setup and CIFS firewall scoping use the same GUID. Existing initialized state is reused; do not delete routes or reset HNS to work around this check.


### HCS ERROR_NOT_CAPABLE (0x80070307)

Windows 19045 reported HcsCreateComputeSystem failure with the previous full VM schema after HCN initialization. The error does not identify the unsupported field; CPU scheduling, ISO, serial, NIC and handle lifetime are separate capabilities. This build removes optional CPU scheduling from the default one-vCPU schema and treats SYSTEM_ALREADY_STOPPED during cleanup as an idempotent success.

Try start again. If the create error persists, run:

    .\open-vm-lite.exe hcs-diagnose

The diagnostic uses one disposable copy of linux.vhdx in the ACL-restricted sandbox directory and a credential-free NoCloud ISO. It creates but never starts a VM, testing the baseline, COM1, ISO, verified existing NIC (if available), legacy CPU scheduling, combined foreground (with and without COM1), and persistence separately. Each case uses a unique ID and closes its handles before the next test; a cleanup failure stops the matrix and retains the diagnostic files. It does not alter the original guest disk, reset HNS or remove other networks. Close any concurrent Open VM Lite commands while testing.

If persistent_handle fails and combined_foreground succeeds:

    .\open-vm-lite.exe start --foreground --boot-timeout 90

Keep that terminal open; use shell/exec/stop in another elevated terminal. Foreground uses ShouldTerminateOnLastHandleClosed=true, which matched the earlier successful probe. Closing the last HCS handle forcibly terminates the VM; prefer graceful stop. If only the no-serial profile succeeds, try start --foreground --no-serial (for a networked sandbox), and use SSH rather than COM1. These are compatibility modes, not confirmed Windows runtime fixes yet. If ISO or NIC creation fails, the diagnostic will identify the remaining blocker.


### Endpoint already attached (0x803B0014)

The Windows 19045 matrix confirmed baseline, ISO, COM1, NIC and baseline persistence create successfully. Legacy CPU scheduling failed with ERROR_NOT_CAPABLE; subsequent combined profiles failed with HCN_E_ENDPOINT_ALREADY_ATTACHED, consistent with reuse of an attached endpoint. This build recreates only the sandbox's recorded endpoint before starting a stopped VM; it validates endpoint ID, owner, name and network linkage before deletion, keeps the network and management interface, and waits for deletion. Do not run concurrent lifecycle commands. Diagnostic NIC cases now get separate temporary endpoint IDs, are cleaned up individually, and include a combined persistent case. The original endpoint is released before diagnostics and recreated on the next start. If cleanup fails the test stops and reports the affected IDs; never reset HNS or delete unrelated endpoints. The previous CPU scheduling cap remains disabled. Actual combined boot remains unverified.


### Guest boot succeeds but offline package installation fails

Debian boot to multi-user target, serial login and SSH service startup were observed on Windows 19045. The firstboot package service then failed, blocking cloud-final on the existing image. Use console --interactive or, with the updated executable and working pinned SSH, shell --recovery to inspect the live guest without requiring /workspace or installed Git/CIFS:

    sudo journalctl -u codesandbox-firstboot.service -b --no-pager -n 100
    sudo cloud-init schema --system
    df -h /
    ip -br addr

Do not share passwords/private keys in logs. The existing image package dependency set passed a host-side APT simulation against its dpkg database; the guest journal subsequently confirmed APT failed with an internal non-absolute local archive pathname error. New init seeds use a scalar sudo rule (cloud-init 22.4.2 schema). Existing seed ISO is not changed. Future image rebuilds use Wants rather than Requires for firstboot: cloud-final may provision the workspace even when packages fail; normal start/exec readiness still checks guest tools. This source change does not alter the already-released VHDX. The updated CLI fails early on a failed package/cloud-final unit and provides an authenticated recovery shell.


### Repair the existing guest without replacing VHDX

The real Windows 19045 guest reached the Debian serial shell, accepted developer login and sudo, and assigned eth0 192.168.230.2/24. Its firstboot journal reported APT internal error "Pathname to install is not absolute" for a staged local archive. This is not a dependency resolution or disk capacity failure. The updated firstboot script invokes dpkg with absolute archive paths, checks dpkg --audit and only marks readiness after Git and CIFS are installed. New init seeds embed the revised installer in write_files, so the old released VHDX can still be used. The existing guest and existing seed ISO are not modified by updating the EXE.

For the running guest, use console --interactive or authenticated shell --recovery. Run sudo dpkg -i /usr/local/share/codesandbox/packages/*.deb; verify git --version, /sbin/mount.cifs -V and empty sudo dpkg --audit. Only on success create /var/lib/codesandbox/packages-ready, reset the failed service states, and start cloud-final.service. Verify sudo cloud-init status --long, /workspace and SSH. If dpkg reports an error, retain the logs and do not create the marker. Do not run cloud-init clean or reset SSH keys for the old sudo schema warning.


### Clean init regression after the guest provisioning fix

The Windows guest manually installed all 11 staged packages successfully with dpkg. The fresh-init seed now contains the tested replacement installer and a schema-correct scalar sudo rule. The production seed renderer was tested in both SSH-only and serial-login modes against cloud-init 22.4.2's schema extracted from the pinned Debian guest, and its generated Joliet ISO contents were verified. The Linux CI job runs rootless mocked installer tests (success, repeat run, missing files, failed dpkg, failed package audit); release depends on those tests and the Windows build.

To test from the beginning, first gracefully stop and run down on the previous sandbox to free its fixed subnet. Keep its state/disk intact. Download the updated EXE and run the portable smoke script as Administrator:

    .\smoke-hcs.ps1 -Exe .\open-vm-lite.exe -Image .\debian12.vhdx -SerialLogin

It creates a fresh unique state directory, boots from the unchanged release image, checks the exact seed schema inside the guest, verifies cloud-init, package audit, workspace, Git/CIFS, pinned SSH, persistence after stop/start, and down. It retains test state after cleanup and prints its location. Do not paste the generated serial password or seed files into logs. The full Windows runtime smoke test must still be run on the Windows host; static and mock checks are not substitutes.
