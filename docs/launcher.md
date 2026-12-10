# Vicio

## Portable installation

Build with `tools\launcher.ps1 -Action publish`. The output is
`target\launcher\publish\Vicio.exe`, a self-contained Windows x64
application. No installed .NET is required. .NET extracts bundled native runtime
components into its own per-user bundle directory at startup. No separate
launcher DLLs, graphics packages or artwork files are shipped.

Put the launcher beside the game's `game_scarlett_master.exe` and the existing
`victory.exe` translation runtime. A hot runtime also needs its matching
`victory_runtime.dll`, Rust standard-library DLL and optional `victory_hot.dll`.
The launcher never contains game data. SDK files retain their existing runtime
requirements. Developer source patch builds additionally need the repository,
Git, PowerShell and the captured Rust compiler.

Double-click opens the GUI. Play intentionally contains only a profile selector,
Play button and status. Installation controls live in Settings; cache preparation,
variables, patches and evidence have separate pages. Pink/mint vector palms and
sunset scenery are original code in the executable. The scenery is static.

## Optional adjacent configuration

Starting without `victory.launcher.json` uses adjacent-file defaults and creates
no configuration file. Explicit saves create it atomically. Relative paths in
the configuration resolve against that file's directory, not the caller's
working directory. CLI path arguments resolve against the caller's directory.

```json
{
  "schema": 1,
  "runtime": "victory.exe",
  "game": "game_scarlett_master.exe",
  "home": "",
  "repository": "",
  "baseBuild": "",
  "defaultProfile": "Default",
  "profiles": {
    "Default": {
      "console": "series-x",
      "runtimeArguments": ["--dlss", "off", "--no-framegen-ready"],
      "variables": { "VICTORY_FPS_LINE": "1" },
      "patches": [],
      "arguments": []
    }
  }
}
```

An empty home retains the runtime's usual local-app-data home. Select another
home in configuration or with `--home DIR`; VICTORY_HOME and control-transport
variables are managed by the launcher. Existing cache/data paths may be supplied
as ordinary VICTORY_CACHE_DIR and VICTORY_DATA_DIR variables. No save/cache data
is moved or deleted. A custom home now remains effective throughout play,
precache and runtime F1 restart processing.

`runtimeArguments` supports the runtime's `--res`, `--dlss`, `--framegen`,
`--fg-type`, `--fps` and `--no-framegen-ready` options. `arguments` are title
arguments after `--`. Variables are explicit overrides on the canonical play
resolver, which still owns built-in defaults and saved F1 choices. CLI `--set`
values override the selected profile. An empty value explicitly unsets a
variable. Unknown variables can be saved for startup; only runtime-advertised
variables can be applied live.

## CLI

The same EXE handles GUI and CLI. Supply a command to avoid opening the GUI:

```powershell
.\Vicio.exe --help
.\Vicio.exe config show
.\Vicio.exe config set game 'D:\My game\game_scarlett_master.exe'
.\Vicio.exe profile save Experiment
.\Vicio.exe settings set VICTORY_FPS_LINE=1 --profile Experiment
.\Vicio.exe launch --profile Experiment --set VICTORY_COPY_COALESCE=1
.\Vicio.exe launch --wait -- +disableSharedPools
.\Vicio.exe launch --dry-run
.\Vicio.exe precache --stage all --jobs 6
.\Vicio.exe settings apply --set VICTORY_FPS_LINE=0 --timeout 15
.\Vicio.exe status
.\Vicio.exe stop
.\Vicio.exe runs
```

Common selectors are `--config FILE`, `--home DIR` and `--profile NAME`.
`launch --runtime FILE --game FILE` overrides discovery. Repeated `--set`
overrides variables, and repeated `--patch PATH` replaces the profile's patch
selection for that launch. `--` ends launcher parsing and begins title arguments.

CLI launch returns after startup by default; a quiet background owner captures
the runtime's output and finalizes its receipt. `--wait` stays attached, forwards
output and returns the runtime's exit code. GUI launch owns a foreground
operation. Cancel terminates only its owned process tree. `stop` verifies the
recorded PID, process start and executable path before stopping that session.

Exit 0 means the requested operation completed, 1 is an error, 3 means a live
or patch request is still pending, and 130 means an owned operation was canceled.
Foreground runtime failures retain their native exit code. A pending request may
still apply at a later present; inspect status before submitting another.
Managed F1 save/restart returns through Vicio, preserving the resolved
launch specification and a verified acknowledged patch image while allocating
a fresh run record, process identity, control directory and token. Pending
patches are not selected for restart. The existing F1 preload action performs
the canonical precache first. Standalone runtime restarts retain their behavior.
For PowerShell automation, capture output or use Start-Process -Wait because
the application uses the Windows GUI subsystem.

