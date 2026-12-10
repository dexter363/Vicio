//! Compiled host pipelines kept on disk, and the title pipelines worth
//! starting early (decision 0007, "Pipeline cache").
//!
//! 1. Every host pipeline goes into the host's pipeline library, named by
//!    a hash of all that its host description holds (the translated
//!    shaders' code, which changes when a translation does, our root
//!    signature, the graphics state). The library is saved under the cache
//!    folder; the host refuses a library of another adapter or driver, and
//!    an entry whose description differs, so neither is ever used.
//! 2. The title pipelines a run drew or dispatched with are listed by a key
//!    known when the title creates them (their shader containers and
//!    graphics state); the next run hands those to the workers at
//!    creation, during loading.
//!
//! Library calls overlap: the host documents the library as safe to use
//! from several threads ("The pipeline library is thread-safe to use, and
//! will internally synchronize as necessary", `CreatePipelineLibrary`,
//! Thread Safety), with one exception kept here: two loads of the same
//! pipeline are made one after the other ([`same_name`]). Under one lock of
//! ours for every call, the eight workers made pipelines one at a time:
//! 87 to 96 of 110 looks at each worker found it waiting for that lock
//! (run 49), and an earlier run's 2,300 pipelines, all in the library, were
//! still being loaded 46 s into the opening cutscene.
//! `VICTORY_LIBRARY_LOCK=1`: one call at a time, as before.
//!
//! The library's file is mapped, not read into memory ([`Blob`]): the host
//! keeps pointing into the bytes it was made from for as long as it lives,
//! and read into a buffer they were 1,352 MB of the process's own memory
//! for the whole run (run 60), all of it in physical memory. Mapped, the
//! pages are the file's: only those the host reads are in memory, and the
//! system can drop them without writing them anywhere. A save writes the
//! new library through a mapping of the new file in the same way (a buffer
//! of the library's size was made, filled and written out at each save).
//! `VICTORY_LIBRARY_MAP=0`: read and written through buffers, as before.
//!
//! The mapped file's handle stays open for as long as the mapping lives
//! ([`holds`]). A save renames the new library over the file this run has
//! mapped, and with the handle closed Windows then gives up the old file's
//! contents: every page of the mapping that is not in memory at that
//! moment, or leaves memory later (the trim below, or Windows taking pages
//! back), reads as zeros from then on. The host's library reads such pages
//! as stored pipelines; the driver, handed a pipeline of zeros, removes the
//! device with DXGI_ERROR_DRIVER_INTERNAL_ERROR (runs 72, 73 and 82, each
//! within 5 ms of the first library call after a save and a trim; and the
//! library run 77 saved from such pages was refused by run 78). Measured
//! with a 64 MB file written past the system's cache, mapped and replaced:
//! 16,352 of 16,384 pages read zeros with the handle closed, none with it
//! open (the test below). `VICTORY_LIBRARY_HANDLE=0`: closed, as before.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, RwLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{HSTRING, Interface, PCWSTR};

static DIR: OnceLock<PathBuf> = OnceLock::new();
static WRITER: OnceLock<std::io::Result<WriterLease>> = OnceLock::new();

struct WriterLease {
    dir: PathBuf,
    _file: std::fs::File,
}

impl WriterLease {
    fn open(dir: &std::path::Path) -> std::io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::create_dir_all(dir)?;
        let dir = std::fs::canonicalize(dir)?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(dir.join(".pipeline-writer.lock"))?;
        Ok(Self { dir, _file: file })
    }
}

/// One pipeline-cache writer for this process's lifetime, shared with the books.
/// A denied claim stays read-only: a library loaded then must not later overwrite
/// a newer writer's library after that writer exits.
pub(super) fn claim_writer(dir: &std::path::Path) -> std::io::Result<()> {
    match WRITER.get_or_init(|| WriterLease::open(dir)) {
        Ok(lease) if std::fs::canonicalize(dir)? == lease.dir => Ok(()),
        Ok(_) => Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "this process already owns another pipeline cache")),
        Err(e) => Err(e.raw_os_error().map(std::io::Error::from_raw_os_error)
            .unwrap_or_else(|| std::io::Error::new(e.kind(), e.to_string()))),
    }
}

pub(super) fn can_write(dir: &std::path::Path) -> bool {
    matches!(WRITER.get(), Some(Ok(lease)) if std::fs::canonicalize(dir).is_ok_and(|dir| dir == lease.dir))
}

/// Keeps the pipeline library and the early list in `dir` from now on.
pub fn use_pipeline_cache(dir: PathBuf) {
    if DIR.set(dir).is_ok() {
        let dir = DIR.get().expect("the cache directory was just set");
        if let Err(e) = claim_writer(dir) {
            tracing::warn!(error = %e, dir = %dir.display(), "pipeline cache writer unavailable; using the existing library read-only, without recording or saving");
        }
    }
    startup_stats();
}

/// The folder the library is kept in.
pub(super) fn folder() -> Option<PathBuf> {
    DIR.get().cloned()
}

/// Host pipelines created, loaded from the library, and title pipelines
/// started at creation, since the start.
pub(crate) static MADE: AtomicU64 = AtomicU64::new(0);
/// Calls to the host PSO creation callback, including failed attempts.
pub(crate) static CREATE_ATTEMPTS: AtomicU64 = AtomicU64::new(0);
pub(crate) static LOADED: AtomicU64 = AtomicU64::new(0);
pub(crate) static EARLY: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct StartupStats {
    // Availability and policy are independent: a call can count in both.
    static_sampler_bypasses: AtomicU64,
    no_library: AtomicU64,
    load_failures: AtomicU64,
    create_failures: AtomicU64,
    store_failures: AtomicU64,
}

static STARTUP_STATS: StartupStats = StartupStats {
    static_sampler_bypasses: AtomicU64::new(0),
    no_library: AtomicU64::new(0),
    load_failures: AtomicU64::new(0),
    create_failures: AtomicU64::new(0),
    store_failures: AtomicU64::new(0),
};
static STARTUP_STATS_ON: AtomicBool = AtomicBool::new(false);

fn startup_seconds(value: Option<&str>) -> Option<u64> {
    value?.trim().parse::<u64>().ok().map(|n| n.min(120)).filter(|&n| n > 0)
}

/// Opt-in scalar observations since cache setup, not exclusive CPU timings.
/// No library/device initialization: the sampler reads existing atomics only.
fn startup_stats() {
    let value = std::env::var("VICTORY_STARTUP_STATS_SECONDS").ok();
    let Some(seconds) = startup_seconds(value.as_deref()) else { return };
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let began = std::time::Instant::now();
        STARTUP_STATS_ON.store(true, Ordering::Relaxed);
        let spawned = std::thread::Builder::new().name("victory-startup-stats".into()).spawn(move || {
            let interval = std::time::Duration::from_secs(1);
            let deadline = began + std::time::Duration::from_secs(seconds);
            let mut next = began + interval;
            for _ in 0..seconds {
                std::thread::sleep(next.saturating_duration_since(std::time::Instant::now()));
                tracing::info!(
                    target: "stats",
                    event = "pipeline_startup",
                    elapsed_ms = began.elapsed().as_millis() as u64,
                    queued = super::make::waiting(),
                    create_attempts = CREATE_ATTEMPTS.load(Ordering::Relaxed),
                    library_loads = LOADED.load(Ordering::Relaxed),
                    static_sampler_bypass_calls = STARTUP_STATS.static_sampler_bypasses.load(Ordering::Relaxed),
                    no_library_calls = STARTUP_STATS.no_library.load(Ordering::Relaxed),
                    load_failures = STARTUP_STATS.load_failures.load(Ordering::Relaxed),
                    create_failures = STARTUP_STATS.create_failures.load(Ordering::Relaxed),
                    store_failures = STARTUP_STATS.store_failures.load(Ordering::Relaxed),
                    "pipeline_startup"
                );
                let now = std::time::Instant::now();
                if now >= deadline {
                    break;
                }
                next = (now + interval).min(deadline);
            }
            STARTUP_STATS_ON.store(false, Ordering::Relaxed);
        });
        if let Err(error) = spawned {
            STARTUP_STATS_ON.store(false, Ordering::Relaxed);
            tracing::warn!(target: "stats", %error, "pipeline startup sampler not started");
        }
    });
}
/// For the memory lines: the bytes of the library's file, kept in memory
/// while the library lives, and the bytes the last save wrote (a buffer of
/// that size is made, filled and written every time pipelines were added,
/// at most every 20 s).
pub(crate) static BLOB: AtomicU64 = AtomicU64::new(0);
pub(crate) static SAVED: AtomicU64 = AtomicU64::new(0);

