//! Switches that change while the title runs. A cell ([`Live`]) holds what a switch's variable said
//! when it was last read; a change applied at a present ([`at_present`]) bumps [`generation`], and
//! each cell reads its variable again at its next use. The legacy watcher queues variables in
//! [`SAFE`] here. The launcher queues a batch through [`request_control`] and receives its
//! result after the frame-boundary callback has run.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

static GENERATION: AtomicU32 = AtomicU32::new(1);
static DIRTY: AtomicBool = AtomicBool::new(false);
static APPLY: std::sync::OnceLock<fn(&str, &str)> = std::sync::OnceLock::new();
static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

pub(crate) type Changes = Vec<(String, String)>;
pub(crate) type ControlResult = Result<Changes, String>;

enum Pending {
    Legacy(String, String),
    Control {
        changes: Changes,
        apply: fn(Changes) -> ControlResult,
        receipt: SyncSender<ControlResult>,
    },
}

/// How many changes have been applied; a cell older than this reads again.
pub(crate) fn generation() -> u32 {
    GENERATION.load(Ordering::Acquire)
}

/// Makes every cell read its variable again at its next use.
pub(crate) fn bump() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// Sets what applies a change: the variable's value in the environment, the part of the build that
/// keeps it, and a new [`generation`].
pub(crate) fn install(apply: fn(&str, &str)) {
    let _ = APPLY.set(apply);
}

/// Whether a change of `var` may be applied while the title runs.
pub(crate) fn safe(var: &str) -> bool {
    SAFE.contains(&var)
}

/// Queues a change of `var` for the next present; callable from any thread.
pub(crate) fn request(var: &str, value: &str) {
    queue(Pending::Legacy(var.to_owned(), value.to_owned()));
}

/// Queues all changes in a launcher request for one present. The watcher keeps the request
/// identity and writes the receipt when this batch returns its result.
pub(crate) fn request_control(changes: Changes, apply: fn(Changes) -> ControlResult) -> Receiver<ControlResult> {
    let (receipt, result) = sync_channel(1);
    queue(Pending::Control { changes, apply, receipt });
    result
}

fn queue(change: Pending) {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).push(change);
    DIRTY.store(true, Ordering::Release);
}

/// The frame boundary: applies the changes queued since the last one, in order.
#[inline]
pub(crate) fn at_present() {
    if DIRTY.load(Ordering::Acquire) {
        apply_pending();
    }
}

#[cold]
fn apply_pending() {
    DIRTY.store(false, Ordering::Release);
    let changes = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    for change in changes {
        match change {
            Pending::Legacy(var, value) => {
                if let Some(apply) = APPLY.get() {
                    apply(&var, &value);
                }
                tracing::info!(var = %var, value = %value, generation = generation(), "live settings file: applied at a present");
            }
            Pending::Control { changes, apply, receipt } => {
                let _ = receipt.try_send(apply(changes));
            }
        }
    }
}

/// The changes `VICTORY_LIVE_SCRIPT` lists, earliest first: `SECONDS:NAME=VALUE` entries joined by
/// `+`, each applied that many seconds after the watcher starts. It lets one run flip a switch on
/// a schedule with no file to write on the machine the game runs on.
pub(crate) fn parse_script(text: &str) -> Vec<(f64, String, String)> {
    let mut entries: Vec<(f64, String, String)> = text
        .split('+')
        .filter_map(|entry| {
            let (seconds, change) = entry.trim().split_once(':')?;
            let (var, value) = change.split_once('=')?;
            Some((seconds.trim().parse().ok()?, var.trim().to_owned(), value.trim().to_owned()))
        })
        .collect();
    entries.sort_by(|a, b| a.0.total_cmp(&b.0));
    entries
}

/// Puts the hot image `name` (a file beside the executable, or a full path) where the hot loader
/// watches, by a copy and a rename so the loader never sees half a file. Scripted as
/// `SECONDS:hot=NAME`.
pub(crate) fn swap_hot_image(name: &str) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let source = exe.with_file_name(name);
    let watched = std::env::var_os("VICTORY_HOT_DLL").map(std::path::PathBuf::from).unwrap_or_else(|| exe.with_file_name("victory_hot.dll"));
    let staging = watched.with_extension("dll.swap");
    std::fs::copy(&source, &staging)?;
    std::fs::rename(&staging, &watched)
}

/// A value a cell can hold.
pub(crate) trait Packed: Copy {
    fn pack(self) -> u64;
    fn unpack(bits: u64) -> Self;
}

macro_rules! packed_int {
    ($($t:ty),*) => {$(
        impl Packed for $t {
            fn pack(self) -> u64 { self as u64 }
            fn unpack(bits: u64) -> Self { bits as $t }
        }
    )*};
}
packed_int!(u8, u16, u32, u64, usize, i32, i64);

