//! The title's statements that a range of its graphics heap is written,
//! watched against what the title really writes there
//! (`VICTORY_HEAP_FEED=1`; off unless set). The front end's detours on the
//! functions that write the heap announce each range ([`written`]); the
//! write faults on guarded blocks are logged ([`faulted`]) and judged against
//! the announcements. Nothing here changes what is guarded or copied.
//!
//! Announced 4 KiB pages are kept in bitmaps over the low 4 GiB, where the
//! heap's 32-bit reservations lie, one per epoch; an epoch ends at each title
//! present ([`presented`]). A function faults while it writes and announces
//! after it returns, so the faults of an epoch are judged at the end of the
//! next one: a fault is covered when an announcement of its epoch, the one
//! before or the one after touched its page.
//!
//! From larp's `larp-gpu/src/heapfeed.rs` (GPL-3.0-or-later).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// What the title's announcement was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A cache write-back of cached heap memory.
    WriteBack,
    /// The frame heaps' flip: what was allocated after the write-back job.
    Flip,
    /// A transient page released.
    TransientRelease,
    /// A kept transient page at a kick, up to its cursor.
    TransientKick,
    /// A transient page its context retired and still holds, at the enqueue
    /// of lists that read it.
    TransientRetired,
    /// The material constants pool.
    Material,
    /// The record pool.
    RecordPool,
    /// The instance lists a view's finish job fills (frame heap 5).
    InstanceLists,
    /// A drawpacket item's draw record.
    DrawRecord,
    /// The free list's link in a freed view slot's record.
    ViewSlotFree,
}

const EVENTS: usize = 10;

/// What the detours saw that the reading of the title's code says does not
/// happen: a page walk stopped at its bound, a page or cursor outside the
/// transient pool, a page's mark of an earlier lifetime, and bytes below the
/// trimmed cursor at the nested enqueue of a kick, of an end of phase and
/// inside an async kick.
#[derive(Clone, Copy, Debug)]
pub enum Odd {
    WalkStopped,
    Outside,
    StaleMark,
    KickBelowTrim,
    EndPhaseBelowTrim,
    AsyncKickAllocated,
}

const ODDS: usize = 6;

static ON: AtomicBool = AtomicBool::new(false);

/// Whether announcements are kept and faults judged.
#[inline]
pub fn on() -> bool {
    ON.load(Relaxed)
}

/// Whether the front end is to place the detours (`VICTORY_HEAP_FEED=1`).
pub fn wanted() -> bool {
    std::env::var_os("VICTORY_HEAP_FEED").is_some_and(|v| v == "1")
}

/// The front end's detours are all placed: announcements are kept from now
/// on.
pub fn listen() {
    ON.store(true, Relaxed);
}

const PAGE: usize = 0x1000;
const SPAN: usize = 1 << 32;
const WORDS: usize = SPAN / PAGE / 64;
/// The faults an epoch's log holds.
const LOG: usize = 1 << 14;

/// The epochs since the first present.
static EPOCH: AtomicU64 = AtomicU64::new(0);
/// The announced pages of epochs `e % 3`.
static ANNOUNCED: [[AtomicU64; WORDS]; 3] = [const { [const { AtomicU64::new(0) }; WORDS] }; 3];
/// The faults of epochs `e % 2`, each the address in the low 32 bits and the
/// writer's site above (`crate::watch::writer_key`), and their count.
static FAULTS: [[AtomicU64; LOG]; 2] = [const { [const { AtomicU64::new(0) }; LOG] }; 2];
static FAULTS_LEN: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// One present at a time ends an epoch.
static ROLL: Mutex<()> = Mutex::new(());

/// Per event announcements and bytes since the last line.
static ANNOUNCES: [AtomicU64; 2 * EVENTS] = [const { AtomicU64::new(0) }; 2 * EVENTS];
/// Since the start, by [`Odd`].
static ODD: [AtomicU64; ODDS] = [const { AtomicU64::new(0) }; ODDS];

/// What was judged since the last line, by the indices below.
static JUDGED: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
const COVERED: usize = 0;
const UNCOVERED: usize = 1;
const PAGES_COVERED: usize = 2;
const PAGES_UNCOVERED: usize = 3;
const ELSEWHERE: usize = 4;
const LOST: usize = 5;
const EPOCHS: usize = 6;
const BEYOND: usize = 7;

