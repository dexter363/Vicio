#Requires -Version 5.1
[CmdletBinding()]
param([string]$Out, [switch]$SkipRender)
$ErrorActionPreference = 'Stop'
$root = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
if (-not $Out) { $Out = Join-Path $root ('target\launcher\verification-' + [DateTime]::UtcNow.ToString('yyyyMMddTHHmmss')) }
$Out = [IO.Path]::GetFullPath($Out)
New-Item -ItemType Directory -Path $Out -Force | Out-Null
. (Join-Path $root 'tools\lab\owned-process.ps1')
$env:DOTNET_CLI_HOME = Join-Path $root 'target\launcher\dotnet'
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:DOTNET_ADD_GLOBAL_TOOLS_TO_PATH = 'false'
$env:DOTNET_GENERATE_ASPNET_CERTIFICATE = 'false'
if (-not $env:NUGET_PACKAGES) { $env:NUGET_PACKAGES = Join-Path $env:USERPROFILE '.nuget\packages' }
$launcher = Join-Path $root 'target\launcher\publish\Vicio.exe'
if (-not (Test-Path -LiteralPath $launcher)) { throw 'Publish the launcher with tools\launcher.ps1 first.' }
$checks = New-Object Collections.Generic.List[string]
$children = New-Object Collections.Generic.List[int]
$failed = $null

function Check([bool]$Condition, [string]$Name) {
    if (-not $Condition) { throw "FAIL $Name" }
    $checks.Add($Name)
    Write-Host "PASS $Name"
}

function Invoke-Launcher([string[]]$Words, [int]$Expected = 0) {
    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = $launcher
    $start.Arguments = ($Words | ForEach-Object { Quote-EyeArgument $_ }) -join ' '
    $start.WorkingDirectory = $Out
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $process = [Diagnostics.Process]::Start($start)
    $stdout = $process.StandardOutput.ReadToEndAsync()
    $stderr = $process.StandardError.ReadToEndAsync()
    if (-not $process.WaitForExit(30000)) { $process.Kill(); throw 'CLI timed out.' }
    $text = $stdout.GetAwaiter().GetResult()
    $errors = $stderr.GetAwaiter().GetResult()
    $code = $process.ExitCode
    $process.Dispose()
    [IO.File]::AppendAllText((Join-Path $Out 'cli.log'), (($Words -join ' ') + "`r`nexit=$code`r`n$text$errors`r`n"))
    if ($code -ne $Expected) { throw "CLI exit $code, expected ${Expected}: $text $errors" }
    return $text
}