## Startup download consent

Play and Precache show an owned dialog when the runtime needs approval for
NVIDIA, AMD, MFG Unlocker or Direct3D runtime files. The dialog identifies the
source, licence information, approximate size and whether the download is
required. Download approves that request; Skip continues without an optional
dependency, and Cancel startup stops the owned operation. Optional refusals are
remembered only when the user selects the future-starts checkbox.

The runtime sends structured requests over its owned standard-output/input
channel. A matching runtime supporting `--launcher-prompts` is required; an older
runtime rejects that flag before reaching its console download behavior. The
launcher never guesses consent from ordinary log text. Requests and decisions
are retained beside the run log.

`launch --wait` can ask in an interactive terminal. Redirected and detached
operations decline without waiting for hidden input; a declined required
dependency prevents startup. Explicit runtime `get-dlss`, `get-fsr`, `get-mfg`
and `get-d3d12` commands remain available for deliberate installation.

## Precache and live control

Preparation has two scopes: normal Play prepares the recorded loading/slow
pipeline library, while the full-precache action and CLI `precache --complete`
scan all recorded pipelines. The full-pass marker records completion of that
pass for this executable; it does not promise that every shader is supported.
Unavailable shader translations and pipelines are reported at completion.

Standalone preparation owns its entire worker tree in a Windows Job Object,
assigned before the runtime starts. Cancel and Play anyway wait for that tree
to stop before another operation begins. Published entries are retained;
unpublished translations or library work since the last checkpoint may repeat.
Pipeline-library serialization and publication are one save operation. Failed
publication keeps the snapshot dirty for retry, and updated runtimes exclude
competing cache writers with a process-lifetime file lease. A game that cannot
claim the lease uses the existing library read-only. Full warming refuses the
claim instead of writing beside another owner.

Full warming indexes the recorded books once and sends each isolated compiler
worker a bounded, verified assignment. Only confirmed successful pipelines get
resume receipts. Missing, stale or malformed records fail clearly, and incomplete
receipt tails are repaired before append. Redirected runtime logs omit terminal
colour escapes. Book indexing is indeterminate; pipeline progress uses the known
work count, and shader scanning reports attempted/checked/cached/translated/
refused inputs once per second without inventing a total.

Deterministic unsupported/malformed shader outcomes have separate refusal
metadata, keyed by the same translator, source and effective host settings as
translations. Usable translations take precedence. Damaged refusal records are
retried; cache I/O and uninitialized-host failures are not stored as refusals.
This avoids converting the same unsupported input in every fresh worker without
claiming to implement unsupported shader features. Changes to the shader-cache
implementation participate in the existing translator fingerprint, so this
update requires a compatible preparation pass once; older entries are retained.

Precache invokes `victory play <game> --precache-only`, sharing the exact profile
resolver with play, and never starts the title. Stages are `all`, `shaders` and
`pipelines`; workers are automatic or 1-256. Existing compatible cache entries
are reused. Progress is the runtime's real output; no synthetic percentage or
completion guarantee is inferred. Stage summaries can report partial failures
even when the existing runtime stage returns success; inspect those summaries.
Complete coverage of pipelines never encountered by the runtime is unknown.

New runtime builds advertise live capabilities in the launch session's control
directory. Requests include a random session token and unique ID. Entire batches
are validated before application at a present. Receipts contain PID, token, ID
and environment readback; unsupported batches leave prior settings intact.
Window/provider callbacks acknowledge dispatch, not completed visual effects.
No present means pending. Legacy live-file and scripted mechanisms remain.

## Aggregate patch sets

Use an optimized hot build. Plain release has no Rust hot-image mechanism.

```powershell
# Development machine, from the repository:
.\tools\hot.ps1 -Action build
.\target\launcher\publish\Vicio.exe config set repository .
.\target\launcher\publish\Vicio.exe base capture --output .\target\my-base
.\target\launcher\publish\Vicio.exe patch create --worktree C:\Work\fix --output .\target\fix-package --name frame-fix
.\target\launcher\publish\Vicio.exe patch enable .\target\fix-package --profile Experiment
.\target\launcher\publish\Vicio.exe patch build --profile Experiment
.\target\launcher\publish\Vicio.exe launch --profile Experiment
.\target\launcher\publish\Vicio.exe patch apply --profile Experiment
.\target\launcher\publish\Vicio.exe patch restore
```

