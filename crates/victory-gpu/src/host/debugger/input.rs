//! Window-thread messages queued for the presenter. ImGui is touched only by
//! the presenter; there is no key polling thread or synthesized text mapping.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};
use std::sync::atomic::Ordering;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse as kb;
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

#[derive(Debug, PartialEq)]
enum Event {
    Position([f32; 2]),
    Button(imgui::MouseButton, bool),
    Wheel([f32; 2]),
    Key(u16, bool),
    Text(char),
    Reset,
}

#[derive(Default)]
struct Input {
    hwnd: usize,
    scale: [f32; 2],
    bounds: [f32; 4],
    keyboard: bool,
    buttons: u8,
    owns_capture: bool,
    surrogate: Option<u16>,
    held: std::collections::BTreeSet<u16>,
    events: VecDeque<Event>,
}

fn input() -> MutexGuard<'static, Input> {
    static INPUT: Mutex<Input> = Mutex::new(Input {
        hwnd: 0, scale: [1.0; 2], bounds: [0.0; 4], keyboard: false,
        buttons: 0, owns_capture: false, surrogate: None, held: std::collections::BTreeSet::new(), events: VecDeque::new(),
    });
    INPUT.lock().unwrap_or_else(|e| e.into_inner())
}

impl Input {
    fn push(&mut self, event: Event) {
        if matches!(event, Event::Position(_)) && matches!(self.events.back(), Some(Event::Position(_))) {
            self.events.pop_back();
        }
        // A pathological message flood resets held state instead of losing a
        // release and leaving a drag or modifier stuck.
        if self.events.len() >= 4096 {
            self.events.clear();
            self.events.push_back(Event::Reset);
            self.buttons = 0;
            self.surrogate = None;
        }
        self.events.push_back(event);
    }

    fn text(&mut self, unit: u16) {
        if (0xd800..=0xdbff).contains(&unit) {
            if self.surrogate.replace(unit).is_some() { self.push(Event::Text(char::REPLACEMENT_CHARACTER)); }
            return;
        }
        if let Some(high) = self.surrogate.take() {
            if (0xdc00..=0xdfff).contains(&unit) {
                let code = 0x10000 + ((u32::from(high) - 0xd800) << 10) + u32::from(unit) - 0xdc00;
                self.push(Event::Text(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER)));
                return;
            }
            self.push(Event::Text(char::REPLACEMENT_CHARACTER));
        }
        self.push(Event::Text(char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER)));
    }

    fn position(&self, packed: isize) -> [f32; 2] {
        [f32::from(packed as i16) * self.scale[0], f32::from((packed >> 16) as i16) * self.scale[1]]
    }

    fn hit(&self, [x, y]: [f32; 2]) -> bool {
        let [l, t, r, b] = self.bounds;
        x >= l && x < r && y >= t && y < b
    }
}

pub(super) fn release() {
    crate::DEBUGGER_INPUT_CAPTURE.store(false, Ordering::Relaxed);
    if crate::DEBUGGER_CURSOR_RELEASE.swap(false, Ordering::Relaxed) {
        if let Some(notify) = crate::MOUSE_CAPTURE_CHANGED.get() { notify(); }
    }
}

