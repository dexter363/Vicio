#Requires -Version 5.1
[CmdletBinding()]
param([string]$Out, [string]$Launcher, [string]$BaseBuild, [string]$ForeignImage)
$ErrorActionPreference = 'Stop'
$root = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
. (Join-Path $root 'tools\lab\owned-process.ps1')
if (-not $Out) { $Out = Join-Path $root ('target/launcher/patch-verification/' + [Guid]::NewGuid().ToString('N').Substring(0, 8)) }
if (-not $Launcher) { $Launcher = Join-Path $root 'target/launcher/publish/Vicio.exe' }
if (-not $BaseBuild) { $BaseBuild = Join-Path $root 'target/launcher/base-first' }
$Out = [IO.Path]::GetFullPath($Out)
$Launcher = [IO.Path]::GetFullPath($Launcher)
$BaseBuild = [IO.Path]::GetFullPath($BaseBuild)
New-Item -ItemType Directory -Path $Out -Force | Out-Null
$evidence = Join-Path $Out 'native-evidence'
New-Item -ItemType Directory -Path $evidence | Out-Null
$utf8 = New-Object Text.UTF8Encoding($false)
$calls = New-Object 'Collections.Generic.List[object]'
$checks = New-Object 'Collections.Generic.List[string]'
$observations = New-Object 'Collections.Generic.List[object]'
$errors = New-Object 'Collections.Generic.List[string]'
$hot = Join-Path $root 'target/hot'
$runHome = Join-Path $Out 'h'
$stagedLauncher = Join-Path $evidence 'launcher/Vicio.exe'
$runtime = Join-Path $evidence 'native probe/victory.exe'
$config = Join-Path $evidence 'config/launcher.json'
$manifestPath = Join-Path $BaseBuild 'base.json'
if ($ForeignImage) { $ForeignImage = [IO.Path]::GetFullPath($ForeignImage) }
$session = $null
$primarySession = $null
$startupSession = $null
$base = $null
$launcherSha = $probeSha = $runtimeSha = $null
$cleanup = 'No native probe launch was requested.'

