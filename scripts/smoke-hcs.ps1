# Real Windows end-to-end test; run elevated with a user-provided existing image.
# Never downloads a VHDX or touches an existing sandbox. The test state is retained.
[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$Exe,
    [Parameter(Mandatory=$true)][string]$Image,
    [ValidateRange(256,2048)][int]$Memory=512,
    [string]$HomePath = (Join-Path $env:LOCALAPPDATA ("OpenVMLite-Smoke-" + [guid]::NewGuid().ToString("N"))),
    [switch]$Internet,
    [switch]$SerialLogin
)
$ErrorActionPreference='Stop'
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
    if ($Internet) { $initArgs += '--internet' }
    if ($SerialLogin) { $initArgs += '--serial-login' }
    Invoke-VM @initArgs
    $initialized=$true
    Invoke-VM start --boot-timeout 90
    Invoke-VM stats
    Invoke-VM exec uname -a
    Invoke-VM exec sh -c 'test -d /workspace && test -w /workspace && test -f /var/lib/cloud/instance/boot-finished && test -f /var/lib/codesandbox/packages-ready && command -v git && test -x /sbin/mount.cifs'
    Invoke-VM exec sh -c 'sudo cloud-init schema --system >/dev/null 2>&1 || { echo Cloud-init-schema-invalid; exit 1; }'
    Invoke-VM exec sudo cloud-init status --wait
    Invoke-VM exec sh -c 'sudo dpkg --audit >/tmp/ovml-dpkg-audit && test ! -s /tmp/ovml-dpkg-audit'
    Invoke-VM exec git --version
    Invoke-VM exec /sbin/mount.cifs -V
    Invoke-VM exec sh -c 'printf persistent > /workspace/.ovml-smoke'
    Invoke-VM stop
    Invoke-VM start
    Invoke-VM exec grep -Fxq persistent /workspace/.ovml-smoke
    Invoke-VM exec rm -f /workspace/.ovml-smoke
    Invoke-VM code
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
