//! The title's reservations of memory, with the labels the title gave them.
//!
//! On the console every reservation says who may touch the memory:
//! `XMemVirtualAlloc`'s flags name the processors that reach it (CPU, GPU or
//! both) and its protection carries, above the host's bits, the GPU's access
//! (none, read-only, read-write), write-combining and coherence. The host has
//! no such bits and `victory_hle` drops them when it makes the reservation;
//! this table keeps them, by address.
//!
//! With `VICTORY_REGION_STATS=1` it also counts, per reservation, what this
//! crate does with the memory: the refreshes asked of its host copies, the
//! bytes read from it for any purpose, and the bytes compared and written
//! back after submissions.
//!
//! From larp's `larp-gpu/src/regions.rs` (GPL-3.0-or-later).

// The write-combined and coherent heap classes and the taken buffers are
// asked by the event-fed upload classes.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// What is counted per reservation.
#[derive(Clone, Copy)]
enum Count {
    /// Refreshes of a host copy whose range starts here.
    Refreshes,
    /// The bytes those refreshes were asked about.
    Asked,
    /// Their time in microseconds.
    RefreshUs,
    /// Bytes those refreshes read from here into the copies.
    Read,
    /// Reads of title memory for any purpose that start here.
    AllReads,
    /// Bytes read from here for any purpose.
    AllRead,
    /// Ranges compared after a submission that start here.
    Compares,
    /// Bytes of here compared after submissions.
    Compared,
    /// Bytes of those written back into title memory.
    WrittenBack,
    /// Bytes a refresh read because their pages were never copied, because the write watch or
    /// the guards said them written, and because the memory is not watched.
    First,
    Again,
    Whole,
}

const COUNTS: usize = 12;

struct Region {
    base: usize,
    len: usize,
    /// The allocation type, XMem flags and protection as the title passed
    /// them.
    kind: u32,
    flags: u64,
    protect: u32,
    counts: [AtomicU64; COUNTS],
}

static REGIONS: RwLock<Vec<Region>> = RwLock::new(Vec::new());
/// The same counts for memory in no reservation.
static OUTSIDE: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// Whether the per-reservation counts are kept (`VICTORY_REGION_STATS=1`).
#[inline]
pub(crate) fn counting() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_REGION_STATS").is_some_and(|v| v == "1"))
}

/// Whether the alias pool's host copies are the only holders of its bytes
/// (`VICTORY_POOL_OWNED=1`; off unless asked for: sky and fog flicker with it).
fn pool_owned() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_POOL_OWNED").is_some_and(|v| v == "1"))
}

/// The title's alias pool is owned by the GPU: its host copies are the
/// only holders of its bytes.
///
/// The pool is the reservation `xmem_aliaspool_reserve_va` makes for the
/// render targets and pass-lifetime buffers of the alias groups; the
/// placer maps the same physical pages under resources whose pass ranges
/// do not overlap. No CPU write or read of a pool resource's bytes is in
/// the title's code, and no resource there gets initial data. Mirrored like
/// other title memory, every copy-back into one resource's range marks the
/// pages of every resource sharing them as written, and the next refresh of
/// each reads them again.
///
/// A host copy of a range wholly in the pool is never refreshed from title
/// memory, and shader writes to it are not snapshotted, compared or put
/// back (`crate::shadow::Shadow::in_pool`).
///
/// How the title reserves its alias pool: `XMemVirtualAlloc(0, size,
/// MEM_RESERVE | 64 KiB pages, 0x23, 0x2404)` (`xmem_aliaspool_reserve_va`
/// 0x145EB1FA0, its only call). Of the title's 23 calls of
/// `XMemVirtualAlloc` no other passes these three.
const POOL: (u32, u64, u32) = (0x2040_2000, 0x23, 0x2404);

/// Who made a range of [`OWNED`] the GPU's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Owner {
    /// An alias pool reservation.
    Pool,
    /// A buffer of the write-combined heap taken from its creation to its
    /// release.
    Taken,
}

