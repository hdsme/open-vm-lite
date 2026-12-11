# Real Windows end-to-end test; run elevated with a user-provided existing image.
# Never downloads a VHDX or touches an existing sandbox. The test state is retained.
[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$Exe,
    [Parameter(Mandatory=$true)][string]$Image,
    [ValidateRange(256,2048)][int]$Memory=512,
    [string]$HomePath = (Join-Path $env:LOCALAPPDATA ("OpenVMLite-Smoke-" + [guid]::NewGuid().ToString("N"))),
    [switch]$Internet, # legacy explicit enable
    [switch]$Offline,
    [switch]$InternetMigration,
    [switch]$HnsNat, # opt-in experimental native HNS NAT
    [switch]$SerialLogin # legacy no-op: account.txt is always generated
)
$ErrorActionPreference='Stop'
if ($Offline -and ($Internet -or $InternetMigration -or $HnsNat)) { throw 'Offline conflicts with Internet/InternetMigration/HnsNat' }
$exePath=(Resolve-Path -LiteralPath $Exe).Path
$imagePath=(Resolve-Path -LiteralPath $Image).Path
if (Test-Path -LiteralPath $HomePath) { throw 'Smoke test needs an unused HomePath' }
function Invoke-VM {
    & $exePath --home $HomePath @args
    if ($LASTEXITCODE -ne 0) { throw "Open VM Lite command failed ($LASTEXITCODE): $args" }
}
$initialized=$false
try {
    Invoke-VM doctor
    Invoke-VM hcs-check
    $initArgs=@('init','--image',$imagePath,'--memory',"$Memory")
    if ($Offline -or $InternetMigration) { $initArgs += '--offline' } elseif ($Internet) { $initArgs += '--internet' }
    if ($HnsNat -and -not $InternetMigration) { $initArgs += '--hns-nat' }
    Invoke-VM @initArgs
    $initialized=$true
    if (-not (Test-Path -LiteralPath (Join-Path $HomePath "account.txt") -PathType Leaf)) { throw "Missing automatic account.txt" }
    Invoke-VM start --boot-timeout 90
    Invoke-VM stats
    Invoke-VM exec uname -a
    Invoke-VM exec sh -c 'test -d /workspace && test -w /workspace && test -f /var/lib/cloud/instance/boot-finished && test -f /var/lib/codesandbox/packages-ready && command -v git && test -x /sbin/mount.cifs'
    Invoke-VM exec sh -c 'sudo cloud-init schema --system >/dev/null 2>&1 || { echo Cloud-init-schema-invalid; exit 1; }'
    Invoke-VM exec sudo cloud-init status --wait
    Invoke-VM exec sh -c 'sudo dpkg --audit >/tmp/ovml-dpkg-audit && test ! -s /tmp/ovml-dpkg-audit'
    Invoke-VM exec git --version
    Invoke-VM exec /sbin/mount.cifs -V
    if ($InternetMigration) {
        if ($HnsNat) {
            Invoke-VM stop
            Invoke-VM internet --hns-nat
            Invoke-VM internet --hns-nat
        } else { Invoke-VM internet; Invoke-VM internet }
    }
    if (-not $Offline) {
        Invoke-VM exec ip -4 route show default
        Invoke-VM exec getent ahostsv4 update.code.visualstudio.com
        Invoke-VM exec curl -I --connect-timeout 10 --max-time 30 https://update.code.visualstudio.com/
    }
    Invoke-VM exec sh -c 'printf persistent > /workspace/.ovml-smoke'
    Invoke-VM stop
    Invoke-VM start
    Invoke-VM exec grep -Fxq persistent /workspace/.ovml-smoke
    if (-not $Offline) {
        Invoke-VM exec getent ahostsv4 update.code.visualstudio.com
        Invoke-VM exec curl -I --connect-timeout 10 --max-time 30 https://update.code.visualstudio.com/
    }
    Invoke-VM exec rm -f /workspace/.ovml-smoke
    # Test registration against a disposable config, never change the user's SSH config.
    $testConfig = Join-Path $HomePath 'smoke-ssh-config'
    $originalConfig = "Host unrelated`r`n    User git`r`n"
    [IO.File]::WriteAllText($testConfig, $originalConfig)
    Invoke-VM code --config $testConfig --alias ovml-smoke
    $registered = Get-Content -LiteralPath $testConfig -Raw
    Invoke-VM code --config $testConfig --alias ovml-smoke
    if ((Get-Content -LiteralPath $testConfig -Raw) -cne $registered) { throw 'SSH config registration is not idempotent' }
    $registration = Invoke-VM code --config $testConfig --alias ovml-smoke --status | ConvertFrom-Json
    if (-not $registration.registered -or -not $registration.matches_expected) { throw 'SSH registration mismatch' }
    & ssh.exe -F $testConfig -o ConnectTimeout=5 ovml-smoke uname -a
    if ($LASTEXITCODE -ne 0) { throw 'SSH alias authentication failed' }
    Invoke-VM code --config $testConfig --alias ovml-smoke --unregister
    if ((Get-Content -LiteralPath $testConfig -Raw) -cne $originalConfig) { throw 'Unregister changed unrelated SSH config' }
    Invoke-VM down
    Invoke-VM stats
    Write-Host 'PASS: clean init, cloud-init schema, package audit, authenticated SSH, guest tools, restart persistence, SSH config and network teardown.'
} finally {
    if ($initialized) {
        # Graceful cleanup only. Never force-kill the VM automatically.
        try { Invoke-VM down } catch { Write-Warning "Cleanup requires manual inspection: $_" }
    }
    Write-Host "Test state retained at $HomePath"
}
