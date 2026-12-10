//! `VICTORY_PIPELINE_BLOBS=1`: compiled host pipelines kept on disk, one
//! cached blob each, in place of the host's pipeline library
//! (`super::library`).
//!
//! Each host pipeline's own cache, `GetCachedBlob`, is kept in a file of
//! its own, named by a hash of all that its host description holds
//! (`super::library::name`: kind, root signature, the translated shaders'
//! code, which changes when a translation does, and the graphics state),
//! and handed back at creation as `D3D12_CACHED_PIPELINE_STATE`. A pipeline
//! is written once, when it is made, and nothing written is written again.
//!
//! - An entry is `blobs/<first two hex digits>/<the rest>` beside the
//!   library's file: a header of ours (a tag, the blob's length and a hash
//!   of it), then the host's blob. A file that is short, of another tag or
//!   whose hash does not match is counted as damaged, deleted and taken as
//!   absent.
//! - Entries are written once, by one writer thread below normal priority
//!   fed by a channel, to a temporary name and renamed when complete: a
//!   file under an entry's name is always whole. The one lock shared with
//!   creation is the map of blobs still queued, held for a lookup, an
//!   insert or a removal and never over a disk call. What the queue holds
//!   when the process is killed is lost and compiled again by the next run.
//! - The host refuses a blob of another adapter or driver
//!   (`D3D12_ERROR_ADAPTER_NOT_FOUND`, `D3D12_ERROR_DRIVER_VERSION_MISMATCH`)
//!   or of another description (`E_INVALIDARG`). After any failure with a
//!   blob the entry is deleted, the pipeline created without it, the code
//!   counted, and the entry written anew.
//! - A pipeline whose root signature has static samplers is stored like the
//!   others; `VICTORY_PIPELINE_BLOBS_STATIC_SAMPLERS=0` makes those every
//!   run and stores none ([`with_static_samplers`]), as the library does
//!   (`super::library::with_static_samplers`).
//!
//! From larp's `larp-gpu/src/pipeline/blobs.rs` (GPL-3.0-or-later).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;

use super::library;

/// Whether pipelines are kept as blobs (off unless the variable is `1`).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PIPELINE_BLOBS").is_some_and(|v| v == "1"))
}

/// Whether pipelines with static samplers are kept too (on unless
/// `VICTORY_PIPELINE_BLOBS_STATIC_SAMPLERS=0`).
fn static_samplers_stored() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PIPELINE_BLOBS_STATIC_SAMPLERS").is_none_or(|v| v != "0"))
}

thread_local! {
    /// Whether the pipeline this thread makes is neither looked up nor
    /// stored ([`with_static_samplers`]).
    static FRESH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The pipelines this thread makes while the guard lives have static
/// samplers (`samplers`): with `VICTORY_PIPELINE_BLOBS_STATIC_SAMPLERS=0`
/// they are made, never created from or stored as a blob.
pub(crate) fn with_static_samplers(samplers: bool) -> StaticSamplers {
    StaticSamplers(FRESH.replace(samplers && !static_samplers_stored()))
}

/// Gives back the setting before [`with_static_samplers`] when dropped.
pub(crate) struct StaticSamplers(bool);

impl Drop for StaticSamplers {
    fn drop(&mut self) {
        FRESH.set(self.0);
    }
}

/// The entries' folder: `blobs` in the library's.
fn entries() -> Option<&'static PathBuf> {
    static ENTRIES: OnceLock<PathBuf> = OnceLock::new();
    if let Some(entries) = ENTRIES.get() {
        return Some(entries);
    }
    let dir = library::folder()?;
    Some(ENTRIES.get_or_init(|| dir.join("blobs")))
}

/// The entry's file for the pipeline named `name` (`library::name`, 32 hex
/// digits).
fn path_of(dir: &Path, name: &str) -> PathBuf {
    let split = name.len().min(2);
    dir.join(&name[..split]).join(&name[split..])
}

/// An entry's header: [`TAG`], the blob's length (u64, little-endian) and
/// the first 16 bytes of its blake3 hash; the blob follows.
const TAG: &[u8; 8] = b"VICBLOB1";
const HEADER: usize = 8 + 8 + 16;

