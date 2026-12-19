#requires -Version 5.1
<#
.SYNOPSIS
    Deploy or resume a persistent Open VM Lite sandbox.
.DESCRIPTION
    Place this script beside open-vm-lite.exe and debian12.vhdx.
    Run as Administrator. No automatic restart, deletion, or forced stop.
    New serial credentials are saved in the restricted state directory.
    Auto prefers WinNAT and may select experimental HNS NAT for the known provider failure.
#>
[CmdletBinding()]
param(
    [string]$Exe,
    [string]$Image,
    [string]$HomePath,
    [ValidateRange(256,2048)][int]$Memory = 512,
    [ValidateSet('Auto','WinNat','HnsNat','Offline','ConsoleOnly')][string]$Network = 'Auto',
    [ValidateRange(0,300)][int]$BootTimeout = 90,
    [switch]$SkipCode,
    [switch]$OpenShell
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

# Resolve defaults in the script body, not while binding parameters.
# Windows PowerShell 5.1 can evaluate parameter defaults before PSScriptRoot
# is populated. Explicit relative paths still resolve against the caller's CWD.
$deployRoot = $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($deployRoot)) {
    if (-not [string]::IsNullOrWhiteSpace($PSCommandPath)) {
        $deployRoot = Split-Path -Parent $PSCommandPath
    } elseif (-not [string]::IsNullOrWhiteSpace($MyInvocation.MyCommand.Path)) {
        $deployRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
    } else {
        throw 'Cannot determine deploy.ps1 directory. Save and run the script as a file.'
    }
}
if ([string]::IsNullOrWhiteSpace($Exe)) { $Exe = Join-Path $deployRoot 'open-vm-lite.exe' }
if ([string]::IsNullOrWhiteSpace($Image)) { $Image = Join-Path $deployRoot 'debian12.vhdx' }
if ([string]::IsNullOrWhiteSpace($HomePath)) { $HomePath = Join-Path $deployRoot 'OpenVMLite' }

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run Windows PowerShell as Administrator.'
}
$script:exePath = (Resolve-Path -LiteralPath $Exe -ErrorAction Stop).Path
$script:vmHome = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($HomePath)
$statePath = Join-Path $script:vmHome 'state.json'
$accountPath = Join-Path $script:vmHome 'account.txt'
$env:OPEN_VM_LITE_HOME = $script:vmHome

function Invoke-VM {
    param([Parameter(Mandatory=$true)][string[]]$Arguments)
    & $script:exePath --home $script:vmHome @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "Open VM Lite failed ($LASTEXITCODE): $($Arguments[0]). State retained at $script:vmHome"
    }
}
function Read-VMState {
    Get-Content -LiteralPath $statePath -Raw | ConvertFrom-Json
}
function Get-VMMode($State) {
    if ($State.console_only) { return 'ConsoleOnly' }
    if ($State.network.hns_nat) { return 'HnsNat' }
    if ($State.network.internet) { return 'WinNat' }
    return 'Offline'
}

$existing = Test-Path -LiteralPath $statePath -PathType Leaf
$oldMode = $null
if (Test-Path -LiteralPath $script:vmHome) {
    $directory = Get-Item -LiteralPath $script:vmHome -Force
    if (-not $directory.PSIsContainer -or ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'HomePath must be a normal local directory, not a link.'
    }
    if (-not $existing -and @(Get-ChildItem -LiteralPath $script:vmHome -Force).Count -gt 0) {
        throw 'Nonempty state directory without state.json. Preserve it and choose a new HomePath.'
    }
}
if ($existing) {
    $state = Read-VMState
    $oldMode = Get-VMMode $state
    if ($PSBoundParameters.ContainsKey('Memory') -and [int]$state.memory -ne $Memory) {
        throw 'Existing VM memory cannot be changed by deploy. Use a separate HomePath.'
    }
    $Memory = [int]$state.memory
    if ($Network -eq 'Auto') { $Network = $oldMode }
    if ($Network -ne $oldMode -and -not ($oldMode -eq 'Offline' -and $Network -in @('WinNat','HnsNat'))) {
        throw "Unsupported existing network change: $oldMode -> $Network. Use a separate HomePath."
    }
} else {
    $Image = (Resolve-Path -LiteralPath $Image -ErrorAction Stop).Path
    if (-not (Test-Path -LiteralPath $Image -PathType Leaf)) { throw 'Guest VHDX not found.' }
}
Write-Host "VM home: $script:vmHome | Maximum memory: $Memory MiB | Network: $Network"
if ($Network -eq 'HnsNat') {
    Write-Warning 'Experimental HNS NAT. Use only on a host without other NAT workloads; this is not yet verified on LTSC 2019.'
}

