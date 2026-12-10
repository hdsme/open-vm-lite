# Real Windows end-to-end test; run elevated with a user-provided existing image.
# Never downloads a VHDX or touches an existing sandbox. The test state is retained.
[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$Exe,
    [Parameter(Mandatory=$true)][string]$Image,
    [ValidateRange(256,2048)][int]$Memory=512,
    [string]$HomePath = (Join-Path $env:LOCALAPPDATA ("OpenVMLite-Smoke-" + [guid]::NewGuid().ToString("N"))),
    [switch]$Internet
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
    Invoke-VM @initArgs
    $initialized=$true
    Invoke-VM start
    Invoke-VM stats
    Invoke-VM exec uname -a
    Invoke-VM exec sh -c 'test -d /workspace && test -f /var/lib/cloud/instance/boot-finished && command -v git && test -x /sbin/mount.cifs'
    Invoke-VM exec sh -c 'printf persistent > /workspace/.ovml-smoke'
    Invoke-VM stop
    Invoke-VM start
    Invoke-VM exec sh -c 'test "$(cat /workspace/.ovml-smoke)" = persistent'
    Invoke-VM exec rm -f /workspace/.ovml-smoke
    Invoke-VM code
    Invoke-VM down
    Invoke-VM stats
    Write-Host 'PASS: HCS lifecycle, authenticated SSH, guest tools, persistent disk, SSH config and network teardown.'
} finally {
    if ($initialized) {
        # Graceful cleanup only. Never force-kill the VM automatically.
        try { Invoke-VM down } catch { Write-Warning "Cleanup requires manual inspection: $_" }
    }
    Write-Host "Test state retained at $HomePath"
}
