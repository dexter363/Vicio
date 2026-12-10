//! Opt-in scalar producer and off-thread snapshot adapter.
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static PRESENT_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
#[derive(Default)]
struct FileTime { low: u32, high: u32 }
#[repr(C)]
#[derive(Default)]
struct SystemTime { year: u16, month: u16, weekday: u16, day: u16, hour: u16, minute: u16, second: u16, millis: u16 }

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut std::ffi::c_void;
    fn GetProcessTimes(process: *mut std::ffi::c_void, created: *mut FileTime, exited: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn FileTimeToSystemTime(time: *const FileTime, result: *mut SystemTime) -> i32;
    fn QueryPerformanceFrequency(value: *mut i64) -> i32;
    fn QueryPerformanceCounter(value: *mut i64) -> i32;
}

static TRIED: AtomicBool = AtomicBool::new(false);

fn asked(var: &str) -> bool {
    std::env::var_os(var).is_some_and(|v| v == "1")
}

/// Starts the in-process stack sampler when the thread stacks HUD is on, and the
/// script-backed capture worker the first time hitch auto capture or F11 capture is
/// on (at launch or from the F1 menu); tells a running worker which captures to take.
pub(super) fn start() {

    let (stacks, automatic, manual) = (asked("VICTORY_STACK_REPLAY"), asked("VICTORY_HITCH_SNAPSHOTS"), asked("VICTORY_PANIC_CAPTURE"));
    super::panel::stacks_on().store(stacks, Ordering::Relaxed);
    if stacks {
        super::stacks::start();
    }
    victory_core::hitches::set_modes(automatic, manual, false);
    if !(automatic || manual) || TRIED.swap(true, Ordering::AcqRel) {
        return;
    }

    // Hashing the exe takes tens of milliseconds; it stays off the caller's thread.
    let _ = std::thread::Builder::new().name("hitch-capture-start".into()).spawn(|| {
        if let Err(error) = initialize() {
            tracing::warn!(%error, "hitch_capture=disabled reason=initialization");
        }
    });
}

fn initialize() -> io::Result<()> {
    let executable = std::env::current_exe()?;
    let executable_sha256 = match std::env::var_os("VICTORY_HITCH_EXE_SHA256").filter(|v| !v.is_empty()) {
        Some(given) => given.to_string_lossy().into_owned(),
        None => crate::resource::sha256(&std::fs::read(&executable)?)
            .ok_or_else(|| io::Error::other("executable SHA256 failed"))?
            .iter().map(|b| format!("{b:02x}")).collect(),
    };
    if executable_sha256.len() != 64 || !executable_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("VICTORY_HITCH_EXE_SHA256 must be SHA256 hex"));
    }
    let stack_script = match std::env::var_os("VICTORY_THREAD_SNAPSHOT_SCRIPT").filter(|v| !v.is_empty()) {
        Some(given) => PathBuf::from(given),
        None => executable.with_file_name("thread-snapshot.ps1"),
    };
    let log_root = std::env::var_os("VICTORY_LOG_FILE").filter(|v| !v.is_empty())
        .and_then(|v| PathBuf::from(v).parent().map(PathBuf::from))
        .or_else(|| std::env::var_os("VICTORY_HITCH_LOG_ROOT").map(PathBuf::from))
        .ok_or_else(|| io::Error::other("effective log file or explicit hitch log root is required"))?;
    if !stack_script.is_absolute() || !log_root.is_absolute() {
        return Err(io::Error::other("snapshot script and log root must be absolute"));
    }
    let (mut created, mut exited, mut kernel, mut user) = (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
    let mut system = SystemTime::default();
    let mut frequency = 0;
    // SAFETY: valid local output storage and the current process pseudo-handle.
    unsafe {
        if GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) == 0
            || FileTimeToSystemTime(&created, &mut system) == 0
            || QueryPerformanceFrequency(&mut frequency) == 0 || frequency <= 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let birth = (u64::from(created.high) << 32) | u64::from(created.low);
    // FILETIME's remaining 100ns digits are retained; SYSTEMTIME alone truncates them.
    let fraction = birth % 10_000_000;
    let birth_utc = format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:07}Z", system.year, system.month, system.day, system.hour, system.minute, system.second, fraction);
    victory_core::hitches::set_state_provider(snapshot_state);
    if victory_core::hitches::start(victory_core::hitches::Config {
        process_id: std::process::id(), process_birth_filetime: birth,
        process_birth_utc: birth_utc, executable_path: executable,
        executable_sha256, log_root, stack_script, qpc_frequency: frequency as u64,
    })? { ACTIVE.store(true, Ordering::Release); }
    Ok(())
}

pub(super) fn frame(_title_frame: u64) {
    if !ACTIVE.load(Ordering::Relaxed) { return; }
    // Replay/benchmark callers can reset their own frame numbers. This token
    // identifies successful host Present returns in one process instead.
    let Ok(frame) = PRESENT_SEQUENCE.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1)) else { return; };
    let mut qpc = 0;
    // SAFETY: one local LARGE_INTEGER output.
    if unsafe { QueryPerformanceCounter(&mut qpc) } != 0 && qpc > 0 {
        victory_core::hitches::frame(frame, qpc as u64, super::thread_id());
    }
}


// Worker-only scalar/environment snapshot. No GPU waits, readback or resource scan.
fn snapshot_state() -> Vec<(String, String)> {
    let shader = crate::shader_cache::counts();
    let pipeline = crate::pipeline::cache_counts();
    let mut out = vec![
        ("fps_tenths_latest_periodic".into(), super::METER_FPS_TENTHS.load(Ordering::Relaxed).to_string()),
        ("shader_hits".into(), shader.0.to_string()), ("shader_misses".into(), shader.1.to_string()),
        ("pso_pending".into(), pipeline.0.to_string()), ("pso_create_attempts".into(), pipeline.1.to_string()), ("pso_loaded".into(), pipeline.2.to_string()),
        ("copy_back_us_resetting".into(), super::COPY_BACK[0].load(Ordering::Relaxed).to_string()),
        ("copy_back_bytes_resetting".into(), super::COPY_BACK[1].load(Ordering::Relaxed).to_string()),
        ("bindings_resources_residency".into(), "unavailable: no qualified read-only inventory".into()),
    ];
    out.extend(super::menu::capture_settings());
    out
}