/// Whether the library's file is mapped ([`Blob`]) and saved through a
/// mapping. On by default; `VICTORY_LIBRARY_MAP=0` uses buffers, as before.
fn mapped() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_LIBRARY_MAP").is_none_or(|v| v != "0"))
}

/// Whether the mapped library file's handle is kept open while it is
/// mapped (see the module's notes: without it a save in the same run turns
/// the mapping's pages into zeros as they leave memory). On by default;
/// `VICTORY_LIBRARY_HANDLE=0` closes it after mapping, as before.
fn holds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_LIBRARY_HANDLE").is_none_or(|v| v != "0"))
}

/// A whole file mapped into memory: read-only (the library's file) or
/// writable (the file a save fills). Unmapped when dropped.
struct Mapped {
    at: windows_sys::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
    /// The file, for a mapping made by [`Mapped::open`] ([`holds`]): open
    /// until after the view is unmapped, so that the file a rename took
    /// the name from keeps its contents for the view.
    _file: Option<std::fs::File>,
}

impl Mapped {
    /// Maps `file` (`len` bytes, not zero) for reading, or for reading and
    /// writing.
    fn map(file: &std::fs::File, len: usize, write: bool) -> Option<Mapped> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile, PAGE_READONLY, PAGE_READWRITE,
        };
        if len == 0 {
            return None;
        }
        // SAFETY: a file we hold open; the view keeps the file's pages
        // after the mapping object and the file are closed.
        let at = unsafe {
            let mapping = CreateFileMappingW(
                file.as_raw_handle(),
                std::ptr::null(),
                if write { PAGE_READWRITE } else { PAGE_READONLY },
                0,
                0,
                std::ptr::null(),
            );
            if mapping.is_null() {
                return None;
            }
            let at = MapViewOfFile(mapping, if write { FILE_MAP_WRITE } else { FILE_MAP_READ }, 0, 0, 0);
            CloseHandle(mapping);
            at
        };
        (!at.Value.is_null()).then_some(Mapped { at, len, _file: None })
    }

    /// The file at `path`, mapped for reading; `None` if it is not there,
    /// is empty or cannot be mapped.
    fn open(path: &std::path::Path) -> Option<Mapped> {
        Mapped::open_holding(path, holds())
    }

    /// As [`Mapped::open`]; `hold` says whether the file stays open with
    /// the mapping.
    fn open_holding(path: &std::path::Path, hold: bool) -> Option<Mapped> {
        // Opened as the standard library opens a file to read: others may
        // read, write, rename and delete it meanwhile, so a save still
        // renames the new library over this one.
        let file = std::fs::File::open(path).ok()?;
        let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
        let mut mapped = Mapped::map(&file, len, false)?;
        if hold {
            mapped._file = Some(file);
        }
        Some(mapped)
    }

    /// A new file of `len` bytes at `path` (replacing what is there),
    /// mapped for writing.
    fn create(path: &std::path::Path, len: usize) -> Option<Mapped> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .ok()?;
        file.set_len(len as u64).ok()?;
        Mapped::map(&file, len, true)
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the view holds `len` readable bytes until dropped.
        unsafe { std::slice::from_raw_parts(self.at.Value.cast(), self.len) }
    }

    /// Only for a view made by [`Mapped::create`].
    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: a writable view of `len` bytes, ours alone.
        unsafe { std::slice::from_raw_parts_mut(self.at.Value.cast(), self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: our view.
        unsafe { windows_sys::Win32::System::Memory::UnmapViewOfFile(self.at) };
    }
}

/// The bytes a library is made from: the host reads them for as long as
/// the library lives, so they are kept beside it.
enum Blob {
    /// No file (an empty library).
    None,
    /// The file read into memory (`VICTORY_LIBRARY_MAP=0`, tests, or a file
    /// that could not be mapped).
    Held(Vec<u8>),
    /// The file itself, mapped.
    Mapped(Mapped),
}

impl Blob {
    /// The library file in `dir`: a library a save left beside it
    /// ([`NEXT_FILE`]) takes its place first.
    fn of(dir: &std::path::Path, writable: bool) -> Blob {
        let path = dir.join(LIBRARY_FILE);
        let next = dir.join(NEXT_FILE);
        if writable && next.exists() && std::fs::rename(&next, &path).is_err() {
            tracing::warn!("the host pipeline library saved last could not take the old one's place");
        }
        if mapped()
            && let Some(file) = Mapped::open(&path)
        {
            return Blob::Mapped(file);
        }
        match std::fs::read(&path) {
            Ok(bytes) if !bytes.is_empty() => Blob::Held(bytes),
            _ => Blob::None,
        }
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Blob::None => &[],
            Blob::Held(bytes) => bytes,
            Blob::Mapped(file) => file.bytes(),
        }
    }
}

/// The mapped library file's view (address, bytes; 0: not mapped), when a
/// pipeline was last loaded from the library (`crate::host::now_ms`), and
/// whether the view's pages were let go since ([`trim`]).
static VIEW: [std::sync::atomic::AtomicUsize; 2] = [const { std::sync::atomic::AtomicUsize::new(0) }; 2];
static LOADED_AT: AtomicU64 = AtomicU64::new(0);
static TRIMMED: AtomicBool = AtomicBool::new(false);
/// The bytes of the view let go so far, for the memory line.
pub(crate) static TRIMMED_BYTES: AtomicU64 = AtomicU64::new(0);
/// When the view's pages were last let go (`crate::host::now_ms`), and how
/// often and when a save of this run last renamed a new library over the
/// mapped file: for [`removal_note`].
static TRIMMED_AT: AtomicU64 = AtomicU64::new(0);
static REPLACED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The library calls running now: thread, what (load, make, store,
/// serialise), the pipeline, and since when (`crate::host::now_us`).
static CALLS: Mutex<Vec<(u32, &'static str, String, u64)>> = Mutex::new(Vec::new());

thread_local! {
    /// The pipeline this thread is making (its shaders), for [`CALLS`].
    static LABEL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    /// Whether the pipeline this thread makes has static samplers
    /// ([`with_static_samplers`]).
    static STATIC_SAMPLERS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The pipelines this thread makes while the guard lives have static
/// samplers (`samplers`): they are made, never loaded from or stored in the
/// library, unless `VICTORY_LIBRARY_STATIC_SAMPLERS=1`.
///
/// Why: the card's driver (NVIDIA, 4070 SUPER) keeps static samplers in a
/// table of its own and puts their places in that table into the compiled
/// pipeline. A pipeline loaded from the library in another process keeps the
/// places of the process that stored it; where that process made other
/// static samplers first, they are other samplers. Measured
/// (`examples/lut3d_probe.rs`): a pipeline whose root signature has a point,
/// a linear and a trilinear sampler, stored, then loaded in a process that
/// made ten other static samplers before its own, sampled a 3D table
/// through the linear one unfiltered (every result a table entry); made in
/// that process instead, filtered. In the title, PS_CompositeNMB loaded so
/// read its colour-grading tables unfiltered: posterized light in steps of
/// 0.44 stops with green and magenta fringes (2026-11-26 runs; made in the
/// run, the image was smooth). Every loaded pipeline with static samplers
/// may read through another one's: other filters, address modes, levels
/// and comparisons.
/// shortcut: they are compiled every run (the driver's own cache on disk
/// makes that quick); a fixed order of static samplers made before any
/// pipeline would let the library keep them again.
pub(crate) fn with_static_samplers(samplers: bool) -> StaticSamplers {
    StaticSamplers(STATIC_SAMPLERS.replace(samplers && !static_samplers_kept()))
}

/// While it lives, the pipelines this thread makes skip the library if they
/// have static samplers ([`with_static_samplers`]); the setting before it
/// comes back when it is dropped.
pub(crate) struct StaticSamplers(bool);

impl Drop for StaticSamplers {
    fn drop(&mut self) {
        STATIC_SAMPLERS.set(self.0);
    }
}

/// `VICTORY_LIBRARY_STATIC_SAMPLERS=1`: pipelines with static samplers are
/// loaded from and stored in the library too, as before.
fn static_samplers_kept() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("VICTORY_LIBRARY_STATIC_SAMPLERS").is_some_and(|v| v == "1")
    })
}

