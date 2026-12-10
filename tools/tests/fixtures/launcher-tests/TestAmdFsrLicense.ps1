param(
    [Parameter(Mandatory = $true)][string]$Repository,
    [Parameter(Mandatory = $true)][string]$OutputDirectory
)
$ErrorActionPreference = 'Stop'
$source = Join-Path $Repository 'scripts\get-amd-fsr.ps1'
$tokens = $null
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw 'AMD helper has parse errors.' }
$branch = $ast.Find({ param($node)
    $node -is [Management.Automation.Language.IfStatementAst] -and
    $node.Extent.Text.StartsWith('if (Test-Path -LiteralPath $license -PathType Leaf)')
}, $true)
if ($null -eq $branch) { throw 'Canonical cached-license branch was not found.' }
$run = [scriptblock]::Create($branch.Extent.Text)
$base = 'https://fixture.invalid/FidelityFX'
$bin = Join-Path $OutputDirectory ('license-fixture-' + [Guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($bin) | Out-Null
$license = Join-Path $bin 'amd-fidelityfx-license.md'
$ProgressDirectory = ''
$script:transfers = 0
$script:offline = $true
function Get-File([string]$Url, [string]$To) {
    $script:transfers++
    if ($script:offline) { throw 'Network unavailable in offline fixture.' }
    if ($Url -ne "$base/docs/license.md") { throw 'Unexpected license URL.' }
    [IO.File]::WriteAllText("$To.part", 'new fixture license')
    "$To.part"
}
function Check([bool]$Value, [string]$Label) {
    if (!$Value) { throw $Label }
    Write-Host "PASS $Label"
}
try {
    [IO.File]::WriteAllText($license, 'cached fixture license')
    . $run
    Check ($script:transfers -eq 0 -and [IO.File]::ReadAllText($license) -eq 'cached fixture license') 'Cached license requires no network transfer and keeps bytes'
    Remove-Item -LiteralPath $license
    $script:offline = $false
    . $run
    Check ($script:transfers -eq 1 -and [IO.File]::ReadAllText($license) -eq 'new fixture license') 'Missing license still transfers and publishes'
    $script:offline = $true
    . $run
    Check ($script:transfers -eq 1) 'Prepared license survives offline post-consent helper pass'
    Remove-Item -LiteralPath $license
    $script:offline = $false
    $ProgressDirectory = $bin
    . (Join-Path $Repository 'scripts\sdk-download-progress.ps1')
    . $run
    Check ($script:transfers -eq 2 -and [IO.File]::ReadAllText($license) -eq 'new fixture license') 'Missing progress-mode license retains canonical publish path'
    [IO.File]::WriteAllText((Join-Path $OutputDirectory 'amd-license-result.json'), '{"passed":4,"network":false,"scope":"canonical license branch only; no DLL or runtime consent validation"}')
} finally {
    if (Test-Path -LiteralPath $license) { Remove-Item -LiteralPath $license }
    $part = "$license.part"
    if (Test-Path -LiteralPath $part) { Remove-Item -LiteralPath $part }
    Remove-Item -LiteralPath $bin
}