/// The sites of the uncovered faults since the last line, and their faults.
static UNCOVERED_SITES: Mutex<Option<HashMap<u64, u64>>> = Mutex::new(None);

/// The title wrote `[address, address + len)` (`event`: what announced it).
/// Called from any title thread.
pub fn written(address: usize, len: usize, event: Event) {
    if len == 0 || !on() {
        return;
    }
    let e = event as usize;
    ANNOUNCES[2 * e].fetch_add(1, Relaxed);
    ANNOUNCES[2 * e + 1].fetch_add(len as u64, Relaxed);
    let end = address.saturating_add(len).min(SPAN);
    if address >= end {
        JUDGED[BEYOND].fetch_add(1, Relaxed);
        return;
    }
    let bits = &ANNOUNCED[(EPOCH.load(Relaxed) % 3) as usize];
    let (mut page, last) = (address / PAGE, (end - 1) / PAGE);
    while page <= last {
        let (word, bit) = (page / 64, page % 64);
        let n = (64 - bit).min(last - page + 1);
        let mask = if n == 64 { u64::MAX } else { ((1u64 << n) - 1) << bit };
        // A load first: most announcements fall on pages set already.
        if bits[word].load(Relaxed) & mask != mask {
            bits[word].fetch_or(mask, Relaxed);
        }
        page += n;
    }
}

/// One of the detours saw `what`, `n` times or bytes.
pub fn odd(what: Odd, n: u64) {
    ODD[what as usize].fetch_add(n, Relaxed);
}

/// A write fault at `at` on a guarded block, by code at `code` with the
/// stack at `stack`: logged for the judgement at the end of the next epoch.
pub(crate) fn faulted(code: usize, stack: usize, at: usize) {
    if at >= SPAN {
        return;
    }
    let site = crate::watch::writer_key(code, stack).unwrap_or(0);
    let entry = at as u64 | (site & 0x7fff_ffff) << 32 | site & 1 << 63;
    let log = (EPOCH.load(Relaxed) & 1) as usize;
    let i = FAULTS_LEN[log].fetch_add(1, Relaxed);
    match FAULTS[log].get(i) {
        Some(slot) => slot.store(entry, Relaxed),
        None => {
            JUDGED[LOST].fetch_add(1, Relaxed);
        }
    }
}

/// The title presented: the faults of the epoch before this one are judged
/// and a new epoch begins.
pub(crate) fn presented() {
    if !on() {
        return;
    }
    let _roll = ROLL.lock().unwrap_or_else(|e| e.into_inner());
    let epoch = EPOCH.load(Relaxed);
    if epoch > 0 {
        judge(epoch);
    }
    for word in &ANNOUNCED[((epoch + 1) % 3) as usize] {
        word.store(0, Relaxed);
    }
    EPOCH.store(epoch + 1, Relaxed);
    JUDGED[EPOCHS].fetch_add(1, Relaxed);
}

/// At the end of `epoch`: the faults of `epoch - 1` against the pages
/// announced in it and in the epochs either side.
fn judge(epoch: u64) {
    let log = ((epoch - 1) & 1) as usize;
    let n = FAULTS_LEN[log].swap(0, Relaxed).min(LOG);
    if n == 0 {
        return;
    }
    let heap = crate::regions::graphics_heap();
    let [a, b, c] = [(epoch + 1) % 3, (epoch + 2) % 3, epoch % 3].map(|i| &ANNOUNCED[i as usize]);
    let mut pages: Vec<(usize, bool)> = Vec::with_capacity(n);
    let mut sites: Vec<u64> = Vec::new();
    let mut elsewhere = 0;
    for slot in &FAULTS[log][..n] {
        let entry = slot.swap(0, Relaxed);
        if entry == 0 {
            continue;
        }
        let at = entry & 0xffff_ffff;
        if !heap.iter().any(|&(start, end)| start <= at && at < end) {
            elsewhere += 1;
            continue;
        }
        let page = at as usize / PAGE;
        let (word, bit) = (page / 64, 1u64 << (page % 64));
        let covered = (a[word].load(Relaxed) | b[word].load(Relaxed) | c[word].load(Relaxed)) & bit != 0;
        if !covered {
            sites.push(entry >> 32 & 0x7fff_ffff | entry & 1 << 63);
        }
        pages.push((page, covered));
    }
    let uncovered = sites.len() as u64;
    JUDGED[COVERED].fetch_add(pages.len() as u64 - uncovered, Relaxed);
    JUDGED[UNCOVERED].fetch_add(uncovered, Relaxed);
    JUDGED[ELSEWHERE].fetch_add(elsewhere, Relaxed);
    pages.sort_unstable();
    pages.dedup();
    let pages_covered = pages.iter().filter(|p| p.1).count() as u64;
    JUDGED[PAGES_COVERED].fetch_add(pages_covered, Relaxed);
    JUDGED[PAGES_UNCOVERED].fetch_add(pages.len() as u64 - pages_covered, Relaxed);
    if !sites.is_empty() {
        let mut all = UNCOVERED_SITES.lock().unwrap_or_else(|e| e.into_inner());
        let all = all.get_or_insert_with(Default::default);
        for site in sites {
            *all.entry(site).or_insert(0) += 1;
        }
    }
}

