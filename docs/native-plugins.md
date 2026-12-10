# Native plugins

The Windows runner loads direct `.dll` and `.asi` children of `plugins` and
`asi` beside the title executable when execution is requested. Within each
folder, names are sorted case-insensitively; canonical paths are deduplicated
across folders. Discovery does not recurse, and absent folders are ignored.

Plugins load after title imports and the late title-DLL resolver are ready,
before the title's DLL initialization, TLS callbacks, and entry point. The
ordinary Windows loader resolves the plugin's host imports and runs its
`DllMain`; optional `extern C void InitializeASI(void)` runs afterward.
Plugins without an initializer can use ordinary DLL initialization. Only put
trusted native modules in these directories. Load and initializer failures
stop startup with the path and error; loaded modules remain mapped for process
lifetime even after initialization fails, since callbacks may already exist.

For compatibility with an earlier project's controls plugin, `VictoryControlsInitialize`
takes precedence over `InitializeASI`. It receives the unchanged v1 Win64
context: `uint32_t size`, `uint32_t version` (1), mapped image pointer,
`size_t` image size, 32 original BLAKE3 hash bytes, and a null `const wchar_t *`
INI path. These are borrowed for the call. A zero return means success.
Optional `VictoryControlsGetStatus(uint8_t *, size_t)` returns required UTF-8
bytes including NUL; status is queried at initialization and every three
seconds while the title main thread runs, logging only changes. Status reads
are bounded to 64 KiB. The controls plugin itself is not included.

This loader is ported from an earlier project (`Load native title plugins
before game initialization`). Existing rendering, title DLL resolution,
Streamline plugins, and diagnostics stay owned by their existing systems.

Verification: `cargo test --locked -p victory-loader plugins` covers discovery,
folder errors, and the controls context ABI. `cargo check --locked -p victory`
checks runner integration. Executing a trusted fixture DLL is a separate
runtime check; source tests do not establish game compatibility.

With `VICTORY_PLUGIN_RELOAD=1`, API payloads named `*.reload.dll` or
`*.reload.asi` use the same loader's automatic generation watcher. See
[Native API payload reload](plugin-reload.md) for the C ABI and lifetime rules.
