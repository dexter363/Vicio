#Requires -Version 5.1
param(
    [string]$HelperPath=(Join-Path $PSScriptRoot '..\compare-eye-baseline.ps1'),
    [string]$ReplayExe=(Join-Path $PSScriptRoot '..\..\target\release\victory.exe'),
    [string]$OutputRoot=(Join-Path $PSScriptRoot '..\..\target\eye-baseline-checks')
)
$ErrorActionPreference='Stop'
$testReplayExe=$ReplayExe
. $HelperPath
$ReplayExe=$testReplayExe
$root=Join-Path ([IO.Path]::GetFullPath($OutputRoot)) ([guid]::NewGuid().ToString('N'))
$null=New-Item -ItemType Directory -Force -Path $root
$script:checks=0
function Check([bool]$Condition,[string]$Name) { if(-not $Condition) { throw ('FAILED: '+$Name) };$script:checks++ }
function JsonCopy($Value) { $Value | ConvertTo-Json -Depth 35 | ConvertFrom-Json }
function WriteText([string]$Path,[string]$Text) { [IO.File]::WriteAllText($Path,$Text) }
function ExpectReject([scriptblock]$Action,[string]$Name) { $rejected=$false;try { $null=& $Action } catch { $rejected=$true };Check $rejected $Name }
function NewCapture([string]$Path) {
    $null=New-Item -ItemType Directory -Force -Path $Path
    $summary="1 submissions, 1 lists, 0 resources, 0 pipelines; 0 MB of the card's memory, 0 MB of changes by the CPU; 0.1 s:"
    $stream=New-Object IO.MemoryStream
    $writer=New-Object IO.BinaryWriter $stream
    try {
        $writer.Write([Text.Encoding]::ASCII.GetBytes('VICFRAME'));$writer.Write([uint32]1)
        $adapter=[Text.Encoding]::UTF8.GetBytes('synthetic fixture');$writer.Write([uint32]$adapter.Length);$writer.Write($adapter)
        $writer.Write([uint32]0);$writer.Write([uint32]0)
        $note=[Text.Encoding]::UTF8.GetBytes($summary);$writer.Write([uint32]1);$writer.Write([uint32]$note.Length);$writer.Write($note)
        for($i=0;$i -lt 8;$i++) { $writer.Write([uint32]0) }
        $writer.Write([uint32]1);$writer.Write([int32]0);$writer.Write([uint64]17)
        $writer.Write([byte]1);$writer.Write([uint32]3);$writer.Write([uint32]1);$writer.Write([uint32]0);$writer.Write([uint32]0)
        $writer.Write([uint32]1);$writer.Write([uint32]17);$writer.Write([uint32]1);$writer.Write([uint32]0);$writer.Write([uint32]0);$writer.Write([uint32]0)
        $writer.Write([uint32]0)
        $writer.Write([uint32]1)
        foreach($value in @(1,0,1,1,28,256)) { $writer.Write([uint32]$value) };$writer.Write([uint64]0)
        $writer.Flush();[IO.File]::WriteAllBytes((Join-Path $Path 'frame.bin'),$stream.ToArray())
    } finally { $writer.Dispose();$stream.Dispose() }
    foreach($name in 'contents.bin','deltas.bin','shaders.bin') { [IO.File]::WriteAllBytes((Join-Path $Path $name),[byte[]]@()) }
    [IO.File]::WriteAllBytes((Join-Path $Path 'present.bin'),(New-Object byte[] 256))
    WriteText (Join-Path $Path 'notes.txt') $summary
    Add-Type -AssemblyName System.Drawing
    $image=New-Object Drawing.Bitmap 1,1
    try { $image.Save((Join-Path $Path 'frame-17.png'),[Drawing.Imaging.ImageFormat]::Png) } finally { $image.Dispose() }
}
$capture=Join-Path $root 'capture-1';NewCapture $capture
$inspection=Inspect-EyeCapture ([IO.Path]::GetFullPath($ReplayExe)) $capture (Join-Path $root 'inspect') 10
Check $inspection.packageReady ('native synthetic package parse: '+($inspection.issues -join '; '))
Check (-not $inspection.gpuReplayPerformed) 'offline inspection never reports GPU replay'
Check ($inspection.recordedFrame -eq 17) 'recorded frame comes from actual PNG filename'
$inspectionPath=Join-Path $root 'inspection.json';Write-EyeJson $inspection $inspectionPath
WriteText (Join-Path $capture 'notes.txt') ''
$bad=Inspect-EyeCapture ([IO.Path]::GetFullPath($ReplayExe)) $capture (Join-Path $root 'empty-notes') 10
Check (-not $bad.packageReady) 'empty completion notes rejected'
WriteText (Join-Path $capture 'notes.txt') 'missing command list'
$bad=Inspect-EyeCapture ([IO.Path]::GetFullPath($ReplayExe)) $capture (Join-Path $root 'bad-notes') 10
Check (-not $bad.packageReady) 'incomplete recording notes rejected'
NewCapture $capture
WriteText (Join-Path $capture 'failed.txt') 'fixture failure'
$bad=Inspect-EyeCapture ([IO.Path]::GetFullPath($ReplayExe)) $capture (Join-Path $root 'failed') 10
Check (-not $bad.packageReady) 'failed marker rejected'
Remove-Item -LiteralPath (Join-Path $capture 'failed.txt')
$frame=[IO.File]::ReadAllBytes((Join-Path $capture 'frame.bin'))
[IO.File]::WriteAllBytes((Join-Path $capture 'frame.bin'),[byte[]]@(1,2,3))
$bad=Inspect-EyeCapture ([IO.Path]::GetFullPath($ReplayExe)) $capture (Join-Path $root 'truncated') 10
Check (-not $bad.packageReady -and $bad.listingExit -ne 0) 'native parser rejects truncated frame'
[IO.File]::WriteAllBytes((Join-Path $capture 'frame.bin'),$frame)
$inspection=Inspect-EyeCapture ([IO.Path]::GetFullPath($ReplayExe)) $capture (Join-Path $root 'final-inspect') 10
$inspectionPath=Join-Path $root 'final-inspection.json';Write-EyeJson $inspection $inspectionPath

