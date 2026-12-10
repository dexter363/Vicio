//! The F1 settings menu. F1 shows and hides it while our window has the
//! focus; Up/Down pick a setting, Left/Right change it, Enter runs the line
//! picked (save, save and restart, preload shaders, reset, close), Esc
//! closes. Preloading saves, ends this run and has the launcher make every
//! shader before the title starts again (`VICTORY_PRELOAD=1`, `victory
//! preload`); it asks for a second Enter first. While it is
//! shown the title sees no keyboard (`crate::SETTINGS_MENU_OPEN`, read by the
//! input module); a pad still works.
//!
//! A setting marked LIVE applies at once; any other is read once at start, so
//! a change is saved to the file `VICTORY_MENU_FILE` names (the launcher
//! applies it over its launch line at every start) and takes effect at the next
//! start. Enter on such a changed setting, or "SAVE AND RESTART", saves and
//! starts the launcher again (`VICTORY_MENU_PLAY`, with `VICTORY_MENU_ARGS`),
//! ending this run. The `VICTORY_MENU_...` settings are the launcher's own choices
//! (DLSS mode, frame generation, frame rate, console, picture size), which it
//! turns into the layer's switches; the others are the switches themselves.
//!
//! In every build, as the stats panel is. Drawn as
//! that panel is: white text on a black box, copied onto the swap chain's
//! buffer, in the middle of the picture.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_DOWN, VK_ESCAPE, VK_F1, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::font::{colours, glyph};
use super::{Host, HostList, transition};

const GLYPH: (u32, u32) = (5, 7);
const CELL: (u32, u32) = (6, 9);
const COLUMNS: u32 = 60;
/// Lines of the box: a title, a help line, a blank, the settings shown, a
/// blank, what the line picked does (`ABOUT`, else blank) and a note.
const ROWS: usize = 20;
const LINES: u32 = ROWS as u32 + 8;
/// The action that preloads shaders, and what is said of it while it is picked.
const PRELOAD: usize = 2;
const ABOUT_PRELOAD: [&str; 3] = [
    "MAKES EVERY SHADER AHEAD, THEN STARTS THE GAME AGAIN.",
    "TAKES A WHILE: MAYBE A LONG TIME, DEPENDING ON HARDWARE.",
    "A LATER UPDATE OF THIS BUILD MAY NEED A NEW PRELOAD.",
];
/// The setting that turns MFG Unlocker on, and what is said of it while it is picked.
const MFG: &str = "VICTORY_MFG_UNLOCKER";
const ABOUT_MFG: [&str; 3] = [
    "A MOD, NOT OURS: DLSS FRAME GEN ON RTX 20 AND 30 CARDS.",
    "ON: DOWNLOADED FROM ITS GITHUB AT THE NEXT START, THEN RUN.",
    "NVIDIA DOES NOT SUPPORT IT. IF THE GAME FAILS, TURN IT OFF.",
];
/// The note after the first Enter on it: the second one does it.
const CONFIRM_PRELOAD: &str = "ENTER AGAIN: SAVE, CLOSE THE GAME AND PRELOAD";
const RIM: u32 = 4;
const UPLOADS: usize = 4;

/// A setting: the variable, its name in the menu, the values it takes
/// (`""`: not set, the build's own default), and whether a change applies at once.
struct Item {
    var: &'static str,
    label: &'static str,
    values: &'static [(&'static str, &'static str)],
    live: bool,
}

const ON_UNSET: &[(&str, &str)] = &[("1", "ON"), ("", "OFF")];
const UNSET_ON: &[(&str, &str)] = &[("", "OFF"), ("1", "ON")];
const STAGES: &[(&str, &str)] = &[("2", "2"), ("1", "1"), ("0", "0 OFF")];

/// The first value of each is what the launcher starts with.
#[rustfmt::skip]
const ITEMS: &[Item] = &[
    // The launcher's own choices.
    Item { var: "VICTORY_MENU_DLSS", label: "DLSS", values: &[("quality", "QUALITY"), ("balanced", "BALANCED"), ("performance", "PERFORMANCE"), ("dlaa", "DLAA (NATIVE)"), ("off", "OFF")], live: false },
    Item { var: "VICTORY_MENU_FRAMEGEN", label: "FRAME GENERATION", values: &[("0", "OFF"), ("2", "2X"), ("3", "3X"), ("4", "4X"), ("5", "5X"), ("6", "6X (MOST)")], live: false },
    // DLSS Frame Generation where it runs (RTX 40 and later), else AMD's FSR 3 (2X only).
    Item { var: "VICTORY_MENU_FG_TYPE", label: "FRAME GEN TYPE", values: &[("auto", "AUTO"), ("dlss", "DLSS"), ("fsr", "FSR 3 (OLDER CARDS)")], live: false },
    // Someone else's mod (apps\victory\src\play.rs): downloaded at the next start, then loaded.
    Item { var: MFG, label: "MFG UNLOCKER (MOD, RTX 20/30)", values: UNSET_ON, live: false },
    Item { var: "VICTORY_MENU_FPS", label: "FRAME RATE CAP", values: &[("1000", "NONE"), ("120", "120"), ("60", "60"), ("30", "30 (THE GAME)")], live: false },
    Item { var: "VICTORY_FPS_LINE", label: "FPS AT THE TOP", values: &[("1", "ON"), ("0", "OFF")], live: true },
    Item { var: "VICTORY_PERF_GRAPH", label: "FRAME TIME GRAPH", values: &[("1", "ON"), ("0", "OFF")], live: true },
    Item { var: "VICTORY_PANEL", label: "STATS PANEL (F3)", values: &[("0", "OFF"), ("1", "ON")], live: true },
    Item { var: "VICTORY_STACK_REPLAY", label: "THREAD STACKS HUD", values: UNSET_ON, live: true },
    Item { var: "VICTORY_HITCH_SNAPSHOTS", label: "HITCH AUTO CAPTURE", values: UNSET_ON, live: true },
    Item { var: "VICTORY_PANIC_CAPTURE", label: "PANIC CAPTURE (F11)", values: UNSET_ON, live: true },
    Item { var: "VICTORY_PIPELINE_WAIT_MS", label: "NEW SHADER DRAW WAIT (MS)", values: &[("30", "30 (BRIEF POP-IN)"), ("0", "0 (MOST POP-IN)"), ("100", "100"), ("500", "500 (HITCHES)")], live: true },
    Item { var: "VICTORY_FULLSCREEN", label: "FULLSCREEN (NO BORDER)", values: UNSET_ON, live: true },
    Item { var: "VICTORY_MOUSE_CAPTURE", label: "MOUSE CAPTURE", values: &[("1", "ON"), ("0", "OFF")], live: true },
    Item { var: "VICTORY_IME_ENGLISH", label: "ENGLISH KEYBOARD", values: UNSET_ON, live: false },
    Item { var: "VICTORY_MENU_CONSOLE", label: "CONSOLE", values: &[("series-x", "SERIES X"), ("series-s", "SERIES S (FASTER)")], live: false },
    Item { var: "VICTORY_MENU_RES", label: "SERIES X PICTURE", values: &[("1440", "2560X1440"), ("1080to1440", "1080P TO 1440P"), ("4k", "3840X2160")], live: false },
    // The layer's switches.
    Item { var: "VICTORY_DLSS_PRESET", label: "DLSS MODEL", values: &[("", "DEFAULT"), ("k", "K"), ("j", "J"), ("m", "M"), ("l", "L")], live: false },
    Item { var: "VICTORY_AMBIENT", label: "LIGHT ESTIMATE", values: &[("0.8", "0.8"), ("1", "1"), ("0.5", "0.5"), ("", "OFF")], live: true },
    Item { var: "VICTORY_AMBIENT_SPECULAR", label: "REFLECTION ESTIMATE", values: ON_UNSET, live: true },
    Item { var: "VICTORY_AMBIENT_AIR", label: "FOG CAP", values: &[("1.5", "1.5"), ("1", "1"), ("2", "2"), ("", "NONE")], live: true },
    Item { var: "VICTORY_BVH_BUILDER", label: "RAY TRACING (SLOW, BROKEN)", values: UNSET_ON, live: false },
    Item { var: "VICTORY_WATER_LIGHT", label: "WATER LIGHT", values: &[("", "OFF (NO DARK BLOCKS)"), ("1", "ON (GREEN, DARK BLOCKS)")], live: false },
    Item { var: "VICTORY_LEAVE_OUT", label: "HEAT HAZE AND DECAL DEFRAG", values: &[("02384a60fda6f2d0,731a39171b568298", "LEFT OUT"), ("", "RUN (SLOWER, SMEARS)")], live: false },
    Item { var: "VICTORY_EARLY_DEPTH", label: "EARLY DEPTH TEST", values: ON_UNSET, live: false },
    Item { var: "VICTORY_WC_NO_BACK", label: "SKIP BIG COPY-BACKS", values: ON_UNSET, live: false },
    Item { var: "VICTORY_SOFT_VIEWS", label: "SOFT VIEWS (NO CUT FREEZES)", values: &[("copies", "ON"), ("", "OFF")], live: false },
    Item { var: "VICTORY_TEXTURE_NO_WAIT", label: "TEXTURE NO WAIT", values: ON_UNSET, live: false },
    Item { var: "VICTORY_RELAY", label: "RELAY (SPEED, TRIANGLES)", values: STAGES, live: false },
    Item { var: "VICTORY_CARD_STEPS", label: "CARD STEPS", values: STAGES, live: false },
    Item { var: "VICTORY_INDIRECT_BATCH", label: "INDIRECT BATCH", values: STAGES, live: false },
    Item { var: "VICTORY_CARD_BUFFERS_MIN_KB", label: "CARD COMPARES FROM (KB)", values: &[("64", "64"), ("1024", "1024")], live: false },
    Item { var: "VICTORY_PORT_CONSTANTS", label: "CONSTANTS HEAP IN PLACE", values: UNSET_ON, live: false },
];
/// Worker-side environment values, not a claim of all effective engine state.
pub(super) fn capture_settings() -> Vec<(String, String)> {
    ITEMS.iter().map(|item| (format!("environment:{}", item.var), std::env::var(item.var).unwrap_or_else(|_| "unset/internal-default".into()))).collect()
}

