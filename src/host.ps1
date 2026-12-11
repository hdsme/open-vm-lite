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
    if (-not $env:CS_INTERFACE_GUID) { throw 'Missing verified HCN management interface GUID.' }
    $guid = [guid]::Parse($env:CS_INTERFACE_GUID)
    $adapters = @(Get-NetAdapter -IncludeHidden -ErrorAction Stop | Where-Object {
        $_.InterfaceGuid -and ([guid]$_.InterfaceGuid -eq $guid)
    })
    if ($adapters.Count -gt 1) { throw "Ambiguous HCN management interface: $guid" }
    if ($adapters.Count -eq 1) { return $adapters[0] }
}
function GetSandboxAdapterReady {
    $adapter = $null
    for ($i=0;$i -lt 40;$i++) {
        $adapter = GetSandboxAdapter
        if ($adapter) { return $adapter }
        Start-Sleep -Milliseconds 250
    }
    throw "HCN management adapter not found: $env:CS_INTERFACE_GUID. Run network-info and Get-NetAdapter -IncludeHidden."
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
function AssertNoRouteConflict($adapter) {
    $existing = @(Get-NetRoute -AddressFamily IPv4 -ErrorAction Stop | Where-Object {
        (-not $adapter -or $_.InterfaceIndex -ne $adapter.ifIndex) -and (PrefixOverlap $_.DestinationPrefix)
    })
    if ($existing.Count -gt 0) {
        $detail = ($existing | ForEach-Object { "$($_.DestinationPrefix) via $($_.InterfaceAlias) (ifIndex=$($_.InterfaceIndex))" }) -join '; '
        throw "Sandbox subnet $prefix overlaps an existing Windows route: $detail. Refusing to change it."
    }
}
# Read only the HNS v1 view of the exact HCN-owned network. Rust validates
# identity/type and allocator GUIDs; never select a virtual adapter by name.
function GetOwnedLegacyNetwork {
    AssertManagedNetwork
    $id = [guid]::Parse($env:CS_NETWORK_ID)
    $networks = @(Get-HnsNetwork)
    if (@($networks | Where-Object { -not $_.ID -or -not $_.Name }).Count -gt 0) {
        throw 'Invalid legacy HNS network enumeration'
    }
    $owned = @($networks | Where-Object { $_.ID -and ([guid]$_.ID -eq $id) })
    if ($owned.Count -gt 1 -or ($owned.Count -eq 1 -and $owned[0].Name -ne $env:CS_NETWORK)) {
        throw 'Legacy HNS network ID/name mismatch'
    }
    if ($owned.Count -eq 1) { return $owned[0] }
}
function AssertHnsNat {
    AssertManagedNetwork
    $id = [guid]::Parse($env:CS_NETWORK_ID)
    $networks = @(Get-HnsNetwork)
    if (@($networks | Where-Object { -not $_.ID -or -not $_.Name }).Count -gt 0) {
        throw 'Invalid legacy HNS network enumeration'
    }
    $owned = @($networks | Where-Object { $_.ID -and ([guid]$_.ID -eq $id) })
    if ($owned.Count -gt 1 -or ($owned.Count -eq 1 -and
        ($owned[0].Name -ne $env:CS_NETWORK -or $owned[0].Type -ne 'NAT'))) {
        throw 'HNS NAT network identity/type mismatch'
    }
    $foreign = @($networks | Where-Object {
        (-not $_.Type -or $_.Type -in @('NAT','ICS','ConstrainedICS')) -and
        (-not $_.ID -or ([guid]$_.ID -ne $id))
    })
    if ($foreign.Count -gt 0) {
        throw "Foreign HNS NAT/ICS network exists: $($foreign.Name -join ', '). Refusing to create or share it."
    }
    # On LTSC 2019 VMP-only the driver exists but its CIM provider cannot load.
    # Explicit --hns-nat opts into HNS ownership in this case; never reset NAT.
    try {
        $nats = @(Get-NetNat -ErrorAction Stop)
    } catch {
        if ($_.FullyQualifiedErrorId -match '0x80041013') { return }
        throw
    }
    foreach ($nat in $nats) {
        if ($owned.Count -ne 1 -or -not $nat.Name -or
            ($nat.Name -ne $env:CS_NETWORK -and $nat.Name -ne $owned[0].NatName) -or
            $nat.InternalIPInterfaceAddressPrefix -ne $prefix) {
            throw "Foreign or unverifiable WinNAT configuration: $($nat.Name). Refusing HNS NAT setup."
        }
    }
}
function AssertSandboxNat {
    AssertManagedNetwork
    try {
        $nats = @(Get-NetNat -ErrorAction Stop)
    } catch {
        if ($_.FullyQualifiedErrorId -match '0x80041013') {
            throw 'NetNat CIM provider unavailable (0x80041013). Use init --offline or explicitly test init --hns-nat; existing offline guests can use internet --hns-nat after stop.'
        }
        throw
    }
    $foreign = @($nats | Where-Object Name -ne $env:CS_NETWORK)
    if ($foreign.Count -gt 0) {
        $detail = ($foreign | ForEach-Object { "$($_.Name) [$($_.InternalIPInterfaceAddressPrefix)]" }) -join '; '
        throw "Existing WinNAT configuration: $detail. Refusing to alter or share another application's NAT. Use init --offline if only SSH is needed."
    }
    $owned = @($nats | Where-Object Name -eq $env:CS_NETWORK)
    if ($owned.Count -gt 1 -or ($owned.Count -eq 1 -and $owned[0].InternalIPInterfaceAddressPrefix -ne $prefix)) {
        throw 'Managed NAT prefix or identity mismatch'
    }
    if ($owned.Count -eq 1) { return $owned[0] }
}
try {
    AssertAdmin
    switch ($action) {
        'ssh_preflight' {
            foreach ($command in @('ssh.exe','ssh-keygen.exe')) {
                if (-not (Get-Command $command -ErrorAction SilentlyContinue)) { throw "Missing $command; enable Windows OpenSSH Client." }
            }
        }
        'network_legacy' {
            $owned = GetOwnedLegacyNetwork
            if ($null -eq $owned) { Write-Output 'null' }
            else { ConvertTo-Json -InputObject $owned -Depth 40 -Compress }
        }
        'network_preflight' {
            if ((Get-Service hns -ErrorAction Stop).Status -ne 'Running') { throw 'Host Network Service is not running.' }
            foreach ($command in @('ssh.exe','ssh-keygen.exe')) {
                if (-not (Get-Command $command -ErrorAction SilentlyContinue)) { throw "Missing $command; enable Windows OpenSSH Client." }
            }
            AssertManagedNetwork
            $adapter = $null
            if ($env:CS_INTERFACE_GUID) { $adapter = GetSandboxAdapterReady }
            AssertNoRouteConflict $adapter
            if ($env:CS_INTERNET -eq '1') {
                if ($env:CS_HNS_NAT -eq '1') { AssertHnsNat }
                else { $null = AssertSandboxNat }
            }
        }
        'network_host' {
            AssertManagedNetwork
            $adapter = GetSandboxAdapterReady
            AssertNoRouteConflict $adapter
            $conflict = Get-NetIPAddress -IPAddress $hostIp -AddressFamily IPv4 -ErrorAction SilentlyContinue | Where-Object InterfaceIndex -ne $adapter.ifIndex
            if ($conflict) { throw "Host IP $hostIp is assigned on a different adapter." }
            $ip = Get-NetIPAddress -InterfaceIndex $adapter.ifIndex -IPAddress $hostIp -AddressFamily IPv4 -ErrorAction SilentlyContinue
            if ($ip -and $ip.PrefixLength -ne 24) { throw 'Managed adapter IP prefix mismatch' }
            if ($env:CS_HNS_NAT -eq '1') {
                # The gateway must be allocated by HNS itself. Do not readdress
                # an HNS NAT interface or create a second standalone NAT.
                AssertHnsNat
                for ($i=0; $i -lt 40 -and (-not $ip -or $ip.AddressState -ne 'Preferred'); $i++) {
                    Start-Sleep -Milliseconds 250
                    $ip = Get-NetIPAddress -InterfaceIndex $adapter.ifIndex -IPAddress $hostIp -AddressFamily IPv4 -ErrorAction SilentlyContinue
                }
                if (-not $ip -or $ip.PrefixLength -ne 24 -or $ip.AddressState -ne 'Preferred') {
                    throw "HNS NAT did not assign usable gateway $hostIp/24; refusing to change its address. Inspect HNS metadata."
                }
                break
            }
            if (-not $ip) { New-NetIPAddress -InterfaceIndex $adapter.ifIndex -IPAddress $hostIp -PrefixLength 24 | Out-Null }
            if ($env:CS_INTERNET -eq '1') {
                $owned = AssertSandboxNat
                if (-not $owned) {
                    New-NetNat -Name $env:CS_NETWORK -InternalIPInterfaceAddressPrefix $prefix | Out-Null
                }
            }
        }
        'network_cleanup' {
            AssertManagedNetwork
            $owned = @(Get-NetNat -ErrorAction Stop | Where-Object Name -eq $env:CS_NETWORK)
            if ($owned.Count -gt 1) { throw "Ambiguous managed NAT" }
            if ($owned) {
                if ($owned[0].InternalIPInterfaceAddressPrefix -ne $prefix) { throw 'Managed NAT prefix mismatch; refusing deletion' }
                $owned | Remove-NetNat -Confirm:$false
            }
        }
        'share' {
            $adapter = GetSandboxAdapterReady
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
