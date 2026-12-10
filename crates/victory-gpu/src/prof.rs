//! The in-game debugger's timeline: Tracy zones over our stages (every
//! [`crate::timeline::span`]), a frame mark at each of the title's presents
//! and plots of the frame's numbers. Only in a build with the `debugger`
//! feature. The client starts at the title's first present unless
//! `VICTORY_TRACY=0`: the launcher's helper processes, which present nothing,
//! open no socket and exit at once. It listens on localhost only and does not
//! announce itself on the network. Zones are made only while a Tracy viewer is
//! connected.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use tracy_client::Client;

static STARTED: AtomicBool = AtomicBool::new(false);

/// The running client, if the first present started it.
fn client() -> Option<Client> {

    if STARTED.load(Ordering::Relaxed) { Client::running() } else { None }
}

/// Starts the client at the first present unless `VICTORY_TRACY=0`. Load hitches are less than half as many
/// while it runs, even with no viewer connected.
fn start() -> Option<Client> {
    static ASKED: OnceLock<()> = OnceLock::new();
    ASKED.get_or_init(|| { if std::env::var_os("VICTORY_TRACY").is_none_or(|v| v != "0") { start_client(); } });
    client()
}

/// Start on demand from the panel, after the title has a presenter. The play
/// build does not contain this module or open the profiler socket.
pub(crate) fn start_client() {
    Client::start();
    STARTED.store(true, Ordering::Relaxed);
}

pub(crate) fn status() -> &'static str {
    if client().is_none() { "off" } else if Client::is_connected() { "connected / streaming" } else { "waiting for capture client" }
}

pub(crate) fn mark(label: &str) {
    if let Some(client) = client().filter(|_| Client::is_connected()) {
        client.message(&format!("debugger marker: {label}; title frame {}", crate::frame::current()), 0);
    }
}

/// A zone named `name` until it is dropped, while a viewer is connected. Out of line: hot images inline
/// timeline spans and reach the profiler through this symbol.
#[inline(never)]
#[track_caller]
pub(crate) fn zone(name: &'static str) -> Option<Zone> {

    let stage = if STAGES_ON.load(Ordering::Relaxed) {
        let mut s = stages();
        if STAGES_ON.load(Ordering::Relaxed) { Some(s.begin(name, std::time::Instant::now())) } else { None }
    } else { None };
    let location = std::panic::Location::caller();
    let tracy = client().filter(|_| Client::is_connected())
        .map(|c| c.span_alloc(Some(name), name, location.file(), location.line(), 0));
    if stage.is_none() && tracy.is_none() { return None; }
    Some(Zone { _tracy: tracy, stage })
}

/// The title's present is over: a frame ends.
pub(crate) fn frame() {

    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let Some(client) = start() else {
        return;
    };

    static CONNECTED: AtomicBool = AtomicBool::new(false);
    let connected = Client::is_connected();
    if connected && !CONNECTED.swap(connected, Ordering::Relaxed) {
        let label = std::env::var("VICTORY_RUN_LABEL").unwrap_or_else(|_| "unlabelled".into());
        let build = std::env::var("VICTORY_BUILD_STAMP").unwrap_or_else(|_| "unknown".into());
        client.message(&format!("capture connected: label={label}; build={build}; title frame {}", crate::frame::current()), 0);
    }
    if !connected { CONNECTED.store(false, Ordering::Relaxed); }
    client.frame_mark();
    if connected {
        client.plot(tracy_client::plot_name!("title frame token"), crate::frame::current() as f64);
        client.plot(tracy_client::plot_name!("pipelines queued"), crate::pipeline::making() as f64);
        client.plot(tracy_client::plot_name!("dropped draws total"), crate::draw::dropped_now() as f64);
        client.plot(tracy_client::plot_name!("draws total"), crate::draw::drawn() as f64);
    }
    let now = std::time::Instant::now();
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace(now);
    match last {
        Some(last) => client.plot(tracy_client::plot_name!("frame ms"), (now - last).as_secs_f64() * 1000.0),
        None => tracing::info!("Tracy client running (VICTORY_TRACY=0 stops it): first frame marked, a viewer on this machine can connect"),
    }
}


