# Mocked credential/state helpers: never start a VM or read real credentials.
$ErrorActionPreference = 'Stop'
$tokens = $null
$errors = $null
$source = Join-Path $PSScriptRoot '../deploy.ps1'
$ast = [System.Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw "Deploy script parse failed: $errors" }
foreach ($name in @('Get-VMMode')) {
    $definition = $ast.Find({
        param($node)
        $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name
    }, $true)
    if (-not $definition) { throw "Missing deploy helper $name" }
    . ([scriptblock]::Create($definition.Extent.Text))
}
$old = '{"network":{"internet":false}}' | ConvertFrom-Json
if ((Get-VMMode $old) -ne 'Offline') { throw 'Legacy state mode mismatch' }
if ((Get-VMMode ('{"network":{"internet":true,"hns_nat":true}}' | ConvertFrom-Json)) -ne 'HnsNat') {
    throw 'HNS mode mismatch'
}
if ((Get-VMMode ('{"network":{"internet":true}}' | ConvertFrom-Json)) -ne 'WinNat') {
    throw 'WinNAT mode mismatch'
}
if ((Get-VMMode ('{"console_only":true,"network":{"internet":false}}' | ConvertFrom-Json)) -ne 'ConsoleOnly') {
    throw 'Console mode mismatch'
}
# Credential generation and no-overwrite behavior are covered by Rust tests.
$scriptText = Get-Content -LiteralPath $source -Raw
if ($scriptText -notmatch 'account.txt' -or $scriptText -match '--save-account|--serial-login|Local serial login: developer /') {
    throw 'Deployment must delegate credential persistence to the native CLI'
}
Write-Host 'PASS: deploy mode compatibility and native account persistence contract'

# Exercise the actual param block and path initialization in a separate
# Windows PowerShell -File invocation. Stop before admin checks or host actions.
$boundary = '$identity = [Security.Principal.WindowsIdentity]::GetCurrent()'
$index = $scriptText.IndexOf($boundary, [StringComparison]::Ordinal)
if ($index -lt 0) { throw 'Missing deployment preflight boundary' }
$root = Join-Path ([IO.Path]::GetTempPath()) ('ovml deploy path test ' + [guid]::NewGuid().ToString('N'))
$scriptDir = Join-Path $root 'portable'
$callerDir = Join-Path $root 'caller'
$fixture = Join-Path $scriptDir 'deploy.ps1'
New-Item -ItemType Directory -Path $scriptDir,$callerDir | Out-Null
try {
    $probe = $scriptText.Substring(0,$index) + @'

[pscustomobject]@{ Exe=$Exe; Image=$Image; HomePath=$HomePath } | ConvertTo-Json -Compress
'@
    Set-Content -LiteralPath $fixture -Value $probe -Encoding UTF8
    $powershell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    Push-Location -LiteralPath $callerDir
    try {
        $output = & $powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $fixture
        if ($LASTEXITCODE -ne 0) { throw 'Default deployment path binding failed' }
        $paths = ($output | Out-String) | ConvertFrom-Json
        foreach ($pair in @(
            @{Actual=$paths.Exe; Expected=(Join-Path $scriptDir 'open-vm-lite.exe')},
            @{Actual=$paths.Image; Expected=(Join-Path $scriptDir 'debian12.vhdx')},
            @{Actual=$paths.HomePath; Expected=(Join-Path $scriptDir 'OpenVMLite')}
        )) {
            if ($pair.Actual -ne $pair.Expected) { throw "Default path mismatch: $($pair.Actual)" }
        }
        $output = & $powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $fixture -Exe '.\custom.exe' -Image '.\custom.vhdx' -HomePath '.\custom-home'
        if ($LASTEXITCODE -ne 0) { throw 'Explicit deployment path binding failed' }
        $paths = ($output | Out-String) | ConvertFrom-Json
        if ($paths.Exe -ne '.\custom.exe' -or $paths.Image -ne '.\custom.vhdx' -or $paths.HomePath -ne '.\custom-home') {
            throw 'Explicit deployment paths were unexpectedly replaced'
        }
    } finally { Pop-Location }
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
Write-Host 'PASS: deployment default and explicit paths under Windows PowerShell 5.1 -File'