impl Packed for bool {
    fn pack(self) -> u64 { u64::from(self) }
    fn unpack(bits: u64) -> Self { bits != 0 }
}

impl Packed for f32 {
    fn pack(self) -> u64 { u64::from(self.to_bits()) }
    fn unpack(bits: u64) -> Self { f32::from_bits(bits as u32) }
}

impl Packed for f64 {
    fn pack(self) -> u64 { self.to_bits() }
    fn unpack(bits: u64) -> Self { f64::from_bits(bits) }
}

/// A switch's value, read again when [`generation`] has moved since the last read. A refresh holds the
/// cell's lock and takes the generation inside it, so an older read never overwrites a newer one; the
/// closure may read other cells but not this one.
pub(crate) struct Live<T> {
    seen: AtomicU32,
    bits: AtomicU64,
    refresh: Mutex<()>,
    _kind: std::marker::PhantomData<T>,
}

impl<T: Packed> Live<T> {
    pub(crate) const fn new() -> Self {
        Self { seen: AtomicU32::new(0), bits: AtomicU64::new(0), refresh: Mutex::new(()), _kind: std::marker::PhantomData }
    }

    #[inline]
    pub(crate) fn get(&self, read: impl FnOnce() -> T) -> T {
        let now = GENERATION.load(Ordering::Acquire);
        if self.seen.load(Ordering::Acquire) == now {
            return T::unpack(self.bits.load(Ordering::Relaxed));
        }
        let _refreshing = self.refresh.lock().unwrap_or_else(|e| e.into_inner());
        let now = GENERATION.load(Ordering::Acquire);
        if self.seen.load(Ordering::Acquire) == now {
            return T::unpack(self.bits.load(Ordering::Relaxed));
        }
        let value = read();
        self.bits.store(value.pack(), Ordering::Relaxed);
        self.seen.store(now, Ordering::Release);
        value
    }
}

/// The variables whose change is applied live; see the module comment.
pub(crate) const SAFE: &[&str] = &[
    "VICTORY_ASK_ONCE",
    "VICTORY_LIGHT_REFRESH",
    "VICTORY_WIDE_FILLS",
    "VICTORY_WIDE_TEXTURES",
    "VICTORY_REFRESH_AHEAD",
    "VICTORY_REFRESH_FRONT",
    "VICTORY_WIDE_MERGE",
    "VICTORY_WIDE_BACK",
    "VICTORY_CARD_REHASH_RUNS",
    "VICTORY_COPY_COALESCE",
    "VICTORY_JOIN_COPIES",
    "VICTORY_FILL_TITLE",
    "VICTORY_DIRECT_WRITES",
    "VICTORY_BIND_CACHE",
    "VICTORY_TEXTURE_NO_WAIT",
    "VICTORY_EXACT_NO_WAIT",
    "VICTORY_MAPPED_BY_VIEWS",
    "VICTORY_PIPELINE_WAIT_SHARED",
    "VICTORY_PIPELINE_COMPUTE_WAIT",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_batch_waits_for_one_present() {
        let changes = vec![("FIRST".to_owned(), "1".to_owned()), ("SECOND".to_owned(), "0".to_owned())];
        let receipt = request_control(changes.clone(), Ok);
        assert_eq!(receipt.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
        at_present();
        assert_eq!(receipt.try_recv(), Ok(Ok(changes)));
    }

    #[test]
    fn reads_again_only_after_a_bump() {
        static CELL: Live<u32> = Live::new();
        let mut reads = 0;
        assert_eq!(CELL.get(|| { reads += 1; 7 }), 7);
        assert_eq!(CELL.get(|| { reads += 1; 9 }), 7);
        bump();
        assert_eq!(CELL.get(|| { reads += 1; 9 }), 9);
        assert_eq!(reads, 2);

        static BUSY: Live<u32> = Live::new();
        let readers: Vec<_> = (0..4)
            .map(|_| std::thread::spawn(|| (0..20_000).for_each(|_| { BUSY.get(generation); })))
            .collect();
        for _ in 0..2_000 {
            bump();
        }
        readers.into_iter().for_each(|r| r.join().unwrap());
        assert_eq!(BUSY.get(generation), generation());
    }

    #[test]
    fn packs_every_kind_of_value() {
        assert!(bool::unpack(true.pack()));
        assert_eq!(u8::unpack(2u8.pack()), 2);
        assert_eq!(usize::unpack(70_000usize.pack()), 70_000);
        assert_eq!(i64::unpack((-3i64).pack()), -3);
        assert_eq!(f32::unpack(0.5f32.pack()), 0.5);
        assert_eq!(f64::unpack(1.25f64.pack()), 1.25);
    }
}
