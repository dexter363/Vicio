#Requires -Version 5.1
# The hot-reload build.
#   -Action build   victory.exe + victory_runtime.dll + victory_hot.dll + the Rust
#                   std DLL in target\hot; records how victory_hot.dll is compiled
#                   and what the runtime's identity covers.
#   -Action reload  recompiles victory_hot.dll alone against the runtime of the
#                   last build (no cargo, so nothing else is rebuilt) and drops it
#                   at -Watch, where the running game's loader looks. Refuses, and
#                   says what needs a restart, when a file outside the hot modules
#                   changed since that build.
#                   With -Bed it drops the image at the bed's watched file
#                   instead, lanes\<-Lane>\victory_hot.dll on the lab share
#                   (default lane main, where the shared queue runs builds),
#                   and refuses unless the game of queue run folder -Run
#                   (<build>-<tag>) runs there
#                   from this hot build.
#   -Action stage   copies the last build into <-To>\<-Name> (victory.exe, the
#                   runtime and hot DLLs, the std DLL, PDBs): a build folder the
#                   bed queue deploys whole (the trial copies every DLL beside
#                   the exe). Extra hot images named -Image (files made by
#                   -Action reload -Watch) go in beside victory_hot.dll, for a
#                   scripted swap (VICTORY_LIVE_SCRIPT=<s>:hot=<file name>).
#   -Action capture -To <directory> freezes a completed hot build and its replay inputs.
#   -Action compose -BaseBuild <capsule> -SourceRoot <source> -Watch <image.dll>
#                   compiles only the hot image against the captured runtime.
[CmdletBinding()]
param(
    [ValidateSet('build', 'reload', 'stage', 'capture', 'compose')]
    [string]$Action = 'build',
    # The file the running game watches: victory_hot.dll beside its victory.exe,
    # or its VICTORY_HOT_DLL. Default: target\hot\victory_hot.dll.
    [string]$Watch,
    [string[]]$CargoArgs = @(),
    [string]$To,
    [string]$Name,
    [string[]]$Image = @(),
    [switch]$Bed,
    [string]$Lane = 'main',
    # With -Bed: the queue run folder, <build>-<tag>, whose game gets the image.
    [string]$Run = '',
    [string]$Machine = '',
    [string]$BaseBuild,
    [string]$SourceRoot
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out = Join-Path $root 'target\hot'
$command = Join-Path $out 'victory_hot.rustc-args.txt'
$snapshot = Join-Path $out 'identity.sha256.txt'
$buildReceipt = Join-Path $out 'victory_hot.build.json'
$hotEntry = 'crates/victory-hot/src/lib.rs'
$utf8 = [Text.UTF8Encoding]::new($false, $true)
if ($Action -eq 'compose' -and -not ($BaseBuild -and $SourceRoot -and $Watch)) {
    throw '-Action compose needs -BaseBuild <capsule> -SourceRoot <source> -Watch <image.dll>'
}
if ($Action -eq 'capture' -and -not $To) { throw '-Action capture needs -To <new directory>' }
foreach ($option in @('BaseBuild', 'SourceRoot', 'To', 'Watch')) {
    $value = Get-Variable -Name $option -ValueOnly
    if ($value) {
        $resolved = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($value)
        if ($resolved.Length -gt [IO.Path]::GetPathRoot($resolved).Length) { $resolved = $resolved.TrimEnd('\', '/') }
        Set-Variable -Name $option -Value $resolved
    }
}
if (-not $Watch) { $Watch = Join-Path $out 'victory_hot.dll' }

function Get-HotModules {
    Get-ChildItem (Join-Path $root 'crates') -Recurse -File -Filter 'hot_*.rs' |
        Where-Object { $_.FullName -match '\\src\\' }
}

# The game of this hot build running from lanes\<Lane> on the bed: @{ Pid; Folder }, or why there
# is none. Its own log (named for its pid, written in the last seconds) carries its loader's
# "watching" line: the file it watches and the identity of the runtime it runs.
function Find-BedGame {

    $on = @{}
    if ($Machine) { $on.Machine = $Machine }
    $status = @(& (Join-Path $PSScriptRoot 'bed.ps1') status @on 6>&1 | ForEach-Object { "$_" })
    $share = $status | Where-Object { $_ -match '^lab share\s*:\s*(\S+)' } | ForEach-Object { $Matches[1] } | Select-Object -First 1
    if (-not $share) { return 'bed.ps1 status reported no lab share' }
    $folder = Join-Path $share "lanes\$Lane"
    $remoteFolder = "C:\TestBeds\$($share.TrimEnd('\').Split('\')[-1])\lanes\$Lane"

    $same = @('victory.exe', 'victory_runtime.dll' | Where-Object {
        $there = Join-Path $folder $_
        (Test-Path $there) -and ((Get-FileHash $there).Hash -eq (Get-FileHash (Join-Path $out $_)).Hash)
    }).Count -eq 2
    if (-not $same) { return "$folder holds another build" }

    $pids = @($status | Where-Object { $_ -match '^running\s*:\s*victory pid (.+)$' } | ForEach-Object { $Matches[1] -split ',\s*' } | Where-Object { $_ -match '^\d+$' })
    if (-not $pids) { return 'no game runs on the bed' }
    $identity = (Get-Content (Join-Path $out 'identity.txt') -ErrorAction SilentlyContinue | Select-Object -First 1)
    if (-not $identity) { return "no identity.txt in ${out}: run tools\hot.ps1 -Action build" }
    $recent = (Get-Date).AddSeconds(-15)
    if (-not $Run) { return '-Bed needs -Run <build>-<tag> (the queue run folder whose game it is)' }
    # .NET enumeration filters on the share's side; Get-ChildItem lists every run folder first.
    if ($Run -match '[\\/*?]') { return "-Run takes a run folder name, not $Run" }
    $runs = @([IO.Directory]::EnumerateDirectories($folder, 'queue-*') | ForEach-Object { [IO.Directory]::EnumerateDirectories($_, $Run) })
    foreach ($id in $pids) {
        $log = $runs | ForEach-Object { [IO.Directory]::EnumerateFiles($_, "victory-*-$id.log", [IO.SearchOption]::AllDirectories) } |
            ForEach-Object { Get-Item -LiteralPath $_ } | Where-Object { $_.LastWriteTime -gt $recent } | Sort-Object LastWriteTime | Select-Object -Last 1
        if (-not $log) { continue }
        $line = "victory-hot: watching $remoteFolder\victory_hot.dll for pid $id with runtime identity $identity"
        if (Select-String $log.FullName -SimpleMatch -Pattern $line -Quiet) {
            return @{ Pid = $id; Folder = $folder }
        }
    }

    "no running victory (pid $($pids -join ', ')) logs that it watches $remoteFolder\victory_hot.dll with runtime identity $identity"
}

function Get-IdentityHashes {
    param([string[]]$Files)
    foreach ($file in $Files) {
        $path = Join-Path $root $file
        $hash = if (Test-Path -LiteralPath $path) { (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash } else { 'missing' }
        "$hash`t$file"
    }
}

function Get-IdentityChanges {
    $was = @(Get-Content -LiteralPath $snapshot)
    $now = @(Get-IdentityHashes ($was | ForEach-Object { ($_ -split [char]9, 2)[1] }))
    for ($i = 0; $i -lt $was.Count; $i++) {
        if ($was[$i] -ne $now[$i]) { ($was[$i] -split [char]9, 2)[1] }
    }
}

function Get-Sha256([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Get-RelativeArtifact([string]$Directory, [string]$Path) {
    $prefix = [IO.Path]::GetFullPath($Directory).TrimEnd('\') + '\'
    $fullPath = [IO.Path]::GetFullPath($Path)
    if (-not $fullPath.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Path $Path is outside $Directory"
    }
    $fullPath.Substring($prefix.Length).Replace('\', '/')
}

function Get-ArtifactPaths([string]$Directory) {
    $directoryItem = Get-Item -LiteralPath $Directory -Force
    if (-not $directoryItem.PSIsContainer -or ($directoryItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a regular directory: $Directory"
    }
    foreach ($item in Get-ChildItem -LiteralPath $Directory -Force) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Reparse point is not a frozen artifact: $($item.FullName)" }
        if ($item.PSIsContainer) { Get-ArtifactPaths $item.FullName }
        else { $item.FullName }
    }
}

function Get-ArtifactHashes([string]$Directory) {
    $hashes = [ordered]@{}
    foreach ($file in Get-ArtifactPaths $Directory | Sort-Object) {
        $hashes[(Get-RelativeArtifact $Directory $file)] = Get-Sha256 $file
    }
    return $hashes
}

function Copy-Artifact([string]$Source, [string]$Destination) {
    $item = Get-Item -LiteralPath $Source -Force
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a regular artifact: $Source"
    }
    $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Destination))
    [IO.File]::Copy($Source, $Destination)
}

function Copy-ArtifactTree([string]$Source, [string]$Destination) {
    $null = [IO.Directory]::CreateDirectory($Destination)
    foreach ($file in Get-ArtifactPaths $Source) {
        Copy-Artifact $file (Join-Path $Destination (Get-RelativeArtifact $Source $file))
    }
}

function Get-HotSourcePaths {
    $entry = Join-Path $root $hotEntry
    $hotEntry
    foreach ($match in [regex]::Matches([IO.File]::ReadAllText($entry, $utf8), '(?m)^\s*#\[path\s*=\s*"([^"]+)"\]')) {
        $module = Join-Path (Split-Path -Parent $entry) $match.Groups[1].Value
        $relative = Get-RelativeArtifact $root $module
        if ($relative -notmatch '^crates/[^/]+/src/(?:[^/]+/)*hot_[^/]+\.rs$') { throw "Unexpected hot module: $relative" }
        $relative
    }
}

function Get-BuildHead {
    $head = & git -C $root rev-parse HEAD
    if ($LASTEXITCODE -ne 0 -or $head -cnotmatch '^(?:[0-9a-f]{40}|[0-9a-f]{64})$') { throw 'Cannot identify the hot build source commit.' }
    $head
}

function Get-ActualCompiler([string]$CommandName) {
    $application = Get-Command -Name $CommandName -CommandType Application | Select-Object -First 1
    if ($application.Name -ine 'rustc.exe') { throw "The recorded compiler is not rustc.exe: $CommandName" }
    $sysroot = & $application.Path --print sysroot
    if ($LASTEXITCODE -ne 0 -or -not [IO.Path]::IsPathRooted($sysroot)) { throw "Cannot resolve the recorded compiler: $CommandName" }
    $rustc = Join-Path $sysroot 'bin\rustc.exe'
    if (-not (Test-Path -LiteralPath $rustc -PathType Leaf)) { throw "Compiler missing: $rustc" }
    if ($application.Path -ine $rustc) {
        $siblingProxy = Join-Path (Split-Path -Parent $application.Path) 'rustup.exe'
        if (-not (Test-Path -LiteralPath $siblingProxy -PathType Leaf) -or
            (Get-Sha256 $application.Path) -ne (Get-Sha256 $siblingProxy)) {
            throw "The recorded rustc is outside its sysroot and is not a rustup proxy: $($application.Path)"
        }
    }
    $rustc
}

function Invoke-Rustc([string]$Compiler, [string]$ResponseFile) {
    $ErrorActionPreference = 'Continue'
    & $Compiler ('@' + $ResponseFile) 2>&1 | ForEach-Object { "$_" }
}

function New-SiblingStaging([string]$Destination) {
    $parent = [IO.Path]::GetDirectoryName($Destination)
    $stage = Join-Path $parent ('.hot-' + [guid]::NewGuid().ToString('N'))
    $null = Get-RelativeArtifact $parent $stage
    $null = [IO.Directory]::CreateDirectory($stage)
    $stage
}

function Remove-SiblingStaging([string]$Destination, [string]$Stage) {
    $relative = Get-RelativeArtifact ([IO.Path]::GetDirectoryName($Destination)) $Stage
    if ($relative -cnotmatch '^\.hot-[0-9a-f]{32}$') { throw "Refusing to remove unexpected staging path: $Stage" }
    if ([IO.Directory]::Exists($Stage)) { Remove-Item -LiteralPath $Stage -Recurse -Force }
}

function Write-CapsuleReplay([string]$Stage, [string[]]$Words, [string]$RuntimeHash) {
    $outputIndex = [array]::IndexOf($Words, '--out-dir')
    if ($outputIndex -lt 1 -or $outputIndex + 1 -ge $Words.Count) { throw 'Recorded compiler command has no output directory.' }
    $dependencies = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Words[$outputIndex + 1])
    $null = Get-RelativeArtifact $out $dependencies
    Copy-ArtifactTree $dependencies (Join-Path $Stage 'deps')
    $searchDirectories = @{}
    $runtimeFound = $false
    $sourceFound = $false
    $replay = @(for ($i = 1; $i -lt $Words.Count; $i++) {
        $word = $Words[$i]
        switch -CaseSensitive ($word) {
            '--out-dir' {
                $word
                '{output}'
                $i++
            }
            '-L' {
                $i++
                if ($Words[$i] -cnotmatch '^(dependency|native|crate|framework|all)=(.+)$') {
                    throw "Unsupported recorded library search: $($Words[$i])"
                }
                $kind = $Matches[1]
                $search = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Matches[2])
                if ($search -ieq $dependencies) {
                    $directory = 'deps'
                } else {
                    if (-not $searchDirectories.ContainsKey($search)) {
                        $searchDirectories[$search] = 'link/' + $searchDirectories.Count
                        Copy-ArtifactTree $search (Join-Path $Stage $searchDirectories[$search])
                    }
                    $directory = $searchDirectories[$search]
                }
                $word
                "$kind={base}/$directory"
            }
            '--extern' {
                $i++
                if ($Words[$i] -cnotmatch '^([^=]+)=(.+)$') { throw "Unsupported recorded extern: $($Words[$i])" }
                $crate = $Matches[1]
                $library = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Matches[2])
                $relative = Get-RelativeArtifact $dependencies $library
                if ($crate -eq 'victory_runtime' -and (Get-Sha256 (Join-Path $Stage "deps/$relative")) -eq $RuntimeHash) {
                    $runtimeFound = $true
                }
                $word
                "$crate={base}/deps/$relative"
            }
            '-C' {
                $i++
                if ($Words[$i] -clike 'incremental=*') { break }
                if ($Words[$i] -match '(?:[A-Za-z]:[\\/]|\\\\)' -or $Words[$i] -clike 'linker=*') {
                    throw "Unsupported external code generation input: $($Words[$i])"
                }
                $word
                $Words[$i]
            }
            default {
                if ($word.Replace('\', '/') -ceq $hotEntry -or $word -ieq (Join-Path $root $hotEntry)) {
                    $hotEntry
                    $sourceFound = $true
                } else {
                    if ($word -match '(?:[A-Za-z]:[\\/]|\\\\)' -or $word -match '^(?:@|--sysroot(?:=|$)|--remap-path-prefix(?:=|$))') {
                        throw "Unsupported external compiler input: $word"
                    }
                    $word
                }
            }
        }
    })
    if (-not $runtimeFound) { throw 'The recorded Rust dependency does not match victory_runtime.dll.' }
    if (-not $sourceFound) { throw "The recorded compiler input is not $hotEntry." }
    [IO.File]::WriteAllLines((Join-Path $Stage 'replay.rsp'), $replay, $utf8)
}

function Capture-HotBuild {
    if (-not (Test-Path -LiteralPath $buildReceipt -PathType Leaf) -or -not (Test-Path -LiteralPath $snapshot -PathType Leaf)) {
        throw 'Run tools\hot.ps1 -Action build to record a capturable hot build.'
    }
    if (Test-Path -LiteralPath $To) { throw "Capture destination already exists: $To" }
    $receipt = [IO.File]::ReadAllText($buildReceipt, $utf8) | ConvertFrom-Json
    if ((Get-BuildHead) -cne $receipt.sourceCommit) { throw 'HEAD changed since the hot build. Build again before capturing.' }
    $changes = @(Get-IdentityChanges)
    if ($changes) { throw ("Runtime identity inputs changed since the hot build: " + ($changes -join ', ')) }
    $sources = @(Get-HotSourcePaths)
    & git -C $root diff --quiet HEAD -- @sources
    if ($LASTEXITCODE -ne 0) { throw 'Commit the captured hot sources before capturing so packages can diff from the recorded HEAD.' }
    foreach ($source in $sources) {
        $recorded = $receipt.source.PSObject.Properties[$source]
        if (-not $recorded -or (Get-Sha256 (Join-Path $root $source)) -cne $recorded.Value) {
            throw "Hot source changed since the hot build: $source"
        }
    }
    if ((Get-Sha256 $receipt.compiler) -cne $receipt.compilerSha256) { throw 'The recorded Rust compiler changed. Build again before capturing.' }
    $stage = New-SiblingStaging $To
    try {
        foreach ($artifact in $receipt.artifacts.PSObject.Properties) {
            $copied = Join-Path $stage $artifact.Name
            Copy-Artifact (Join-Path $out $artifact.Name) $copied
            if ((Get-Sha256 $copied) -cne $artifact.Value) { throw "Hot build artifact changed: $($artifact.Name)" }
        }
        foreach ($source in $sources) {
            $copied = Join-Path $stage "source/$source"
            Copy-Artifact (Join-Path $root $source) $copied
            if ((Get-Sha256 $copied) -cne $receipt.source.PSObject.Properties[$source].Value) { throw "Hot source changed during capture: $source" }
        }
        $identity = [IO.File]::ReadAllText((Join-Path $stage 'identity.txt'), $utf8).Trim()
        if ($identity -cnotmatch '^[0-9a-f]{16}$') { throw 'The hot build identity is invalid.' }
        $runtimeHash = $receipt.artifacts.'victory_runtime.dll'
        Write-CapsuleReplay $stage ([IO.File]::ReadAllLines((Join-Path $stage 'victory_hot.rustc-args.txt'), $utf8)) $runtimeHash
        Remove-Item -LiteralPath (Join-Path $stage 'victory_hot.rustc-args.txt')
        $manifest = [ordered]@{
            schema = 1; identity = $identity
            runtimeSha256 = $runtimeHash; executableSha256 = $receipt.artifacts.'victory.exe'
            sourceCommit = $receipt.sourceCommit; compiler = $receipt.compiler; compilerSha256 = $receipt.compilerSha256
            files = Get-ArtifactHashes $stage
        }
        [IO.File]::WriteAllText((Join-Path $stage 'base.json'), ($manifest | ConvertTo-Json -Depth 4), $utf8)
        [IO.Directory]::Move($stage, $To)
        Write-Output "Captured base: $To"
    } finally {
        Remove-SiblingStaging $To $stage
    }
}

function Compose-HotImage {
    $manifest = [IO.File]::ReadAllText((Join-Path $BaseBuild 'base.json'), $utf8) | ConvertFrom-Json
    $fields = @('schema', 'identity', 'runtimeSha256', 'executableSha256', 'sourceCommit', 'compiler', 'compilerSha256', 'files')
    if (@(Compare-Object $fields @($manifest.PSObject.Properties.Name) -CaseSensitive).Count -ne 0 -or
        $manifest.schema -ne 1 -or $manifest.identity -cnotmatch '^[0-9a-f]{16}$') { throw 'Invalid frozen base manifest.' }
    if (-not [IO.Path]::IsPathRooted($manifest.compiler) -or [IO.Path]::GetFileName($manifest.compiler) -ine 'rustc.exe' -or
        (Get-Sha256 $manifest.compiler) -cne $manifest.compilerSha256) { throw 'The captured rustc.exe is unavailable or changed.' }
    $baseFiles = Get-ArtifactHashes $BaseBuild
    $baseFiles.Remove('base.json')
    if ($baseFiles.Count -ne @($manifest.files.PSObject.Properties).Count) { throw 'The frozen base artifact set changed.' }
    foreach ($artifact in $manifest.files.PSObject.Properties) {
        if (-not $baseFiles.Contains($artifact.Name) -or $baseFiles[$artifact.Name] -cne $artifact.Value) {
            throw "Frozen base artifact changed: $($artifact.Name)"
        }
    }
    if ($baseFiles['victory_runtime.dll'] -cne $manifest.runtimeSha256 -or
        $baseFiles['victory.exe'] -cne $manifest.executableSha256 -or
        -not $baseFiles['replay.rsp'] -or -not $baseFiles["source/$hotEntry"] -or
        [IO.File]::ReadAllText((Join-Path $BaseBuild 'identity.txt'), $utf8).Trim() -cne $manifest.identity) {
        throw 'The frozen base manifest does not identify its required artifacts.'
    }
    $basePrefix = $BaseBuild.TrimEnd('\') + '\'
    if ($Watch.StartsWith($basePrefix, [StringComparison]::OrdinalIgnoreCase)) { throw 'Compose output must be outside the frozen base.' }
    $stage = New-SiblingStaging $Watch
    # MSVC's generated import libraries still hit MAX_PATH under deep profile homes.
    # Compile in a short owned scratch; only publication needs to share Watch's volume.
    $compileParent = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')
    $compileRoot = Join-Path $compileParent ('vicio-hot-' + [guid]::NewGuid().ToString('N'))
    $null = [IO.Directory]::CreateDirectory($compileRoot)
    try {
        $candidate = Join-Path $compileRoot 'source'
        $sourcePaths = @($baseFiles.Keys | Where-Object { $_ -clike 'source/*' } | ForEach-Object { $_.Substring(7) })
        $candidatePaths = @(Get-ArtifactPaths $SourceRoot | ForEach-Object { Get-RelativeArtifact $SourceRoot $_ })
        if ($sourcePaths.Count -ne $candidatePaths.Count -or @(Compare-Object $sourcePaths $candidatePaths -CaseSensitive).Count -ne 0) {
            throw 'The candidate source must contain exactly the frozen source file set.'
        }
        foreach ($source in $sourcePaths) {
            if ($source -cne $hotEntry -and $source -notmatch '^crates/[^/]+/src/(?:[^/]+/)*hot_[^/]+\.rs$') {
                throw "Unsupported candidate source: $source"
            }
            $copied = Join-Path $candidate $source
            Copy-Artifact (Join-Path $SourceRoot $source) $copied
            if ($source -ceq $hotEntry) {
                if ((Get-Sha256 $copied) -cne $baseFiles["source/$hotEntry"]) { throw "The hot crate entry cannot change: $source" }
            } elseif ([IO.File]::ReadAllText($copied, $utf8) -match '\bstatic\s+(?:mut\s+)?(?:r#)?[A-Za-z_]\w*\s*:|\bthread_local\s*!|\binclude(?:_bytes|_str)?\s*!|#\s*\[\s*path\s*=') {
                throw "Hot modules cannot declare statics, thread locals or external source paths: $source"
            }
        }
        $output = Join-Path $compileRoot 'output'
        $null = [IO.Directory]::CreateDirectory($output)
        $words = @([IO.File]::ReadAllLines((Join-Path $BaseBuild 'replay.rsp'), $utf8) |
            ForEach-Object { $_.Replace('{base}', $BaseBuild).Replace('{output}', $output) })
        $response = Join-Path $compileRoot 'compose.rsp'
        [IO.File]::WriteAllLines($response, $words, $utf8)
        Push-Location -LiteralPath $candidate
        try {
            $log = @(Invoke-Rustc $manifest.compiler $response)
            $code = $LASTEXITCODE
        } finally {
            Pop-Location
        }
        $log | Write-Output
        if ($code -ne 0) { throw "Rust compiler exited $code; previous image retained." }
        $extra = ($words | Where-Object { $_ -clike 'extra-filename=*' } | Select-Object -First 1) -creplace '^extra-filename=', ''
        $dll = Join-Path $output "victory_hot$extra.dll"
        if (-not [IO.File]::Exists($dll)) { throw 'The compiler produced no hot image; previous image retained.' }
        $published = Join-Path $stage 'image.dll'
        Copy-Artifact $dll $published
        $pdb = [IO.Path]::ChangeExtension($dll, '.pdb')
        if ([IO.File]::Exists($pdb)) { Copy-Artifact $pdb (Join-Path ([IO.Path]::GetDirectoryName($Watch)) ([IO.Path]::GetFileName($pdb))) }
        if ([IO.File]::Exists($Watch)) { [IO.File]::Replace($published, $Watch, (Join-Path $stage 'previous.dll')) }
        else { [IO.File]::Move($published, $Watch) }
        Write-Output "Composed hot image: $Watch"
    } finally {
        $ownedRelative = Get-RelativeArtifact $compileParent $compileRoot
        if ($ownedRelative -cnotmatch '^vicio-hot-[0-9a-f]{32}$') { throw 'Unexpected compiler scratch path; cleanup refused.' }
        if ([IO.Directory]::Exists($compileRoot)) { Remove-Item -LiteralPath $compileRoot -Recurse -Force }
        Remove-SiblingStaging $Watch $stage
    }
}

Push-Location -LiteralPath $root
try {
    if ($Action -eq 'capture') { Capture-HotBuild; return }
    if ($Action -eq 'compose') { Compose-HotImage; return }
    if ($Action -eq 'build') {
        if (Test-Path -LiteralPath $buildReceipt) { Remove-Item -LiteralPath $buildReceipt }
        $sourceCommit = Get-BuildHead
        $sourceHashes = [ordered]@{}
        foreach ($source in Get-HotSourcePaths) { $sourceHashes[$source] = Get-Sha256 (Join-Path $root $source) }
        # Cargo passes no build-script link arguments to a Rust dylib, so the
        # delay-load of d3d12.dll that victory.exe's build.rs asks for reaches
        # victory_runtime.dll from here (the other links warn LNK4199 and ignore it).
        $env:RUSTFLAGS = '--cfg victory_hot -C link-arg=/DELAYLOAD:d3d12.dll -C link-arg=delayimp.lib'

        # The JSON messages name the build-script output of the runtime this build links.
        $messages = & cargo build --profile hot -p victory --message-format=json-render-diagnostics @CargoArgs
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $runtimeOut = $messages | Where-Object { $_ -like '{*' } | ForEach-Object { $_ | ConvertFrom-Json } |
            Where-Object { $_.reason -eq 'build-script-executed' -and $_.package_id -match 'victory-runtime' } |
            Select-Object -Last 1 -ExpandProperty out_dir
        if (-not $runtimeOut) { throw 'cargo reported no build-script output for victory-runtime' }

        # Compiled afresh with -v, to record its rustc command for -Action reload.
        & cargo clean --profile hot -p victory-hot
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $previousPreference = $ErrorActionPreference
        try {
            $ErrorActionPreference = 'Continue'
            $log = & cargo build --profile hot -p victory-hot -v @CargoArgs 2>&1 | ForEach-Object { "$_" }
            $code = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $previousPreference
        }
        if ($code -ne 0) { $log | Write-Host; exit $code }
        $line = $log | Where-Object { $_ -match 'Running `(.*--crate-name victory_hot .*--crate-type dylib.*)`' } | Select-Object -Last 1
        if (-not $line) { $log | Write-Host; throw 'no rustc command for victory_hot in the cargo output' }
        # Cargo quotes an argument with spaces Windows-style: in double quotes,
        # an inner quote as \" and other backslashes literal. One argument per
        # line is rustc's @file form.
        $null = $line -match 'Running `(.*)`'
        $words = [regex]::Matches($Matches[1], '(?:"(?:\\"|[^"])*"|''[^'']*''|[^\s"''])+') | ForEach-Object {
            [regex]::Replace($_.Value, '"((?:\\"|[^"])*)"|''([^'']*)''', { param($m) ($m.Groups[1].Value -replace '\\"', '"') + $m.Groups[2].Value })
        }
        $words = @($words | Where-Object { $_ -notmatch '^--(error-format|json|diagnostic-width)=' })
        $words[0] = Get-ActualCompiler $words[0]
        [IO.File]::WriteAllLines($command, $words, $utf8)

        & cargo build --profile hot -p victory-hot --example hot_reload @CargoArgs
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

        $sysroot = Split-Path (Split-Path $words[0] -Parent) -Parent
        $std = Get-ChildItem (Join-Path $sysroot 'lib\rustlib\x86_64-pc-windows-msvc\lib') -Filter 'std-*.dll' | Select-Object -First 1
        if ($std -and -not (Test-Path (Join-Path $out $std.Name))) {
            Copy-Item $std.FullName $out
        }

        $listed = Join-Path $runtimeOut 'identity-files.txt'
        if (-not (Test-Path $listed)) { throw "victory-runtime wrote no $listed" }
        Get-IdentityHashes (Get-Content $listed) | Set-Content -Path $snapshot -Encoding ASCII
        # The value the runtime logs and the loader compares: 0x<16 hex digits>u64 in identity.rs.
        ((Get-Content (Join-Path $runtimeOut 'identity.rs') -Raw) -replace '^0x([0-9a-f]{16})u64\s*$', '$1') |
            Set-Content -Path (Join-Path $out 'identity.txt') -Encoding ASCII

        foreach ($source in $sourceHashes.Keys) {
            if ((Get-Sha256 (Join-Path $root $source)) -cne $sourceHashes[$source]) { throw "Hot source changed during build: $source" }
        }
        if ((Get-BuildHead) -cne $sourceCommit) { throw 'HEAD changed during the hot build.' }
        $artifacts = [ordered]@{}
        foreach ($name in @('victory.exe', 'victory_runtime.dll', 'victory_hot.dll', 'identity.txt',
                'identity.sha256.txt', 'victory_hot.rustc-args.txt')) {
            $artifacts[$name] = Get-Sha256 (Join-Path $out $name)
        }
        foreach ($file in Get-ChildItem -LiteralPath $out -File | Where-Object { $_.Name -match '^(?:std-.+\.dll|victory(?:_runtime|_hot)?\.pdb)$' }) {
            $artifacts[$file.Name] = Get-Sha256 $file.FullName
        }
        $receipt = [ordered]@{
            sourceCommit = $sourceCommit; source = $sourceHashes; artifacts = $artifacts
            compiler = $words[0]; compilerSha256 = Get-Sha256 $words[0]
        }
        [IO.File]::WriteAllText($buildReceipt, ($receipt | ConvertTo-Json -Depth 4), $utf8)
        $runtime = $artifacts['victory_runtime.dll']
        Write-Host "hot build in $out (victory_runtime.dll $($runtime.Substring(0, 8)))"
        return
    }

    if (-not (Test-Path $command) -or -not (Test-Path $snapshot)) {
        throw "no hot build in ${out}: run tools\hot.ps1 -Action build first"
    }

    if ($Action -eq 'stage') {
        if (-not $To -or -not $Name) { throw '-Action stage needs -To <builds folder> and -Name <build name>' }
        $dest = Join-Path $To $Name
        $null = New-Item -ItemType Directory -Force -Path $dest
        $files = @('victory.exe', 'victory.pdb', 'victory_runtime.dll', 'victory_runtime.pdb', 'victory_hot.dll', 'victory_hot.pdb') +
            @(Get-ChildItem $out -Filter 'std-*.dll' | ForEach-Object { $_.Name })
        foreach ($file in $files) {
            $path = Join-Path $out $file
            if (Test-Path $path) { Copy-Item $path $dest -Force }
        }
        # powershell -File passes a list as one comma-joined string.
        foreach ($file in @($Image -split ',' | Where-Object { $_ })) { Copy-Item $file $dest -Force }
        Write-Host "staged the hot build in $dest"
        return
    }

    if ($Bed) {
        $game = Find-BedGame
        if ($game -is [string]) {
            Write-Host "Refused: $game"
            exit 2
        }
        Write-Host "victory pid $($game.Pid) runs this hot build from $($game.Folder)"
        $Watch = Join-Path $game.Folder 'victory_hot.dll'
    }

    $statics = Get-HotModules | Select-String -Pattern '^\s*(pub(\([a-z]+\))?\s+)?static\s|thread_local!'
    if ($statics) {
        $statics | ForEach-Object { Write-Host "  $($_.Path):$($_.LineNumber): $($_.Line.Trim())" }
        Write-Host 'A hot module defines no statics: an image would get its own copy. Move them into the runtime crate.'
        exit 2
    }

    $changed = @(Get-IdentityChanges)
    if ($changed) {
        Write-Host 'Needs a restart: these files are outside the hot modules and changed since the running build.'
        Write-Host 'They are part of the runtime, which only a restart replaces; an image is compiled against the'
        Write-Host 'running one. Run tools\hot.ps1 -Action build and restart the game.'
        $changed | ForEach-Object { Write-Host "  $_" }
        exit 2
    }

    $words = [IO.File]::ReadAllLines($command, $utf8)
    $arguments = Join-Path $out 'victory_hot.rustc-args.rsp'
    [IO.File]::WriteAllLines($arguments, @($words | Select-Object -Skip 1), $utf8)
    $deps = $words[[array]::IndexOf($words, '--out-dir') + 1]
    $extra = ($words | Where-Object { $_ -like 'extra-filename=*' } | Select-Object -First 1) -replace '^extra-filename=', ''
    $dll = Join-Path $deps "victory_hot$extra.dll"
    $pdb = Join-Path $deps "victory_hot$extra.pdb"

    # Cargo hard-links target\hot\victory_hot.dll and .pdb to these: the link
    # must not write the watched file in place.
    Remove-Item $dll, $pdb -Force -ErrorAction SilentlyContinue
    $started = Get-Date
    $log = @(Invoke-Rustc $words[0] $arguments)
    $code = $LASTEXITCODE
    $log | Write-Host
    if ($code -ne 0) {
        # E0603 private item, E0616 private field, E0624 private method, E0451 private field in a constructor.
        $private = @($log | Where-Object { $_ -match '^error\[E0(603|616|624|451)\]: (.*)$' } | ForEach-Object { "  $($Matches[2])" } | Select-Object -Unique)
        if ($private) {
            Write-Host 'Needs a restart: the hot module now uses items that are private in the running runtime.'
            Write-Host 'Make them pub (a runtime change), run tools\hot.ps1 -Action build and restart the game.'
            $private | Write-Host
            exit 2
        }
        exit $code
    }


    if ($Bed) {
        $again = Find-BedGame
        if ($again -is [string] -or $again.Pid -ne $game.Pid) {
            Write-Host "Refused: the game changed while the image compiled ($(if ($again -is [string]) { $again } else { "pid $($again.Pid)" }))."
            exit 2
        }
    }

    $dir = Split-Path $Watch -Parent
    $temp = Join-Path $dir ".victory_hot.$PID.tmp"
    if ($dir -ne $out) { Copy-Item $pdb (Join-Path $dir 'victory_hot.pdb') -Force }
    Copy-Item $dll $temp -Force
    Move-Item $temp $Watch -Force
    Write-Host ("victory_hot.dll rebuilt in {0:N2} s, dropped at {1}" -f ((Get-Date) - $started).TotalSeconds, $Watch)
} finally {
    Pop-Location
}