/// Logs the counts per frame, and the eight sites with the most uncovered
/// faults.
pub(crate) fn log(frames: f64) {
    if !on() {
        return;
    }
    let per = |n: u64| (n as f64 / frames * 10.0).round() / 10.0;
    let a: [u64; 2 * EVENTS] = std::array::from_fn(|i| ANNOUNCES[i].swap(0, Relaxed));
    let kb = |i: usize| (a[2 * i + 1] as f64 / frames / 1e3).round();
    let n = |i: usize| per(a[2 * i]);
    let j: [u64; 8] = std::array::from_fn(|i| JUDGED[i].swap(0, Relaxed));
    let odd: [u64; ODDS] = std::array::from_fn(|i| ODD[i].load(Relaxed));
    tracing::info!(
        target: "stats",
        write_back = n(Event::WriteBack as usize),
        write_back_kb = kb(Event::WriteBack as usize),
        flip = n(Event::Flip as usize),
        flip_kb = kb(Event::Flip as usize),
        transient_release = n(Event::TransientRelease as usize),
        transient_release_kb = kb(Event::TransientRelease as usize),
        transient_kick = n(Event::TransientKick as usize),
        transient_kick_kb = kb(Event::TransientKick as usize),
        transient_retired = n(Event::TransientRetired as usize),
        transient_retired_kb = kb(Event::TransientRetired as usize),
        material = n(Event::Material as usize),
        material_kb = kb(Event::Material as usize),
        record_pool = n(Event::RecordPool as usize),
        record_pool_kb = kb(Event::RecordPool as usize),
        instance_lists = n(Event::InstanceLists as usize),
        instance_lists_kb = kb(Event::InstanceLists as usize),
        draw_record = n(Event::DrawRecord as usize),
        draw_record_kb = kb(Event::DrawRecord as usize),
        view_slot_free = n(Event::ViewSlotFree as usize),
        view_slot_free_kb = kb(Event::ViewSlotFree as usize),
        beyond_4g = per(j[BEYOND]),
        faults_covered = per(j[COVERED]),
        faults_uncovered = per(j[UNCOVERED]),
        pages_covered = per(j[PAGES_COVERED]),
        pages_uncovered = per(j[PAGES_UNCOVERED]),
        faults_elsewhere = per(j[ELSEWHERE]),
        faults_lost = per(j[LOST]),
        epochs = per(j[EPOCHS]),
        walk_stopped_total = odd[Odd::WalkStopped as usize],
        outside_total = odd[Odd::Outside as usize],
        stale_mark_total = odd[Odd::StaleMark as usize],
        kick_below_trim_bytes_total = odd[Odd::KickBelowTrim as usize],
        end_phase_below_trim_bytes_total = odd[Odd::EndPhaseBelowTrim as usize],
        async_kick_bytes_total = odd[Odd::AsyncKickAllocated as usize],
        "heap.feed"
    );
    let Some(sites) = UNCOVERED_SITES.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    let mut all: Vec<(u64, u64)> = sites.into_iter().collect();
    all.sort_by_key(|s| std::cmp::Reverse(s.1));
    let total: u64 = all.iter().map(|s| s.1).sum();
    for (rank, (key, faults)) in all.into_iter().take(8).enumerate() {
        tracing::info!(
            target: "stats",
            rank = rank + 1,
            site = format_args!("{}title+{:#x}", if key >> 63 != 0 { "outside, called from " } else { "" }, key & !(1 << 63)),
            faults = per(faults),
            share = (faults as f64 / total.max(1) as f64 * 1000.0).round() / 1000.0,
            "heap.feed.uncovered"
        );
    }
}