/// Names the pipeline this thread makes next.
pub(crate) fn label(text: String) {
    LABEL.with(|l| *l.borrow_mut() = text);
}

/// A library call of this thread, listed in [`CALLS`] until dropped.
pub(super) struct Call(u32, u64);

pub(super) fn call(what: &'static str, name: &str) -> Call {
    let (thread, since) = (crate::host::thread_id(), crate::host::now_us());
    let label = LABEL.with(|l| l.borrow().clone());
    CALLS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((thread, what, format!("{name} {label}"), since));
    Call(thread, since)
}

impl Drop for Call {
    fn drop(&mut self) {
        CALLS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|c| (c.0, c.3) != (self.0, self.1));
    }
}

/// For the report when the host device is removed: the library calls
/// running at that moment, whether this run replaced the mapped file and
/// let its pages go, and how many pages of the mapping read as zeros now.
/// A library holds no page of zeros (the 259 MB one of run 83 has no run of
/// 2,048 zero bytes): each such page is one whose contents were lost (see
/// the module's notes), and a pipeline stored there is what the driver was
/// handed.
pub(crate) fn removal_note() -> String {
    use std::fmt::Write;
    let now = crate::host::now_us();
    let mut text = String::from("pipeline library: ");
    {
        let calls = CALLS.lock().unwrap_or_else(|e| e.into_inner());
        if calls.is_empty() {
            text.push_str("no call running");
        }
        for (i, (thread, what, name, since)) in calls.iter().enumerate() {
            let _ = write!(
                text,
                "{}{what} of {name} running for {:.1} ms on thread {thread}",
                if i == 0 { "" } else { ", " },
                now.saturating_sub(*since) as f64 / 1000.0
            );
        }
    }
    let (at, len) = (VIEW[0].load(Ordering::Relaxed), VIEW[1].load(Ordering::Relaxed));
    if at == 0 {
        text.push_str("; its file is not mapped");
        return text;
    }
    let ago = |ms: u64| crate::host::now_ms().saturating_sub(ms) as f64 / 1000.0;
    let _ = write!(
        text,
        "; its file is mapped ({len} bytes), the handle {}",
        if holds() { "kept open" } else { "closed (VICTORY_LIBRARY_HANDLE=0)" }
    );
    match REPLACED[0].load(Ordering::Relaxed) {
        0 => text.push_str("; this run has not replaced the file"),
        n => {
            let _ = write!(
                text,
                "; this run replaced the file under the mapping {n} times, last {:.1} s ago",
                ago(REPLACED[1].load(Ordering::Relaxed))
            );
        }
    }
    if TRIMMED_BYTES.load(Ordering::Relaxed) > 0 {
        let _ = write!(text, "; its pages were last let go {:.1} s ago", ago(TRIMMED_AT.load(Ordering::Relaxed)));
    }
    // Within two seconds: pages not in memory come from the disk.
    let started = std::time::Instant::now();
    // SAFETY: the view lives as long as the library, which is never dropped.
    let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
    let (mut zero, mut looked, mut first) = (0u64, 0u64, None);
    for (n, page) in bytes.chunks(4096).enumerate() {
        if n % 4096 == 0 && started.elapsed() > std::time::Duration::from_secs(2) {
            break;
        }
        looked += 1;
        if page.iter().all(|&b| b == 0) {
            zero += 1;
            if first.is_none() {
                first = Some(n);
            }
        }
    }
    let _ = write!(text, "; {zero} of the {looked} pages looked at read as zeros now");
    if let Some(first) = first {
        let _ = write!(text, " (the first is page {first}): the library's contents were lost there");
    }
    text
}

/// Lets the mapped library file's pages go from the process's memory once
/// no pipeline has been loaded for ten seconds. The host reads nearly the
/// whole file while the early pipelines load (run 65: all 1,490 MB of it
/// were in the process's memory a minute in, and 1,300 MB still at the
/// end, on a PC with 2 GB free); after that it reads the file again only
/// when a new pipeline loads. Pages let go stay in Windows' file cache
/// while nothing else wants the memory, and come back on the next read.
/// Called once a second by the sweep; does its work on a thread of its own
/// (hundreds of thousands of pages), once after each burst of loads.
/// `VICTORY_LIBRARY_TRIM=0`: the pages stay until Windows takes them.
pub(crate) fn trim() {
    static ON: OnceLock<bool> = OnceLock::new();
    let (at, len) = (VIEW[0].load(Ordering::Relaxed), VIEW[1].load(Ordering::Relaxed));
    if at == 0
        || TRIMMED.load(Ordering::Relaxed)
        || !*ON.get_or_init(|| std::env::var_os("VICTORY_LIBRARY_TRIM").is_none_or(|v| v != "0"))
    {
        return;
    }
    let quiet_ms = crate::host::ram_idle_ms(crate::host::available_physical_ram());
    if crate::host::now_ms() < LOADED_AT.load(Ordering::Relaxed) + quiet_ms
        || TRIMMED.swap(true, Ordering::Relaxed)
    {
        return;
    }
    let work = move || {
        // SAFETY: the view lives as long as the library, which is never
        // dropped. Unlocking pages that are not locked fails, as expected,
        // and takes them out of the working set: the documented way to let
        // pages of a mapped file go.
        unsafe { windows_sys::Win32::System::Memory::VirtualUnlock(at as *const _, len) };
        TRIMMED_BYTES.fetch_add(len as u64, Ordering::Relaxed);
        TRIMMED_AT.store(crate::host::now_ms(), Ordering::Relaxed);
        crate::host::trail(|| format!("pipeline library: the mapped file's pages let go from memory ({len} bytes)"));
    };
    if std::thread::Builder::new().name("victory-library-trim".into()).spawn(work).is_err() {
        TRIMMED.store(false, Ordering::Relaxed);
    }
}

struct Library {
    library: ID3D12PipelineLibrary1,
    /// The blob the library was made from: it must outlive the library.
    _blob: Blob,
    /// Pipelines stored since the last save.
    added: AtomicU64,
    /// Stores share it and a save takes it alone: the size the library
    /// asks for must still be its size when it is written out.
    saving: RwLock<()>,
    /// Pipelines made while a save held [`Library::saving`]: handed to the
    /// title at once and stored when the save lets go ([`async_saves`]).
    deferred: Mutex<Vec<(HSTRING, ID3D12PipelineState)>>,
}

impl Library {
    /// Stores the pipelines made during a save.
    fn store_deferred(&self) {
        let _stores = self.saving.read().unwrap_or_else(|e| e.into_inner());
        self.store_deferred_locked();
    }

    /// The caller holds `saving` for stores or for a snapshot.
    fn store_deferred_locked(&self) {
        let count = drain_deferred(&self.deferred, &self.added, |(name, pso)| {
            // SAFETY: a live pipeline, as in `pipeline_from`.
            unsafe { self.library.StorePipeline(PCWSTR(name.as_ptr()), pso) }.is_ok()
        });
        DEFERRED_STORES.fetch_add(count as u64, Ordering::Relaxed);
    }
}