/// Called on the owning window thread, before forwarding to the title. No
/// ImGui calls or presenter locks are made here. System shortcuts still pass.
pub(crate) fn message(hwnd: usize, message: u32, wparam: usize, lparam: isize) -> Option<isize> {
    let mut state = input();
    if state.hwnd != hwnd { return None; }
    if message == wm::WM_KEYDOWN && wparam == kb::VK_OEM_3 as usize {
        if lparam & (1 << 30) == 0 {
            let on = !super::shown().load(Ordering::Relaxed);
            super::shown().store(on, Ordering::Relaxed);
            super::VISIBILITY.fetch_add(1, Ordering::Relaxed);
            state.push(Event::Reset);
            drop(state);
            release();
            tracing::info!(shown = on, "debugger panel toggled from window procedure");
        }
        return Some(0);
    }
    if message == wm::WM_KEYUP && wparam == kb::VK_OEM_3 as usize { return Some(0); }
    if message == wm::WM_KILLFOCUS || message == wm::WM_NCDESTROY {
        state.keyboard = false;
        state.buttons = 0;
        state.surrogate = None;
        state.push(Event::Reset);
        let owned = std::mem::take(&mut state.owns_capture);
        drop(state);
        release();
        // SAFETY: called on the window thread, and only for our own capture.
        if owned { unsafe { kb::ReleaseCapture(); } }
        return None;
    }
    let active = super::shown().load(Ordering::Relaxed)
        && !crate::SETTINGS_MENU_OPEN.load(Ordering::Relaxed);
    if !active { return None; }
    if message == wm::WM_UNICHAR && wparam == wm::UNICODE_NOCHAR as usize { return Some(1); }
    // F1 and system keys retain their existing window/menu behavior.
    let pass = wparam == kb::VK_F1 as usize && matches!(message, wm::WM_KEYDOWN | wm::WM_KEYUP)
        || matches!(message, wm::WM_SYSKEYDOWN | wm::WM_SYSKEYUP | wm::WM_SYSCHAR);
    let mut consumed = false;
    let mut capture = false;
    let mut release_capture = false;
    match message {
        wm::WM_MOUSEMOVE => {
            let p = state.position(lparam);
            consumed = state.hit(p) || state.buttons != 0;
            state.push(Event::Position(p));
            // SAFETY: a live window and a correctly sized tracking request.
            unsafe {
                let mut track = kb::TRACKMOUSEEVENT { cbSize: std::mem::size_of::<kb::TRACKMOUSEEVENT>() as u32,
                    dwFlags: kb::TME_LEAVE, hwndTrack: hwnd as HWND, dwHoverTime: 0 };
                kb::TrackMouseEvent(&mut track);
            }
        }
        0x02a3 => { state.push(Event::Position([-f32::MAX; 2])); }
        wm::WM_LBUTTONDOWN | wm::WM_LBUTTONUP | wm::WM_LBUTTONDBLCLK |
        wm::WM_RBUTTONDOWN | wm::WM_RBUTTONUP | wm::WM_RBUTTONDBLCLK |
        wm::WM_MBUTTONDOWN | wm::WM_MBUTTONUP | wm::WM_MBUTTONDBLCLK |
        wm::WM_XBUTTONDOWN | wm::WM_XBUTTONUP | wm::WM_XBUTTONDBLCLK => {
            let (button, bit, down) = match message {
                wm::WM_LBUTTONDOWN | wm::WM_LBUTTONDBLCLK => (imgui::MouseButton::Left, 1, true),
                wm::WM_LBUTTONUP => (imgui::MouseButton::Left, 1, false),
                wm::WM_RBUTTONDOWN | wm::WM_RBUTTONDBLCLK => (imgui::MouseButton::Right, 2, true),
                wm::WM_RBUTTONUP => (imgui::MouseButton::Right, 2, false),
                wm::WM_MBUTTONDOWN | wm::WM_MBUTTONDBLCLK => (imgui::MouseButton::Middle, 4, true),
                wm::WM_MBUTTONUP => (imgui::MouseButton::Middle, 4, false),
                _ => (if wparam >> 16 == 1 { imgui::MouseButton::Extra1 } else { imgui::MouseButton::Extra2 },
                    if wparam >> 16 == 1 { 8 } else { 16 }, message != wm::WM_XBUTTONUP),
            };
            let p = state.position(lparam);
            consumed = state.hit(p) || state.buttons & bit != 0;
            state.push(Event::Position(p));
            if consumed {
                if down { state.buttons |= bit; capture = true; } else { state.buttons &= !bit; }
                state.push(Event::Button(button, down));
                release_capture = state.buttons == 0 && std::mem::take(&mut state.owns_capture);
                crate::DEBUGGER_INPUT_CAPTURE.store(true, Ordering::Relaxed);
            }
        }
        wm::WM_MOUSEWHEEL | wm::WM_MOUSEHWHEEL => {
            let mut point = POINT { x: lparam as i16 as i32, y: (lparam >> 16) as i16 as i32 };
            // SAFETY: live presenter window and writable local coordinates.
            unsafe { windows_sys::Win32::Graphics::Gdi::ScreenToClient(hwnd as HWND, &mut point); }
            consumed = state.hit([point.x as f32 * state.scale[0], point.y as f32 * state.scale[1]]);
            let amount = (wparam >> 16) as i16 as f32 / 120.0;
            if consumed { state.push(Event::Wheel(if message == wm::WM_MOUSEWHEEL { [0.0, amount] } else { [-amount, 0.0] })); }
        }
        wm::WM_KEYDOWN | wm::WM_KEYUP | wm::WM_SYSKEYDOWN | wm::WM_SYSKEYUP => {
            let vk = match wparam as u16 {
                kb::VK_SHIFT => if (lparam >> 16) & 0xff == 0x36 { kb::VK_RSHIFT } else { kb::VK_LSHIFT },
                kb::VK_CONTROL => if lparam & (1 << 24) != 0 { kb::VK_RCONTROL } else { kb::VK_LCONTROL },
                kb::VK_MENU => if lparam & (1 << 24) != 0 { kb::VK_RMENU } else { kb::VK_LMENU },
                vk => vk,
            };
            state.push(Event::Key(vk, matches!(message, wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN)));
            consumed = state.keyboard && !pass;
        }
        wm::WM_CHAR => {
            if !matches!(wparam, 0x60 | 0x7e) { state.text(wparam as u16); }
            consumed = state.keyboard;
        }
        wm::WM_UNICHAR => {
            if let Some(c) = char::from_u32(wparam as u32) { state.push(Event::Text(c)); }
            consumed = state.keyboard;
        }
        wm::WM_CAPTURECHANGED => {
            state.buttons = 0;
            state.owns_capture = false;
            state.push(Event::Reset);
        }
        _ => {}
    }
    drop(state);
    // Set/ReleaseCapture can reenter a window procedure; never hold the queue
    // mutex across them. Do not release capture owned by the title.
    if capture {
        // SAFETY: window-thread capture of our live window.
        unsafe {
            if kb::GetCapture().is_null() {
                kb::SetCapture(hwnd as HWND);
                input().owns_capture = true;
            }
        }
    }
    if release_capture { unsafe { kb::ReleaseCapture(); } }
    if consumed && !pass {
        Some(if matches!(message, wm::WM_XBUTTONDOWN | wm::WM_XBUTTONUP | wm::WM_XBUTTONDBLCLK) { 1 } else { 0 })
    } else { None }
}

