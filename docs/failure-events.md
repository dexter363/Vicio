# Title log calls

The loader records the title's own log calls by inline-hooking its two log
wrappers. Both take a channel, a level, a source line and a 32-bit message
hash, and both call the shared enable check at `0x140268EB0`:

| Wrapper | Arguments | Callers |
|---|---|---|
| `0x1457D1EC0` | `(channel*, level, line, hash)` | 1371 |
| `0x1402675A0` | `(channel*, level, unused, line, hash, types, ...)` | 1382 |

The hooks sit at the wrapper entries, before the enable check, so calls the
title itself filters out are recorded too. The message text is not in the
binary; the hash identifies the message and the line its source location.

## Hooks

`windows::load` installs the hooks right after mapping, before title code runs.
Each wrapper's first 16 bytes must match the expected prologue exactly; an
image without them is left untouched and the header reports
`prologue-mismatch`. Both prologues are whole instructions without RIP-relative
operands, so the trampoline runs a verbatim copy followed by an absolute jump
back to `wrapper + 16`.

The patch is a 14-byte absolute jump to an assembly stub. The stub saves the
argument registers, `xmm0`-`xmm3` (a variadic call passes floats in both) and
the nonvolatile registers, calls the recorder with the wrapper's entry stack
pointer, restores everything and tail-jumps to the trampoline. The wrapper
therefore starts from exactly its original entry state, stack arguments
included.

## Records

`log_crashes_to` preopens `failure-events-<PID>-<run-QPC>.log` and its
`.emergency.log` beside `crashes.log`. Each record is an indented JSON object
that ends with a `}` line, written synchronously with write-through in one
append. The file is a stream of these objects: the first describes the run,
then one per log call.

```
{
  "format_version": 3,
  "process_id": 17392,
  "start_time_counter": 1187828986106,
  "counter_frequency_hz": 10000000,
  "addresses": "IDA addresses with image base 0x140000000",
  "source": "title log wrappers",
  "repeats": "a call site is logged in full once, then at 2, 4, 8, ... calls",
  "hooks": {
    "0x1457d1ec0": "installed",
    "0x1402675a0": "installed"
  },
  "lost_module_records": 0,
  "lost_thread_records": 0
}
{
  "event": 2,
  "milliseconds_since_start": 2875.015,
  "thread": {
    "id": 23592,
    "instance": 15,
    "entry_point": "0x142215ea0",
    "role": "edd3d385"
  },
  "logged_by": "0x1402675a0",
  "level": 4,
  "source_line": 203,
  "message_hash": "0x1fdcfb26",
  "channel": {
    "address": "0x146cb4848",
    "id": "0xcfacca57",
    "level_limit": 6
  },
  "argument_types": "0x282",
  "arguments": [
    { "type": "32-bit", "value": "0x2af9" },
    { "type": "64-bit", "value": "0xc315fea00" },
    { "type": "32-bit", "value": "0x2af9" }
  ],
  "call_site": "0x1441d3396",
  "stack_trace": [
    "0x1441d3396 in function 0x1441d3170",
    "0x141a50f80 in function 0x141a50f50",
    "0x1456abe26 in function 0x1456abe10",
    "0x1441e9f38 in function 0x1441e9e70",
    "0x1441e9a78 in function 0x1441e99a0",
    "0x14220843f in function 0x1422082d0",
    "0x14220f4ce in function 0x14220f4c0",
    "0x140063e78 in function 0x140063cd0",
    "0x144eaa05a in function 0x144eaa040",
    "0x14221c29c in function 0x14221c1f0",
    "0x142215eca in function 0x142215ea0",
    "KERNEL32.DLL+0x2dda7",
    "ntdll.dll+0xc9c5c"
  ],
  "times_seen": 1
}
{
  "event": 3,
  "milliseconds_since_start": 2912.400,
  "call_site": "0x1441d3396",
  "times_seen": 2
}
```

- `thread`: the OS thread id and, when the loader knows it, the thread's
  instance, entry point and role (first four bytes of the role hash).
- `logged_by`: which wrapper was called. `level`, `source_line` and
  `message_hash` are its arguments; the hash is the joaat of a short source
  tag.
- `channel`: the channel static. Its first word is the channel id and its
  fifth byte the highest level it lets through.
- `argument_types`, `arguments`: the variadic wrapper's type descriptor (one
  nibble per argument, lowest first: 2 is 32-bit, 8 is 64-bit) and up to four
  values.
- `stack_trace`: the log call site first, then up to 15 frames above it, one
  per line. A game frame names the function that contains it, both as IDA
  addresses; any other frame is a module name and offset. The unwind starts
  from the wrapper's entry state.

Game addresses are IDA addresses (display base `0x140000000` plus RVA); an
address outside every registered module that no module claims is written as
`outside game: 0x...`.

A call site's first call writes the full record. Later calls from the same
site only count, and write a short record with `call_site` and `times_seen`
when the count reaches a power of two, so a log call inside a frame loop costs
one record per doubling. When the 16384-entry site table is full, every call
writes a full record with `"times_seen": 0`.

A failed primary write sends the record and the error to the emergency file,
then to stderr, then to the debugger output.

## Earlier phase: INT3 observation

The first phase observed executed title `INT3` instructions in the loader's
exception handler. Static review of both binaries showed this was a thin
signal: the title's executable `INT3`s sit on failure branches of OS and
memory calls, and most of its failure reports go through the log wrappers
above without trapping. Live runs recorded no `INT3` events, and
the legacy first-chance reporter confirmed that none executed.