Write-Host '[1/5] Prepare Windows host'
$os = Get-CimInstance Win32_OperatingSystem
if ([int]$os.BuildNumber -lt 17763 -or $os.OSArchitecture -notmatch '64') {
    throw 'Requires Windows x64 build 17763 or newer.'
}
$feature = Get-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform
$restartNeeded = $false
if ($feature.State -ne 'Enabled') {
    Enable-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform -All -NoRestart | Out-Host
    $restartNeeded = $true
}
if (-not (Get-Command ssh.exe -ErrorAction SilentlyContinue) -or
    -not (Get-Command ssh-keygen.exe -ErrorAction SilentlyContinue)) {
    $result = Add-WindowsCapability -Online -Name OpenSSH.Client~~~~0.0.1.0
    if ($result.RestartNeeded) { $restartNeeded = $true }
}
if (-not (Get-CimInstance Win32_ComputerSystem).HypervisorPresent -or $restartNeeded) {
    & bcdedit.exe /set hypervisorlaunchtype auto
    if ($LASTEXITCODE -ne 0) { throw 'bcdedit failed.' }
    Write-Warning 'Restart Windows manually, then rerun the same deploy command. No VM initialized in this run.'
    exit 3010
}
if ($Network -ne 'ConsoleOnly') { Start-Service hns }
Start-Service vmcompute

Write-Host '[2/5] Verify host and initialize or reuse VM'
Invoke-VM -Arguments @('doctor')
Invoke-VM -Arguments @('hcs-check')
if (-not $existing) {
    # Current CLI saves account.txt automatically on every fresh init.
    $initHelp = (Invoke-VM -Arguments @('init','--help') | Out-String)
    if ($initHelp -notmatch 'automatically saves serial credentials to account.txt' -or $initHelp -notmatch '--win-nat') {
        throw 'Use the matching updated open-vm-lite.exe with automatic account.txt creation.'
    }
    $initArgs = @('init','--image',$Image,'--memory',"$Memory")
    switch ($Network) {
        'WinNat' { $initArgs += '--win-nat' }
        'Offline' { $initArgs += '--offline' }
        'HnsNat' { $initArgs += '--hns-nat' }
        'ConsoleOnly' { $initArgs += '--console-only' }
    }
    Invoke-VM -Arguments $initArgs
    $state = Read-VMState
    $Network = Get-VMMode $state
    Write-Host "Selected network: $Network | Subnet: $($state.network.subnet)"
    if (-not (Test-Path -LiteralPath $accountPath -PathType Leaf)) {
        throw 'Init completed without account.txt; state retained for inspection.'
    }
} else {
    Write-Host 'Existing VM reused; disk and keys retained.'
    if (-not (Test-Path -LiteralPath $accountPath -PathType Leaf)) {
        Write-Warning 'Existing state has no account.txt. Original serial password is not reissued or reset by deploy.'
    }
}

Write-Host '[3/5] Start VM and provision guest'
if ($existing -and $oldMode -ne $Network) {
    if ($Network -eq 'HnsNat') {
        $status = (Invoke-VM -Arguments @('stats') | Out-String) | ConvertFrom-Json
        if ($status.State -ne 'Stopped') {
            throw 'Stop the existing offline VM gracefully before HNS NAT migration, then rerun deploy.'
        }
        Invoke-VM -Arguments @('internet','--hns-nat')
    } else {
        Invoke-VM -Arguments @('internet')
    }
}
Invoke-VM -Arguments @('start','--boot-timeout',"$BootTimeout")
Invoke-VM -Arguments @('stats')

Write-Host '[4/5] Verify guest'
if ($Network -ne 'ConsoleOnly') {
    Invoke-VM -Arguments @('network-info')
    Invoke-VM -Arguments @('exec','uname','-a')
    Invoke-VM -Arguments @('exec','sudo','cloud-init','status','--long')
    Invoke-VM -Arguments @('exec','git','--version')
    Invoke-VM -Arguments @('exec','free','-m')
    Invoke-VM -Arguments @('exec','df','-h','/')
    if ($Network -in @('WinNat','HnsNat')) {
        Invoke-VM -Arguments @('exec','ip','-4','route')
        Invoke-VM -Arguments @('exec','getent','ahostsv4','github.com')
        Invoke-VM -Arguments @('exec','curl','-fI','--max-time','30','https://github.com/')
    }
} else {
    Write-Host 'Console-only: verify guest boot and login interactively; SSH checks skipped.'
}

Write-Host '[5/5] Register VS Code Remote SSH'
if ($Network -ne 'ConsoleOnly' -and -not $SkipCode) {
    try {
        Invoke-VM -Arguments @('code')
        $registration = (Invoke-VM -Arguments @('code','--status') | Out-String) | ConvertFrom-Json
        Write-Host "Open VS Code as your normal Windows user and connect to $($registration.alias)."
    } catch {
        Write-Warning "Optional VS Code registration failed: $($_.Exception.Message). The VM is running; use shell, or retry code --alias with a free name."
    }
} else {
    Write-Host 'SSH registration skipped.'
}
Write-Host "Deployment checks finished. VM retained at $script:vmHome"
if (Test-Path -LiteralPath $accountPath -PathType Leaf) {
    Write-Host "Credentials file: $accountPath (keep private; contains plaintext serial password)"
}
Write-Host "Shell: & '$script:exePath' --home '$script:vmHome' shell"
Write-Host "Stop:  & '$script:exePath' --home '$script:vmHome' stop"
if ($OpenShell) { Invoke-VM -Arguments @('shell') }
