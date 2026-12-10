# Open VM Lite 1.0.0 — standalone Windows Linux sandbox

One Rust CLI for a single headless Debian Linux VM on Windows 10 Enterprise LTSC 2019 x64 (17763). No WSL, Docker, GUI, application daemon or external VMM at runtime. Uses native Hyper-V and Windows OpenSSH. The development/build machine may be Linux; Windows deployment does not use WSL.

**Status: experimental.** Rust tests run on Linux. Hyper-V, cloud-init boot, SMB and VS Code end-to-end still need testing on Windows 17763. Do not use for adversarial workloads yet.

## Host setup
Run PowerShell as Administrator. Inspect and run scripts/enable-host.ps1 explicitly, reboot, then run open-vm-lite doctor. This enables full Hyper-V (not merely WHP); it does not install WSL or Docker. OpenSSH capability may need Windows Update or matching offline feature media on LTSC. The CLI itself does not enable Windows features automatically.

Build on Windows with stable Rust and MSVC build tools: `cargo build --release --locked`. The distributable is open-vm-lite.exe plus a prepared Debian VHDX. Rust is not needed on the end-user machine. The release has not yet been tested on Windows.

## Guest image
Local prepared artifact: `artifacts/debian12.vhdx` (Debian 12 official generic amd64 cloud build 20261209-2687, dynamic VHDX, 3 GiB virtual disk). The image uses the generic kernel with Hyper-V and CIFS support and NoCloud datasource. Git, CIFS utilities and keyutils are staged as verified Debian packages with their dependencies; a first-boot systemd service installs them offline before cloud-final. First-boot installation and actual VM boot must still be tested on Windows. See `artifacts/debian12.vhdx.sha256` and `artifacts/debian12-packages.json` for checksums and package manifest. The unmodified converted base is `artifacts/debian12-base.vhdx`, which does not include the staged packages.

For a conventional rebuild, `scripts/prepare-image.sh` uses qemu-img and virt-customize on a separate Linux build machine. The local artifact was prepared rootlessly using QEMU and debugfs instead because sudo and libguestfs were not available. QEMU, debugfs and libguestfs are not runtime requirements on Windows. Image download and preparation are not automatic in the CLI.

## Usage (elevated PowerShell)
    open-vm-lite doctor
    open-vm-lite init --image C:\Images\debian12.vhdx --memory 512
    open-vm-lite start
    open-vm-lite shell
    open-vm-lite exec -- uname -a
    open-vm-lite stats
    open-vm-lite stop

Use --internet at init to opt into WinNAT; without it the private internal network has no default route (not a security firewall). WinNAT may permit LAN access; this MVP does not claim network isolation from LAN when enabled. Existing WinNAT causes a safe refusal. The fixed 192.168.230.0/24 network must not conflict with VPNs or routes.

RAM is fixed, 256–2048 MiB; default 512 MiB, one vCPU capped at 70%. Startup requires guest RAM + 1152 MiB available host RAM. For VS Code choose 1024 MiB or higher at init and free host RAM first. No idle shutdown or live resize yet. Hyper-V system services remain available even when the app exits. Disk capacity comes from imported VHDX, no hard disk quota yet.

## Mount
Create a dedicated non-admin local Windows account with a password and explicitly grant it NTFS permissions only to the intended source folder. Do not use personal/admin credentials. Mount from an elevated CLI:
    open-vm-lite mount D:\Projects\app /workspace --account "COMPUTER\sandboxshare"
    open-vm-lite mount D:\Datasets /mnt/data --account "COMPUTER\sandboxshare" --readonly
    open-vm-lite unmount /workspace

CIFS prompts for password in guest; no password stored by CLI. Share-level read or change permission is enforced, and an interface/IP-scoped allow firewall rule is created. Existing firewall rules and existing Windows shares are not changed, so review their exposure. SMB share is not inherently bound to one interface. Guest developer has sudo for development; it is not an untrusted-code security boundary inside the guest. Existing shares and host services may be reachable on the private host interface. Mounts are not automatically restored after guest reboot; unmount then mount again. Explicitly unmount before shutdown if no longer needed. Native Linux permissions, symlinks and file watchers may differ on NTFS/CIFS. Keep node_modules, Python venv, build caches and VS Code Server on native ext4 manually.

## VS Code
Run open-vm-lite code, set VS Code Remote SSH setting remote.SSH.configFile to the printed dedicated SSH config, connect to open-vm-lite and open /workspace. This does not modify global settings or launch VS Code yet. Remote SSH installs its own server; internet or a locally downloaded server may be needed. Windows client version must itself support LTSC 1809.

Forward foreground SSH tunnel: open-vm-lite forward 3000 3000 (Ctrl+C closes it). Guest application listens on guest loopback or all guest interfaces.

## Limitations / recovery
Only one VM, fixed name OpenVMLite. No automatic cleanup command yet. Init copies image and creates keys/seed before provisioning; failed init may leave files in the state directory. Inspect Hyper-V VM, switch and NAT and remove only resources belonging to this app if necessary. Do not delete state while VM exists. Seed contains guest host private key, protected by restricted state directory ACL. Default state is %LOCALAPPDATA%\OpenVMLite. No source directory or account credentials should be exposed implicitly; existing Windows services/shares must be reviewed before using untrusted code. No automatic mount restoration, volume command, snapshot, OCI, Docker API or container orchestration.

## References
- https://github.com/libracoder/kiri — CLI/runtime design
- https://github.com/microsoft/hcsshim — legacy LCOW/utility VM design
- https://github.com/insula-rs/libwhp — possible future WHP backend
- https://learn.microsoft.com/en-us/windows-server/virtualization/hyper-v/setup-nat-network
- https://code.visualstudio.com/docs/remote/ssh

