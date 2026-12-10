//! The title's life cycle. A console title is never told it is closing:
//! quitting it or launching a new game first constrains it (its
//! constrained-change routines run), then suspends it (its suspend routines
//! run, and it has a second to save) and then ends the process. Closing the
//! title's window does the same here; a new launch then starts `victory`
//! again, which waits for this process to be gone.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(clippy::too_many_arguments)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows_sys::Win32::UI::WindowsAndMessaging::{self as wm, HMENU};
use windows_sys::core::{PCSTR, PCWSTR, w};

use crate::{HleModule, hle_export};

/// A suspend routine (`quiesced`) or a constrained-change routine
/// (`constrained`): both take a flag and the title's context.
type Routine = extern "system" fn(flag: u8, context: *mut c_void);

/// Registration id, routine and context.
type Registration = (usize, Routine, usize);

/// Each suspend routine.
static ROUTINES: Mutex<Vec<Registration>> = Mutex::new(Vec::new());

/// Each constrained-change routine.
static CONSTRAINED: Mutex<Vec<Registration>> = Mutex::new(Vec::new());

fn routines() -> MutexGuard<'static, Vec<Registration>> {
    ROUTINES.lock().unwrap_or_else(|e| e.into_inner())
}

fn constrained() -> MutexGuard<'static, Vec<Registration>> {
    CONSTRAINED.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long the console lets suspend routines run before it ends the title.
const SUSPEND_DEADLINE: Duration = Duration::from_secs(1);

const ERROR_INVALID_PARAMETER: u32 = 87;

/// Adds `routine` to `list` and writes its registration id.
fn register(
    mut list: MutexGuard<'static, Vec<Registration>>,
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    let Some(routine) = routine else {
        return ERROR_INVALID_PARAMETER;
    };
    if registration.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    list.push((id, routine, context as usize));
    // SAFETY: checked non-null; the title passes room for its registration.
    unsafe { registration.write(id) };
    0
}

pub extern "system" fn RegisterAppStateChangeNotification(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    register(routines(), routine, context, registration)
}

pub extern "system" fn UnregisterAppStateChangeNotification(registration: usize) {
    routines().retain(|&(id, ..)| id != registration);
}

/// The host's own version never calls the routine (a desktop app is never
/// constrained), so a title waiting for it would never suspend.
pub extern "system" fn RegisterAppConstrainedChangeNotification(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    register(constrained(), routine, context, registration)
}

pub extern "system" fn UnregisterAppConstrainedChangeNotification(registration: usize) {
    constrained().retain(|&(id, ..)| id != registration);
}

/// The window procedure a title window had before ours.
const TITLE_PROC: PCWSTR = w!("victory.wndproc");

/// Fullscreen, the English keyboard and the mouse capture are asked for
/// (`=1`, or the F1 menu): left unset, the window and input stay as before.
pub(super) fn enabled(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| v == "1")
}

/// The window fullscreen was applied to, with its windowed styles and place to go back to.
struct Windowed {
    window: usize,
    style: u32,
    ex: u32,
    rect: RECT,
}

static WINDOWED: Mutex<Option<Windowed>> = Mutex::new(None);

/// The title's top-level window, for changes the F1 menu asks from another thread.
static TITLE_WINDOW: AtomicUsize = AtomicUsize::new(0);

static FULLSCREEN_CHANGED: std::sync::LazyLock<u32> = std::sync::LazyLock::new(|| {
    // SAFETY: the message name is a terminated string with static lifetime.
    unsafe { wm::RegisterWindowMessageW(w!("VIctory.FullscreenChanged")) }
});

/// Makes `hwnd` borderless and screen-sized while `VICTORY_FULLSCREEN=1`, and puts it back as it
/// was once the setting is off. Runs on the thread that owns the window.
fn fullscreen(hwnd: HWND) {

    let on = enabled("VICTORY_FULLSCREEN");
    let mut windowed = WINDOWED.lock().unwrap_or_else(|e| e.into_inner());
    let applied = windowed.as_ref().is_some_and(|w| w.window == hwnd as usize);
    if on == applied {
        return;
    }

    // SAFETY: this thread owns the top-level window.
    unsafe {
        let style = wm::GetWindowLongW(hwnd, wm::GWL_STYLE) as u32;
        let visible = style & wm::WS_VISIBLE;
        if !on {
            let Some(w) = windowed.take() else { return };
            let rect = restored_rect(w.rect);
            wm::SetWindowLongW(hwnd, wm::GWL_STYLE, windowed_style(w.style, style) as i32);
            wm::SetWindowLongW(hwnd, wm::GWL_EXSTYLE, w.ex as i32);
            wm::SetWindowPos(hwnd, std::ptr::null_mut(), rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top,
                wm::SWP_FRAMECHANGED | wm::SWP_NOZORDER | wm::SWP_NOACTIVATE | if visible != 0 { wm::SWP_SHOWWINDOW } else { 0 });
            tracing::info!(left = rect.left, top = rect.top, right = rect.right, bottom = rect.bottom, visible = visible != 0, "fullscreen: off, window restored");
            return;
        }

        let (width, height) = std::env::var("VICTORY_FULLSCREEN_RES")
            .ok().as_deref().and_then(parse_window_limit)
            .unwrap_or_else(|| (wm::GetSystemMetrics(wm::SM_CXSCREEN), wm::GetSystemMetrics(wm::SM_CYSCREEN)));
        let ex = wm::GetWindowLongW(hwnd, wm::GWL_EXSTYLE) as u32;
        let mut rect = RECT::default();
        wm::GetWindowRect(hwnd, &mut rect);
        *windowed = Some(Windowed { window: hwnd as usize, style, ex, rect });
        wm::SetWindowLongW(hwnd, wm::GWL_STYLE, fullscreen_style(style) as i32);
        wm::SetWindowLongW(hwnd, wm::GWL_EXSTYLE, (ex & !(wm::WS_EX_CLIENTEDGE | wm::WS_EX_WINDOWEDGE | wm::WS_EX_DLGMODALFRAME | wm::WS_EX_STATICEDGE)) as i32);
        wm::SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, width, height,
            wm::SWP_FRAMECHANGED | wm::SWP_NOZORDER | wm::SWP_NOACTIVATE | if visible != 0 { wm::SWP_SHOWWINDOW } else { 0 });
        tracing::info!(width, height, visible = visible != 0, "fullscreen: on");
    }
}

