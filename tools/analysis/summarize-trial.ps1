#Requires -Version 5.1
[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$LogPath,
    [Parameter(Mandatory=$true)][string]$OutputPath,
    [string]$CapturePath,
    [string]$ResultPath,
    [string]$StartUtc,
    [string]$EndUtc
)
$ErrorActionPreference='Stop'
$invariant=[Globalization.CultureInfo]::InvariantCulture
$files=New-Object 'Collections.Generic.List[object]'
function InputFile([string]$Path,[string]$Role) {
    $resolved=(Resolve-Path -LiteralPath $Path -ErrorAction Stop).Path
    if(-not [IO.File]::Exists($resolved)){throw "Input is not a file: $Role"}
    if([string]::Equals([IO.Path]::GetFullPath($OutputPath),$resolved,[StringComparison]::OrdinalIgnoreCase)){throw 'Output must not overwrite an input file.'}
    $files.Add([pscustomobject]@{role=$Role;path=$resolved;sha256=(Get-FileHash -LiteralPath $resolved -Algorithm SHA256).Hash;bytes=(Get-Item -LiteralPath $resolved).Length})
    $resolved
}
function Utc([object]$Text) {
    if($Text -is [DateTimeOffset]){return $Text.ToUniversalTime()}
    if($Text -is [DateTime]){
        if($Text.Kind -eq [DateTimeKind]::Unspecified){throw 'Timestamp requires an explicit UTC offset.'}
        return ([DateTimeOffset]$Text).ToUniversalTime()
    }
    if($Text -notmatch '(?:Z|[+-]\d\d:\d\d)$'){throw 'Timestamp requires an explicit UTC offset.'}
    [DateTimeOffset]::Parse($Text,$invariant).ToUniversalTime()
}
function Number([object]$Value) {
    $number=0.0
    if([double]::TryParse([string]$Value,[Globalization.NumberStyles]::Float,$invariant,[ref]$number) -and
        -not [double]::IsNaN($number) -and -not [double]::IsInfinity($number) -and $number -ge 0){return $number}
    return $null
}
function Statistics([object[]]$Values,[int]$Rows) {
    $valid=@($Values | Where-Object {$null -ne $_})
    if(-not $valid.Count){return [ordered]@{count=0;missing_rows=$Rows;min=$null;mean=$null;max=$null}}
    $measure=$valid | Measure-Object -Minimum -Maximum -Average
    [ordered]@{count=$valid.Count;missing_rows=$Rows-$valid.Count;min=$measure.Minimum;mean=$measure.Average;max=$measure.Maximum}
}
if(($StartUtc -and -not $EndUtc) -or ($EndUtc -and -not $StartUtc)){throw 'StartUtc and EndUtc must be supplied together.'}
if($CapturePath -and ($StartUtc -or $EndUtc)){throw 'Use either capture-derived bounds or explicit UTC bounds.'}
$log=InputFile $LogPath 'log'
$windowStart=$null;$windowEnd=$null;$captureSummary=$null;$identity=$null
$guaranteedStart=$null;$guaranteedEnd=$null;$selectionPolicy='all-matching-log-rows'
if($StartUtc){$windowStart=Utc $StartUtc;$windowEnd=Utc $EndUtc}
if($StartUtc){$selectionPolicy='explicit-UTC-bounds-inclusive'}
if($CapturePath){
    $captureFile=InputFile $CapturePath 'capture-manifest'
    $capture=Get-Content -LiteralPath $captureFile -Raw | ConvertFrom-Json
    $frequency=Number $capture.qpc_frequency
    $start=Number $capture.start_qpc;$end=Number $capture.end_qpc
    if($null -eq $frequency -or $frequency -le 0 -or $null -eq $start -or $null -eq $end -or $end -le $start){throw 'Capture requires positive QPC frequency and increasing start/end counters.'}
    $windowStart=Utc $capture.utc_before_start_qpc
    $anchorAfter=Utc $capture.utc_after_start_qpc
    if($anchorAfter -lt $windowStart){throw 'Capture UTC anchors must be ordered.'}
    $duration=([decimal]$capture.end_qpc-[decimal]$capture.start_qpc)/[decimal]$capture.qpc_frequency
    $earliestEnd=$windowStart.AddTicks([long]($duration*10000000))
    $windowEnd=$anchorAfter.AddTicks([long]($duration*10000000))
    $selectionPolicy='possible-capture-envelope-inclusive'
    if($anchorAfter -le $earliestEnd){$guaranteedStart=$anchorAfter;$guaranteedEnd=$earliestEnd}
    $frames=@($capture.frames | Where-Object {$null -ne $_})
    $gaps=New-Object 'Collections.Generic.List[object]'
    $previous=$null
    foreach($frame in $frames){
        $qpc=Number $frame.capture_start_qpc
        if($null -eq $qpc -or $qpc -lt $start -or $qpc -gt $end -or ($null -ne $previous -and $qpc -lt $previous)){throw 'Capture frame starts must be ordered and inside the capture counters.'}
        if($null -ne $previous){$gaps.Add(($qpc-$previous)*1000.0/$frequency)}
        $previous=$qpc
    }
    $captureSummary=[ordered]@{
        start_qpc=$capture.start_qpc;end_qpc=$capture.end_qpc;qpc_frequency=$capture.qpc_frequency
        utc_anchor_before=$windowStart.ToString('o');utc_anchor_after=$anchorAfter.ToString('o')
        utc_anchor_uncertainty_seconds=($anchorAfter-$windowStart).TotalSeconds
        earliest_end_utc=$earliestEnd.ToString('o');latest_end_utc=$windowEnd.ToString('o')
        duration_qpc_seconds=[double]$duration;captured_images=$frames.Count
        target_capture_hz=Number $capture.target_fps;reported_capture_hz=Number $capture.achieved_fps
        images_per_capture_second=if($frames.Count){$frames.Count/[double]$duration}else{$null}
        skipped_capture_slots=$capture.skipped_slots;start_gap_ms=Statistics $gaps.ToArray() $gaps.Count
        image_files_verified=$false
    }
}
if($windowStart -and $windowEnd -le $windowStart){throw 'EndUtc must be later than StartUtc.'}
if($ResultPath){
    $resultFile=InputFile $ResultPath 'trial-result'
    $result=Get-Content -LiteralPath $resultFile -Raw | ConvertFrom-Json
    $identity=[ordered]@{pid=$result.gamePid;birth_utc=$result.gameBirthUtc;exe_sha256=$result.exeSha256;observer_sha256=$result.observerDllSha256;attribution='Copied from supplied trial result; process and binary identity not independently verified.'}
}
$fieldMap=[ordered]@{fps='fps';frame_ms='ms';preparing_ms='cpu_ms';copies_ms='copy_ms';copies_mb='copy_mb';textures_ms='texture_ms';textures_mb='texture_mb';gpu_timestamp_ms='gpu_ms';copyback_ms='back_ms';copyback_mb='back_mb';draws='draws';dropped='dropped';pipelines_pending='pipelines_pending';indirect='indirect';left_out='left_out'}
$samples=New-Object 'Collections.Generic.List[object]'
$issues=New-Object 'Collections.Generic.List[object]'
$row=0;$frameLikeRows=0;$outside=0;$badTimestamp=0
foreach($raw in [IO.File]::ReadLines($log)){
    $row++
    $line=$raw -replace '\x1B\[[0-?]*[ -/]*[@-~]',''
    if($line -notmatch '^(?<utc>\S+)\s+INFO\s+(?:\d+\s+)?victory_gpu::host:\s+(?<body>.*)$'){continue}
    $stampText=$Matches.utc;$body=$Matches.body
    $format=if($body -match '^frame(?:\s|$)'){'key-value'}elseif($body -match '^\S+ fps, \S+ ms/frame(?:\s|$)'){'prose'}else{$null}
    if(-not $format){continue}
    $frameLikeRows++
    try{$stamp=Utc $stampText}catch{$badTimestamp++;$issues.Add([pscustomobject]@{row=$row;raw=$raw;issue='Frame-like row has an invalid or offset-free timestamp.'});continue}
    if($windowStart -and ($stamp -lt $windowStart -or $stamp -gt $windowEnd)){$outside++;continue}
    $values=@{}
    if($format -eq 'key-value'){
        foreach($token in [regex]::Matches($body,'(?:^|\s)([a-z_]+)=([^\s]+)')){
            $key=$token.Groups[1].Value
            if($values.ContainsKey($key)){$issues.Add([pscustomobject]@{row=$row;raw=$raw;issue="Duplicate field: $key"});$values[$key]=$null}else{$values[$key]=$token.Groups[2].Value}
        }
    }else{
        $null=$body -match '^(?<fps>\S+) fps, (?<ms>\S+) ms/frame'
        $values.fps=$Matches.fps;$values.ms=$Matches.ms
        if($body -match '\((\S+) preparing: copies (\S+) ms (\S+) MB, textures (\S+) ms (\S+) MB; (\S+) on the GPU; (\S+) copying back (\S+) MB'){
            $keys=@('cpu_ms','copy_ms','copy_mb','texture_ms','texture_mb','gpu_ms','back_ms','back_mb')
            for($i=0;$i -lt $keys.Count;$i++){$values[$keys[$i]]=$Matches[$i+1]}
        }
        foreach($pair in @(@('draws','([0-9.]+) draws/frame'),@('dropped','dropped ([0-9.]+) without a host pipeline'),@('pipelines_pending','\(([0-9.]+) being made\)'),@('indirect','and ([0-9.]+) indirect'),@('left_out','\(([0-9.]+) of all these left out'))){
            if($body -match $pair[1]){$values[$pair[0]]=$Matches[1]}
        }
    }
    $membership=if($CapturePath){
        if($null -ne $guaranteedStart -and $stamp -ge $guaranteedStart -and $stamp -le $guaranteedEnd){'timestamp-inside-all-possible-capture-windows'}else{'timestamp-possible-overlap-only'}
    }elseif($windowStart){'timestamp-inside-explicit-window'}else{'no-window-supplied'}
    $sample=[ordered]@{row=$row;utc=$stamp.ToString('o');format=$format;raw=$raw;timestamp_membership=$membership;missing_fields=@();invalid_fields=@()}
    foreach($name in $fieldMap.Keys){
        $key=$fieldMap[$name];$value=$null
        if(-not $values.ContainsKey($key)){$sample.missing_fields+= $name}else{
            $value=Number $values[$key]
            if($null -eq $value){$sample.invalid_fields+= $name}
        }
        $sample[$name]=$value
    }
    $samples.Add([pscustomobject]$sample)
}
$stats=[ordered]@{}
foreach($name in $fieldMap.Keys){$stats[$name]=Statistics @($samples | ForEach-Object {$_.$name}) $samples.Count}
foreach($file in $files){
    if((Get-FileHash -LiteralPath $file.path -Algorithm SHA256).Hash -ne $file.sha256){throw "Input changed during analysis: $($file.role)"}
}
$coverage=[ordered]@{
    log_lines=$row;frame_like_rows=$frameLikeRows;selected_frame_summary_rows=$samples.Count
    frame_rows_outside_window=$outside;frame_rows_invalid_timestamp=$badTimestamp
    start_utc=if($windowStart){$windowStart.ToString('o')}else{$null}
    end_utc=if($windowEnd){$windowEnd.ToString('o')}else{$null}
    selection_policy=$selectionPolicy
    guaranteed_timestamp_start_utc=if($null -ne $guaranteedStart){$guaranteedStart.ToString('o')}else{$null}
    guaranteed_timestamp_end_utc=if($null -ne $guaranteedEnd){$guaranteedEnd.ToString('o')}else{$null}
    timestamp_inside_all_capture_windows_rows=@($samples | Where-Object {$_.timestamp_membership -eq 'timestamp-inside-all-possible-capture-windows'}).Count
    timestamp_possible_overlap_only_rows=@($samples | Where-Object {$_.timestamp_membership -eq 'timestamp-possible-overlap-only'}).Count
    first_summary_utc=if($samples.Count){$samples[0].utc}else{$null}
    last_summary_utc=if($samples.Count){$samples[$samples.Count-1].utc}else{$null}
    rows_with_missing_fields=@($samples | Where-Object {$_.missing_fields.Count}).Count
    rows_with_invalid_fields=@($samples | Where-Object {$_.invalid_fields.Count}).Count
}
$summary=[ordered]@{
    schema=1;scope='offline periodic trial summaries';inputs=$files.ToArray();identity=$identity
    coverage=$coverage;capture=$captureSummary;frame_summary_samples=$samples.ToArray()
    frame_summary_statistics=$stats;parse_issues=$issues.ToArray()
    limitations=@(
        'Statistics are unweighted summaries of available periodic log rows, not per-frame samples or whole-window FPS. Missing/invalid fields remain null and have separate sample counts.'
        'Capture selection uses the possible UTC envelope from both start-QPC anchors. Per-row timestamp membership distinguishes the intersection from possible-only overlap; summary statistics use all selected rows, not a precise capture interval.'
        'Even an inside-all-windows timestamp does not establish that its periodic averaging interval lies inside capture bounds. UTC bracket mapping assumes no wall-clock jump or drift across capture. No FPS is computed from reciprocal frame milliseconds.'
        'Capture Hz and image-start gaps describe the capture process, not game Present timing. Image files/hashes and scene matching are not checked.'
        'Nested CPU phases are not additive. GPU timestamps are reported diagnostics, not calibrated wall time or wait attribution.'
        'Cache warmth, comparable settings/scene, causality, per-fix effects and performance improvement are not established. No percentiles are computed.'
        'Optional identity is owner-supplied metadata. Inputs were hashed and rechecked for changes; no process or GPU was observed.'
    )
}
$destination=[IO.Path]::GetFullPath($OutputPath)
$parent=Split-Path -Parent $destination
if(-not [IO.Directory]::Exists($parent)){throw 'Output parent directory must already exist.'}
$bytes=(New-Object Text.UTF8Encoding $false).GetBytes(($summary | ConvertTo-Json -Depth 12)+[Environment]::NewLine)
# CreateNew refuses existing aliases as well as ordinary files, without touching their contents.
$stream=[IO.File]::Open($destination,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
try{$stream.Write($bytes,0,$bytes.Length);$stream.Flush()}finally{$stream.Dispose()}
[pscustomobject]@{output_path=$destination;frame_summary_rows=$samples.Count;logged_fps_sample_mean=$stats.fps.mean;capture_hz=if($captureSummary){$captureSummary.images_per_capture_second}else{$null}}
