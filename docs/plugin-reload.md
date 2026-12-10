# Native API payload reload

Set `VICTORY_PLUGIN_RELOAD=1` before launching VIctory. Put an API payload named
`example.reload.dll` or `example.reload.asi` directly in `plugins` or `asi` beside
the original executable. Export `VictoryPluginQueryV1` from
[`include/victory-plugin-reload.h`](../include/victory-plugin-reload.h).

The host polls every three seconds, including folders that were empty or absent
at launch. Rebuild or atomically replace the same source file. Its bytes are
snapshotted while writes are excluded, hashed, validated as an AMD64 PE32+ DLL,
and loaded from a unique adjacent
`.image` file. The original build output is never mapped. Dependencies resolve
relative to the original plugin folder through `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR`;
the host does not change process-wide DLL search directories. Dependencies must
remain fixed for the run; only the main payload image is replaced.

The query returns the complete replacement set for that source file. DLL names
match the existing HLE module aliases without case sensitivity; export names are
exact, including `#n` for HLE ordinal entries. Only known HLE **function** exports
are supported. The host rejects data exports, duplicate canonical targets,
ownership conflicts, invalid pointers and unsupported descriptors. One atomic
table publication activates the whole set. Omitted entries revert to the baseline
implementation. Logs include the source hash and committed generation. A failed
image keeps the active set. Identical attempted image hashes are not repeatedly
loaded; change the bytes to retry a rejected candidate. Read or shadow-write
failures can recover on a later poll. Removing a source file keeps its last
accepted set; publish an empty descriptor to restore all its baseline routes.

Import binding and supported dynamic `GetProcAddress` paths return the same
permanent gates. Initial imports, later title DLL imports, and cached pointers to
those gates see subsequent publications. The gate preserves Windows x64 integer,
vector and stack arguments, return values, flags and LastError. Its only scratch
register is volatile R11. `resolve_original` returns the raw baseline function so
an override can delegate without recursively entering itself.
The host table and its callbacks remain valid for process lifetime, so a payload
may retain the host pointer and resolve baseline functions in later calls. The
query result pointer is borrowed only during query.

This scope covers title calls routed through the HLE export surface. It does not
replace host-only APIs, existing GPU COM objects or vtables, direct calls inside
the runtime, or internal shader/resource code. Dynamic ordinal lookup retains its
existing support limits. A payload must use the exact original API ABI and obey
the header contract. It must preserve baseline ownership for allocations, frees,
handles and objects that survive a call. There is no automatic state migration.
Nested calls may see a newer generation than their caller.

All payload images and routing tables are retained until process exit. Old calls
can finish in their original generation without a reclamation race. Memory use
grows with reloads, and adjacent `.victory-reload-*.image` files remain until they
are removed after exit. This is not an arbitrary ASI unload protocol. Initializers,
TLS callbacks, static constructors and query may not publish hooks, worker
threads, callbacks or other external side effects. Invalid native initialization
cannot be rolled back by restoring a routing table. Legacy DLLs/ASIs and the
existing controls plugin retain their original process-lifetime behavior; its
INI reload is separate. With the environment variable unset, no reload gates or
watcher are created.

## Synthetic validation

Build the standalone native fixtures and integration executables:

```powershell
./tests/fixtures/plugin-reload/build.ps1
cargo test -p victory-loader --test plugin_reload --no-run
cargo test -p victory-hle --test plugin_reload_resolution --no-run
```

Run the two test executables in separate isolated Windows processes, locally. Set `VICTORY_RELOAD_FIXTURES` to the built/copied
fixture folder for the loader test. Use `--test-threads=1 --nocapture` for both
executables and add `--ignored` for `plugin_reload.exe` only.
For the separately built game API fixture set
`VICTORY_GAME_API_RELOAD_FIXTURES` to its fixture directory and run
`cargo test --locked -p victory-hle --test game_api_reload -- --ignored`.

The loader test prepares and binds a native stand-in title once, starts with an
empty watched folder, and replaces its payload file from v1 to v2 while a v1 call
is blocked. It checks changed imported and cached calls, old-call completion,
baseline delegation, vector/stack arguments, LastError, raw data imports,
retained host-table use after its publishing thread exits, rejection of an
executable PE before native loading,
source-relative dependencies, duplicate/data/null/outside-image/non-executable/
unknown-target/conflicting-source rejection, unchanged rejected hash suppression,
and restoration when overrides are omitted. The HLE test checks static binding,
pseudo-module and real-host dynamic lookup, a later resolver, and the unchanged
data address of `IID_ID3D12Device`. These tests do not run or patch a real game.

## Port provenance

Adapted from an earlier project.
This port keeps its existing startup plugin loader and routes its additional
VirtualQuery, VirtualProtect and VirtualFree HLE functions through the same
opt-in dispatch gates.

Known named/ordinal aliases are declared explicitly in the HLE registry and
share one gate and ownership slot. An override using either spelling changes
both; listing both in one descriptor is a duplicate. Equal implementation
addresses alone never create an alias, since linker folding can give unrelated
functions the same address.