/// The ranges the GPU owns, by start: (end, who made it the GPU's). They do
/// not overlap, so the range an address lies in is the last one starting at
/// or below it. The title gives a pool back with `VirtualFree`; its next
/// pool's reservation, or another reservation over its addresses, is what
/// says it is gone ([`reserved`]).
static OWNED: RwLock<BTreeMap<usize, (usize, Owner)>> = RwLock::new(BTreeMap::new());
static ANY_OWNED: AtomicBool = AtomicBool::new(false);
static ANY_TAKEN: AtomicBool = AtomicBool::new(false);

fn owned_map() -> std::sync::RwLockReadGuard<'static, BTreeMap<usize, (usize, Owner)>> {
    OWNED.read().unwrap_or_else(|e| e.into_inner())
}

/// The ranges of `map` sharing a byte with `[at, end)`, highest first.
fn meeting(map: &BTreeMap<usize, (usize, Owner)>, at: usize, end: usize) -> impl Iterator<Item = (usize, usize, Owner)> + '_ {
    map.range(..end).rev().take_while(move |(_, v)| v.0 > at).map(|(&s, &(e, o))| (s, e, o))
}

/// How the title reserves its write-combined heap: `XMemVirtualAlloc(0,
/// size, MEM_COMMIT | MEM_RESERVE | 2 MiB pages, 0x283, 0x2404)` (memtype
/// 2, 0x141E1D4D6, its only call). CPU write-combined, GPU read-write
/// memory that the title's buffers with cpu_kind 0/1 are allocated from.
const WC_HEAP: (u32, u64, u32) = (0x2000_3000, 0x283, 0x2404);

/// The console's "GPU coherent" label in a reservation's protection. The
/// title's coherent heaps (memtypes 0, 4 and 5) are made with flags 0x183
/// and protection 0x22004; buffers with cpu_kind 2 or 3 are allocated from
/// them.
const GPU_COHERENT: u32 = 0x2_0000;

/// The console's "GPU execute-read" label in a reservation's protection: on
/// the graphics heap only the transient pool carries it. The GPU never
/// writes such memory.
const GPU_EXECUTE_READ: u32 = 0x8000;

/// The flags of the title's reservations that make up its graphics heap.
const GRAPHICS_HEAP: u64 = 0x27;

/// A class of reservations kept as a short list of ranges.
struct Class {
    ranges: RwLock<Vec<(usize, usize)>>,
    any: AtomicBool,
}

impl Class {
    const fn new() -> Class {
        Class { ranges: RwLock::new(Vec::new()), any: AtomicBool::new(false) }
    }

    fn add(&self, base: usize, len: usize) {
        let mut all = self.ranges.write().unwrap_or_else(|e| e.into_inner());
        if all.iter().any(|&(b, n)| b <= base && base + len <= b + n) {
            return;
        }
        all.push((base, len));
        self.any.store(true, Relaxed);
    }

    /// Whether all of `[at, at + len)` lies in one range; a `len` of 0 asks
    /// about the byte at `at`.
    fn holds(&self, at: usize, len: usize) -> bool {
        if !self.any.load(Relaxed) {
            return false;
        }
        let end = at.saturating_add(len.max(1));
        self.ranges.read().unwrap_or_else(|e| e.into_inner()).iter().any(|&(base, n)| base <= at && end <= base + n)
    }

    /// Whether any of `[at, at + len)` lies in a range.
    fn meets(&self, at: usize, len: usize) -> bool {
        if !self.any.load(Relaxed) {
            return false;
        }
        let end = at.saturating_add(len.max(1));
        self.ranges.read().unwrap_or_else(|e| e.into_inner()).iter().any(|&(base, n)| base < end && at < base + n)
    }
}

static WC_HEAPS: Class = Class::new();
static COHERENT: Class = Class::new();
/// The title's heaps committed at their reservation (the write-combined
/// heap and the coherent heaps): readable for the run.
static COMMITTED: Class = Class::new();

/// Whether all of `[at, at + len)` lies in the write-combined heap.
pub(crate) fn in_wc_heap(at: usize, len: usize) -> bool {
    WC_HEAPS.holds(at, len)
}