/// Pipelines stored after a save instead of waiting for it.
pub(crate) static DEFERRED_STORES: AtomicU64 = AtomicU64::new(0);

/// Whether saves run on their own thread and a pipeline made during one is
/// not held back by it (`VICTORY_LIBRARY_ASYNC=0`: the worker saves, and
/// stores wait for the save).
fn async_saves() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_LIBRARY_ASYNC").is_none_or(|v| v != "0"))
}

/// Asks for a save at most every 20 s, on the saving thread with
/// [`async_saves`], else on this one.
pub(crate) fn save_soon() {

    if !async_saves() {
        save(false);
        return;
    }

    static ASKED: (Mutex<bool>, std::sync::Condvar) = (Mutex::new(false), std::sync::Condvar::new());
    static SAVER: OnceLock<()> = OnceLock::new();
    SAVER.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("victory-library-save".into()).spawn(|| {
            loop {
                let mut asked = ASKED.0.lock().unwrap_or_else(|e| e.into_inner());
                while !*asked {
                    asked = ASKED.1.wait(asked).unwrap_or_else(|e| e.into_inner());
                }
                *asked = false;
                drop(asked);
                save(false);
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no library saving thread");
        }
    });
    *ASKED.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    ASKED.1.notify_one();
}

// SAFETY: D3D12 objects are free-threaded, and the library synchronises
// its own calls (see the module's notes); what it does not, two loads of
// one name, is serialised by `same_name`.
unsafe impl Send for Library {}
// SAFETY: as above; the other fields are an atomic and a lock.
unsafe impl Sync for Library {}

/// Held by a load of the pipeline named `name`: loads of the same name
/// wait for each other (the host's one exception to the library's thread
/// safety: such a load may change that pipeline's entry). Names share 64
/// locks, so two different names seldom wait.
fn same_name(name: &str) -> MutexGuard<'static, ()> {
    static LOADING: [Mutex<()>; 64] = [const { Mutex::new(()) }; 64];
    let at = name.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(usize::from(b)));
    LOADING[at % LOADING.len()].lock().unwrap_or_else(|e| e.into_inner())
}

/// With `VICTORY_LIBRARY_LOCK=1`: held by every library call, as before.
fn one_call() -> Option<MutexGuard<'static, ()>> {
    static ON: OnceLock<bool> = OnceLock::new();
    static CALLING: Mutex<()> = Mutex::new(());
    ON.get_or_init(|| std::env::var_os("VICTORY_LIBRARY_LOCK").is_some_and(|v| v == "1"))
        .then(|| CALLING.lock().unwrap_or_else(|e| e.into_inner()))
}

const LIBRARY_FILE: &str = "host-pipelines.bin";
/// A saved library that could not replace [`LIBRARY_FILE`] while this run
/// had it mapped (a system that refuses to replace a mapped file): the next
/// start renames it over the library first ([`Blob::of`]).
const NEXT_FILE: &str = "host-pipelines.next";
const EARLY_FILE: &str = "early-pipelines.txt";
/// Title pipelines listed for an early start, at most.
const EARLY_MAX: usize = 100_000;

fn library() -> Option<&'static Library> {
    static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| {
            let device = crate::host::host()?.device.cast::<ID3D12Device1>().ok()?;
            let blob = DIR.get().map_or(Blob::None, |d| Blob::of(d, can_write(d)));
            let library = open(&device, blob);
            if library.is_none() {
                tracing::warn!("no host pipeline library: pipelines are not kept");
            }
            library
        })
        .as_ref()
}

/// The library in `blob`, or an empty one if the host rejects the blob (an
/// adapter or driver change, damage).
fn open(device: &ID3D12Device1, blob: Blob) -> Option<Library> {
    let make = |bytes: &[u8]| -> windows::core::Result<ID3D12PipelineLibrary1> {
        // SAFETY: the bytes outlive the library (kept beside it).
        unsafe {
            device.CreatePipelineLibrary::<ID3D12PipelineLibrary>(bytes)?.cast()
        }
    };
    if !blob.bytes().is_empty() {
        match make(blob.bytes()) {
            Ok(library) => {
                let bytes = blob.bytes().len();
                BLOB.store(bytes as u64, Ordering::Relaxed);
                tracing::info!(bytes, mapped = matches!(blob, Blob::Mapped(_)), "host pipeline library loaded");
                if let Blob::Mapped(file) = &blob {
                    VIEW[1].store(file.len, Ordering::Relaxed);
                    VIEW[0].store(file.at.Value as usize, Ordering::Relaxed);
                    LOADED_AT.store(crate::host::now_ms(), Ordering::Relaxed);
                }
                return Some(Library {
                    library,
                    _blob: blob,
                    added: AtomicU64::new(0),
                    saving: RwLock::new(()),
                    deferred: Mutex::new(Vec::new()),
                });
            }
            Err(e) => tracing::info!(error = %e, "host pipeline library rejected; starting an empty one"),
        }
    } else {
        tracing::info!("no host pipeline library yet; starting an empty one");
    }
    // The rejected bytes are let go (a mapped file is unmapped) before the
    // empty library is made: nothing reads them any more.
    drop(blob);
    let library = make(&[]).ok()?;
    Some(Library {
        library,
        _blob: Blob::None,
        added: AtomicU64::new(0),
        saving: RwLock::new(()),
        deferred: Mutex::new(Vec::new()),
    })
}

/// A pipeline's name in the library: the hash of what its host
/// description holds.
pub(crate) fn name(kind: &str, root: &[u8], code: &[&[u8]], state: &str) -> String {
    let mut h = blake3::Hasher::new();
    for part in [kind.as_bytes(), root].into_iter().chain(code.iter().copied()).chain([state.as_bytes()]) {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part);
    }
    h.finalize().to_hex()[..32].to_owned()
}

thread_local! {
    /// While [`name_only`] runs on this thread: the first name [`pipeline`]
    /// was asked for (inside `Some`), and nothing is loaded or made.
    static NAME_ONLY: std::cell::RefCell<Option<Option<String>>> = const { std::cell::RefCell::new(None) };
}

/// Puts this thread back to making pipelines, even when `f` panics.
struct NameOnly;

impl Drop for NameOnly {
    fn drop(&mut self) {
        NAME_ONLY.with(|n| *n.borrow_mut() = None);
    }
}

/// Runs `f` with [`pipeline`] loading and making nothing on this thread: the
/// name of the first pipeline `f` asked for, which is the hash of its translated
/// code, root signature and state (`victory warm` marks what it made by it).
pub(crate) fn name_only(f: impl FnOnce()) -> Option<String> {

    NAME_ONLY.with(|n| *n.borrow_mut() = Some(None));
    let _back = NameOnly;
    f();

    NAME_ONLY.with(|n| n.borrow_mut().take().flatten())
}

/// Whether this thread is inside [`name_only`]: a pipeline that did not come
/// is not refused, retried or reported.
pub(crate) fn naming_only() -> bool {
    NAME_ONLY.with(|n| n.borrow().is_some())
}

/// Whether this thread is inside [`name_only`], which then has `name` if it
/// is the first asked for.
pub(super) fn named(name: &str) -> bool {
    NAME_ONLY.with(|n| match n.borrow_mut().as_mut() {
        Some(first) => {
            first.get_or_insert_with(|| name.to_owned());
            true
        }
        None => false,
    })
}

/// The pipeline named `name`: loaded from the library by `load` if it is
/// there with the same description, else made by `create` and stored.
pub(crate) fn pipeline(
    name: &str,
    load: impl FnOnce(&ID3D12PipelineLibrary1, PCWSTR) -> windows::core::Result<ID3D12PipelineState>,
    create: impl FnOnce() -> windows::core::Result<ID3D12PipelineState>,
) -> windows::core::Result<ID3D12PipelineState> {

    if named(name) {
        return Err(windows::core::Error::new(windows::Win32::Foundation::E_ABORT, "named only"));
    }

    pipeline_from(
        library(), STATIC_SAMPLERS.get(), &CREATE_ATTEMPTS,
        STARTUP_STATS_ON.load(Ordering::Relaxed).then_some(&STARTUP_STATS), name, load, create,
    )
}

