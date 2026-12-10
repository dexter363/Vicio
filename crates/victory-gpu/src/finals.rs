//! Final ranges of title memory: bytes the title said, through one of its
//! own calls, it will not write until a later call of its own says
//! otherwise. This module holds the registry of them and counts what the
//! layer does inside them; no copy is skipped for a final range.
//!
//! [`Class::Streamed`] (`crate::streamed`): a streamed resource's physical
//! chunks, from their placement to their release. A final range has a
//! generation no other range has had; a placement over a final range
//! replaces it and a release ends it.
//!
//! Counted per frame-rate line ([`log`]): the bytes host-copy refreshes read
//! from title memory inside final ranges ([`read`]), the write faults on
//! guarded blocks there ([`faulted`]), and the check of the title's
//! statement (`check`): a range's title bytes are checksummed when it
//! becomes final and again at its release.
//!
//! Nothing here runs until the front end has placed its detours
//! (`VICTORY_STREAMED_FINALS=1`, [`listen`]); until then each entry point
//! costs one atomic load.
//!
//! From larp's `larp-gpu/src/finals.rs` (GPL-3.0-or-later).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, RwLock};

static ON: AtomicBool = AtomicBool::new(false);

/// Whether final ranges are kept and counted.
#[inline]
pub(crate) fn on() -> bool {
    ON.load(Relaxed)
}

/// The front end's detours are placed: ranges are kept from now on.
pub(crate) fn listen() {
    ON.store(true, Relaxed);
}

/// The classes of final ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Class {
    /// A streamed resource's physical chunk (`crate::streamed`).
    Streamed = 0,
}

/// A final range: title addresses `[start, end)` (for a streamed chunk the
/// address the GPU is given).
pub(crate) struct Final {
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// No other range has had it.
    pub(crate) generation: u64,
    pub(crate) class: Class,
    /// Where the class's title calls name it: a streamed chunk's address in
    /// window A.
    pub(crate) origin: usize,
    /// The checksum of its title bytes when it became final, if taken.
    sum: Option<u64>,
}

/// Final ranges by start; they never overlap. Nothing reads title memory
/// with this lock held.
static FINALS: RwLock<BTreeMap<usize, Arc<Final>>> = RwLock::new(BTreeMap::new());
/// The lowest start and highest end any final range had (never narrowed):
/// most ranges asked about lie outside, and are answered without a lock.
static SPAN: [AtomicUsize; 2] = [AtomicUsize::new(usize::MAX), AtomicUsize::new(0)];
static GENERATION: AtomicU64 = AtomicU64::new(1);

fn finals() -> std::sync::RwLockReadGuard<'static, BTreeMap<usize, Arc<Final>>> {
    FINALS.read().unwrap_or_else(|e| e.into_inner())
}

fn finals_mut() -> std::sync::RwLockWriteGuard<'static, BTreeMap<usize, Arc<Final>>> {
    FINALS.write().unwrap_or_else(|e| e.into_inner())
}

/// Whether `[from, to)` may share a byte with a final range. No lock.
#[inline]
fn touches(from: usize, to: usize) -> bool {
    from < to && from < SPAN[1].load(Relaxed) && to > SPAN[0].load(Relaxed)
}

/// The final ranges sharing a byte with `[from, to)`, in address order.
fn overlapping(map: &BTreeMap<usize, Arc<Final>>, from: usize, to: usize) -> Vec<Arc<Final>> {
    // Ranges do not overlap, so their ends rise with their starts.
    let mut v: Vec<Arc<Final>> =
        map.range(..to).rev().take_while(|(_, f)| f.end > from).map(|(_, f)| f.clone()).collect();
    v.reverse();
    v
}

/// Why final ranges stopped being final.
#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum Ended {
    /// A placement over them.
    Replaced,
    /// `xmem_stream_free_single_chunk_q`.
    Released,
    /// `xmem_resource_map_release_q`: a tiny chunk, or a map going back
    /// whole.
    ReleasedInMap,
}

/// The counts of a frame-rate line.
pub(crate) mod counts {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    /// Placements told, ranges made final by them, and their bytes.
    pub(crate) const PLACEMENTS: usize = 0;
    pub(crate) const MADE: usize = 1;
    pub(crate) const MADE_BYTES: usize = 2;
    /// Releases told.
    pub(crate) const RELEASES: usize = 3;
    /// Ranges ended, by [`super::Ended`] (three).
    pub(crate) const ENDED: usize = 4;
    /// Bytes refreshes read inside final ranges, by reason (three): never
    /// copied before, reported written, not watched.
    pub(crate) const READ: usize = 7;
    /// Write faults on guarded blocks at an address inside a final range:
    /// at the address kept, and at a window-A address whose window-B
    /// address is kept.
    pub(crate) const FAULTS: usize = 10;
    /// Such faults not looked up: the registry was being changed.
    pub(crate) const FAULTS_NOT_ASKED: usize = 12;
    /// Ranges checksummed again, and the bytes read for checksums in all.
    pub(crate) const CHECKS: usize = 13;
    pub(crate) const CHECK_BYTES: usize = 14;
    pub(crate) const N: usize = 15;