/// Whether any of `[at, at + len)` lies in the write-combined heap.
pub(crate) fn meets_wc_heap(at: usize, len: usize) -> bool {
    WC_HEAPS.meets(at, len)
}

/// Whether all of `[at, at + len)` lies in one reservation labelled GPU
/// coherent.
pub(crate) fn in_coherent(at: usize, len: usize) -> bool {
    COHERENT.holds(at, len)
}

/// Whether all of `[at, at + len)` lies in one of the title's heaps
/// committed at their reservation.
pub(crate) fn in_committed_heap(at: usize, len: usize) -> bool {
    COMMITTED.holds(at, len)
}

/// Whether all of `[at, at + len)` is memory the GPU owns; a `len` of 0
/// asks about the byte at `at`.
pub(crate) fn owned(at: usize, len: usize) -> bool {
    if !ANY_OWNED.load(Relaxed) {
        return false;
    }
    let end = at.saturating_add(len.max(1));
    owned_map().range(..=at).next_back().is_some_and(|(_, v)| end <= v.0)
}

/// Whether any of `[at, at + len)` is memory the GPU owns.
pub(crate) fn touches_owned(at: usize, len: usize) -> bool {
    if !ANY_OWNED.load(Relaxed) {
        return false;
    }
    let end = at.saturating_add(len.max(1));
    meeting(&owned_map(), at, end).next().is_some()
}

/// Whether any of `[at, at + len)` lies in a taken buffer.
#[inline]
pub(crate) fn touches_taken(at: usize, len: usize) -> bool {
    if !ANY_TAKEN.load(Relaxed) {
        return false;
    }
    let end = at.saturating_add(len.max(1));
    meeting(&owned_map(), at, end).any(|r| r.2 == Owner::Taken)
}

/// Whether all of `[at, at + len)` lies in one taken buffer.
pub(crate) fn in_taken(at: usize, len: usize) -> bool {
    if !ANY_TAKEN.load(Relaxed) {
        return false;
    }
    let end = at.saturating_add(len.max(1));
    owned_map().range(..=at).next_back().is_some_and(|(_, v)| end <= v.0 && v.1 == Owner::Taken)
}

/// The buffer at `[start, start + len)` is the GPU's from now on. False,
/// and nothing changes, if any of it is the GPU's already.
pub(crate) fn take(start: usize, len: usize) -> bool {
    let Some(end) = start.checked_add(len).filter(|_| len > 0) else { return false };
    let mut owned = OWNED.write().unwrap_or_else(|e| e.into_inner());
    if meeting(&owned, start, end).next().is_some() {
        return false;
    }
    owned.insert(start, (end, Owner::Taken));
    ANY_OWNED.store(true, Relaxed);
    ANY_TAKEN.store(true, Relaxed);
    true
}

/// The taken buffer at `start` is no longer the GPU's. False if none was
/// taken there.
pub(crate) fn untake(start: usize) -> bool {
    let mut owned = OWNED.write().unwrap_or_else(|e| e.into_inner());
    let Some(&(_, Owner::Taken)) = owned.get(&start) else { return false };
    owned.remove(&start);
    ANY_OWNED.store(!owned.is_empty(), Relaxed);
    true
}

/// The owned ranges as they change with a reservation of `[base, base +
/// len)`: added if it is the pool's, else, where we chose the address, cut
/// out of the pool's ranges: the pool that held those addresses was given
/// back.
fn own(base: usize, len: usize, kind: u32, flags: u64, protect: u32, title_placed: bool) {
    let pool = (kind, flags, protect) == POOL && pool_owned();
    if title_placed && !pool {
        return;
    }
    let mut owned = OWNED.write().unwrap_or_else(|e| e.into_inner());
    let end = base + len;
    if pool {
        let held = owned.range(..=base).next_back().is_some_and(|(_, v)| end <= v.0);
        if !held {
            // One pool at a time: the title releases the whole pool before
            // it reserves the next.
            owned.retain(|_, v| v.1 != Owner::Pool);
            owned.insert(base, (end, Owner::Pool));
            tracing::info!(
                base = format_args!("{base:#x}"),
                len = format_args!("{len:#x}"),
                "alias pool: its reservation (its memory is the GPU's)"
            );
        }
    } else {
        let cut: Vec<(usize, usize)> = meeting(&owned, base, end).filter(|r| r.2 == Owner::Pool).map(|r| (r.0, r.1)).collect();
        for (b, e) in cut {
            owned.remove(&b);
            if b < base {
                owned.insert(b, (base, Owner::Pool));
            }
            if end < e {
                owned.insert(end, (e, Owner::Pool));
            }
        }
    }
    ANY_OWNED.store(!owned.is_empty(), Relaxed);
}