/// Inclusive thread time: nested spans overlap, so rows must never be summed
/// into a frame time. Running spans are split at each sample boundary.
static STAGES_ON: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct Stages {
    next: u64,
    active: std::collections::HashMap<u64, (&'static str, std::time::Instant)>,
    finished: std::collections::HashMap<&'static str, f32>,
}

impl Stages {
    fn begin(&mut self, name: &'static str, now: std::time::Instant) -> u64 {
        self.next += 1;
        self.active.insert(self.next, (name, now));
        self.next
    }

    fn end(&mut self, id: u64, now: std::time::Instant) {
        if let Some((name, began)) = self.active.remove(&id) {
            *self.finished.entry(name).or_default() += now.duration_since(began).as_secs_f32() * 1000.0;
        }
    }

    fn take(&mut self, now: std::time::Instant) -> Vec<(&'static str, f32)> {
        for (name, began) in self.active.values_mut() {
            *self.finished.entry(name).or_default() += now.duration_since(*began).as_secs_f32() * 1000.0;
            *began = now;
        }
        self.finished.drain().collect()
    }
}

fn stages() -> std::sync::MutexGuard<'static, Stages> {
    static STAGES: OnceLock<std::sync::Mutex<Stages>> = OnceLock::new();
    STAGES.get_or_init(|| std::sync::Mutex::new(Stages::default())).lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) struct Zone {
    _tracy: Option<tracy_client::Span>,
    stage: Option<u64>,
}

impl Drop for Zone {
    #[inline(never)]
    fn drop(&mut self) {
        if let Some(id) = self.stage {
            let mut s = stages();
            s.end(id, std::time::Instant::now());
        }
    }
}

pub(crate) fn stages_on(on: bool) {
    if STAGES_ON.load(Ordering::Relaxed) != on {
        let mut s = stages();
        STAGES_ON.store(on, Ordering::Relaxed);
        s.active.clear();
        s.finished.clear();
    }
}

pub(crate) fn stages_take() -> Vec<(&'static str, f32)> {
    let mut s = stages();
    s.take(std::time::Instant::now())
}

/// What one title buffer (or one region of the title's shared heap) sent into its copy in card memory:
/// total bytes, submissions it sent in, and how often it was among the three largest of a submission of
/// 4 MB or more.
#[derive(Clone, Copy, Default)]
pub(crate) struct Hot {
    pub(crate) size: u64,
    pub(crate) bytes: u64,
    pub(crate) sends: u64,
    pub(crate) big: u64,
    pub(crate) last_frame: u64,
}

/// What a [`Hot`] row's part number names (keys: buffer start, part).
pub(crate) const PARTS: [&str; 4] = ["buffer", "shared heap: frame ring", "shared heap: first pool", "shared heap: second pool"];

static HOT: std::sync::Mutex<std::collections::BTreeMap<(u64, u8), Hot>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

pub(crate) fn hot() -> Vec<((u64, u8), Hot)> {
    HOT.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, v)| (*k, *v)).collect()
}

pub(crate) fn hot_clear() {
    HOT.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// What refreshes took from title memory into one buffer's copy (or one region of the shared heap): bytes,
/// time, calls. `kind`: 0 copy in shared memory, 1 CPU side of a copy in
/// card memory, 2 card memory the CPU maps.
#[derive(Clone, Copy, Default)]
pub(crate) struct Copied {
    pub(crate) size: u64,
    pub(crate) bytes: u64,
    pub(crate) ns: u64,
    pub(crate) calls: u64,
    pub(crate) kind: u8,
    /// Whether its title memory could be opened as a host heap (`crate::inplace::openable`).
    pub(crate) open: bool,
}

static COPIED: std::sync::Mutex<std::collections::BTreeMap<(u64, u8), Copied>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

pub(crate) fn copied() -> Vec<((u64, u8), Copied)> {
    COPIED.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, v)| (*k, *v)).collect()
}