/// The lines after the settings.
const ACTIONS: [&str; 5] =
    ["SAVE AND RESTART NOW", "SAVE FOR NEXT START", "PRELOAD SHADERS (RESTARTS THE GAME)", "RESET ALL TO PLAY DEFAULTS", "CLOSE"];

fn get(var: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| default_value(var).to_owned())
}

fn default_value(var: &str) -> &'static str {
    match var {
        "VICTORY_PERF_GRAPH" => "1",
        "VICTORY_PIPELINE_WAIT_MS" => "30",
        _ => "",
    }
}

/// The first start of a new victory.exe: the seconds it plays before it starts
/// again by itself (`VICTORY_WARMUP_RESTART`, set by the launcher while the exe
/// has no mark under `%LOCALAPPDATA%\victory\warmed`). On the RTX 5070, every
/// new build's first run stayed at a flat 14 fps (Present ~40 ms) for as long as
/// it ran, and every later run was normal (27-29 fps), even after a first run of
/// 45 seconds; a copy of an exe already run was fast at once (2026-11-27). Likely
/// the driver's cache of the program; not ours to fix, so it is run through once.
pub(crate) fn warmup_seconds() -> Option<u64> {
    get("VICTORY_WARMUP_RESTART").parse().ok().filter(|s| *s > 0)
}

/// The start's notice lines for the warm-up start ([`warmup_seconds`]).
pub(crate) fn warmup_notice(seconds: u64) -> Vec<String> {
    vec![
        "FIRST START OF THIS VERSION: A ONE-TIME WARM-UP".to_owned(),
        format!("THE GAME RESTARTS BY ITSELF IN ABOUT {seconds} SECONDS"),
        "THIS HAPPENS ONCE PER NEW VERSION, AND IS NEEDED:".to_owned(),
        "WITHOUT IT THE FIRST RUN STAYS AT ABOUT 14 FPS".to_owned(),
        String::new(),
    ]
}

/// Starts `command_line` in a console window of its own, with that console's input and output.
/// (`std::process::Command` always hands its child this process's standard handles: the restarted
/// launcher then wrote into the old launcher's pipe and log, not its own window, and kept the old
/// launcher waiting on that pipe.)
fn new_console(command_line: &str) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{CREATE_NEW_CONSOLE, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW};
    let mut line: Vec<u16> = command_line.encode_utf16().chain(Some(0)).collect();
    // SAFETY: plain structs, zero is their empty value.
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `line` is a writable, terminated UTF-16 string; no handles inherited; this
    // process's environment and folder.
    let made = unsafe {
        CreateProcessW(
            std::ptr::null(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_NEW_CONSOLE,
            std::ptr::null(),
            std::ptr::null(),
            &startup,
            &mut process,
        )
    };
    if made == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the two handles CreateProcessW gave, closed once.
    unsafe {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
    Ok(())
}

/// Whether a change of `item` shows at once. Frame generation does when this run started with
/// it ready (the launcher asks for that whenever Streamline is there); the DLSS model while DLSS
/// runs; fullscreen once the title's window is hooked.
fn live(item: &Item) -> bool {
    live_value(item, &get(item.var))
}

/// [`live`] for `value` of `item`: a frame generation type applies at once only where it names
/// the frame generation that runs (both DLSS's and FSR 3's own the swap chain from the start).
/// DLSS itself never does: its mode is the render size the title is patched to at the start.
fn live_value(item: &Item, value: &str) -> bool {
    match item.var {
        "VICTORY_MENU_FRAMEGEN" => crate::streamline::framegen_live(),
        "VICTORY_MENU_FG_TYPE" => matches!(
            (value, crate::streamline::framegen_kind()),
            ("auto", Some(_)) | ("dlss", Some("DLSS")) | ("fsr", Some("FSR 3"))
        ),
        "VICTORY_DLSS_PRESET" => crate::streamline::dlss_running(),
        "VICTORY_FULLSCREEN" => crate::FULLSCREEN_CHANGED.get().is_some(),
        _ => item.live || crate::live::safe(item.var),
    }
}

/// What the third about line says of a setting that applies only on restart.
const RESTART: &str = "A CHANGE RESTARTS THE GAME: PICK IT, THEN ENTER";
/// The note after such a change.
const RESTART_NOTE: &str = "CHANGED: ENTER ON IT RESTARTS THE GAME WITH IT";

/// What is said while `item` is picked: what runs now and why a change needs a restart.
fn about_item(item: &Item) -> [String; 3] {

    let restart = || if live(item) { String::new() } else { RESTART.to_owned() };

    match item.var {
        MFG => ABOUT_MFG.map(str::to_owned),
        "VICTORY_MENU_DLSS" => {
            let now = if std::env::var_os("VICTORY_MENU_NO_DLSS").is_some_and(|v| v == "files") {
                "OFF: NVIDIA DLSS FILES NOT FOUND".to_owned()
            } else {
                match crate::streamline::dlss_state() {
                    "ON" => format!("ON ({})", shown_value(item, &get(item.var))),
                    other => other.to_owned(),
                }
            };
            let why = if now.contains("FILES") { "GET THEM WITH: VICTORY GET-DLSS" } else { "IT SETS THE RENDER SIZE AT THE START" };
            [format!("DLSS NOW: {now}"), why.to_owned(), RESTART.to_owned()]
        }
        "VICTORY_MENU_FRAMEGEN" => match crate::streamline::framegen_blocked() {
            None => [format!("FRAME GEN NOW: {}", crate::streamline::framegen_now()), "SWITCHES LIVE".to_owned(), String::new()],
            Some(why) => ["FRAME GEN IS NOT READY AT THIS START:".to_owned(), why.to_owned(), RESTART.to_owned()],
        },
        "VICTORY_MENU_FG_TYPE" => [
            format!("FRAME GEN NOW: {}", crate::streamline::framegen_now()),
            "THE TYPE RUNNING SWITCHES LIVE, ANOTHER RESTARTS".to_owned(),
            restart(),
        ],
        "VICTORY_DLSS_PRESET" if live(item) => ["DLSS MODEL SWITCHES LIVE".to_owned(), String::new(), String::new()],
        "VICTORY_DLSS_PRESET" => ["DLSS IS OFF AT THIS START".to_owned(), String::new(), RESTART.to_owned()],
        "VICTORY_FULLSCREEN" if !live(item) => ["NO TITLE WINDOW HOOKED".to_owned(), String::new(), RESTART.to_owned()],
        _ => [String::new(), String::new(), restart()],
    }
}

/// Whether the frame-rate line is shown at the top while the menu is closed
/// (`VICTORY_FPS_LINE=0`: not; the menu changes it).
fn fps_line_on() -> &'static AtomicBool {
    static ON: OnceLock<AtomicBool> = OnceLock::new();
    ON.get_or_init(|| AtomicBool::new(std::env::var_os("VICTORY_FPS_LINE").is_none_or(|v| v != "0")))
}

