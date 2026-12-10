#Requires -Version 5.1
[CmdletBinding()]
param(
    [ValidateSet('build', 'publish', 'test')][string]$Action = 'publish'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$project = Join-Path $root 'launcher'
$out = Join-Path $root 'target\launcher'
New-Item -ItemType Directory -Path $out -Force | Out-Null
$env:DOTNET_CLI_HOME = Join-Path $out 'dotnet'
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:DOTNET_ADD_GLOBAL_TOOLS_TO_PATH = 'false'
$env:DOTNET_GENERATE_ASPNET_CERTIFICATE = 'false'
if (-not $env:NUGET_PACKAGES) { $env:NUGET_PACKAGES = Join-Path $env:USERPROFILE '.nuget\packages' }
Push-Location $project
try {
    if ($Action -eq 'test') {
        & (Join-Path $root 'tools\tests\test-launcher.ps1')
        exit $LASTEXITCODE
    }
    if ($Action -eq 'build') {
        & dotnet build Victory.Launcher.csproj -c Release --nologo -p:SelfContained=false -p:PublishSingleFile=false
    } else {
        & dotnet publish Victory.Launcher.csproj -c Release --nologo --self-contained true -p:BaseIntermediateOutputPath=../target/launcher/publish-obj/ -p:BaseOutputPath=../target/launcher/publish-bin/ -o (Join-Path $out 'publish')
    }
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if ($Action -eq 'publish') {
        $published = @(Get-ChildItem -LiteralPath (Join-Path $out 'publish') -File)
        if ($published.Count -ne 1 -or $published[0].Name -ne 'Vicio.exe') {
            throw 'Publish must contain only Vicio.exe. Inspect the output before distributing it.'
        }
        Write-Host "Self-contained launcher: $($published[0].FullName) ($($published[0].Length) bytes)"
    }
} finally { Pop-Location }
