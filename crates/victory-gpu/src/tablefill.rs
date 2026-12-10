//! Descriptor tables as the title describes them: which slots of the placed
//! heaps a fill wrote, told where the title makes the table.
//!
//! The title's unit is the fill. A flush that needs a table allocates it in
//! the context's transient page, fills it whole in one call
//! (`descriptor_table_fill`, `cctx_descriptor_table_fill_impl`: the table's
//! address and its layout) and binds it in the same call, on the same
//! thread. Nothing writes the table after the fill. The front end detours
//! both fill functions; after the title's own fill each tells the table
//! here ([`filled`]).
//!
//! `crate::descriptor::sync_heaps` finds the records the title changed by
//! write watching and a compare of every record on a changed page. With the
//! detours placed it also counts, of the records it found changed, those a
//! fill told and those nothing told ([`counted`]): what the fills would have
//! to cover before they replace the compare.
//!
//! From larp's `larp-gpu/src/tablefill.rs` (GPL-3.0-or-later).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// Whether the fill detours are placed ([`listen`]).
static LISTENING: AtomicBool = AtomicBool::new(false);

/// Bytes of a view's record in a placed heap.
const RECORD: u64 = 32;

/// The tables filled since the last round and in the round before it, each
/// as `[start, end)` of title addresses. A fill made while a round compares
/// is told in the next one, so a round asks both.
static FILLS: Mutex<[Vec<(u64, u64)>; 2]> = Mutex::new([Vec::new(), Vec::new()]);

/// Since the last line: fills told, their slots; records a round found
/// changed that a fill told, that none told, and of those the ones it made
/// host views for.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The fill detours are placed: fills are kept from now on.
pub fn listen() {
    LISTENING.store(true, Relaxed);
}

/// The title has filled the table at `table` whole, as `layout` lays it
/// out. Called by the front end's detour of each fill function after the
/// function returned, on the thread that filled.
pub fn filled(table: u64, layout: u64) {
    if layout == 0 || table == 0 {
        return;
    }
    // SAFETY: the layout the title's fill has just read, title data: its
    // slot count.
    let slots = u64::from(unsafe { ((layout + 8) as *const u16).read_unaligned() });
    COUNTS[0].fetch_add(1, Relaxed);
    COUNTS[1].fetch_add(slots, Relaxed);
    FILLS.lock().unwrap_or_else(|e| e.into_inner())[0].push((table, table + slots * RECORD));
}

/// A round of `crate::descriptor::sync_heaps` begins: the tables told since
/// the round before the last, by start, for [`told`]. None without the
/// detours.
pub(crate) fn round() -> Option<Vec<(u64, u64)>> {
    if !LISTENING.load(Relaxed) {
        return None;
    }
    let mut fills = FILLS.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::mem::take(&mut fills[0]);
    let mut all = std::mem::replace(&mut fills[1], now.clone());
    drop(fills);
    all.extend(now);
    all.sort_unstable();
    // Each with the highest end up to it: tables may lie in one another.
    let mut high = 0;
    for range in &mut all {
        high = high.max(range.1);
        range.1 = high;
    }
    Some(all)
}

/// Whether a fill of `round`'s told the record at `at`.
pub(crate) fn told(round: &[(u64, u64)], at: u64) -> bool {
    let i = round.partition_point(|&(start, _)| start <= at);
    i > 0 && round[i - 1].1 > at
}

/// A round found `told` changed records that a fill told and `untold` that
/// none told, `made` of which it made host views for.
pub(crate) fn counted(told: u64, untold: u64, made: u64) {
    COUNTS[2].fetch_add(told, Relaxed);
    COUNTS[3].fetch_add(untold, Relaxed);
    COUNTS[4].fetch_add(made, Relaxed);
}

/// Logs the counts per frame with the frame-rate line.
pub(crate) fn log(frames: f64) {
    if !LISTENING.load(Relaxed) {
        return;
    }
    let [fills, slots, told, untold, made] = [0, 1, 2, 3, 4].map(|i| (COUNTS[i].swap(0, Relaxed) as f64 / frames).round());
    tracing::info!(
        target: "stats",
        fills,
        fill_slots = slots,
        changed_told = told,
        changed_untold = untold,
        untold_made = made,
        "descriptor.table_fills"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_told_by_a_table_that_holds_it() {
        let round = vec![(0x1000, 0x1100), (0x1040, 0x1060), (0x2000, 0x2020)];
        let mut high = 0;
        let round: Vec<(u64, u64)> = round.into_iter().map(|(a, b)| { high = high.max(b); (a, high) }).collect();
        assert!(told(&round, 0x1000) && told(&round, 0x10e0) && told(&round, 0x2000));
        assert!(!told(&round, 0xfe0) && !told(&round, 0x1100) && !told(&round, 0x2020));
    }
}