static APPLY_SETTINGS: Mutex<()> = Mutex::new(());

/// Sets `var` in this run's environment and tells the part of the build that keeps it.
pub(super) fn apply(var: &str, value: &str) {
    let _applying = APPLY_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    set_value(var, value);
    notify_setting(var, value);
    crate::live::bump();
}

fn set_value(var: &str, value: &str) {
    // SAFETY: the variables changed here are read by this build with
    // std::env::var at each use; Windows' environment block is locked by
    // the process heap's routines, and std holds its own lock.
    unsafe {
        if value.is_empty() {
            std::env::remove_var(var);
        } else {
            std::env::set_var(var, value);
        }
    }
}

fn notify_setting(var: &str, value: &str) {
    match var {
        "VICTORY_MOUSE_CAPTURE" => {
            if let Some(notify) = crate::MOUSE_CAPTURE_CHANGED.get() { notify(); }
        }
        // Off (0) or the frames shown for each one rendered, from the next present on.
        "VICTORY_MENU_FRAMEGEN" => {
            crate::streamline::set_framegen(value.parse().unwrap_or(0));
            super::panel::announce(vec![format!("FRAME GEN NOW: {}", crate::streamline::framegen_now())]);
        }
        "VICTORY_DLSS_PRESET" => {
            if crate::streamline::set_dlss_preset(value) {
                let shown = ITEMS.iter().find(|item| item.var == var).map_or_else(|| value.to_ascii_uppercase(), |item| shown_value(item, value));
                super::panel::announce(vec![format!("DLSS MODEL NOW: {shown}")]);
            }
        }
        "VICTORY_FPS_LINE" => fps_line_on().store(value != "0", Ordering::Relaxed),
        "VICTORY_PERF_GRAPH" => super::panel::graph_on().store(value != "0", Ordering::Relaxed),
        "VICTORY_PANEL" => super::panel::shown().store(value == "1", Ordering::Relaxed),
        "VICTORY_STACK_REPLAY" | "VICTORY_HITCH_SNAPSHOTS" | "VICTORY_PANIC_CAPTURE" => super::hitch::start(),
        "VICTORY_FULLSCREEN" => {
            if let Some(notify) = crate::FULLSCREEN_CHANGED.get() { notify(); }
        }
        "VICTORY_PIPELINE_WAIT_MS" => crate::pipeline::set_draw_wait_millis(value.parse().unwrap_or(30)),
        v if v.starts_with("VICTORY_AMBIENT") => crate::ambient::reload(),
        _ => {}
    }
}

/// Whether a change of `var` shows without a restart.
fn live_var(var: &str) -> bool {

    match ITEMS.iter().find(|item| item.var == var) {
        Some(item) => live(item),
        None => var.starts_with("VICTORY_AMBIENT") || crate::live::safe(var),
    }
}

fn control_live(var: &str) -> bool {
    match var {
        "VICTORY_MOUSE_CAPTURE" => crate::MOUSE_CAPTURE_CHANGED.get().is_some(),
        "VICTORY_AMBIENT_ONCE" | "VICTORY_AMBIENT_SHADE" => true,
        _ => crate::live::safe(var) || ITEMS.iter().any(|item| item.var == var && live(item)),
    }
}

fn control_capabilities() -> Vec<&'static str> {
    let mut vars = crate::live::SAFE.to_vec();
    vars.extend(["VICTORY_AMBIENT_ONCE", "VICTORY_AMBIENT_SHADE"]);
    vars.extend(ITEMS.iter().filter_map(|item| {
        (!crate::live::safe(item.var) && control_live(item.var)).then_some(item.var)
    }));
    vars
}

fn validate_control_change(var: &str, value: &str) -> Result<(), String> {
    if !control_live(var) {
        return Err(format!("{var} is not live in this session"));
    }
    let number = |text: &str| text.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0);
    let boolean = || matches!(value, "" | "0" | "1");
    let valid = value.len() <= CONTROL_MAX_VALUE_BYTES && match var {
        "VICTORY_MENU_FRAMEGEN" if crate::streamline::framegen_kind() == Some("FSR 3") => {
            matches!(value, "0" | "2")
        }
        "VICTORY_MENU_FRAMEGEN" => matches!(value, "0" | "2" | "3" | "4" | "5" | "6"),
        "VICTORY_PIPELINE_WAIT_MS" => value.is_empty() || value.parse::<u64>().is_ok_and(|v| v <= 500),
        "VICTORY_AMBIENT" => matches!(value, "" | "off") || number(value).is_some()
            || value.strip_prefix("constant:").and_then(number).is_some_and(|v| v > 0.0),
        "VICTORY_AMBIENT_AIR" => value.is_empty() || number(value).is_some(),
        "VICTORY_AMBIENT_SPECULAR" => value.is_empty() || number(value).is_some()
            || value.split_once(',').is_some_and(|(share, sky)| {
                number(share).is_some() && number(sky).is_some_and(|v| v <= 1.0)
            }),
        "VICTORY_AMBIENT_SHADE" => value.is_empty() || value.split_once(',').is_some_and(|(strength, radius)| {
            number(strength).is_some() && number(radius).is_some_and(|v| v > 0.0)
        }),
        _ => boolean(),
    };
    valid.then_some(()).ok_or_else(|| format!("invalid value for {var}"))
}

fn apply_control(changes: crate::live::Changes) -> crate::live::ControlResult {
    let _applying = APPLY_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    for (var, value) in &changes {
        validate_control_change(var, value)?;
    }
    for (var, value) in &changes {
        set_value(var, value);
    }
    for (var, value) in &changes {
        notify_setting(var, value);
    }
    crate::live::bump();
    Ok(changes.into_iter().map(|(var, _)| {
        let value = std::env::var(&var).unwrap_or_default();
        (var, value)
    }).collect())
}

const CONTROL_MAX_BYTES: usize = 64 * 1024;
const CONTROL_MAX_CHANGES: usize = 128;
const CONTROL_MAX_VALUE_BYTES: usize = 256;

fn control_id(text: &str) -> bool {
    !text.is_empty() && text.len() <= 128
        && text.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-'))
}

/// The identity comes first so a rejected batch can still be acknowledged. Requests from
/// another session or without a usable ID cannot replace this session's receipt.
fn control_request<'a>(bytes: &'a [u8], token: &str) -> Option<(&'a str, crate::live::ControlResult)> {
    let mut parts = bytes.splitn(4, |ch| *ch == b'\n');
    let schema = parts.next()?;
    let id = parts.next()?;
    let request_token = parts.next()?;
    let id = std::str::from_utf8(id.strip_suffix(b"\r").unwrap_or(id)).ok()?.strip_prefix("id=")?;
    if !control_id(id) || request_token.strip_suffix(b"\r").unwrap_or(request_token).strip_prefix(b"token=")? != token.as_bytes() {
        return None;
    }
    let result = if schema.strip_suffix(b"\r").unwrap_or(schema) != b"schema=1" {
        Err("unsupported request schema".to_owned())
    } else if bytes.len() > CONTROL_MAX_BYTES {
        Err("request exceeds 64 KiB".to_owned())
    } else {
        control_changes(parts.next().unwrap_or_default())
    };
    Some((id, result))
}

fn control_changes(body: &[u8]) -> crate::live::ControlResult {
    let text = std::str::from_utf8(body).map_err(|_| "request must be UTF-8".to_owned())?;
    let mut names = HashSet::new();
    let mut changes = Vec::new();
    for line in text.lines() {
        if changes.len() == CONTROL_MAX_CHANGES {
            return Err("too many setting changes".to_owned());
        }
        let (var, value) = line.strip_prefix("set:").and_then(|entry| entry.split_once('='))
            .ok_or_else(|| "expected a set:VARIABLE=VALUE line".to_owned())?;
        if var.is_empty() || var.len() > 128
            || !var.bytes().all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == b'_')
            || !value.bytes().all(|ch| ch.is_ascii_graphic()) {
            return Err("invalid setting syntax".to_owned());
        }
        if !names.insert(var) {
            return Err(format!("duplicate setting {var}"));
        }
        validate_control_change(var, value)?;
        changes.push((var.to_owned(), value.to_owned()));
    }
    if changes.is_empty() {
        return Err("request has no setting changes".to_owned());
    }
    Ok(changes)
}