/// Reservations told since the start ([`reserved`]).
static RESERVED: AtomicU64 = AtomicU64::new(0);

/// The count of reservations told so far.
pub(crate) fn told() -> u64 {
    RESERVED.load(Relaxed)
}

/// The title reserved `[base, base + len)` with these arguments of
/// `XMemVirtualAlloc`. A reservation inside an earlier one (the parts of a
/// placeholder the title split, each with its own protection) is kept beside
/// it: an address belongs to the smallest reservation that holds it.
/// `title_placed`: the title gave the address.
pub fn reserved(base: usize, len: usize, kind: u32, flags: u64, protect: u32, title_placed: bool) {
    if len == 0 {
        return;
    }
    RESERVED.fetch_add(1, Relaxed);
    own(base, len, kind, flags, protect, title_placed);
    let wc = (kind, flags, protect) == WC_HEAP;
    if wc {
        WC_HEAPS.add(base, len);
    }
    if protect & GPU_COHERENT != 0 {
        COHERENT.add(base, len);
    }
    const MEM_COMMIT: u32 = 0x1000;
    const PAGE_READWRITE: u32 = 4;
    if (wc || protect & GPU_COHERENT != 0) && kind & MEM_COMMIT != 0 && protect & 0xff == PAGE_READWRITE {
        COMMITTED.add(base, len);
    }
    tracing::info!(
        target: "stats",
        base = format_args!("{base:#x}"),
        len = format_args!("{len:#x}"),
        kind = format_args!("{kind:#x}"),
        flags = format_args!("{flags:#x}"),
        protect = format_args!("{protect:#x}"),
        labels = %words(flags, protect),
        "regions.reserved"
    );
    let mut regions = REGIONS.write().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = regions.iter_mut().find(|r| r.base == base && r.len == len) {
        (r.kind, r.flags, r.protect) = (kind, flags, protect);
        return;
    }
    regions.push(Region { base, len, kind, flags, protect, counts: [const { AtomicU64::new(0) }; COUNTS] });
}

fn smallest(regions: &[Region], at: usize) -> Option<&Region> {
    regions.iter().filter(|r| r.base <= at && at - r.base < r.len).min_by_key(|r| r.len)
}

/// The counters of the reservation `at` lies in, and where the next border
/// of any reservation above `at` is.
fn counters(regions: &[Region], at: usize) -> (&[AtomicU64; COUNTS], usize) {
    let border = regions.iter().flat_map(|r| [r.base, r.base + r.len]).filter(|&b| b > at).min().unwrap_or(usize::MAX);
    (smallest(regions, at).map_or(&OUTSIDE, |r| &r.counts), border)
}

/// One event at `from` with `bytes[from..to)` split at the borders of the
/// reservations.
fn count(from: usize, to: usize, event: Count, bytes: Count) {
    let regions = REGIONS.read().unwrap_or_else(|e| e.into_inner());
    let mut at = from;
    while at < to {
        let (c, border) = counters(&regions, at);
        if at == from {
            c[event as usize].fetch_add(1, Relaxed);
        }
        let upto = border.min(to);
        c[bytes as usize].fetch_add((upto - at) as u64, Relaxed);
        at = upto;
    }
}

