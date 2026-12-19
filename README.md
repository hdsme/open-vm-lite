# Open VM Lite

**A lightweight, portable Linux development VM for Windows, built in Rust.**

[![Windows build](https://github.com/hdsme/open-vm-lite/actions/workflows/release.yml/badge.svg)](https://github.com/hdsme/open-vm-lite/actions/workflows/release.yml)
[![Release](https://img.shields.io/github/v/release/hdsme/open-vm-lite?include_prereleases)](https://github.com/hdsme/open-vm-lite/releases)
[![Platform](https://img.shields.io/badge/platform-Windows%20x64-0078D4)](https://github.com/hdsme/open-vm-lite)
[![Rust](https://img.shields.io/badge/Rust-1.85%2B-orange)](https://www.rust-lang.org/)

[Download](#download) · [Quick start](#quick-start) · [User guide](USER-GUIDE.md) · [Architecture](#architecture) · [VS Code](#vs-code-remote-explorer) · [CLI reference](#cli-reference) · [Troubleshooting](#troubleshooting) · [Citation](#citation)

> **Experimental release — core runtime verified on Windows 10 LTSC 2019.** On December 12, 2026, a real Windows 10 Enterprise LTSC 2019 (build 17763) host successfully initialized and booted Debian 12 with a 1024 MiB demand-commit RAM cap, automatic HNS NAT fallback, authenticated Bash, completed cloud-init, Git and outbound HTTPS (HTTP/2 200). Windows 10 Pro build 19045 also has prior successful runtime observations. Full VS Code Server installation, SMB mounting, port forwarding, stop/start and Windows reboot regression tests, and controlled RAM measurements remain outstanding. Intended for trusted development workloads, not adversarial code containment. See the [detailed user guide](USER-GUIDE.md) and [runtime evidence](#runtime-validation).

## Introduction

Open VM Lite provides a persistent, local Debian development environment on Windows through a single portable executable and a prepared virtual hard disk. It is intended for developers who want a small Linux environment for terminal workflows, Git, package managers, development tools and remote editors without installing a WSL distribution, Docker Engine or the full Hyper-V management stack.

The project is a management layer over Windows' native virtualization platform. It does **not** implement a hypervisor, emulate a CPU or replace the Windows hypervisor. The Rust CLI uses Host Compute System (HCS) and Host Compute Network (HCN) APIs; Windows system services provide virtualization and networking [1–5]. No Open VM Lite background daemon or VS Code extension is required.

### Design goals

- Keep the Windows-side footprint small: portable Rust executable, statically linked MSVC C runtime and native Windows APIs.
- Use a real Linux kernel and persistent ext4 filesystem rather than Linux syscall emulation.
- Work with the VirtualMachinePlatform optional feature where the required HCS/HCN capabilities are available.
- Make a sandbox reproducible with a pinned Debian image, first-boot packages and a generated NoCloud seed.
- Use standard SSH, SCP-compatible transport and VS Code Remote - SSH instead of a proprietary editor protocol.
- Provide outbound Internet by default, optional private-only networking and a network-free serial rescue mode.
- Preserve the user's data, SSH configuration and unrelated host networking resources.

The motivation includes older Windows installations where WSL 2 may not be available. Microsoft's WSL 2 x64 requirements start at Windows 10 version 1903, build 18362.1049 (with additional version-specific requirements) [7]. Open VM Lite targets build 17763 and newer at the preflight level; that is **not** proof that VirtualMachinePlatform, HCS VM creation, HCN or WinNAT work on every such installation.

### Features and verification status

| Capability | Status |
| --- | --- |
| Native HCS VM creation/start with VirtualMachinePlatform | Observed on Windows 10 Pro 19045 and LTSC 2019 build 17763 |
| Debian 12 boot, serial login and clean cloud-init | Observed |
| Offline installation of staged Git/CIFS packages | Observed |
| Dedicated HCN network and authenticated SSH | Observed |
| Default outbound Internet; DNS and HTTPS | WinNAT observed on 19045; automatic HNS NAT on 17763 |
| Interactive Linux shell and remote commands | Observed |
| Standard Remote Explorer SSH alias and connection | Observed |
| VS Code CLI bootstrap extraction | Observed; full server setup pending |
| Persistent disk across stop/start, Internet after restart | Implemented; full smoke test pending |
| Host-directory SMB/CIFS mount and SSH port forwarding | Implemented; runtime verification pending |
| In-place Internet migration of older offline sandboxes | Implemented; runtime regression pending |
| Windows 10 Enterprise LTSC 2019 (17763) | Core networked runtime verified: boot, SSH, cloud-init done, Git, IPv4 and HTTPS |
| HNS-managed NAT and legacy HNS metadata lookup | Automatic fallback and legacy worker observed on LTSC 2019; broader compatibility remains experimental |
| Native one-command run | Fresh init, start and Bash observed on LTSC 2019; command-mode exit propagation implemented |
| Demand-committed RAM | 1024 MiB configured cap booted on LTSC 2019; per-VM working set/reclaim not benchmarked |
| Concurrent networked sandboxes, snapshots, live resizing | Not supported |

These are project runtime observations and implementation status, not independent performance benchmarks or a Microsoft compatibility certification. See [Release notes](RELEASE-NOTES.md) for development history and [User guide](USER-GUIDE.md) for everyday operation.

## Architecture

```mermaid
flowchart TB
    subgraph Windows["Windows host"]
        CLI["Open VM Lite (Rust CLI)"]
        Native["Native Windows preflight: token, RAM, OS, SCM, CPUID"]
        Host["Native host: IP Helper, WMI COM, Firewall COM"]
        HCS["HCS / ComputeCore.dll / vmcompute"]
        HCN["HCN / ComputeNetwork.dll / hns"]
        NAT["WinNAT + host network"]
        SSH["Windows OpenSSH / VS Code Remote - SSH"]
        CLI --> HCS
        CLI --> HCN
        CLI --> Native
        CLI --> Host
        Host --> NAT
        HCN --> NAT
        CLI --> SSH
    end
    subgraph Guest["Debian 12 VM — 1 vCPU, 256–2048 MiB"]
        NIC["Static NIC: allocated private guest IPv4"]
        S["OpenSSH Server"]
        Cloud["cloud-init / NoCloud"]
        Disk["Persistent linux.vhdx (ext4)"]
        Seed["Read-only CIDATA seed.iso"]
        Dev["/workspace, Git, tools, VS Code Server"]
        NIC --> S
        S --> Dev
        Seed --> Cloud
        Cloud --> Disk
        Disk --> Dev
    end
    HCS --> Disk
    HCS --> Seed
    HCN --> NIC
    SSH -->|SSH port 22| S
    NIC -->|default gateway .1| NAT
    NAT --> Internet["Internet via Windows connection"]
```

### Technical foundation

| Layer | Implementation |
| --- | --- |
| Hypervisor | Windows hypervisor, activated by VirtualMachinePlatform where supported |
| VM lifecycle | HCS 2.1 JSON configuration, native API handles and asynchronous operation completion [1–3] |
| Virtual hardware | UEFI, SCSI boot VHDX, read-only seed ISO, one virtual CPU, capped demand-committed RAM, optional COM1 |
| Networking | HCN 2.0 Internal + standalone WinNAT, or HNS-managed NAT network; verified endpoint and static IPv4 [4–6] |
| Guest | Debian 12 (Bookworm), amd64 generic kernel with Hyper-V drivers [8] |
| Provisioning | ISO9660/Joliet CIDATA volume, cloud-init NoCloud, systemd, local dpkg archives [9] |
| Authentication | Per-sandbox Ed25519 client and host identities; pinned known_hosts [10] |
| Host file sharing | Restricted Windows SMB share and Linux CIFS mount |
| Remote editor | Existing Microsoft Remote - SSH extension, standard OpenSSH config [11–13] |

HCS handles are managed with Rust RAII. The default persistent VM does not terminate when the CLI closes its handle. HCN resources are verified against recorded IDs, names, owners and network membership. Before restarting a stopped VM, only the recorded endpoint is recreated to avoid stale switch attachments.

The native Rust host layer configures only the verified management interface and named NAT. IP Helper APIs resolve the interface GUID, enumerate routes and configure the gateway. WMI COM accesses Windows diagnostic, WinNAT and SMB providers; firewall rules use INetFwPolicy2. HCN, WinNAT and legacy HNS read-only inventories run in bounded native child processes. Optional legacy HNS metadata uses dynamically resolved HNSCall. Worker failures are reported to the parent; the exact NetNat provider-load failure is cached for a CLI invocation. No host PowerShell process or embedded script is needed. The IP Helper-created gateway is an active configuration that is rechecked and restored at sandbox start; it is not assumed to survive a Windows reboot. HNS-managed gateways are verified, not readdressed. HCS preflight uses native token, OS, RAM, SCM and CPUID queries. The CLI still uses Windows OpenSSH and standard Windows account/ACL utilities. Optional deployment and smoke-test scripts are independent of the executable.

### Relationship to other approaches

| Approach | Execution model | Open VM Lite distinction |
| --- | --- | --- |
| WSL 2 | Managed Linux utility VM | No WSL distribution or WSL runtime dependency |
| Docker Desktop / Linux containers | Container engine backed by a Linux environment | Full Debian VM; no container engine required |
| Hyper-V Manager | Full VM management interface | Direct HCS/HCN calls; no Hyper-V PowerShell module or VMMS dependency requested |
| QEMU | VM emulator/virtualizer | No QEMU runtime; qemu-img is used only in offline image preparation |
| Codespaces | Cloud-hosted remote development | Local VM using existing hardware and ordinary Remote - SSH |

No comparative RAM, startup-time or performance advantage is claimed without a controlled benchmark.

## System requirements

| Requirement | Details |
| --- | --- |
| Windows | x64; preflight requires build 17763 or newer; core runtime observed on builds 19045 and 17763 |
| CPU | Hardware virtualization enabled in firmware, supported Windows hypervisor |
| Host services | Host Compute Service (vmcompute); Host Network Service (hns) for networking |
| Optional features | VirtualMachinePlatform and Windows OpenSSH Client |
| Permissions | Elevated PowerShell for HCS lifecycle, HCN/WinNAT and SMB setup |
| Guest RAM | 256–2048 MiB; default 512 MiB |
| Guest vCPU | Fixed at 1 |
| Available host RAM | At least min(configured cap, 512 MiB) + 1152 MiB at creation/start; available Windows commit capacity must cover cap + 1152 MiB |
| Storage | Space for the base VHDX, per-sandbox copy, guest writes and development tools |
| Editor | Compatible VS Code client and Microsoft Remote - SSH extension (optional) |

The default release image is approximately 1.55 GiB on disk with 3 GiB virtual capacity. Plan extra storage for updates, editors and build caches. Microsoft documents at least 1 GB RAM for Remote SSH and recommends 2 GB [11]. For lightweight terminal usage start with 512 MiB; for VS Code prefer 1024–2048 MiB when the host has sufficient free RAM. Large language servers, compilers and dependencies may exceed the current image or memory limits.

No Windows Hypervisor Platform feature, full Hyper-V management tools, WSL, Docker, Node.js or Python installation is requested for the Windows runtime. Windows system virtualization services are still mandatory.

## Download

Download from [GitHub Releases — v1.0.0](https://github.com/hdsme/open-vm-lite/releases/tag/v1.0.0):

| Artifact | Description |
| --- | --- |
| [Portable ZIP](https://github.com/hdsme/open-vm-lite/releases/download/v1.0.0/open-vm-lite-v1.0.0-windows-x64-portable.zip) | EXE, README, USER-GUIDE.md, release notes and host helper scripts |
| [open-vm-lite.exe](https://github.com/hdsme/open-vm-lite/releases/download/v1.0.0/open-vm-lite.exe) | Standalone Windows x64 CLI |
| [debian12.vhdx](https://github.com/hdsme/open-vm-lite/releases/download/v1.0.0/debian12.vhdx) | Prepared Debian guest image; separate download |
| [SHA256SUMS-windows.txt](https://github.com/hdsme/open-vm-lite/releases/download/v1.0.0/SHA256SUMS-windows.txt) | Windows artifact checksums |

Extract the ZIP and place the VHDX next to the executable. Verify downloads before use:

```powershell
Get-FileHash .\open-vm-lite.exe -Algorithm SHA256
Get-Content .\SHA256SUMS-windows.txt
Get-FileHash .\debian12.vhdx -Algorithm SHA256
```

Expected SHA-256 of the pinned published guest image:

```text
f35128f99276bc4201e89e2f312d0be06581bbce60764a905b7326b712570368
```

Compare the EXE or ZIP hash with the corresponding release checksum. The Windows EXE is not Authenticode signed. The source commit and workflow run in the release notes identify the actual build because Windows assets may be refreshed under the same version tag.

## Quick start

### Start with one native command

Put the current executable and the verified Debian image in the same directory, open Windows PowerShell as Administrator, and run:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite run --memory 1024
```

This initializes only if state is missing, starts the VM if needed, verifies SSH and provisioning, then opens Bash in /workspace. On a prepared host, no deployment script or VS Code registration is required. Use the same home each time; omit --memory after initialization to retain the saved cap.

```powershell
.\open-vm-lite.exe --home .\OpenVMLite run
.\open-vm-lite.exe --home .\OpenVMLite run -- git --version
.\open-vm-lite.exe --home .\OpenVMLite stop
```

Use the [one-time host setup](USER-GUIDE.md#2-prepare-windows-once) if VirtualMachinePlatform, the hypervisor or OpenSSH is missing. For a complete command-by-command walkthrough see [USER-GUIDE.md](USER-GUIDE.md).

### One-command deployment

Download [deploy.ps1](https://github.com/hdsme/open-vm-lite/releases/download/v1.0.0/deploy.ps1) or extract it from the portable ZIP. Place it with `open-vm-lite.exe` and `debian12.vhdx` in the same directory. Run Windows PowerShell as Administrator:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\deploy.ps1
```

The script prepares VirtualMachinePlatform and OpenSSH when required, starts host services, initializes or resumes `OpenVMLite/`, starts the guest, verifies SSH/provisioning/Internet and attempts optional Remote SSH registration; an SSH config failure is a warning, not a failed VM deployment. If a restart is required, it exits 3010; restart manually and rerun. It never deletes state or forces shutdown. Every new `init` automatically enables local serial login and saves credentials without printing the password. New serial credentials are saved to the ACL-restricted `OpenVMLite/account.txt` before boot; this file contains a plaintext local serial password, not an SSH password. Keep it private and out of version control. Use the matching updated executable with automatic account.txt creation. An existing VM without account.txt is reused without resetting or reissuing the old password.

On the verified LTSC 2019 host, default Auto successfully selected HNS NAT. Use Auto for a fresh sandbox on a host without competing NAT workloads. Explicit Offline, HnsNat and ConsoleOnly remain useful for diagnostics; HnsNat also supports a stopped offline migration. Default Auto reuses an existing backend. For a new VM, it prefers WinNAT and tries experimental HNS NAT only for the known NetNat provider-load HRESULT 0x80041013. Explicit -Network WinNat disables fallback. Other errors fail closed; there is no silent offline fallback. Use `-Memory 1024` for a fresh editor VM if the host has sufficient RAM, `-SkipCode` to skip registration, or `-OpenShell` to enter the guest after checks. `-HomePath` selects another state directory. The core HNS NAT path is verified on the tested LTSC host; this is not a universal compatibility guarantee.

### 1. Verify the host

Open **Windows PowerShell as Administrator** in the extracted directory.

```powershell
.\open-vm-lite.exe doctor
.\open-vm-lite.exe hcs-check
```

Check that the hypervisor is active, vmcompute is running, hns is running for networked mode, OpenSSH is available and administrator is true.

If required, inspect the supplied helper before running it:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\enable-host.ps1
```

It enables VirtualMachinePlatform and OpenSSH Client where necessary and sets hypervisorlaunchtype to auto. It does not enable Hyper-V-All, WHP, WSL or Containers. Save work and restart Windows if a reboot is required. Rerun doctor and hcs-check. If the feature is unavailable on the host build, stop and investigate rather than installing unrelated virtualization features.

### 2. Initialize a sandbox (manual alternative to run/deploy)

For a fresh sandbox only. Reuse the same state home used by run/deploy; if state.json already exists, skip init. Start the existing HNS and vmcompute services if needed.

```powershell
$vmHome = Join-Path (Get-Location).Path "OpenVMLite"

.\open-vm-lite.exe --home $vmHome init --memory 512
```

Internet is enabled by default. The command copies the original image into the sandbox state directory and creates SSH keys and a seed ISO. For an explicit source image use `init --image D:\Images\debian12.vhdx`. Local serial credentials are automatically saved to account.txt in the protected state directory. Choose `--memory 1024` for VS Code if host resources permit.

An existing nonempty state directory is never overwritten. Use the same `--home` for subsequent commands. PowerShell's automatic `$HOME` variable is read-only: use `$vmHome` instead.

### 3. Boot and verify

```powershell
.\open-vm-lite.exe --home $vmHome start --boot-timeout 90
.\open-vm-lite.exe --home $vmHome stats
.\open-vm-lite.exe --home $vmHome exec uname -a
.\open-vm-lite.exe --home $vmHome exec git --version
.\open-vm-lite.exe --home $vmHome exec curl -I --max-time 20 https://update.code.visualstudio.com/
```

The first boot installs the staged packages and completes cloud-init. The normal start command waits for authenticated SSH and provisioning (up to 720 seconds, after optional boot-log observation). A running HCS VM alone is not evidence of a ready Linux environment.

### 4. Open the Linux shell

```powershell
.\open-vm-lite.exe --home $vmHome shell
```

The shell starts in `/workspace` as `developer`, with passwordless sudo. For example:

```bash
whoami
pwd
git --version
sudo apt-get update
```

Use `exit` to leave the SSH shell without stopping the VM.

### 5. Stop or clean up

```powershell
.\open-vm-lite.exe --home $vmHome stop
.\open-vm-lite.exe --home $vmHome down
```

Both retain the disk and keys. Stop gracefully shuts down the guest and removes session-only SMB shares. Down additionally removes the owned NAT and HCN network/endpoint. Force is an explicit emergency option that may lose unsaved data.

### LTSC networking diagnostics

The read-only HCN, WinNAT and legacy HNS inventories run in separate native CLI workers with bounded output and timeouts (30, 45 and 20 seconds respectively). A worker crash is reported as an exit status instead of terminating the parent. The exact NetNat provider-load failure 0x80041013 is cached for the current command, so the HNS fallback does not repeatedly query a broken CIM provider. Other errors still fail closed; this does not repair the Windows provider or guarantee Internet connectivity. Network ownership and conflict checks remain mandatory.

Console-only VMs have no virtual NIC. Debian may wait for systemd-networkd-wait-online during the first boot of the existing image. New console-only seeds mask the wait-online unit during cloud-init's final commands for later boots; this cannot bypass the initial wait before those commands execute. For an existing console-only VM, log in and run sudo systemctl mask systemd-networkd-wait-online.service. Do not apply that workaround to a normal networked VM. Missing regulatory.db Wi-Fi firmware is unrelated to the virtual NIC.

## Native one-command runner

After VirtualMachinePlatform and OpenSSH are installed and the hypervisor is active, open an elevated terminal. The native CLI starts existing HNS/vmcompute services as needed, without enabling Windows features, modifying startup policy or rebooting:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite run --memory 1024
.\open-vm-lite.exe --home .\OpenVMLite run -- ls -la
.\open-vm-lite.exe --home .\OpenVMLite run
```

Run initializes only when state is absent; otherwise it reuses the recorded disk, network and RAM cap. Existing settings cannot be silently changed by run. Bash starts in /workspace, exit leaves the VM running, and command mode propagates the SSH/guest exit code. Console-only run opens COM1 and does not support remote command arguments. No VS Code or PowerShell registration is required for ordinary CLI use. Use deploy.ps1 once if Windows prerequisites are missing.

A previous NAT instance may still block a new sandbox: Windows WinNAT supports one standalone internal NAT prefix. Run first reuses an existing VM rather than creating another network; for a different VM use network-doctor to inspect the conflict and down with the original owner's --home. No foreign NAT is automatically removed or adopted. Simultaneous Internet-enabled VMs and shared NAT are not implemented.

```powershell
.\open-vm-lite.exe network-doctor
.\open-vm-lite.exe --home "C:\path\to\original\OpenVMLite" down
```

## Memory allocation

`init --memory 1024` sets the maximum guest-visible RAM to 1024 MiB, not a request to pin 1 GiB of physical host RAM at startup. Persistent VM creation now uses HCS schema 2.1 with AllowOvercommit and EnableDeferredCommit. Pages are backed by Windows virtual memory and charged on access. The host preflight reserves 1152 MiB plus an estimated boot budget of min(cap, 512 MiB), and separately checks available Windows commit capacity for the full cap plus reserve. This is a conservative admission heuristic, not a guaranteed working-set size.

This is demand-committed backing, not Hyper-V Dynamic Memory ballooning or WSL autoMemoryReclaim. The guest may touch all configured pages, host virtualization overhead is additional, and physical RAM can remain resident after Linux frees memory. Pagefile pressure can reduce performance. Do not disable the pagefile. Existing running VMs keep their current backing until stopped and recreated by start. The diagnostic hcs-probe retains its known physical-memory baseline; hcs-diagnose includes a separate deferred-memory profile. No unsupported-memory fallback is silent. The demand-commit configuration booted a networked 1024 MiB guest on build 17763. Controlled idle/load/release measurements, per-VM attribution and a current 22H2 regression remain required.

References: [HCS memory schema](https://learn.microsoft.com/en-us/virtualization/api/hcs/schemareference) and [HCN network enumeration](https://learn.microsoft.com/en-us/virtualization/api/hcn/reference/hcnenumeratenetworks).

## Networking and Internet

| Setting | Value |
| --- | --- |
| HCN network type | Internal (WinNAT/offline) or NAT (HNS-managed) |
| Subnet | Automatically selected private /24; persisted in state.json |
| Windows management IP / gateway | Allocated subnet + 1 |
| Debian guest IP | Allocated subnet + 2 |
| Guest MAC | 00:15:5D:7A:23:02 |
| DNS | 1.1.1.1, 9.9.9.9 |
| SSH | TCP 22 |
| Default Internet | Enabled (prefer WinNAT; known provider-load error can select experimental HNS NAT) |

| Initialization option | Behavior |
| --- | --- |
| `init` | Automatic subnet and NAT backend, outbound Internet |
| `init --win-nat` | Require standalone WinNAT, no HNS fallback |
| `init --internet` | Same as default; retained for compatibility |
| `init --offline` | Private SSH network without configured NAT/default route |
| `init --hns-nat` | Experimental HCN NAT network managed by HNS, not standalone NetNat CIM |
| `init --console-only` | No NIC; serial access only |

WinNAT provides outbound access through the host connection [6]. Open VM Lite does not impose an application-level domain allowlist or outbound port filter. It does not automatically inherit host HTTP proxies, private DNS or all VPN policies. Host firewalls and network policies still apply. No inbound Internet port is published automatically. IPv6 Internet access is not configured.

New sandboxes prefer the legacy 192.168.230.0/24 only when it is free. Otherwise the allocator scans private /24 candidates within 172.16/12, 192.168/16 and 10/8, avoiding host routes, assigned addresses, HCN subnets and, for Internet-enabled guests, readable standalone NAT prefixes. The private subnet is not the host LAN subnet; it is persisted once at init. The seed, HCN endpoint, known_hosts, SSH config and firewall use the allocated addresses. Old state files without a subnet retain 192.168.230.0/24. Existing disks are never automatically readdressed. Start rechecks host conflicts and refuses to change foreign networking. Selection is not an exclusive reservation before start, so concurrent init/start is unsupported. Windows may still allow only one standalone NAT; foreign NAT/ICS configurations remain refused. Multiple simultaneous Internet-enabled sandboxes are not promised. Even offline mode is not a hardened network isolation boundary for hostile guests.

### Enable Internet for an existing offline sandbox

Run elevated with the same state directory:

```powershell
.\open-vm-lite.exe --home $vmHome internet
.\open-vm-lite.exe --home $vmHome exec ip -4 route
.\open-vm-lite.exe --home $vmHome exec getent ahostsv4 github.com
.\open-vm-lite.exe --home $vmHome exec curl -I --max-time 20 https://github.com/
```

The migration creates/reuses the named NAT, records its ownership and configures the guest's exact-MAC systemd-networkd file with a gateway and DNS. It applies routing and DNS live without restarting the SSH NIC, preserving the disk, seed and keys. If it fails, resolve the reported problem and retry; no reinitialization is required. Persistence is designed for reboot but still needs runtime verification.

### Windows LTSC 2019 compatibility

The initial Windows 10 LTSC 2019 experiments booted a Linux kernel but could not finish network initialization: the modern management adapter metadata was missing, and NetNat CIM failed with 0x80041013. The current code queries detailed HCN metadata, uses a separate read-only legacy HNS worker for the verified management interface when required, and caches the known NetNat provider failure for the invocation. HCN and WinNAT read-only inventory calls are also isolated.

On December 12, 2026, baseline commit a9b84e5 successfully initialized and booted a fresh 1024 MiB HNS-managed NAT guest on build 17763. Use the native runner on a host without competing NAT workloads:

```powershell
.\open-vm-lite.exe --home .\OpenVMLite run --memory 1024
```

The expected provider warning can remain: HNS NAT bypasses the broken standalone NetNat CIM provider, rather than repairing it. The observed HNS NAT guest reached authenticated Bash, completed cloud-init and obtained HTTP/2 200 from github.com. See [runtime validation](#runtime-validation).

For a separately initialized offline sandbox, the following migration is implemented but not yet independently verified end-to-end on LTSC 2019:

```powershell
.\open-vm-lite.exe --home $vmHome stop
.\open-vm-lite.exe --home $vmHome internet --hns-nat
.\open-vm-lite.exe --home $vmHome exec ip -4 route
.\open-vm-lite.exe --home $vmHome exec curl -I --max-time 20 https://github.com/
```

The migration requires a stopped VM with no session mounts, preserves disk/seed/keys and replaces only the recorded offline network. Existing standalone WinNAT guests cannot switch directly to HNS NAT. A failed migration attempts verified cleanup only when stopped; inspect an uncertain state rather than deleting resources manually. HNS-managed NAT verifies its gateway and never creates a separate WinNAT instance. Foreign HCN NAT/ICS networks and overlapping routes remain protected; if NetNat CIM is unavailable, independent standalone NAT instances cannot be enumerated. Do not use this fallback alongside other NAT workloads, copy system DLLs, reset WMI or enable full Hyper-V as a workaround. See [networking troubleshooting](USER-GUIDE.md#12-troubleshooting).

### Forward development ports

For a service listening on guest port 3000:

```powershell
.\open-vm-lite.exe --home $vmHome forward 3000 3000
```

Access http://127.0.0.1:3000 from Windows. The SSH tunnel binds only host loopback; keep the forwarding command running. VS Code's Ports view is also available after a successful Remote SSH session.

## VS Code Remote Explorer

Open VM Lite integrates with Microsoft's existing [Remote - SSH](https://marketplace.visualstudio.com/items?itemName=ms-vscode-remote.remote-ssh) extension [11–13]. It does not require a custom extension, custom remote authority or a modified VS Code distribution.

### Register and connect

Start the VM in elevated PowerShell first. In normal PowerShell under the same Windows account as VS Code:

```powershell
$vmHome = Join-Path (Get-Location).Path "OpenVMLite"
code --install-extension ms-vscode-remote.remote-ssh

.\open-vm-lite.exe --home $vmHome code
$registration = .\open-vm-lite.exe --home $vmHome code --status | ConvertFrom-Json
ssh $registration.alias
```

The default alias is registered in `%USERPROFILE%\.ssh\config` when available. Without --alias, code reuses an existing owned registration or chooses a collision-free name (open-vm-lite, then a VM-ID-based alias). Open **Remote Explorer → SSH**, refresh and select the alias printed by code or code --status. Connect in the current or a new window, then open `/workspace`. Alternatively:

```powershell
.\open-vm-lite.exe --home $vmHome code --open
```

The command checks the VS Code CLI and Remote - SSH installation and requests a new window at `/workspace`. This is equivalent to requesting:

```powershell
code --new-window --remote "ssh-remote+$($registration.alias)" /workspace
```

Use the same Windows account and actual registered alias throughout. If the editor uses a custom `remote.SSH.configFile`, reset it to the default or register against that absolute path with `code --config`. Automatic aliases never replace an unmanaged alias or another VM’s block. Explicit --alias remains strict, and --unregister without an alias selects the owned block only; specify an alias if multiple blocks belong to this VM.

```powershell
.\open-vm-lite.exe --home $vmHome code --alias debian-dev
.\open-vm-lite.exe --home $vmHome code --alias debian-dev --unregister
```

Registration is idempotent and scoped by sandbox ownership. It preserves unrelated config text and existing Windows file ACLs, refuses explicit duplicate aliases or foreign owners, and does not edit VS Code settings. Included files are not recursively checked for duplicates; complex Include/Match/wildcard rules require verification with `ssh -G open-vm-lite`.

### VS Code settings

Normal Internet-enabled guest:

```json
{
  "remote.SSH.localServerDownload": "auto",
  "remote.SSH.remotePlatform": {
    "open-vm-lite": "linux"
  }
}
```

For offline guests or faster Windows-side downloads, set `"remote.SSH.localServerDownload": "always"`. VS Code can transfer a server archive via SSH [12]. Use a VS Code client compatible with the Windows host and a guest that satisfies the Linux prerequisites [13].

The SSH alias can appear and authenticate before server installation is complete. Once VS Code Server starts, the editor can run its terminal, workspace extensions, debuggers and language servers remotely. Lifecycle management remains in Open VM Lite; the stock Remote Explorer cannot start/stop the VM for you.

## Mount Windows directories

Create a dedicated non-administrator Windows account with NTFS access only to the intended directory. In elevated PowerShell:

```powershell
.\open-vm-lite.exe --home $vmHome mount D:\Projects\app /workspace --account "COMPUTER\sandboxshare"

.\open-vm-lite.exe --home $vmHome unmount /workspace
```

Replace COMPUTER and sandboxshare with the actual local computer/account. For a read-only mount add `--readonly`. The mount uses an encrypted SMB share and CIFS, with a scoped inbound SMB firewall rule. The guest prompts for the SMB password; the CLI does not save it.

Targets must be /workspace or permitted descendants of /workspace or /mnt. Mounting over /workspace hides its existing files until unmounted. Shares are session-only and are removed by stop/down. If the guest shuts down externally, clear recorded stale mounts using unmount before remounting. SMB shares are not inherently bound to a single network interface. Keep dependencies, compiler caches, Python virtual environments and VS Code Server on the Linux ext4 filesystem when possible; CIFS metadata and file watching differ from native Linux.

## Serial console and recovery

```powershell
.\open-vm-lite.exe --home $vmHome start --no-wait
.\open-vm-lite.exe --home $vmHome console --seconds 90
.\open-vm-lite.exe --home $vmHome console --interactive
```

The console uses the VM's COM1 named pipe. Interactive mode requires a local guest login; press Enter at the prompt. For newly initialized VMs, use developer and the random password saved in account.txt. Older VMs retain their original credentials. Ctrl+] detaches without stopping the VM. SSH password authentication remains disabled. If SSH is available, `shell --recovery` connects with pinned keys even if provisioning has failed.

For a completely network-free diagnostic environment:

```powershell
$consoleHome = "$env:LOCALAPPDATA\OpenVMLite-Console"
.\open-vm-lite.exe --home $consoleHome init --console-only --memory 512
.\open-vm-lite.exe --home $consoleHome shell
.\open-vm-lite.exe --home $consoleHome stop
```

Console-only mode also automatically saves serial credentials. No SSH, exec, forward, mount or Remote Explorer support in this mode.

## CLI reference

Run `open-vm-lite.exe --help` or `open-vm-lite.exe <command> --help` for authoritative option details. The global `--home <path>` or `OPEN_VM_LITE_HOME` selects the sandbox.

| Command | Description |
| --- | --- |
| `doctor` | Inspect host OS, hypervisor, memory, services and privileges |
| `hcs-check` | Check native API availability |
| `init` | Import VHDX and generate per-sandbox state/keys/seed |
| `start` | Start VM; wait for guest readiness by default |
| `stop [--force]` | Stop guest; remove session shares |
| `down [--force]` | Stop and remove owned networking/shares, retain disk |
| `stats` | HCS VM state and memory properties |
| `shell [--recovery]` | Interactive Linux shell; serial in console-only mode |
| `exec <command> [args...]` | Execute Linux command from /workspace |
| `internet [--hns-nat]` | Enable Internet; explicit experimental HNS migration for a stopped offline guest |
| `network-info` | Inspect recorded HCN network and endpoint |
| `console [--seconds N] [--interactive]` | COM1 logs or interactive serial |
| `run [--memory N] [-- command args...]` | Initialize if needed, start, and enter Bash or execute a Linux command |
| `network-doctor` | Read-only inventory of HCN networks and WinNAT; provider errors are explicit |
| `code` | Register/reuse a collision-free Remote SSH alias |
| `code --open` | Register and request remote VS Code window |
| `code --status` | Read registration metadata as JSON |
| `code --unregister` | Remove this sandbox's managed alias |
| `forward <host> <guest>` | Loopback-only SSH tunnel |
| `mount <source> <target> --account <account>` | Export host directory and mount with CIFS |
| `unmount <target>` | Unmount and remove owned share |
| `hcs-schema [--console-only]` | Print example HCS/HCN JSON without creating resources |
| `hcs-probe` | Disposable HCS VM capability probe |
| `hcs-diagnose` | Create-only capability matrix using a disposable disk |

Important start flags:

- `--no-wait`: return after HCS start without waiting for guest readiness.
- `--boot-timeout N`: observe COM1 output (0 disables; maximum 300 seconds).
- `--foreground`: compatibility mode, hold the HCS handle in the terminal; closing the last handle may forcibly terminate the VM.
- `--no-serial`: omit COM1 for networked compatibility tests; incompatible with boot-log observation.

At present shell, exec and forward check/start HCS before connecting, even if the guest is already running, so use elevated PowerShell. For normal unprivileged coding after the VM is started, use ordinary SSH with the registered alias or VS Code directly. Code registration itself does not require HCS lifecycle access.

## State, persistence and removal

Default state directory: an existing `OpenVMLite` beside the executable is reused, otherwise `%LOCALAPPDATA%\OpenVMLite-HCS`. If both contain state, explicitly select --home. Fresh CLI init/run defaults to LocalAppData unless --home or OPEN_VM_LITE_HOME is set.

```text
OpenVMLite-HCS/
  state.json         # VM identity, RAM, network IDs, mounts
  account.txt        # secret local serial credentials
  linux.vhdx         # writable guest disk
  seed.iso           # read-only NoCloud provisioning data
  id_ed25519         # private client key
  id_ed25519.pub     # client public key
  host_ed25519.pub   # guest host public key
  known_hosts        # pinned guest host identity
```

Guest files live on linux.vhdx unless mounted from the host. The original downloaded image remains unchanged. The state directory is restricted to the initializing Windows account and SYSTEM. The seed includes the guest private host key and local serial password for newly initialized VMs; the standalone guest private key is removed after seed creation.

To update Open VM Lite, replace the EXE after verifying its checksum and use the same state directory. Updating the binary does not regenerate the existing disk or seed. For backup, first stop the VM gracefully and securely copy the state directory including keys; no dedicated snapshot or restore command is implemented.

To **permanently remove** a sandbox, close remote sessions, unregister any managed aliases using the same alias/config options originally used, then run down. Only delete the state directory if down succeeded and the guest data is no longer needed:

```powershell
.\open-vm-lite.exe --home $vmHome code --unregister
if ($LASTEXITCODE -ne 0) { throw "Inspect SSH registration before removal" }

.\open-vm-lite.exe --home $vmHome down
if ($LASTEXITCODE -ne 0) { throw "Do not delete a live or uncleaned sandbox" }

# Destructive: removes the sandbox disk, workspace, seed and keys.
Remove-Item -LiteralPath $vmHome -Recurse -Force
```

Do not use this procedure to delete the original VHDX or unrelated Windows network resources. For a failed partial init, inspect and preserve/rename the directory before retrying. Skip SSH unregister for console-only VMs; if multiple managed aliases exist, unregister each explicitly with its original config.

## Security and limitations

- SSH uses per-sandbox Ed25519 keys, strict host-key verification and disabled agent forwarding. Root/password SSH login is disabled; the developer account can use sudo.
- Protect private keys and the seed ISO. Never share serial credentials, seed contents or VS Code connection tokens in logs.
- Trust the downloaded guest image, executable and code executed within the guest. A VM boundary alone is not a guarantee of containment; this project is not an audited security sandbox.
- Internet access is on by default; use offline/console-only modes for restricted workflows. The guest can potentially reach host/LAN services subject to routing and host policy.
- No inbound Internet publishing by default. SSH forwarding binds to loopback; SMB sharing is explicit and scoped.
- Automatically allocated private subnet, static guest IPv4, one vCPU and a 256–2048 MiB RAM cap. No guaranteed concurrent Internet-enabled VMs, live resize, disk quota, snapshots or idle shutdown.
- Do not run lifecycle commands concurrently. Do not manually reset HNS or remove foreign WinNAT instances.
- HCS/HCN and guest compatibility vary by OS build; the observed LTSC 2019 configuration is not a universal certification. Windows support/security lifecycle and editor compatibility must be evaluated separately.

## Troubleshooting

### Windows error 206: launch Windows PowerShell

The older host helper was passed entirely through -EncodedCommand. A script of 13,846 characters became 36,924 Base64 characters (UTF-16LE), exceeding the 32,767 UTF-16 code-unit CreateProcessW command-line limit even before other arguments. The current implementation removes the embedded host script entirely and uses native Windows APIs from Rust. Replace the EXE with the matching updated build; enabling long paths, renaming the VHDX or rebuilding the image is not required for this fix. Other preflight failures, including insufficient RAM and HCN/WinNAT provider errors, are separate issues.


### HCS access denied: 0x8037011B

Run doctor, verify administrator=true and retry lifecycle commands in elevated PowerShell. This HRESULT indicates insufficient HCS privileges [14], not a DNS or Linux error. If the VM is running, direct SSH and VS Code can be used from a normal terminal.

### HCS create or endpoint failures

For ERROR_NOT_CAPABLE (0x80070307) or HCN_E_ENDPOINT_ALREADY_ATTACHED (0x803B0014), update the executable, stop the VM and inspect its recorded network before retrying:

```powershell
.\open-vm-lite.exe --home $vmHome network-info
.\open-vm-lite.exe --home $vmHome hcs-diagnose
```

The diagnostic tests create-only profiles for baseline, COM1, ISO, verified NIC, legacy CPU scheduling, foreground and persistence using disposable resources. It never boots the diagnostic disk or changes the original VHDX. Separate endpoint IDs avoid diagnostic attachment collisions. A cleanup failure retains affected diagnostic files/IDs for inspection.

Earlier Windows 19045 logs isolated unsupported legacy CPU scheduling and reused endpoint attachments; both were addressed in the default schema and stopped-VM endpoint lifecycle. If foreground-only creation succeeds, try `start --foreground --boot-timeout 90`; keep its terminal open and use graceful stop. If serial is the only blocker, try `start --foreground --no-serial` in networked mode.

### Network or Internet failure

```powershell
.\open-vm-lite.exe --home $vmHome network-info
.\open-vm-lite.exe network-doctor
Get-NetAdapter -IncludeHidden
Get-NetRoute -AddressFamily IPv4
$info = .\open-vm-lite.exe --home $vmHome network-info | ConvertFrom-Json
Test-NetConnection $info.guest_ip -Port 22
.\open-vm-lite.exe --home $vmHome exec ip -4 route
.\open-vm-lite.exe --home $vmHome exec getent ahostsv4 github.com
.\open-vm-lite.exe --home $vmHome exec curl -I --max-time 20 https://github.com/
```

Use the generated alias only after registration; otherwise run the equivalent commands through exec. If an overlapping route is reported, inspect the named adapter/index. Open VM Lite identifies its own adapter through the HCN management InterfaceGuid, not a potentially truncated friendly name. Resolve conflicts without deleting other applications' NAT or routes. Use --offline for a new sandbox if Internet NAT is unavailable.

For `/bin/sh: set: Illegal option -` during Internet migration, upgrade to the LF-normalizing executable and rerun internet. Windows CRLF shell script compatibility is regression-tested. Host NAT may already exist; the command reuses it.

### SSH works but cloud-init is not ready

Use serial console or `shell --recovery` and inspect:

```bash
sudo cloud-init status --long
sudo cloud-init schema --system
sudo journalctl -u codesandbox-firstboot.service -b --no-pager -n 100
sudo journalctl -u cloud-final.service -b --no-pager -n 100
df -h /
ip -br addr
```

Older seeds had a sudo-schema issue and APT could fail on staged archives with "Pathname to install is not absolute". New init embeds a schema-correct sudo rule and a direct dpkg installer. The released image is reused. For an older running guest, first verify the package installation:

```bash
sudo dpkg -i /usr/local/share/codesandbox/packages/*.deb
git --version
/sbin/mount.cifs -V
sudo dpkg --audit
```

Only if all commands succeed and the audit output is empty:

```bash
sudo mkdir -p /var/lib/codesandbox
sudo touch /var/lib/codesandbox/packages-ready
sudo systemctl reset-failed codesandbox-firstboot.service cloud-final.service
sudo systemctl start cloud-final.service
sudo cloud-init status --long
```

Do not create the readiness marker if package installation fails. Do not reset cloud-init or regenerate host keys just to clear an old schema warning.

### VS Code Server download is slow or stuck

A successful small HTTPS request does not prove that a large CDN download is fast. The editor may download a CLI bootstrap and then the full server separately. Open **Remote-SSH: Show Log** or the Remote - SSH Output panel. From another PowerShell terminal:

```powershell
ssh open-vm-lite "tail -n 100 ~/.vscode-server/.cli.*.log"
ssh open-vm-lite "ps aux | grep -E 'wget|curl|tar|vscode|node'"
ssh open-vm-lite "du -ah ~/.vscode-server 2>/dev/null | sort -h | tail -20"
ssh open-vm-lite free -m
ssh open-vm-lite df -h /
```

Compare a download URL copied from the actual log on Windows and the guest:

```powershell
$url = Read-Host "Paste the actual VS Code download URL from the log"
curl.exe -4 -L --max-time 30 -o NUL $url
ssh open-vm-lite curl -4 -L --max-time 30 -o /dev/null $url
```

A 30-second timeout is expected for an incomplete large download; compare transferred bytes and speed. If local download is faster, use remote.SSH.localServerDownload=always. If both are slow, investigate CDN connectivity. If both are fast, inspect extraction, disk space, memory and server logs. Consider **Remote-SSH: Kill VS Code Server on Host...** after closing remote sessions when a stale installation needs resetting [15]. Avoid deleting the whole server directory before inspecting logs.

## Build from source

On Windows x64 with Rust 1.85+ and Visual Studio C++ Build Tools / Windows SDK:

```powershell
git clone https://github.com/hdsme/open-vm-lite.git
cd open-vm-lite
rustup target add x86_64-pc-windows-msvc
rustup component add rustfmt clippy
cargo fmt --all -- --check
cargo clippy --locked --all-targets --target x86_64-pc-windows-msvc -- -D warnings
cargo test --locked --target x86_64-pc-windows-msvc
cargo build --release --locked --target x86_64-pc-windows-msvc
```

The executable is at `target/x86_64-pc-windows-msvc/release/open-vm-lite.exe` with the default Cargo target directory. The repository config sets static CRT linkage and one build job. Linux builds are useful for CLI/schema/unit tests but cannot run the Windows HCS backend. A Windows MSVC linker and system libraries are necessary to produce the actual release EXE.

### Source layout

```text
src/
  main.rs           # CLI, state, initialization, SSH and mount orchestration
  runtime.rs        # VM lifecycle, networking, diagnostics
  host/             # native Windows system, IP Helper, HNS, WMI COM and firewall
  seed.rs           # NoCloud ISO9660/Joliet generation
  vscode.rs         # managed SSH config and editor launch
  hcs/              # native HCS, HCN, serial console and VM disk ACL
guest/              # pinned image/package manifests, provisioning scripts
scripts/            # host setup, image builder, smoke and regression tests
.github/workflows/  # build/test/package/release
```

## Guest image provenance

The released disk is derived from Debian's official generic amd64 cloud image, build **20261209-2687** [8]. It uses the generic Linux kernel rather than a container filesystem. The image contains OpenSSH, curl, wget, cloud-init and systemd; Git and CIFS dependencies are staged for offline first-boot installation. New seeds override the legacy first-boot installer with direct dpkg and validate package readiness before reporting the guest ready.

- Source URL and SHA-512: [guest/debian12-source.json](guest/debian12-source.json)
- Pinned package URLs, versions and checksums: [guest/debian12-packages.json](guest/debian12-packages.json)
- First-boot installer: [guest/firstboot.sh](guest/firstboot.sh)
- Internet migration: [guest/enable-internet.sh](guest/enable-internet.sh)

The rootless Linux image builder verifies source/archive hashes, extracts the GPT root partition, stages files into ext4, checks the filesystem, converts to dynamic VHDX and compares image contents. It requires Python 3.11+, qemu-img, debugfs/e2fsck and curl if a verified cache is unavailable. No runtime QEMU dependency is introduced.

```bash
python3 scripts/build-release-image.py --output dist/debian12.vhdx \
  --cached-image artifacts/debian-12-generic-amd64.qcow2 \
  --cached-packages /path/to/verified-debs
```

The existing release image is not rebuilt by Windows CI. Rebuilding from current source may produce different image bytes; verify the new image separately. Debian packages retain their own licenses.

## Testing and releases

### Automated checks

The Windows CI builds the MSVC target, runs formatting, Clippy, Rust tests, HCS/HCN schema checks, optional deployment-script parsing, native Windows API/WMI query tests, doctor JSON smoke test, Rust route/NAT/legacy HNS ownership regressions and CLI help checks. Linux CI runs guest installer regressions. The optional HCS runtime probe requires a suitable hypervisor-capable Windows runner; passing static checks does not establish runtime compatibility.

### Runtime validation

#### Observed LTSC 2019 baseline — December 12, 2026

| Item | Recorded evidence |
| --- | --- |
| Source baseline | [a9b84e5](https://github.com/hdsme/open-vm-lite/commit/a9b84e5) |
| Host | Windows 10 Enterprise LTSC 2019 x64, build 17763; Intel Core i5-7200U, 4 logical processors |
| Virtualization | Active Windows hypervisor, VirtualMachinePlatform, vmcompute/hns; no full Hyper-V management tools |
| Guest | Prepared Debian 12 VHDX, 1 vCPU, configured 1024 MiB demand-commit RAM |
| Network | Auto -> HNS NAT on NetNat 0x80041013; allocated 192.168.230.0/24, host .1, guest .2 |
| Boot | Native run reached developer@open-vm-lite:/workspace via authenticated SSH |
| Provisioning | cloud-init status: done; DataSourceNoCloud [seed=/dev/sr0][dsmode=net] |
| Toolchain | git version 2.39.5 |
| IPv4 | ping 8.8.8.8: 3/3 replies, 0% loss, 26.330 ms mean RTT |
| HTTPS | curl -I --max-time 15 https://github.com: HTTP/2 200 |

These observations come from the maintainer's Windows/guest terminal logs, not a full automated smoke run. A separate console-only VM also booted to early systemd. At one host sampling instant, two vmmem processes reported working sets of 479.10 and 806.11 MiB; two vmwp processes reported 17.20 and 15.88 MiB. PID-to-VM mapping was not established, so these numbers cannot be assigned to the networked guest or used to quantify savings, peak use or memory reclaim. No raw serial credentials, cookies or machine-specific identifiers are included.

Still open: isolated one-VM idle/load/release measurements, full VS Code Server UI, SMB, port forwarding, command-mode exit status on Windows, persistence across stop/start and reboot, offline-to-Internet migration and multiple-host regression. HNS NAT remains experimental outside this observed configuration.

### Real Windows smoke test

From the extracted portable distribution, run elevated with a verified base image:

```powershell
.\smoke-hcs.ps1 -Exe .\open-vm-lite.exe -Image .\debian12.vhdx -Memory 512
```

Stop/down any other Internet-enabled sandbox first to avoid the Windows NAT restriction. The test creates an unused state directory, checks boot, SSH, cloud-init schema, package audit, guest tools, default Internet, persistence across stop/start, disposable SSH config registration/authentication/removal and teardown. It retains test state and attempts graceful cleanup. Use -Offline for SSH-only testing or -InternetMigration for upgrading an offline sandbox. Local console credentials are always saved automatically; -SerialLogin is retained only for old smoke-test callers. Add -HnsNat for the explicit experimental HNS-managed NAT path (also supported with -InternetMigration). It does not verify the VS Code UI or SMB mount.

### Release workflow

[GitHub Actions](https://github.com/hdsme/open-vm-lite/actions/workflows/release.yml) publishes EXE, portable ZIP and Windows SHA-256 checksums after successful checks. Default-branch builds and version-matching tags publish the Cargo version. PRs and non-default branches build only. The workflow preserves the guest VHDX and other release assets, records the source commit and workflow run, and does not move an existing release tag. Same-version Windows assets can change; record the exact source commit and checksum for reproducibility. Avoid rerunning old tag builds.

## Contributing

Report issues with host build, CPU, available RAM, optional feature/service status, exact command, HRESULT, relevant guest logs and source commit. Remove private keys, serial credentials and connection tokens. Keep changes small and add regression coverage; do not require a host hypervisor for schema-only tests. Runtime fixes should include real Windows evidence when possible.

## License

The Cargo package metadata declares MIT. The repository currently does not contain a standalone LICENSE file; confirm the project's licensing terms with the maintainer before redistribution. Windows, Debian, VS Code, OpenSSH and other dependencies are governed by their respective licenses. Open VM Lite is an independent project and is not affiliated with or endorsed by Microsoft or Debian.

## References

Official specifications and documentation supporting the design. These sources describe the underlying technologies; they do not independently verify Open VM Lite's runtime results.

1. Microsoft. [Hyper-V APIs](https://learn.microsoft.com/en-us/virtualization/api/).
2. Microsoft. [Host Compute System API reference](https://learn.microsoft.com/en-us/virtualization/api/hcs/reference/apioverview) and [HCS quick start](https://learn.microsoft.com/en-us/virtualization/api/hcs/reference/tutorial).
3. Microsoft. [HCS JSON schema reference](https://learn.microsoft.com/en-us/virtualization/api/hcs/schemareference).
4. Microsoft. [Host Compute Network service API](https://learn.microsoft.com/en-us/windows-server/networking/technologies/hcn/hcn-top).
5. Microsoft. [HCN schema](https://learn.microsoft.com/en-us/virtualization/api/hcn/hns_schema), [HCN scenarios](https://learn.microsoft.com/en-us/windows-server/networking/technologies/hcn/hcn-scenarios) and [hcsshim reference implementation](https://github.com/microsoft/hcsshim).
6. Microsoft. [Set up a NAT network](https://learn.microsoft.com/windows-server/virtualization/hyper-v/setup-nat-network).
7. Microsoft. [Manual installation steps for older versions of WSL](https://learn.microsoft.com/windows/wsl/install-manual).
8. Debian Project. [Debian Cloud images](https://wiki.debian.org/Cloud) and [official cloud image archive](https://cloud.debian.org/images/cloud/).
9. cloud-init contributors. [NoCloud data source, version 22.4.2](https://docs.cloud-init.io/en/22.4.2/topics/datasources/nocloud.html).
10. OpenBSD/OpenSSH. [ssh(1)](https://man.openbsd.org/ssh) and [ssh_config(5)](https://man.openbsd.org/ssh_config.5).
11. Microsoft. [VS Code Remote Development using SSH](https://code.visualstudio.com/docs/remote/ssh).
12. Microsoft. [Remote Development FAQ](https://code.visualstudio.com/docs/remote/faq).
13. Microsoft. [Remote Development with Linux](https://code.visualstudio.com/docs/remote/linux).
14. Microsoft. [HCS error codes](https://learn.microsoft.com/en-us/virtualization/api/hcs/reference/hcshresult).
15. Microsoft. [Remote Development troubleshooting](https://code.visualstudio.com/docs/remote/troubleshooting).
16. Citation File Format contributors. [CFF specification and schema guide](https://github.com/citation-file-format/citation-file-format/blob/main/schema-guide.md); GitHub. [About CITATION files](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/customizing-your-repository/about-citation-files).

## Citation

If you use Open VM Lite in a publication, technical report or experiment, cite the software and the exact source commit used. A machine-readable [CITATION.cff](CITATION.cff) is supplied for GitHub's citation interface [16]. No DOI or peer-reviewed paper is currently claimed.

**Suggested software citation:**

> hdsme. (2026). *Open VM Lite* (Version 1.0.0) [Computer software]. GitHub. https://github.com/hdsme/open-vm-lite

```bibtex
@misc{openvmlite2026,
  author       = {{hdsme}},
  title        = {{Open VM Lite}},
  year         = {2026},
  version      = {1.0.0},
  howpublished = {Computer software},
  url          = {https://github.com/hdsme/open-vm-lite},
  note         = {Record the exact source commit and artifact SHA-256}
}
```

For reproducible experiments, additionally report Windows edition/build, hardware, VM memory, vCPU, guest image build/hash, network mode and the actual workload/test results. The citation uses the repository account as project attribution; it does not assert a personal author name or institutional affiliation.
