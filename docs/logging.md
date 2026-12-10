# Runtime log format

Formatter: `crates/victory-core/src/logging.rs`.

## Line shape

    2026-11-28T07:24:29.861971Z  WARN 55576 victory_gpu::host: device.removed hr=0x887a0005 count=3

`<utc timestamp> <LEVEL> <OS thread id> <target>: <event> <field>=<value> ...`

- The thread id is the Windows thread id (`GetCurrentThreadId`), the same
  number ETW, dumps and debuggers show.
- The process id is in the file name `vicio-play-<date>-<time>-<pid>.log`.
- `event` is a dotted token. Older one-shot lines still carry prose messages
  until their emitters are converted; the shape before the message is the same.
- String field values are quoted; numbers, booleans and `?debug` values are not.

## Levels

| level | meaning |
|---|---|
| ERROR | a required operation failed |
| WARN | an unexpected result, a fallback, or a failure count since the last line |
| INFO | state changes, the `frame` line every 5 seconds, running totals at powers of two |
| DEBUG/TRACE | builds with the `diagnostics` feature only |

## Opt-in targets

Two INFO targets are off unless `VICTORY_LOG` (or `RUST_LOG`) names them:

| target | content | enable |
|---|---|---|
| `stats` | periodic aggregates, one line per area per report | `VICTORY_LOG=info,stats=info` |
| `detail` | one line per hot-path event (shader translated, pipeline made, first bind) | `VICTORY_LOG=info,detail=info` |

The fields are evaluated only when the target is enabled. Counters are still
read and reset every report whether or not `stats` is enabled, so each
`stats` line covers exactly one report window (the filter is read once at
start). Failures inside aggregated areas also log a default-visible WARN with
`count` (for example `dlss.upscale.failed count=3`), so turning `stats` off
never hides them. Absence of `detail` lines does not mean zero events: the
default output keeps running totals at powers of two (`shader.translated
total=1024`, `pipeline.first_bind total=512`).

## Units and windows in `stats` lines

- Plain numeric fields are per-frame averages over the report window
  (normally one second; lines with `window_s=5` or `window_s=10` cover that
  many seconds, and lines from the 5-second block report totals for it when
  the field ends in `_ms` without a per-frame division, as in the old text).
- `_total` suffix: since process start, never reset.
- `_ms`, `_us`, `_mb`, `_kb`, `_pct`: units. `_max`: largest in the window.
- Booleans state an environment switch's effective value (`merge_on=false`).

## `frame` line (default target, every 5 seconds)