/// Whether all of `[at, at + len)` lies in one reservation labelled GPU
/// execute-read that is the smallest holding each of its bytes.
pub(crate) fn in_execute_read(at: usize, len: usize) -> bool {
    let end = at.saturating_add(len.max(1));
    let regions = REGIONS.read().unwrap_or_else(|e| e.into_inner());
    let Some(holder) = smallest(&regions, at) else {
        return false;
    };
    holder.protect & GPU_EXECUTE_READ != 0
        && end <= holder.base + holder.len
        && !regions.iter().any(|r| r.base > at && r.base < end && r.len < holder.len)
}

/// The title's graphics heap as runs of addresses `[start, end)`, in order,
/// reservations that touch joined.
pub(crate) fn graphics_heap() -> Vec<(u64, u64)> {
    let mut all: Vec<(usize, usize)> = {
        let regions = REGIONS.read().unwrap_or_else(|e| e.into_inner());
        regions.iter().filter(|r| r.flags == GRAPHICS_HEAP).map(|r| (r.base, r.len)).collect()
    };
    all.sort_unstable();
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for (base, len) in all {
        let (start, end) = (base as u64, (base + len) as u64);
        match runs.last_mut() {
            Some(run) if start <= run.1 => run.1 = run.1.max(end),
            _ => runs.push((start, end)),
        }
    }
    runs
}

/// Whether `[at, end)` lies in the title's graphics heap.
pub(crate) fn in_graphics_heap(at: usize, end: usize) -> bool {
    graphics_heap().iter().any(|&(a, b)| a <= at as u64 && end as u64 <= b)
}

/// A refresh of a host copy was asked about title memory `[from, from +
/// len)`, read `read` bytes of it and took `us` ([`counting`]).
pub(crate) fn refreshed(from: usize, len: usize, read: usize, us: u64) {
    count(from, from + len, Count::Refreshes, Count::Asked);
    let regions = REGIONS.read().unwrap_or_else(|e| e.into_inner());
    let c = counters(&regions, from).0;
    c[Count::RefreshUs as usize].fetch_add(us, Relaxed);
    c[Count::Read as usize].fetch_add(read as u64, Relaxed);
}

/// A refresh reads `[from, to)`: pages never copied (`why` 0), pages said written (1), or
/// memory that is not watched (2).
#[inline]
pub(crate) fn why(from: usize, to: usize, why: usize) {
    if !counting() || from >= to {
        return;
    }
    let regions = REGIONS.read().unwrap_or_else(|e| e.into_inner());
    let mut at = from;
    while at < to {
        let (c, border) = counters(&regions, at);
        let upto = border.min(to);
        c[Count::First as usize + why.min(2)].fetch_add((upto - at) as u64, Relaxed);
        at = upto;
    }
}

/// Since the last line: reads of title memory that touch memory the GPU
/// owns, and their bytes. What is read there is not what the card holds.
static STALE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The ranges of memory the GPU owns that the layer read in title memory, joined where they touch:
/// what shaders write there has a CPU reader ([`layer_reads`]).
static LAYER_READS: RwLock<Vec<(usize, usize)>> = RwLock::new(Vec::new());
static ANY_LAYER_READS: AtomicBool = AtomicBool::new(false);

#[cold]
fn layer_read(from: usize, len: usize) {
    let end = from + len;
    if LAYER_READS.read().unwrap_or_else(|e| e.into_inner()).iter().any(|&(a, b)| a <= from && end <= b) {
        return;
    }
    let mut all = LAYER_READS.write().unwrap_or_else(|e| e.into_inner());
    let (mut a, mut b) = (from, end);
    all.retain(|&(x, y)| {
        let meets = x <= b && a <= y;
        if meets {
            (a, b) = (a.min(x), b.max(y));
        }
        !meets
    });
    all.push((a, b));
    ANY_LAYER_READS.store(true, Relaxed);
    if all.len() <= 32 {
        tracing::info!(
            at = format_args!("{from:#x}"),
            len,
            ranges = all.len(),
            "alias pool: the layer reads title memory here; what shaders write there is put back"
        );
    }
}