$exe=Join-Path $root 'fixture.exe';WriteText $exe 'fixture artifact, never executed'
$dll=Join-Path $root 'observer.dll';WriteText $dll 'fixture observer, never loaded'
$otherDll=Join-Path $root 'plugin.dll';WriteText $otherDll 'fixture plugin, never loaded'
$saveRoot=Join-Path $root 'saves';$cacheRoot=Join-Path $root 'cache'
$null=New-Item -ItemType Directory -Force -Path $saveRoot,$cacheRoot
WriteText (Join-Path $saveRoot 'checkpoint') 'same saved point'
WriteText (Join-Path $cacheRoot 'pipeline') 'fixture cache state'
$settingsPath=Join-Path $root 'settings.json';Write-EyeJson ([pscustomobject]@{VICTORY_AMBIENT='0.8';VICTORY_RECORD=(Join-Path $root 'record-on');VICIO_INTERCEPT_DLL=$dll}) $settingsPath
$proof=Join-Path $root 'proof.txt';WriteText $proof 'SYNTHETIC contract fixture; no real runtime evidence'
$modulesPath=Join-Path $root 'modules.json'
Write-EyeJson ([pscustomobject]@{schema=1;complete=$true;processId=10;processStartUtc='2026-11-28T00:00:00Z';modules=@([pscustomobject]@{path=$dll},[pscustomobject]@{path=$otherDll})}) $modulesPath
$hash=(Get-EyeFile $exe).sha256
$spec=[pscustomobject]@{
    schema=1
    run=[pscustomobject]@{id='fixture-on';processId=10;processStartUtc='2026-11-28T00:00:00Z';soleGame=$true;executablePath=$exe;observedExecutableSha256=$hash;machine='fixture';gpu='fixture';driver='fixture'}
    artifact=[pscustomobject]@{path=$exe;expectedSha256=$hash;source=[pscustomobject]@{commit='fixture';stateSha256=('A'*64)}}
    checkpoint=[pscustomobject]@{root=$saveRoot;label='fixture checkpoint';confirmed=$true}
    scene=[pscustomobject]@{camera='fixture camera';pose='fixture pose';matchConfirmed=$true}
    settings=[pscustomobject]@{path=$settingsPath;evidencePath=$proof;complete=$true;unchangedSinceLaunch=$true}
    plugins=[pscustomobject]@{path=$modulesPath}
    cache=[pscustomobject]@{root=$cacheRoot;namespace=('B'*64);warmConfirmed=$true;settled=$true;loadMisses=0;unavailable=0;storeFailures=0;evidencePath=$proof}
    observer=[pscustomobject]@{enabled=$true;initialized=$true;path=$dll;evidencePath=$proof}
    capture=[pscustomobject]@{id='fixture';frame=17;imagePath=(Join-Path $capture 'frame-17.png');inspectionPath=$inspectionPath;replayMatchesScene=$true}
}
$left=JsonCopy (New-EyeManifest $spec)
$right=JsonCopy $left
$right.run.id='fixture-off';$right.run.processId=11;$right.plugins.processId=11
$right.observer.enabled=$false;$right.observer.initialized=$false
$right.settings.values.PSObject.Properties.Remove('VICIO_INTERCEPT_DLL')
$right.plugins.modules=@($right.plugins.modules | Where-Object {$_.path -ne $dll})
$right.settings.values.VICTORY_RECORD=Join-Path $root 'record-off'
Check (Compare-EyeManifest $left $right).metadataEligible 'matching single observer factor accepted as metadata only'
Check (-not (Compare-EyeManifest $left $right).fpsEligible) 'instrumented capture never qualifies FPS baseline'
function Mutation([string]$Name,[scriptblock]$Change) {
    $changed=JsonCopy $right;& $Change $changed
    Check (-not (Compare-EyeManifest $left $changed).metadataEligible) $Name
}
Mutation 'different executable rejected' {param($m) $m.artifact.sha256='C'*64}
Mutation 'wrong process birth inventory rejected' {param($m) $m.plugins.processStartUtc='2026-11-28T00:00:01Z'}
Mutation 'same observer state rejected' {param($m) $m.observer.enabled=$true;$m.observer.initialized=$true}
Mutation 'different checkpoint rejected' {param($m) $m.checkpoint.files[0].identity='C'*64}
Mutation 'different pose rejected' {param($m) $m.scene.pose='other'}
Mutation 'unconfirmed camera rejected' {param($m) $m.scene.matchConfirmed='true'}
Mutation 'effective settings drift rejected' {param($m) $m.settings.values.VICTORY_AMBIENT='1'}
Mutation 'extra loaded module rejected' {param($m) $m.plugins.modules+=@([pscustomobject]@{path='extra';sha256='C'*64})}
Mutation 'cache namespace drift rejected' {param($m) $m.cache.namespace='C'*64}
Mutation 'cache miss rejected' {param($m) $m.cache.loadMisses=1}
Mutation 'unknown cache misses rejected' {param($m) $m.cache.loadMisses=$null}
Mutation 'boolean cache zero rejected' {param($m) $m.cache.loadMisses=$false}
Mutation 'unproven replay rejected' {param($m) $m.capture.replayMatchesScene=$false}
Mutation 'mismatched capture image rejected' {param($m) $m.capture.inspection.captureImageSha256='C'*64}
Mutation 'different driver rejected' {param($m) $m.run.driver='different'}
Mutation 'recorder disabled on one side rejected' {param($m) $m.settings.values.VICTORY_RECORD=''}
Mutation 'recorder missing on one side rejected' {param($m) $m.settings.values.PSObject.Properties.Remove('VICTORY_RECORD')}
Mutation 'relative recorder destination rejected' {param($m) $m.settings.values.VICTORY_RECORD='relative'}
Mutation 'string replay proof rejected' {param($m) $m.capture.replayMatchesScene='true'}
Mutation 'source build identity drift rejected' {param($m) $m.source.stateSha256='C'*64}
Mutation 'OFF activation present rejected' {param($m) $m.settings.values | Add-Member -NotePropertyName VICIO_INTERCEPT_DLL -NotePropertyValue $dll}
Mutation 'OFF activation empty rejected' {param($m) $m.settings.values | Add-Member -NotePropertyName VICIO_INTERCEPT_DLL -NotePropertyValue ''}
Mutation 'OFF activation null rejected' {param($m) $m.settings.values | Add-Member -NotePropertyName VICIO_INTERCEPT_DLL -NotePropertyValue $null}
foreach($badValue in @($null,'invalid',@('invalid'),([pscustomobject]@{}))) {
    $a=JsonCopy $left;$b=JsonCopy $right;$a.settings.values=$badValue;$b.settings.values=$badValue
    Check (-not (Compare-EyeManifest $a $b).metadataEligible) 'missing/null/wrong-type settings rejected on both sides'
}
$a=JsonCopy $left;$b=JsonCopy $right;$a.settings.PSObject.Properties.Remove('values');$b.settings.PSObject.Properties.Remove('values')
Check (-not (Compare-EyeManifest $a $b).metadataEligible) 'absent settings values rejected on both sides'
$a=JsonCopy $left;$a.settings.values.PSObject.Properties.Remove('VICIO_INTERCEPT_DLL')
Check (-not (Compare-EyeManifest $a $right).metadataEligible) 'ON activation absent rejected'
$a=JsonCopy $left;$a.settings.values.VICIO_INTERCEPT_DLL='wrong.dll'
Check (-not (Compare-EyeManifest $a $right).metadataEligible) 'ON activation wrong path rejected'
WriteText (Join-Path $capture 'contents.bin') 'changed after capture inspection'
ExpectReject { New-EyeManifest $spec } 'stale capture archive rejected at seal'
[IO.File]::WriteAllBytes((Join-Path $capture 'contents.bin'),[byte[]]@())
$badSpec=JsonCopy $spec;$badSpec.capture.frame=18
ExpectReject { New-EyeManifest $badSpec } 'wrong capture frame rejected at seal'
Check ((Get-EyeCanonical ([pscustomobject]@{b=2;a=1})) -eq (Get-EyeCanonical ([pscustomobject]@{a=1;b=2}))) 'canonical settings ignore property order'
$specPath=Join-Path $root 'spec.json';Write-EyeJson $spec $specPath
$leftPath=Join-Path $root 'left.json';Write-EyeJson $left $leftPath
$rightPath=Join-Path $root 'right.json';Write-EyeJson $right $rightPath
$sealPath=Join-Path $root 'cli-seal.json'
& $HelperPath -Mode Seal -InputPath $specPath -OutputPath $sealPath | Out-Null
Check ((Read-EyeJson $sealPath).kind -eq 'sealed-eye-baseline') 'Seal command entry point'
$comparisonPath=Join-Path $root 'cli-compare.json'
& $HelperPath -Mode Compare -LeftPath $leftPath -RightPath $rightPath -OutputPath $comparisonPath | Out-Null
Check (Read-EyeJson $comparisonPath).metadataEligible 'Compare command entry point'
$inspectPath=Join-Path $root 'cli-inspect.json'
& $HelperPath -Mode InspectCapture -ReplayExe $ReplayExe -CapturePath $capture -OutputPath $inspectPath | Out-Null
Check (Read-EyeJson $inspectPath).packageReady 'InspectCapture command entry point'
Write-Output ("Eye baseline checks passed: {0}; synthetic fixtures only; no GPU replay, game launch, bed or input. Evidence: {1}" -f $script:checks,$root)
