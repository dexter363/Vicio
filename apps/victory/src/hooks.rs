//! Detours in the title's own code (`victory_game::hooks` says where),
//! placed before the title runs.
//!
//! From larp (GPL-3.0-or-later), `apps/larp` `hooks.rs`.

use std::sync::atomic::{AtomicUsize, Ordering};

mod heap_events;
pub use heap_events::heap_events;

static GLOBAL_TABLE_BINDS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static GLOBAL_TABLE_WRITTEN: AtomicUsize = AtomicUsize::new(0);
static GLOBAL_TABLE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
thread_local! {
    /// This thread is inside a bind that holds the lock (a block's setter
    /// may bind another block).
    static GLOBAL_TABLE_INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// In place of `desc_global_table_bind_gfx_q(context, block)` and
/// `desc_global_table_bind_compute_q(context, block)`: the function, with
/// one thread at a time in it while the block's byte says its table is not
/// written this frame. The first thread rewrites the table and sets the
/// byte; the others wait, find the byte set and bind the address alone, so
/// no thread rewrites a table that another already records draws from. A
/// bind that finds the byte set takes no lock: the byte is set after the
/// last entry is written.
///
/// A rewrite first writes the entry of the render slot's state as the null
/// view and then puts a view of a fresh copy there, so a draw recorded on
/// one thread during another thread's rewrite reads that entry as null.
fn global_table_bound<const N: usize>(context: u64, block: u64) -> u64 {
    // SAFETY: the function as it was, two integer arguments.
    let original: extern "system" fn(u64, u64) -> u64 =
        unsafe { std::mem::transmute(GLOBAL_TABLE_BINDS[N].load(Ordering::Acquire)) };
    let index = block as u32 as usize;
    let written = index < victory_game::hooks::GLOBAL_TABLES.blocks
        // SAFETY: the title's array of a byte per block, in its image.
        && unsafe { ((GLOBAL_TABLE_WRITTEN.load(Ordering::Relaxed) + index) as *const u8).read_volatile() } & 1 != 0;
    if written || GLOBAL_TABLE_INSIDE.get() {
        return original(context, block);
    }
    let held = GLOBAL_TABLE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    GLOBAL_TABLE_INSIDE.set(true);
    let result = original(context, block);
    GLOBAL_TABLE_INSIDE.set(false);
    drop(held);
    result
}

extern "system" fn global_table_bound_gfx(context: u64, block: u64) -> u64 {
    global_table_bound::<0>(context, block)
}

extern "system" fn global_table_bound_compute(context: u64, block: u64) -> u64 {
    global_table_bound::<1>(context, block)
}

/// Detours the two functions that bind a global block's shared table in
/// the image at `base`, so that one thread rewrites a block's table in a
/// frame and no other thread records from it meanwhile
/// (`VICTORY_GLOBAL_TABLE_LOCK=0`: not placed).
///
/// # Safety
/// `base` is the title's mapped image and none of its code has run.
pub unsafe fn global_tables(base: usize) {
    if std::env::var_os("VICTORY_GLOBAL_TABLE_LOCK").is_some_and(|v| v == "0") {
        println!("hook: global tables left as they are (VICTORY_GLOBAL_TABLE_LOCK=0)");
        return;
    }
    let tables = &victory_game::hooks::GLOBAL_TABLES;
    GLOBAL_TABLE_WRITTEN.store(base + tables.written, Ordering::Relaxed);
    let binds = [
        ("desc_global_table_bind_gfx_q", global_table_bound_gfx as *const () as usize),
        ("desc_global_table_bind_compute_q", global_table_bound_compute as *const () as usize),
    ];
    for (((name, hook), f), original) in binds.into_iter().zip(&tables.binds).zip(&GLOBAL_TABLE_BINDS) {
        // SAFETY: by this function's contract.
        match unsafe { victory_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => println!("hook: {name} at title+{:#x} (global tables)", f.rva),
            Err(e) => println!("hook: {name} at title+{:#x} not placed: {e} (global tables)", f.rva),
        }
    }
}

static TABLE_FILLS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// In place of a descriptor table fill `fn(binding block, layout, table)`:
/// the function fills the table, then the layer is told the table and its
/// layout (`victory_gpu::tablefill`).
fn table_filled<const N: usize>(block: u64, layout: u64, table: u64) -> u64 {
    // SAFETY: the function as it was, three integer arguments; it returns
    // nothing, and `rax` is passed back as it comes.
    let original: extern "system" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(TABLE_FILLS[N].load(Ordering::Acquire)) };
    let result = original(block, layout, table);
    victory_hle::tablefill::filled(table, layout);
    result
}

