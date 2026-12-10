# No hypervisor required: exercise actual helper functions using mocked Windows routes.
$ErrorActionPreference = 'Stop'
$tokens = $null
$errors = $null
$source = Join-Path $PSScriptRoot '../src/host.ps1'
$ast = [System.Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw "Host script parse failed: $errors" }
$helpers = @('AssertManagedNetwork','GetSandboxAdapter','PrefixOverlap','AssertNoRouteConflict','AssertSandboxNat')
foreach ($name in $helpers) {
    $definition = $ast.Find({
        param($node)
        $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name
    }, $true)
    if (-not $definition) { throw "Missing host function $name" }
    . ([scriptblock]::Create($definition.Extent.Text))
}
$prefix = '192.168.230.0/24'
$env:CS_NETWORK = 'OpenVMLite-87442d4d'
$env:CS_INTERFACE_GUID = 'ff4873bb-2079-469a-b200-6b23bf8d0905'
function Get-NetAdapter {
    param([switch]$IncludeHidden, $ErrorAction)
    [pscustomobject]@{ Name='OpenVMLite-8744'; InterfaceGuid='{FF4873BB-2079-469A-B200-6B23BF8D0905}'; ifIndex=42 }
    [pscustomobject]@{ Name='vEthernet (OpenVMLite-87442d4d)'; InterfaceGuid='{11111111-1111-4111-8111-111111111111}'; ifIndex=99 }
}
function Get-NetRoute {
    param($AddressFamily, $ErrorAction)
    $script:routes
}
$adapter = GetSandboxAdapter
if ($adapter.ifIndex -ne 42) { throw 'Adapter must be resolved by GUID, never alias' }
$script:routes = @(
    [pscustomobject]@{ DestinationPrefix='192.168.230.0/24'; InterfaceAlias='OpenVMLite-8744'; InterfaceIndex=42 },
    [pscustomobject]@{ DestinationPrefix='192.168.230.1/32'; InterfaceAlias='OpenVMLite-8744'; InterfaceIndex=42 },
    [pscustomobject]@{ DestinationPrefix='0.0.0.0/0'; InterfaceAlias='Wi-Fi'; InterfaceIndex=3 },
    [pscustomobject]@{ DestinationPrefix='192.168.231.0/24'; InterfaceAlias='Wi-Fi'; InterfaceIndex=3 }
)
AssertNoRouteConflict $adapter
Write-Host 'PASS: own routes allowed, unrelated routes ignored'
foreach ($cidr in @('192.168.230.0/24','192.168.0.0/16','192.168.230.2/32')) {
    $script:routes = @([pscustomobject]@{ DestinationPrefix=$cidr; InterfaceAlias='Foreign-VPN'; InterfaceIndex=99 })
    $blocked = $false
    try { AssertNoRouteConflict $adapter } catch {
        if ($_.Exception.Message -notlike '*Foreign-VPN*') { throw }
        $blocked = $true
    }
    if (-not $blocked) { throw "Foreign overlapping route accepted: $cidr" }
}
Write-Host 'PASS: foreign overlaps blocked with route diagnostics'
$script:routes = @([pscustomobject]@{ DestinationPrefix='192.168.230.0/24'; InterfaceAlias='Existing-Network'; InterfaceIndex=42 })
$blocked = $false
try { AssertNoRouteConflict $null } catch { $blocked = $true }
if (-not $blocked) { throw 'Initial creation must not ignore existing routes' }
Write-Host 'PASS: initial creation rejects existing routes'

# NAT checks must not modify existing Windows NAT configurations.
function Get-NetNat {
    param($ErrorAction)
    $script:nats
}
$script:nats = @()
if (AssertSandboxNat) { throw 'Unexpected NAT on empty host' }
$script:nats = @([pscustomobject]@{Name=$env:CS_NETWORK; InternalIPInterfaceAddressPrefix=$prefix})
if ((AssertSandboxNat).Name -ne $env:CS_NETWORK) { throw 'Owned NAT must be reusable' }
Write-Host 'PASS: empty NAT and owned NAT accepted'
foreach ($nats in @(
    @{Items=@([pscustomobject]@{Name='OtherApp'; InternalIPInterfaceAddressPrefix='172.20.0.0/16'})},
    @{Items=@([pscustomobject]@{Name=$env:CS_NETWORK; InternalIPInterfaceAddressPrefix='192.168.1.0/24'})}
)) {
    $script:nats = $nats.Items
    $blocked=$false
    try { $null=AssertSandboxNat } catch { $blocked=$true }
    if (-not $blocked) { throw 'Foreign or mismatched NAT accepted' }
}
Write-Host 'PASS: foreign NAT and wrong prefix rejected'
