//! Hot module: the copies of a
//! texture's staging buffer into the host texture. Compiled into victory-gpu,
//! and in the hot build also into victory_hot.dll; it reaches the rest of the
//! crate through `gpu` alone and defines no statics.

#[cfg(not(victory_hot_image))]
use crate as gpu;
#[cfg(victory_hot_image)]
use victory_runtime::victory_gpu as gpu;

use gpu::host::HostList;
use gpu::object::This;
use gpu::texture::Staging;
use gpu::win::Win32::Graphics::Direct3D12::*;

gpu::reloadable! {
    /// Records the copies of `staging` into the subresources of `texture`, from
    /// `source` at `base`, after an aliasing barrier for a texture cut from a
    /// block and the change to the copy state.
    pub fn record_upload(
        list: &HostList,
        resource: This,
        texture: &ID3D12Resource,
        staging: &Staging,
        source: &ID3D12Resource,
        base: u64,
    ) {

        use std::sync::atomic::Ordering::Relaxed;
        const COPY_DEST: u32 = 0x400;
        // A texture cut from a block may lie where another did: what the card
        // holds of that one is done with before the first upload into this one.
        if gpu::pool::on() && !staging.uploaded.load(Relaxed) {
            let aliasing = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Aliasing: std::mem::ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                        pResourceBefore: std::mem::ManuallyDrop::new(None),
                        // SAFETY: a borrowed pointer the barrier never releases.
                        pResourceAfter: unsafe { std::mem::transmute_copy(texture) },
                    }),
                },
            };
            // SAFETY: an open list and a live texture.
            unsafe { list.list.ResourceBarrier(&[aliasing]) };
        }
        gpu::list::ensure_state(list, resource, COPY_DEST);
        // The staging/plane upload buffer lives until the list is reset.
        for (i, footprint) in staging.footprints.iter().enumerate() {
            #[cfg(feature = "diagnostics")]
            {
                let f = footprint.Footprint;
                // SAFETY: live resources.
                let (gpu, d) = unsafe { (source.GetGPUVirtualAddress(), texture.GetDesc()) };
                let len = u64::from(f.RowPitch) * u64::from(staging.rows[i]) * u64::from(f.Depth);
                list.note_read(
                    || {
                        format!(
                            "texture upload {resource:?} ({}x{}x{} f{} mips {}) sub {i} of {} from staging {gpu:#x}+{:#x}: offset {:#x} {}x{}x{} pitch {}",
                            d.Width,
                            d.Height,
                            d.DepthOrArraySize,
                            d.Format.0,
                            d.MipLevels,
                            staging.footprints.len(),
                            staging.size,
                            base + footprint.Offset,
                            f.Width,
                            f.Height,
                            f.Depth,
                            f.RowPitch
                        )
                    },
                    (gpu + base + footprint.Offset, len),
                );
            }
            let to = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: a borrowed pointer the location never releases.
                pResource: unsafe { std::mem::transmute_copy(texture) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: staging.first - staging.level0 + i as u32,
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: as above.
                pResource: unsafe { std::mem::transmute_copy(source) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: base + footprint.Offset,
                        ..*footprint
                    },
                },
            };
            // SAFETY: an open list; both locations name live resources.
            unsafe { list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        }
    }
}
