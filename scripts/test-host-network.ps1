# No hypervisor required: exercise actual helper functions using mocked Windows routes.
$ErrorActionPreference = 'Stop'
$tokens = $null
$errors = $null
$source = Join-Path $PSScriptRoot '../src/host.ps1'
$ast = [System.Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw "Host script parse failed: $errors" }
$helpers = @('AssertManagedNetwork','GetSandboxAdapter','PrefixOverlap','AssertNoRouteConflict','AssertSandboxNat','GetOwnedLegacyNetwork','AssertHnsNat')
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

# HNS NAT is explicit, never alters foreign NAT, and only accepts the known
# NetNat CIM provider-load failure on this experimental path.
$env:CS_NETWORK_ID = '87442d4d-0000-4000-8000-000000000001'
$script:legacyNetworks = @()
$script:nats = @()
$script:natError = $null
function Get-HnsNetwork {
    param($ErrorAction)
    $script:legacyNetworks
}
function Get-NetNat {
    param($ErrorAction)
    if ($script:natError) {
        Write-Error -Message 'Mock CIM error' -ErrorId $script:natError -ErrorAction Stop
    }
    $script:nats
}
AssertHnsNat
$script:natError = 'HRESULT 0x80041013'
AssertHnsNat
$blocked = $false
try { AssertSandboxNat | Out-Null } catch {
    if ($_.Exception.Message -notlike '*--hns-nat*') { throw }
    $blocked = $true
}
if (-not $blocked) { throw 'Default WinNAT must fail if provider unavailable' }
$script:natError = 'HRESULT 0x80070005'
$blocked = $false
try { AssertHnsNat } catch { $blocked = $true }
if (-not $blocked) { throw 'Access denied must not be ignored' }
$script:natError = 'HRESULT 0x80041013'
$script:legacyNetworks = @([pscustomobject]@{ID='11111111-1111-4111-8111-111111111111'; Name='Foreign'; Type='nat'})
$blocked = $false
try { AssertHnsNat } catch { $blocked = $true }
if (-not $blocked) { throw 'Foreign HNS NAT must be rejected even if CIM unavailable' }
$script:legacyNetworks = @([pscustomobject]@{ID=$env:CS_NETWORK_ID; Name=$env:CS_NETWORK; Type='nat'; NatName='Managed-Nat'})
AssertHnsNat
if ((GetOwnedLegacyNetwork).Name -ne $env:CS_NETWORK) { throw 'Owned legacy network lookup failed' }
$script:natError = $null
$script:nats = @([pscustomobject]@{Name='Managed-Nat'; InternalIPInterfaceAddressPrefix=$prefix})
AssertHnsNat
$script:nats = @([pscustomobject]@{Name='Foreign-Nat'; InternalIPInterfaceAddressPrefix=$prefix})
$blocked = $false
try { AssertHnsNat } catch { $blocked = $true }
if (-not $blocked) { throw 'Foreign standalone NAT must be rejected when CIM available' }
$script:legacyNetworks[0].Name = 'Foreign'
$blocked = $false
try { GetOwnedLegacyNetwork | Out-Null } catch { $blocked = $true }
if (-not $blocked) { throw 'Mismatched legacy network name accepted' }
Write-Host 'PASS: HNS NAT explicit compatibility path, ownership checks and provider error handling'