fn create_attempt<T>(attempts: &AtomicU64, stats: Option<&StartupStats>, create: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
    attempts.fetch_add(1, Ordering::Relaxed);
    create().inspect_err(|_| {
        if let Some(stats) = stats {
            stats.create_failures.fetch_add(1, Ordering::Relaxed);
        }
    })
}

fn pipeline_from(
    library: Option<&Library>,
    static_samplers: bool,
    attempts: &AtomicU64,
    stats: Option<&StartupStats>,
    name: &str,
    load: impl FnOnce(&ID3D12PipelineLibrary1, PCWSTR) -> windows::core::Result<ID3D12PipelineState>,
    create: impl FnOnce() -> windows::core::Result<ID3D12PipelineState>,
) -> windows::core::Result<ID3D12PipelineState> {
    if let Some(stats) = stats {
        if static_samplers {
            stats.static_sampler_bypasses.fetch_add(1, Ordering::Relaxed);
        }
        if library.is_none() {
            stats.no_library.fetch_add(1, Ordering::Relaxed);
        }
    }
    let library = library.filter(|_| !static_samplers);
    let create = || create_attempt(attempts, stats, create);
    let wide = HSTRING::from(name);
    let Some(library) = library else {
        MADE.fetch_add(1, Ordering::Relaxed);
        return create();
    };
    let began = std::time::Instant::now();
    let loaded = {
        let _all = one_call();
        let _one = same_name(name);
        let _call = call("load", name);
        load(&library.library, PCWSTR(wide.as_ptr()))
    };
    // The load read the library's file (see `trim`).
    LOADED_AT.store(crate::host::now_ms(), Ordering::Relaxed);
    TRIMMED.store(false, Ordering::Relaxed);
    let refused = match loaded {
        Ok(pso) => {
            LOADED.fetch_add(1, Ordering::Relaxed);
            crate::host::trail(|| {
                let label = LABEL.with(|l| l.borrow().clone());
                format!("pipeline library: loaded {label} in {:.1} ms", began.elapsed().as_secs_f64() * 1e3)
            });
            return Ok(pso);
        }
        Err(e) => {
            if let Some(stats) = stats {
                stats.load_failures.fetch_add(1, Ordering::Relaxed);
            }
            e
        }
    };
    // Compiled outside any lock: compiles take up to seconds.
    let pso = {
        let _call = call("make", name);
        create()?
    };
    MADE.fetch_add(1, Ordering::Relaxed);
    crate::host::trail(|| {
        let label = LABEL.with(|l| l.borrow().clone());
        format!(
            "pipeline library: made {label} in {:.1} ms (the library did not load it: {refused})",
            began.elapsed().as_secs_f64() * 1e3
        )
    });
    let _all = one_call();
    let _stores = if async_saves() {
        match library.saving.try_read() {
            Ok(stores) => stores,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                library.deferred.lock().unwrap_or_else(|e| e.into_inner()).push((wide, pso.clone()));
                return Ok(pso);
            }
        }
    } else {
        library.saving.read().unwrap_or_else(|e| e.into_inner())
    };
    let _call = call("store", name);
    // SAFETY: a live pipeline; a name already stored (a description that
    // differs) is refused, which leaves the library as it was.
    if unsafe { library.library.StorePipeline(PCWSTR(wide.as_ptr()), &pso) }.is_ok() {
        library.added.fetch_add(1, Ordering::Relaxed);
    } else if let Some(stats) = stats {
        stats.store_failures.fetch_add(1, Ordering::Relaxed);
    }
    Ok(pso)
}

/// Save coordination outlives serialization: the staging file and publication
/// belong to one operation, including a forced save racing the background saver.
#[derive(Default)]
struct SaveState {
    last: Option<std::time::Instant>,
    used_version: u64,
    lists_pending: bool,
}

fn begin_save(saves: &Mutex<SaveState>, now: bool) -> Option<MutexGuard<'_, SaveState>> {
    const SAVE_EVERY: std::time::Duration = std::time::Duration::from_secs(20);
    let mut save = saves.lock().unwrap_or_else(|e| e.into_inner());
    if !now && save.last.is_some_and(|t| t.elapsed() < SAVE_EVERY) {
        return None;
    }
    save.last = Some(std::time::Instant::now());
    Some(save)
}

/// Writes the library and the early list if pipelines were added since the
/// last save and `SAVE_EVERY` has passed (or `now`).
pub(crate) fn save(now: bool) {
    static SAVES: Mutex<SaveState> = Mutex::new(SaveState { last: None, used_version: 0, lists_pending: false });
    let Some(mut save) = begin_save(&SAVES, now) else { return };
    let Some(dir) = DIR.get().filter(|dir| can_write(dir)) else { return };
    let Some(library) = library() else { return };
    if let Err(e) = std::fs::create_dir_all(dir) {
        tracing::warn!(error = %e, "host pipeline library not saved");
        return;
    }
    let tmp = dir.join(LIBRARY_FILE).with_extension("tmp");
    // The bytes of the library written to `tmp`; 0 when no pipeline was
    // added: only the early and slow lists then need publication.
    let (bytes, added, used_version) = {
        let _all = one_call();
        // Drain before the final snapshot too: a background save may have
        // deferred the last pipelines while the precache workers finished.
        let _alone = Alone(Some(library.saving.write().unwrap_or_else(|e| e.into_inner())), library);
        library.store_deferred_locked();
        let added = library.added.load(Ordering::Relaxed);
        let used_version = USED_VERSION.load(Ordering::Relaxed);
        if !save.lists_pending && used_version == save.used_version && added == 0 {
            return;
        }
        save.lists_pending = true;
        let bytes = if added == 0 {
            0
        } else {
            // SAFETY: a plain query.
            let size = unsafe { library.library.GetSerializedSize() };
            let _call = call("serialise", "the whole library");
            if let Err(e) = serialise(&library.library, &tmp, size) {
                tracing::warn!(error = %e, "host pipeline library not serialised");
                let _ = std::fs::remove_file(&tmp);
                return;
            }
            size
        };
        (bytes, added, used_version)
    };
    // Stores can resume during disk publication. Only the additions in this
    // snapshot are acknowledged, and only after its file was published.
    let library_written = if bytes > 0 {
        publish_library(dir, &tmp, &library.added, added)
    } else {
        Ok(())
    };
    if bytes > 0 && library_written.is_ok() {
        SAVED.store(bytes as u64, Ordering::Relaxed);
        // In place unless the system refused and the new one waits beside it.
        let in_place = !dir.join(NEXT_FILE).exists();
        if in_place && VIEW[0].load(Ordering::Relaxed) != 0 {
            REPLACED[1].store(crate::host::now_ms(), Ordering::Relaxed);
            REPLACED[0].fetch_add(1, Ordering::Relaxed);
        }
        crate::host::trail(|| {
            format!(
                "pipeline library: saved {bytes} bytes, {}",
                if in_place { "renamed over the library's file" } else { "left beside the library's file for the next start" }
            )
        });
    }
    // Through `used`: a process that asked for none yet (`victory shaders`)
    // must not write the earlier runs' list over with nothing.
    let used: Vec<String> = used().iter().flatten().cloned().collect();
    let slow: Vec<String> = slow_ones().iter().flatten().map(|(key, ms)| format!("{key} {ms}")).collect();
    let written = library_written
        .and_then(|()| write_atomically(&dir.join(SLOW_FILE), slow.join("\n").as_bytes()))
        .and_then(|()| write_atomically(&dir.join(EARLY_FILE), used.join("\n").as_bytes()));
    match written {
        Ok(()) => {
            // Later draws may have changed the lists during the writes.
            save.used_version = used_version;
            save.lists_pending = false;
            tracing::info!(
                bytes,
                early = used.len(),
                made = MADE.load(Ordering::Relaxed),
                loaded = LOADED.load(Ordering::Relaxed),
                started_early = EARLY.load(Ordering::Relaxed),
                "host pipeline library saved"
            );
        }
        Err(e) => tracing::warn!(error = %e, "host pipeline library not saved"),
    }
}