pub(crate) fn copied_clear() {
    COPIED.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// A refresh of the copy of the buffer at `start` (`size` bytes) from offset `from` that took `bytes` from
/// title memory in `ns`, counted into [`COPIED`]; the shared heap's split at its pools' starts.
pub(crate) fn host_copy(start: u64, size: u64, from: usize, bytes: usize, ns: u64, kind: u8) {

    let [heap, pool_d, pool_e] = crate::shadow::shared_heap();
    let from = from as u64;
    let (part, len) = if heap != 0 && start == heap && pool_d > heap && pool_e > pool_d && pool_e - heap < size {
        let cuts = [0, pool_d - heap, pool_e - heap, size];
        let part = (0..3).find(|&p| from < cuts[p + 1]).unwrap_or(2);
        (part as u8 + 1, cuts[part + 1] - cuts[part])
    } else {
        (0, size)
    };
    let mut copied = COPIED.lock().unwrap_or_else(|e| e.into_inner());
    let row = copied.entry((start, part)).or_insert_with(|| Copied { open: crate::inplace::openable(start, size), ..Default::default() });
    row.size = len;
    row.bytes += bytes as u64;
    row.ns += ns;
    row.calls += 1;
    row.kind = kind;
}

/// Time in a submission's steps by kind, from one step's start to the next's (what a step sets off, a
/// flush of refreshes among it, counts with it), and steps; `STEP_KINDS` names them.
pub(crate) const STEP_KINDS: [&str; 9] = ["copy", "fill", "refresh", "run", "host", "gpu write", "texture", "plane", "placed"];
pub(crate) static STEP_NS: [std::sync::atomic::AtomicU64; 9] = [const { std::sync::atomic::AtomicU64::new(0) }; 9];
pub(crate) static STEP_N: [std::sync::atomic::AtomicU64; 9] = [const { std::sync::atomic::AtomicU64::new(0) }; 9];

pub(crate) fn step_time(kind: usize, ns: u64) {
    STEP_NS[kind].fetch_add(ns, Ordering::Relaxed);
    STEP_N[kind].fetch_add(1, Ordering::Relaxed);
}

/// Whether the title's buffer copies and fills are counted by where their ends live ([`step_census`]).
pub(crate) static CENSUS: AtomicBool = AtomicBool::new(true);

/// Where one end of a step lives: no buffer copy of ours, a copy in shared memory, a CPU side sent to card
/// memory, card memory the CPU maps, or the list's own upload memory (a fill's destination).
pub(crate) const PLACES: [&str; 5] = ["none", "shared", "card+cpu", "mapped", "upload"];

/// The title's buffer copies (`fill` false: title memory to title memory) and fills (title memory into a
/// list's upload memory), by (fill, source place, destination place): bytes, steps, and steps by size
/// (under 256 B, 4 KiB, 64 KiB, 1 MiB, larger).
#[derive(Clone, Copy, Default)]
pub(crate) struct Steps {
    pub(crate) bytes: u64,
    pub(crate) n: u64,
    pub(crate) sizes: [u64; 5],
}

static STEPS: std::sync::Mutex<std::collections::BTreeMap<(bool, u8, u8), Steps>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// The copy destinations by buffer start (0: no buffer copy of ours): bytes, steps.
static STEP_DESTINATIONS: std::sync::Mutex<std::collections::BTreeMap<u64, (u64, u64)>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

pub(crate) fn steps() -> (Vec<((bool, u8, u8), Steps)>, Vec<(u64, (u64, u64))>) {
    (
        STEPS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, v)| (*k, *v)).collect(),
        STEP_DESTINATIONS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, v)| (*k, *v)).collect(),
    )
}