Old text (frozen captures, e.g. `target/gpu-memory/*/analyze-trial.ps1`):

    {fps} fps, {ms} ms/frame ({cpu} preparing: copies {copy_ms} ms {copy_mb} MB, textures {texture_ms} ms {texture_mb} MB; {gpu} on the GPU; {back_ms} copying back {back_mb} MB), {draws} draws/frame, dropped {dropped} without a host pipeline ({making} being made) and {indirect} indirect ({left_out} ...

New line:

    INFO <tid> victory_gpu::host: frame fps=58.3 ms=17.2 cpu_ms=6.1 copy_ms=1.2 copy_mb=3.4 texture_ms=0.8 texture_mb=12.0 gpu_ms=9.9 back_ms=0.4 back_mb=0.2 draws=3121 dropped=0 pipelines_pending=0 indirect=0 left_out=0

| old capture group | new field |
|---|---|
| `{fps} fps` | `fps` |
| `{ms} ms/frame` | `ms` |
| `{cpu} preparing` | `cpu_ms` |
| `copies {..} ms {..} MB` | `copy_ms`, `copy_mb` |
| `textures {..} ms {..} MB` | `texture_ms`, `texture_mb` |
| `{gpu} on the GPU` | `gpu_ms` |
| `{..} copying back {..} MB` | `back_ms`, `back_mb` |
| `{draws} draws/frame` | `draws` |
| `dropped {..} without a host pipeline` | `dropped` |
| `({making} being made)` | `pipelines_pending` |
| `{indirect} indirect` | `indirect` |
| `({left_out} of all these left out on purpose ...)` | `left_out` |

The rest of the old frame sentence (heap buffer passes, texture slots, depth
twins, raw view clamps) moved to `stats` event `frame.detail`.

A parser can accept both: match `^(\S+)\s+INFO\s+(\d+\s+)?victory_gpu::host: frame (.*)$`
and split `k=v`, else fall back to the old regex.

## `stats` events and their former text

| event | former line begins |
|---|---|
| `indirect.mesh` | indirect mesh dispatches |
| `indirect.merge` | indirect executions per frame |
| `shadow.exact_views` | buffer views off their copy's elements |
| `shadow.cpu_write_search` | shader writes looked for on the CPU per frame |
| `shadow.exact_back` | what shaders wrote put into title memory (diagnostics) |
| `descriptor.raw_twins` | raw twins of buffer views made per frame |
| `descriptor.slot_writes` | writes of view slots per frame |
| `descriptor.sync_in_place` | the heaps' records read where they are |
| `descriptor.heap_sync` | descriptor records the title copied into its heap |
| `descriptor.kept_views` | placed texture views |
| `descriptor.show_new_later` | slots of textures made while lists sent before them ran |
| `descriptor.show_after` | slots shown after their texture's upload |
| `descriptor.rewritten` | slots that showed a texture and were written with another |
| `descriptor.kept_shown_bytes` | slots that went on showing another texture (diagnostics) |
| `late.settles` | submissions sent ahead per frame |
| `late.settle_waits` | of the waiting for the card in settles |
| `late.relay` | the relay per frame |
| `late.send_own` | bytes of submissions' own sent up per frame |
| `late.fetch_check` | fetched pieces checked per frame |
| `late.copies_in_place` | title buffer copies at their place in the lists |
| `late.exact_merge` | title bytes put in under flights' shader writes |
| `late.blame` | waited for flights, per frame (diagnostics) |
| `queue.two_queues` | two host queues, planned per frame |
| `queue.async_submit` | submissions prepared by a thread of ours |
| `list.thin` | list calls translated by threads of ours |
| `list.fresh_open` | new host lists for the title's lists left open |
| `gpu.clock` | the card's clock per frame |
| `submit.split` | preparing per frame, the submitting thread |
| `submit.heap_sync_first` | the heaps' records begun as a submission took the lock |
| `heap_marks.submit_sync` | the heaps' records asked for at the title's submit |
| `heap_pass` | the pass over the heap's views per frame (diagnostics) |
| `watch.ask_early` | asked early by a thread of its own (diagnostics) |
| `watch.asks` | asking about title memory per frame (diagnostics) |
| `watch.slow_asks` | write-watch askings of a millisecond or more (diagnostics) |
| `watch.page_writes` | writes behind the guards, since the start |
| `card.passes` | our passes over copies in the card's memory |
| `card.copies` | host copies in the card's memory |
| `texture.refresh` | texture refreshes per frame, all threads |
| `texture.refresh_unlocked` | texture refreshes that did not wait for title memory |
| `texture.exact_unlocked` | exact texture refreshes (uploads before a bake) |
| `texture.held_levels` | textures from the first level viewed |
| `texture_queue` | textures picked by index, the queue |
| `texture_queue.room` | the texture queue's room |
| `texture_queue.lock` | the texture queue's lock in the last 5 seconds |
| `texture_pass` | the pass over textures picked by index, in the last 5 seconds |
| `texture_pass.served` | textures picked by index served for the first time |
| `texture_pass.detail` | the pass over textures picked by index, its rest |
| `texture_pass.parts` | the pass over textures picked by index, its parts |
| `copy.join` | title buffer copies recorded per frame |
| `memory.wait_mapped` | new card memory waited for until it is mapped |
| `memory.wait_resident` | new memory waited for |
| `memory.by_address` | title memory by address |
| `picked.writes` | views picked from the heap, per frame |
| `port.constants` | renderer port 1 |
| `tiles.status` | textures with levels on demand |
| `fsr.framegen` | FSR 3 frame generation |
| `dlss.upscale` | DLSS per frame |
| `dlss.framegen` | DLSS Frame Generation: presents |
| `dlss.framegen.time` | DLSS Frame Generation, time per frame |
| `dlss.framegen.hudless` | DLSS Frame Generation, colour without the interface |
| `draw.dropped_reason` | dropped .../frame without a host pipeline: (diagnostics) |

Default-visible running totals at powers of two: `shader.translated`,
`pipeline.first_bind`, `texture.alias_copy` (each `total=`).

Default-visible WARNs added beside aggregates: `fsr.framegen.prepare_failed`,
`dlss.upscale.failed`, `tiles.level_without_memory` (each with `count`).

Unchanged: DirectStorage output under `VICTORY_WALLS_TRACE` and
`VICTORY_DSTORAGE_LOG`, title debug output (target `title`), and loader
plugin status blocks.

## Measured volume

Same-scene 110 s account-picker runs on 2026-11-28 (none reached the world),
each holding the same 35 WARN lines and 119.9 fps:

| Run | Build | Events | Bytes |
| --- | --- | ---: | ---: |
| A | clean `1b9ce66` (EXE `B3E24DC6E06493A306C972E3EF8D3AE52DE8A506B5F24A1DE663F39318A9AC7F`), PID 8232 | 6,097 | 1,426,653 |
| B | `8e9eb42` content (EXE `41863B54AE103023A7D07EFBB6F118AF3936241FCEDA3B31238ED7F135DFCED0`), PID 20180 | 615 | 206,071 |
| C | B plus `VICTORY_LOG` stats and detail, PID 12488 | 6,102 | 962,991 |

Raw logs are in `target/concise-logs/evidence/{A,B,C}`; the per-target counts
are in `target/concise-logs/analysis.txt`.
