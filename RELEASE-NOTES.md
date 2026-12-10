# Open VM Lite 1.0.0

Initial standalone Windows x64 release. **Experimental pre-release:** Windows 10 Enterprise LTSC 2019 (build 17763) is the compatibility target, not an end-to-end certified platform yet.

- Native Hyper-V backend, no WSL or Docker.
- Single Linux VM, 512 MiB default memory, 1 vCPU with CPU cap.
- SSH shell and exec, CIFS source mounts, localhost SSH forwarding.
- VS Code Remote SSH configuration.
- Portable executable with static MSVC CRT.

## Download and run

1. Download the Windows portable ZIP, then download [**debian12.vhdx**](https://github.com/hdsme/open-vm-lite/releases/download/v1.0.0/debian12.vhdx) separately into the same extracted folder. The existing guest image is reused; it is not rebuilt or uploaded by the Windows release workflow.
2. Verify the Windows EXE/ZIP checksums in SHA256SUMS-windows.txt; use the original guest image checksum if provided with the image.
3. In elevated Windows PowerShell, inspect and run enable-host.ps1 if Hyper-V/OpenSSH are not enabled, then restart Windows.
4. Run .\open-vm-lite.exe doctor, then .\open-vm-lite.exe init --memory 512.
5. Run .\open-vm-lite.exe start and .\open-vm-lite.exe shell.

For VS Code Remote, initialize with at least 1024 MiB and ensure the host has enough free memory. The guest image is separate to keep the executable and Windows ZIP small. Runtime prerequisites are Windows Hyper-V and OpenSSH, not Rust, Docker, WSL or QEMU.

See README for mount permissions, networking, image provenance and current security limitations. Do not use for hostile code. The CLI is not Authenticode-signed. The guest consists of Debian packages under their respective licenses; see the package/source manifests in the repository, https://www.debian.org/distrib/packages and the official Debian cloud image archive.


## Experimental HCS diagnostics

The next build includes native `hcs-check` and `hcs-probe` commands for testing ComputeCore and creating an empty disposable VM with the existing VirtualMachinePlatform setup. Run these before enabling full Hyper-V if testing minimal prerequisites. The ordinary VM lifecycle still uses the existing Hyper-V backend. See README for optional VHDX start probing and limitations.


### HCS storage ACL fix

Grant the HCS VM identity access to the temporary VHDX before starting the VM and revoke that access during cleanup. Addresses Synthetic Storage access denied (0x80070005) on Windows 10 Pro 19045. No additional Windows features or guest image download are needed. Runtime retest is pending.