pub(crate) fn steps_clear() {
    STEPS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    STEP_DESTINATIONS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

fn place(address: usize, len: usize) -> (u8, u64) {
    match crate::shadow::peek(address as u64, len as u64) {
        None => (0, 0),
        Some(s) if s.is_mapped() => (3, s.span().0),
        Some(s) if s.carded() => (2, s.span().0),
        Some(s) => (1, s.span().0),
    }
}

/// One of the title's buffer copies or fills, as a submission's steps are run, counted into [`STEPS`].
pub(crate) fn step_census(fill: bool, dst: usize, src: usize, len: usize) {

    if !CENSUS.load(Ordering::Relaxed) {
        return;
    }
    let (from, _) = place(src, len);
    let (to, buffer) = if fill { (4, 0) } else { place(dst, len) };
    let size = [256usize, 4 << 10, 64 << 10, 1 << 20].iter().position(|&s| len < s).unwrap_or(4);
    {
        let mut steps = STEPS.lock().unwrap_or_else(|e| e.into_inner());
        let row = steps.entry((fill, from, to)).or_default();
        row.bytes += len as u64;
        row.n += 1;
        row.sizes[size] += 1;
    }
    if !fill {
        let mut destinations = STEP_DESTINATIONS.lock().unwrap_or_else(|e| e.into_inner());
        let row = destinations.entry(buffer).or_default();
        row.0 += len as u64;
        row.1 += 1;
    }
}

/// One submission's upload into copies in card memory, per title buffer, with the ranges (offsets in the
/// copy) each sent: counted into [`HOT`], plotted, and for a large one a message naming the buffers that sent
/// most. The shared heap's ranges are split at its pools' starts.
pub(crate) fn card_upload(dirty: &[(std::sync::Arc<crate::shadow::Shadow>, Vec<(usize, usize)>)]) {

    let [heap, pool_d, pool_e] = crate::shadow::shared_heap();
    let frame = crate::frame::current();
    let mut rows: Vec<((u64, u8), u64, u64)> = Vec::new();
    for (shadow, ranges) in dirty {
        let (start, size) = shadow.span();
        if heap != 0 && start == heap && pool_d > heap && pool_e > pool_d && pool_e - heap < size {
            let cuts = [0, pool_d - heap, pool_e - heap, size];
            for part in 0..3 {
                let (lo, hi) = (cuts[part], cuts[part + 1]);
                let sent: u64 = ranges.iter().map(|&(a, b)| (b as u64).min(hi).saturating_sub((a as u64).max(lo))).sum();
                if sent > 0 {
                    rows.push(((start, part as u8 + 1), hi - lo, sent));
                }
            }
        } else {
            rows.push(((start, 0), size, ranges.iter().map(|&(a, b)| (b - a) as u64).sum()));
        }
    }
    let total: u64 = rows.iter().map(|r| r.2).sum();
    rows.sort_by(|a, b| b.2.cmp(&a.2));
    {
        let mut hot = HOT.lock().unwrap_or_else(|e| e.into_inner());
        for (i, &(key, size, sent)) in rows.iter().enumerate() {
            let row = hot.entry(key).or_default();
            row.size = size;
            row.bytes += sent;
            row.sends += 1;
            row.last_frame = frame;
            if i < 3 && total >= 4 << 20 {
                row.big += 1;
            }
        }
    }

    let Some(client) = client().filter(|_| Client::is_connected()) else {
        return;
    };
    client.plot(tracy_client::plot_name!("card upload MB"), total as f64 / 1e6);
    if total >= 4 << 20 {
        let mut text = format!("card upload {:.1} MB from {} buffers; most:", total as f64 / 1e6, dirty.len());
        for &((start, part), size, sent) in rows.iter().take(3) {
            text.push_str(&format!(" {} 0x{start:x}+0x{size:x} {:.1} MB;", PARTS[part as usize], sent as f64 / 1e6));
        }
        client.message(&text, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn active_spans_are_split_and_completed_spans_count_once() {
        let mut s = Stages::default();
        let t = Instant::now();
        let a = s.begin("wait", t);
        assert_eq!(s.take(t + Duration::from_millis(10)), vec![("wait", 10.0)]);
        s.end(a, t + Duration::from_millis(25));
        assert_eq!(s.take(t + Duration::from_millis(30)), vec![("wait", 15.0)]);
        assert!(s.take(t + Duration::from_millis(40)).is_empty());
    }

    #[test]
    fn disabling_discards_old_spans_without_reusing_their_ids() {
        let mut s = Stages::default();
        let t = Instant::now();
        let old = s.begin("old", t);
        s.active.clear();
        s.finished.clear();
        let new = s.begin("new", t);
        s.end(old, t + Duration::from_millis(20));
        assert_eq!(s.take(t + Duration::from_millis(30)), vec![("new", 30.0)]);
        s.end(new, t + Duration::from_millis(40));
        assert_eq!(s.take(t + Duration::from_millis(50)), vec![("new", 10.0)]);
    }
}
