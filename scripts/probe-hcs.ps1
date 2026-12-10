# Diagnostic only: no Windows features, services, disks or networks are modified.
# Creates an empty, uniquely named HCS VM and releases its last handle.
# Run in 64-bit Windows PowerShell as Administrator.
$ErrorActionPreference = 'Stop'
if (-not [Environment]::Is64BitProcess) { throw 'Use 64-bit PowerShell.' }
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run PowerShell as Administrator.'
}
$os = Get-CimInstance Win32_OperatingSystem
if ([int]$os.BuildNumber -lt 17763) { throw 'HCS v2 requires build 17763 or later.' }
if ([math]::Floor($os.FreePhysicalMemory / 1024) -lt 1408) {
    throw 'Not enough available RAM for a 256 MiB probe with 1152 MiB host reserve.'
}
if (-not ('OpenVMLite.HcsProbe' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
namespace OpenVMLite {
    public static class HcsProbe {
        [DllImport("ComputeCore.dll", ExactSpelling = true)]
        public static extern IntPtr HcsCreateOperation(IntPtr context, IntPtr callback);
        [DllImport("ComputeCore.dll", ExactSpelling = true)]
        public static extern void HcsCloseOperation(IntPtr operation);
        [DllImport("ComputeCore.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
        public static extern int HcsCreateComputeSystem(string id, string configuration,
            IntPtr operation, IntPtr securityDescriptor, out IntPtr system);
        [DllImport("ComputeCore.dll", ExactSpelling = true)]
        public static extern int HcsWaitForOperationResult(IntPtr operation, uint timeoutMs, out IntPtr document);
        [DllImport("ComputeCore.dll", ExactSpelling = true)]
        public static extern void HcsCloseComputeSystem(IntPtr system);
        [DllImport("kernel32.dll", ExactSpelling = true)]
        public static extern IntPtr LocalFree(IntPtr memory);
    }
}
'@
}
# HCS schema 2.1, based on Microsoft's empty-VM operation completion sample.
$id = [guid]::NewGuid().ToString()
$config = @{
    SchemaVersion = @{ Major = 2; Minor = 1 }
    Owner = 'OpenVMLite-Probe'
    ShouldTerminateOnLastHandleClosed = $true
    VirtualMachine = @{
        Chipset = @{ Uefi = @{} }
        ComputeTopology = @{
            Memory = @{ Backing = 'Physical'; SizeInMB = 256 }
            Processor = @{ Count = 1 }
        }
    }
} | ConvertTo-Json -Depth 10 -Compress
$operation = [IntPtr]::Zero
$system = [IntPtr]::Zero
$document = [IntPtr]::Zero
$createHr = $null
$waitHr = $null
$result = $null
try {
    $operation = [OpenVMLite.HcsProbe]::HcsCreateOperation([IntPtr]::Zero, [IntPtr]::Zero)
    if ($operation -eq [IntPtr]::Zero) { throw 'HcsCreateOperation returned a null handle.' }
    $createHr = [OpenVMLite.HcsProbe]::HcsCreateComputeSystem($id, $config, $operation, [IntPtr]::Zero, [ref]$system)
    if ($createHr -ge 0) {
        $waitHr = [OpenVMLite.HcsProbe]::HcsWaitForOperationResult($operation, 30000, [ref]$document)
        if ($document -ne [IntPtr]::Zero) { $result = [Runtime.InteropServices.Marshal]::PtrToStringUni($document) }
    }
    [pscustomobject]@{
        build = [int]$os.BuildNumber
        probe_id = $id
        owner = 'OpenVMLite-Probe'
        memory_mb = 256
        create_hresult = ('0x{0:X8}' -f $createHr)
        wait_hresult = $(if ($null -ne $waitHr) { '0x{0:X8}' -f $waitHr } else { $null })
        created = ($createHr -ge 0 -and $null -ne $waitHr -and $waitHr -ge 0 -and $system -ne [IntPtr]::Zero)
        result_document = $result
    } | ConvertTo-Json -Depth 5
} finally {
    if ($document -ne [IntPtr]::Zero) { [void][OpenVMLite.HcsProbe]::LocalFree($document) }
    if ($system -ne [IntPtr]::Zero) { [OpenVMLite.HcsProbe]::HcsCloseComputeSystem($system) }
    if ($operation -ne [IntPtr]::Zero) { [OpenVMLite.HcsProbe]::HcsCloseOperation($operation) }
}
# Read-only enumeration to help verify the temporary system was cleaned up.
if (Test-Path "$env:windir\System32\hcsdiag.exe") {
    & "$env:windir\System32\hcsdiag.exe" list
}