/// The borderless style for `style`: no frame, not maximized or minimized (a maximized window
/// keeps its maximized size and place over the one asked).
fn fullscreen_style(style: u32) -> u32 {
    (style & !(wm::WS_OVERLAPPEDWINDOW | wm::WS_MAXIMIZE | wm::WS_MINIMIZE)) | wm::WS_POPUP
}

/// The windowed style `saved` with the visibility the window has `now`. The style saved when
/// fullscreen is applied at the window's creation has no WS_VISIBLE; set back as it is, it
/// would hide the window, and presents to a hidden window show nothing.
fn windowed_style(saved: u32, now: u32) -> u32 {
    (saved & !wm::WS_VISIBLE) | (now & wm::WS_VISIBLE)
}

/// The place to put the window back to: the saved one, or one centred on the screen at three
/// quarters of its size when the saved one is empty (saved before the window had a size).
fn restored_rect(saved: RECT) -> RECT {

    if saved.right - saved.left >= 64 && saved.bottom - saved.top >= 64 {
        return saved;
    }
    // SAFETY: plain queries.
    let (sw, sh) = unsafe { (wm::GetSystemMetrics(wm::SM_CXSCREEN), wm::GetSystemMetrics(wm::SM_CYSCREEN)) };
    let (w, h) = (sw * 3 / 4, sh * 3 / 4);
    RECT { left: (sw - w) / 2, top: (sh - h) / 2, right: (sw + w) / 2, bottom: (sh + h) / 2 }
}

/// The F1 menu changed `VICTORY_FULLSCREEN`: the title's window thread applies it.
fn notify_fullscreen_changed() {

    let hwnd = TITLE_WINDOW.load(Ordering::Relaxed) as HWND;
    // SAFETY: a post to the hooked title window; a stale handle only fails the post.
    let posted = !hwnd.is_null() && *FULLSCREEN_CHANGED != 0 && unsafe { wm::PostMessageW(hwnd, *FULLSCREEN_CHANGED, 0, 0) } != 0;
    if !posted {
        tracing::warn!("fullscreen: could not notify the title window; applies at the next start");
    }
}

fn english_input() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse as kb;
    if !enabled("VICTORY_IME_ENGLISH") {
        return;
    }
    // SAFETY: enumerate loaded layouts; activate only on the window's thread.
    unsafe {
        static ENGLISH: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let layout = *ENGLISH.get_or_init(|| {
            let mut layouts = vec![std::ptr::null_mut(); kb::GetKeyboardLayoutList(0, std::ptr::null_mut()).max(0) as usize];
            let count = kb::GetKeyboardLayoutList(layouts.len() as i32, layouts.as_mut_ptr()).max(0) as usize;
            let found = layouts.iter().take(count).find(|&&h| h as usize & 0xffff_ffff == 0x0409_0409).copied();
            if found.is_none() { tracing::warn!("en-US keyboard layout unavailable; keeping current input language"); }
            found.unwrap_or(std::ptr::null_mut()) as usize
        });
        if layout != 0 { kb::ActivateKeyboardLayout(layout as kb::HKL, 0); }
    }
}

#[derive(Default)]
struct MouseCapture {
    window: usize,
    center: (i32, i32),
    reference: Option<(i32, i32)>,
    hidden: i32,
}
static MOUSE_CAPTURE: std::sync::LazyLock<Mutex<MouseCapture>> =
    std::sync::LazyLock::new(|| Mutex::new(MouseCapture::default()));

static CAPTURE_CHANGED: std::sync::LazyLock<u32> = std::sync::LazyLock::new(|| {
    // SAFETY: the message name is a terminated string with static lifetime.
    unsafe { wm::RegisterWindowMessageW(w!("VIctory.MouseCaptureChanged")) }
});