/// Whether the layer has read any of `[at, at + len)` in title memory while the GPU owned it.
pub(crate) fn layer_reads(at: usize, len: usize) -> bool {
    if !ANY_LAYER_READS.load(Relaxed) {
        return false;
    }
    let end = at.saturating_add(len.max(1));
    LAYER_READS.read().unwrap_or_else(|e| e.into_inner()).iter().any(|&(a, b)| a < end && at < b)
}

/// `len` bytes at `from` were read by one of the two functions every read
/// of title memory goes through (`crate::host::copy_mapped`, `read_into`).
#[inline]
pub(crate) fn read_any(from: usize, len: usize) {
    if touches_owned(from, len) {
        STALE[0].fetch_add(1, Relaxed);
        STALE[1].fetch_add(len as u64, Relaxed);
        layer_read(from, len);
    }
    if counting() {
        count(from, from + len, Count::AllReads, Count::AllRead);
    }
}

/// Title memory `[from, from + len)` was compared with what shaders left in
/// its host copy after a submission, and `written` bytes of it put back.
#[inline]
pub(crate) fn compared(from: usize, len: usize, written: usize) {
    if !counting() {
        return;
    }
    count(from, from + len, Count::Compares, Count::Compared);
    let regions = REGIONS.read().unwrap_or_else(|e| e.into_inner());
    counters(&regions, from).0[Count::WrittenBack as usize].fetch_add(written as u64, Relaxed);
}

/// Since the last line, in memory the GPU owns: refreshes of its host
/// copies asked for and not made, their bytes; shader writes declared on
/// them and not compared or put back, their bytes.
static KEPT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A refresh of a host copy of memory the GPU owns was asked for `len`
/// bytes and not made.
#[inline]
pub(crate) fn kept(len: usize) {
    KEPT[0].fetch_add(1, Relaxed);
    KEPT[1].fetch_add(len as u64, Relaxed);
}

/// Shaders of a list may write `len` bytes of a host copy of memory the GPU
/// owns; nothing is snapshotted, compared or put back.
#[inline]
pub(crate) fn unbacked(len: usize) {
    KEPT[2].fetch_add(1, Relaxed);
    KEPT[3].fetch_add(len as u64, Relaxed);
}

/// The console's protection bits in words.
fn words(flags: u64, protect: u32) -> String {
    let mut w = Vec::new();
    w.push(match flags & 3 {
        1 => "CPU only",
        2 => "GPU only",
        3 => "CPU and GPU",
        _ => "neither",
    });
    w.push(match protect & 0xff {
        1 => "CPU no access",
        2 => "CPU read-only",
        4 => "CPU read-write",
        _ => "CPU other",
    });
    for (bit, word) in [
        (0x400, "write-combined"),
        (0x800, "GPU no access"),
        (0x1000, "GPU read-only"),
        (0x2000, "GPU read-write"),
        (0x4000, "GPU execute"),
        (0x8000, "GPU execute-read"),
        (0x1_0000, "GPU execute-read-write"),
        (0x2_0000, "GPU coherent"),
        (0x4_0000, "GPU uncached"),
    ] {
        if protect & bit != 0 {
            w.push(word);
        }
    }
    w.join(", ")
}

