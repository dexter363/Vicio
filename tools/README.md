# Project tools

| Need | Entry point | Scope |
| --- | --- | --- |
| Cargo checks, builds and tests | [build.ps1](build.ps1) | Wraps `cargo check/build/test` with a machine-wide build gate: at most four gated Cargo builds at once, sharing the machine's threads less two (at least two jobs each). `dev` is unoptimized; `release`, `diag` and `debugger` are optimized. |
| Vicio launcher | [launcher.ps1](launcher.ps1) | Build, publish one self-contained EXE, or run the launcher checks. See the [launcher guide](../docs/launcher.md). |
| Hot images and immutable bases | [hot.ps1](hot.ps1) | Build/reload the hot runtime, capture its frozen compiler/dependency inputs, and compose aggregate images from supported source modules. See [launcher patch sets](../docs/launcher.md#aggregate-patch-sets). |
| Quantitative trial summary | [analysis/summarize-trial.ps1](analysis/summarize-trial.ps1) | Summarize same-run FPS and frame-time log samples for an explicit window. Sparse samples support sample means, with no frame-time percentiles. |
| Replay capture comparison | [compare-eye-baseline.ps1](compare-eye-baseline.ps1) | Seal, compare or inspect recorded captures against a baseline through the replay executable. |
| Process helpers | [lab/owned-process.ps1](lab/owned-process.ps1) | Argument quoting and owned child-process handling, dot-sourced by `build.ps1` and the tests. |

The scripts under `tests/` are standalone checks: `test-build.ps1`,
`test-launcher.ps1` (also `launcher.ps1 -Action test`),
`test-launcher-patches.ps1`, `test-cache-runtime.ps1`, `test-trial-summary.ps1`
and `test-eye-baseline.ps1`.

For routine checks use `tools/build.ps1 -Action check -Package victory`.
Pass extra switches as an array, for example `-CargoArgs @('--locked')`.
An occupied gate returns 75 unless it clears within your explicit
`-WaitSeconds` budget. An already running Cargo or rustc outside the gate
also returns 75. Cargo's exit code passes through. Plain `cargo` works as
well. Use an explicit optimized profile for runtime performance comparisons.