fn header(blob: &[u8]) -> [u8; HEADER] {
    let mut header = [0u8; HEADER];
    header[..8].copy_from_slice(TAG);
    header[8..16].copy_from_slice(&(blob.len() as u64).to_le_bytes());
    header[16..].copy_from_slice(&blake3::hash(blob).as_bytes()[..16]);
    header
}

/// What [`read`] found for a pipeline.
enum Found {
    /// The host's blob.
    Blob(Arc<[u8]>),
    /// No entry.
    Absent,
    /// An entry that is short, of another tag or whose hash does not match.
    Damaged,
}

/// Whether `bytes` are a whole entry: its header, then the blob it tells of.
fn whole(bytes: &[u8]) -> bool {
    bytes.len() >= HEADER
        && &bytes[..8] == TAG
        && u64::from_le_bytes(bytes[8..16].try_into().unwrap_or_default()) == (bytes.len() - HEADER) as u64
        && bytes[16..HEADER] == blake3::hash(&bytes[HEADER..]).as_bytes()[..16]
}

/// The entry named `name`: still in the writer's queue, or on disk in `dir`.
fn read(dir: &Path, name: &str) -> Found {
    if let Some(blob) = QUEUED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|q| q.get(name)) {
        return Found::Blob(blob.clone());
    }
    match std::fs::read(path_of(dir, name)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Found::Absent,
        Err(_) => Found::Damaged,
        Ok(bytes) if whole(&bytes) => Found::Blob(Arc::from(&bytes[HEADER..])),
        Ok(_) => Found::Damaged,
    }
}

struct Counts {
    /// Pipelines created with their blob.
    loaded: AtomicU64,
    /// Blobs the host refused, and entries found damaged: each deleted.
    refused: AtomicU64,
    damaged: AtomicU64,
    /// Pipelines made without a blob, and those of them never stored
    /// ([`with_static_samplers`], or no cache folder).
    made: AtomicU64,
    not_kept: AtomicU64,
    /// Entries written, and their bytes (header included); writes that
    /// failed; `GetCachedBlob` calls that failed or gave nothing.
    written: AtomicU64,
    written_bytes: AtomicU64,
    write_failed: AtomicU64,
    blob_failed: AtomicU64,
    /// Entries in the writer's queue now, and the most at once.
    queue: AtomicU64,
    queue_peak: AtomicU64,
}

static COUNTS: Counts = Counts {
    loaded: AtomicU64::new(0),
    refused: AtomicU64::new(0),
    damaged: AtomicU64::new(0),
    made: AtomicU64::new(0),
    not_kept: AtomicU64::new(0),
    written: AtomicU64::new(0),
    written_bytes: AtomicU64::new(0),
    write_failed: AtomicU64::new(0),
    blob_failed: AtomicU64::new(0),
    queue: AtomicU64::new(0),
    queue_peak: AtomicU64::new(0),
};

/// Blobs the host refused at creation, by result code.
static REFUSED: Mutex<BTreeMap<i32, u64>> = Mutex::new(BTreeMap::new());

/// Blobs handed to the writer and not on disk yet, by name: a second
/// pipeline of the same name meanwhile is given this one.
static QUEUED: Mutex<Option<HashMap<String, Arc<[u8]>>>> = Mutex::new(None);

