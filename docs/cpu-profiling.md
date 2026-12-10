# CPU profiling

VIctory already provides scheduled stack sampling and detailed diagnostic GPU
and submission counters. Keep those tools for attributing work to call stacks
and frame phases. The external thread capture below complements them when you
need per-thread CPU totals from a running release build without suspending its
threads.

## External thread capture

Select the process explicitly from PowerShell:

```powershell
Get-Process victory | Select-Object Id,StartTime,MainWindowTitle
powershell -ExecutionPolicy Bypass -File scripts\profile-threads.ps1 -TargetProcessId 7216 -DurationSeconds 30 -IncludeCycles
```

Replace `7216` with the current process ID. `-IntervalSeconds` defaults to one;
omit `-IncludeCycles` if cycle deltas are unnecessary. The script neither
launches the title nor attaches a debugger, suspends threads, or elevates itself.

Captures default to the ignored `target/cpu-profiles` directory. Use
`-OutputDirectory` to choose another location. Each capture records:

- `metadata.json`: process start, executable path and SHA-256, and settings.
- `process.csv`: process CPU use and observed thread count per interval.
- `threads.csv`: thread user/kernel CPU deltas, optional cycle deltas,
  descriptions, priority/state, and ownership of the main window.
- `summary.csv`: threads ranked by average measured CPU use.

`CpuCores = CPU seconds / elapsed wall seconds`: 1.0 means one fully occupied
core. Cycle deltas are raw counts, not percentages. Thread state is an instant
observation and does not describe the whole interval. Short-lived threads can
disappear between snapshots; use process totals for overall CPU work. A target
exit stops the capture and preserves completed output. Use the same user and
privilege level as the target if access is denied.

## Existing in-process tools

The diagnostic build already supports
`VICTORY_PROFILE=<from>,<to>,<milliseconds>,<file>`, where from/to are seconds
after profiling is scheduled during title startup. For example, set
`VICTORY_PROFILE=150,160,5,profile.txt` before launching a diagnostics build.
Multiple schedules can be separated with semicolons. The profiler samples
stacks of the busiest threads and records thread CPU time and frame phases.
See `crates/victory-loader/src/profile.rs` for the output format.

The diagnostic GPU counters in `crates/victory-gpu/src/copystat.rs` already
account for submitting-thread user/kernel time and recording work, alongside
frame and GPU timing. No second CPU accounting framework is needed.

Keep the captured executable and matching `victory.pdb` together. The external
script hashes the executable on disk; that does not establish the identity of
a running mapping if the executable was replaced after startup. The prepared
title DLL requires its own symbols or analysis map. The external capture does
not sample stacks or measure GPU execution time.

## Provenance

The external script is adapted from an earlier project (`scripts/profile-threads.ps1`).
Its output directory uses VIctory's existing ignored `target` directory.
