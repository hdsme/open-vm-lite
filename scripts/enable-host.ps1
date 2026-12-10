# Run elevated. Explicit opt-in: changes Windows features and boot settings.
$ErrorActionPreference = 'Stop'
$os = Get-CimInstance Win32_OperatingSystem
if ([int]$os.BuildNumber -lt 17763 -or $os.OSArchitecture -notmatch '64') {
    throw 'Requires Windows x64 build 17763 or newer'
}
Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V-All -All -NoRestart
if (-not (Get-Command ssh.exe -ErrorAction SilentlyContinue)) {
    Add-WindowsCapability -Online -Name OpenSSH.Client~~~~0.0.1.0
}
bcdedit /set hypervisorlaunchtype auto
if ($LASTEXITCODE -ne 0) { throw 'bcdedit failed' }
Write-Host 'Restart Windows manually after saving your work.'
