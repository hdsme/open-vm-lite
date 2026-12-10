$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$action = $env:CS_ACTION
$name = $env:CS_NAME
$owner = "OpenVMLite:$name"
$switch = "$name-switch"
$nat = "$name-nat"
$alias = "vEthernet ($switch)"
$hostIp = '192.168.230.1'
$guestIp = '192.168.230.2'
$prefix = '192.168.230.0/24'
function OwnedVM {
    $vm = Get-VM -Name $name -ErrorAction Stop
    if ($vm.Notes -ne $owner) { throw 'VM ownership mismatch; refusing operation' }
    $vm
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
        build = [int]$os.BuildNumber
        architecture = $os.OSArchitecture
        cpu = $cpu.Name
        logical_processors = $cpu.NumberOfLogicalProcessors
        virtualization = $cpu.VirtualizationFirmwareEnabled
        slat = $cpu.SecondLevelAddressTranslationExtensions
        hypervisor = $system.HypervisorPresent
        available_mb = AvailableMB
        hyperv_cmdlets = [bool](Get-Command Get-VM -ErrorAction SilentlyContinue)
        ssh = [bool](Get-Command ssh.exe -ErrorAction SilentlyContinue)
        ssh_keygen = [bool](Get-Command ssh-keygen.exe -ErrorAction SilentlyContinue)
    } | ConvertTo-Json -Compress
    exit
}
Import-Module Hyper-V -ErrorAction Stop
switch ($action) {
    'create' {
        $mb = [int]$env:CS_MEMORY
        AssertMemory $mb
        if (Get-VM -Name $name -ErrorAction SilentlyContinue) { throw 'VM already exists' }
        if (Get-VMSwitch -Name $switch -ErrorAction SilentlyContinue) { throw 'Switch already exists' }
        if (Get-NetIPAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue | Where-Object { $_.IPAddress -like '192.168.230.*' }) { throw 'Sandbox subnet already in use' }
        if ($env:CS_INTERNET -eq '1' -and (Get-NetNat -ErrorAction Stop)) { throw 'Existing WinNAT found; refusing to modify shared NAT configuration' }
        $madeSwitch = $false; $madeNat = $false; $madeVm = $false
        try {
            New-VMSwitch -Name $switch -SwitchType Internal | Out-Null
            $madeSwitch = $true
            New-NetIPAddress -InterfaceAlias $alias -IPAddress $hostIp -PrefixLength 24 | Out-Null
            if ($env:CS_INTERNET -eq '1') {
                New-NetNat -Name $nat -InternalIPInterfaceAddressPrefix $prefix | Out-Null
                $madeNat = $true
            }
            New-VM -Name $name -Generation 2 -MemoryStartupBytes ($mb * 1MB) -VHDPath $env:CS_DISK -SwitchName $switch -Path $env:CS_ROOT | Out-Null
            $madeVm = $true
            Set-VM -Name $name -Notes $owner -AutomaticStartAction Nothing -AutomaticStopAction ShutDown -AutomaticCheckpointsEnabled $false
            Set-VMMemory -VMName $name -DynamicMemoryEnabled $false -StartupBytes ($mb * 1MB)
            Set-VMProcessor -VMName $name -Count 1 -Maximum 70 -RelativeWeight 50 -ExposeVirtualizationExtensions $false
            Set-VMNetworkAdapter -VMName $name -StaticMacAddress $env:CS_MAC -MacAddressSpoofing Off
            Set-VMFirmware -VMName $name -EnableSecureBoot Off -FirstBootDevice (Get-VMHardDiskDrive -VMName $name | Select-Object -First 1)
            Add-VMDvdDrive -VMName $name -Path $env:CS_SEED
        } catch {
            if ($madeVm) { Remove-VM -Name $name -Force -ErrorAction SilentlyContinue }
            if ($madeNat) { Remove-NetNat -Name $nat -Confirm:$false -ErrorAction SilentlyContinue }
            if ($madeSwitch) { Remove-VMSwitch -Name $switch -Force -ErrorAction SilentlyContinue }
            throw
        }
    }
    'start' {
        $vm = OwnedVM
        if ($vm.State -eq 'Running') { break }
        if ($vm.State -ne 'Off') { throw "Unexpected VM state: $($vm.State)" }
        AssertMemory ([int]($vm.MemoryStartup / 1MB))
        Start-VM -VM $vm | Out-Null
    }
    'stop' {
        $vm = OwnedVM
        if ($vm.State -eq 'Running') { Stop-VM -VM $vm -Confirm:$false }
        elseif ($vm.State -ne 'Off') { throw "Unexpected VM state: $($vm.State)" }
    }
    'status' {
        $vm = OwnedVM
        [pscustomobject]@{ state = [string]$vm.State; cpu_percent = $vm.CPUUsage; memory_assigned_mb = [math]::Round($vm.MemoryAssigned / 1MB); memory_configured_mb = [math]::Round($vm.MemoryStartup / 1MB); host_available_mb = AvailableMB } | ConvertTo-Json -Compress
    }
    'share' {
        $null = OwnedVM
        $share = $env:CS_SHARE
        $account = $env:CS_ACCOUNT
        $path = $env:CS_SOURCE
        if (Get-SmbShare -Name $share -ErrorAction SilentlyContinue) { throw 'Share already exists; unmount it first' }
        if ($env:CS_RO -eq '1') {
            New-SmbShare -Name $share -Path $path -ReadAccess $account -EncryptData $true -CachingMode None | Out-Null
        } else {
            New-SmbShare -Name $share -Path $path -ChangeAccess $account -EncryptData $true -CachingMode None | Out-Null
        }
        try {
            New-NetFirewallRule -Name $share -DisplayName $share -Direction Inbound -Action Allow -Protocol TCP -LocalPort 445 -LocalAddress $hostIp -RemoteAddress $guestIp -InterfaceAlias $alias -Profile Any | Out-Null
        } catch {
            Remove-SmbShare -Name $share -Force -ErrorAction SilentlyContinue
            throw
        }
    }
    'unshare' {
        $null = OwnedVM
        $share = $env:CS_SHARE
        if (-not $share.StartsWith("$name-")) { throw 'Invalid managed share' }
        Get-SmbShare -Name $share -ErrorAction SilentlyContinue | Remove-SmbShare -Force
        Get-NetFirewallRule -Name $share -ErrorAction SilentlyContinue | Remove-NetFirewallRule
    }
    default { throw "Unknown action: $action" }
}
