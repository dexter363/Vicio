# Reloadable observer metadata processing

The resident native observer, ingress callbacks, queue and counters remain
process-lived. The Rust consumer owns one serialized drain -> process ->
receipt sequence and cumulative processing statistics. Only synchronous,
observation-only processing code is replaceable. This does not replace notify,
capture, callbacks or queue state and does not unload modules.

## Initialization and ABI

Set VICIO_INTERCEPT_DLL and optional modes before application startup.
VICTORY_PLUGIN_RELOAD=1 enables API replacement; metadata consumption also
starts when replacement is disabled. The runner's existing pre-title
victory_hle::initialize_plugin_reload call forces module/native initialization,
registers the private vd-observer-processing.dll!ProcessEvents API before the
process-once routing table, installs a resident processing adapter, then starts
the consumer. A separate earlier reload::initialize cannot append this route.
Initialization remains idempotent through the adapter's once-only setup.

The callback ABI is int32 system(const Event64*, uint32 count, uint64 batch_id).
The borrowed array is read-only and valid only during that call. See
include/victory-observer-processing.h. A V1 API payload query publishes this
private symbol; query and native initialization have no external side effects.
Zero means successful metadata processing; every other result fails that
batch. No processing result grants memory or renderer authority.

## Code identity and lifetime

reload::selected copies the actual entry, originating per-route publication,
module base and SHA256 image identity under one routing-state lock. The hash
comes from the immutable retained module input identified by Windows, not the
mutable watched source. All replacements must lie in that validated image.
The caller retains both loaded image and its immutable file until process exit.
The direct selected entry is called for the entire batch; a later publication
cannot change that call's code or receipt attribution. Ordinary HLE gateways
retain their existing fast path.

Worker receipts contain generation, image_id[32] and status. Generation is the
resident adapter's actual selected entry/image transition counter, not a
payload claim or global publication epoch. Initial resident baseline is0 and
image0. Restoring baseline after another selection advances the transition
counter and returns image0. A fallback to an older retained image is explicitly
a new selection transition bound to that older hash, not a claim of new code.
Unrelated API publication cannot create a processing generation.

## Returned failures

A nonzero return is recorded with that batch's actual attempted image and
status. failed_events remains cumulative. The batch is never retried. Only a
successful returned0 establishes the last-healthy selection. Failed image bytes
are quarantined for this process: later batches use last healthy, or resident
baseline if none remains. The same failed hash in another retained module is
not retried; new bytes may be attempted. Invalid PE/query/descriptor/ownership
candidates are rejected by the existing loader before changing routes.
Native crashes, hangs and contract-violating side effects are not recoverable
returned errors. There is no safe unload or general callback migration scheme.