    static FRAME: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
    /// Final ranges now and their bytes.
    pub(super) static NOW: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    /// Since the start: ranges whose title bytes changed while final, and
    /// ranges whose bytes could not be read for a checksum.
    pub(super) static EVER: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    pub(super) const EVER_CHANGED: usize = 0;
    pub(super) const EVER_UNREADABLE: usize = 1;

    pub(crate) fn add(what: usize, n: u64) {
        FRAME[what].fetch_add(n, Relaxed);
    }

    pub(super) fn take() -> [u64; N] {
        std::array::from_fn(|i| FRAME[i].swap(0, Relaxed))
    }
}

/// Takes the final ranges sharing a byte with `[from, to)` out of the
/// registry and counts them under `why`.
fn end_in(map: &mut BTreeMap<usize, Arc<Final>>, from: usize, to: usize, why: Ended) {
    for f in overlapping(map, from, to) {
        map.remove(&f.start);
        counts::NOW[0].fetch_sub(1, Relaxed);
        counts::NOW[1].fetch_sub((f.end - f.start) as u64, Relaxed);
        counts::add(counts::ENDED + why as usize, 1);
    }
}

/// Ends the final ranges sharing a byte with `[from, to)` for a release of
/// the title's, counted under `why`; the write lock only if there are any.
/// Their bytes are still the title's here, and are checked first.
pub(crate) fn end(from: usize, to: usize, why: Ended) {
    if !touches(from, to) {
        return;
    }
    let over = overlapping(&finals(), from, to);
    if over.is_empty() {
        return;
    }
    for f in &over {
        check::again(f);
    }
    end_in(&mut finals_mut(), from, to, why);
}

/// `[start, end)` is final from now on, of `class`, with a new generation,
/// in place of any final range it overlaps. Returns the range's generation.
pub(crate) fn make(class: Class, start: usize, end: usize, origin: usize) -> u64 {
    let generation = GENERATION.fetch_add(1, Relaxed);
    let sum = check::sum(origin, end - start);
    let mut map = finals_mut();
    end_in(&mut map, start, end, Ended::Replaced);
    counts::add(counts::MADE, 1);
    counts::add(counts::MADE_BYTES, (end - start) as u64);
    counts::NOW[0].fetch_add(1, Relaxed);
    counts::NOW[1].fetch_add((end - start) as u64, Relaxed);
    map.insert(start, Arc::new(Final { start, end, generation, class, origin, sum }));
    SPAN[0].fetch_min(start, Relaxed);
    SPAN[1].fetch_max(end, Relaxed);
    generation
}

/// The bytes of `[from, to)` inside final ranges.
fn inside(from: usize, to: usize) -> u64 {
    if !touches(from, to) {
        return 0;
    }
    let map = finals();
    map.range(..to).rev().take_while(|(_, f)| f.end > from).map(|(_, f)| (f.end.min(to) - f.start.max(from)) as u64).sum()
}

/// A refresh of a host copy is about to read title memory `[from, to)`:
/// `reason` 0 for pages never copied before, 1 for pages reported written,
/// 2 for memory that is not watched. The bytes of it inside final ranges
/// are counted; addresses in the pager's window A are found at their
/// window-B address too.
#[inline]
pub(crate) fn read(from: usize, to: usize, reason: usize) {
    if on() {
        count_read(from, to, reason);
    }
}

fn count_read(from: usize, to: usize, reason: usize) {
    if from >= to {
        return;
    }
    let mut bytes = inside(from, to);
    if let Some(bound) = crate::streamed::alias(from) {
        bytes += inside(bound, bound.saturating_add(to - from));
    }
    if bytes != 0 {
        counts::add(counts::READ + reason.min(2), bytes);
    }
}

/// A write fault on a guarded block at `at` (the fault handler, with
/// [`on`] true): counted if `at` lies in a final range. It neither waits
/// for the registry nor allocates.
pub(crate) fn faulted(at: usize) {
    let hit = |at: usize| -> Option<bool> {
        if !touches(at, at.saturating_add(1)) {
            return Some(false);
        }
        let map = FINALS.try_read().ok()?;
        Some(map.range(..=at).next_back().is_some_and(|(_, f)| f.end > at))
    };
    let what = match hit(at) {
        Some(true) => counts::FAULTS,
        Some(false) => match crate::streamed::alias(at).map(hit) {
            Some(Some(true)) => counts::FAULTS + 1,
            Some(None) => counts::FAULTS_NOT_ASKED,
            _ => return,
        },
        None => counts::FAULTS_NOT_ASKED,
    };
    counts::add(what, 1);
}

