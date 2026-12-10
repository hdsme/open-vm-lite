$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$action = $env:CS_ACTION
$hostIp = '192.168.230.1'
$guestIp = '192.168.230.2'
$prefix = '192.168.230.0/24'
function IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}
function AvailableMB {
    [math]::Floor((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1024)
}
function AssertMemory([int]$mb) {
    if ((AvailableMB) -lt ($mb + 1024 + 128)) {
        throw "Insufficient available host RAM: require guest RAM + 1152 MiB. Close applications first."
    }
}
if ($action -eq 'doctor') {
    $os = Get-CimInstance Win32_OperatingSystem
    $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
    $system = Get-CimInstance Win32_ComputerSystem
    [pscustomobject]@{
        edition = $os.Caption
        build = [int]$os.BuildNumber
        architecture = $os.OSArchitecture
        cpu = $cpu.Name
        logical_processors = $cpu.NumberOfLogicalProcessors
        virtualization = $(if ($system.HypervisorPresent) { $null } else { $cpu.VirtualizationFirmwareEnabled })
        slat = $(if ($system.HypervisorPresent) { $null } else { $cpu.SecondLevelAddressTranslationExtensions })
        hypervisor = $system.HypervisorPresent
        available_mb = AvailableMB
        hyperv_cmdlets = [bool](Get-Module -ListAvailable -Name Hyper-V -ErrorAction SilentlyContinue)
        vmms = [string](Get-Service vmms -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Status)
        administrator = IsAdministrator
        hcs_dll = Test-Path "$env:windir\System32\ComputeCore.dll"
        vmcompute = [string](Get-Service vmcompute -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Status)
        hns = [string](Get-Service hns -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Status)
        ssh = [bool](Get-Command ssh.exe -ErrorAction SilentlyContinue)
        ssh_keygen = [bool](Get-Command ssh-keygen.exe -ErrorAction SilentlyContinue)
    } | ConvertTo-Json -Compress
    exit
}
if ($action -eq 'hcs_preflight') {
    try {
        if (-not (IsAdministrator)) { throw 'Run as Administrator for HCS VM creation.' }
        $os = Get-CimInstance Win32_OperatingSystem
        if ([int]$os.BuildNumber -lt 17763 -or $os.OSArchitecture -notmatch '64') { throw 'Requires Windows x64 build 17763 or later.' }
        if (-not (Get-CimInstance Win32_ComputerSystem).HypervisorPresent) { throw 'Windows hypervisor is not active.' }
        if ((Get-Service vmcompute -ErrorAction Stop).Status -ne 'Running') { throw 'Host Compute Service (vmcompute) is not running.' }
        AssertMemory ([int]$env:CS_MEMORY)
    } catch {
        [Console]::Error.WriteLine($_.Exception.Message)
        exit 1
    }
    exit 0
}
# Native HCS owns VM lifetime. PowerShell is only a host networking/SMB helper.
function AssertAdmin {
    if (-not (IsAdministrator)) { throw 'Run Windows PowerShell as Administrator.' }
}
function AssertManagedNetwork {
    if ($env:CS_NETWORK -notmatch '^OpenVMLite-[0-9a-f]{8}$') { throw 'Invalid managed network name' }
}
function GetSandboxAdapter {
    AssertManagedNetwork
    $candidate = "vEthernet ($($env:CS_NETWORK))"
    $adapter = Get-NetAdapter -Name $candidate -IncludeHidden -ErrorAction SilentlyContinue
    if (-not $adapter) { throw "HCN host adapter not found: $candidate. Inspect Get-NetAdapter -IncludeHidden and HCN network properties." }
    $adapter
}
function PrefixOverlap([string]$cidr) {
    # Reject overlapping non-default IPv4 routes, including VPNs.
    $parts = $cidr.Split('/')
    if ($parts.Count -ne 2) { return $false }
    $len = [int]$parts[1]
    if ($len -eq 0) { return $false }
    $ip = [Net.IPAddress]::Parse($parts[0]).GetAddressBytes()
    if ($ip.Length -ne 4) { return $false }
    $target = @(192,168,230,0)
    $bits = [Math]::Min($len,24)
    for ($i=0;$i -lt 4 -and $bits -gt 0;$i++) {
        $take = [Math]::Min($bits,8)
        $mask = (256 - [Math]::Pow(2,8-$take)) -as [int]
        if (($ip[$i] -band $mask) -ne ($target[$i] -band $mask)) { return $false }
        $bits -= $take
    }
    return $true
}
try {
    AssertAdmin
    switch ($action) {
        'ssh_preflight' {
            foreach ($command in @('ssh.exe','ssh-keygen.exe')) {
                if (-not (Get-Command $command -ErrorAction SilentlyContinue)) { throw "Missing $command; enable Windows OpenSSH Client." }
            }
        }
        'network_preflight' {
            if ((Get-Service hns -ErrorAction Stop).Status -ne 'Running') { throw 'Host Network Service is not running.' }
            foreach ($command in @('ssh.exe','ssh-keygen.exe')) {
                if (-not (Get-Command $command -ErrorAction SilentlyContinue)) { throw "Missing $command; enable Windows OpenSSH Client." }
            }
            AssertManagedNetwork
            $expectedAlias = "vEthernet ($($env:CS_NETWORK))"
            $existing = Get-NetRoute -AddressFamily IPv4 -ErrorAction Stop | Where-Object {
                $_.InterfaceAlias -ne $expectedAlias -and (PrefixOverlap $_.DestinationPrefix)
            }
            if ($existing) { throw 'Sandbox subnet 192.168.230.0/24 overlaps an existing Windows route. Refusing to change it.' }
            if ($env:CS_INTERNET -eq '1') {
                $other = Get-NetNat -ErrorAction Stop | Where-Object Name -ne $env:CS_NETWORK
                if ($other) { throw 'Existing WinNAT found; refusing to modify shared NAT configuration.' }
            }
        }
        'network_host' {
            AssertManagedNetwork
            $adapter = $null
            for ($i=0;$i -lt 40;$i++) {
                $adapter = Get-NetAdapter -Name "vEthernet ($($env:CS_NETWORK))" -IncludeHidden -ErrorAction SilentlyContinue
                if ($adapter) { break }
                Start-Sleep -Milliseconds 250
            }
            if (-not $adapter) { $adapter = GetSandboxAdapter }
            $conflict = Get-NetIPAddress -IPAddress $hostIp -AddressFamily IPv4 -ErrorAction SilentlyContinue | Where-Object InterfaceIndex -ne $adapter.ifIndex
            if ($conflict) { throw "Host IP $hostIp is assigned on a different adapter." }
            $ip = Get-NetIPAddress -InterfaceIndex $adapter.ifIndex -IPAddress $hostIp -AddressFamily IPv4 -ErrorAction SilentlyContinue
            if ($ip -and $ip.PrefixLength -ne 24) { throw 'Managed adapter IP prefix mismatch' }
            if (-not $ip) { New-NetIPAddress -InterfaceIndex $adapter.ifIndex -IPAddress $hostIp -PrefixLength 24 | Out-Null }
            if ($env:CS_INTERNET -eq '1') {
                $owned = Get-NetNat -Name $env:CS_NETWORK -ErrorAction SilentlyContinue
                if ($owned -and $owned.InternalIPInterfaceAddressPrefix -ne $prefix) { throw 'Managed NAT prefix mismatch' }
                if (-not $owned) {
                    if (Get-NetNat -ErrorAction Stop) { throw 'Existing WinNAT found; refusing to modify shared NAT configuration.' }
                    New-NetNat -Name $env:CS_NETWORK -InternalIPInterfaceAddressPrefix $prefix | Out-Null
                }
            }
        }
        'network_cleanup' {
            AssertManagedNetwork
            $owned = Get-NetNat -Name $env:CS_NETWORK -ErrorAction SilentlyContinue
            if ($owned) {
                if ($owned.InternalIPInterfaceAddressPrefix -ne $prefix) { throw 'Managed NAT prefix mismatch; refusing deletion' }
                $owned | Remove-NetNat -Confirm:$false
            }
        }
        'share' {
            $adapter = GetSandboxAdapter
            $share = $env:CS_SHARE
            if (-not $share.StartsWith("$($env:CS_NETWORK)-")) { throw 'Invalid managed share' }
            $account = $env:CS_ACCOUNT
            $path = $env:CS_SOURCE
            if (Get-SmbShare -Name $share -ErrorAction SilentlyContinue) { throw 'Share already exists; unmount it first' }
            if ($env:CS_RO -eq '1') {
                New-SmbShare -Name $share -Path $path -ReadAccess $account -EncryptData $true -CachingMode None | Out-Null
            } else {
                New-SmbShare -Name $share -Path $path -ChangeAccess $account -EncryptData $true -CachingMode None | Out-Null
            }
            try {
                New-NetFirewallRule -Name $share -DisplayName $share -Direction Inbound -Action Allow -Protocol TCP -LocalPort 445 -LocalAddress $hostIp -RemoteAddress $guestIp -InterfaceAlias $adapter.Name -Profile Any | Out-Null
            } catch {
                Remove-SmbShare -Name $share -Force -ErrorAction SilentlyContinue
                throw
            }
        }
        'unshare' {
            AssertManagedNetwork
            $share = $env:CS_SHARE
            if (-not $share.StartsWith("$($env:CS_NETWORK)-")) { throw 'Invalid managed share' }
            Get-SmbShare -Name $share -ErrorAction SilentlyContinue | Remove-SmbShare -Force
            Get-NetFirewallRule -Name $share -ErrorAction SilentlyContinue | Remove-NetFirewallRule
        }
        default { throw "Unknown host action: $action" }
    }
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