try {
    Push-Location (Join-Path $root 'launcher')
    try {
        & dotnet build (Join-Path $root 'tools\tests\fixtures\launcher-tests\LauncherTests.csproj') -c Release --nologo -p:PublishSingleFile=false *> (Join-Path $Out 'test-build.log')
        if ($LASTEXITCODE -ne 0) { throw "Test harness build failed: $Out\test-build.log" }
    } finally { Pop-Location }
    $probe = Join-Path $root 'target\launcher\tests-bin\Release\net10.0-windows\win-x64\LauncherTests.exe'
    & $probe --tests (Join-Path $Out 'service') *> (Join-Path $Out 'service-tests.log')
    Check ($LASTEXITCODE -eq 0) 'offline command-service checks'
    & $probe --precache-job-tests (Join-Path $Out 'precache-job') *> (Join-Path $Out 'precache-job.log')
    Check ($LASTEXITCODE -eq 0) 'precache cancellation stops descendants and releases the cache before restart'

    & $probe --gui-path-tests (Join-Path $Out 'gui-patch-path') *> (Join-Path $Out 'gui-patch-path.log')
    Check ($LASTEXITCODE -eq 0) 'disable a selected config-relative patch from a foreign working directory'
    & $probe --prompt-tests (Join-Path $Out 'startup-prompts') *> (Join-Path $Out 'startup-prompts.log')
    Check ($LASTEXITCODE -eq 0) 'startup consent transport, validation and cleanup'
    & $probe --gui-prompt-tests (Join-Path $Out 'gui-startup-prompts') *> (Join-Path $Out 'gui-startup-prompts.log')
    Check ($LASTEXITCODE -eq 0) 'startup consent dialog choices and remember binding'
    & $probe --play-console-tests (Join-Path $Out 'play-console') *> (Join-Path $Out 'play-console.log')
    Check ($LASTEXITCODE -eq 0) 'Play console follows and pauses correctly at both launcher sizes'
    & $probe --launcher-ux-tests (Join-Path $Out 'launcher-ux') *> (Join-Path $Out 'launcher-ux.log')
    Check ($LASTEXITCODE -eq 0) 'typed launcher controls and modal progress'
    & $probe --game-locator-tests (Join-Path $Out 'game-locator') *> (Join-Path $Out 'game-locator.log')
    Check ($LASTEXITCODE -eq 0) 'game search order and full precache marker'
    $game = Join-Path $Out 'game with spaces'
    New-Item -ItemType Directory -Path $game -Force | Out-Null
    [IO.File]::WriteAllText((Join-Path $game 'game_scarlett_master.exe'), 'synthetic fixture, not game content')
    $config = Join-Path $game 'victory.launcher.json'
    $runHome = Join-Path $Out 'home with spaces'
    $data = @{schema=1;runtime=$probe;game='game_scarlett_master.exe';home=$runHome;defaultProfile='Default';profiles=@{Default=@{console='series-s';precacheBeforeLaunch=$false;variables=@{VICTORY_TEST_VALUE='saved'};patches=@();arguments=@('title argument','--config','title-config')}}}
    [IO.File]::WriteAllText($config, ($data | ConvertTo-Json -Depth 8))
    $version = Invoke-Launcher @('--version')
    Check ($version -match 'Vicio') 'published executable CLI output and branding'
    $null = Invoke-Launcher @('launch','--config',$config,'--wait','--set','VICTORY_TEST_EXIT=7','--set','VICTORY_TEST_VALUE=space "quotes" trailing\') 7
    $seen = Get-Content -LiteralPath (Join-Path $runHome 'probe.json') -Raw | ConvertFrom-Json
    Check ($seen.variables.VICTORY_TEST_VALUE -eq 'space "quotes" trailing\') 'literal argument and environment quoting'
    Check ($seen.args -contains '--series-s' -and $seen.args -contains 'title argument') 'console profile and title arguments'
    Check ($seen.args -contains '--launcher-prompts' -and $seen.variables.VICTORY_LAUNCHER_PROMPTS -eq 'stdio') 'versioned startup consent transport is enabled for the owned runtime'
    $promptHome = Join-Path $Out 'redirected-consent'
    $unattended = Invoke-Launcher @('launch','--config',$config,'--home',$promptHome,'--wait','--set','VICTORY_TEST_STARTUP_PROMPT=required') 17
    $promptResponse = Get-ChildItem -LiteralPath (Join-Path $promptHome 'launcher\runs') -Recurse -Filter 'prompt-response.*.json' -File
    $decline = Get-Content -LiteralPath $promptResponse.FullName -Raw | ConvertFrom-Json
    Check ($decline.decision -eq 'decline' -and $decline.remember -eq $false -and $unattended -match 'no interactive consent') 'packaged CLI declines a redirected required startup prompt without persisting the choice'
    $null = Invoke-Launcher @('precache','--config',$config,'--stage','shaders','--jobs','3')
    $seen = Get-Content -LiteralPath (Join-Path $runHome 'probe.json') -Raw | ConvertFrom-Json
    Check ($seen.args -contains '--precache-only' -and $seen.args -contains '--precache-jobs' -and $seen.args -notcontains 'title argument') 'precache-only canonical settings path'
    $launch = Invoke-Launcher @('launch','--config',$config,'--set','VICTORY_TEST_DURATION_MS=10000') | ConvertFrom-Json
    $children.Add([int]$launch.pid)
    $deadline = [DateTime]::UtcNow.AddSeconds(4)
    while (-not (Test-Path (Join-Path $launch.control 'capabilities.txt')) -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 50 }
    $receipt = Invoke-Launcher @('settings','apply','--config',$config,'--set','VICTORY_FPS_LINE=0','--timeout','3') | ConvertFrom-Json
    Check ($receipt.status[0] -eq 'applied' -and $receipt.'effective:VICTORY_FPS_LINE'[0] -eq '0') 'session-bound applied live receipt (synthetic runtime)'
    $null = Invoke-Launcher @('settings','apply','--config',$config,'--set','VICTORY_NOT_LIVE=1') 1
    Check $true 'unsupported live variable rejected before publication'
    foreach ($childId in $children) { Stop-Process -Id $childId -ErrorAction SilentlyContinue }
    $children.Clear()
    $launch = Invoke-Launcher @('launch','--config',$config,'--set','VICTORY_TEST_DURATION_MS=10000','--set','VICTORY_TEST_NO_PRESENT=1') | ConvertFrom-Json
    $children.Add([int]$launch.pid)
    $deadline = [DateTime]::UtcNow.AddSeconds(4)
    while (-not (Test-Path (Join-Path $launch.control 'capabilities.txt')) -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 50 }
    $pending = Invoke-Launcher @('settings','apply','--config',$config,'--set','VICTORY_FPS_LINE=0','--timeout','0.3') 3
    Check ($pending -match 'Pending:') 'no-present request stays pending with exit 3'

    $restartHome = Join-Path $Out 'restart with requirements'
    $package = Join-Path $Out 'restart patch package'
    $null = New-Item -ItemType Directory -Path $package
    $image = Join-Path $package 'image.dll'
    [IO.File]::WriteAllText($image, 'synthetic patch image; this probe does not load native code')
    $imageHash = (Get-FileHash -LiteralPath $image).Hash.ToLowerInvariant()
    $fixtureRuntimeDll = Join-Path (Split-Path -Parent $probe) 'victory_runtime.dll'
    $marker = [IO.File]::Open($fixtureRuntimeDll, [IO.FileMode]::CreateNew)
    $marker.Dispose()
    try {
        $runtimeHash = (Get-FileHash -LiteralPath $fixtureRuntimeDll).Hash.ToLowerInvariant()
        $manifest = Join-Path $package 'manifest.json'
        [IO.File]::WriteAllText($manifest, (@{
            schema=1;id='restart-proof';kind='image';baseIdentity='0123456789abcdef';runtimeSha256=$runtimeHash
            image='image.dll';imageSha256=$imageHash;variables=@{VICTORY_FPS_LINE='0'};activation='live-compatible';cacheEffect='preserve'
        } | ConvertTo-Json))
        $start = @('launch','--wait','--config',$config,'--home',$restartHome,'--patch',$manifest,'--set')
        $null = Invoke-Launcher ($start + 'VICTORY_FPS_LINE=1') 1
        Check (-not (Test-Path -LiteralPath (Join-Path $restartHome 'launcher/current.json'))) 'selected image with incompatible launch requirement is refused'
        $null = Invoke-Launcher ($start + 'VICTORY_FPS_LINE=0')
        $pointer = Join-Path $restartHome 'launcher/current.json'
        $firstPath = (Get-Content -LiteralPath $pointer -Raw | ConvertFrom-Json).record
        $first = Get-Content -LiteralPath $firstPath -Raw | ConvertFrom-Json
        $proof = Get-Content -LiteralPath (Join-Path $first.control 'initial-patch.txt') -Raw
        Check ($proof -match '(?m)^require:VICTORY_FPS_LINE=0$' -and $proof -match "(?m)^sha256=$imageHash$" -and
            $proof -match "(?m)^token=$($first.token)$") 'initial aggregate records authenticated required settings and image digest'
        $null = Invoke-Launcher @('__restart-session',$firstPath)
        $nextPath = (Get-Content -LiteralPath $pointer -Raw | ConvertFrom-Json).record
        $next = Get-Content -LiteralPath $nextPath -Raw | ConvertFrom-Json
        $nextProof = Get-Content -LiteralPath (Join-Path $next.control 'initial-patch.txt') -Raw
        Check ($next.id -ne $first.id -and $next.token -ne $first.token -and $nextProof -match '(?m)^require:VICTORY_FPS_LINE=0$') 'F1 handoff preserves the startup requirement in a fresh session'

        $startupProof = @('schema=1',"token=$($next.token)","pid=$($next.pid)",'id=startup',
            'status=applied','generation=1',"image=$image","sha256=$imageHash",'require:VICTORY_FPS_LINE=0')
        $activePath = Join-Path $next.control 'active-patch.txt'
        [IO.File]::WriteAllLines($activePath, @($startupProof -replace '^id=startup$', 'id=startup-extra'))
        $null = Invoke-Launcher @('__restart-session',$nextPath) 1
        [IO.File]::WriteAllLines($activePath, @($startupProof -replace '^generation=1$', 'generation=0'))
        $null = Invoke-Launcher @('__restart-session',$nextPath) 1
        Check (((Get-Content -LiteralPath $pointer -Raw | ConvertFrom-Json).record) -eq $nextPath) 'F1 rejects a lookalike startup ID and a zero generation'
        [IO.File]::WriteAllLines($activePath, $startupProof)
        $null = Invoke-Launcher @('__restart-session',$nextPath)
        $startupPath = (Get-Content -LiteralPath $pointer -Raw | ConvertFrom-Json).record
        $startup = Get-Content -LiteralPath $startupPath -Raw | ConvertFrom-Json
        $startupReplay = Get-Content -LiteralPath (Join-Path $startup.control 'initial-patch.txt') -Raw
        Check ($startup.id -ne $next.id -and $startupReplay -match '(?m)^require:VICTORY_FPS_LINE=0$') 'F1 accepts the runtime startup sentinel and retains selected-image requirements'

        $durable = @('schema=1',"token=$($startup.token)","pid=$($startup.pid)","id=$([guid]::NewGuid().ToString('N'))",
            'status=applied','generation=2',"image=$image","sha256=$imageHash",'require:VICTORY_FPS_LINE=1')
        [IO.File]::WriteAllLines((Join-Path $startup.control 'active-patch.txt'), $durable)
        $null = Invoke-Launcher @('__restart-session',$startupPath)
        $lastPath = (Get-Content -LiteralPath $pointer -Raw | ConvertFrom-Json).record
        $last = Get-Content -LiteralPath $lastPath -Raw | ConvertFrom-Json
        $lastProof = Get-Content -LiteralPath (Join-Path $last.control 'initial-patch.txt') -Raw
        Check ($last.id -ne $startup.id -and $last.specification.variables.VICTORY_FPS_LINE -eq '0' -and
            $lastProof -match '(?m)^require:VICTORY_FPS_LINE=1$') 'F1 handoff preserves the acknowledged requirement for native validation against changed effective settings'

        $baselineHome = Join-Path $Out 'restart baseline'
        $null = Invoke-Launcher @('launch','--wait','--config',$config,'--home',$baselineHome)
        $baselinePointer = Join-Path $baselineHome 'launcher/current.json'
        $basePath = (Get-Content -LiteralPath $baselinePointer -Raw | ConvertFrom-Json).record
        $base = Get-Content -LiteralPath $basePath -Raw | ConvertFrom-Json
        [IO.File]::WriteAllLines((Join-Path $base.control 'active-patch.txt'), @('schema=1',"token=$($base.token)","pid=$($base.pid)",
            'id=startup','status=applied','generation=1',"image=$image","sha256=$imageHash"))
        $null = Invoke-Launcher @('__restart-session',$basePath)
        $baseReplayPath = (Get-Content -LiteralPath $baselinePointer -Raw | ConvertFrom-Json).record
        $baseReplay = Get-Content -LiteralPath $baseReplayPath -Raw | ConvertFrom-Json
        Check ($baseReplay.id -ne $base.id -and $baseReplay.initialImageSha256 -eq $imageHash) 'F1 accepts the baseline startup proof without selected patch requirements'
    } finally {
        [IO.File]::Delete($fixtureRuntimeDll)
    }
    if (-not $SkipRender) {
        & $probe --render (Join-Path $Out 'ui') *> (Join-Path $Out 'ui-render.log')
        Check ($LASTEXITCODE -eq 0) 'render all eight pages at default and minimum dimensions'
    }
} catch { $failed = $_.Exception.Message; throw }
finally {
    foreach ($childId in $children) { Stop-Process -Id $childId -ErrorAction SilentlyContinue }
    $result = @{schema=1;launcher=$launcher;sha256=(Get-FileHash $launcher -Algorithm SHA256).Hash;passed=@($checks);failure=$failed;cleanup='All synthetic runtime children stopped; caches/saves unchanged.';realGame='Not exercised by this offline harness.'}
    [IO.File]::WriteAllText((Join-Path $Out 'result.json'), ($result | ConvertTo-Json -Depth 5))
    $links = @(Get-ChildItem -LiteralPath $Out | ForEach-Object { '<li><a href="' + [Uri]::EscapeDataString($_.Name) + '">' + [Net.WebUtility]::HtmlEncode($_.Name) + '</a></li>' }) -join ''
    [IO.File]::WriteAllText((Join-Path $Out 'index.html'), ('<!doctype html><title>Vicio verification</title><h1>Vicio verification</h1><p>' + [Net.WebUtility]::HtmlEncode($result.cleanup) + '</p><p>Real game: not exercised. Synthetic receipts do not qualify GPU behavior.</p><ul>' + $links + '</ul>'))
    Write-Host "Evidence: $Out\index.html"
}