/// Logs the counts per frame with the frame-rate line.
pub(crate) fn log(frames: f64) {
    let r1 = |v: f64| (v * 10.0).round() / 10.0;
    if ANY_OWNED.load(Relaxed) {
        let kept: [f64; 4] = std::array::from_fn(|i| KEPT[i].swap(0, Relaxed) as f64 / frames);
        let stale: [f64; 2] = std::array::from_fn(|i| STALE[i].swap(0, Relaxed) as f64 / frames);
        tracing::info!(
            target: "stats",
            refreshes_not_made = r1(kept[0]),
            refresh_mb_not_asked = r1(kept[1] / 1e6),
            writes_not_put_back = r1(kept[2]),
            write_mb_not_compared = r1(kept[3] / 1e6),
            title_memory_reads = r1(stale[0]),
            title_memory_read_mb = r1(stale[1] / 1e6),
            "regions.gpu_owned"
        );
    }
    if !counting() {
        return;
    }
    let regions = REGIONS.read().unwrap_or_else(|e| e.into_inner());
    let take = |c: &[AtomicU64; COUNTS]| -> [f64; COUNTS] { std::array::from_fn(|i| c[i].swap(0, Relaxed) as f64 / frames) };
    let mut rows: Vec<(String, [f64; COUNTS])> = regions
        .iter()
        .map(|r| (format!("{:#x}+{:#x} flags {:#x} protect {:#x}", r.base, r.len, r.flags, r.protect), take(&r.counts)))
        .collect();
    rows.push(("none".to_string(), take(&OUTSIDE)));
    rows.retain(|(_, c)| c.iter().any(|&v| v > 0.0));
    rows.sort_by(|a, b| b.1[Count::AllRead as usize].total_cmp(&a.1[Count::AllRead as usize]));
    for (name, c) in rows {
        let v = |i: Count| c[i as usize];
        tracing::info!(
            target: "stats",
            reservation = %name,
            refreshes = v(Count::Refreshes).round(),
            asked_mb = r1(v(Count::Asked) / 1e6),
            refresh_ms = r1(v(Count::RefreshUs) / 1e3),
            refresh_read_mb = r1(v(Count::Read) / 1e6),
            first_mb = r1(v(Count::First) / 1e6),
            written_mb = r1(v(Count::Again) / 1e6),
            unwatched_mb = r1(v(Count::Whole) / 1e6),
            reads = v(Count::AllReads).round(),
            read_mb = r1(v(Count::AllRead) / 1e6),
            compares = v(Count::Compares).round(),
            compared_mb = r1(v(Count::Compared) / 1e6),
            written_back_mb = r1(v(Count::WrittenBack) / 1e6),
            "regions.by_reservation"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pool_is_owned_until_another_reservation_lies_over_it() {
        if !pool_owned() {
            return;
        }
        let base = 0x7000_0000_0000;
        reserved(base, 0x100_0000, POOL.0, POOL.1, POOL.2, false);
        assert!(owned(base, 0x1_0000));
        assert!(owned(base + 0xff_0000, 0x1_0000));
        assert!(!owned(base + 0xff_0000, 0x2_0000));
        assert!(touches_owned(base - 0x1000, 0x2000));
        assert!(!touches_owned(base - 0x1000, 0x1000));
        reserved(base, 0x1_0000, 0x2000, 3, 4, false);
        assert!(!owned(base, 0x1_0000));
        assert!(owned(base + 0x1_0000, 0x1_0000));
        assert!(take(base, 0x1000));
        assert!(!take(base, 0x1000));
        assert!(in_taken(base, 0x1000) && touches_taken(base + 0xfff, 2));
        assert!(untake(base) && !in_taken(base, 0x1000));
    }

    #[test]
    fn classes_follow_the_labels() {
        let base = 0x7100_0000_0000;
        reserved(base, 0x20_0000, WC_HEAP.0, WC_HEAP.1, WC_HEAP.2, false);
        assert!(in_wc_heap(base, 0x20_0000) && in_committed_heap(base, 1) && !in_coherent(base, 1));
        assert!(meets_wc_heap(base - 1, 2) && !in_wc_heap(base - 1, 2));
        reserved(base + 0x40_0000, 0x20_0000, 0x3000, 0x183, 0x22004, false);
        assert!(in_coherent(base + 0x40_0000, 0x1000) && in_committed_heap(base + 0x40_0000, 0x1000));
        reserved(base + 0x80_0000, 0x10_0000, 0x2000, GRAPHICS_HEAP, 0x8404, false);
        reserved(base + 0x90_0000, 0x10_0000, 0x2000, GRAPHICS_HEAP, 0x2404, false);
        assert!(in_execute_read(base + 0x80_0000, 0x10_0000) && !in_execute_read(base + 0x90_0000, 1));
        assert!(in_graphics_heap(base + 0x80_0000, base + 0xa0_0000));
    }
}
