//! Hot module: whether the host takes a
//! buffer view the title made. Compiled into victory-gpu, and in the hot build
//! also into victory_hot.dll; it reaches the rest of the crate through `gpu`
//! alone and defines no statics.

#[cfg(not(victory_hot_image))]
use crate as gpu;
#[cfg(victory_hot_image)]
use victory_runtime::victory_gpu as gpu;

use gpu::resource::{element, family};
use gpu::win::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_UNKNOWN};

gpu::reloadable! {
    /// Whether the host accepts a buffer view with these fields of a buffer of
    /// `width` bytes. It removes the device for one it does not (view creation
    /// returns nothing), and the console is laxer: the title's heap holds
    /// views past their memory's end, of no elements, of typeless formats
    /// without the raw flag, with strides the host has no structured buffers
    /// for. Every buffer view of the heap is made for shaders that pick them
    /// by index, so one such view ends the run.
    pub fn buffer_view_ok(format: DXGI_FORMAT, first: u64, count: u32, stride: u32, raw: bool, width: u64) -> bool {

        let f = format.0 as u32;
        let element = if raw {
            // raw: R32 typeless, counted in dwords, starting on 16 bytes
            if format != DXGI_FORMAT_R32_TYPELESS || stride != 0 || !first.is_multiple_of(4) {
                return false;
            }
            4
        } else if stride > 0 {
            // structured: no format, a stride the host takes
            if format != DXGI_FORMAT_UNKNOWN || stride > 2048 || !stride.is_multiple_of(4) {
                return false;
            }
            u64::from(stride)
        } else {
            // typed: a format with a size that is not typeless
            let typeless = family(f) == f && family(f + 1) == f;
            match element(f) {
                Some((bytes, 1)) if f != 0 && !typeless && bytes > 0 => bytes,
                _ => return false,
            }
        };

        count > 0
            && first
                .checked_add(u64::from(count))
                .and_then(|end| end.checked_mul(element))
                .is_some_and(|end| end <= width)
    }
}