fn key(vk: u16) -> Option<imgui::Key> {
    use imgui::Key as K;
    Some(match vk {
        0x30..=0x39 => [K::Alpha0,K::Alpha1,K::Alpha2,K::Alpha3,K::Alpha4,K::Alpha5,K::Alpha6,K::Alpha7,K::Alpha8,K::Alpha9][(vk-0x30) as usize],
        0x41..=0x5a => [K::A,K::B,K::C,K::D,K::E,K::F,K::G,K::H,K::I,K::J,K::K,K::L,K::M,K::N,K::O,K::P,K::Q,K::R,K::S,K::T,K::U,K::V,K::W,K::X,K::Y,K::Z][(vk-0x41) as usize],
        0x09 => K::Tab, 0x25 => K::LeftArrow, 0x26 => K::UpArrow, 0x27 => K::RightArrow, 0x28 => K::DownArrow,
        0x21 => K::PageUp, 0x22 => K::PageDown, 0x24 => K::Home, 0x23 => K::End,
        0x2d => K::Insert, 0x2e => K::Delete, 0x08 => K::Backspace, 0x20 => K::Space,
        0x0d => K::Enter, 0x1b => K::Escape, 0xa0 => K::LeftShift, 0xa1 => K::RightShift,
        0xa2 => K::LeftCtrl, 0xa3 => K::RightCtrl, 0xa4 => K::LeftAlt, 0xa5 => K::RightAlt,
        0x5b => K::LeftSuper, 0x5c => K::RightSuper, 0x5d => K::Menu,
        0xba => K::Semicolon, 0xbb => K::Equal, 0xbc => K::Comma, 0xbd => K::Minus,
        0xbe => K::Period, 0xbf => K::Slash, 0xdb => K::LeftBracket, 0xdc => K::Backslash,
        0xdd => K::RightBracket, 0xde => K::Apostrophe,
        _ => return None,
    })
}

