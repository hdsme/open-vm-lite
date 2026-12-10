# Open VM Lite 1.0.0

Initial standalone Windows x64 release. **Experimental pre-release:** Windows 10 Enterprise LTSC 2019 (build 17763) is the compatibility target, not an end-to-end certified platform yet.

- Native Hyper-V backend, no WSL or Docker.
- Single Linux VM, 512 MiB default memory, 1 vCPU with CPU cap.
- SSH shell and exec, CIFS source mounts, localhost SSH forwarding.
- VS Code Remote SSH configuration.
- Portable executable with static MSVC CRT.

## Download and run

1. Download the Windows portable ZIP and **debian12.vhdx** into the same extracted folder.
2. Verify the checksums provided with the release.
3. In elevated Windows PowerShell, inspect and run enable-host.ps1 if Hyper-V/OpenSSH are not enabled, then restart Windows.
4. Run .\open-vm-lite.exe doctor, then .\open-vm-lite.exe init --memory 512.
5. Run .\open-vm-lite.exe start and .\open-vm-lite.exe shell.

For VS Code Remote, initialize with at least 1024 MiB and ensure the host has enough free memory. The guest image is separate to keep the executable and Windows ZIP small. Runtime prerequisites are Windows Hyper-V and OpenSSH, not Rust, Docker, WSL or QEMU.

See README for mount permissions, networking, image provenance and current security limitations. Do not use for hostile code. The CLI is not Authenticode-signed. The guest consists of Debian packages under their respective licenses; see the included package/source manifests, https://www.debian.org/distrib/packages and the official Debian cloud image archive.
