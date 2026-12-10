//! In-process thread stacks for the thread stacks HUD (`VICTORY_STACK_REPLAY=1`, F1 menu):
//! every few seconds the named threads of this process are paused one at a time, their
//! registers and stack bytes copied, and resumed; the copies are unwound and named afterwards
//! on this sampler's own thread and published as a live page (`victory_core::stack_replay`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use victory_core::stack_replay::{self, Evidence, Frame, Page, Phase, Role, RoleEvidence, Status, Thread};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_CONTROL_AMD64, CONTEXT_INTEGER_AMD64, GetThreadContext, IMAGEHLP_LINEW64, RtlLookupFunctionEntry,
    RtlVirtualUnwind, SYMBOL_INFOW, SYMOPT_DEFERRED_LOADS, SYMOPT_LOAD_LINES, SYMOPT_NO_PROMPTS, SYMOPT_UNDNAME,
    SymFromAddrW, SymGetLineFromAddrW64, SymInitializeW, SymRefreshModuleList, SymSetOptions, UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW,
};
use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThreadId, GetThreadDescription, OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
};

const PERIOD: Duration = Duration::from_secs(3);
/// Stack bytes copied above the stack pointer, and zeroed room past them for an unwind that reads beyond.
const COPY: usize = 256 * 1024;
const SLACK: usize = 64 * 1024;
const DEPTH: usize = 64;
const THREADS: usize = stack_replay::THREAD_LIMIT;

/// Starts the sampler once; it samples while the HUD is on and idles otherwise.
pub(super) fn start() {

    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }

    let spawned = std::thread::Builder::new().name("victory-stack-sampler".into()).spawn(|| {
        let mut sampler = Sampler::new();
        loop {
            if super::panel::stacks_on().load(Ordering::Relaxed) {
                let page = sampler.page(stack_replay::next_id());
                if stack_replay::publish(page.hitch_id, [page]).is_err() {
                    tracing::debug!("thread stacks: page not published (busy)");
                }
            }
            std::thread::sleep(PERIOD);
        }
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "thread stacks: no sampler thread");
    }
}

fn role(name: &str) -> Role {
    match name {
        "title-main" => Role::Main,
        "victory-submit" => Role::Render,
        "victory-input-poll" => Role::Input,
        "victory-relay" => Role::Relay,
        "victory-window" => Role::Window,
        n if n.starts_with("victory-list-") => Role::Worker,
        _ => Role::Unknown,
    }
}

fn priority(role: Role) -> u32 {
    match role {
        Role::Main => 0,
        Role::Render => 1,
        Role::Input => 2,
        Role::Worker => 3,
        Role::Relay => 4,
        Role::Window => 5,
        _ => 99,
    }
}

/// GetThreadContext and RtlVirtualUnwind need a 16-byte aligned CONTEXT; windows-sys declares it without.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Aligned(CONTEXT);

/// One thread's copy, taken while it was paused.
struct Copied {
    context: Aligned,
    /// Where the copy's first byte was in the thread's stack.
    from: u64,
    len: usize,
}

struct Sampler {
    buffer: Vec<u8>,
    symbols: bool,
    names: HashMap<u64, Frame>,
}