/// The check of the title's statement (`VICTORY_STREAMED_FINALS_CHECK=0`
/// turns it off): whether a final range's title bytes at its release are
/// those it had when it became final. A write of the layer's own into a
/// final range (a storage read, a copy-back) is counted as a change too.
mod check {
    use std::sync::OnceLock;
    use std::sync::atomic::Ordering::Relaxed;

    use super::{Final, counts};

    fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| {
            std::env::var_os("VICTORY_STREAMED_FINALS_CHECK").is_none_or(|v| v != "0") && crate::safecopy::on()
        })
    }

    /// The checksum of title memory `[at, at + len)`; `None` if the check
    /// is off or a page of it cannot be read.
    pub(super) fn sum(at: usize, len: usize) -> Option<u64> {
        const PIECE: usize = 0x1_0000;
        thread_local! {
            static SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        if !on() {
            return None;
        }
        SCRATCH.with(|s| {
            let mut s = s.borrow_mut();
            s.resize(PIECE, 0);
            let mut hasher = blake3::Hasher::new();
            let mut done = 0;
            while done < len {
                let n = (len - done).min(PIECE);
                // SAFETY: the scratch is ours and `n` bytes long at least; a
                // source page that is not there fails the copy.
                if !unsafe { crate::safecopy::copy(s.as_mut_ptr(), (at + done) as *const u8, n) } {
                    counts::EVER[counts::EVER_UNREADABLE].fetch_add(1, Relaxed);
                    return None;
                }
                hasher.update(&s[..n]);
                done += n;
            }
            counts::add(counts::CHECK_BYTES, len as u64);
            let mut first = [0u8; 8];
            first.copy_from_slice(&hasher.finalize().as_bytes()[..8]);
            Some(u64::from_le_bytes(first))
        })
    }

    /// `f`'s title bytes are checksummed again and held against the first.
    pub(super) fn again(f: &Final) {
        let Some(first) = f.sum else {
            return;
        };
        counts::add(counts::CHECKS, 1);
        let Some(now) = sum(f.origin, f.end - f.start) else {
            return;
        };
        // A range another thread replaced meanwhile says nothing: what was
        // read may be the next owner's bytes.
        if now == first || !super::finals().get(&f.start).is_some_and(|g| g.generation == f.generation) {
            return;
        }
        let n = counts::EVER[counts::EVER_CHANGED].fetch_add(1, Relaxed) + 1;
        if n <= 32 {
            tracing::info!(
                target: "stats",
                address = format_args!("{:#x}", f.start),
                title_address = format_args!("{:#x}", f.origin),
                size = f.end - f.start,
                class = ?f.class,
                generation = f.generation,
                ranges_so_far = n,
                "streamed.finals.changed"
            );
        }
    }
}

/// The frame-rate line's counts of final ranges, per frame over `frames`.
pub(crate) fn log(frames: f64) {
    if !on() {
        return;
    }
    use counts::*;
    let c = take();
    let r2 = |v: f64| (v * 100.0).round() / 100.0;
    let per = |i: usize| r2(c[i] as f64 / frames);
    let mb = |i: usize| r2(c[i] as f64 / 1e6 / frames);
    tracing::info!(
        target: "stats",
        placements = per(PLACEMENTS),
        chunks = per(MADE),
        placed_mb = mb(MADE_BYTES),
        releases = per(RELEASES),
        ended_replaced = per(ENDED + Ended::Replaced as usize),
        ended_released = per(ENDED + Ended::Released as usize),
        ended_in_map = per(ENDED + Ended::ReleasedInMap as usize),
        final_ranges = NOW[0].load(Relaxed),
        final_mb = r2(NOW[1].load(Relaxed) as f64 / 1e6),
        read_first_mb = mb(READ),
        read_written_mb = mb(READ + 1),
        read_unwatched_mb = mb(READ + 2),
        faults = per(FAULTS),
        faults_window_a = per(FAULTS + 1),
        faults_not_asked = per(FAULTS_NOT_ASKED),
        checked = per(CHECKS),
        check_mb = mb(CHECK_BYTES),
        changed_ever = EVER[EVER_CHANGED].load(Relaxed),
        unreadable_ever = EVER[EVER_UNREADABLE].load(Relaxed),
        "streamed.finals"
    );
}
