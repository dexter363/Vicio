//! D3D12.X on host D3D12.
//!
//! D3D12.X records commands from code inlined into the title, which writes
//! packets into the command list while its put pointer is below a limit and
//! calls the list's method otherwise. Our lists keep the limits at zero, so
//! every command arrives here as a call, to be run on host D3D12. The
//! title's GPU addresses are CPU addresses (console memory is unified).
//!
//! [`device`] is the device object titles create, [`dxgi`] its adapter side,
//! [`resource`] heaps and resources, [`fence`] fences, [`queue`] command
//! queues, [`list`] command allocators and lists, [`descriptor`]
//! descriptor heaps, [`root`] root signatures, [`query`] query heaps,
//! [`signature`] command signatures, [`pipeline`] pipeline states,
//! [`frame`] frame pacing, [`object`] what all console graphics objects
//! share, [`console`] which console model the title sees. Planned:
//! `present` (swap chain).

#[cfg(windows)]
mod ambient;
#[cfg(all(windows, feature = "diagnostics", not(victory_hot)))]
mod capture;
#[cfg(all(windows, feature = "diagnostics", victory_hot))]
pub mod capture;
#[cfg(windows)]
mod compose;
pub mod console;
pub mod backing;
#[cfg(all(windows, feature = "diagnostics", not(victory_hot)))]
mod copystat;
#[cfg(all(windows, feature = "diagnostics", victory_hot))]
pub mod copystat;
#[cfg(all(windows, feature = "diagnostics"))]
mod faultbook;
#[cfg(windows)]
mod cores;
pub mod descriptor;
pub mod device;
#[cfg(windows)]
mod draw;
pub mod dxgi;
#[cfg(windows)]
mod external;
pub mod fence;
pub mod frame;
pub mod intercept;
#[cfg(all(windows, feature = "diagnostics"))]
mod book;
#[cfg(all(windows, not(victory_hot)))]
mod heap_marks;
#[cfg(all(windows, victory_hot))]
pub mod heap_marks;
#[cfg(all(windows, not(victory_hot)))]
mod host;
#[cfg(all(windows, victory_hot))]
pub mod host;
#[doc(hidden)]
pub mod hot;
/// The Windows API crate, for hot modules, which name everything through this crate.
#[cfg(windows)]
#[doc(hidden)]
pub use ::windows as win;
/// The debugger takes title input only while its interactive controls have focus.
#[cfg(feature = "debugger")]
pub static DEBUGGER_INPUT_CAPTURE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Release the title's cursor clipping/warping while the debugger is visible.
#[cfg(feature = "debugger")]
pub static DEBUGGER_CURSOR_RELEASE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Route host window messages before the title's procedure. No ImGui context
/// is accessed on the window thread. Plain builds inline this to no handling.
#[inline]
pub fn debugger_window_message(hwnd: usize, message: u32, wparam: usize, lparam: isize) -> Option<isize> {
    #[cfg(all(windows, feature = "debugger"))]
    { host::debugger::window_message(hwnd, message, wparam, lparam) }
    #[cfg(not(all(windows, feature = "debugger")))]
    { let _ = (hwnd, message, wparam, lparam); None }
}

/// Whether a host UI currently consumes keyboard and mouse input.
pub fn ui_input_captured() -> bool {
    let settings = SETTINGS_MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(feature = "debugger")]
    { settings || DEBUGGER_INPUT_CAPTURE.load(std::sync::atomic::Ordering::Relaxed) }
    #[cfg(not(feature = "debugger"))]
    { settings }
}

/// The F1 settings menu is shown: the title receives no keyboard input.
pub static SETTINGS_MENU_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(windows)]
mod indirect;
#[cfg(windows)]
mod inplace;
#[cfg(windows)]
mod port;
#[cfg(windows)]
mod land;
pub mod physical_planner_abi;
pub mod list;
pub mod object;
pub mod pipeline;
#[cfg(windows)]
mod picked;
#[cfg(feature = "debugger")]
mod prof;
#[cfg(all(windows, not(victory_hot)))]
mod pool;
#[cfg(all(windows, victory_hot))]
pub mod pool;
#[cfg(all(windows, feature = "diagnostics"))]
mod popwatch;
#[cfg(windows)]
mod primitive;
pub mod query;
pub mod queue;
pub mod regions;
pub mod tablefill;
#[cfg(windows)]
mod finals;
#[cfg(windows)]
pub mod heapfeed;
#[cfg(windows)]
pub mod streamed;
#[cfg(all(windows, feature = "diagnostics"))]
pub mod replay;
#[cfg(windows)]
mod residency;
pub mod resource;
pub mod root;
#[cfg(windows)]
mod safecopy;
#[cfg(windows)]
mod sampler;
#[cfg(windows)]
pub mod shader_cache;
#[cfg(windows)]
mod memory;
#[cfg(all(windows, not(victory_hot)))]
mod shadow;
#[cfg(all(windows, victory_hot))]
pub mod shadow;
#[cfg(windows)]
pub use shadow::set_title_image;
#[cfg(windows)]
mod tiles;
pub mod signature;
#[cfg(windows)]
pub mod streamline;
mod switch;
#[cfg(windows)]
pub(crate) mod live;
#[cfg(all(windows, feature = "diagnostics"))]
mod ab;
#[cfg(windows)]
mod tdr;
#[cfg(windows)]
pub mod settle;
#[cfg(all(windows, not(victory_hot)))]
mod texture;
#[cfg(all(windows, victory_hot))]
pub mod texture;
pub mod timeline;
#[cfg(windows)]
pub mod titlewrite;
#[cfg(windows)]
mod upload;
#[cfg(all(windows, not(victory_hot)))]
mod watch;
#[cfg(all(windows, victory_hot))]
pub mod watch;
#[cfg(windows)]
mod texback;

#[cfg(windows)]
pub use host::on_failure;
/// Installed by the title window layer to apply a live F1 capture change.
#[cfg(windows)]
pub static MOUSE_CAPTURE_CHANGED: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();
/// Installed by the title window layer to apply a live F1 fullscreen change.
#[cfg(windows)]
pub static FULLSCREEN_CHANGED: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();
/// Reserves the address space for memory shaders read by address; call it
/// first thing, before the process's other allocations can fill [4 GiB, 2^37).
#[cfg(windows)]
pub use upload::reserve_space as reserve_upload_space;

/// Whether `switch` is on now, if it is one of those `VICTORY_AB` turns on and
/// off while the title runs (`ab`).
#[cfg(all(windows, feature = "diagnostics"))]
pub fn switched(switch: &str) -> Option<bool> {
    ab::pick(switch)
}

/// What the frame is at (`copystat::phase`), for the sampling profiler.
#[cfg(all(windows, feature = "diagnostics"))]
pub fn frame_phase() -> u32 {
    copystat::phase()
}

/// Frames the title has begun (its frame waits that ended), for logs.
pub fn frames_begun() -> u64 {
    frame::current()
}
#[cfg(windows)]
pub use inplace::{title_memory_freeing, title_memory_section, title_memory_section_gone, title_memory_view};
#[cfg(windows)]
pub use shadow::title_memory_write_combined;
#[cfg(windows)]
pub use watch::{
    SoftViews, kernel_writing, soft_view_guards, title_memory_allocated, title_memory_freed, title_memory_made_real,
    title_memory_notes_gathered, title_memory_reading, title_memory_remapped, title_memory_remapping, title_memory_splitting, title_memory_unmapping,
    title_memory_written, use_lazy_views, use_soft_views, writing as kernel_will_write,
};