impl Sampler {
    fn new() -> Sampler {

        // SAFETY: plain DbgHelp setup for this process, used from this thread alone.
        let symbols = unsafe {
            SymSetOptions(SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS | SYMOPT_LOAD_LINES | SYMOPT_NO_PROMPTS);
            let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.as_os_str().to_owned()));
            let path: Option<Vec<u16>> = std::env::var_os("VICTORY_STACK_SYMBOLS").or(beside).map(|p| {
                use std::os::windows::ffi::OsStrExt;
                p.encode_wide().chain([0]).collect()
            });
            SymInitializeW(GetCurrentProcess(), path.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()), 1) != 0
        };
        if !symbols {
            tracing::warn!("thread stacks: no symbol handler; native frames show module offsets");
        }

        Sampler { buffer: vec![0; COPY + SLACK], symbols, names: HashMap::new() }
    }

    fn page(&mut self, id: u64) -> Page {

        let mut qpc = 0i64;
        // SAFETY: one local output.
        unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut qpc) };
        let mut frequency = 0i64;
        // SAFETY: one local output.
        unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut frequency) };
        if self.symbols {
            // SAFETY: this process, from the thread that initialized it.
            unsafe { SymRefreshModuleList(GetCurrentProcess()) };
        }

        let threads: Vec<Thread> = chosen().into_iter().map(|(tid, role)| self.thread(tid, role)).collect();
        Page::new(id, Phase::Live, (qpc > 0).then_some(qpc as u64), (frequency > 0).then_some(frequency as u64), threads)
    }

    fn thread(&mut self, tid: u32, role: Role) -> Thread {

        let evidence = if role == Role::Unknown { RoleEvidence::Unknown } else { RoleEvidence::CapturedName };
        let Some(copied) = copy(tid, &mut self.buffer) else {
            return Thread::new(tid, None, role, evidence, Evidence::Unavailable, Status::Missing, []);
        };

        let (pcs, complete) = unwind(&copied, &self.buffer);
        let frames: Vec<Frame> = pcs.iter().take(stack_replay::FRAME_LIMIT).map(|&pc| self.name(pc)).collect();
        let (evidence_kind, status) = if complete { (Evidence::SnapshotStack, Status::Complete) } else { (Evidence::UnwindPartial, Status::Partial) };
        Thread::new(tid, None, role, evidence, evidence_kind, status, frames)
    }

    fn name(&mut self, pc: u64) -> Frame {

        if let Some(frame) = self.names.get(&pc) {
            return frame.clone();
        }
        let frame = self.resolve(pc);
        if self.names.len() < 32768 {
            self.names.insert(pc, frame.clone());
        }
        frame
    }

    fn resolve(&self, pc: u64) -> Frame {

        let Some((module, base)) = module_of(pc) else { return Frame::unavailable() };
        let rva = pc - base;
        if module.to_ascii_lowercase().starts_with("victory-image-") {
            return Frame::game(&module, rva);
        }
        if !self.symbols {
            return Frame::native(&module, rva, None, 0);
        }

        const NAME: usize = 512;
        #[repr(C)]
        struct Info {
            info: SYMBOL_INFOW,
            name: [u16; NAME],
        }
        // SAFETY: plain data; zero is empty.
        let mut info: Info = unsafe { std::mem::zeroed() };
        info.info.SizeOfStruct = size_of::<SYMBOL_INFOW>() as u32;
        info.info.MaxNameLen = NAME as u32;
        let mut displacement = 0u64;
        // SAFETY: this process; a structure with room for MaxNameLen characters after it.
        let found = unsafe { SymFromAddrW(GetCurrentProcess(), pc, &mut displacement, &mut info.info) } != 0;
        if !found {
            return Frame::native(&module, rva, None, 0);
        }
        let len = (info.info.NameLen as usize).min(NAME);
        // SAFETY: the name DbgHelp wrote starts at `Name` and runs into `name`.
        let symbol = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(info.info.Name.as_ptr(), len) });

        // SAFETY: plain data; zero is empty.
        let mut line: IMAGEHLP_LINEW64 = unsafe { std::mem::zeroed() };
        line.SizeOfStruct = size_of::<IMAGEHLP_LINEW64>() as u32;
        let mut column = 0u32;
        // SAFETY: as above; the file name DbgHelp returns lives until its next call.
        let (file, number) = unsafe {
            if SymGetLineFromAddrW64(GetCurrentProcess(), pc, &mut column, &mut line) != 0 && !line.FileName.is_null() {
                let mut n = 0;
                while *line.FileName.add(n) != 0 && n < 1024 {
                    n += 1;
                }
                (Some(String::from_utf16_lossy(std::slice::from_raw_parts(line.FileName, n))), Some(line.LineNumber))
            } else {
                (None, None)
            }
        };

        Frame::native_with_source(&module, rva, Some(&symbol), displacement, file.as_deref(), number)
    }
}

/// The threads shown: those with a known role first, by role, then the others, up to the page's room.
fn chosen() -> Vec<(u32, Role)> {

    // SAFETY: plain queries of this process's threads; every handle opened is closed.
    let mut all: Vec<(u32, Role, String)> = unsafe {
        let own = GetCurrentThreadId();
        let pid = std::process::id();
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if list == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(list, &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == pid && entry.th32ThreadID != own {
                let name = description(entry.th32ThreadID);
                out.push((entry.th32ThreadID, role(&name), name));
            }
            more = Thread32Next(list, &mut entry) != 0;
        }
        CloseHandle(list);
        out
    };

    all.sort_by_key(|(tid, role, name)| (priority(*role), name.is_empty(), *tid));
    all.into_iter().take(THREADS).map(|(tid, role, _)| (tid, role)).collect()
}

fn description(tid: u32) -> String {

    // SAFETY: a handle of ours, closed; the text Windows allocated, freed.
    unsafe {
        let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, tid);
        if thread.is_null() {
            return String::new();
        }
        let mut text = std::ptr::null_mut();
        let mut name = String::new();
        if GetThreadDescription(thread, &mut text) >= 0 && !text.is_null() {
            let mut n = 0;
            while *text.add(n) != 0 && n < 120 {
                n += 1;
            }
            name = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
            LocalFree(text.cast());
        }
        CloseHandle(thread);
        name
    }
}