function Hash([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Check([bool]$Condition, [string]$Label) {
    if (-not $Condition) { throw "FAIL $Label" }
    $checks.Add($Label)
    Write-Host "PASS $Label"
}

function Invoke-Child([string]$Exe, [string[]]$Words, [int]$Expected = 0) {
    $tag = '{0:D2}' -f ($calls.Count + 1)
    $stdoutPath = Join-Path $evidence "$tag.stdout.log"
    $stderrPath = Join-Path $evidence "$tag.stderr.log"
    $info = New-Object Diagnostics.ProcessStartInfo
    $info.FileName = $Exe
    $info.Arguments = ($Words | ForEach-Object { Quote-EyeArgument $_ }) -join ' '
    $info.WorkingDirectory = $evidence
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $record = [ordered]@{ executable=$Exe; arguments=$Words; pid=$null; exitCode=$null; expected=$Expected; startedUtc=[DateTime]::UtcNow.ToString('o'); finishedUtc=$null; stdout=$stdoutPath; stderr=$stderrPath }
    $calls.Add($record)
    $child = $null
    try {
        $child = [Diagnostics.Process]::Start($info)
        $record.pid = $child.Id
        $stdout = $child.StandardOutput.ReadToEndAsync()
        $stderr = $child.StandardError.ReadToEndAsync()
        $timedOut = -not $child.WaitForExit(35000)
        if ($timedOut) { $child.Kill(); $null = $child.WaitForExit(3000) }
        if (-not $stdout.IsCompleted) { $null = $stdout.Wait(3000) }
        if (-not $stderr.IsCompleted) { $null = $stderr.Wait(3000) }
        $text = if ($stdout.IsCompleted) { $stdout.GetAwaiter().GetResult() } else { 'Standard output remained open.' }
        $errorText = if ($stderr.IsCompleted) { $stderr.GetAwaiter().GetResult() } else { 'Standard error remained open.' }
        [IO.File]::WriteAllText($stdoutPath, $text, $utf8)
        [IO.File]::WriteAllText($stderrPath, $errorText, $utf8)
        if ($child.HasExited) { $record.exitCode = $child.ExitCode }
        if ($timedOut -or -not $stdout.IsCompleted -or -not $stderr.IsCompleted) { throw "Command $tag did not finish with both streams closed." }
        if ($record.exitCode -ne $Expected) {
            $detail = @("$text`n$errorText" -split '\r?\n' | Where-Object {
                $_ -match 'fatal error|^Error:|^error:|^Error '
            } | Select-Object -First 3) -join ' '
            if ($detail.Length -gt 900) { $detail = $detail.Substring(0, 900) }
            throw "Command $tag exited $($record.exitCode), expected $Expected. $detail Full output: $stdoutPath"
        }
        $text
    } finally {
        $record.finishedUtc = [DateTime]::UtcNow.ToString('o')
        if ($child) { $child.Dispose() }
    }
}

function Invoke-Launcher([string[]]$Words, [int]$Expected = 0) {
    Invoke-Child $stagedLauncher ($Words + @('--config', $config)) $Expected
}

function Read-Fields([string]$Path) {
    try { $lines = [IO.File]::ReadAllLines($Path) } catch [IO.IOException] { return @{} }
    $fields = @{}
    foreach ($line in $lines) {
        $at = $line.IndexOf('=')
        if ($at -gt 0) { $fields[$line.Substring(0, $at)] = $line.Substring($at + 1) }
    }
    $fields
}

function Wait-Fields([string]$Path, [scriptblock]$Accept, [string]$Label) {
    $deadline = [DateTime]::UtcNow.AddSeconds(8)
    do {
        $fields = Read-Fields $Path
        if (& $Accept $fields) { return $fields }
        Start-Sleep -Milliseconds 50
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Timed out waiting for $Label in $Path. Last fields: $($fields | ConvertTo-Json -Compress)"
}

function Observe-State([string]$Label, [int]$Generation, [bool]$Force, [bool]$Growing, [long]$Minimum = 0) {
    $expectedForce = $Force.ToString().ToLowerInvariant()
    $file = Join-Path $session.control 'probe-state.txt'
    $first = Wait-Fields $file { param($fields)
        $fields.generation -eq "$Generation" -and $fields.forces -eq $expectedForce -and
        $fields.pid -eq "$($session.pid)" -and $fields.token -ceq $session.token -and $fields.identity -ceq $base.identity
    } $Label
    if ($Growing) {
        $second = Wait-Fields $file { param($fields)
            $fields.generation -eq "$Generation" -and $fields.forces -eq $expectedForce -and [long]$fields.counter -gt [long]$first.counter
        } "$Label counter growth"
    } else {
        Start-Sleep -Milliseconds 200
        $second = Read-Fields $file
    }
    $observations.Add([ordered]@{ label=$Label; before=$first; after=$second })
    $direction = if ($Growing) { [long]$second.counter -gt [long]$first.counter } else { $second.counter -eq $first.counter }
    Check ($second.generation -eq "$Generation" -and $second.forces -eq $expectedForce -and $direction -and [long]$first.counter -ge $Minimum) $Label
    $second
}

function Save-SourcePatch([string]$Id, [string]$Target, [string]$Original, [string]$Candidate, [hashtable]$Required = @{}) {
    $directory = Join-Path $evidence "packages/$Id"
    New-Item -ItemType Directory -Path $directory | Out-Null
    [IO.File]::WriteAllText($Target, $Candidate, $utf8)
    try {
        $diff = Invoke-Child 'git.exe' @('-C', $fixtureGit, '-c', 'core.autocrlf=false', 'diff', '--no-ext-diff', '--binary', '--', $hotFile)
        $headers = @($diff -split '\r?\n' | Where-Object { $_.StartsWith('diff --git ') })
        Check ($headers.Count -eq 1 -and $headers[0] -ceq "diff --git a/$hotFile b/$hotFile") "$Id uses a Git diff for the capsule hot module"
        $diffPath = Join-Path $directory 'source.diff'
        [IO.File]::WriteAllText($diffPath, $diff, $utf8)
        $data = [ordered]@{
            schema=1; id=$Id; description="Native test package $Id"; kind='source'
            baseIdentity=$base.identity; runtimeSha256=$base.runtimeSha256
            sourceDiff='source.diff'; sourceSha256=(Hash $diffPath); sourceCommit=$base.sourceCommit
            sourceBranch='native-test-fixture'; files=@($hotFile); slots=@('go','forces'); variables=$Required
        }
        $path = Join-Path $directory 'manifest.json'
        [IO.File]::WriteAllText($path, ($data | ConvertTo-Json -Depth 8), $utf8)
        $path
    } finally { [IO.File]::WriteAllText($Target, $Original, $utf8) }
}

function Read-BuiltManifest([string]$Output) {
    $builtLines = @($Output -split '\r?\n' | Where-Object { $_.StartsWith('Built: ') })
    if ($builtLines.Count -ne 1) { throw "Expected exactly one built manifest path. $Output" }
    $builtLines[0].Substring(7)
}

function Assert-Receipt($Receipt, [string]$ImageHash, [int]$Previous, [string]$Label) {
    $generation = [int]$Receipt.generation[0]
    Check ($Receipt.status[0] -ceq 'applied' -and $Receipt.pid[0] -eq "$($session.pid)" -and
        $Receipt.token[0] -ceq $session.token -and $Receipt.id[0] -match '^[0-9a-f]{32}$' -and
        $Receipt.sha256[0] -ceq $ImageHash -and $generation -gt $Previous) "$Label exact native receipt"
    $active = Read-Fields (Join-Path $session.control 'active-patch.txt')
    Check ($active.id -ceq $Receipt.id[0] -and $active.status -ceq 'applied' -and $active.sha256 -ceq $ImageHash -and
        $active.generation -eq "$generation" -and $active.token -ceq $session.token -and $active.pid -eq "$($session.pid)") "$Label durable active patch receipt"
    $generation
}

function Set-ProbeCoalesce([string]$Value) {
    [IO.File]::WriteAllText((Join-Path $session.control 'probe-coalesce.txt'), $Value, $utf8)
    $null = Wait-Fields (Join-Path $session.control 'probe-state.txt') { param($f) $f.coalesce -ceq $Value } "fixture in-process setting $Value"
}

function Stop-Probe($Record) {
    $status = Invoke-Launcher @('status') | ConvertFrom-Json
    if ($status.running) {
        $stopped = Invoke-Launcher @('stop') | ConvertFrom-Json
        Check ($stopped.stopped -eq $Record.pid) 'Product stop consumed the recorded native fixture PID'
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    do {
        $remaining = @(Get-Process -Name 'victory','Vicio' -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -in @($runtime,$stagedLauncher) })
        if (-not $remaining) { break }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    Check (-not $remaining) 'No native fixture or test launcher owner remains'
    "Probe PID $($Record.pid) and its launcher owner exited. Product run evidence retained."
}

function Evidence-Link([string]$Label, [string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return '' }
    $absolute = [IO.Path]::GetFullPath($Path)
    if ($absolute.StartsWith($Out + '\', [StringComparison]::OrdinalIgnoreCase)) {
        $relative = $absolute.Substring($Out.Length + 1)
        $href = (($relative -split '[\\/]' | ForEach-Object { [Uri]::EscapeDataString($_) }) -join '/')
    } else { $href = ([uri]$absolute).AbsoluteUri }
    '<li><a href="' + [Net.WebUtility]::HtmlEncode($href) + '">' + [Net.WebUtility]::HtmlEncode($Label) + '</a></li>'
}

try {
    $base = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    $launcherSha = Hash $Launcher
    $probe = Join-Path $hot 'examples/hot_reload.exe'
    $probeSha = Hash $probe
    $runtimeSha = Hash (Join-Path $hot 'victory_runtime.dll')
    $buildIdentity = [IO.File]::ReadAllText((Join-Path $hot 'identity.txt')).Trim()
    Check ($runtimeSha -ceq $base.runtimeSha256 -and $buildIdentity -ceq $base.identity) 'Probe runtime matches the frozen capsule'
    New-Item -ItemType Directory -Path (Split-Path -Parent $stagedLauncher),(Split-Path -Parent $runtime),(Split-Path -Parent $config),$runHome,(Join-Path $evidence 'packages') | Out-Null
    Copy-Item -LiteralPath $Launcher -Destination $stagedLauncher
    Copy-Item -LiteralPath $probe -Destination $runtime
    foreach ($name in @('victory_runtime.dll','victory_hot.dll') + @($base.files.PSObject.Properties.Name | Where-Object { $_ -match '^std-.*\.dll$' })) {
        Copy-Item -LiteralPath (Join-Path $BaseBuild $name) -Destination (Join-Path (Split-Path -Parent $runtime) $name)
    }
    Check ((Hash $stagedLauncher) -ceq $launcherSha -and (Hash $runtime) -ceq $probeSha) 'Launcher and native probe staged byte-for-byte'
    $game = Join-Path $evidence 'placeholder game.exe'
    [IO.File]::WriteAllText($game, 'Fixture path only. The native probe uses no game assets.', $utf8)
    $data = [ordered]@{
        schema=1; runtime=$runtime; game=$game; home=$runHome; repository=$root; baseBuild=$BaseBuild
        defaultProfile='Default'; profiles=@{ Default=@{ console='series-x'; variables=@{ VICTORY_PROBE_SECONDS='120'; VICTORY_COPY_COALESCE='1' }; patches=@(); arguments=@() } }
    }
    [IO.File]::WriteAllText($config, ($data | ConvertTo-Json -Depth 8), $utf8)
    Check ((Invoke-Launcher @('version')) -match 'Vicio') 'Published CLI reached'

    $hotFile = 'crates/victory-gpu/src/queue/hot_submit.rs'
    $fixtureGit = Join-Path $evidence 'diff-fixture'
    New-Item -ItemType Directory -Path $fixtureGit | Out-Null
    $null = Invoke-Child 'git.exe' @('-C', $fixtureGit, 'init', '-q')
    $target = Join-Path $fixtureGit $hotFile
    New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path (Join-Path $BaseBuild 'source') $hotFile) -Destination $target
    $null = Invoke-Child 'git.exe' @('-C', $fixtureGit, '-c', 'core.autocrlf=false', 'add', '--', $hotFile)
    $original = [IO.File]::ReadAllText($target)
    $goMarker = 'Job::Wait(..) | Job::Lists(..) => {}'
    $forceMarker = '        gpu::queue::force_switch()'
    Check ($original.Contains($goMarker) -and $original.Contains($forceMarker)) 'Capsule has both native probe patch sites'
    $patchA = Save-SourcePatch 'a' $target $original ($original.Replace($goMarker, 'Job::Wait(..) | Job::Lists(..) => { STATS[FORCED].fetch_add(1, Relaxed); }')) @{ VICTORY_COPY_COALESCE='1' }
    $patchB = Save-SourcePatch 'b' $target $original ($original.Replace($forceMarker, '        false'))
    $conflict = Save-SourcePatch 'overlap' $target $original ($original.Replace($goMarker, 'Job::Wait(..) | Job::Lists(..) => { STATS[FORCED].fetch_add(2, Relaxed); }'))

    $null = Invoke-Launcher @('patch','enable',$patchA)
    $aggregateA = Read-BuiltManifest (Invoke-Launcher @('patch','build'))
    $null = Invoke-Launcher @('patch','enable',$patchB)
    $aggregateAB = Read-BuiltManifest (Invoke-Launcher @('patch','build'))
    Check ((Invoke-Launcher @('patch','build')) -match 'Cached:') 'Launcher reused the composed A+B manifest'
    $a = Get-Content -LiteralPath $aggregateA -Raw | ConvertFrom-Json
    $ab = Get-Content -LiteralPath $aggregateAB -Raw | ConvertFrom-Json
    Check ($a.imageSha256 -cne $ab.imageSha256 -and $a.kind -ceq 'aggregate' -and $ab.kind -ceq 'aggregate') 'A and A+B have distinct compiled images'
    $null = Invoke-Launcher @('patch','disable',$patchA)
    $null = Invoke-Launcher @('patch','disable',$patchB)

    $session = Invoke-Launcher @('launch','--set','VICTORY_COPY_COALESCE=0') | ConvertFrom-Json
    $capsPath = Join-Path $session.control 'hot-capabilities.txt'
    $null = Wait-Fields $capsPath { param($f) $f.identity -ceq $base.identity -and $f.token -ceq $session.token -and $f.pid -eq "$($session.pid)" } 'native hot capabilities'
    $activeFile = Join-Path $session.control 'active-patch.txt'
    $startup = Wait-Fields $activeFile { param($f) $f.id -ceq 'startup' -and $f.status -ceq 'applied' } 'retained startup image proof'
    $baseHash = Hash (Join-Path $BaseBuild 'victory_hot.dll')
    Check ($startup.sha256 -ceq $baseHash -and (Hash $startup.image) -ceq $baseHash -and
        $startup.token -ceq $session.token -and $startup.pid -eq "$($session.pid)") 'Startup retains the exactly activated base image'
    $activeGeneration = [int]$startup.generation
    $inspect = Observe-State 'Base dispatch starts with a stable counter and forces enabled' $activeGeneration $true $false
    Check ($inspect.counter -eq '0') 'Probe counter starts at zero'
    Check ($inspect.coalesce -ceq '0') 'Launch override reaches the running probe instead of the saved profile value'
    $requestFile = Join-Path $session.control 'patch-request.txt'
    $receiptFile = Join-Path $session.control 'patch-receipt.txt'
    $probeState = Join-Path $session.control 'probe-state.txt'
    $relativeA = '..\h\launcher\patch-sets\' + (Split-Path -Leaf (Split-Path -Parent $aggregateA)) + '\manifest.json'
    Check ([IO.Path]::GetFullPath((Join-Path $evidence $relativeA)) -eq $aggregateA -and
        -not (Test-Path -LiteralPath (Join-Path (Split-Path -Parent $config) $relativeA))) 'Explicit manifest path is relative to the caller, separate from config'
    $beforeActive = Hash $activeFile
    $errorText = Invoke-Launcher @('patch','apply','--manifest',$relativeA,'--timeout','8') 1
    $wrongSetting = Read-Fields $receiptFile
    $wrongRequest = Read-Fields $requestFile
    Check ($errorText -match 'required runtime setting VICTORY_COPY_COALESCE' -and $wrongSetting.status -ceq 'rejected' -and
        $wrongSetting.id -ceq $wrongRequest.id -and $wrongRequest.'require:VICTORY_COPY_COALESCE' -ceq '1' -and
        (Hash $activeFile) -ceq $beforeActive) 'Runtime rejects A when its current setting differs from the saved profile'
    $null = Observe-State 'Mismatched required setting leaves the base generation active' $activeGeneration $true $false
    Set-ProbeCoalesce '1'
    $oldReceipt = Hash $receiptFile
    $guard = [IO.File]::Open($activeFile, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        $pendingWrite = Invoke-Launcher @('patch','apply','--manifest',$relativeA,'--timeout','2') 3
        $lockedRequest = Read-Fields $requestFile
        $published = Wait-Fields $probeState { param($f) [int]$f.generation -gt $activeGeneration } 'A executing with its active proof locked'
        Check ($pendingWrite -match 'Pending:' -and $pendingWrite.Contains($lockedRequest.id) -and
            (Hash $activeFile) -ceq $beforeActive -and (Hash $receiptFile) -ceq $oldReceipt) 'An active-proof publication failure withholds the applied command receipt'
        Copy-Item -LiteralPath $requestFile -Destination (Join-Path $evidence 'publication-failure-request.txt')
    } finally { $guard.Dispose() }
    $recovered = Wait-Fields $receiptFile { param($f) $f.id -ceq $lockedRequest.id -and $f.status -ceq 'applied' } 'same request after active proof unlock'
    Check ($recovered.generation -eq $published.generation -and (Hash $activeFile) -ceq (Hash $receiptFile) -and
        $recovered.'require:VICTORY_COPY_COALESCE' -ceq '1') 'Unlocked publication acknowledges the same applied generation and preserves requirements'
    Copy-Item -LiteralPath $receiptFile -Destination (Join-Path $evidence 'publication-retry-receipt.txt')
    $receipt = @{}
    foreach ($key in $recovered.Keys) { $receipt[$key] = @($recovered[$key]) }
    $activeGeneration = Assert-Receipt $receipt $a.imageSha256 $activeGeneration 'A'
    $inspect = Observe-State 'A increments the native counter and keeps forces enabled' $activeGeneration $true $true
    $receipt = Invoke-Launcher @('patch','apply','--manifest',$aggregateAB,'--timeout','8') | ConvertFrom-Json
    $activeGeneration = Assert-Receipt $receipt $ab.imageSha256 $activeGeneration 'A+B'
    $archivedRequest = Join-Path $session.directory ("patch-request.txt." + $lockedRequest.id)
    $archivedReceipt = Join-Path $session.directory ("patch-receipt.txt." + $lockedRequest.id)
    Check ((Test-Path -LiteralPath $archivedRequest -PathType Leaf) -and (Test-Path -LiteralPath $archivedReceipt -PathType Leaf) -and
        (Hash $archivedRequest) -ceq (Hash (Join-Path $evidence 'publication-failure-request.txt')) -and
        (Hash $archivedReceipt) -ceq (Hash (Join-Path $evidence 'publication-retry-receipt.txt'))) 'Next patch archives the prior late request and receipt before replacing its slot'
    $inspect = Observe-State 'A+B increments the same counter and disables forces' $activeGeneration $false $true ([long]$inspect.counter)

    $currentRequestHash = Hash $requestFile
    $errorText = Invoke-Launcher @('patch','build','--patch',$patchA,'--patch',$conflict) 1
    Check ($errorText -match 'patch does not apply|patch failed' -and (Hash $requestFile) -ceq $currentRequestHash) 'Overlapping source patch rejected without publishing'
    $inspect = Observe-State 'A+B stays active after rejecting overlapping source' $activeGeneration $false $true ([long]$inspect.counter)

    $brokenDir = Join-Path $evidence 'packages/corrupt-image'
    New-Item -ItemType Directory -Path $brokenDir | Out-Null
    $brokenImage = Join-Path $brokenDir 'image.dll'
    Copy-Item -LiteralPath (Join-Path (Split-Path -Parent $aggregateA) $a.image) -Destination $brokenImage
    $file = [IO.File]::Open($brokenImage, [IO.FileMode]::Append)
    try { $file.WriteByte(1) } finally { $file.Dispose() }
    $brokenManifest = Join-Path $brokenDir 'manifest.json'
    [IO.File]::WriteAllText($brokenManifest, ($a | ConvertTo-Json -Depth 8), $utf8)
    $errorText = Invoke-Launcher @('patch','apply','--manifest',$brokenManifest) 1
    Check ($errorText -match 'image hash differs' -and (Hash $requestFile) -ceq $currentRequestHash) 'Corrupt imported image rejected without publishing'
    $inspect = Observe-State 'A+B stays active after rejecting corrupt import' $activeGeneration $false $true ([long]$inspect.counter)

    if ($ForeignImage) {
        $foreignDir = Join-Path $evidence 'packages/foreign-image'
        New-Item -ItemType Directory -Path $foreignDir | Out-Null
        $foreign = Join-Path $foreignDir 'image.dll'
        Copy-Item -LiteralPath $ForeignImage -Destination $foreign
        $foreignManifest = Join-Path $foreignDir 'manifest.json'
        $data = [ordered]@{
            schema=1; id='foreign-image'; kind='image'
            baseIdentity=$base.identity; runtimeSha256=$base.runtimeSha256
            image='image.dll'; imageSha256=(Hash $foreign)
        }
        [IO.File]::WriteAllText($foreignManifest, ($data | ConvertTo-Json -Depth 8), $utf8)
        $activeFile = Join-Path $session.control 'active-patch.txt'
        $activeHash = Hash $activeFile
        $errorText = Invoke-Launcher @('patch','apply','--manifest',$foreignManifest,'--timeout','8') 1
        $rejection = Read-Fields (Join-Path $session.control 'patch-receipt.txt')
        $rejectedRequest = Read-Fields $requestFile
        Check ($errorText -match 'built against runtime identity' -and $rejection.status -ceq 'rejected' -and
            $rejection.id -ceq $rejectedRequest.id -and $rejection.token -ceq $session.token -and $rejection.pid -eq "$($session.pid)" -and
            (Hash $activeFile) -ceq $activeHash) 'Native foreign-image rejection preserves the active-patch receipt'
        $inspect = Observe-State 'A+B stays active after the native foreign-image rejection' $activeGeneration $false $true ([long]$inspect.counter)
    }

    $previous = Read-Fields (Join-Path $session.control 'previous-patch.txt')
    $originalA = Join-Path (Split-Path -Parent $aggregateA) $a.image
    Check ($previous.sha256 -ceq $a.imageSha256 -and (Hash $previous.image) -ceq $a.imageSha256 -and
        $previous.source -eq $originalA -and $previous.image -ne $originalA -and
        $previous.'require:VICTORY_COPY_COALESCE' -ceq '1') 'Previous proof retains the private A image, input provenance and settings requirements'
    Copy-Item -LiteralPath (Join-Path (Split-Path -Parent $aggregateAB) $ab.image) -Destination $originalA -Force
    Check ((Hash $originalA) -ceq $ab.imageSha256 -and (Hash $previous.image) -ceq $a.imageSha256) 'Original A source replaced by compatible A+B while retained A bytes stay exact'
    Set-ProbeCoalesce '0'
    $errorText = Invoke-Launcher @('patch','restore','--timeout','8') 1
    Check ($errorText -match 'required runtime setting VICTORY_COPY_COALESCE') 'Restore revalidates the previous image requirements against runtime settings'
    $inspect = Observe-State 'Mismatched restore leaves A+B active' $activeGeneration $false $true ([long]$inspect.counter)
    Set-ProbeCoalesce '1'
    $receipt = Invoke-Launcher @('patch','restore','--timeout','8') | ConvertFrom-Json
    $activeGeneration = Assert-Receipt $receipt $a.imageSha256 $activeGeneration 'Restore A'
    $inspect = Observe-State 'Restoring A re-enables forces and preserves the counter' $activeGeneration $true $true ([long]$inspect.counter)
    for ($swap = 1; $swap -le 4; $swap++) {
        $restoresA = $swap % 2 -eq 0
        $expected = if ($restoresA) { $a.imageSha256 } else { $ab.imageSha256 }
        $receipt = Invoke-Launcher @('patch','restore','--timeout','8') | ConvertFrom-Json
        $activeGeneration = Assert-Receipt $receipt $expected $activeGeneration "Repeated restore $swap"
        $retained = $receipt.image[0]
        Check ([IO.Path]::GetFileName($retained) -cmatch "^hot\.$($session.pid)\.[0-9]+\.dll$" -and
            (Hash $retained) -ceq $expected) "Repeated restore $swap keeps a bounded private filename and the exact image bytes"
        $inspect = Observe-State "Repeated restore $swap dispatches the expected retained image" $activeGeneration $restoresA $true ([long]$inspect.counter)
    }
    Copy-Item -LiteralPath $previous.image -Destination $originalA -Force
    $receipt = Invoke-Launcher @('patch','apply','--timeout','8') | ConvertFrom-Json
    $activeGeneration = Assert-Receipt $receipt (Hash (Join-Path $BaseBuild 'victory_hot.dll')) $activeGeneration 'Empty set'
    $inspect = Observe-State 'Empty set restores base code and preserves accumulated counter' $activeGeneration $true $false ([long]$inspect.counter)

    $pause = Join-Path $session.control 'probe-pause.txt'
    [IO.File]::WriteAllText($pause, '', $utf8)
    $null = Wait-Fields $probeState { param($f) $f.presenting -ceq 'false' } 'paused present boundary'
    $receiptBefore = Hash $receiptFile
    $pending = Invoke-Launcher @('patch','apply','--manifest',$aggregateA,'--timeout','2') 3
    $paused = Wait-Fields $probeState { param($f) $f.presenting -ceq 'false' -and $f.staged -ceq 'true' } 'staged image while presents are paused'
    $request = Read-Fields $requestFile
    Check ($pending -match 'Pending:' -and $pending.Contains($request.id) -and $paused.generation -eq "$activeGeneration" -and
        $paused.counter -eq $inspect.counter -and (Hash $receiptFile) -ceq $receiptBefore) 'Staged patch remains pending without a present'
    Copy-Item -LiteralPath $requestFile -Destination (Join-Path $evidence 'paused-request.txt')
    Remove-Item -LiteralPath $pause
    $late = Wait-Fields $receiptFile { param($f) $f.id -ceq $request.id -and $f.status -ceq 'applied' } 'late receipt for same session request'
    Check ($late.sha256 -ceq $a.imageSha256 -and $late.token -ceq $session.token -and $late.pid -eq "$($session.pid)" -and [int]$late.generation -gt $activeGeneration) 'The same pending request applies on resumed presents'
    Copy-Item -LiteralPath $receiptFile -Destination (Join-Path $evidence 'resumed-receipt.txt')
    $inspect = Observe-State 'Resuming presents activates A and increments the native counter' ([int]$late.generation) $true $true ([long]$inspect.counter)
    Check ((Hash (Join-Path $session.control 'active-patch.txt')) -ceq (Hash $receiptFile)) 'Late activation updates the durable active-patch receipt'
    Check ([long]$inspect.reader_checks -gt 0 -and [long]$inspect.reader_crossings -gt 0 -and
        $inspect.reader_failures -ceq '0') 'Nested dispatch stays pinned across concurrent presents'
    $primarySession = $session
    $cleanup = Stop-Probe $session
    $session = $null

    $session = Invoke-Launcher @('launch','--patch',$aggregateA) | ConvertFrom-Json
    $startupSession = $session
    $startupActive = Wait-Fields (Join-Path $session.control 'active-patch.txt') { param($f)
        $f.id -ceq 'startup' -and $f.status -ceq 'applied' -and $f.sha256 -ceq $a.imageSha256
    } 'activated startup A proof'
    $startupInput = Read-Fields (Join-Path $session.control 'initial-patch.txt')
    Check ($startupInput.token -ceq $session.token -and $startupInput.sha256 -ceq $a.imageSha256 -and
        $startupInput.'require:VICTORY_COPY_COALESCE' -ceq '1' -and $startupActive.'require:VICTORY_COPY_COALESCE' -ceq '1' -and
        (Hash $startupActive.image) -ceq $a.imageSha256) 'Selected startup image verifies and retains its setting requirement'
    $consumed = [int]$startupActive.generation
    $null = Observe-State 'Selected startup A executes before ordinary requests' $consumed $true $true
    $receipt = Invoke-Launcher @('patch','apply','--timeout','8') | ConvertFrom-Json
    $generation = Assert-Receipt $receipt $baseHash $consumed 'Base after selected startup image'
    $previous = Read-Fields (Join-Path $session.control 'previous-patch.txt')
    Check ($previous.id -ceq 'startup' -and $previous.image -eq $startupActive.image -and
        $previous.'require:VICTORY_COPY_COALESCE' -ceq '1') 'Previous proof keeps the exact startup image and required settings'
    Set-ProbeCoalesce '0'
    $errorText = Invoke-Launcher @('patch','restore','--timeout','8') 1
    Check ($errorText -match 'required runtime setting VICTORY_COPY_COALESCE') 'Restore of a selected startup image revalidates its requirement'
    $null = Observe-State 'Base stays active when the startup restore requirement is false' $generation $true $false
} catch {
    $errors.Add($_.Exception.Message)
    Write-Warning $_.Exception.Message
} finally {
    try {
        if (-not $session) {
            $pointer = Join-Path $runHome 'launcher/current.json'
            if (Test-Path -LiteralPath $pointer -PathType Leaf) {
                $recordFile = (Get-Content -LiteralPath $pointer -Raw | ConvertFrom-Json).record
                $session = Get-Content -LiteralPath $recordFile -Raw | ConvertFrom-Json
            }
        }
        if ($session -and $session.specification.runtime -eq $runtime) {
            $cleanup += ' ' + (Stop-Probe $session)
        }
    } catch {
        $cleanup = 'Fixture cleanup could not be fully verified.'
        $errors.Add($_.Exception.Message)
        Write-Warning $_.Exception.Message
    }
    $result = [ordered]@{
        launcher=$Launcher; launcherSha256=$launcherSha; probe=$runtime; probeSha256=$probeSha
        baseManifest=$manifestPath; runtimeSha256=$runtimeSha; identity=$base.identity
        session=$(if ($primarySession) { $primarySession } else { $session }); startupSession=$startupSession
        checks=$checks.ToArray(); observations=$observations.ToArray()
        failures=$errors.ToArray(); cleanup=$cleanup; foreignImage=$ForeignImage; commands=$calls.ToArray()
    }
    $resultPath = Join-Path $Out 'result.json'
    [IO.File]::WriteAllText($resultPath, ($result | ConvertTo-Json -Depth 12), $utf8)
    $links = @(Evidence-Link 'Verification result, identities and all command receipts' $resultPath)
    $links += @(Evidence-Link 'Native probe build evidence' (Join-Path $Out 'build-index.md'))
    $links += @(Evidence-Link 'Frozen base manifest' $manifestPath)
    $links += @(Evidence-Link 'Fixture configuration' $config)
    foreach ($name in @('a','b','overlap','corrupt-image','foreign-image')) {
        $links += @(Evidence-Link "$name manifest" (Join-Path $evidence "packages/$name/manifest.json"))
        $links += @(Evidence-Link "$name source diff" (Join-Path $evidence "packages/$name/source.diff"))
    }
    foreach ($builtManifest in @($aggregateA,$aggregateAB)) {
        if ($builtManifest) { $links += @(Evidence-Link 'Composed aggregate manifest' $builtManifest) }
    }
    foreach ($run in @($result.session,$startupSession) | Where-Object { $_ }) {
        $links += @(Evidence-Link "Product run $($run.id) and archived receipts" (Join-Path $run.directory 'index.html'))
        $links += @(Evidence-Link "Product stop $($run.pid)" (Join-Path $run.directory 'stop.json'))
        $links += @(Evidence-Link "Native probe $($run.pid) stdout/stderr" (Join-Path $run.directory 'output.log'))
        $links += @(Evidence-Link "Final native state $($run.pid)" (Join-Path $run.control 'probe-state.txt'))
        $links += @(Evidence-Link "Durable active-patch receipt $($run.pid)" (Join-Path $run.control 'active-patch.txt'))
    }
    $links += @(Evidence-Link 'Pending request' (Join-Path $evidence 'paused-request.txt'))
    $links += @(Evidence-Link 'Receipt after resumed presents' (Join-Path $evidence 'resumed-receipt.txt'))
    $links += @(Evidence-Link 'Request during active-proof publication lock' (Join-Path $evidence 'publication-failure-request.txt'))
    $links += @(Evidence-Link 'Same request receipt after publication retry' (Join-Path $evidence 'publication-retry-receipt.txt'))
    foreach ($call in $calls) {
        $label = [IO.Path]::GetFileName($call.executable) + ' ' + ($call.arguments | Select-Object -First 2)
        $links += @(Evidence-Link "$label stdout" $call.stdout)
        $links += @(Evidence-Link "$label stderr" $call.stderr)
    }
    $verdict = if ($errors.Count) { 'Failed: ' + ($errors -join ' | ') } else { "Passed $($checks.Count) checks." }
    $checkList = ($checks | ForEach-Object { '<li>' + [Net.WebUtility]::HtmlEncode($_) + '</li>' }) -join ''
    $index = Join-Path $Out 'index.html'
    $text = '<!doctype html><meta charset="utf-8"><title>Native launcher patch verification</title><h1>Native launcher patch verification</h1><p>' +
        [Net.WebUtility]::HtmlEncode($verdict) + '</p><p>' + [Net.WebUtility]::HtmlEncode($cleanup) +
        '</p><p>The native probe executes hot dispatch and present boundaries with no game or GPU work.</p><h2>Checks</h2><ul>' +
        $checkList + '</ul><h2>Evidence</h2><ul>' + ($links -join '') + '</ul>'
    [IO.File]::WriteAllText($index, $text, $utf8)
    Write-Host "Evidence: $index"
}
if ($errors.Count) { exit 1 }
