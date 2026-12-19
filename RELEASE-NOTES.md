# Open VM Lite 1.0.0 — Native HCS

**Experimental release, core runtime verified.** Native HCS/HCN replaces the previous Hyper-V management backend. Successful Debian boot, authenticated SSH and outbound HTTPS have been observed on Windows 10 Pro 19045 and, as of December 12, 2026, Enterprise LTSC 2019 build 17763 with automatic HNS NAT. Full editor, mount, restart and memory benchmarks remain open. Earlier sections below are historical snapshots, not the current verification status.

- Native HCS persistent lifecycle, no application daemon.
- Dedicated HCN private network, automatic WinNAT/HNS NAT, no WSL/Docker network reuse.
- SSH coding shell, exec, port forwarding, CIFS mounts and VS Code SSH config.
- COM1 live logs and interactive serial terminal; optional network-free console-only VM.
- Configured 256–2048 MiB demand-commit RAM cap (512 MiB default), 1 vCPU.
- Portable Windows EXE with static MSVC CRT. Same-version Windows assets are overwritten by CI.

## Download and run

Download the portable ZIP or EXE, then download [**debian12.vhdx**](https://github.com/hdsme/open-vm-lite/releases/download/v1.0.0/debian12.vhdx) separately alongside the executable. The existing guest image is reused and is not built/downloaded/uploaded by CI. Verify the Windows checksums and original guest image checksum if available.

Run elevated Windows PowerShell:

    .\open-vm-lite.exe doctor
    .\open-vm-lite.exe hcs-check
    .\open-vm-lite.exe --home .\OpenVMLite run --memory 1024

The serial password is generated automatically at init and saved to protected account.txt and seed/guest cloud-init data; keep it secret. SSH password authentication stays disabled. Use console --interactive for a local serial login or init --console-only with a separate --home to bypass HCN entirely. See [README](README.md) and the [detailed user guide](USER-GUIDE.md) for setup, cleanup, networking, mount security and the real Windows smoke-test script.

Do not enable Hyper-V-All or WSL for this backend. The included enable-host.ps1 only enables VirtualMachinePlatform and OpenSSH if needed. The app does not change optional features automatically. The CLI is not Authenticode signed. Debian packages are subject to their respective licenses; see the repository guest package/source manifests and Debian cloud image archive.


### HCN endpoint compatibility fix

Request HCN property schema 2.0 explicitly, recognize legacy VirtualNetwork network linkage without weakening GUID validation, add read-only network-info diagnostics, and skip irrelevant NAT cleanup for offline sandboxes. Existing state is retained. Windows runtime retest is pending.


### HCN host adapter compatibility fix

Resolve the owned HCN management NIC by InterfaceGuid instead of its potentially truncated friendly name. Permit the sandbox's own routes during repeated start, reject foreign overlaps with specific diagnostics, and use the same resolved NIC for host IP setup and CIFS firewall rules. Retains existing sandbox state. Adds mocked route regression tests to Windows CI.


### HCS create compatibility diagnostics

Remove optional CPU scheduling fields from the default one-vCPU VM configuration. Handle HCS_E_SYSTEM_ALREADY_STOPPED during cleanup without hiding the original error. Add hcs-diagnose create-only profiles and explicit start --foreground / --no-serial compatibility switches. Existing initialized state and VHDX are preserved. Runtime cause of ERROR_NOT_CAPABLE is not yet confirmed.


### HCN endpoint lifecycle fix

Windows 19045 diagnostics isolated legacy CPU scheduling (ERROR_NOT_CAPABLE) and endpoint reuse (HCN_E_ENDPOINT_ALREADY_ATTACHED). Refresh the verified owned endpoint on stopped VM start; use unique endpoints and per-case deletion for NIC diagnostics; add a combined persistent create profile. Retain the existing network, state and VHDX. Windows runtime retest is required.


### Debian guest provisioning diagnostics

Debian 12 boot, serial login and SSH service startup observed on Windows 19045. Offline firstboot package installation failed and blocked cloud-final; exact install error is pending guest journal. Correct new seed sudo schema, add shell --recovery and fail-fast provisioning diagnostics. Future guest image source makes firstboot a soft dependency of cloud-final; existing VHDX unchanged.


### Offline package installer correction

Guest serial login, sudo and eth0 address verified on Windows 19045. The firstboot journal confirmed APT internal local archive pathname failure. Use direct dpkg installation with absolute paths and audit the result before marking readiness. New init embeds the fixed installer in cloud-init write_files, allowing reuse of the published Debian VHDX. Existing sandbox state/seed are untouched; repair a running guest in place as documented. Actual package installation retest is still required.


### Clean-init regression coverage

Direct dpkg installation of all 11 packages succeeded on the running Debian guest. New seed ISO generation is covered for SSH-only and serial-login; both were validated against the image's cloud-init 22.4.2 schema. Added rootless offline installer regressions to CI and expanded the real Windows smoke script to verify schema, cloud-init, dpkg audit, guest tools, SSH and restart persistence. No new VHDX required. Full fresh Windows init/boot still needs runtime verification.


### Standard VS Code Remote Explorer integration

Clean Windows 19045 init, Debian boot, valid cloud-config, automatic offline dpkg, interactive SSH and remote exec verified from runtime logs. code now registers a managed SSH alias in the user's normal OpenSSH config rather than requiring a separate VS Code config file. Supports --alias, --config, --open, --status and --unregister; refuses exact existing aliases and foreign managed owners, preserves unrelated config and existing ACLs, and does not modify VS Code settings or start the VM. Uses Microsoft's existing Remote - SSH extension; no new extension/daemon. An interactive shell exit status 130 is treated as a normal Ctrl+C-related disconnect, not a VM failure; exec failure handling remains unchanged. The standard SSH alias and VS Code UI still require real Windows runtime testing.


### Internet by default and existing guest migration

Network-enabled init now enables outbound WinNAT and IPv4 DNS by default, with --offline as an explicit opt-out. The internet command upgrades an existing network-enabled sandbox without replacing its original disk, seed or keys. It configures the guest through pinned SSH and persistent systemd-networkd settings, and applies the route and DNS live. Foreign NAT configurations and overlapping host routes remain protected. Added NAT ownership mock tests, init mode tests and DNS/HTTPS restart checks in the Windows smoke script. Real WinNAT and in-place guest migration still require Windows runtime verification.


### Windows CRLF guest script compatibility

Windows runtime migration reported /bin/sh: set: Illegal option - after host NAT succeeded. Embedded guest scripts now normalize CRLF to LF before SSH execution and cloud-init injection, and .gitattributes enforces LF for Linux guest files. A regression reproduces the shell failure and verifies the normalized command executes successfully. Existing NAT, disk and SSH identity are retained; retry internet after updating the EXE.

### Windows 10 LTSC 2019 network compatibility (experimental)

Build 17763.9623 with VMP-only successfully created a native HCS VM and booted Debian to early systemd. Offline init worked, but HCN management interface metadata was missing and the WinNAT CIM provider reported 0x80041013 even after starting the driver. HCN queries now request Detailed (Flags=1), with exact-ID legacy HNS resource lookup when the modern allocator data is absent. Diagnostics retain the last network response before rollback. Added explicit init --hns-nat / internet --hns-nat mode using HCN NAT and HNS-managed gateway, preserving existing offline disks/keys during stopped-VM migration. Default WinNAT mode is unchanged; no silent NAT fallback. When CIM cannot load, independent standalone NAT cannot be enumerated, so the opt-in path is restricted to hosts without other NAT workloads. Windows 17763 runtime testing is still required; no guest image changes.

### One-command deployment

Added deploy.ps1 to the portable distribution: prepares the host without forced reboot, creates or resumes a sandbox, automatically stores newly generated serial credentials inside the restricted state directory without printing the password, validates guest readiness and optionally registers Remote SSH. Explicit offline/HNS NAT modes supported.

All new init modes now enable serial login and save account.txt automatically, with no required account flag and no password printed. Old --serial-login and --save-account flags are accepted silently for compatibility. Existing VM state is unchanged.


### Host transport and native HCS preflight

Fix Windows error 206 caused by passing a 36,924-character encoded PowerShell helper through CreateProcessW. The embedded helper now travels over stdin with a bounded bootstrap, explicit UTF-8 output, child exit-status propagation and a System32 PowerShell path. HCS preflight for init, start, diagnostics and probes now uses native Windows APIs (token membership, RtlGetVersion, GlobalMemoryStatusEx, service control manager and CPUID). Existing HCN, WinNAT, HNS NAT and SMB ownership checks remain intact. Added large-script, encoding, exit-status, native-query and doctor regression coverage to Windows CI. No guest VHDX or state format changes. Windows runtime validation remains required.


### Native host runtime (no embedded PowerShell)

Removed src/host.ps1, host_bridge.rs and the obsolete PowerShell host regression script. Native Rust host modules now perform preflight, diagnostics, IP Helper gateway/route management, legacy read-only HNSCall enumeration, WMI COM WinNAT/SMB provider calls and scoped Firewall COM rule management. New Rust regression tests cover route conflicts, HNS responses, foreign NAT and managed identities. Windows CI validates native doctor JSON and local COM/Win32 queries. The default WinNAT path still requires the Windows NetNat provider; explicit experimental HNS NAT only tolerates the known provider-load HRESULT. The legacy HNS ABI and actual WinNAT creation, IP configuration, SMB/firewall and LTSC guest connectivity require real Windows runtime validation. Deployment scripts remain optional; no guest VHDX or persisted state change.


### Automatic private subnet and demand-committed RAM

New init selects a nonoverlapping RFC1918 /24 from host routes, addresses, HCN networks and readable Internet-mode NAT prefixes, persists it in state, and derives gateway/guest addresses throughout HCN, seed ISO, SSH, Remote Explorer, SMB/firewall and account.txt. Old state defaults to the original /24. Start rechecks conflicts; no foreign network changes or automatic existing-guest readdressing. Default Internet mode selects WinNAT or tries experimental HNS NAT only on the known NetNat provider-load error; --win-nat forces the standalone backend. There is no silent offline fallback or promise of simultaneous NATs.

Persistent HCS VM memory now uses schema 2.1 AllowOvercommit=true and EnableDeferredCommit=true with SizeInMB as the configured cap. Preflight checks a bounded physical boot budget and full available commit headroom. This is pagefile-backed demand commit, not guaranteed balloon-based reclaim or live resizing. The physical hcs-probe baseline remains intact and hcs-diagnose adds a deferred-memory profile. Native Windows runtime retesting and host memory measurements are pending. Existing VHDX files and credentials are retained.


### LTSC native networking and CLI usability

- HNS NAT preflight uses HCN v2 inventory instead of calling the undocumented legacy DLL in the main process; optional HNS metadata runs as a read-only subprocess with a 20-second timeout and explicit native crash diagnostics. HCN outputs are decoded only after successful HRESULT and management-port network identities are checked where available.
- Native run initializes/reuses/starts a sandbox and opens Bash or executes a Linux command after --, starting existing host services without changing boot configuration. It recognizes existing portable state, refuses ambiguous state homes and retains configured memory/network settings.
- Automatic SSH aliases preserve foreign/unmanaged entries; explicit aliases remain strict. Deployment warns rather than failing on optional VS Code registration.
- network-doctor lists HCN and WinNAT without modification; NAT cleanup validates the persisted identity and conflicting HCN prefixes. WinNAT's one-prefix limitation remains; shared NAT is not implemented.
- Existing demand-committed RAM configuration, disk image and credentials remain unchanged. LTSC runtime confirmation is still required.


### LTSC inventory crash containment and console-only boot

Isolated HCN and WinNAT read-only queries now use the same bounded worker design as legacy HNS. NetNat's exact provider-load failure is remembered only for the current invocation, preventing repeated failing queries; COM enumeration errors are converted to plain HRESULTs before apartment teardown. Added HCS stage diagnostics. Newly generated console-only seeds mask wait-online after initial provisioning, avoiding subsequent waits without a NIC; the first boot with the existing image can still wait for the original timeout. No image rebuild or existing guest disk modification. Actual Windows validation remains required.


### LTSC 2019 core runtime verified — December 12, 2026

Maintainer terminal logs for baseline a9b84e5 confirm a clean native run with a 1024 MiB cap on Windows 10 Enterprise LTSC 2019 (17763), i5-7200U. NetNat still returned 0x80041013; automatic HNS NAT and the isolated legacy worker succeeded. The selected /24 was 192.168.230.0/24, and Bash opened in /workspace. ICMP reached 8.8.8.8 (3/3 replies, mean RTT 26.330 ms); github.com returned HTTP/2 200; cloud-init reported done with NoCloud seed, and Git reported 2.39.5.

A host sample contained two vmmem processes (479.10 and 806.11 MiB working sets) and two vmwp processes (17.20 and 15.88 MiB); attribution was not established. The demand-commit configuration is boot-verified, not a quantified RAM saving or memory-reclaim benchmark. Restart/reboot, full VS Code Server, SMB, forwarding, migration and one-VM memory measurements remain to be tested. The published Debian image is unchanged.

Added USER-GUIDE.md as a detailed operator reference and included it in the portable Windows ZIP. README now distinguishes observed behavior, historical failures and unverified features.
