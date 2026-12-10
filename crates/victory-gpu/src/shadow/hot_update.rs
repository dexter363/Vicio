//! Hot module: the refresh of a title
//! buffer's host copy at a submission. Compiled into victory-gpu, and in the
//! hot build also into victory_hot.dll; it reaches the rest of the crate
//! through `gpu` alone and defines no statics.

#[cfg(not(victory_hot_image))]
use crate as gpu;
#[cfg(victory_hot_image)]
use victory_runtime::victory_gpu as gpu;

use gpu::shadow::Shadow;

gpu::reloadable! {
    /// Copies what changed of `[address, address + len)` of `shadow` since it
    /// was last copied (all of it if the memory is not write-watched), around
    /// the ranges shaders are still writing. Returns the bytes copied.
    pub fn update(shadow: &Shadow, address: usize, len: usize) -> usize {

        // In place: the card reads title memory itself.
        if shadow.place.is_some() || shadow.gpu_owned() {
            return 0;
        }
        shadow.prepare_backing();
        let (start, end) = (shadow.start as usize, (shadow.start + shadow.len) as usize);
        let (from, to) = (address.max(start), (address + len).min(end));
        if from >= to {
            return 0;
        }

        let mut busy: Vec<(usize, usize)> = shadow
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .copied()
            .filter(|&(a, e)| a < to && e > from)
            .collect();
        if busy.is_empty() {
            return shadow.update_free(from, to);
        }

        // Around ranges shaders are writing: the gaps, each as above (in the
        // world most submissions have such ranges; copying the gaps whole
        // costs about 1 s a frame).
        busy.sort_unstable();
        let (mut at, mut bytes) = (from, 0);
        for (a, e) in busy {
            if a > at {
                bytes += shadow.update_free(at, a);
            }
            at = at.max(e);
        }
        if at < to {
            bytes += shadow.update_free(at, to);
        }

        bytes
    }
}