extern "system" fn table_filled_gfx(block: u64, layout: u64, table: u64) -> u64 {
    table_filled::<0>(block, layout, table)
}

extern "system" fn table_filled_compute(block: u64, layout: u64, table: u64) -> u64 {
    table_filled::<1>(block, layout, table)
}

/// Detours the two functions that fill a transient descriptor table in the
/// image at `base`, so that the layer is told which records each fill wrote
/// (`VICTORY_TABLE_FILLS=1`; off by default).
///
/// # Safety
/// `base` is the title's mapped image and none of its code has run.
pub unsafe fn descriptor_tables(base: usize) {
    if !std::env::var_os("VICTORY_TABLE_FILLS").is_some_and(|v| v == "1") {
        return;
    }
    let fills = [
        ("descriptor_table_fill", table_filled_gfx as *const () as usize),
        ("cctx_descriptor_table_fill_impl", table_filled_compute as *const () as usize),
    ];
    let mut placed = 0;
    for (((name, hook), f), original) in fills.into_iter().zip(&victory_game::hooks::DESCRIPTOR_TABLES.fills).zip(&TABLE_FILLS) {
        // SAFETY: by this function's contract.
        match unsafe { victory_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => {
                placed += 1;
                println!("hook: {name} at title+{:#x} (descriptor tables)", f.rva)
            }
            Err(e) => println!("hook: {name} at title+{:#x} not placed: {e} (descriptor tables)", f.rva),
        }
    }
    if placed == fills_len() {
        victory_hle::tablefill::listen();
    }
}

fn fills_len() -> usize {
    victory_game::hooks::DESCRIPTOR_TABLES.fills.len()
}

/// `frame_render_phases_create` as it was.
static PHASES_CREATE: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_render_phases_create()`: the function, which ends
/// with the title's own wait for all its pipeline jobs, then the layer's
/// wait for the host pipelines of what it created
/// (`victory_gpu::pipeline::wait_until_all_made`).
extern "system" fn phases_created() -> u64 {
    // SAFETY: the function as it was; it takes no argument.
    let original: extern "system" fn() -> u64 = unsafe { std::mem::transmute(PHASES_CREATE.load(Ordering::Acquire)) };
    let result = original();
    victory_hle::wait_until_all_made();
    result
}

/// Detours the routine that builds the title's render phases in the image
/// at `base`, so that the title waits there for the host pipelines too and
/// its world does not start before they are made, and names the title's
/// watchdog heartbeat to the layer, which feeds it meanwhile
/// (`VICTORY_PIPELINE_HOLD=1`; off by default).
///
/// # Safety
/// `base` is the title's mapped image and none of its code has run.
pub unsafe fn render_phases_create(base: usize) {
    if !victory_hle::holds_for_pipelines() {
        return;
    }
    let f = &victory_game::hooks::RENDER_PHASES_CREATE;
    // SAFETY: by this function's contract.
    match unsafe { victory_loader::detour(base + f.rva, f.entry, f.rip_relative, phases_created as *const () as usize, &PHASES_CREATE) } {
        Ok(()) => {
            println!("hook: frame_render_phases_create at title+{:#x} (held until every pipeline is made)", f.rva);
            // SAFETY: the function is where this build has it, so the
            // heartbeat is too, in the image's data.
            unsafe { victory_hle::feed_watchdog_at(base + victory_game::hooks::WATCHDOG_HEARTBEAT) };
        }
        Err(e) => println!("hook: frame_render_phases_create at title+{:#x} not placed: {e} (pipelines are made beside the title)", f.rva),
    }
}

/// The pager's place and release functions as they were (place, release,
/// release of a map), and where the title's globals for the pager's
/// windows are.
static STREAMED: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static WINDOW_GLOBALS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// The pager's windows as the title's globals hold them now.
fn pager_windows() -> victory_hle::streamed::Windows {
    // SAFETY: the title's globals, eight bytes each, in its mapped image
    // (their addresses are stored before any detour can run).
    let read = |i: usize| unsafe { (WINDOW_GLOBALS[i].load(Ordering::Relaxed) as *const usize).read_volatile() };
    victory_hle::streamed::Windows { cpu: read(0), size: read(1), gpu: read(2) }
}

/// The physical chunks of a resource map as the title lays it out
/// (`victory_game::hooks::StreamedChunks`): (destination, size) of each.
///
/// # Safety
/// `map` is a resource map the title passed to one of its functions, alive
/// for the call.
unsafe fn physical_chunks(map: *const u8) -> Vec<(usize, usize)> {
    let c = &victory_game::hooks::STREAMED_CHUNKS;
    // SAFETY: by the contract, the header and the chunks it counts.
    unsafe {
        let (virtuals, physicals) = (usize::from(map.read()), usize::from(map.add(1).read()));
        (virtuals..virtuals + physicals)
            .map(|i| {
                let chunk = map.add(c.map_chunks_at + c.map_chunk_len * i).cast::<u64>();
                (chunk.add(1).read_unaligned() as usize, chunk.add(2).read_unaligned() as usize)
            })
            .collect()
    }
}

/// In place of `xmem_pager_writeback_ranges_if_unaliased_q(map)`: the
/// function, then the layer is told that the map's physical chunks are
/// final (`victory_gpu::streamed`).
extern "system" fn chunks_placed(map: *const u8) -> u64 {
    // SAFETY: the function as it was, one argument; `rax` is passed back
    // as it comes.
    let original: extern "system" fn(*const u8) -> u64 = unsafe { std::mem::transmute(STREAMED[0].load(Ordering::Acquire)) };
    let result = original(map);
    if !map.is_null() && victory_hle::streamed::listening() {
        // SAFETY: the map the title passed, alive for this call.
        let chunks = unsafe { physical_chunks(map) };
        victory_hle::streamed::placed(pager_windows(), &chunks);
    }
    result
}

/// In place of `xmem_stream_free_single_chunk_q(address, size,
/// is_physical)`: the layer is told that a physical chunk stops being
/// final, then the function gives it back (from then on it can be handed
/// out again).
extern "system" fn chunk_released(address: u64, size: u64, is_physical: u64) -> u64 {
    // SAFETY: the function as it was, three arguments.
    let original: extern "system" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(STREAMED[1].load(Ordering::Acquire)) };
    // A byte, in the low byte of its register.
    if is_physical & 0xff != 0 && victory_hle::streamed::listening() {
        victory_hle::streamed::released(pager_windows(), address as usize, size as usize, victory_hle::streamed::Release::Chunk);
    }
    original(address, size, is_physical)
}