/// Pauses `tid`, copies its registers and the stack above its stack pointer into `buffer`, and
/// resumes it. Nothing between the pause and the resume allocates or takes a lock: the paused
/// thread may hold the heap's.
fn copy(tid: u32, buffer: &mut [u8]) -> Option<Copied> {

    // SAFETY: a thread handle of ours, closed on every path; the copy reads committed stack pages
    // of a paused thread of this process into our own buffer.
    unsafe {
        let thread: HANDLE = OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_LIMITED_INFORMATION, 0, tid);
        if thread.is_null() {
            return None;
        }
        let mut aligned = Aligned(std::mem::zeroed());
        let context = &mut aligned.0;
        context.ContextFlags = CONTEXT_CONTROL_AMD64 | CONTEXT_INTEGER_AMD64;
        let mut copied = None;
        if SuspendThread(thread) != u32::MAX {
            if GetThreadContext(thread, context) != 0 {
                let mut region: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
                let sp = context.Rsp;
                if VirtualQuery(sp as *const _, &mut region, size_of::<MEMORY_BASIC_INFORMATION>()) != 0 {
                    let top = region.BaseAddress as u64 + region.RegionSize as u64;
                    let len = (top.saturating_sub(sp) as usize).min(COPY);
                    std::ptr::copy_nonoverlapping(sp as *const u8, buffer.as_mut_ptr(), len);
                    copied = Some(Copied { context: aligned, from: sp, len });
                }
            }
            ResumeThread(thread);
        }
        CloseHandle(thread);
        copied
    }
}

/// The return addresses of a copied stack, newest first, and whether the walk reached its end.
fn unwind(copied: &Copied, buffer: &[u8]) -> (Vec<u64>, bool) {

    let base = buffer.as_ptr() as u64;
    let (from, to) = (copied.from, copied.from + copied.len as u64);
    let rebase = |v: u64| if (from..to).contains(&v) { v - from + base } else { v };
    let mut aligned = copied.context;
    let context = &mut aligned.0;
    context.Rsp = base;
    let mut pcs = Vec::with_capacity(DEPTH);

    for _ in 0..DEPTH {
        let pc = context.Rip;
        if pc == 0 {
            return (pcs, true);
        }
        pcs.push(pc);
        for register in [&mut context.Rbp, &mut context.Rbx, &mut context.Rsi, &mut context.Rdi, &mut context.R12, &mut context.R13, &mut context.R14, &mut context.R15] {
            *register = rebase(*register);
        }

        let mut image = 0u64;
        // SAFETY: a lookup by address; no history table.
        let entry = unsafe { RtlLookupFunctionEntry(pc, &mut image, std::ptr::null_mut()) };
        if entry.is_null() {
            // A leaf function: its return address is at the stack pointer.
            if context.Rsp + 8 > base + copied.len as u64 {
                break;
            }
            // SAFETY: within the copy, checked above.
            context.Rip = unsafe { std::ptr::read_unaligned(context.Rsp as *const u64) };
            context.Rsp += 8;
        } else {
            let mut handler = std::ptr::null_mut();
            let mut frame = 0u64;
            // SAFETY: unwind data of a loaded image; the stack it reads is the copy, with zeroed room past it.
            unsafe { RtlVirtualUnwind(UNW_FLAG_NHANDLER, image, pc, entry, context, &mut handler, &mut frame, std::ptr::null_mut()) };
        }
        if context.Rsp < base || context.Rsp >= base + copied.len as u64 {
            return (pcs, context.Rip == 0);
        }
    }

    (pcs, false)
}

/// The file name of the module `pc` is in, and its base.
fn module_of(pc: u64) -> Option<(String, u64)> {

    let mut module: HMODULE = std::ptr::null_mut();
    // SAFETY: a lookup by address without a reference taken; the name into a buffer of the given size.
    unsafe {
        if GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, pc as *const u16, &mut module) == 0 {
            return None;
        }
        let mut name = [0u16; 520];
        let len = GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) as usize;
        let path = String::from_utf16_lossy(&name[..len]);
        let file = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_owned();
        Some((file, module as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_follow_the_thread_names() {
        assert_eq!(role("title-main"), Role::Main);
        assert_eq!(role("victory-submit"), Role::Render);
        assert_eq!(role("victory-list-3"), Role::Worker);
        assert_eq!(role("something"), Role::Unknown);
        assert!(priority(Role::Main) < priority(Role::Window) && priority(Role::Window) < priority(Role::Unknown));
    }

    #[test]
    fn another_thread_of_this_process_is_walked_and_named() {

        let (ready, wait) = std::sync::mpsc::channel();
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            // SAFETY: plain query.
            ready.send(unsafe { GetCurrentThreadId() }).unwrap();
            let _ = stopped.recv();
        });
        let tid = wait.recv().unwrap();
        std::thread::sleep(Duration::from_millis(50));

        let mut sampler = Sampler::new();
        let thread = sampler.thread(tid, Role::Unknown);
        stop.send(()).unwrap();
        worker.join().unwrap();

        assert_ne!(thread.status, Status::Missing);
        assert!(thread.frames().len() >= 3, "{:?}", thread.frames().iter().map(Frame::label).collect::<Vec<_>>());
        let labels: Vec<&str> = thread.frames().iter().map(Frame::label).collect();
        assert!(labels.iter().any(|l| l.contains(" in ")), "no named frame: {labels:?}");
    }
}
