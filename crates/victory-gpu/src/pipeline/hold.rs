//! `VICTORY_PIPELINE_HOLD=1`: the title's thread is held where it builds its
//! render phases until the pipelines an earlier run drew with are made, and a
//! draw or dispatch whose pipeline is still being made waits for it.
//! `VICTORY_PIPELINE_HOLD=all`: every pipeline the title creates is queued for
//! making at its creation (`super::make::early`), the title's thread is held
//! where it builds its render phases until the queue is empty
//! ([`wait_until_all_made`]), and a draw or dispatch whose pipeline is still
//! being made waits for it ([`waits_for_all`]). The title's watchdog ends the
//! process when its heartbeat has not changed for 30 s, so the heartbeat is
//! changed meanwhile ([`feeder`]).
//!
//! From larp's `larp-gpu/src/pipeline/make.rs` (GPL-3.0-or-later).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// What is asked for: 0 nothing, 1 the pipelines an earlier run drew with
/// (`VICTORY_PIPELINE_HOLD=1`), 2 every pipeline the title creates (`=all`).
fn mode() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VICTORY_PIPELINE_HOLD").as_deref() {
        Ok("1") => 1,
        Ok("all") => 2,
        _ => 0,
    })
}

/// Whether the title is held for pipelines at all.
pub(crate) fn on() -> bool {
    mode() != 0
}

/// Whether every pipeline the title creates is queued at its creation.
pub(crate) fn all() -> bool {
    mode() == 2
}

/// Pipelines the title created, and how many of them differ by key.
static CREATED: AtomicU64 = AtomicU64::new(0);
static DISTINCT: std::sync::Mutex<Option<std::collections::HashSet<u64>>> = std::sync::Mutex::new(None);

/// The title created a pipeline with this key.
pub(crate) fn created(key: &str) {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    CREATED.fetch_add(1, Ordering::Relaxed);
    DISTINCT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(hasher.finish());
}

fn distinct() -> u64 {
    DISTINCT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |keys| keys.len() as u64)
}

/// When the title began to stand in [`wait_until_all_made`], as milliseconds
/// of `crate::host::now_ms` plus one (0: it does not).
static HELD_SINCE: AtomicU64 = AtomicU64::new(0);

/// While the title is held: the pipelines left and the seconds held so far.
pub(crate) fn progress() -> Option<(u64, u64)> {
    let since = HELD_SINCE.load(Ordering::Relaxed);
    (since != 0).then(|| (super::make::waiting(), crate::host::now_ms().saturating_sub(since - 1) / 1000))
}

/// The title's watchdog heartbeat (0: not known).
static HEARTBEAT: AtomicUsize = AtomicUsize::new(0);

/// Title threads waiting for a pipeline now ([`waiting`]).
static IN_WAIT: AtomicU64 = AtomicU64::new(0);

/// Whether the title stands in [`wait_until_all_made`].
static AT_PHASES: AtomicBool = AtomicBool::new(false);

/// The title's watchdog heartbeat is at `at`: an aligned 8-byte value in the
/// title's mapped data that only its watchdog reads, to see whether it changed.
pub(crate) fn feed_watchdog_at(at: usize) {
    HEARTBEAT.store(at, Ordering::Relaxed);
    feeder();
}

/// Whether a draw or dispatch whose pipeline is being made waits for it,
/// however long that takes: only where the watchdog can be fed.
pub(crate) fn waits_for_all() -> bool {
    on() && HEARTBEAT.load(Ordering::Relaxed) != 0
}

/// A title thread waits for a pipeline while this lives.
pub(crate) struct Waiting;

impl Drop for Waiting {
    fn drop(&mut self) {
        IN_WAIT.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) fn waiting() -> Waiting {
    IN_WAIT.fetch_add(1, Ordering::Relaxed);
    Waiting
}

/// Starts, once, the thread that changes the heartbeat twice a second while
/// pipelines are queued or being made or a title thread waits for one.
fn feeder() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("victory-watchdog-feed".into()).spawn(|| {
            let mut fed = false;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let at = HEARTBEAT.load(Ordering::Relaxed);
                if at != 0
                    && (super::make::waiting() != 0
                        || IN_WAIT.load(Ordering::Relaxed) != 0
                        || AT_PHASES.load(Ordering::Relaxed))
                {
                    // SAFETY: the heartbeat by `feed_watchdog_at`'s contract;
                    // the title only stores times there and compares them.
                    unsafe { (*(at as *const AtomicU64)).fetch_add(1, Ordering::Relaxed) };
                    if !fed {
                        fed = true;
                        tracing::info!("title's watchdog: fed while pipelines are being made");
                    }
                }
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "title's watchdog: no thread to feed it");
        }
    });
}

/// Returns when no pipeline is queued or being made: called on the title's
/// thread at the end of the routine that builds its render phases
/// (`frame_render_phases_create`), whose constructors create the title's
/// second batch of pipelines.
pub(crate) fn wait_until_all_made() {
    let began = Instant::now();
    let queued = super::make::waiting();
    feeder();
    AT_PHASES.store(true, Ordering::Relaxed);
    HELD_SINCE.store(crate::host::now_ms() + 1, Ordering::Relaxed);
    let mut said = Instant::now();
    loop {
        let left = super::make::waiting();
        if left == 0 {
            break;
        }
        if said.elapsed() >= Duration::from_secs(1) {
            said = Instant::now();
            tracing::info!(left, s = began.elapsed().as_secs(), "pipelines: the title is held until every queued one is made");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    AT_PHASES.store(false, Ordering::Relaxed);
    HELD_SINCE.store(0, Ordering::Relaxed);
    tracing::info!(
        queued_at_its_start = queued,
        created = CREATED.load(Ordering::Relaxed),
        distinct_keys = distinct(),
        every_pipeline = all(),
        ms = began.elapsed().as_millis() as u64,
        "pipelines: the title's render phases are built, it was held until every queued pipeline was made"
    );
}