enum ControlWork {
    Applying(Receiver<crate::live::ControlResult>),
    Ready(crate::live::ControlResult),
}

struct ControlWatcher {
    dir: PathBuf,
    token: String,
    capabilities: Option<Vec<&'static str>>,
    seen: HashSet<String>,
    pending: Option<(String, ControlWork)>,
}

impl ControlWatcher {
    fn from_env() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("VICTORY_CONTROL_DIR").filter(|dir| !dir.is_empty())?);
        let token = std::env::var("VICTORY_CONTROL_TOKEN").ok().filter(|token| control_id(token))?;
        Some(Self::new(dir, token))
    }

    fn new(dir: PathBuf, token: String) -> Self {
        let mut control = Self { dir, token, capabilities: None, seen: HashSet::new(), pending: None };
        // The launcher waits for capabilities before posting. A request left at startup must
        // never change this process, even when a restart inherited the same environment.
        if let Some(bytes) = control.read_request() {
            if let Some((id, _)) = control_request(&bytes, &control.token) {
                control.seen.insert(id.to_owned());
            }
        }
        control
    }

    fn read_request(&self) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        let file = std::fs::File::open(self.dir.join("request.txt")).ok()?;
        file.take((CONTROL_MAX_BYTES + 1) as u64).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }

    fn header(&self) -> String {
        format!("schema=1\npid={}\ntoken={}\n", std::process::id(), self.token)
    }

    fn publish_capabilities(&mut self) -> std::io::Result<()> {
        let vars = control_capabilities();
        if self.capabilities.as_ref() != Some(&vars) {
            if self.capabilities.is_none() {
                std::fs::create_dir_all(&self.dir)?;
            }
            let mut text = self.header();
            for var in &vars {
                let _ = writeln!(text, "live={var}");
            }
            write_control_file(&self.dir.join("capabilities.txt"), &text)?;
            self.capabilities = Some(vars);
        }
        Ok(())
    }

    fn flush_receipt(&mut self) -> std::io::Result<bool> {
        let Some((id, work)) = &mut self.pending else { return Ok(true) };
        if let ControlWork::Applying(reply) = work {
            *work = match reply.try_recv() {
                Ok(result) => ControlWork::Ready(result),
                Err(TryRecvError::Empty) => return Ok(false),
                Err(TryRecvError::Disconnected) => ControlWork::Ready(Err("setting callback did not complete".to_owned())),
            };
        }
        let ControlWork::Ready(result) = work else { unreachable!() };
        let mut text = format!("schema=1\npid={}\ntoken={}\nid={id}\n", std::process::id(), self.token);
        match result {
            Ok(changes) => {
                text.push_str("status=applied\n");
                for (var, value) in changes {
                    let _ = writeln!(text, "effective:{var}={value}");
                }
            }
            Err(error) => {
                let _ = writeln!(text, "status=rejected\nerror={error}");
            }
        }
        write_control_file(&self.dir.join("receipt.txt"), &text)?;
        self.pending = None;
        Ok(true)
    }

    fn poll(&mut self) -> std::io::Result<()> {
        if !self.flush_receipt()? {
            return Ok(());
        }
        self.publish_capabilities()?;
        let Some(bytes) = self.read_request() else { return Ok(()) };
        let Some((id, result)) = control_request(&bytes, &self.token) else { return Ok(()) };
        if self.seen.insert(id.to_owned()) {
            let work = match result {
                Ok(changes) => ControlWork::Applying(crate::live::request_control(changes, apply_control)),
                Err(error) => ControlWork::Ready(Err(error)),
            };
            self.pending = Some((id.to_owned(), work));
            self.flush_receipt()?;
        }
        Ok(())
    }
}

fn write_control_file(path: &Path, text: &str) -> std::io::Result<()> {
    let staging = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&staging, text)?;
    std::fs::rename(staging, path)
}

/// `NAME=VALUE` lines of a live settings file.
fn live_lines(text: &str) -> impl Iterator<Item = (&str, &str)> {

    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(var, value)| (var.trim(), value.trim()))
}

