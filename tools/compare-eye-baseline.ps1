#Requires -Version 5.1
[CmdletBinding()]
param(
    [ValidateSet('Seal','Compare','InspectCapture')][string]$Mode = 'Compare',
    [string]$InputPath,
    [string]$LeftPath,
    [string]$RightPath,
    [string]$OutputPath,
    [string]$ReplayExe,
    [string]$CapturePath,
    [ValidateRange(1,120)][int]$TimeoutSeconds = 30
)
$ErrorActionPreference = 'Stop'

function Read-EyeJson([string]$Path) {
    if (-not $Path) { throw 'A JSON input path is required.' }
    Get-Content -Raw -LiteralPath $Path | ConvertFrom-Json
}
function Write-EyeJson($Value,[string]$Path) {
    if (-not $Path -or (Test-Path -LiteralPath $Path)) { throw 'Output must name a new JSON file.' }
    $text = $Value | ConvertTo-Json -Depth 35
    [IO.File]::WriteAllText([IO.Path]::GetFullPath($Path),$text,(New-Object Text.UTF8Encoding $false))
}
function Get-EyeCanonical($Value) {
    if ($null -eq $Value) { return 'null' }
    if ($Value -is [string] -or $Value -is [ValueType]) { return ConvertTo-Json -InputObject $Value -Compress }
    if ($Value -is [Collections.IDictionary]) {
        $parts = @(foreach ($key in @($Value.Keys | Sort-Object)) { (ConvertTo-Json -InputObject ([string]$key) -Compress)+':'+(Get-EyeCanonical $Value[$key]) })
        return '{'+($parts -join ',')+'}'
    }
    if ($Value -is [Collections.IEnumerable]) {
        $parts = @(foreach ($item in $Value) { Get-EyeCanonical $item })
        return '['+($parts -join ',')+']'
    }
    $parts = @(foreach ($property in @($Value.PSObject.Properties | Sort-Object Name)) {
        (ConvertTo-Json -InputObject $property.Name -Compress)+':'+(Get-EyeCanonical $property.Value)
    })
    '{'+($parts -join ',')+'}'
}
function Get-EyeFile([string]$Path) {
    $file = Get-Item -LiteralPath $Path -ErrorAction Stop
    if ($file.PSIsContainer) { throw "Expected a file: $Path" }
    $length=$file.Length; $written=$file.LastWriteTimeUtc.Ticks
    $digest=(Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
    $file.Refresh()
    if ($length -ne $file.Length -or $written -ne $file.LastWriteTimeUtc.Ticks) { throw "File changed while hashing: $Path" }
    [pscustomobject]@{path=$file.FullName;sha256=$digest;bytes=$length}
}
function Get-EyeTree([string]$Root,[switch]$MetadataOnly) {
    $base=(Get-Item -LiteralPath $Root -ErrorAction Stop).FullName.TrimEnd('\')+'\'
    @(foreach ($file in @(Get-ChildItem -LiteralPath $Root -File -Recurse -ErrorAction Stop | Sort-Object FullName)) {
        if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Reparse-point evidence files are unsupported.' }
        [pscustomobject]@{
            relative=$file.FullName.Substring($base.Length)
            bytes=$file.Length
            identity=if ($MetadataOnly) { $file.LastWriteTimeUtc.ToString('o') } else { (Get-EyeFile $file.FullName).sha256 }
        }
    })
}
function New-EyeManifest($Spec) {
    if ($Spec.schema -ne 1) { throw 'Expected baseline spec schema 1.' }
    $exe=Get-EyeFile $Spec.artifact.path
    $settings=Read-EyeJson $Spec.settings.path
    $modules=Read-EyeJson $Spec.plugins.path
    if ($settings -is [array] -or $settings -isnot [pscustomobject]) { throw 'Effective settings must be a JSON object.' }
    if ($modules.schema -ne 1 -or $null -eq $modules.modules) { throw 'Expected module inventory schema 1 with modules array.' }
    $observed=@(foreach($module in @($modules.modules)) {
        $identity=Get-EyeFile $module.path
        [pscustomobject]@{path=$identity.path;sha256=$identity.sha256}
    })
    $observer=Get-EyeFile $Spec.observer.path
    $captureImage=Get-EyeFile $Spec.capture.imagePath
    $inspection=Read-EyeJson $Spec.capture.inspectionPath
    if ($inspection.schema -ne 1 -or $inspection.kind -ne 'eye-capture-inspection' -or
        $inspection.packageReady -isnot [bool] -or -not $inspection.packageReady) { throw 'A successful native capture inspection is required.' }
    $required=@('frame.bin','contents.bin','deltas.bin','shaders.bin','present.bin','notes.txt')
    if (@($inspection.files).Count -ne $required.Count) { throw 'Inspection archive inventory is incomplete.' }
    foreach($name in $required) {
        $path=Join-Path $inspection.captureDirectory $name
        $stored=@($inspection.files | Where-Object { $_.path -eq $path })
        $now=Get-EyeFile $path
        if ($stored.Count -ne 1 -or $stored[0].sha256 -ne $now.sha256 -or $stored[0].bytes -ne $now.bytes) {
            throw ('Capture changed after inspection: '+$name)
        }
    }
    $imageFolder=Split-Path -Parent $captureImage.path
    if ($imageFolder -ne $inspection.captureDirectory -or
        [IO.Path]::GetFileName($captureImage.path) -cne ('frame-{0}.png' -f $Spec.capture.frame) -or
        $Spec.capture.frame -ne $inspection.recordedFrame -or $captureImage.sha256 -ne $inspection.captureImageSha256) {
        throw 'Image path/frame does not identify the inspected recorder package.'
    }
    $values=[ordered]@{}
    foreach($property in $settings.PSObject.Properties) { $values[$property.Name]=$property.Value }
    [pscustomobject]@{
        schema=1;kind='sealed-eye-baseline';sealedUtc=[DateTime]::UtcNow.ToString('o')
        run=$Spec.run;artifact=$exe;source=$Spec.artifact.source
        expectedArtifactSha256=$Spec.artifact.expectedSha256
        checkpoint=[pscustomobject]@{root=[IO.Path]::GetFullPath($Spec.checkpoint.root);label=$Spec.checkpoint.label;confirmed=$Spec.checkpoint.confirmed;files=@(Get-EyeTree $Spec.checkpoint.root)}
        scene=$Spec.scene
        settings=[pscustomobject]@{values=$values;complete=$Spec.settings.complete;unchangedSinceLaunch=$Spec.settings.unchangedSinceLaunch;evidence=Get-EyeFile $Spec.settings.evidencePath}
        plugins=[pscustomobject]@{complete=$modules.complete;processId=$modules.processId;processStartUtc=$modules.processStartUtc;modules=@($observed | Sort-Object path);evidence=Get-EyeFile $Spec.plugins.path}
        cache=[pscustomobject]@{root=[IO.Path]::GetFullPath($Spec.cache.root);namespace=$Spec.cache.namespace;warmConfirmed=$Spec.cache.warmConfirmed;settled=$Spec.cache.settled;loadMisses=$Spec.cache.loadMisses;unavailable=$Spec.cache.unavailable;storeFailures=$Spec.cache.storeFailures;evidence=Get-EyeFile $Spec.cache.evidencePath;inventoryKind='path-size-mtime-only';files=@(Get-EyeTree $Spec.cache.root -MetadataOnly)}
        observer=[pscustomobject]@{enabled=$Spec.observer.enabled;initialized=$Spec.observer.initialized;dll=$observer;evidence=Get-EyeFile $Spec.observer.evidencePath}
        capture=[pscustomobject]@{id=$Spec.capture.id;frame=$Spec.capture.frame;image=$captureImage;inspection=$inspection;replayMatchesScene=$Spec.capture.replayMatchesScene;instrumentation='D3D12 recorder';evidence=Get-EyeFile $Spec.capture.inspectionPath}
        provenance='File hashes are measured here; runtime identity, matching pose, settings completeness and warmth require the named runtime evidence. A JSON declaration alone is not runtime verification.'
    }
}
function New-EyeComparisonResult($Left,$Right,$Issues) {
    [pscustomobject]@{
        schema=1;kind='eye-comparison-preflight';metadataEligible=($Issues.Count -eq 0)
        issues=@($Issues);leftRun=$Left.run.id;rightRun=$Right.run.id
        fpsEligible=$false
        reason='Recorder captures are for geometry evidence, not a settled uninstrumented FPS baseline. Eligibility checks metadata consistency, not image correctness or evidence provenance.'
        allowedVariation=@('observer enabled/loaded','run PID/birth/ID/time','capture IDs/frames/output paths','log/record/capture/shader-save output paths')
    }
}
function Compare-EyeManifest($Left,$Right) {
    $issues=New-Object 'Collections.Generic.List[string]'
    foreach($pair in @(@('left',$Left),@('right',$Right))) {
        $name=$pair[0];$m=$pair[1]
        foreach($section in 'run','artifact','source','checkpoint','scene','settings','plugins','cache','observer','capture') {
            if($m.$section -isnot [pscustomobject]) { $issues.Add("${name}: required object missing or wrong type: $section") }
        }
        if($m.settings.values -isnot [pscustomobject] -or @($m.settings.values.PSObject.Properties).Count -eq 0) {
            $issues.Add("${name}: effective settings values must be a nonempty object")
        }
        if($m.observer.dll -isnot [pscustomobject] -or -not $m.observer.dll.path -or -not $m.observer.dll.sha256) {
            $issues.Add("${name}: observer DLL identity object missing")
        }
    }
    if($issues.Count) { return New-EyeComparisonResult $Left $Right $issues }
    foreach($pair in @(@('left',$Left),@('right',$Right))) {
        $name=$pair[0];$m=$pair[1]
        if ($m.schema -ne 1 -or $m.kind -ne 'sealed-eye-baseline') { $issues.Add("${name}: unsealed or unsupported manifest");continue }
        if (-not $m.run.id -or -not $m.run.processId -or -not $m.run.processStartUtc -or $m.run.soleGame -isnot [bool] -or -not $m.run.soleGame) { $issues.Add("${name}: sole-game identity incomplete") }
        foreach($key in 'machine','gpu','driver') { if (-not $m.run.$key) { $issues.Add("${name}: machine/GPU/driver identity incomplete");break } }
        if ($m.artifact.sha256 -ne $m.expectedArtifactSha256 -or $m.artifact.sha256 -ne $m.run.observedExecutableSha256 -or $m.artifact.path -ne $m.run.executablePath) { $issues.Add("${name}: executable identity mismatch") }
        if (-not $m.source.commit -or -not $m.source.stateSha256) { $issues.Add("${name}: build source identity incomplete") }
        if ($m.checkpoint.confirmed -isnot [bool] -or -not $m.checkpoint.confirmed -or -not $m.checkpoint.label -or @($m.checkpoint.files).Count -eq 0) { $issues.Add("${name}: checkpoint is not established") }
        if ($m.scene.matchConfirmed -isnot [bool] -or -not $m.scene.matchConfirmed -or -not $m.scene.camera -or -not $m.scene.pose) { $issues.Add("${name}: camera/pose match is unverified") }
        if ($m.settings.complete -isnot [bool] -or -not $m.settings.complete -or $m.settings.unchangedSinceLaunch -isnot [bool] -or -not $m.settings.unchangedSinceLaunch) { $issues.Add("${name}: effective settings incomplete or changed") }
        if ($m.plugins.complete -isnot [bool] -or -not $m.plugins.complete -or $m.plugins.processId -ne $m.run.processId -or $m.plugins.processStartUtc -ne $m.run.processStartUtc) { $issues.Add("${name}: loaded-module inventory identity incomplete") }
        if ($m.cache.warmConfirmed -isnot [bool] -or -not $m.cache.warmConfirmed -or $m.cache.settled -isnot [bool] -or -not $m.cache.settled -or -not $m.cache.namespace) { $issues.Add("${name}: settled warm-cache evidence missing") }
        foreach($key in 'loadMisses','unavailable','storeFailures') {
            $value=$m.cache.$key
            if ($null -eq $value -or $value -isnot [ValueType] -or $value -is [bool] -or $value -ne 0) { $issues.Add("${name}: cache $key must be measured zero") }
        }
        if ($m.observer.enabled -isnot [bool] -or $m.observer.initialized -isnot [bool] -or $m.observer.enabled -ne $m.observer.initialized) { $issues.Add("${name}: observer runtime state unverified") }
        $activation=$m.settings.values.PSObject.Properties['VICIO_INTERCEPT_DLL']
        if($m.observer.enabled) {
            if($null -eq $activation -or $activation.Value -isnot [string] -or
                -not [IO.Path]::IsPathRooted($activation.Value) -or $activation.Value -ne $m.observer.dll.path) {
                $issues.Add("${name}: ON requires the exact absolute observer activation path")
            }
        } elseif($null -ne $activation) { $issues.Add("${name}: OFF requires absent observer activation variable") }
        $loaded=@($m.plugins.modules | Where-Object { $_.path -eq $m.observer.dll.path -and $_.sha256 -eq $m.observer.dll.sha256 }).Count -eq 1
        if ($loaded -ne $m.observer.enabled) { $issues.Add("${name}: observer module state disagrees") }
        if (-not $m.capture.id -or $null -eq $m.capture.frame -or $m.capture.frame -is [string] -or $m.capture.frame -lt 0 -or $m.capture.inspection.kind -ne 'eye-capture-inspection' -or $m.capture.inspection.packageReady -isnot [bool] -or -not $m.capture.inspection.packageReady -or $m.capture.replayMatchesScene -isnot [bool] -or -not $m.capture.replayMatchesScene) { $issues.Add("${name}: complete reproducing same-frame capture missing") }
        if ($m.capture.inspection.captureImageSha256 -ne $m.capture.image.sha256) { $issues.Add("${name}: capture image does not match inspected package") }
    }
    if ($Left.observer.enabled -eq $Right.observer.enabled) { $issues.Add('Pair must contain observer ON and OFF') }
    foreach($key in 'machine','gpu','driver') { if($Left.run.$key -cne $Right.run.$key) { $issues.Add("Pair mismatch: $key") } }
    foreach($key in 'artifact','source','checkpoint','scene') {
        if ((Get-EyeCanonical $Left.$key) -cne (Get-EyeCanonical $Right.$key)) { $issues.Add("Pair mismatch: $key") }
    }
    foreach($key in 'root','namespace') {
        if ($Left.cache.$key -cne $Right.cache.$key) { $issues.Add("Pair mismatch: cache $key") }
    }
    if ((Get-EyeCanonical $Left.observer.dll) -cne (Get-EyeCanonical $Right.observer.dll)) { $issues.Add('Pair mismatch: observer DLL identity') }
    $routing=@('VICTORY_LOG_FILE','VICTORY_RECORD','VICTORY_CAPTURE','VICTORY_SHADER_SAVE')
    foreach($key in $routing) {
        $a=$Left.settings.values.PSObject.Properties[$key]
        $b=$Right.settings.values.PSObject.Properties[$key]
        if (($null -eq $a) -ne ($null -eq $b)) { $issues.Add("Pair mismatch: instrumentation setting $key presence");continue }
        if ($null -ne $a) {
            $aOn=$a.Value -is [string] -and -not [string]::IsNullOrWhiteSpace($a.Value)
            $bOn=$b.Value -is [string] -and -not [string]::IsNullOrWhiteSpace($b.Value)
            if ($aOn -ne $bOn -or ($aOn -and (-not [IO.Path]::IsPathRooted($a.Value) -or -not [IO.Path]::IsPathRooted($b.Value)))) {
                $issues.Add("Pair mismatch: instrumentation setting $key enabled state or absolute destination")
            }
        }
    }
    $settings=@(foreach($m in @($Left,$Right)) {
        $kept=[ordered]@{}
        foreach($p in $m.settings.values.PSObject.Properties) {
            if ($p.Name -notin ($routing+@('VICIO_INTERCEPT_DLL'))) { $kept[$p.Name]=$p.Value }
        }
        Get-EyeCanonical $kept
    })
    if ($settings[0] -cne $settings[1]) { $issues.Add('Pair mismatch: effective settings') }
    $plugins=@(foreach($m in @($Left,$Right)) { Get-EyeCanonical @($m.plugins.modules | Where-Object { $_.path -ne $m.observer.dll.path }) })
    if ($plugins[0] -cne $plugins[1]) { $issues.Add('Pair mismatch: loaded modules besides observer') }
    New-EyeComparisonResult $Left $Right $issues
}
function Invoke-EyeOfflineReplay([string]$Exe,[string]$Folder,[string[]]$Extra,[int]$Timeout) {
    # These fixed listing/flow options return before GPU replay/device creation.
    $info=New-Object Diagnostics.ProcessStartInfo
    $info.FileName=$Exe
    $quoted='"'+$Folder.TrimEnd('\')+'"'
    if ($Folder.Contains('"')) { throw 'Capture paths cannot contain quote characters.' }
    $info.Arguments='replay '+$quoted+' '+($Extra -join ' ')
    $info.UseShellExecute=$false;$info.CreateNoWindow=$true
    $info.RedirectStandardOutput=$true;$info.RedirectStandardError=$true
    $process=New-Object Diagnostics.Process
    $process.StartInfo=$info
    try {
        if (-not $process.Start()) { throw 'Offline replay inspector did not start.' }
        $stdout=$process.StandardOutput.ReadToEndAsync();$stderr=$process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit($Timeout*1000)) { $process.Kill();$process.WaitForExit();throw 'Owned offline replay inspector timed out.' }
        if (-not $stdout.Wait(5000) -or -not $stderr.Wait(5000)) { throw 'Offline replay output did not close.' }
        [pscustomobject]@{exitCode=$process.ExitCode;stdout=$stdout.Result;stderr=$stderr.Result}
    } finally { $process.Dispose() }
}
function Inspect-EyeCapture([string]$Exe,[string]$Folder,[string]$Prefix,[int]$Timeout) {
    $issues=New-Object 'Collections.Generic.List[string]'
    $files=@(foreach($name in 'frame.bin','contents.bin','deltas.bin','shaders.bin','present.bin','notes.txt') { Get-EyeFile (Join-Path $Folder $name) })
    if (Test-Path -LiteralPath (Join-Path $Folder 'failed.txt')) { $issues.Add('Recorder failed.txt exists') }
    $notes=Get-Content -LiteralPath (Join-Path $Folder 'notes.txt')
    $summaries=0
    foreach($line in $notes) {
        if ($line.Trim()) {
            if ($line -match '^\d+ submissions, \d+ lists, \d+ resources, \d+ pipelines; \d+ MB of the card.s memory, \d+ MB of changes by the CPU; [0-9.]+ s:') { $summaries++ }
            else { $issues.Add('Recorder note requires investigation: '+$line) }
        }
    }
    if ($summaries -ne 1) { $issues.Add('Expected exactly one recorder completion summary') }
    $pngs=@(Get-ChildItem -LiteralPath $Folder -Filter 'frame-*.png' -File)
    if ($pngs.Count -ne 1) { $issues.Add('Expected exactly one captured-frame PNG') }
    if ($pngs.Count -eq 1) {
        Add-Type -AssemblyName System.Drawing
        try { $image=[Drawing.Bitmap]::new($pngs[0].FullName);$image.Dispose() }
        catch { $issues.Add('Captured-frame PNG cannot be decoded') }
    }
    $listing=Invoke-EyeOfflineReplay $Exe $Folder @('--listing','0..127') $Timeout
    $flow=Invoke-EyeOfflineReplay $Exe $Folder @('--flow','0..127','--flow-draws','--flow-slots','40') $Timeout
    if ($listing.exitCode -ne 0 -or $flow.exitCode -ne 0) { $issues.Add('Native offline capture parser rejected package') }
    if ($listing.stdout -notmatch '(?m)^list ' -or $flow.stdout -notmatch '(?m)^list ') { $issues.Add('No submitted list evidence in bounded listing/flow') }
    if ($listing.stdout -notmatch '(?m)^\d+ (Draw|DrawIndexed|Indirect|DispatchMesh)\b') { $issues.Add('No geometry command in bounded listing') }
    $utf8=New-Object Text.UTF8Encoding $false
    foreach($suffix in '.listing.txt','.flow.txt') { if(Test-Path -LiteralPath ($Prefix+$suffix)) { throw 'Inspector evidence output already exists.' } }
    [IO.File]::WriteAllText(($Prefix+'.listing.txt'),$listing.stdout+"`n"+$listing.stderr,$utf8)
    [IO.File]::WriteAllText(($Prefix+'.flow.txt'),$flow.stdout+"`n"+$flow.stderr,$utf8)
    [pscustomobject]@{
        schema=1;kind='eye-capture-inspection';packageReady=($issues.Count -eq 0);issues=@($issues)
        replayExe=Get-EyeFile $Exe;captureDirectory=[IO.Path]::GetFullPath($Folder);files=$files
        captureImageSha256=if($pngs.Count -eq 1) { (Get-EyeFile $pngs[0].FullName).sha256 } else { $null }
        recordedFrame=if($pngs.Count -eq 1 -and $pngs[0].BaseName -match '^frame-(\d+)$') { [long]$Matches[1] } else { $null }
        listingExit=$listing.exitCode;flowExit=$flow.exitCode;listRange='0..127';maxFlowSlots=40
        listing=Get-EyeFile ($Prefix+'.listing.txt');flow=Get-EyeFile ($Prefix+'.flow.txt')
        gpuReplayPerformed=$false;visualReproductionVerified=$false
        limitation='Native parser and file/notes gates do not prove GPU replay reproduces the eye anomaly. Listing/flow are bounded to the first128 submitted list positions.'
    }
}
if ($MyInvocation.InvocationName -eq '.') { return }
if (-not $OutputPath -or (Test-Path -LiteralPath $OutputPath)) { throw 'A new OutputPath is required.' }
$result=switch($Mode) {
    'Seal' { New-EyeManifest (Read-EyeJson $InputPath) }
    'Compare' { Compare-EyeManifest (Read-EyeJson $LeftPath) (Read-EyeJson $RightPath) }
    'InspectCapture' { Inspect-EyeCapture $ReplayExe $CapturePath ([IO.Path]::GetFullPath($OutputPath)) $TimeoutSeconds }
}
Write-EyeJson $result $OutputPath
$result
if (($Mode -eq 'Compare' -and -not $result.metadataEligible) -or
    ($Mode -eq 'InspectCapture' -and -not $result.packageReady)) { exit 2 }