/// In place of `xmem_resource_map_release_q(manager, map)`: the layer is
/// told of the map's physical chunks that go back other than through
/// `xmem_stream_free_single_chunk_q` (tiny ones; all of a map with a page
/// count), then the function releases the map.
extern "system" fn map_released(manager: usize, map: *const u8) -> u64 {
    // SAFETY: the function as it was, two arguments.
    let original: extern "system" fn(usize, *const u8) -> u64 = unsafe { std::mem::transmute(STREAMED[2].load(Ordering::Acquire)) };
    if !map.is_null() && victory_hle::streamed::listening() {
        let c = &victory_game::hooks::STREAMED_CHUNKS;
        // SAFETY: the map the title passed, alive until the function runs.
        let (whole, chunks) = unsafe { (map.add(c.map_pages_at).cast::<u16>().read_unaligned() != 0, physical_chunks(map)) };
        let windows = pager_windows();
        for (address, size) in chunks {
            if address != 0 && (whole || size < c.tiny_below) {
                victory_hle::streamed::released(windows, address, size, victory_hle::streamed::Release::InMap);
            }
        }
    }
    original(manager, map)
}

/// Detours the streaming pager's placement and releases of chunks in the
/// image at `base`, so that the layer counts what it does inside the
/// ranges the title holds final (`VICTORY_STREAMED_FINALS=1`; off by
/// default). The layer is told nothing unless all three are placed; if the
/// placement's detour is not placed, none is.
///
/// # Safety
/// `base` is the title's mapped image and none of its code has run.
pub unsafe fn streamed_finals(base: usize) {
    if !std::env::var_os("VICTORY_STREAMED_FINALS").is_some_and(|v| v == "1") {
        return;
    }
    let c = &victory_game::hooks::STREAMED_CHUNKS;
    for (slot, rva) in WINDOW_GLOBALS.iter().zip([c.window_a, c.window_size, c.window_b]) {
        slot.store(base + rva, Ordering::Relaxed);
    }
    let detours = [
        ("xmem_pager_writeback_ranges_if_unaliased_q", &c.place, chunks_placed as *const () as usize),
        ("xmem_stream_free_single_chunk_q", &c.release, chunk_released as *const () as usize),
        ("xmem_resource_map_release_q", &c.release_map, map_released as *const () as usize),
    ];
    for ((name, f, hook), original) in detours.into_iter().zip(&STREAMED) {
        // SAFETY: by this function's contract.
        match unsafe { victory_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => println!("hook: {name} at title+{:#x} (streamed finals)", f.rva),
            Err(e) => {
                println!("hook: {name} at title+{:#x} not placed: {e}; no streamed chunk is counted (streamed finals)", f.rva);
                return;
            }
        }
    }
    victory_hle::streamed::listen();
}
