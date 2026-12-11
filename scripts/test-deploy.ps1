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