fn notify_mouse_capture_changed() {
    let held = MOUSE_CAPTURE.lock().unwrap_or_else(|e| e.into_inner()).window as HWND;
    // SAFETY: post to hooked windows in this process. The owner thread reads
    // the latest setting when it handles the message, including rapid toggles.
    unsafe {
        let foreground = wm::GetForegroundWindow();
        let mut windows = [held, foreground];
        if held == foreground { windows[1] = std::ptr::null_mut(); }
        for hwnd in windows {
            let mut pid = 0;
            if hwnd.is_null() { continue; }
            wm::GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != std::process::id() || wm::GetPropW(hwnd, TITLE_PROC).is_null() { continue; }
            if *CAPTURE_CHANGED == 0 || wm::PostMessageW(hwnd, *CAPTURE_CHANGED, 0, 0) == 0 {
                tracing::warn!("could not notify title window of mouse capture change");
            }
        }
    }
}

/// The title owns a hidden, clipped cursor while it has focus unless the setting is 0.
fn capture_wanted() -> bool {

    #[cfg(feature = "debugger")]
    if victory_gpu::DEBUGGER_CURSOR_RELEASE.load(std::sync::atomic::Ordering::Relaxed) { return false; }
    std::env::var_os("VICTORY_MOUSE_CAPTURE").is_none_or(|v| v != "0")
}

fn capture_mouse(hwnd: HWND, active: bool) {
    let mut state = MOUSE_CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    let wanted = capture_wanted();
    if !wanted && state.window == 0 { return; }
    // SAFETY: runs on the window thread; local geometry, balanced cursor count.
    unsafe {
        let active = wanted && active && wm::GetParent(hwnd).is_null()
            && wm::GetForegroundWindow() == hwnd && wm::IsIconic(hwnd) == 0;
        if !active {
            if state.window == hwnd as usize {
                wm::ClipCursor(std::ptr::null());
                for _ in 0..state.hidden { wm::ShowCursor(1); }
                *state = MouseCapture::default();
            }
            return;
        }
        if state.window != 0 && state.window != hwnd as usize { return; }
        let (mut area, mut origin) = (RECT::default(), POINT::default());
        if wm::GetClientRect(hwnd, &mut area) == 0 || ClientToScreen(hwnd, &mut origin) == 0
            || area.right <= 0 || area.bottom <= 0 { return; }
        let center = (origin.x + area.right / 2, origin.y + area.bottom / 2);
        area.left += origin.x; area.right += origin.x;
        area.top += origin.y; area.bottom += origin.y;
        if wm::ClipCursor(&area) == 0 { return; }
        if state.window == 0 {
            state.hidden = 1 + (wm::ShowCursor(0) + 1).max(0);
            for _ in 1..state.hidden { wm::ShowCursor(0); }
        }
        if state.center != center { state.reference = None; }
        state.window = hwnd as usize;
        state.center = center;
    }
}

pub(super) fn captured_mouse_delta() -> Option<(i64, i64)> {
    let mut state = MOUSE_CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    if state.window == 0 || !capture_wanted() { return None; }
    // SAFETY: sampling and warping serialize with capture/focus messages.
    unsafe {
        if wm::GetForegroundWindow() as usize != state.window { return None; }
        let mut point = POINT::default();
        if wm::GetCursorPos(&mut point) == 0 { state.reference = None; return None; }
        let point = (point.x, point.y);
        let warp = std::env::var_os("VICTORY_MOUSE_WARP").is_some_and(|v| v == "1");
        let warped = (warp && wm::SetCursorPos(state.center.0, state.center.1) != 0)
            .then_some(state.center);
        Some(mouse_motion(&mut state.reference, point, warped))
    }
}

fn mouse_motion(reference: &mut Option<(i32, i32)>, point: (i32, i32), warped: Option<(i32, i32)>) -> (i64, i64) {
    let delta = reference.map_or((0, 0), |(x, y)|
        (i64::from(point.0) - i64::from(x), i64::from(point.1) - i64::from(y)));
    *reference = Some(warped.unwrap_or(point));
    delta
}