fn drain_deferred<T>(pending: &Mutex<Vec<T>>, added: &AtomicU64, mut store: impl FnMut(&T) -> bool) -> usize {
    let pending = std::mem::take(&mut *pending.lock().unwrap_or_else(|e| e.into_inner()));
    for pipeline in &pending {
        if store(pipeline) {
            added.fetch_add(1, Ordering::Relaxed);
        }
    }
    pending.len()
}

fn publish_library(dir: &std::path::Path, tmp: &std::path::Path, added: &AtomicU64, snapshot: u64) -> std::io::Result<()> {
    replace_library(dir, tmp)?;
    added.fetch_sub(snapshot, Ordering::Relaxed);
    Ok(())
}

/// A save's hold on [`Library::saving`]: on release, the pipelines made
/// meanwhile are stored.
struct Alone<'a>(Option<std::sync::RwLockWriteGuard<'a, ()>>, &'a Library);

impl Drop for Alone<'_> {
    fn drop(&mut self) {
        self.0.take();
        self.1.store_deferred();
    }
}

/// Writes the library's `size` serialised bytes to the file `tmp`: through
/// a mapping of that file, so that the bytes are the file's pages and not
/// 1.3 GB more of the process's own memory for the seconds a save takes;
/// through a buffer where the file cannot be mapped (and with
/// `VICTORY_LIBRARY_MAP=0`).
fn serialise(library: &ID3D12PipelineLibrary1, tmp: &std::path::Path, size: usize) -> std::io::Result<()> {
    let failed = |e: windows::core::Error| std::io::Error::other(e.to_string());
    if mapped()
        && let Some(mut file) = Mapped::create(tmp, size)
    {
        // SAFETY: a buffer of the size the library asks for.
        return unsafe { library.Serialize(file.bytes_mut()) }.map_err(failed);
    }
    let mut bytes = vec![0u8; size];
    // SAFETY: a buffer of the size the library asks for.
    unsafe { library.Serialize(&mut bytes) }.map_err(failed)?;
    std::fs::write(tmp, &bytes)
}

/// Renames the written library `tmp` over the library's file in `dir`. This
/// run may have that file mapped: Windows 11 replaces a mapped file, and
/// the mapping goes on reading the old one for as long as a handle on it
/// is open ([`holds`]; with none, only the pages in memory at that moment
/// stay: the rest read as zeros). Where a system refuses, the new library
/// is left beside it as [`NEXT_FILE`] for the next start.
fn replace_library(dir: &std::path::Path, tmp: &std::path::Path) -> std::io::Result<()> {
    std::fs::rename(tmp, dir.join(LIBRARY_FILE)).or_else(|_| std::fs::rename(tmp, dir.join(NEXT_FILE)))
}

/// Writes `bytes` to a temporary file beside `path`, then renames it over
/// `path`: a reader never sees a part. Serialised so concurrent worker and
/// shutdown saves do not race on the same staging file or target rename.
fn write_atomically(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::sync::atomic::AtomicU64;
    static WRITING: Mutex<()> = Mutex::new(());
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let _guard = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp-{}-{n}", std::process::id()));
    let tmp = path.with_file_name(name);
    let res = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// How long each title pipeline that took long to make took, in ms (beside
/// the early list; a key may be there more than once).
const SLOW_FILE: &str = "slow-pipelines.txt";
/// A pipeline that takes this long is one ([`slow`]).
pub(crate) const SLOW_MS: u64 = 1000;
static SLOW: Mutex<Option<std::collections::HashMap<String, u64>>> = Mutex::new(None);

fn slow_ones() -> std::sync::MutexGuard<'static, Option<std::collections::HashMap<String, u64>>> {
    let mut slow = SLOW.lock().unwrap_or_else(|e| e.into_inner());
    if slow.is_none() {
        let listed = DIR.get().and_then(|d| std::fs::read_to_string(d.join(SLOW_FILE)).ok()).unwrap_or_default();
        *slow = Some(
            listed
                .lines()
                .filter_map(|l| l.split_once(' '))
                .filter_map(|(key, ms)| Some((key.to_owned(), ms.parse().ok()?)))
                .collect(),
        );
    }
    slow
}

/// Whether making the title pipeline with `key` took [`SLOW_MS`] in this or
/// an earlier run.
pub(crate) fn slow(key: &str) -> bool {
    slow_ones().as_ref().is_some_and(|s| s.contains_key(key))
}

/// The title pipeline with `key` took `ms` to make.
pub(crate) fn note_time(key: &str, ms: u64) {
    if ms < SLOW_MS {
        return;
    }
    let mut slow = slow_ones();
    let known = slow.get_or_insert_default().entry(key.to_owned()).or_insert(0);
    if ms > *known {
        *known = ms;
        // With the next save of the early list.
        USED_VERSION.fetch_add(1, Ordering::Relaxed);
    }
}

/// Title pipeline keys requested by draws or dispatches (this run and the last).
static USED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static USED_VERSION: AtomicU64 = AtomicU64::new(0);

fn used() -> std::sync::MutexGuard<'static, Option<HashSet<String>>> {
    let mut used = USED.lock().unwrap_or_else(|e| e.into_inner());
    if used.is_none() {
        let listed = DIR
            .get()
            .and_then(|d| std::fs::read_to_string(d.join(EARLY_FILE)).ok())
            .unwrap_or_default();
        let set: HashSet<String> = listed.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect();
        tracing::info!(pipelines = set.len(), "title pipelines to start early");
        *used = Some(set);
    }
    used
}

/// Whether the title pipeline with `key` was requested in this or an earlier run.
///
/// `VICTORY_EARLY_ALL=1`: every title pipeline is started at creation,
/// requested before or not, so that the driver's own cache holds it for
/// later runs.
pub(crate) fn wanted_early(key: &str) -> bool {
    static ALL: OnceLock<bool> = OnceLock::new();
    if *ALL.get_or_init(|| std::env::var_os("VICTORY_EARLY_ALL").is_some_and(|v| v == "1")) {
        return true;
    }
    used().as_ref().is_some_and(|s| s.contains(key))
}

