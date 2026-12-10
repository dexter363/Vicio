#Requires -Version 7.2
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$CacheSource,
    [Parameter(Mandatory)][string]$Baseline,
    [Parameter(Mandatory)][string]$Candidate,
    [string]$Out,
    [ValidateRange(1,120)][int]$Count = 120,
    [ValidateSet(3,4)][int]$Jobs = 3,
    [ValidateRange(1,90)][int]$TimeoutSeconds = 90
)
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$CacheSource = (Resolve-Path -LiteralPath $CacheSource).Path
$Baseline = (Resolve-Path -LiteralPath $Baseline).Path
$Candidate = (Resolve-Path -LiteralPath $Candidate).Path
if (-not $Out) { $Out = Join-Path $root ('target\launcher\cache-repair\native\' + [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffZ')) }
$Out = [IO.Path]::GetFullPath($Out)
if (Test-Path -LiteralPath $Out) { throw 'The evidence directory must be new.' }
$null = New-Item -ItemType Directory -Path $Out
$encoding = [Text.UTF8Encoding]::new($false)
$tempBase = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$temp = Join-Path $tempBase ('VictoryCacheRuntime-' + [Guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $temp
$results = [Collections.Generic.List[object]]::new()
function Write-Json([string]$Path, $Value) { [IO.File]::WriteAllText($Path, (ConvertTo-Json -InputObject $Value -Depth 12), $encoding) }
function Check([bool]$Condition, [string]$Message) { if (-not $Condition) { throw $Message } }

# Compile the maintained suspended-start and job implementation unchanged.
$native = @"
#nullable enable
global using System;
global using System.IO;
global using System.Linq;
global using System.Collections.Generic;
global using System.Threading;
global using System.Threading.Tasks;
global using System.Diagnostics;
global using System.Text;
"@
foreach ($name in 'PrecacheJob.cs','PseudoConsoleProcess.cs') {
    $source = [IO.File]::ReadAllText((Join-Path $root ('launcher\' + $name)))
    $native += "`nnamespace Victory.Launcher {`n" + $source.Replace('namespace Victory.Launcher;', '') + "`n}`n"
}
$native += @"
namespace Victory.Launcher {
    // Job.StopAsync already waits for zero active processes. This adapter checks
    // that guarantee instead of introducing another process-kill implementation.
    internal static class OwnedProcess {
        internal static Task StopTreeAsync(Process process) {
            if (!process.HasExited) throw new InvalidOperationException("Job left its parent alive.");
            return Task.CompletedTask;
        }
    }
}
public sealed class CacheRuntimeBridge : IDisposable {
    readonly Victory.Launcher.PseudoConsoleProcess child = new();
    readonly object sync = new();
    readonly StringBuilder output = new(), error = new();
    readonly Task stdout, stderr;
    readonly string executable;
    public CacheRuntimeBridge(ProcessStartInfo start) {
        executable = start.FileName;
        child.Start(start, attachConsole: false, ownTree: true);
        child.Input.Dispose();
        stdout = Pump(child.Output, output); stderr = Pump(child.Error, error);
    }
    Task Pump(StreamReader reader, StringBuilder text) => Task.Run(async () => {
        var chars = new char[4096]; int count;
        while ((count = await reader.ReadAsync(chars)) != 0) { lock (sync) text.Append(chars, 0, count); }
    });
    public bool Exited => child.Process.HasExited;
    public int ExitCode => child.Process.ExitCode;
    public string Output { get { lock (sync) return output.ToString(); } }
    public string Error { get { lock (sync) return error.ToString(); } }
    public int[] OwnedIds() {
        var ids = new List<int>();
        foreach (var process in Process.GetProcessesByName(Path.GetFileNameWithoutExtension(executable))) {
            using (process) {
                try { if (string.Equals(process.MainModule?.FileName, executable, StringComparison.OrdinalIgnoreCase)) ids.Add(process.Id); }
                catch (System.ComponentModel.Win32Exception) { } catch (InvalidOperationException) { }
            }
        }
        return ids.ToArray();
    }
    public void Stop() { var stop = Task.Run(() => child.StopTreeAsync()); if (!stop.Wait(10000)) throw new TimeoutException("Job cleanup did not return."); stop.GetAwaiter().GetResult(); var pumps = Task.WhenAll(stdout, stderr); if (!pumps.Wait(10000)) throw new TimeoutException("Redirected output did not close."); pumps.GetAwaiter().GetResult(); }
    public void Dispose() { try { Stop(); } finally { child.Dispose(); } }
}
public static class CacheRuntimeRecords {
    public static string[] ComputeKeys(string path, int count) {
        var keys = new List<string>();
        using var file = File.OpenRead(path); using var input = new BinaryReader(file);
        while (file.Position + 4 <= file.Length && keys.Count < count) {
            uint length = input.ReadUInt32();
            if (length > file.Length - file.Position) throw new InvalidDataException("Truncated pipeline book.");
            var entry = input.ReadBytes(checked((int)length));
            if (entry.Length >= 51 && entry[16] == 1 && entry[17] == 5 && entry[50] == 0)
                keys.Add(Convert.ToHexString(entry.AsSpan(0,16)).ToLowerInvariant());
        }
        if (keys.Count != count) throw new InvalidDataException("Not enough compute pipelines.");
        return keys.ToArray();
    }
    static void Skip(BinaryReader input, ulong count) {
        if (count > (ulong)(input.BaseStream.Length - input.BaseStream.Position)) throw new InvalidDataException("Truncated cache entry.");
        input.BaseStream.Seek(checked((long)count), SeekOrigin.Current);
    }
    public static bool Valid(string path) {
        try {
            using var stream = File.OpenRead(path); using var input = new BinaryReader(stream);
            var magic = Encoding.ASCII.GetString(input.ReadBytes(4));
            if (magic == "VSF1") {
                int kind = input.ReadByte(); uint length = input.ReadUInt32();
                if ((kind != 1 && kind != 2) || length == 0 || length > 65536) return false;
                new UTF8Encoding(false, true).GetString(input.ReadBytes(checked((int)length)));
                return stream.Position == stream.Length && stream.Length == length + 9;
            }
            if (magic != "VSH1" || input.ReadUInt32() >= 8) return false;
            Skip(input, input.ReadUInt32());
            Skip(input, (ulong)input.ReadUInt32() * 16); Skip(input, (ulong)input.ReadUInt32() * 16);
            Skip(input, (ulong)input.ReadUInt32() * 40);
            for (int i = 0; i < 3; i++) Skip(input, input.ReadUInt32());
            Skip(input, (ulong)input.ReadUInt32() * 20);
            return stream.Position == stream.Length;
        } catch (IOException) { return false; } catch (DecoderFallbackException) { return false; }
    }
}
"@
Add-Type -TypeDefinition $native

function New-Seed([string]$Name, [string]$Seed) {
    $directory = Join-Path $temp $Name
    $null = New-Item -ItemType Directory -Path (Join-Path $directory 'cache\pipelines')
    foreach ($file in 'known-shaders.bin','known-pipelines.bin','early-pipelines.txt') {
        [IO.File]::Copy((Join-Path $Seed $file), (Join-Path $directory ('cache\pipelines\' + $file)))
    }
    return $directory
}
function Receipt-State([string]$Directory) {
    $path = Join-Path $Directory 'cache\pipelines\warm-done.txt'
    $text = ''
    if (Test-Path -LiteralPath $path) {
        $stream = [IO.File]::Open($path,[IO.FileMode]::Open,[IO.FileAccess]::Read,([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
        $reader = [IO.StreamReader]::new($stream)
        try { $text = $reader.ReadToEnd() } finally { $reader.Dispose() }
    }
    $lines = @([regex]::Matches($text,'(?m)^[0-9a-f]{16} [0-9a-f]{32}\r?$') | ForEach-Object { $_.Value.TrimEnd("`r") })
    [pscustomobject]@{ count = @($lines | Sort-Object -Unique).Count; line_count = $lines.Count; complete_tail = ($text.Length -eq 0 -or $text.EndsWith("`n")) }
}
function Shader-State([string]$Directory) {
    $files = @(Get-ChildItem -LiteralPath (Join-Path $Directory 'cache\shaders') -File -Recurse -ErrorAction SilentlyContinue)
    $published = @($files | Where-Object Name -notlike '.tmp-*')
    [pscustomobject]@{ published = $published.Count; invalid = @($published | Where-Object { -not [CacheRuntimeRecords]::Valid($_.FullName) }).Count; orphan_temporary = @($files | Where-Object Name -like '.tmp-*').Count }
}
function Run-Warm([string]$Label, [string]$Executable, [string]$Directory, [switch]$Again, [switch]$Cancel) {
    [IO.File]::Copy($Executable, $script:stable, $true)
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $script:stable; $start.WorkingDirectory = Split-Path -Parent $script:stable
    $start.UseShellExecute = $false; $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true; $start.RedirectStandardOutput = $true; $start.RedirectStandardError = $true
    foreach ($key in @($start.Environment.Keys)) { if ($key -like 'VICTORY_*' -or $key -like 'VICIO_*') { $null = $start.Environment.Remove($key) } }
    $start.Environment['VICTORY_HOME'] = $Directory
    $start.Environment['VICTORY_CACHE_DIR'] = Join-Path $Directory 'cache'
    $start.Environment['VICTORY_DATA_DIR'] = Join-Path $Directory 'data'
    $start.Environment['VICTORY_PIPELINE_BOOK_CONTENT'] = '0'; $start.Environment['VICTORY_PIPELINE_BOOK'] = '0'
    foreach ($word in @('warm','--jobs',"$Jobs",'--limit',"$Count",'--used')) { $start.ArgumentList.Add($word) }
    if ($Again) { $start.ArgumentList.Add('--again') }
    $before = Receipt-State $Directory; $clock = [Diagnostics.Stopwatch]::StartNew()
    $run = $null; $owned = @(); $cancelled = $false; $timedOut = $false
    try {
        $run = [CacheRuntimeBridge]::new($start)
        while (-not $run.Exited) {
            if ($clock.Elapsed.TotalSeconds -ge $TimeoutSeconds) { $timedOut = $true; break }
            if ($Cancel) {
                $owned = @($run.OwnedIds()); $receipts = Receipt-State $Directory
                if ($owned.Count -gt 1 -and ($receipts.count -gt 0 -or $clock.Elapsed.TotalSeconds -ge 2)) { $cancelled = $true; break }
            }
            Start-Sleep -Milliseconds 20
        }
        if ($owned.Count -eq 0) { $owned = @($run.OwnedIds()) }
        $run.Stop(); $clock.Stop(); $output = $run.Output; $errors = $run.Error
        [IO.File]::WriteAllText((Join-Path $Out ($Label + '.stdout.log')), $output, $encoding)
        [IO.File]::WriteAllText((Join-Path $Out ($Label + '.stderr.log')), $errors, $encoding)
        $plan = [regex]::Match($output, '(?m)^(\d+) pipelines known, (\d+) made before \([^)]*\), (\d+) bad; (\d+) to make, (\d+) processes\r?$')
        $summary = [regex]::Match($output, '(?m)^(\d+) attempted in [0-9]+ s \((\d+) made, (\d+) have no host pipeline, (\d+) ended their process\)')
        $old = [regex]::Match($output, '(?m)^(\d+) made in [0-9]+ s \((\d+) have no host pipeline, (\d+) ended their process\)')
        $attempted = $null; $made = $null; $refused = $null; $crashed = $null
        if ($summary.Success) { $attempted = [int]$summary.Groups[1].Value; $made = [int]$summary.Groups[2].Value; $refused = [int]$summary.Groups[3].Value; $crashed = [int]$summary.Groups[4].Value }
        elseif ($old.Success) { $refused = [int]$old.Groups[2].Value; $crashed = [int]$old.Groups[3].Value; $attempted = [int]$old.Groups[1].Value + $crashed; $made = [int]$old.Groups[1].Value - $refused }
        $after = Receipt-State $Directory; $shaders = Shader-State $Directory; $remaining = @($run.OwnedIds())
        $record = [pscustomobject]@{
            label = $Label; executable_sha256 = (Get-FileHash -LiteralPath $Executable).Hash
            wall_seconds = [Math]::Round($clock.Elapsed.TotalSeconds,3); exit_code = $run.ExitCode; cancelled = $cancelled; timed_out = $timedOut
            owned_ids_before_stop = $owned; owned_processes_after_stop = $remaining.Count
            planned = $(if ($plan.Success) { [int]$plan.Groups[4].Value } else { $null }); made_before = $(if ($plan.Success) { [int]$plan.Groups[2].Value } else { $null })
            attempted = $attempted; true_made = $made; refused = $refused; crashed = $crashed; receipts_before = $before; receipts_after = $after; shaders = $shaders
            escape_characters = @([regex]::Matches($output + $errors,[string][char]27)).Count
            books_unchanged = @('known-shaders.bin','known-pipelines.bin' | Where-Object { (Get-FileHash -LiteralPath (Join-Path $Directory ('cache\pipelines\' + $_))).Hash -ne $script:bookHashes[$_] }).Count -eq 0
        }
        $results.Add($record); Write-Json (Join-Path $Out ($Label + '.json')) $record
        Check (-not $timedOut) "$Label exceeded its time budget."
        Check ($remaining.Count -eq 0) "$Label left native processes running."
        Check ($shaders.invalid -eq 0) "$Label published an incomplete entry."
        Check $record.books_unchanged "$Label changed its seeded books."
        if (-not $Cancel) { Check ($run.ExitCode -eq 0) "$Label failed with exit $($run.ExitCode)." }
        return $record
    } finally { if ($null -ne $run) { $run.Dispose() } }
}
$failure = $null
try {
    $seed = Join-Path $temp 'seed'; $null = New-Item -ItemType Directory -Path $seed
    $bookHashes = @{}; $sourceBooks = @()
    foreach ($file in 'known-shaders.bin','known-pipelines.bin') {
        $path = Join-Path $CacheSource $file; $hash = (Get-FileHash -LiteralPath $path).Hash
        [IO.File]::Copy($path,(Join-Path $seed $file))
        Check ((Get-FileHash -LiteralPath (Join-Path $seed $file)).Hash -eq $hash) 'Source changed during read-only snapshot.'
        $bookHashes[$file] = $hash; $sourceBooks += [pscustomobject]@{ name = $file; bytes = (Get-Item -LiteralPath $path).Length; sha256 = $hash }
    }
    $keys = [CacheRuntimeRecords]::ComputeKeys((Join-Path $seed 'known-pipelines.bin'),$Count)
    [IO.File]::WriteAllText((Join-Path $seed 'early-pipelines.txt'),(($keys -join "`n") + "`n"),$encoding)
    $bin = Join-Path $temp 'bin'; $null = New-Item -ItemType Directory -Path $bin
    $stable = Join-Path $bin 'victory.exe'; [IO.File]::WriteAllText((Join-Path $bin 'victory.toml'),'', $encoding)
    Write-Json (Join-Path $Out 'manifest.json') ([ordered]@{
        schema = 1; created_utc = [DateTime]::UtcNow.ToString('o'); stable_executable_path = $stable
        baseline = $Baseline; baseline_sha256 = (Get-FileHash -LiteralPath $Baseline).Hash; candidate = $Candidate; candidate_sha256 = (Get-FileHash -LiteralPath $Candidate).Hash
        source_books = $sourceBooks; selected_compute_keys = @($keys); jobs = $Jobs; limit = $Count
        seed_mode = 'Full source books; bounded compute early list selected with --used.'
        timing_scope = 'Offline warm only; OS/driver caches shared and not reset. Not an FPS comparison.'
    })
    $beforeHome = New-Seed 'baseline' $seed; $candidateHome = New-Seed 'candidate' $seed; $cancelHome = New-Seed 'cancel' $seed
    $before = Run-Warm 'baseline-fresh' $Baseline $beforeHome -Again
    $after = Run-Warm 'candidate-fresh' $Candidate $candidateHome -Again
    Check ($after.receipts_after.count -eq $after.true_made) 'Candidate receipts include unsuccessful pipelines.'
    Check ($after.escape_characters -eq 0) 'Candidate redirected logs contain VT escapes.'
    $baselineBlobs = @(Get-ChildItem -LiteralPath (Join-Path $beforeHome 'cache\shaders') -File -Recurse | Get-FileHash | ForEach-Object Hash | Sort-Object)
    $candidateBlobs = @(Get-ChildItem -LiteralPath (Join-Path $candidateHome 'cache\shaders') -File -Recurse | Get-FileHash | ForEach-Object Hash | Sort-Object)
    Write-Json (Join-Path $Out 'shader-output-comparison.json') ([ordered]@{ baseline_count = $baselineBlobs.Count; candidate_count = $candidateBlobs.Count; multiset_equal = (@(Compare-Object $baselineBlobs $candidateBlobs).Count -eq 0) })
    $null = Run-Warm 'candidate-warm-again' $Candidate $candidateHome -Again
    $null = Run-Warm 'baseline-warm-driver-control' $Baseline $beforeHome -Again
    $resume = Run-Warm 'candidate-resume' $Candidate $candidateHome
    Check ($resume.made_before -eq $after.true_made) 'Resume did not reuse exactly actual success receipts.'
    Check ($resume.planned -eq ($Count - $after.true_made - $after.crashed)) 'Resume repeated a success or skipped a refusal.'
    Check ($resume.receipts_after.count -eq $after.receipts_after.count) 'Refused retries created success receipts.'
    $cancel = Run-Warm 'candidate-cancel' $Candidate $cancelHome -Again -Cancel
    Check $cancel.cancelled 'Run finished before a live native tree could be cancelled.'
    $restart = Run-Warm 'candidate-restart' $Candidate $cancelHome
    Check $restart.receipts_after.complete_tail 'Restart left an incomplete receipt tail.'
    Check ($restart.escape_characters -eq 0) 'Restart redirected logs contain VT escapes.'
    Check ($restart.receipts_after.count -eq $after.true_made) 'Cancel/restart did not converge to the same success set.'
    foreach ($file in 'known-shaders.bin','known-pipelines.bin') { Check ((Get-FileHash -LiteralPath (Join-Path $CacheSource $file)).Hash -eq $bookHashes[$file]) 'Live source changed; this runner never writes it.' }
} catch { $failure = $_.Exception.Message }
finally {
    Write-Json (Join-Path $Out 'results.json') ([ordered]@{ passed = ($null -eq $failure); failure = $failure; runs = @($results.ToArray()); temporary_root = $temp; cleanup = 'pending' })
    $resolved = [IO.Path]::GetFullPath($temp); $prefix = $tempBase.TrimEnd([IO.Path]::DirectorySeparatorChar) + [IO.Path]::DirectorySeparatorChar
    if (-not $resolved.StartsWith($prefix,[StringComparison]::OrdinalIgnoreCase) -or -not ([IO.Path]::GetFileName($resolved)).StartsWith('VictoryCacheRuntime-',[StringComparison]::Ordinal)) { throw 'Cleanup escaped the owned temporary root.' }
    for ($cleanupTry = 0; ; $cleanupTry++) {
        try { Remove-Item -LiteralPath $resolved -Recurse -Force; break }
        catch {
            if ($cleanupTry -ge 10) { throw }
            # A terminated image can remain mapped briefly after the job empties.
            if (@(Get-Process victory -ErrorAction SilentlyContinue | Where-Object Path -eq $stable).Count) { throw }
            Start-Sleep -Milliseconds 100
        }
    }
    Write-Json (Join-Path $Out 'results.json') ([ordered]@{ passed = ($null -eq $failure); failure = $failure; runs = @($results.ToArray()); temporary_root = $temp; cleanup = 'removed owned temporary root' })
}
if ($failure) { throw "$failure Evidence: $Out" }
Write-Output "PASS native cache acceptance: $Out"
$results | Select-Object label,wall_seconds,exit_code,planned,made_before,true_made,refused,cancelled,escape_characters | Format-Table -AutoSize
