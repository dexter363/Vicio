//! The settle timeline (`VICTORY_SETTLE_TIMELINE=1`): every 250 ms one
//! tab-separated row in `VICTORY_HOME/logs/settle-timeline.tsv` of what moves
//! while a scene streams in: frames and the longest frame, draws dropped,
//! pipelines waiting, shader translations, textures uploaded, texture
//! refresh time, process CPU, the changes of page mappings and the waits for
//! them, the waits for flights to settle, and the columns other crates add through
//! [`register`]. Counters are cumulative here and differenced by the
//! sampler, so the per-second stats lines that reset their own are untouched.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A counter the sampler reports per row.
#[derive(Clone, Copy)]
pub enum Count {
    Frames,
    DroppedDraws,
    RefreshUs,
    HashUs,
    DetileUs,
    ReadUs,
    /// Changes of what title memory shows: how many, and the time each held the mapping lock,
    /// from asking for it.
    Mappings,
    MappingUs,
    /// Time readers of title memory in place waited for a change of mapping.
    MapWaitUs,
    /// Time submissions waited for flights to settle.
    SettleUs,
}

const COUNTS: usize = 10;
static TOTALS: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
static FRAME_MAX_US: AtomicU64 = AtomicU64::new(0);
static LAST_FRAME_US: AtomicU64 = AtomicU64::new(0);

/// Extra columns: names, and a function that appends one value per name to
/// a row (each call covers the interval since its previous one).
type Columns = (&'static [&'static str], fn(&mut Vec<String>));
static EXTRA: Mutex<Vec<Columns>> = Mutex::new(Vec::new());

/// Whether the timeline is on.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_SETTLE_TIMELINE"))
}

/// Adds `n` to a counter.
#[inline]
pub fn add(count: Count, n: u64) {
    if on() {
        TOTALS[count as usize].fetch_add(n, Ordering::Relaxed);
    }
}

/// Adds columns of another crate; only those registered before the first
/// row are written.
pub fn register(names: &'static [&'static str], sample: fn(&mut Vec<String>)) {
    if on() {
        EXTRA.lock().unwrap_or_else(|e| e.into_inner()).push((names, sample));
    }
}

fn clock() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// Counts a presented frame and its time since the last; starts the sampler
/// on the first.
pub(crate) fn presented() {
    if !on() {
        return;
    }
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        if let Err(e) = std::thread::Builder::new().name("settle timeline".into()).spawn(sampler) {
            tracing::warn!(error = %e, "settle timeline: no sampler thread");
        }
    });
    let now = clock().elapsed().as_micros() as u64;
    let last = LAST_FRAME_US.swap(now, Ordering::Relaxed);
    if last != 0 {
        FRAME_MAX_US.fetch_max(now - last, Ordering::Relaxed);
    }
    TOTALS[Count::Frames as usize].fetch_add(1, Ordering::Relaxed);
}

/// The process's user and kernel CPU time in microseconds.
#[cfg(windows)]
fn process_cpu() -> (u64, u64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut a, mut b, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the pseudo handle of this process and four FILETIMEs we own.
    if unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut kernel, &mut user) } == 0 {
        return (0, 0);
    }
    let us = |t: FILETIME| ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) / 10;
    (us(user), us(kernel))
}

#[cfg(not(windows))]
fn process_cpu() -> (u64, u64) {
    (0, 0)
}

fn path() -> std::path::PathBuf {
    let log_dir = std::env::var_os("VICTORY_LOG_FILE")
        .and_then(|file| std::path::Path::new(&file).parent().map(std::path::Path::to_path_buf));
    let dir = log_dir
        .or_else(|| victory_core::config::home_override().map(|home| home.join("logs")))
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let _ = std::fs::create_dir_all(&dir);
    dir.join("settle-timeline.tsv")
}

fn sampler() {
    const NAMES: [&str; 20] = [
        "unix_ms", "t_s", "fps", "frame_max_ms", "dropped_draws", "pipelines_waiting", "pipelines_created",
        "shaders_translated", "shader_cache_hits", "textures_uploaded", "refresh_ms", "texture_hash_ms",
        "texture_detile_ms", "texture_read_ms",
        "user_cores", "kernel_cores", "mappings", "mapping_ms", "map_wait_ms", "settle_wait_ms",
    ];
    let path = path();
    let file = match std::fs::File::create(&path) {
        Ok(file) => file,
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "settle timeline: cannot create");
            return;
        }
    };
    let mut out = std::io::BufWriter::new(file);
    let extra: Vec<Columns> = EXTRA.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut header: Vec<&str> = NAMES.to_vec();
    header.extend(extra.iter().flat_map(|(names, _)| names.iter().copied()));
    let _ = writeln!(out, "{}", header.join("\t"));
    tracing::info!(path = %path.display(), columns = header.len(), "settle timeline: writing a row every 250 ms");

    let mut last = [0u64; COUNTS];
    let mut last_totals = [0u64; 4];
    let mut last_cpu = process_cpu();
    let mut last_at = Instant::now();
    let mut row: Vec<String> = Vec::with_capacity(header.len());
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let now: [u64; COUNTS] = std::array::from_fn(|i| TOTALS[i].load(Ordering::Relaxed));
        let d: [u64; COUNTS] = std::array::from_fn(|i| now[i] - last[i]);
        last = now;
        let secs = last_at.elapsed().as_secs_f64();
        last_at = Instant::now();
        let cpu = process_cpu();
        let cores = |a: u64, b: u64| (a.saturating_sub(b)) as f64 / 1e6 / secs;
        let (hits, misses) = crate::shader_cache::counts();
        let (waiting, created, _) = crate::pipeline::make_counts();
        let unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |t| t.as_millis());

        row.clear();
        row.push(unix_ms.to_string());
        row.push(format!("{:.2}", clock().elapsed().as_secs_f64()));
        row.push(format!("{:.1}", d[Count::Frames as usize] as f64 / secs));
        row.push(format!("{:.1}", FRAME_MAX_US.swap(0, Ordering::Relaxed) as f64 / 1e3));
        row.push(d[Count::DroppedDraws as usize].to_string());
        row.push(waiting.to_string());
        let totals = [created, misses, hits, crate::draw::heap_textures()];
        for (total, last) in totals.iter().zip(&mut last_totals) {
            row.push(total.saturating_sub(*last).to_string());
            *last = *total;
        }
        row.push(format!("{:.1}", d[Count::RefreshUs as usize] as f64 / 1e3));
        for c in [Count::HashUs, Count::DetileUs, Count::ReadUs] {
            row.push(format!("{:.1}", d[c as usize] as f64 / 1e3));
        }
        row.push(format!("{:.2}", cores(cpu.0, last_cpu.0)));
        row.push(format!("{:.2}", cores(cpu.1, last_cpu.1)));
        last_cpu = cpu;
        row.push(d[Count::Mappings as usize].to_string());
        for c in [Count::MappingUs, Count::MapWaitUs, Count::SettleUs] {
            row.push(format!("{:.1}", d[c as usize] as f64 / 1e3));
        }
        for (names, sample) in &extra {
            let before = row.len();
            sample(&mut row);
            row.resize(before + names.len(), String::new());
        }
        let _ = writeln!(out, "{}", row.join("\t"));
        let _ = out.flush();
    }
}
