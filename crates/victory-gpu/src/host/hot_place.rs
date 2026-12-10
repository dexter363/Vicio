//! Hot module: what the CPU does at submission for one of the
//! title's buffer copies that the card does at its place in the list ([`Placed`]). Compiled into
//! victory-gpu, and in the hot build also into victory_hot.dll; it reaches the rest of the crate through
//! `gpu` alone and defines no statics.

#[cfg(not(victory_hot_image))]
use crate as gpu;
#[cfg(victory_hot_image)]
use victory_runtime::victory_gpu as gpu;

use gpu::host::place::{Placed, landed};
use gpu::host::copy_mapped;

gpu::reloadable! {
    /// The list's upload memory, if it copies from there, takes the source's bytes and, if `free` (no
    /// flight in the air may write source or destination), title memory at the destination does. Gives
    /// the bytes if it took them.
    pub fn prepare(p: &Placed, free: bool) -> Option<Vec<u8>> {

        // (What is not there reads as zeros, as any copy's source.)
        if !free {
            if let Some(to) = p.from {
                copy_mapped(to as *mut u8, p.src as *const u8, p.len, false);
            }
            return None;
        }
        let mut bytes = vec![0u8; p.len];
        copy_mapped(bytes.as_mut_ptr(), p.src as *const u8, p.len, false);
        if let Some(to) = p.from {
            // SAFETY: the list's own upload memory of that many bytes.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), to as *mut u8, p.len) };
        }
        copy_mapped(p.dst as *mut u8, bytes.as_ptr(), p.len, true);
        gpu::watch::wrote(p.dst, p.len);

        landed(p.dst, &bytes).then_some(bytes)
    }
}
