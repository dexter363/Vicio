#Requires -Version 5.1
[CmdletBinding()]
param(
    [string]$HelperPath,
    [string]$OutputRoot
)
$ErrorActionPreference='Stop'
if(-not $HelperPath){$HelperPath=Join-Path $PSScriptRoot '..\analysis\summarize-trial.ps1'}
if(-not $OutputRoot){$OutputRoot=Join-Path $PSScriptRoot '..\..\target\tool-consolidation\summary-proof'}
$root=Join-Path ([IO.Path]::GetFullPath($OutputRoot)) ('tests-'+[guid]::NewGuid().ToString('N'))
$null=New-Item -ItemType Directory -Path $root -Force
$checks=0
function Check([bool]$Value,[string]$Name){if(-not $Value){throw "FAILED: $Name"};$script:checks++}
function Text([string]$Path,[string]$Value){[IO.File]::WriteAllText($Path,$Value,(New-Object Text.UTF8Encoding $false))}
function Summary([string]$Name,[string]$Log,[hashtable]$Options=@{}){
    $logFile=Join-Path $root ($Name+'.log');$out=Join-Path $root ($Name+'.json');Text $logFile $Log
    $null=& $HelperPath -LogPath $logFile -OutputPath $out @Options
    Get-Content -LiteralPath $out -Raw | ConvertFrom-Json
}
function Reject([scriptblock]$Action,[string]$Name){$caught=$false;try{& $Action | Out-Null}catch{$caught=$true};Check $caught $Name}
$old='2026-11-28T05:00:00.125Z INFO victory_gpu::host: 20.0 fps, 45.0 ms/frame (10.0 preparing: copies 2.0 ms 3.0 MB, textures 4.0 ms 5.0 MB; 6.0 on the GPU; 7.0 copying back 8.0 MB), 9 draws/frame, dropped 10 without a host pipeline (11 being made) and 12 indirect (13 of all these left out on purpose)'
$new='2026-11-28T05:00:05Z INFO 42 victory_gpu::host: frame fps=40 ms=35 cpu_ms=20 copy_ms=4 copy_mb=6 texture_ms=8 texture_mb=10 gpu_ms=12 back_ms=14 back_mb=16 draws=18 dropped=20 pipelines_pending=22 indirect=24 left_out=26'
$r=Summary 'mixed' ($old+"`r`n"+$new)
Check ($r.frame_summary_statistics.fps.mean -eq 30) 'actual logged FPS mean is not reciprocal frame time'
Check ($r.frame_summary_statistics.frame_ms.mean -eq 40) 'old and new milliseconds parsed'
Check ($r.frame_summary_statistics.copies_ms.mean -eq 3 -and $r.frame_summary_statistics.copyback_mb.mean -eq 12) 'quantitative old/new fields'
Check ($r.frame_summary_samples[0].raw -eq $old -and $r.frame_summary_samples[1].row -eq 2) 'raw source rows retained'
Check ($r.frame_summary_samples[0].utc -eq '2026-11-28T05:00:00.1250000+00:00') 'fractional UTC retained'
Check ($r.frame_summary_samples[0].left_out -eq 13) 'retained dropped/draw fields'
Check ($null -eq $r.capture -and $null -eq $r.identity) 'optional metadata is absent rather than fabricated'
Check ($null -eq $r.frame_summary_statistics.fps.p95) 'no invented percentile'
$partial=Summary 'partial' '2026-11-28T05:00:00Z INFO 1 victory_gpu::host: frame ms=25 fps=NaN copy_ms=-1'
Check ($null -eq $partial.frame_summary_statistics.fps.mean -and $partial.frame_summary_statistics.fps.count -eq 0) 'invalid FPS stays absent'
Check ($partial.frame_summary_statistics.frame_ms.count -eq 1 -and $partial.coverage.rows_with_missing_fields -eq 1) 'partial fields retain independent sample counts'
Check ($partial.coverage.rows_with_invalid_fields -eq 1 -and $null -eq $partial.frame_summary_samples[0].copies_ms) 'negative and nonfinite fields rejected'
$missing=Summary 'missing-fps' '2026-11-28T05:00:00Z INFO victory_gpu::host: frame ms=25'
Check ($missing.frame_summary_statistics.fps.missing_rows -eq 1 -and $null -eq $missing.frame_summary_statistics.fps.mean) 'absent FPS does not derive FPS from milliseconds'
$short=Summary 'partial-prose' '2026-11-28T05:00:00Z INFO victory_gpu::host: 20 fps, 50 ms/frame'
Check ($short.frame_summary_statistics.fps.mean -eq 20 -and $null -eq $short.frame_summary_statistics.preparing_ms.mean) 'partial prose retains available fields only'
$duplicate=Summary 'duplicate' '2026-11-28T05:00:00Z INFO 1 victory_gpu::host: frame fps=10 fps=20 ms=50'
Check ($null -eq $duplicate.frame_summary_statistics.fps.mean -and $duplicate.parse_issues.Count -eq 1) 'duplicate field is ambiguous, not last-wins'
$empty=Summary 'empty' ''
Check ($empty.coverage.log_lines -eq 0 -and $empty.coverage.selected_frame_summary_rows -eq 0 -and $null -eq $empty.frame_summary_statistics.fps.mean) 'empty log does not imply zero FPS'
$ignored=Summary 'unrelated' '2026-11-28T05:00:00Z INFO 1 stats: frame.detail fps=999 ms=1'
Check ($ignored.coverage.selected_frame_summary_rows -eq 0) 'only actual host frame event is summarized'
$badUtc=Summary 'bad-utc' 'not-a-time INFO victory_gpu::host: frame fps=10 ms=100'
Check ($badUtc.coverage.frame_rows_invalid_timestamp -eq 1 -and $badUtc.parse_issues[0].raw -match '^not-a-time') 'bad timestamp preserved as parse issue'
$bounds=@{StartUtc='2026-11-28T05:00:05Z';EndUtc='2026-11-28T05:00:06Z'}
$bounded=Summary 'bounds' ($old+"`n"+$new) $bounds
Check ($bounded.coverage.selected_frame_summary_rows -eq 1 -and $bounded.coverage.frame_rows_outside_window -eq 1 -and $bounded.frame_summary_statistics.fps.mean -eq 40) 'explicit window inclusive lower bound'
$offset=Summary 'offset' '2026-11-28T06:00:05+01:00 INFO victory_gpu::host: frame fps=40 ms=25' $bounds
Check ($offset.coverage.selected_frame_summary_rows -eq 1) 'timestamp offsets converted to UTC'
$ansi=Summary 'ansi' (([char]27)+'[32m'+$new+([char]27)+'[0m')
Check ($ansi.frame_summary_statistics.fps.mean -eq 40 -and $ansi.frame_summary_samples[0].raw.Contains([string][char]27)) 'ANSI cleaned for parsing but raw row preserved'
$culture=[Threading.Thread]::CurrentThread.CurrentCulture
try{
    [Threading.Thread]::CurrentThread.CurrentCulture=[Globalization.CultureInfo]::GetCultureInfo('fr-FR')
    $localized=Summary 'culture' '2026-11-28T05:00:00Z INFO victory_gpu::host: frame fps=12.5 ms=80.0'
    Check ($localized.frame_summary_statistics.fps.mean -eq 12.5) 'numeric parsing is culture independent'
}finally{[Threading.Thread]::CurrentThread.CurrentCulture=$culture}
$capture=Join-Path $root 'capture-source.json'
Text $capture '{"qpc_frequency":1000,"start_qpc":1000,"end_qpc":2000,"utc_before_start_qpc":"2026-11-28T05:00:05Z","utc_after_start_qpc":"2026-11-28T05:00:05Z","target_fps":30,"achieved_fps":2,"frames":[{"capture_start_qpc":1000},{"capture_start_qpc":1500}]}'
$captured=Summary 'capture' $new @{CapturePath=$capture}
Check ($captured.capture.images_per_capture_second -eq 2 -and $captured.frame_summary_statistics.fps.mean -eq 40) 'capture Hz distinct from game FPS'
Check ($captured.capture.start_gap_ms.mean -eq 500 -and -not $captured.capture.image_files_verified) 'capture gaps are capture-only and image verification not claimed'
Check ($captured.capture.utc_anchor_uncertainty_seconds -eq 0 -and $captured.coverage.timestamp_inside_all_capture_windows_rows -eq 1) 'zero UTC bracket retains original row selection'
Text $capture '{"qpc_frequency":1000,"start_qpc":1000,"end_qpc":2000,"utc_before_start_qpc":"2026-11-28T05:00:05Z","utc_after_start_qpc":"2026-11-28T05:00:06Z","frames":[]}'
$bracketLog=@(
    '2026-11-28T05:00:04.9Z INFO victory_gpu::host: frame fps=100 ms=10'
    '2026-11-28T05:00:05.25Z INFO victory_gpu::host: frame fps=10 ms=100'
    '2026-11-28T05:00:06Z INFO victory_gpu::host: frame fps=20 ms=50'
    '2026-11-28T05:00:06.25Z INFO victory_gpu::host: frame fps=30 ms=33'
    '2026-11-28T05:00:07.1Z INFO victory_gpu::host: frame fps=200 ms=5'
) -join "`n"
$uncertain=Summary 'uncertain-bracket' $bracketLog @{CapturePath=$capture}
Check ($uncertain.coverage.selected_frame_summary_rows -eq 3 -and $uncertain.coverage.frame_rows_outside_window -eq 2) 'one-second bracket plus one-second capture selects possible envelope'
Check ($uncertain.capture.utc_anchor_uncertainty_seconds -eq 1 -and $uncertain.capture.latest_end_utc -eq '2026-11-28T05:00:07.0000000+00:00') 'UTC bracket uncertainty and latest end reported'
Check ($uncertain.coverage.timestamp_inside_all_capture_windows_rows -eq 1 -and $uncertain.coverage.timestamp_possible_overlap_only_rows -eq 2) 'intersection timestamp distinguished from possible-only overlap'
Check ($uncertain.frame_summary_samples[0].timestamp_membership -eq 'timestamp-possible-overlap-only' -and $uncertain.frame_summary_samples[1].timestamp_membership -eq 'timestamp-inside-all-possible-capture-windows') 'each selected row labels time membership'
Check ($uncertain.frame_summary_statistics.fps.mean -eq 20 -and $uncertain.coverage.selection_policy -eq 'possible-capture-envelope-inclusive') 'sparse statistics explicitly use possible-envelope rows'
Text $capture '{"qpc_frequency":1000,"start_qpc":1000,"end_qpc":2000,"utc_before_start_qpc":"2026-11-28T05:00:05Z","utc_after_start_qpc":"2026-11-28T05:00:07Z","frames":[]}'
$disjoint=Summary 'no-guaranteed-window' $bracketLog @{CapturePath=$capture}
Check ($null -eq $disjoint.coverage.guaranteed_timestamp_start_utc -and $disjoint.coverage.timestamp_inside_all_capture_windows_rows -eq 0) 'bracket longer than capture has no guaranteed timestamp intersection'
Text $capture '{"qpc_frequency":1000,"start_qpc":1000,"end_qpc":2000,"utc_before_start_qpc":"2026-11-28T05:00:05Z","frames":[]}'
Reject {Summary 'missing-anchor' $new @{CapturePath=$capture}} 'missing second UTC anchor rejected'
Text $capture '{"qpc_frequency":1000,"start_qpc":1000,"end_qpc":2000,"utc_before_start_qpc":"2026-11-28T05:00:06Z","utc_after_start_qpc":"2026-11-28T05:00:05Z","frames":[]}'
Reject {Summary 'reversed-anchor' $new @{CapturePath=$capture}} 'reversed UTC bracket rejected'
$result=Join-Path $root 'result.json';Text $result '{"gamePid":123,"exeSha256":"abc"}'
$identified=Summary 'identity' $new @{ResultPath=$result}
Check ($identified.identity.pid -eq 123 -and $identified.identity.exe_sha256 -eq 'abc' -and $identified.inputs.Count -eq 2) 'identity supplied explicitly with input provenance'
Reject {Summary 'half-window' $new @{StartUtc='2026-11-28T05:00:00Z'}} 'half window rejected'
Reject {Summary 'backward' $new @{StartUtc='2026-11-28T05:00:06Z';EndUtc='2026-11-28T05:00:05Z'}} 'backward window rejected'
Reject {Summary 'ambiguous-bounds' $new @{CapturePath=$capture;StartUtc='2026-11-28T05:00:00Z';EndUtc='2026-11-28T05:00:01Z'}} 'capture and manual bounds conflict rejected'
Text $capture '{"qpc_frequency":0,"start_qpc":1,"end_qpc":2}'
Reject {Summary 'bad-capture' $new @{CapturePath=$capture}} 'zero QPC frequency rejected'
Text $capture '{"qpc_frequency":1000,"start_qpc":1000,"end_qpc":2000,"utc_before_start_qpc":"2026-11-28T05:00:05Z","utc_after_start_qpc":"2026-11-28T05:00:05Z","frames":[{"capture_start_qpc":1500},{"capture_start_qpc":1200}]}'
Reject {Summary 'unordered-capture' $new @{CapturePath=$capture}} 'unordered capture frames rejected'
Reject {Summary 'offset-free' $new @{StartUtc='2026-11-28T05:00:00';EndUtc='2026-11-28T05:00:10'}} 'explicit window cannot assume local timezone'
$log=Join-Path $root 'protect.log';Text $log $new
Reject {& $HelperPath -LogPath $log -OutputPath $log} 'input cannot be overwritten'
Check ([IO.File]::ReadAllText($log) -eq $new) 'input file preserved'
$existing=Join-Path $root 'existing-output.json';Text $existing 'preserve-existing-output'
Reject {& $HelperPath -LogPath $log -OutputPath $existing} 'existing output is never overwritten'
Check ([IO.File]::ReadAllText($existing) -eq 'preserve-existing-output') 'failed exclusive create preserves existing output'
$links=New-Object 'Collections.Generic.List[object]'
foreach($kind in @('HardLink','SymbolicLink')){
    $alias=Join-Path $root ($kind+'.json');$created=$false
    try{$null=New-Item -ItemType $kind -Path $alias -Target $log -ErrorAction Stop;$created=$true}catch{
        $code=$_.Exception.HResult -band 65535
        if($_.Exception -is [ComponentModel.Win32Exception]){$code=$_.Exception.NativeErrorCode}
        if($code -notin @(5,1314)){throw}
        $links.Add([pscustomobject]@{kind=$kind;created=$false;reason=$_.Exception.GetType().FullName;error_code=$code})
    }
    if($created){
        $before=(Get-FileHash -LiteralPath $log -Algorithm SHA256).Hash
        Reject {& $HelperPath -LogPath $log -OutputPath $alias} ('existing '+$kind+' alias rejected')
        Check ((Get-FileHash -LiteralPath $log -Algorithm SHA256).Hash -eq $before -and [IO.File]::ReadAllText($alias) -eq $new) ($kind+' rejection preserves input bytes')
        $links.Add([pscustomobject]@{kind=$kind;created=$true;source_preserved=$true})
    }
}
$directory=Join-Path $root 'directory-output';$null=New-Item -ItemType Directory -Path $directory
Reject {& $HelperPath -LogPath $log -OutputPath $directory} 'failed output creation cannot write into a directory'
Check ([IO.File]::ReadAllText($log) -eq $new) 'input survives failed output creation'
$receipt=[ordered]@{checks=$checks;output_directory=$root;powershell=$PSVersionTable.PSVersion.ToString();real_alias_tests=$links.ToArray()}
Text (Join-Path $root 'checks.json') ($receipt | ConvertTo-Json)
$receipt | ConvertTo-Json -Compress
