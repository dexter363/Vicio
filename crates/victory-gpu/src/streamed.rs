//! Streamed resources' physical chunks: written once by the loader, final
//! from their placement to their release. The registry is `crate::finals`
//! (class [`Class::Streamed`]); this module holds what the pager says.
//!
//! **What the title says.** Every streamed resource is placed by its
//! store's place function on the streaming thread, and every place
//! function ends with `xmem_pager_writeback_ranges_if_unaliased_q(map)`.
//! No place function writes a physical chunk, and no code of the title's
//! was found that writes one afterwards. A chunk goes back to the pager
//! through `xmem_stream_free_single_chunk_q(address, size, is_physical)`,
//! or, below 0x801 bytes (a chunk of the tiny slab) and for a map with a
//! page count, through `xmem_resource_map_release_q`, which walks the map's
//! chunks. A freed range can be handed out again at once, also to owners
//! that write it and are never placed.
//!
//! **What is done with it.** The front end detours the three functions
//! (`victory_game::hooks`) and tells this module of each placed physical
//! chunk ([`placed`]) and each released one ([`released`]). A placed
//! chunk's range is final with a new generation; a placement over a final
//! range replaces it and a release ends it. The ranges are counted only
//! (`crate::finals`).
//!
//! **Where the GPU reads a chunk.** The map names a chunk by its address in
//! the pager's CPU window (window A); the title moves an address `x` with
//! `A <= x < A + size` to `x - A + B` in the GPU window (window B). The
//! registry holds ranges at the addresses the GPU is given
//! ([`Windows::bound`]).
//!
//! From larp's `larp-gpu/src/streamed.rs` (GPL-3.0-or-later).

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::finals::{Class, Ended, counts};

/// The pager's windows, as the title's globals hold them at a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Windows {
    /// Window A's base (`xmem_pager_cpu_window_A`).
    pub cpu: usize,
    /// The bytes of each window (`xmem_pager_window_size`).
    pub size: usize,
    /// Window B's base (`xmem_pager_gpu_window_B`).
    pub gpu: usize,
}

impl Windows {
    /// The address the GPU is given for title address `at`: moved from
    /// window A to window B; else itself.
    pub(crate) fn bound(&self, at: usize) -> usize {
        if at >= self.cpu && at - self.cpu < self.size { at - self.cpu + self.gpu } else { at }
    }
}

/// The windows last told ([`placed`], [`released`]).
static WINDOWS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

fn windows() -> Option<Windows> {
    let w = Windows { cpu: WINDOWS[0].load(Relaxed), size: WINDOWS[1].load(Relaxed), gpu: WINDOWS[2].load(Relaxed) };
    (w.size != 0).then_some(w)
}

fn note_windows(w: Windows) {
    if WINDOWS[1].load(Relaxed) == w.size && WINDOWS[0].load(Relaxed) == w.cpu && WINDOWS[2].load(Relaxed) == w.gpu {
        return;
    }
    WINDOWS[0].store(w.cpu, Relaxed);
    WINDOWS[2].store(w.gpu, Relaxed);
    WINDOWS[1].store(w.size, Relaxed);
    tracing::info!(
        target: "stats",
        cpu = format_args!("{:#x}", w.cpu),
        gpu = format_args!("{:#x}", w.gpu),
        size = format_args!("{:#x}", w.size),
        "streamed.windows"
    );
}

/// The window-B address of title address `at` if it lies in window A.
pub(crate) fn alias(at: usize) -> Option<usize> {
    let w = windows()?;
    let bound = w.bound(at);
    (bound != at).then_some(bound)
}

/// The front end's three detours are placed: placements and releases are
/// kept from now on.
pub fn listen() {
    crate::finals::listen();
}

/// Whether placements and releases are kept.
pub fn listening() -> bool {
    crate::finals::on()
}

/// The title placed a resource whose physical chunks are `chunks`
/// (address in window A as its map names it, bytes): each is final from
/// now on, with a new generation, in place of any final range it overlaps.
/// Called by the front end's detour of
/// `xmem_pager_writeback_ranges_if_unaliased_q`, on the thread whose place
/// constructors ran.
pub fn placed(windows: Windows, chunks: &[(usize, usize)]) {
    if !listening() {
        return;
    }
    note_windows(windows);
    counts::add(counts::PLACEMENTS, 1);
    for &(title, size) in chunks {
        if title == 0 || size == 0 {
            continue;
        }
        let start = windows.bound(title);
        let Some(end) = start.checked_add(size) else { continue };
        crate::finals::make(Class::Streamed, start, end, title);
    }
}

/// Which of the title's releases a [`released`] is.
#[derive(Clone, Copy, Debug)]
pub enum Release {
    /// `xmem_stream_free_single_chunk_q` of a physical chunk.
    Chunk,
    /// A physical chunk of a map `xmem_resource_map_release_q` releases
    /// other than through that function.
    InMap,
}

/// The title gives the physical chunk at `title` (window A), `size` bytes,
/// back to the pager: what is final there stops being so. Called before
/// the title's function runs, so before the range can be handed out again.
pub fn released(windows: Windows, title: usize, size: usize, how: Release) {
    if !listening() {
        return;
    }
    note_windows(windows);
    counts::add(counts::RELEASES, 1);
    let start = windows.bound(title);
    crate::finals::end(
        start,
        start.saturating_add(size.max(1)),
        match how {
            Release::Chunk => Ended::Released,
            Release::InMap => Ended::ReleasedInMap,
        },
    );
}