/// The pipeline named `name`: by `create` with its cached blob if there is
/// one, else (or if the host refuses it) by `create(None)`, its blob then
/// queued for the writer. Returned at once in every case.
pub(crate) fn pipeline(
    name: &str,
    create: impl Fn(Option<&[u8]>) -> windows::core::Result<ID3D12PipelineState>,
) -> windows::core::Result<ID3D12PipelineState> {
    if library::named(name) {
        return Err(windows::core::Error::new(windows::Win32::Foundation::E_ABORT, "named only"));
    }
    let create = |cached: Option<&[u8]>| {
        library::CREATE_ATTEMPTS.fetch_add(1, Relaxed);
        create(cached)
    };
    let dir = entries().filter(|_| !FRESH.get());
    let mut replace = false;
    match dir.map_or(Found::Absent, |dir| read(dir, name)) {
        Found::Blob(blob) => {
            let made = {
                let _call = library::call("load", name);
                create(Some(&blob))
            };
            match made {
                Ok(pso) => {
                    COUNTS.loaded.fetch_add(1, Relaxed);
                    library::LOADED.fetch_add(1, Relaxed);
                    return Ok(pso);
                }
                Err(e) => {
                    let first = {
                        let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
                        let first = refused.is_empty();
                        *refused.entry(e.code().0).or_default() += 1;
                        first
                    };
                    if first {
                        tracing::info!(
                            error = %e,
                            "pipeline blobs: the host refused a cached blob (another driver or adapter, or a damaged \
                             blob), its entry is deleted and the pipeline made without it; the stats line has them by code"
                        );
                    }
                    COUNTS.refused.fetch_add(1, Relaxed);
                    replace = true;
                }
            }
        }
        Found::Absent => {}
        Found::Damaged => {
            COUNTS.damaged.fetch_add(1, Relaxed);
            replace = true;
        }
    }
    if let Some(dir) = dir.filter(|_| replace) {
        let _ = std::fs::remove_file(path_of(dir, name));
    }
    let pso = {
        let _call = library::call("make", name);
        create(None)?
    };
    COUNTS.made.fetch_add(1, Relaxed);
    library::MADE.fetch_add(1, Relaxed);
    if dir.is_none() {
        COUNTS.not_kept.fetch_add(1, Relaxed);
        return Ok(pso);
    }
    // SAFETY: a live pipeline; the blob is copied out before it is let go.
    let blob = unsafe { pso.GetCachedBlob() }.map(|blob| {
        // SAFETY: the blob's own bytes, alive until it is released.
        let bytes = unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) };
        Arc::<[u8]>::from(bytes)
    });
    match blob {
        Ok(blob) if !blob.is_empty() => queue(name, blob, replace),
        Ok(_) => {
            COUNTS.blob_failed.fetch_add(1, Relaxed);
        }
        Err(e) => {
            if COUNTS.blob_failed.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(error = %e, "pipeline blobs: the host gave none for a pipeline, it is compiled again by the next run");
            }
        }
    }
    Ok(pso)
}

/// An entry for the writer: written unless one is there already, or over it
/// (`replace`: the one there was refused or damaged).
struct Job {
    name: String,
    blob: Arc<[u8]>,
    replace: bool,
}

/// Hands `blob` to the writer.
fn queue(name: &str, blob: Arc<[u8]>, replace: bool) {
    QUEUED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(name.to_owned(), blob.clone());
    COUNTS.queue_peak.fetch_max(COUNTS.queue.fetch_add(1, Relaxed) + 1, Relaxed);
    if !send(Job { name: name.to_owned(), blob, replace }) {
        forget(name);
    }
}

/// The entry named `name` is no longer in the queue.
fn forget(name: &str) {
    if let Some(queued) = QUEUED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        queued.remove(name);
    }
    COUNTS.queue.fetch_sub(1, Relaxed);
}

/// Sends `job` to the writer, started on first use; whether it went.
fn send(job: Job) -> bool {
    static WRITER: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();
    let writer = WRITER.get_or_init(|| {
        let (sender, jobs) = channel::<Job>();
        let spawned = std::thread::Builder::new().name("victory-pipeline-blobs".into()).spawn(move || {
            // Below the title's threads and ours that it waits for.
            // SAFETY: a plain call on our own thread.
            unsafe {
                use windows::Win32::System::Threading::*;
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            for job in jobs {
                write(&job.name, &job.blob, job.replace);
                forget(&job.name);
                say_soon();
            }
        });
        match spawned {
            Ok(_) => Some(Mutex::new(sender)),
            Err(e) => {
                tracing::warn!(error = %e, "pipeline blobs: no thread to write them, pipelines are not kept");
                None
            }
        }
    });
    writer
        .as_ref()
        .is_some_and(|sender| sender.lock().unwrap_or_else(|e| e.into_inner()).send(job).is_ok())
}

/// Writes the entry named `name` (the writer's thread): to a temporary
/// name beside it, renamed over it when whole.
fn write(name: &str, blob: &[u8], replace: bool) {
    let Some(dir) = entries() else { return };
    let path = path_of(dir, name);
    if !replace && path.is_file() {
        return;
    }
    let tmp = path.with_extension("tmp");
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| {
            use std::io::Write;
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(&header(blob))?;
            file.write_all(blob)
        })
        .and_then(|()| std::fs::rename(&tmp, &path));
    match written {
        Ok(()) => {
            COUNTS.written.fetch_add(1, Relaxed);
            COUNTS.written_bytes.fetch_add((HEADER + blob.len()) as u64, Relaxed);
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            if COUNTS.write_failed.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(error = %e, path = %path.display(), "pipeline blobs: an entry was not written");
            }
        }
    }
}