Capture pins the runtime path to the new immutable base. The capsule stores
hashed runtime/dependency copies, compiler identity and the supported hot-source
snapshot. Those source files must match the recorded Git HEAD. Resident runtime
sources may be dirty only when their recorded build hashes still match.

Source packages contain manifest.json and source.diff. Each records its exact
base and source provenance. All changes must lie in the four existing GPU hot
modules; changing resident state, layouts, signatures or uncovered functions
requires rebuilding the runtime and restarting. Unsupported files are refused.
Selected source patches are applied in order in a private scratch source tree;
conflicting changes fail before publication. The recorded compiler links one
aggregate image against the frozen base. Completed sets are cached by all inputs.

An imported compiled package contains manifest.json and its hashed image.dll.
It can be applied without developer tools. Independent compiled images cannot
stack yet: import one aggregate, or build multiple source packages together.
Patch dependencies, conflicts and required profile values are validated.
Only live-compatible, cache-preserving patches are accepted.

Apply verifies the actual running runtime, package bytes and advertised hot
capability, then waits for a runtime receipt. Required variables travel in the
request and are checked against the running process's values before loading and
staging; changing a saved profile does not change a running session's values.
The runtime verifies its private
image copy's SHA-256 and embedded base identity before staging it. One immutable
dispatch-table publication activates the entire image at a present. Nested hot
calls pin their outer call's table; unrelated operations can finish in an old
generation. Images and old tables remain mapped until process exit.

Restore selects the previous acknowledged set; it does not necessarily select
the original base. It uses the retained private image and its acknowledged hash,
including recorded setting requirements, rather than rereading a mutable source
package. Successful activation receipts are published only after the durable
active/previous proofs; failed publication remains pending for a retry.
Applying an empty profile's set restores the pinned base
image. Removing a source patch requires rebuilding that selection or reusing its
cached aggregate. Code restoration does not undo resources, counters, caches or
other state already changed by code. Broader slot coverage and independently
removable images are not implemented yet.

## Evidence and verification

Each launch/precache operation records `home\launcher\runs\<id>\index.html`
with build hash, resolved inputs, process identity, output, requests/receipts,
exit and cleanup. Runs opens those indexes. Captures/performance data absent
from an operation are identified as missing, rather than implied.
The runtime owner alone finalizes the run index after draining output. An
explicit stop records its separate verified `stop.json` receipt.
Control commands archive requests and receipts with a separate history index;
they never rewrite the runtime owner's final run record. Detached startup keeps
ownership with the caller until the background owner explicitly accepts it, so
cancelling during that handoff stops the pending runtime and owner.

`tools\tests\test-launcher.ps1` checks CLI configuration, quoting, precedence,
child lifecycle and protocol behavior with a synthetic runtime. Its rendering
harness captures all eight pages at default and minimum sizes. Native runtime
tests and real game acceptance are separate evidence; synthetic receipts do
not prove GPU behavior.

### Confirmed baseline runtime

Vicio recognizes the exact SHA-256 of a baseline victory.exe beginning 71B3380F
(source d3b6c6c7). It omits the newer --launcher-prompts flag for that binary
only. Before starting it, Vicio checks shader-model requirements and requests
owned modal/interactive consent for any required Direct3D runtime setup and
optional missing NVIDIA files. Enabled but missing MFG Unlocker also requires
consent; skipping disables it for this launch without changing saved settings.
The baseline skips other missing optional SDKs with redirected input. Its
existing get-fsr command can install AMD files explicitly. No baseline source
or binary is rebuilt or patched by this compatibility path.

The baseline supports launch, startup variables, profiles and captured output.
Live control and patch capabilities are absent; patch sets and Vicio standalone
precaching fail clearly before starting the baseline. Keep an experimental
configuration (--config victory.experimental.launcher.json) for those operations. All other runtimes still receive the
mandatory managed-consent flag; unknown older runtimes fail at argument parsing.
The Play page includes the startup console; full process output stays in each
run's output.log, including debug lines hidden from the default UI view.
### Native DLL console output

Vicio owns a shared pseudoconsole for a Play process. It captures
native console APIs and CONOUT$ writes alongside the runtime's ordinary output.
The runtime's stdin stays a separate redirected pipe so startup consent and
unattended refusal retain their existing behavior. Terminal control sequences
are decoded at the console stream boundary before entering the Play log view.
DLL loggers do not need pipe detection, custom pipe handles or Vicio prefixes.

OpenVHook's original Release logger is file-only; its own detailed messages
remain in OpenVHook.log. The host still prints native plugin loaded and status
events. OpenVHook Debug's console writes use the shared host console. No runtime
binary rebuild or modification is required for this host-owned capture path.