No upstream source has been copied or vendored.

## Windows portable release

The GitHub Actions workflow `.github/workflows/release.yml` builds a static-CRT Windows x64 CLI on Windows Server 2022 and uploads a ZIP and EXE as build artifacts. Pushing to the default branch (main/master), pushing a matching version tag, or running the workflow manually on the default branch or a matching tag publishes the Windows EXE, portable ZIP and their SHA-256 checksums to the release version from Cargo.toml (for example `v1.0.0`). Existing releases are updated in place using `gh release upload --clobber`; only these three Windows assets are replaced. A missing release is created as a pre-release. The Debian guest is not built, downloaded or uploaded by GitHub Actions; its existing download link is provided in the release notes. Pull requests and non-default branch builds do not publish releases. Release jobs are serialized per version, and superseded branch builds skip publication. Existing version tags are not moved; the release notes record the actual build commit and workflow run. Do not rerun an old tag build if you want to retain the newer same-version binaries. Immutable releases cannot be overwritten; an upload failure is reported by CI. The update is not atomic because GitHub deletes matching old assets before re-uploading them. The release is marked experimental until the actual Windows 17763 boot, mount and VS Code tests pass.

Extract the portable ZIP, use the guest image link in the GitHub release notes to download `debian12.vhdx` alongside `open-vm-lite.exe`, and run from elevated Windows PowerShell:

    .\open-vm-lite.exe doctor
    .\open-vm-lite.exe init --memory 512
    .\open-vm-lite.exe start
    .\open-vm-lite.exe shell

The image is copied to persistent state, not modified in place. Use `--image` to specify another VHDX. The default state directory is %LOCALAPPDATA%\OpenVMLite; use `--home` or OPEN_VM_LITE_HOME consistently to choose another persistent directory. This is portable software, not a zero-prerequisite or zero-state application.

The pinned image build script uses `guest/debian12-source.json` and `guest/debian12-packages.json` to verify exact upstream checksums. It fails rather than substituting a changed or missing upstream file. To rebuild locally without downloading cached sources again:

    python3 scripts/build-release-image.py --output dist/debian12.vhdx --cached-image artifacts/debian-12-generic-amd64.qcow2 --cached-packages /path/to/verified-debs

New GitHub Releases publish Windows EXE/ZIP assets only; the existing Debian VHDX is reused separately. GitHub Releases are used instead of a container registry. No Docker image is needed. No GitHub token secret is required beyond the workflow's scoped GITHUB_TOKEN.


### Troubleshooting Hyper-V initialization

A running hypervisor is not sufficient: the full Hyper-V platform and PowerShell management module are required. On Windows Pro/Enterprise/Education, run the included enable-host.ps1 as Administrator and restart. Windows Home is not supported by this backend. A doctor result with virtualization/slat null means the hypervisor is already active and those firmware fields are not treated as reliable diagnostics.

If an older executable failed during init after creating keys or copying the image, first confirm no OpenVMLite VM exists with Get-VM -Name OpenVMLite. If no VM exists, rename the incomplete %LOCALAPPDATA%\OpenVMLite directory to a unique backup name before retrying. Do not remove state for an existing VM.


## Experimental native HCS probe (minimal Windows features)

This diagnostic path does not use the Hyper-V management module, VMMS, WSL, or a custom VMM. It dynamically loads the system copy of ComputeCore.dll, uses HCS schema 2.1, and operates on a uniquely named disposable VM. HCS API availability does not prove that the VM can be created with VirtualMachinePlatform alone, especially on Windows build 17763.

Run in elevated Windows PowerShell on a host with vmcompute already running:

    .\open-vm-lite.exe doctor
    .\open-vm-lite.exe hcs-check
    .\open-vm-lite.exe hcs-probe --memory 256

If creation succeeds, an optional storage/start probe copies the existing VHDX to a temporary path before attaching it:

    .\open-vm-lite.exe hcs-probe --memory 512 --image .\debian12.vhdx --start

The probe requests HCS start, reads memory properties, and terminates only its own VM. It does not configure networking, cloud-init ISO, SSH, persistent lifecycle, or prove Debian boot. It closes HCS operation and system handles; the schema requests termination when the last handle closes. It never manipulates existing WSL VMs. No VHDX is needed for the empty probe. Do not interpret started=true as guest boot verification.

Offline schema validation is available on any build host:

    open-vm-lite hcs-probe --schema-only --memory 256

GitHub Actions tests schemas and PowerShell parsing on every Windows build. An optional workflow_dispatch input hcs_runtime_probe attempts real empty VM creation on the hosted Windows runner; missing virtualization or HCS services causes a visible failure, not a false pass. Hosted runner results are not certification for Windows 1809. The default init/start/shell commands still use the Hyper-V backend until the native HCS guest path is verified. Do not enable additional features just to run the probe if your goal is testing the existing VirtualMachinePlatform configuration.

Reference: https://learn.microsoft.com/en-us/virtualization/api/hcs/reference/tutorial and https://learn.microsoft.com/en-us/virtualization/api/hcs/schemareference


### HCS disk access (Windows 19045 runtime finding)

Empty HCS VM creation succeeded on Windows 10 Pro 19045 with VirtualMachinePlatform enabled and the Hyper-V management module disabled. The first VHDX start attempt failed with Synthetic Storage HRESULT 0x80070005 because the VM identity lacked disk access. The updated native probe calls HcsGrantVmAccess with its compute system ID and its private temporary disk path before start, then attempts HcsRevokeVmAccess and deletes the copy after closing the VM handle. It never grants Everyone access or changes the source image ACL. Retest on Windows is required.