/// Watches `VICTORY_LIVE_FILE` (default `victory-live.env` beside the executable): each
/// `NAME=VALUE` line whose value changes after the start is applied as the menu applies it.
/// What the file says at the start is not applied, so a file left from another run
/// changes nothing.
/// With `VICTORY_CONTROL_DIR` and `VICTORY_CONTROL_TOKEN`, the same watcher publishes
/// capabilities and receipts for the launcher's session-scoped setting batches.
pub(crate) fn watch_live_file() {

    let path = std::env::var_os("VICTORY_LIVE_FILE").map(PathBuf::from).or_else(|| {
        std::env::current_exe().ok().map(|exe| exe.with_file_name("victory-live.env"))
    });
    let Some(path) = path else { return };
    crate::live::install(apply);

    let spawned = std::thread::Builder::new().name("victory-live-settings".to_owned()).spawn(move || {
        let stamp_of = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let mut stamp = stamp_of(&path);
        let mut seen: std::collections::HashMap<String, String> = std::fs::read_to_string(&path)
            .map(|text| live_lines(&text).map(|(var, value)| (var.to_owned(), value.to_owned())).collect())
            .unwrap_or_default();
        tracing::info!(path = %path.display(), "live settings file: watching");

        let started = Instant::now();
        let script = std::env::var("VICTORY_LIVE_SCRIPT").map(|text| crate::live::parse_script(&text)).unwrap_or_default();
        let mut scripted = 0;
        let mut control = ControlWatcher::from_env();

        loop {
            if let Some(control) = &mut control {
                if let Err(error) = control.poll() {
                    tracing::warn!(%error, "launcher live control: cannot publish status");
                }
            }
            std::thread::sleep(Duration::from_millis(500));

            while let Some((at, var, value)) = script.get(scripted) {
                if started.elapsed().as_secs_f64() < *at {
                    break;
                }
                scripted += 1;
                if var == "hot" {
                    match crate::live::swap_hot_image(value) {
                        Ok(()) => tracing::info!(image = %value, at, "live script: hot image put in place"),
                        Err(e) => tracing::warn!(image = %value, error = %e, "live script: hot image not put in place"),
                    }
                } else if crate::live::safe(var) {
                    crate::live::request(var, value);
                    tracing::info!(var = %var, value = %value, at, "live script: queued for the next present");
                } else {
                    tracing::warn!(var = %var, value = %value, "live script: not a switch that changes while the game runs; left as it is");
                }
            }

            let modified = stamp_of(&path);
            if modified.is_none() || modified == stamp {
                continue;
            }
            stamp = modified;
            let Ok(text) = std::fs::read_to_string(&path) else { continue };

            for (var, value) in live_lines(&text) {
                if seen.get(var).is_some_and(|v| v == value) {
                    continue;
                }
                seen.insert(var.to_owned(), value.to_owned());
                if crate::live::safe(var) {
                    crate::live::request(var, value);
                    tracing::info!(var, value, "live settings file: queued for the next present");
                } else if live_var(var) {
                    apply(var, value);
                    tracing::info!(var, value, "live settings file: applied");
                } else {
                    tracing::warn!(var, value, "live settings file: this one applies on restart; left as it is");
                }
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "live settings file: no watcher");
    }
}

/// That line: the frames rendered a second and, while frame generation shows more, those shown.
fn fps_line(sample: &mut Option<(Instant, String)>) -> Option<String> {
    if !fps_line_on().load(Ordering::Relaxed) {
        return None;
    }
    // The stats panel has that corner (F3), and says the same.
    if super::panel::shown().load(Ordering::Relaxed) {
        return None;
    }
    let fps = f64::from(super::METER_FPS_TENTHS.load(Ordering::Relaxed)) / 10.0;
    if fps <= 0.0 {
        return None;
    }
    if sample.as_ref().is_none_or(|(at, _)| at.elapsed() >= Duration::from_millis(500)) {
        let shaders = crate::shader_cache::counts();
        let pipelines = crate::pipeline::cache_counts();
        *sample = Some((Instant::now(), status_line(fps, crate::streamline::shown_per_frame(), shaders, pipelines)));
    }
    sample.as_ref().map(|(_, line)| line.clone())
}

/// Cumulative shader hits/misses, then PSO queued/create calls/library loads.
/// A zero queue describes current work only; it does not establish a warm cache.
fn status_line(fps: f64, per: u32, (hits, misses): (u64, u64), (queued, creates, loaded): (u64, u64, u64)) -> String {
    let mut line = format!("FPS:{fps:.1}");
    if per > 1 {
        line.push_str(&format!(" FG:{:.1}", fps * f64::from(per)));
    }
    line.push_str(&format!(" SH H{} M{} P Q{} C{} L{}", count(hits), count(misses), count(queued), count(creates), count(loaded)));
    line
}

fn count(n: u64) -> String {
    if n > 9999 { "9999+".to_owned() } else { n.to_string() }
}

/// The index of `value` among the item's values (an unknown value: shown as
/// itself, at the end).
fn index_of(item: &Item, value: &str) -> Option<usize> {
    item.values.iter().position(|(v, _)| *v == value)
}

/// What the menu shows for `value`: its label, an unknown value as itself,
/// and a value the launcher did not set (a start without play.ps1) as
/// "NOT SET" rather than a blank.
fn shown_value(item: &Item, value: &str) -> String {
    match index_of(item, value) {
        Some(i) => item.values[i].1.to_owned(),
        None if value.is_empty() => "NOT SET".to_owned(),
        None => value.to_ascii_uppercase(),
    }
}

/// Keys pressed, gathered on a thread of their own every 10 ms: a frame
/// lasts 50 ms and more, and a short press would fall between two frames.
fn keys() -> &'static Mutex<Vec<u16>> {
    static KEYS: OnceLock<Mutex<Vec<u16>>> = OnceLock::new();
    KEYS.get_or_init(|| {
        let _ = std::thread::Builder::new().name("settings menu keys".into()).spawn(|| {
            const WATCHED: [u16; 7] = [VK_F1, VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN, VK_ESCAPE];
            let mut was = [false; WATCHED.len()];
            loop {
                std::thread::sleep(Duration::from_millis(10));
                let mut process = 0;
                // SAFETY: plain queries; room for the answer.
                unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
                let ours = process == std::process::id();
                for (i, &vk) in WATCHED.iter().enumerate() {
                    // SAFETY: a plain query. The low bit is a press since the last query, which
                    // catches a tap that went down and up between two polls.
                    let state = unsafe { GetAsyncKeyState(i32::from(vk)) };
                    let down = ours && state < 0;
                    if ours && (down || state & 1 != 0) && !was[i] {
                        keys().lock().unwrap_or_else(|e| e.into_inner()).push(vk);
                    }
                    was[i] = down;
                }
            }
        });
        Mutex::new(Vec::new())
    })
}

/// The size in pixels of a box of `rows` lines.
const fn size(scale: u32, rows: u32) -> (u32, u32) {
    ((COLUMNS * CELL.0 + 2 * RIM) * scale, (rows * CELL.1 + 2 * RIM) * scale)
}

fn lit(lines: &[String], x: u32, y: u32) -> bool {
    let (Some(x), Some(y)) = (x.checked_sub(RIM), y.checked_sub(RIM)) else {
        return false;
    };
    if x % CELL.0 >= GLYPH.0 || y % CELL.1 >= GLYPH.1 || x / CELL.0 >= COLUMNS {
        return false;
    }
    let Some(&c) = lines.get((y / CELL.1) as usize).and_then(|l| l.as_bytes().get((x / CELL.0) as usize)) else {
        return false;
    };
    (glyph(c.to_ascii_uppercase())[(y % CELL.1) as usize] >> (GLYPH.0 - 1 - x % CELL.0)) & 1 != 0
}

fn painted(lines: &[String], scale: u32, rows: u32, colours: [&[u8]; 2], pitch: usize) -> Vec<u8> {
    let (width, height) = size(scale, rows);
    let bytes = colours[0].len();
    let mut out = vec![0; pitch * height as usize];
    for y in 0..height / scale {
        let top = pitch * (y * scale) as usize;
        for x in 0..width / scale {
            let colour = colours[usize::from(lit(lines, x, y))];
            for i in 0..scale {
                let at = top + (x * scale + i) as usize * bytes;
                out[at..at + bytes].copy_from_slice(colour);
            }
        }
        for i in 1..scale as usize {
            out.copy_within(top..top + pitch, top + i * pitch);
        }
    }
    out
}

struct Buffers {
    format: DXGI_FORMAT,
    scale: u32,
    rows: u32,
    pitch: u32,
    uploads: Vec<(ID3D12Resource, *mut u8)>,
    card: ID3D12Resource,
    turn: usize,
    fresh: bool,
    /// The card's buffer was copied into before (it is in the copy-source state;
    /// at first it is in the common state, promoted by the first copy).
    used: bool,
}

// SAFETY: free-threaded resources, and memory only written under the presenter's lock.
unsafe impl Send for Buffers {}

impl Buffers {
    fn new(host: &Host, format: DXGI_FORMAT, scale: u32, rows: u32) -> Option<Buffers> {
        let (width, height) = size(scale, rows);
        let pitch = (width * colours(format)?[0].len() as u32).next_multiple_of(256);
        let bytes = u64::from(pitch) * u64::from(height);
        let uploads = (0..UPLOADS).map(|_| host.upload_buffer(bytes)).collect::<Option<Vec<_>>>()?;
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut card: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer.
        unsafe {
            host.device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut card)
                .ok()?;
        }
        Some(Buffers { format, scale, rows, pitch, uploads, card: card?, turn: 0, fresh: false, used: false })
    }

    fn write(&mut self, lines: &[String]) {
        let Some(colours) = colours(self.format) else { return };
        let picture = painted(lines, self.scale, self.rows, colours, self.pitch as usize);
        self.turn = (self.turn + 1) % UPLOADS;
        // SAFETY: a mapped upload buffer of the picture's size, which the card read frames ago.
        unsafe { std::ptr::copy_nonoverlapping(picture.as_ptr(), self.uploads[self.turn].1, picture.len()) };
        self.fresh = true;
    }

    /// Records the copy of the box's top-left `(w, h)` onto `back` at `(x, y)`.
    fn copy(&mut self, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource, (x, y): (u32, u32), (w, h): (u32, u32)) {

        let (width, height) = size(self.scale, self.rows);
        // SAFETY: an open list and live resources; the box lies within both.
        unsafe {
            if std::mem::take(&mut self.fresh) {
                if std::mem::replace(&mut self.used, true) {
                    list.ResourceBarrier(&[transition(&self.card, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
                }
                list.CopyResource(&self.card, &self.uploads[self.turn].0);
                list.ResourceBarrier(&[transition(&self.card, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            }
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.card),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: self.format, Width: width, Height: height, Depth: 1, RowPitch: self.pitch },
                    },
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let part = D3D12_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
            list.CopyTextureRegion(&to, x, y, 0, &from, Some(&part));
        }
    }
}

/// `slot`'s buffers for this format and scale, made again when either changed (`true`: new).
fn buffers_for<'a>(slot: &'a mut Option<Buffers>, host: &Host, format: DXGI_FORMAT, scale: u32, rows: u32) -> Option<(&'a mut Buffers, bool)> {

    let new = slot.as_ref().is_none_or(|b| (b.format, b.scale) != (format, scale));
    if new {
        std::mem::forget(slot.take());
        *slot = Buffers::new(host, format, scale, rows);
    }

    slot.as_mut().map(|b| (b, new))
}

/// The menu of a presenter.
pub(super) struct Menu {
    /// The values chosen, by item (as at start until changed).
    values: Vec<String>,
    /// The values at start.
    started: Vec<String>,
    /// The line picked: an item, or an action after them.
    at: usize,
    note: String,
    /// The box's lines need painting again.
    changed: bool,
    /// The frame-rate line the line's buffers hold.
    painted: Option<String>,
    fps_sample: Option<(Instant, String)>,
    /// The box's buffers, and the frame-rate line's.
    buffers: Option<Buffers>,
    line_buffers: Option<Buffers>,
    failed: bool,
}

impl Menu {
    pub(super) fn new() -> Menu {
        // Start the key thread now: F1 must be seen while the menu is closed.
        let _ = keys();
        // `VICTORY_MENU_OPEN=1`: shown from the start (to look at it in a run nobody presses keys in).
        if std::env::var_os("VICTORY_MENU_OPEN").is_some_and(|v| v == "1") {
            crate::SETTINGS_MENU_OPEN.store(true, Ordering::Relaxed);
        }
        let values: Vec<String> = ITEMS.iter().map(|i| get(i.var)).collect();
        Menu { started: values.clone(), values, at: 0, note: String::new(), changed: true, painted: None, fps_sample: None, buffers: None, line_buffers: None, failed: false }
    }

    fn open() -> bool {
        crate::SETTINGS_MENU_OPEN.load(Ordering::Relaxed)
    }

    fn lines(&self) -> Vec<String> {
        let total = ITEMS.len() + ACTIONS.len();
        let first = self.at.saturating_sub(ROWS / 2).min(total.saturating_sub(ROWS));
        let mut out = vec![
            "SETTINGS                       F1 OR ESC CLOSES".to_owned(),
            "UP/DOWN PICK  LEFT/RIGHT CHANGE  ENTER DOES IT".to_owned(),
            String::new(),
        ];
        for row in first..(first + ROWS).min(total) {
            let cursor = if row == self.at { '>' } else { ' ' };
            let line = if let Some(item) = ITEMS.get(row) {
                let value = &self.values[row];
                let shown = shown_value(item, value);
                let live = live_value(item, value);
                let mark = if *value != self.started[row] { if live { " *LIVE" } else { " *" } } else if live { " LIVE" } else { "" };
                format!("{cursor} {:<27} < {shown} >{mark}", item.label)
            } else {
                format!("{cursor} {}", ACTIONS[row - ITEMS.len()])
            };
            out.push(line.chars().take(COLUMNS as usize).collect());
        }
        while out.len() < 3 + ROWS {
            out.push(String::new());
        }
        out.push(String::new());
        let about = match ITEMS.get(self.at) {
            Some(item) => about_item(item),
            None if self.at == ITEMS.len() + PRELOAD => ABOUT_PRELOAD.map(str::to_owned),
            None => Default::default(),
        };
        out.extend(about.into_iter().map(|l| l.chars().take(COLUMNS as usize).collect()));
        out.push(if self.note.is_empty() { "* = CHANGED: APPLIES ON RESTART UNLESS LIVE".to_owned() } else { self.note.clone() });
        out
    }

    /// Changes item `i` by `step` (+1 / -1) through its values.
    fn change(&mut self, i: usize, step: isize) {
        let item = &ITEMS[i];
        let n = item.values.len() as isize;
        let now = index_of(item, &self.values[i]).map_or(-1, |x| x as isize);
        let next = if now < 0 { if step > 0 { 0 } else { n - 1 } } else { (now + step).rem_euclid(n) };
        self.values[i] = item.values[next as usize].0.to_owned();

        self.note.clear();
        if live_value(item, &self.values[i]) {
            self.apply_live(i);
            self.note = format!("{}: APPLIED NOW", item.label);
        } else if self.values[i] != self.started[i] {
            tracing::info!(var = item.var, value = %self.values[i], "settings menu: changed, applies on restart");
            self.note = RESTART_NOTE.to_owned();
        }
        self.keep_dlss_for_framegen(i);
        if item.var == "VICTORY_MENU_FRAMEGEN" && let Some(why) = crate::streamline::framegen_blocked() {
            tracing::warn!(why, "settings menu: frame generation is not ready at this start; Enter restarts with it");
        }
        self.note.truncate(COLUMNS as usize);
    }

    /// Frame generation of either type needs DLSS upscaling: turned on from a start with DLSS
    /// off, DLSS is chosen too (QUALITY) for the restart; DLSS turned off says frame generation goes.
    fn keep_dlss_for_framegen(&mut self, i: usize) {

        let at = |var: &str| ITEMS.iter().position(|item| item.var == var);
        let (Some(dlss), Some(framegen)) = (at("VICTORY_MENU_DLSS"), at("VICTORY_MENU_FRAMEGEN")) else { return };
        let framegen_on = !matches!(self.values[framegen].as_str(), "" | "0");
        if i == framegen && framegen_on && self.values[dlss] == "off" && !live_value(&ITEMS[framegen], &self.values[framegen]) {
            self.values[dlss] = "quality".to_owned();
            self.note = "FRAME GEN NEEDS DLSS: DLSS QUALITY. ENTER RESTARTS".to_owned();
        } else if i == dlss && self.values[dlss] == "off" && framegen_on {
            self.note = "DLSS OFF ALSO ENDS FRAME GEN. ENTER RESTARTS".to_owned();
        }
    }

    /// Enter on setting `i`: a change that applies only on restart saves and restarts the game
    /// with it; otherwise the next value.
    fn enter(&mut self, i: usize) {

        if self.values[i] != self.started[i] && !live_value(&ITEMS[i], &self.values[i]) {
            tracing::info!(var = ITEMS[i].var, value = %self.values[i], "settings menu: restarting to apply");
            self.note = "RESTARTING THE GAME WITH THE CHANGE".to_owned();
            if self.save() {
                self.restart(false);
            }
            return;
        }
        self.change(i, 1);
    }

    fn apply_live(&self, i: usize) {

        apply(ITEMS[i].var, &self.values[i]);
    }

    /// Writes the changed values over those in the settings file.
    fn save(&mut self) -> bool {
        let Some(path) = std::env::var_os("VICTORY_MENU_FILE") else {
            self.note = "NO SETTINGS FILE: START WITH VICTORY PLAY".to_owned();
            return false;
        };
        let mut kept: Vec<(String, String)> = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())))
            .filter(|(k, _)| k.starts_with("VICTORY_"))
            .collect();
        for (i, item) in ITEMS.iter().enumerate() {
            if self.values[i] == self.started[i] {
                continue;
            }
            kept.retain(|(k, _)| k != item.var);
            kept.push((item.var.to_owned(), self.values[i].clone()));
        }
        let mut text = String::from("# Saved by the F1 menu; applied over the play settings at every start (an empty value: unset).\r\n");
        for (k, v) in &kept {
            text.push_str(&format!("{k}={v}\r\n"));
        }
        match std::fs::write(&path, text) {
            Ok(()) => {
                tracing::info!(path = %std::path::Path::new(&path).display(), "settings menu: saved");
                self.started = self.values.clone();
                self.note = "SAVED. APPLIES AT THE NEXT START".to_owned();
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "settings menu: not saved");
                self.note = "COULD NOT SAVE THE SETTINGS FILE".to_owned();
                false
            }
        }
    }

    /// Starts the launcher again in a new console, a few seconds on, and ends this run.
    /// `preload`: the launcher makes every shader first (`VICTORY_PRELOAD=1`, for that start alone).
    fn restart(&mut self, preload: bool) {
        let Some(play) = std::env::var_os("VICTORY_MENU_PLAY") else {
            self.note = "SAVED. START THE LAUNCHER AGAIN YOURSELF".to_owned();
            return;
        };
        let play = play.to_string_lossy().replace('\'', "''");
        let args = get("VICTORY_MENU_ARGS");
        // The preload is asked by VICTORY_PRELOAD=1, which both launchers read (victory.exe's is
        // `--preload`, the script's `-Preload`: the script's flag given to victory.exe was refused,
        // and the window closed before it could be read, 2026-11-27). A launcher that fails keeps
        // its window until Enter.
        let command = format!(
            "Start-Sleep 3; {}& '{play}' {args}; if ($LASTEXITCODE) {{ Read-Host 'The start failed (see above). Press Enter to close this window' }}",
            if preload { "$env:VICTORY_PRELOAD='1'; " } else { "" }
        );
        match new_console(&format!("powershell.exe -NoProfile -ExecutionPolicy Bypass -Command \"{}\"", command.replace('"', "\\\""))) {
            Ok(()) => {
                tracing::info!(command, preload, "settings menu: restarting");
                // Ended at once: std::process::exit runs the DLLs' unloading, which with
                // Streamline loaded did not come back (a windowless leftover process).
                // SAFETY: this process, with nothing of its own left to save.
                unsafe {
                    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
                    TerminateProcess(GetCurrentProcess(), 0);
                }
                std::process::exit(0);
            }
            Err(e) => {
                tracing::warn!(error = %e, "settings menu: restart failed");
                self.note = "SAVED, BUT THE RESTART FAILED".to_owned();
            }
        }
    }

    /// The warm-up start ([`warmup_seconds`]): once its time is up, this exe is
    /// marked as warmed up (`VICTORY_WARMUP_MARK`) and the game starts again.
    fn warmup(&mut self) {
        static BEGAN: OnceLock<std::time::Instant> = OnceLock::new();
        static DONE: AtomicBool = AtomicBool::new(false);
        let Some(seconds) = warmup_seconds() else { return };
        if DONE.load(Ordering::Relaxed) {
            return;
        }
        if BEGAN.get_or_init(std::time::Instant::now).elapsed() < Duration::from_secs(seconds) {
            return;
        }
        DONE.store(true, Ordering::Relaxed);
        let mark = std::path::PathBuf::from(get("VICTORY_WARMUP_MARK"));
        if !mark.as_os_str().is_empty() {
            if let Some(dir) = mark.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&mark, "this victory.exe was warmed up (its first start, then a restart)\r\n");
        }
        tracing::info!(seconds, mark = %mark.display(), "first start of this victory.exe: warmed up; the game starts again");
        self.restart(false);
    }

    /// Removes the settings file: the launcher's own settings at the next start.
    fn reset(&mut self) {
        if let Some(path) = std::env::var_os("VICTORY_MENU_FILE") {
            let _ = std::fs::remove_file(path);
        }
        self.note = "RESET. PLAY DEFAULTS AT THE NEXT START".to_owned();
    }

    /// A frame was presented: the keys pressed since the last one.
    pub(super) fn frame(&mut self) {
        self.warmup();
        let pressed = std::mem::take(&mut *keys().lock().unwrap_or_else(|e| e.into_inner()));
        if pressed.is_empty() {
            return;
        }
        let total = ITEMS.len() + ACTIONS.len();
        for vk in pressed {
            let open = Self::open();
            if vk == VK_F1 || (open && vk == VK_ESCAPE) {
                crate::SETTINGS_MENU_OPEN.store(!open && vk == VK_F1, Ordering::Relaxed);
                self.note.clear();
                self.changed = true;
                continue;
            }
            if !open {
                continue;
            }
            // Only an Enter right after the first one starts a preload.
            let confirmed = self.note == CONFIRM_PRELOAD;
            if confirmed {
                self.note.clear();
            }
            match vk {
                VK_UP => self.at = (self.at + total - 1) % total,
                VK_DOWN => self.at = (self.at + 1) % total,
                VK_LEFT if self.at < ITEMS.len() => self.change(self.at, -1),
                VK_RIGHT if self.at < ITEMS.len() => self.change(self.at, 1),
                VK_RETURN if self.at < ITEMS.len() => self.enter(self.at),
                VK_RETURN => match self.at - ITEMS.len() {
                    0 => {
                        if self.save() {
                            self.restart(false);
                        }
                    }
                    1 => {
                        self.save();
                    }
                    PRELOAD if !confirmed => self.note = CONFIRM_PRELOAD.to_owned(),
                    PRELOAD => {
                        if self.save() {
                            self.restart(true);
                        }
                    }
                    3 => self.reset(),
                    _ => crate::SETTINGS_MENU_OPEN.store(false, Ordering::Relaxed),
                },
                _ => {}
            }
            self.changed = true;
        }
    }

    /// Records the copies onto `back` (in the copy-destination state): the frame-rate line in the
    /// top left corner if it is wanted and there is a rate, and the box in the middle while open.
    pub(super) fn draw(&mut self, host: &Host, list: &HostList, back: &ID3D12Resource, (width, height): (u32, u32), format: DXGI_FORMAT) {

        if self.failed {
            return;
        }
        let open = Self::open();
        let line = fps_line(&mut self.fps_sample);
        if !open && line.is_none() {
            return;
        }

        // Our own copies are not part of a recorded frame (the recorder is in diagnostics builds).
        #[cfg(feature = "diagnostics")]
        let _ours = crate::replay::record::unrecorded();
        let scale = (height / 540).max(1);
        let list = &list.list;

        if let Some(line) = line {
            let Some((buffers, new)) = buffers_for(&mut self.line_buffers, host, format, scale, 1) else {
                self.failed = true;
                return;
            };
            if new || self.painted.as_ref() != Some(&line) {
                buffers.write(std::slice::from_ref(&line));
                self.painted = Some(line.clone());
            }
            let (w, h) = ((line.len() as u32 * CELL.0 + 2 * RIM) * scale, (CELL.1 + 2 * RIM) * scale);
            buffers.copy(list, back, (0, 0), (w.min(width), h.min(height)));
        }

        if open {
            let stale = self.buffers.as_ref().is_none_or(|b| (b.format, b.scale) != (format, scale));
            let lines = (self.changed || stale).then(|| self.lines());
            let Some((buffers, _)) = buffers_for(&mut self.buffers, host, format, scale, LINES) else {
                self.failed = true;
                return;
            };
            if let Some(lines) = lines {
                buffers.write(&lines);
            }
            self.changed = false;
            let (w, h) = size(scale, LINES);
            let (w, h) = (w.min(width), h.min(height));
            buffers.copy(list, back, ((width - w) / 2, (height - h) / 2), (w, h));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_control_validates_identity_before_settings() {
        let request = b"schema=1\r\nid=request-1\r\ntoken=session\r\nset:VICTORY_WIDE_FILLS=0\r\nset:VICTORY_AMBIENT_AIR=\r\n";
        let (id, result) = control_request(request, "session").unwrap();
        assert_eq!(id, "request-1");
        assert_eq!(result.unwrap(), [("VICTORY_WIDE_FILLS".to_owned(), "0".to_owned()), ("VICTORY_AMBIENT_AIR".to_owned(), String::new())]);
        assert!(control_request(request, "other-session").is_none());
        assert!(control_request(b"schema=1\nid=\ntoken=session\n", "session").is_none());
        assert!(control_request(b"schema=2\nid=request-2\ntoken=session\n", "session").unwrap().1.is_err());
    }

    #[test]
    fn launcher_control_rejects_the_whole_invalid_batch() {
        let prefix = "schema=1\nid=request-3\ntoken=session\nset:VICTORY_WIDE_FILLS=0\n";
        for invalid in [
            "set:VICTORY_AMBIENT_TYPO=1",
            "set:VICTORY_PIPELINE_WAIT_MS=501",
            "set:VICTORY_AMBIENT_AIR=NaN",
            "set:VICTORY_WIDE_FILLS=1",
            "set:VICTORY_AMBIENT_AIR=1\0",
            "VICTORY_AMBIENT_AIR=2",
        ] {
            let request = format!("{prefix}{invalid}\n");
            assert!(control_request(request.as_bytes(), "session").unwrap().1.is_err(), "{invalid:?}");
        }
        let mut oversized = prefix.as_bytes().to_vec();
        oversized.resize(CONTROL_MAX_BYTES + 1, b' ');
        assert!(control_request(&oversized, "session").unwrap().1.is_err());

        let before = std::env::var_os("VICTORY_AMBIENT_AIR");
        let result = apply_control(vec![("VICTORY_AMBIENT_AIR".into(), "2".into()), ("UNKNOWN".into(), "1".into())]);
        assert!(result.is_err());
        assert_eq!(std::env::var_os("VICTORY_AMBIENT_AIR"), before);
    }

    #[test]
    fn launcher_control_keeps_the_latest_receipt_when_an_id_reappears() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("victory-control-test-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        struct Cleanup<'a>(&'a Path);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                for name in ["request.txt", "receipt.txt", "capabilities.txt"] {
                    let _ = std::fs::remove_file(self.0.join(name));
                }
                let _ = std::fs::remove_dir(self.0);
            }
        }
        let _cleanup = Cleanup(&dir);
        let request = dir.join("request.txt");
        let receipt = dir.join("receipt.txt");
        let write_request = |id, token, settings| {
            write_control_file(&request, &format!("schema=1\nid={id}\ntoken={token}\n{settings}\n"))
        };
        write_request("left-at-startup", "session", "set:VICTORY_WIDE_FILLS=1")?;
        let mut watcher = ControlWatcher::new(dir.clone(), "session".into());
        watcher.poll()?;
        let capabilities = std::fs::read_to_string(dir.join("capabilities.txt"))?;
        assert!(capabilities.starts_with(&watcher.header()));
        assert!(capabilities.lines().any(|line| line == "live=VICTORY_WIDE_FILLS"));
        assert!(watcher.pending.is_none() && !receipt.exists());

        for id in ["first", "latest"] {
            write_request(id, "session", "set:VICTORY_MENU_CONSOLE=series-s")?;
            watcher.poll()?;
            assert!(std::fs::read_to_string(&receipt)?.contains(&format!("id={id}\nstatus=rejected\n")));
        }
        let expected = std::fs::read_to_string(&receipt)?;
        for (id, token) in [("first", "session"), ("left-at-startup", "session"), ("other", "stale-session")] {
            write_request(id, token, "set:VICTORY_WIDE_FILLS=1")?;
            watcher.poll()?;
            assert!(watcher.pending.is_none());
            assert_eq!(std::fs::read_to_string(&receipt)?, expected);
        }
        Ok(())
    }

    #[test]
    fn graph_menu_default_matches_enabled_renderer() {
        let item = ITEMS.iter().find(|item| item.var == "VICTORY_PERF_GRAPH").unwrap();
        assert_eq!(default_value(item.var), "1");
        assert_eq!(index_of(item, default_value(item.var)), Some(0));
        assert_eq!(default_value("UNRELATED_OPTION"), "");
    }

    #[test]
    fn cache_status_is_factual_bounded_and_renderable() {
        assert_eq!(status_line(27.5, 1, (123, 4), (0, 8, 9)), "FPS:27.5 SH H123 M4 P Q0 C8 L9");
        let line = status_line(1000.0, 6, (u64::MAX, u64::MAX), (u64::MAX, u64::MAX, u64::MAX));
        assert!(line.len() <= COLUMNS as usize, "{line}");
        assert!(line.contains("9999+"));
        assert!(!line.contains("WARM"));
        for c in line.bytes() {
            assert_ne!(glyph(c), glyph(b'#'), "{line}: {}", c as char);
        }
        assert_eq!(count(9999), "9999");
        assert_eq!(count(10000), "9999+");
    }

    #[test]
    fn every_line_fits_and_every_character_has_a_picture() {
        let mut menu = Menu { values: ITEMS.iter().map(|_| String::new()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, painted: None, fps_sample: None, buffers: None, line_buffers: None, failed: false };
        menu.started = menu.values.clone();
        for at in 0..ITEMS.len() + ACTIONS.len() {
            menu.at = at;
            for line in menu.lines() {
                assert!(line.len() <= COLUMNS as usize, "{line}");
                for c in line.bytes() {
                    assert_ne!(glyph(c.to_ascii_uppercase()), glyph(b'#'), "{line}: {}", c as char);
                }
            }
        }
    }

    #[test]
    fn the_note_is_always_the_last_line() {
        let mut menu = Menu { values: ITEMS.iter().map(|_| String::new()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, painted: None, fps_sample: None, buffers: None, line_buffers: None, failed: false };
        menu.started = menu.values.clone();
        for note in ["", "SAVED"] {
            menu.note = note.to_owned();
            for at in 0..ITEMS.len() + ACTIONS.len() {
                menu.at = at;
                let lines = menu.lines();
                assert_eq!(lines.len(), LINES as usize);
                let n = lines.len();
                assert!(lines[n - 1].starts_with("* = CHANGED") || lines[n - 1] == note, "{}", lines[n - 1]);
                let about = &lines[n - 4..n - 1];
                if at == ITEMS.len() + PRELOAD {
                    assert_eq!(about, ABOUT_PRELOAD);
                } else if at < ITEMS.len() && ITEMS[at].var == MFG {
                    assert_eq!(about, ABOUT_MFG);
                } else if at < ITEMS.len() && !live(&ITEMS[at]) {
                    assert_eq!(about[2], RESTART, "{}: {about:?}", ITEMS[at].var);
                } else if at >= ITEMS.len() {
                    assert!(about.iter().all(String::is_empty), "{about:?}");
                }
            }
        }
        assert_eq!(ACTIONS[PRELOAD], "PRELOAD SHADERS (RESTARTS THE GAME)");
        assert!(CONFIRM_PRELOAD.len() <= COLUMNS as usize);
        assert!(ABOUT_MFG.iter().all(|l| l.len() <= COLUMNS as usize));
        assert_eq!(ITEMS.iter().filter(|i| i.var == MFG).count(), 1);
    }

    #[test]
    fn values_cycle_both_ways() {
        let mut menu = Menu { values: ITEMS.iter().map(|i| i.values[0].0.to_owned()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, painted: None, fps_sample: None, buffers: None, line_buffers: None, failed: false };
        menu.started = menu.values.clone();
        let n = ITEMS[0].values.len();
        for _ in 0..n {
            menu.change(0, 1);
        }
        assert_eq!(menu.values[0], ITEMS[0].values[0].0);
        menu.change(0, -1);
        assert_eq!(menu.values[0], ITEMS[0].values[n - 1].0);
    }

    #[test]
    fn dead_ends_say_why_and_restart_only_changes_say_so() {
        let menu_at = |var: &str| ITEMS.iter().position(|item| item.var == var).unwrap();
        let mut menu = Menu { values: ITEMS.iter().map(|i| i.values[0].0.to_owned()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, painted: None, fps_sample: None, buffers: None, line_buffers: None, failed: false };
        menu.started = menu.values.clone();

        // No title window in a test: fullscreen cannot apply now and says so.
        let fullscreen = &ITEMS[menu_at("VICTORY_FULLSCREEN")];
        assert!(!live(fullscreen));
        assert_eq!(about_item(fullscreen)[0], "NO TITLE WINDOW HOOKED");

        // No frame generation planned at this start: the reason is shown, and Enter on the change restarts with it.
        let framegen = menu_at("VICTORY_MENU_FRAMEGEN");
        let about = about_item(&ITEMS[framegen]);
        assert_eq!(about[0], "FRAME GEN IS NOT READY AT THIS START:");
        assert!(!about[1].is_empty());
        assert_eq!(about[2], RESTART);
        menu.change(framegen, 1);
        assert_eq!(menu.note, RESTART_NOTE);

        // Frame generation chosen with DLSS off takes DLSS along for the restart.
        let dlss_at = menu_at("VICTORY_MENU_DLSS");
        menu.values[dlss_at] = "off".to_owned();
        menu.values[framegen] = "0".to_owned();
        menu.change(framegen, 1);
        assert_eq!((menu.values[framegen].as_str(), menu.values[dlss_at].as_str()), ("2", "quality"));
        assert_eq!(menu.note, "FRAME GEN NEEDS DLSS: DLSS QUALITY. ENTER RESTARTS");
        menu.change(dlss_at, -1);
        assert_eq!(menu.values[dlss_at], "off");
        assert_eq!(menu.note, "DLSS OFF ALSO ENDS FRAME GEN. ENTER RESTARTS");

        // Without DLSS running the DLSS model is a restart setting too; the type running would be live.
        assert!(!live(&ITEMS[menu_at("VICTORY_DLSS_PRESET")]));
        assert!(!live_value(&ITEMS[menu_at("VICTORY_MENU_FG_TYPE")], "auto"));

        let dlss = about_item(&ITEMS[menu_at("VICTORY_MENU_DLSS")]);
        assert!(dlss[0].starts_with("DLSS NOW: OFF"), "{dlss:?}");

        // A live one applies and says so.
        let graph = menu_at("VICTORY_PERF_GRAPH");
        menu.change(graph, 1);
        assert_eq!(menu.note, "FRAME TIME GRAPH: APPLIED NOW");
        menu.change(graph, 1);
    }

    #[test]
    fn the_live_file_reads_name_value_lines_and_the_light_switches_are_live() {

        let lines: Vec<_> = live_lines("# note\n VICTORY_AMBIENT_SPECULAR = 1,0.5 \n\nnot a line\nVICTORY_AMBIENT=\n").collect();
        assert_eq!(lines, [("VICTORY_AMBIENT_SPECULAR", "1,0.5"), ("VICTORY_AMBIENT", "")]);

        assert!(live_var("VICTORY_AMBIENT") && live_var("VICTORY_AMBIENT_SPECULAR") && live_var("VICTORY_AMBIENT_AIR"));
        assert!(live_var("VICTORY_AMBIENT_SHADE"));
        assert!(!live_var("VICTORY_MENU_CONSOLE"));
    }

    #[test]
    fn mouse_capture_starts_on_and_an_explicit_zero_is_live_off() {
        let capture = ITEMS.iter().find(|item| item.var == "VICTORY_MOUSE_CAPTURE").unwrap();
        assert!(live(capture));
        assert_eq!(capture.values[0].0, "1");
        assert_eq!(shown_value(capture, "0"), "OFF");
    }
}