/// A draw or dispatch requested the title pipeline with `key`.
pub(crate) fn note_used(key: &str) {
    let mut used = used();
    let set = used.get_or_insert_with(HashSet::new);
    if set.len() < EARLY_MAX && set.insert(key.to_owned()) {
        USED_VERSION.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn naming_only_makes_nothing_and_ends() {

        let asked = std::cell::Cell::new(0);
        let ask = |name: &str| {
            pipeline(
                name,
                |_, _| {
                    asked.set(asked.get() + 1);
                    Err(windows::core::Error::empty())
                },
                || {
                    asked.set(asked.get() + 1);
                    Err(windows::core::Error::empty())
                },
            )
        };
        let name = name_only(|| {
            assert!(naming_only());
            assert!(ask("first").is_err());
            assert!(ask("second").is_err());
        });

        assert_eq!(name.as_deref(), Some("first"));
        assert_eq!(asked.get(), 0, "the library or the driver was asked");
        assert!(!naming_only());
        assert_eq!(name_only(|| ()), None, "nothing asked for, no name");
        let panicked = std::panic::catch_unwind(|| name_only(|| panic!("inside")));
        assert!(panicked.is_err());
        assert!(!naming_only(), "a panic left the thread naming only");
    }

    #[test]
    fn create_attempts_include_failures_and_successful_fallbacks() {
        let attempts = AtomicU64::new(0);
        let stats = StartupStats::default();
        let failed = create_attempt::<usize>(&attempts, Some(&stats), || Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG)));
        assert_eq!(failed.unwrap_err().code(), windows::Win32::Foundation::E_INVALIDARG);
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
        assert_eq!(stats.create_failures.load(Ordering::Relaxed), 1);
        assert_eq!(create_attempt(&attempts, Some(&stats), || Ok(42)).unwrap(), 42);
        assert_eq!(attempts.load(Ordering::Relaxed), 2);
        assert_eq!(stats.create_failures.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn startup_duration_is_opt_in_and_bounded() {
        for value in [None, Some(""), Some("0"), Some("-1"), Some("invalid")] {
            assert_eq!(startup_seconds(value), None);
        }
        assert_eq!(startup_seconds(Some(" 1 ")), Some(1));
        assert_eq!(startup_seconds(Some("120")), Some(120));
        assert_eq!(startup_seconds(Some("121")), Some(120));
    }

    #[test]
    fn absent_library_counts_availability_separately_from_sampler_policy() {
        for bypass in [false, true] {
            let attempts = AtomicU64::new(0);
            let stats = StartupStats::default();
            let result = pipeline_from(
                None, bypass, &attempts, Some(&stats), "no-library-counter-failure",
                |_, _| panic!("an absent library must not be loaded"),
                || Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG)),
            );
            assert_eq!(result.unwrap_err().code(), windows::Win32::Foundation::E_INVALIDARG);
            assert_eq!(attempts.load(Ordering::Relaxed), 1);
            assert_eq!(stats.no_library.load(Ordering::Relaxed), 1);
            assert_eq!(stats.static_sampler_bypasses.load(Ordering::Relaxed), u64::from(bypass));
            assert_eq!(stats.load_failures.load(Ordering::Relaxed), 0);
            assert_eq!(stats.create_failures.load(Ordering::Relaxed), 1);
            assert_eq!(stats.store_failures.load(Ordering::Relaxed), 0);
        }
    }

    #[test]
    fn failed_creation_counts_with_a_real_library_and_bypassed() {
        let device = crate::host::host().expect("this test requires a host D3D12 device").device.cast::<ID3D12Device1>().unwrap();
        let library = open(&device, Blob::None).expect("an actual host pipeline library");
        for bypass in [false, true] {
            let attempts = AtomicU64::new(0);
            let stats = StartupStats::default();
            let loaded = std::cell::Cell::new(false);
            let result = pipeline_from(
                Some(&library), bypass, &attempts, Some(&stats), "attempt-counter-failure",
                |_, _| { loaded.set(true); Err(windows::core::Error::empty()) },
                || {
                    assert_eq!(attempts.load(Ordering::Relaxed), 1, "count must precede the failing callback");
                    Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG))
                },
            );
            assert_eq!(result.unwrap_err().code(), windows::Win32::Foundation::E_INVALIDARG);
            assert_eq!(loaded.get(), !bypass);
            assert_eq!(attempts.load(Ordering::Relaxed), 1);
            assert_eq!(stats.no_library.load(Ordering::Relaxed), 0);
            assert_eq!(stats.static_sampler_bypasses.load(Ordering::Relaxed), u64::from(bypass));
            assert_eq!(stats.load_failures.load(Ordering::Relaxed), u64::from(!bypass));
            assert_eq!(stats.create_failures.load(Ordering::Relaxed), 1);
            assert_eq!(stats.store_failures.load(Ordering::Relaxed), 0);
        }
        eprintln!("actual D3D12 library-enabled and bypassed failure paths exercised");
    }

    #[test]
    fn names_change_with_what_goes_into_the_pipeline() {
        let a = name("graphics", b"root", &[b"vs", b"ps"], "state");
        assert_eq!(a, name("graphics", b"root", &[b"vs", b"ps"], "state"));
        assert_ne!(a, name("graphics", b"root", &[b"vs", b"ps2"], "state"));
        assert_ne!(a, name("graphics", b"root", &[b"vs", b"ps"], "state2"));
        assert_ne!(a, name("graphics", b"root2", &[b"vs", b"ps"], "state"));
        assert_ne!(a, name("mesh", b"root", &[b"vs", b"ps"], "state"));
        // Parts do not run into each other.
        assert_ne!(a, name("graphics", b"root", &[b"vsp", b"s"], "state"));
    }

    /// A pipeline with static samplers is made, not looked up in the library
    /// (with or without a host); the guard gives the setting back.
    #[test]
    fn pipelines_with_static_samplers_skip_the_library() {
        let looked = std::cell::Cell::new(false);
        {
            let _guard = with_static_samplers(true);
            let made = pipeline(
                "with static samplers",
                |_, _| {
                    looked.set(true);
                    Err(windows::core::Error::empty())
                },
                || Err(windows::core::Error::empty()),
            );
            assert!(made.is_err());
            assert!(!looked.get(), "the library was asked");
            {
                let _inner = with_static_samplers(false);
                assert!(!STATIC_SAMPLERS.get());
            }
            assert!(STATIC_SAMPLERS.get());
        }
        assert!(!STATIC_SAMPLERS.get());
    }

    #[test]
    fn a_rejected_blob_gives_an_empty_library() {
        let Some(device) = crate::host::host().and_then(|h| h.device.cast::<ID3D12Device1>().ok()) else {
            return; // no host GPU here
        };
        let library = open(&device, Blob::Held(b"not a pipeline library".repeat(16))).expect("an empty library");
        // SAFETY: a plain query on a live library.
        assert!(unsafe { library.library.GetSerializedSize() } > 0);
        assert!(matches!(library._blob, Blob::None));
    }

    /// A mapped file reads as the file's bytes, a file written through a
    /// mapping holds what was written, and the library's file can be
    /// replaced while it is mapped (or the new one waits as the next).
    #[test]
    fn the_library_file_is_mapped_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LIBRARY_FILE);
        assert!(matches!(Blob::of(dir.path(), true), Blob::None), "no file yet");
        std::fs::write(&path, b"").unwrap();
        assert!(matches!(Blob::of(dir.path(), true), Blob::None), "an empty file");
        let old: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        std::fs::write(&path, &old).unwrap();
        let blob = Blob::of(dir.path(), true);
        assert!(matches!(blob, Blob::Mapped(_)) || !mapped());
        assert_eq!(blob.bytes(), &old[..]);
        // A save while the old file is mapped.
        let tmp = path.with_extension("tmp");
        let new: Vec<u8> = (0..300_000u32).map(|i| (i * 7) as u8).collect();
        {
            let mut file = Mapped::create(&tmp, new.len()).expect("a new file, mapped");
            file.bytes_mut().copy_from_slice(&new);
        }
        assert_eq!(std::fs::read(&tmp).unwrap(), new);
        replace_library(dir.path(), &tmp).unwrap();
        assert!(!tmp.exists());
        // The mapping still reads the old library.
        assert_eq!(blob.bytes(), &old[..]);
        drop(blob);
        // The next start reads the new one, wherever the save left it.
        assert_eq!(Blob::of(dir.path(), true).bytes(), &new[..]);
        assert!(!dir.path().join(NEXT_FILE).exists());
    }

    /// The bytes at `at` of the pattern the test below writes.
    fn pattern(at: usize, out: &mut [u8]) {
        for (i, word) in out.chunks_exact_mut(4).enumerate() {
            let v = ((at / 4 + i) as u32).wrapping_mul(2_654_435_761).wrapping_add(1);
            word.copy_from_slice(&v.to_le_bytes());
        }
    }

    /// A file of `len` bytes (whole MiB) of [`pattern`], written past the
    /// system's cache: none of its pages is in memory afterwards. False
    /// where the folder's file system does not take such writes.
    fn write_uncached(path: &std::path::Path, len: usize) -> bool {
        use std::io::Write;
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH
        const UNCACHED: u32 = 0x2000_0000 | 0x8000_0000;
        const CHUNK: usize = 1 << 20;
        let Ok(mut file) = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(UNCACHED)
            .open(path)
        else {
            return false;
        };
        // Such writes want a buffer on a sector boundary.
        let mut store = vec![0u8; CHUNK + 4096];
        let start = store.as_ptr().align_offset(4096);
        for at in (0..len).step_by(CHUNK) {
            let chunk = &mut store[start..start + CHUNK];
            pattern(at, chunk);
            if file.write_all(chunk).is_err() {
                return false;
            }
        }
        true
    }

    /// The device loss of runs 72, 73 and 82: the library's file is
    /// replaced while it is mapped, and pages of the mapping that were not
    /// in memory then are read afterwards (in the runs: pages the trim let
    /// go and Windows gave to something else). With the file's handle kept
    /// open they still read as the old file. (With it closed, as before,
    /// all but the first few read as zeros on the PC this was found on.)
    #[test]
    fn a_replaced_library_file_still_reads_from_the_disk() {
        const LEN: usize = 8 << 20;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LIBRARY_FILE);
        if !write_uncached(&path, LEN) {
            return; // no uncached writes here: nothing to show
        }
        let mapped = Mapped::open_holding(&path, true).expect("the file, mapped");
        // A save: the new library, renamed over the mapped one.
        let tmp = path.with_extension("tmp");
        {
            let mut file = Mapped::create(&tmp, LEN).expect("a new file, mapped");
            file.bytes_mut().fill(0xEE);
        }
        replace_library(dir.path(), &tmp).unwrap();
        // Every page of the old mapping, read for the first time now.
        let mut expected = vec![0u8; 4096];
        for (page, bytes) in mapped.bytes().chunks(4096).enumerate() {
            pattern(page * 4096, &mut expected);
            assert!(bytes == &expected[..], "page {page} of the replaced library no longer reads as the old file");
        }
    }

    #[test]
    fn read_only_library_does_not_promote_pending_save() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join(LIBRARY_FILE);
        let next = dir.path().join(NEXT_FILE);
        std::fs::write(&current, b"published").unwrap();
        std::fs::write(&next, b"pending").unwrap();
        let reader = Blob::of(dir.path(), false);
        assert_eq!(reader.bytes(), b"published");
        assert_eq!(std::fs::read(&next).unwrap(), b"pending");
        drop(reader);
        assert_eq!(Blob::of(dir.path(), true).bytes(), b"pending");
        assert!(!next.exists());
    }

    #[test]
    #[ignore = "subprocess helper for pipeline_writer_lease_excludes_other_processes"]
    fn pipeline_writer_lease_child() {
        let dir = PathBuf::from(std::env::var_os("VICTORY_TEST_PIPELINE_WRITER_DIR").expect("test cache directory"));
        claim_writer(&dir).unwrap();
        claim_writer(&dir.join(".")).expect("the same canonical cache is reentrant");
        assert!(can_write(&dir));
        std::fs::write(dir.join("writer-ready"), b"ready").unwrap();
        loop {
            std::thread::park();
        }
    }

    #[test]
    fn pipeline_writer_lease_excludes_other_processes_and_releases_on_termination() {
        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let mut child = Child(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "pipeline::library::tests::pipeline_writer_lease_child"])
            .env("VICTORY_TEST_PIPELINE_WRITER_DIR", dir.path())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn().unwrap());
        let began = std::time::Instant::now();
        while !dir.path().join("writer-ready").exists() {
            assert!(child.0.try_wait().unwrap().is_none(), "the lease-owning child exited before its claim");
            assert!(began.elapsed() < std::time::Duration::from_secs(10), "the lease-owning child did not become ready");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let denied = match WriterLease::open(dir.path()) {
            Err(e) => e,
            Ok(_) => panic!("another process owns this cache"),
        };
        assert!(matches!(denied.raw_os_error(), Some(32 | 33)), "expected a sharing violation: {denied}");
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        // The file remains, but the operating system released the dead owner's handle.
        let lease = WriterLease::open(dir.path()).expect("a cancelled writer must not leave a stale lease");
        assert_eq!(lease.dir, std::fs::canonicalize(dir.path()).unwrap());
    }

    #[test]
    fn save_operation_owns_staging_until_publication() {
        let dir = tempfile::tempdir().unwrap();
        let saves = std::sync::Arc::new(Mutex::new(SaveState::default()));
        let tmp = dir.path().join(LIBRARY_FILE).with_extension("tmp");
        let first = begin_save(&saves, false).unwrap();
        std::fs::write(&tmp, b"background snapshot").unwrap();
        let started = std::sync::Arc::new(std::sync::Barrier::new(2));
        let final_save = {
            let (saves, started) = (saves.clone(), started.clone());
            let (dir, tmp) = (dir.path().to_owned(), tmp.clone());
            std::thread::spawn(move || {
                started.wait();
                let _operation = begin_save(&saves, true).unwrap();
                std::fs::write(&tmp, b"final snapshot").unwrap();
                publish_library(&dir, &tmp, &AtomicU64::new(1), 1).unwrap();
            })
        };
        started.wait();
        assert!(matches!(saves.try_lock(), Err(std::sync::TryLockError::WouldBlock)));
        assert_eq!(std::fs::read(&tmp).unwrap(), b"background snapshot");
        publish_library(dir.path(), &tmp, &AtomicU64::new(1), 1).unwrap();
        drop(first);
        final_save.join().unwrap();
        assert_eq!(Blob::of(dir.path(), true).bytes(), b"final snapshot");
        assert!(!tmp.exists());
    }

    #[test]
    fn failed_publication_remains_dirty_for_retry() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join(LIBRARY_FILE).with_extension("tmp");
        let current = dir.path().join(LIBRARY_FILE);
        let next = dir.path().join(NEXT_FILE);
        // Directories at both targets deterministically refuse replacement.
        std::fs::create_dir(&current).unwrap();
        std::fs::create_dir(&next).unwrap();
        std::fs::write(&tmp, b"complete snapshot").unwrap();
        let added = AtomicU64::new(3);
        assert!(publish_library(dir.path(), &tmp, &added, 3).is_err());
        assert_eq!(added.load(Ordering::Relaxed), 3);
        assert_eq!(std::fs::read(&tmp).unwrap(), b"complete snapshot");
        // New stores during publication must remain dirty after the retry.
        added.fetch_add(2, Ordering::Relaxed);
        std::fs::remove_dir(&next).unwrap();
        publish_library(dir.path(), &tmp, &added, 3).unwrap();
        assert_eq!(added.load(Ordering::Relaxed), 2);
        assert_eq!(std::fs::read(&next).unwrap(), b"complete snapshot");
    }

    #[test]
    fn deferred_stores_are_included_before_the_final_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let saves = Mutex::new(SaveState::default());
        let pending = Mutex::new(vec![1u64, 2, 3]);
        let added = AtomicU64::new(1);
        let _final_save = begin_save(&saves, true).unwrap();
        let mut stored = Vec::new();
        assert_eq!(drain_deferred(&pending, &added, |pipeline| {
            stored.push(*pipeline);
            *pipeline != 2
        }), 3);
        assert_eq!(stored, vec![1, 2, 3]);
        assert!(pending.lock().unwrap().is_empty());
        let snapshot = added.load(Ordering::Relaxed);
        assert_eq!(snapshot, 3, "the snapshot must include successful deferred stores");
        let tmp = dir.path().join(LIBRARY_FILE).with_extension("tmp");
        std::fs::write(&tmp, snapshot.to_le_bytes()).unwrap();
        publish_library(dir.path(), &tmp, &added, snapshot).unwrap();
        assert_eq!(added.load(Ordering::Relaxed), 0);
        assert_eq!(Blob::of(dir.path(), true).bytes(), &snapshot.to_le_bytes()[..]);
    }

    #[test]
    fn concurrent_write_atomically_never_fails_or_truncates() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("host-pipelines.bin");
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let target = target.clone();
                std::thread::spawn(move || {
                    let payload = vec![b'a' + t as u8; 4096];
                    for _ in 0..30 {
                        write_atomically(&target, &payload).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let final_bytes = std::fs::read(&target).unwrap();
        assert_eq!(final_bytes.len(), 4096);
        assert!(final_bytes.iter().all(|&b| b == final_bytes[0]));
    }
}