pub(super) fn bind(hwnd: usize, size: [f32; 2]) {
    let mut rect = RECT::default();
    // SAFETY: live presenter window and room for its rectangle.
    unsafe { wm::GetClientRect(hwnd as HWND, &mut rect); }
    let mut state = input();
    state.hwnd = hwnd;
    state.scale = [size[0] / (rect.right - rect.left).max(1) as f32, size[1] / (rect.bottom - rect.top).max(1) as f32];
}

pub(super) fn prepare(on: bool, io: &mut imgui::Io) {
    let mut state = input();
    let events = std::mem::take(&mut state.events);
    let mut held = std::mem::take(&mut state.held);
    if !on { state.keyboard = false; }
    drop(state);
    if crate::DEBUGGER_CURSOR_RELEASE.swap(on, Ordering::Relaxed) != on {
        if let Some(notify) = crate::MOUSE_CAPTURE_CHANGED.get() { notify(); }
    }
    for event in events.into_iter().chain((!on).then_some(Event::Reset)) {
        match event {
            Event::Position(p) if on => io.add_mouse_pos_event(p),
            Event::Button(b, down) if on => io.add_mouse_button_event(b, down),
            Event::Wheel(wheel) if on => io.add_mouse_wheel_event(wheel),
            Event::Key(vk, down) if on => {
                if down { held.insert(vk); } else { held.remove(&vk); }
                if let Some(key) = key(vk) { io.add_key_event(key, down); }
                io.add_key_event(imgui::Key::ModCtrl, held.contains(&0xa2) || held.contains(&0xa3));
                io.add_key_event(imgui::Key::ModShift, held.contains(&0xa0) || held.contains(&0xa1));
                io.add_key_event(imgui::Key::ModAlt, held.contains(&0xa4) || held.contains(&0xa5));
                io.add_key_event(imgui::Key::ModSuper, held.contains(&0x5b) || held.contains(&0x5c));
            }
            Event::Text(c) if on => io.add_input_character(c),
            Event::Reset => {
                held.clear();
                for modifier in [imgui::Key::ModCtrl, imgui::Key::ModShift, imgui::Key::ModAlt, imgui::Key::ModSuper] { io.add_key_event(modifier, false); }
                for vk in 0..256 { if let Some(key) = key(vk) { io.add_key_event(key, false); } }
                for b in [imgui::MouseButton::Left, imgui::MouseButton::Right, imgui::MouseButton::Middle, imgui::MouseButton::Extra1, imgui::MouseButton::Extra2] { io.add_mouse_button_event(b, false); }
                io.add_mouse_pos_event([-f32::MAX; 2]);
                io.clear_input_characters();
            }
            _ => {}
        }
    }
    input().held = held;
}

pub(super) fn bounds(position: [f32; 2], size: [f32; 2]) {
    input().bounds = [position[0], position[1], position[0] + size[0], position[1] + size[1]];
}

pub(super) fn finish(io: &imgui::Io, on: bool) {
    input().keyboard = on && io.want_capture_keyboard;
    crate::DEBUGGER_INPUT_CAPTURE.store(on && (io.want_capture_keyboard || io.want_capture_mouse), Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_text_and_short_clicks_keep_order_between_frames() {
        let mut s = Input::default();
        s.text(b'x' as u16);
        s.text(0xd83d);
        s.text(0xde42);
        s.push(Event::Button(imgui::MouseButton::Left, true));
        s.push(Event::Button(imgui::MouseButton::Left, false));
        assert_eq!(s.events.into_iter().collect::<Vec<_>>(), vec![Event::Text('x'), Event::Text(char::from_u32(0x1f642).unwrap()),
            Event::Button(imgui::MouseButton::Left, true), Event::Button(imgui::MouseButton::Left, false)]);
    }

    #[test]
    fn signed_mouse_coordinates_scale_and_overflow_releases_state() {
        let mut s = Input { scale: [2.0, 3.0], ..Default::default() };
        assert_eq!(s.position(((-4i16 as u16 as isize) << 16) | (-2i16 as u16 as isize)), [-4.0, -12.0]);
        for _ in 0..4097 { s.push(Event::Key(0x41, true)); }
        assert_eq!(s.events.front(), Some(&Event::Reset));
    }
}
