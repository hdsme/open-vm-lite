# Run elevated only if doctor reports VirtualMachinePlatform/OpenSSH missing.
# This script does NOT enable Hyper-V-All, WHP, Containers or WSL.
$ErrorActionPreference = 'Stop'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'Run as Administrator' }
$os = Get-CimInstance Win32_OperatingSystem
if ([int]$os.BuildNumber -lt 17763 -or $os.OSArchitecture -notmatch '64') { throw 'Requires Windows x64 build 17763 or newer' }
try {
    $feature = Get-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform -ErrorAction Stop
} catch {
    throw 'VirtualMachinePlatform is unavailable on this Windows build. HCS support requires runtime validation; no Hyper-V fallback will be installed automatically.'
}
if ($feature.State -ne 'Enabled') {
    Enable-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform -All -NoRestart
}
if (-not (Get-Command ssh.exe -ErrorAction SilentlyContinue) -or -not (Get-Command ssh-keygen.exe -ErrorAction SilentlyContinue)) {
    Add-WindowsCapability -Online -Name OpenSSH.Client~~~~0.0.1.0
}
bcdedit /set hypervisorlaunchtype auto
if ($LASTEXITCODE -ne 0) { throw 'bcdedit failed' }
Write-Host 'If Windows reports a pending restart, save your work and restart manually. Run open-vm-lite doctor and hcs-check afterward.'