pub extern "system" fn CreateWindowExW(
    ex_style: u32,
    class: PCWSTR,
    name: PCWSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let (x, y, width, height) = fit(parent, x, y, width, height);
    // SAFETY: the title's own arguments, forwarded (the size fitted).
    let hwnd = unsafe {
        wm::CreateWindowExW(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

/// See [`CreateWindowExW`].
pub extern "system" fn CreateWindowExA(
    ex_style: u32,
    class: PCSTR,
    name: PCSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let (x, y, width, height) = fit(parent, x, y, width, height);
    // SAFETY: the title's own arguments, forwarded (the size fitted).
    let hwnd = unsafe {
        wm::CreateWindowExA(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

/// A console title sizes its window to its render target (
/// the title: 3840x2160 on a Series X), which can exceed the host's screen.
/// A top-level window larger than the work area is shrunk to fit, keeping
/// its proportions, and centred; what it shows is scaled to it (the swap
/// chain stretches). `VICTORY_WINDOW_MAX=WIDTHxHEIGHT` applies a smaller
/// limit without changing the title's render targets.
fn fit(parent: HWND, x: i32, y: i32, width: i32, height: i32) -> (i32, i32, i32, i32) {
    let mut area = RECT::default();
    // SAFETY: `area` receives the primary monitor's work area.
    let known =
        unsafe { wm::SystemParametersInfoW(wm::SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0) };
    let limit = window_limit();
    let fitted = fit_with_limit(&area, width, height, limit);
    if !parent.is_null() || known == 0 || fitted == (width, height) {
        return (x, y, width, height);
    }
    tracing::info!(width, height, to = ?fitted, ?limit, "title window fitted to the screen");
    let (w, h) = fitted;
    let left = area.left + (area.right - area.left - w) / 2;
    let top = area.top + (area.bottom - area.top - h) / 2;
    (left, top, w, h)
}

fn parse_window_limit(value: &str) -> Option<(i32, i32)> {
    let (width, height) = value.trim().split_once(['x', 'X'])?;
    let (width, height) = (width.trim().parse().ok()?, height.trim().parse().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

fn window_limit() -> Option<(i32, i32)> {
    static LIMIT: std::sync::OnceLock<Option<(i32, i32)>> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        let value = std::env::var_os("VICTORY_WINDOW_MAX")?;
        let parsed = value.to_str().and_then(parse_window_limit);
        if parsed.is_none() {
            tracing::warn!(
                ?value,
                "ignoring invalid VICTORY_WINDOW_MAX; expected positive WIDTHxHEIGHT"
            );
        }
        parsed
    })
}

fn fit_with_limit(
    area: &RECT,
    width: i32,
    height: i32,
    limit: Option<(i32, i32)>,
) -> (i32, i32) {
    let Some((max_width, max_height)) = limit else {
        return fit_into(area, width, height);
    };
    let bounded = RECT {
        left: 0,
        top: 0,
        right: (area.right - area.left).min(max_width),
        bottom: (area.bottom - area.top).min(max_height),
    };
    fit_into(&bounded, width, height)
}

/// `width` x `height` scaled down to fit `area`, or unchanged if it fits
/// (or is `CW_USEDEFAULT`).
fn fit_into(area: &RECT, width: i32, height: i32) -> (i32, i32) {
    let (aw, ah) = (area.right - area.left, area.bottom - area.top);
    if width <= 0 || height <= 0 || aw <= 0 || ah <= 0 || (width <= aw && height <= ah) {
        return (width, height);
    }
    let scale = f64::min(
        f64::from(aw) / f64::from(width),
        f64::from(ah) / f64::from(height),
    );
    (
        (f64::from(width) * scale) as i32,
        (f64::from(height) * scale) as i32,
    )
}

/// Puts our procedure in front of the title's.
fn hook(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    let _ = victory_gpu::MOUSE_CAPTURE_CHANGED.set(notify_mouse_capture_changed);
    // SAFETY: a window this thread just created. The title's procedure is
    // stored before ours can run.
    unsafe {
        let title = wm::GetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC);
        wm::SetPropW(hwnd, TITLE_PROC, title as *mut c_void);
        wm::SetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC, window_proc as *const () as isize);
        if wm::GetParent(hwnd).is_null() {
            TITLE_WINDOW.store(hwnd as usize, Ordering::Relaxed);
            let _ = victory_gpu::FULLSCREEN_CHANGED.set(notify_fullscreen_changed);
            fullscreen(hwnd);
            english_input();
            capture_mouse(hwnd, true);
        }
    }
}

extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message >= 0xc000 && message == *CAPTURE_CHANGED {
        capture_mouse(hwnd, true);
        return 0;
    }
    if message >= 0xc000 && message == *FULLSCREEN_CHANGED {
        fullscreen(hwnd);
        return 0;
    }
    if let Some(result) = victory_gpu::debugger_window_message(hwnd as usize, message, wparam, lparam) {
        return result;
    }
    if message == wm::WM_SETFOCUS {
        english_input();
    }
    match message {
        wm::WM_KILLFOCUS | wm::WM_NCDESTROY => capture_mouse(hwnd, false),
        wm::WM_ACTIVATE => capture_mouse(hwnd, wparam & 0xffff != wm::WA_INACTIVE as usize),
        wm::WM_SETFOCUS | wm::WM_MOVE | wm::WM_SIZE => capture_mouse(hwnd, true),
        _ => {}
    }
    // A user close (close button, Alt+F4, window or taskbar menu); a
    // console title never sees one, nor a WM_CLOSE from it.
    if message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_CLOSE as usize {
        end_title("window closed", Box::new(|| {}));
        return 0;
    }
    // Alt or F10 puts a window into menu mode: the system runs a modal menu
    // loop on the thread that owns the window, which is the title's. The
    // title then stops (no frames, no input) until a key ends the loop, and
    // nothing shows it, since the window has no menu bar;
    // the title aborts itself about half a minute later. A console has no window
    // menu. The mouse still opens it from the title bar.
    if message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_KEYMENU as usize {
        return 0;
    }
    // SAFETY: the procedure `hook` stored, called the way the system would.
    unsafe {
        let title = wm::GetPropW(hwnd, TITLE_PROC);
        if message == wm::WM_NCDESTROY {
            wm::RemovePropW(hwnd, TITLE_PROC);
        }
        let title = std::mem::transmute::<*mut c_void, wm::WNDPROC>(title);
        wm::CallWindowProcW(title, hwnd, message, wparam, lparam)
    }
}

/// Suspends the title as the console does when it ends it, runs `then`
/// (once), then ends the process. Returns at once; later calls do nothing.
pub(crate) fn end_title(why: &'static str, then: Box<dyn FnOnce() + Send>) {
    static ENDING: AtomicBool = AtomicBool::new(false);
    if ENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let constrain = constrained().clone();
    let suspend = routines().clone();
    tracing::info!(
        constrained = constrain.len(),
        routines = suspend.len(),
        "{why}: suspending the title"
    );
    // Whoever comes first (the routines or the deadline) runs `then`; the
    // other waits for it, so the process never ends halfway through.
    let then = std::sync::Arc::new(Mutex::new(Some(then)));
    let finish = move |how: &str| {
        let mut then = then.lock().unwrap_or_else(|e| e.into_inner());
        tracing::info!("{how}; ending the title");
        if let Some(then) = then.take() {
            then();
        }
        end();
    };
    let late = finish.clone();
    // Not on the calling thread: titles hand the suspend to their window
    // thread and wait for it inside the routine.
    std::thread::spawn(move || {
        constrain_then_suspend(&constrain, &suspend);
        finish("title suspended");
    });
    std::thread::spawn(move || {
        std::thread::sleep(SUSPEND_DEADLINE);
        late("title did not finish suspending in time");
    });
}

/// Runs the constrained-change routines (constrained), then the suspend
/// routines (quiesced), as the console does when it suspends a title.
/// Grand Theft Auto VI's suspend routine waits for a state that only its
/// constrained routine brings about; called alone it never returns.
fn constrain_then_suspend(constrain: &[Registration], suspend: &[Registration]) {
    for &(_, routine, context) in constrain.iter().chain(suspend) {
        routine(1, context as *mut c_void);
    }
}

/// Set in the environment of a relaunched `victory`: an inherited handle
/// of the process it replaces.
const RELAUNCHED_FROM: &str = "VICTORY_RELAUNCHED_FROM";

/// Starts `victory` again with `args` (after the title has suspended); the
/// new process waits until this one has ended.
pub(crate) fn relaunch(args: Vec<std::ffi::OsString>) {
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    let mut me: HANDLE = std::ptr::null_mut();
    // SAFETY: an inheritable duplicate of our own process handle.
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentProcess(),
            GetCurrentProcess(),
            &mut me,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } != 0;
    let spawned = std::env::current_exe().and_then(|exe| {
        use std::os::windows::process::CommandExt;
        let mut command = std::process::Command::new(exe);
        command.args(&args).creation_flags(crate::child_flags(0));
        if duplicated {
            command.env(RELAUNCHED_FROM, (me as usize).to_string());
        }
        command.spawn()
    });
    match spawned {
        Ok(child) => tracing::info!(pid = child.id(), ?args, "relaunched"),
        Err(e) => tracing::warn!(%e, "relaunch failed; the title just ends"),
    }
}

/// In a relaunched `victory`: waits (30 s at most) for the process it
/// replaces to be gone, so the two never share the title's files.
pub fn wait_for_previous() {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let Some(handle) = std::env::var(RELAUNCHED_FROM)
        .ok()
        .and_then(|h| h.parse::<usize>().ok())
    else {
        return;
    };
    // SAFETY: removing our own variable before any other thread reads it.
    unsafe { std::env::remove_var(RELAUNCHED_FROM) };
    let handle = handle as HANDLE;
    // SAFETY: the inherited process handle the previous process gave us.
    unsafe {
        WaitForSingleObject(handle, 30_000);
        CloseHandle(handle);
    }
}

fn end() {
    // Compiled host pipelines kept for the next run.
    #[cfg(windows)]
    victory_gpu::pipeline::save_pipeline_cache();
    victory_core::logging::flush();
    // SAFETY: ends this process, as the console ends a suspended title.
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "lifecycle",
        dlls: &[
            "api-ms-win-core-psm-appnotify-*",
            "ext-ms-win-rtcore-ntuser-window-*",
        ],
        exports: vec![
            hle_export!(RegisterAppStateChangeNotification),
            hle_export!(UnregisterAppStateChangeNotification),
            hle_export!(RegisterAppConstrainedChangeNotification),
            hle_export!(UnregisterAppConstrainedChangeNotification),
            hle_export!(CreateWindowExW),
            hle_export!(CreateWindowExA),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_reference_handles_focus_reset_and_warp() {
        if !capture_wanted() { assert_eq!(captured_mouse_delta(), None); }
        let mut reference = None;
        assert_eq!(mouse_motion(&mut reference, (480, 390), None), (0, 0));
        assert_eq!(mouse_motion(&mut reference, (500, 400), None), (20, 10));
        reference = None; // Refocus never reports motion from another application.
        assert_eq!(mouse_motion(&mut reference, (500, 400), Some((960, 540))), (0, 0));
        assert_eq!(mouse_motion(&mut reference, (970, 535), Some((960, 540))), (10, -5));
        assert_eq!(mouse_motion(&mut reference, (960, 540), None), (0, 0));
        assert_eq!(reference, Some((960, 540))); // Failed/disabled warp uses the sample.
    }

    extern "system" fn noop(_: u8, _: *mut c_void) {}

    #[test]
    fn registrations_come_and_go() {
        let (mut a, mut b) = (0, 0);
        assert_eq!(
            RegisterAppStateChangeNotification(Some(noop), std::ptr::null_mut(), &mut a),
            0
        );
        assert_eq!(
            RegisterAppStateChangeNotification(Some(noop), std::ptr::null_mut(), &mut b),
            0
        );
        UnregisterAppStateChangeNotification(a);
        let left: Vec<_> = routines().iter().map(|r| r.0).collect();
        assert_eq!(left, [b]);
    }

    #[test]
    fn constrained_registrations_come_and_go() {
        let (mut a, mut b) = (0, 0);
        assert_eq!(
            RegisterAppConstrainedChangeNotification(Some(noop), std::ptr::null_mut(), &mut a),
            0
        );
        assert_eq!(
            RegisterAppConstrainedChangeNotification(Some(noop), std::ptr::null_mut(), &mut b),
            0
        );
        assert_eq!(
            RegisterAppConstrainedChangeNotification(None, std::ptr::null_mut(), &mut a),
            ERROR_INVALID_PARAMETER
        );
        UnregisterAppConstrainedChangeNotification(a);
        let left: Vec<_> = constrained().iter().map(|r| r.0).collect();
        assert_eq!(left, [b]);
    }

    /// What `recording_routine` saw: (context, flag) per call, in order.
    static CALLS: Mutex<Vec<(usize, u8)>> = Mutex::new(Vec::new());

    extern "system" fn recording_routine(flag: u8, context: *mut c_void) {
        CALLS.lock().unwrap().push((context as usize, flag));
    }

    #[test]
    fn constrained_routines_run_before_suspend_routines() {
        let r: Routine = recording_routine;
        constrain_then_suspend(&[(1, r, 10), (2, r, 11)], &[(3, r, 20), (4, r, 21)]);
        assert_eq!(*CALLS.lock().unwrap(), [(10, 1), (11, 1), (20, 1), (21, 1)]);
    }

    #[test]
    fn oversized_windows_shrink_to_the_screen() {
        let area = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(fit_into(&area, 3840, 2160), (1848, 1040));
        assert_eq!(fit_into(&area, 1280, 720), (1280, 720));
        assert_eq!(
            fit_into(&area, wm::CW_USEDEFAULT, 0),
            (wm::CW_USEDEFAULT, 0)
        );
    }

    #[test]
    fn configured_window_limit_fits_4k_into_1080p() {
        let area = RECT {
            left: 100,
            top: 50,
            right: 2660,
            bottom: 1490,
        };
        assert_eq!(fit_with_limit(&area, 3840, 2160, Some((1920, 1080))), (1920, 1080));
        assert_eq!(fit_with_limit(&area, 640, 480, Some((1920, 1080))), (640, 480));
        assert_eq!(fit_with_limit(&area, 3840, 2160, None), (2560, 1440));
    }

    #[test]
    fn configured_window_limit_still_respects_the_work_area() {
        let area = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(fit_with_limit(&area, 3840, 2160, Some((2560, 1440))), (1848, 1040));
        assert_eq!(
            fit_with_limit(&area, wm::CW_USEDEFAULT, 0, Some((1920, 1080))),
            (wm::CW_USEDEFAULT, 0)
        );
    }

    #[test]
    fn configured_window_limit_preserves_non_widescreen_proportions() {
        let area = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        assert_eq!(fit_with_limit(&area, 1600, 1200, Some((1920, 1080))), (1440, 1080));
    }

    #[test]
    fn window_limit_requires_two_positive_dimensions() {
        assert_eq!(parse_window_limit("1920x1080"), Some((1920, 1080)));
        assert_eq!(parse_window_limit(" 1920 X 1080 "), Some((1920, 1080)));
        for bad in [
            "",
            "1920",
            "0x1080",
            "1920x0",
            "-1x1080",
            "1920x-1",
            "1920x1080x2",
            "2147483648x1080",
        ] {
            assert_eq!(parse_window_limit(bad), None, "{bad}");
        }
    }

    #[test]
    fn leaving_fullscreen_keeps_the_window_shown_and_on_the_screen() {
        // Saved at creation (not yet shown), restored once shown: it stays shown.
        let saved = wm::WS_OVERLAPPEDWINDOW;
        let shown = fullscreen_style(saved | wm::WS_VISIBLE);
        assert_eq!(shown & wm::WS_POPUP, wm::WS_POPUP);
        assert_eq!(shown & (wm::WS_CAPTION | wm::WS_THICKFRAME | wm::WS_MAXIMIZE), 0);
        assert_eq!(windowed_style(saved, shown), saved | wm::WS_VISIBLE);
        assert_eq!(windowed_style(saved | wm::WS_VISIBLE, shown & !wm::WS_VISIBLE), saved);

        let empty = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let r = restored_rect(empty);
        assert!(r.right - r.left >= 64 && r.bottom - r.top >= 64, "{} {} {} {}", r.left, r.top, r.right, r.bottom);
        let kept = RECT { left: 10, top: 20, right: 810, bottom: 620 };
        assert_eq!(restored_rect(kept).right, 810);
    }

    #[test]
    fn hooked_windows_still_reach_the_title_procedure() {
        let null = std::ptr::null_mut();
        let hwnd = CreateWindowExW(
            0,
            w!("STATIC"),
            w!("before"),
            0,
            0,
            0,
            10,
            10,
            null,
            null,
            null,
            std::ptr::null(),
        );
        assert!(!hwnd.is_null());
        let mut text = [0u16; 16];
        // SAFETY: our window; the buffer holds 16 characters.
        unsafe {
            assert_eq!(wm::GetWindowLongW(hwnd, wm::GWL_STYLE) as u32 & wm::WS_POPUP != 0, enabled("VICTORY_FULLSCREEN"));
            wm::SetWindowTextW(hwnd, w!("after"));
            let n = wm::GetWindowTextW(hwnd, text.as_mut_ptr(), 16);
            assert_eq!(String::from_utf16_lossy(&text[..n as usize]), "after");
            assert!(!wm::GetPropW(hwnd, TITLE_PROC).is_null());
            wm::DestroyWindow(hwnd);
        }
    }

    #[test]
    fn hooked_window_forwards_queued_mouse_messages_on_the_window_thread() {
        let null = std::ptr::null_mut();
        let hwnd = CreateWindowExW(0, w!("STATIC"), w!("mouse"), 0, 0, 0, 10, 10,
            null, null, null, std::ptr::null());
        assert!(!hwnd.is_null());
        let messages = [wm::WM_MOUSEMOVE, wm::WM_LBUTTONDOWN, wm::WM_LBUTTONUP, wm::WM_MOUSEWHEEL];
        // SAFETY: this thread owns the window and pumps its queue. The original
        // procedure is restored before destroying the window.
        unsafe {
            let title = wm::GetPropW(hwnd, TITLE_PROC);
            wm::SetPropW(hwnd, TITLE_PROC, record_mouse as *const () as *mut c_void);
            for (i, message) in messages.iter().copied().enumerate() {
                assert_ne!(wm::PostMessageW(hwnd, message, i, 0x00040003), 0);
                let mut queued = wm::MSG::default();
                assert_eq!(wm::GetMessageW(&mut queued, hwnd, message, message), 1);
                wm::DispatchMessageW(&queued);
            }
            wm::SetPropW(hwnd, TITLE_PROC, title);
            wm::DestroyWindow(hwnd);
        }
        let expected: Vec<_> = messages.into_iter().enumerate()
            .map(|(i, message)| (message, i, 0x00040003)).collect();
        MOUSE_MESSAGES.with(|log| assert_eq!(*log.borrow(), expected));
    }

    thread_local! {
        static MOUSE_MESSAGES: std::cell::RefCell<Vec<(u32, WPARAM, LPARAM)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    extern "system" fn record_mouse(_: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if matches!(message, wm::WM_MOUSEMOVE | wm::WM_LBUTTONDOWN | wm::WM_LBUTTONUP | wm::WM_MOUSEWHEEL) {
            MOUSE_MESSAGES.with(|log| log.borrow_mut().push((message, wparam, lparam)));
        }
        0
    }

    thread_local! {
        /// The system commands `recording` received, low four bits cleared.
        static COMMANDS: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Stands in for a title's procedure: notes system commands and acts
    /// on none of them (no menu loop, no minimising).
    extern "system" fn recording(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == wm::WM_SYSCOMMAND {
            COMMANDS.with(|c| c.borrow_mut().push(wparam & 0xFFF0));
            return 0;
        }
        // SAFETY: the system's default procedure, called as the system would.
        unsafe { wm::DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    #[test]
    fn the_keyboard_menu_never_reaches_the_title() {
        let null = std::ptr::null_mut();
        let hwnd = CreateWindowExW(
            0,
            w!("STATIC"),
            w!("menu"),
            0,
            0,
            0,
            10,
            10,
            null,
            null,
            null,
            std::ptr::null(),
        );
        assert!(!hwnd.is_null());
        // SAFETY: our window, owned by this thread, so each message is
        // handled before SendMessageW returns. `recording` stands in for the
        // title's procedure and the original is put back before the window
        // is destroyed.
        unsafe {
            let title = wm::GetPropW(hwnd, TITLE_PROC);
            wm::SetPropW(hwnd, TITLE_PROC, recording as *const () as *mut c_void);
            let command = |c: u32, key: u8| {
                wm::SendMessageW(hwnd, wm::WM_SYSCOMMAND, c as usize, LPARAM::from(key))
            };
            command(wm::SC_KEYMENU, 0); // Alt or F10
            command(wm::SC_KEYMENU, b' '); // Alt+Space
            command(wm::SC_KEYMENU | 1, 0); // the low bits are the system's
            command(wm::SC_MINIMIZE, 0);
            wm::SetPropW(hwnd, TITLE_PROC, title);
            wm::DestroyWindow(hwnd);
        }
        let seen = COMMANDS.with(|c| c.borrow().clone());
        assert_eq!(seen, [wm::SC_MINIMIZE as usize]);
    }

    #[test]
    #[ignore = "requires exclusive access to an interactive Windows desktop"]
    fn stationary_mouse_capture_toggle_preserves_title_capture() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse as kb;
        use std::ptr::{null, null_mut};

        fn cursor_count() -> i32 {
            // SAFETY: balanced calls query this window thread's display count.
            unsafe { wm::ShowCursor(1); wm::ShowCursor(0) }
        }
        fn bounds(r: &RECT) -> [i32; 4] { [r.left, r.top, r.right, r.bottom] }
        fn clip() -> RECT {
            let mut rect = RECT::default();
            // SAFETY: writable output for the current desktop clip.
            assert_ne!(unsafe { wm::GetClipCursor(&mut rect) }, 0);
            rect
        }
        struct Restore {
            window: HWND,
            foreground: HWND,
            clip: RECT,
            desktop: Option<RECT>,
            point: POINT,
            count: i32,
            setting: Option<std::ffi::OsString>,
        }
        impl Drop for Restore {
            fn drop(&mut self) {
                // SAFETY: this isolated test owns the window and desktop until teardown.
                unsafe {
                    if !self.window.is_null() { wm::DestroyWindow(self.window); }
                    if !self.foreground.is_null() { wm::SetForegroundWindow(self.foreground); }
                    if self.desktop.as_ref().is_some_and(|r| bounds(r) == bounds(&self.clip)) {
                        wm::ClipCursor(null());
                    } else {
                        wm::ClipCursor(&self.clip);
                    }
                    wm::SetCursorPos(self.point.x, self.point.y);
                    let mut current = cursor_count();
                    while current < self.count { current = wm::ShowCursor(1); }
                    while current > self.count { current = wm::ShowCursor(0); }
                    match &self.setting {
                        Some(value) => std::env::set_var("VICTORY_MOUSE_CAPTURE", value),
                        None => std::env::remove_var("VICTORY_MOUSE_CAPTURE"),
                    }
                }
            }
        }
        // SAFETY: run singly on the input desktop. This thread owns and pumps the title window.
        unsafe {
            let mut point = POINT::default();
            assert_ne!(wm::GetCursorPos(&mut point), 0);
            let mut restore = Restore {
                window: null_mut(), foreground: wm::GetForegroundWindow(), clip: clip(),
                desktop: None, point, count: cursor_count(),
                setting: std::env::var_os("VICTORY_MOUSE_CAPTURE"),
            };
            assert_ne!(wm::ClipCursor(null()), 0);
            let desktop = clip();
            restore.desktop = Some(desktop);
            std::env::set_var("VICTORY_MOUSE_CAPTURE", "0");
            let hwnd = CreateWindowExW(0, w!("STATIC"), w!("Mouse capture regression"),
                wm::WS_POPUP | wm::WS_VISIBLE, 50, 50, 240, 160,
                null_mut(), null_mut(), null_mut(), null());
            restore.window = hwnd;
            assert!(!hwnd.is_null());
            wm::SetForegroundWindow(hwnd);
            assert_eq!(wm::GetForegroundWindow(), hwnd, "test window must have foreground");
            let mut client = RECT::default();
            let mut origin = POINT::default();
            assert_ne!(wm::GetClientRect(hwnd, &mut client), 0);
            assert_ne!(ClientToScreen(hwnd, &mut origin), 0);
            let expected = [origin.x, origin.y, origin.x + client.right, origin.y + client.bottom];
            assert_ne!(expected, bounds(&desktop));
            assert_ne!(wm::SetCursorPos(origin.x + client.right / 2, origin.y + client.bottom / 2), 0);
            kb::SetCapture(hwnd);
            assert_eq!(kb::GetCapture(), hwnd);
            let initial = cursor_count();

            let notify = *victory_gpu::MOUSE_CAPTURE_CHANGED.get().expect("hook registered");
            let message = *CAPTURE_CHANGED;
            assert_ne!(message, 0);
            for on in [true, false] {
                // The settings menu runs off the title thread. Dispatch only its notification,
                // so queued focus, movement, or resize messages cannot reconcile capture for it.
                std::thread::spawn(move || {
                    if on { std::env::set_var("VICTORY_MOUSE_CAPTURE", "1"); }
                    else { std::env::set_var("VICTORY_MOUSE_CAPTURE", "0"); }
                    notify();
                }).join().unwrap();
                let deadline = std::time::Instant::now() + Duration::from_secs(2);
                let mut queued = wm::MSG::default();
                while wm::PeekMessageW(&mut queued, hwnd, message, message, wm::PM_REMOVE) == 0 {
                    assert!(std::time::Instant::now() < deadline, "capture notification timed out");
                    std::thread::sleep(Duration::from_millis(2));
                }
                assert_eq!(queued.message, message);
                wm::DispatchMessageW(&queued);
                assert_eq!(kb::GetCapture(), hwnd, "title-owned capture was released");
                if on {
                    assert_eq!(bounds(&clip()), expected);
                    assert!(cursor_count() < initial && cursor_count() < 0);
                } else {
                    assert_eq!(bounds(&clip()), bounds(&desktop));
                    assert_eq!(cursor_count(), initial);
                }
            }
            kb::ReleaseCapture();
            let point = POINT { x: origin.x + 12, y: origin.y + 14 };
            assert_eq!(wm::WindowFromPoint(point), hwnd, "desktop hit-test target");
            let title = wm::GetPropW(hwnd, TITLE_PROC);
            wm::SetPropW(hwnd, TITLE_PROC, record_mouse as *const () as *mut c_void);
            assert_ne!(wm::SetCursorPos(point.x, point.y), 0);
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                let mut mouse = wm::MSG::default();
                if wm::PeekMessageW(&mut mouse, hwnd, wm::WM_MOUSEMOVE, wm::WM_MOUSEMOVE, wm::PM_REMOVE) != 0 {
                    wm::DispatchMessageW(&mouse);
                    if MOUSE_MESSAGES.with(|log| log.borrow().last().is_some_and(|m| m.2 == (14 << 16 | 12))) { break; }
                }
                assert!(std::time::Instant::now() < deadline, "Windows movement missed the title procedure");
                std::thread::sleep(Duration::from_millis(2));
            }
            wm::SetPropW(hwnd, TITLE_PROC, title);
        }
    }
}