/// A sum that differs whenever a pipeline was created or an entry written.
fn changes() -> u64 {
    [&COUNTS.loaded, &COUNTS.refused, &COUNTS.damaged, &COUNTS.made, &COUNTS.written, &COUNTS.write_failed]
        .iter()
        .map(|c| c.load(Relaxed))
        .sum()
}

/// [`changes`] when the counts were last said.
static SAID: AtomicU64 = AtomicU64::new(0);

/// Says the counts at most every 20 s, if any changed since they were last
/// said; called by the pipeline workers and the writer after each piece of
/// work.
pub(crate) fn say_soon() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if !on() {
        return;
    }
    let (now, last) = (crate::host::now_ms(), LAST.load(Relaxed));
    if now < last + 20_000
        || SAID.load(Relaxed) == changes()
        || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err()
    {
        return;
    }
    say();
}

/// At the end of a run: waits up to 2 s for the writer's queue to be
/// written, then says the counts if any changed.
pub(crate) fn end() {
    if !on() {
        return;
    }
    let began = Instant::now();
    while COUNTS.queue.load(Relaxed) > 0 && began.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(10));
    }
    if SAID.load(Relaxed) != changes() {
        say();
    }
}

/// The counts' line.
fn say() {
    SAID.store(changes(), Relaxed);
    let refused_codes = {
        let refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
        refused.iter().map(|(code, n)| format!("{n} with {:#x}", *code as u32)).collect::<Vec<_>>().join(", ")
    };
    tracing::info!(
        target: "stats",
        loaded = COUNTS.loaded.load(Relaxed),
        refused = COUNTS.refused.load(Relaxed),
        refused_codes = %refused_codes,
        damaged = COUNTS.damaged.load(Relaxed),
        made = COUNTS.made.load(Relaxed),
        made_not_kept = COUNTS.not_kept.load(Relaxed),
        written = COUNTS.written.load(Relaxed),
        written_bytes = COUNTS.written_bytes.load(Relaxed),
        write_failed = COUNTS.write_failed.load(Relaxed),
        no_blob_from_host = COUNTS.blob_failed.load(Relaxed),
        queue = COUNTS.queue.load(Relaxed),
        queue_peak = COUNTS.queue_peak.load(Relaxed),
        "pipeline.blobs"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_whole_only_with_its_header_and_all_of_its_blob() {
        let blob = b"the host's blob".repeat(9);
        let mut entry = header(&blob).to_vec();
        entry.extend_from_slice(&blob);
        assert!(whole(&entry));
        assert!(!whole(&entry[..entry.len() - 1]), "a short entry");
        assert!(!whole(&entry[..HEADER - 1]), "less than a header");
        let mut other = entry.clone();
        other[0] ^= 1;
        assert!(!whole(&other), "another tag");
        let last = entry.len() - 1;
        entry[last] ^= 1;
        assert!(!whole(&entry), "a changed blob");
    }

    #[test]
    fn an_entry_on_disk_is_read_back_and_a_short_one_is_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let name = "0123456789abcdef0123456789abcdef";
        assert!(matches!(read(dir.path(), name), Found::Absent));
        let path = path_of(dir.path(), name);
        assert_eq!(path, dir.path().join("01").join("23456789abcdef0123456789abcdef"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let blob = [7u8; 300];
        let mut entry = header(&blob).to_vec();
        entry.extend_from_slice(&blob);
        std::fs::write(&path, &entry).unwrap();
        assert!(matches!(read(dir.path(), name), Found::Blob(b) if b[..] == blob[..]));
        std::fs::write(&path, &entry[..100]).unwrap();
        assert!(matches!(read(dir.path(), name), Found::Damaged));
    }
}
