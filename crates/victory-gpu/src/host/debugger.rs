//! The in-game debugger panel (`debugger` feature): a Dear ImGui window drawn
//! on the swap chain's buffer after the stats panel and the F1 menu, shown and
//! hidden with the ` key (or `VICTORY_DEBUGGER=1` at start) while our window
//! has the focus. Collection and GPU work stop while hidden.

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

mod input;
pub(crate) use input::message as window_message;
static VISIBILITY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

use super::{Host, HostList, transition};

const SOURCE: &str = r#"
#define RS "RootFlags(ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT), RootConstants(num32BitConstants=4, b0, visibility=SHADER_VISIBILITY_VERTEX), DescriptorTable(SRV(t0), visibility=SHADER_VISIBILITY_PIXEL), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, visibility=SHADER_VISIBILITY_PIXEL)"
cbuffer Screen : register(b0) { float2 scale; float2 offset; };
Texture2D<float4> font : register(t0);
SamplerState smooth_ : register(s0);
struct I { float2 at : POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; };
struct V { float4 at : SV_Position; float4 col : COLOR0; float2 uv : TEXCOORD0; };
[RootSignature(RS)]
V vs(I i) {
    V v;
    v.at = float4(i.at * scale + offset, 0, 1);
    v.col = i.col;
    v.uv = i.uv;
    return v;
}
[RootSignature(RS)]
float4 ps(V v) : SV_Target {
    return v.col * font.Sample(smooth_, v.uv);
}
"#;

/// Frames of history in the graphs.
const HISTORY: usize = 240;

fn asked() -> bool {

    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_DEBUGGER"))
}

/// Whether the panel is shown now.
pub(crate) fn shown() -> &'static AtomicBool {

    static SHOWN: OnceLock<AtomicBool> = OnceLock::new();
    SHOWN.get_or_init(|| AtomicBool::new(asked()))
}

fn compile(entry: PCSTR, target: PCSTR) -> windows::core::Result<ID3DBlob> {

    let mut code: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; the out pointer is ours.
    unsafe {
        D3DCompile(SOURCE.as_ptr().cast(), SOURCE.len(), s!("debugger"), None, None, entry, target, 0, 0, &mut code, None)?;
    }
    code.ok_or_else(windows::core::Error::empty)
}

fn upload_buffer(host: &Host, size: u64) -> windows::core::Result<ID3D12Resource> {

    let mut resource = None;
    // SAFETY: plain object creation.
    unsafe {
        host.device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size.max(256),
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            &mut resource,
        )?;
    }
    resource.ok_or_else(windows::core::Error::empty)
}

/// What draws the panel on the card.
struct Gpu {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    format: DXGI_FORMAT,
    font: ID3D12Resource,
    /// The font's pixels until the first list that draws has copied them.
    font_upload: Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
    views: ID3D12DescriptorHeap,
}

impl Gpu {
    fn new(host: &Host, format: DXGI_FORMAT, atlas: &imgui::FontAtlasTexture<'_>) -> windows::core::Result<Self> {

        let (vs, ps) = (compile(s!("vs"), s!("vs_5_1"))?, compile(s!("ps"), s!("ps_5_1"))?);
        let device = &host.device;

        // SAFETY: the blobs' own bytes, alive through the calls; plain object creation.
        unsafe {
            let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize());
            let code = |b: &ID3DBlob| D3D12_SHADER_BYTECODE { pShaderBytecode: b.GetBufferPointer(), BytecodeLength: b.GetBufferSize() };
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes(&vs))?;
            let layout = [
                D3D12_INPUT_ELEMENT_DESC { SemanticName: s!("POSITION"), Format: DXGI_FORMAT_R32G32_FLOAT, AlignedByteOffset: 0, ..Default::default() },
                D3D12_INPUT_ELEMENT_DESC { SemanticName: s!("TEXCOORD"), Format: DXGI_FORMAT_R32G32_FLOAT, AlignedByteOffset: 8, ..Default::default() },
                D3D12_INPUT_ELEMENT_DESC { SemanticName: s!("COLOR"), Format: DXGI_FORMAT_R8G8B8A8_UNORM, AlignedByteOffset: 16, ..Default::default() },
            ];
            let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: code(&vs),
                PS: code(&ps),
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                InputLayout: D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: layout.as_ptr(), NumElements: layout.len() as u32 },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            desc.RTVFormats[0] = format;
            desc.BlendState.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D12_BLEND_SRC_ALPHA,
                DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D12_BLEND_OP_ADD,
                SrcBlendAlpha: D3D12_BLEND_ONE,
                DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D12_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
                ..Default::default()
            };
            let pso: ID3D12PipelineState = device.CreateGraphicsPipelineState(&desc)?;

            let font_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(atlas.width),
                Height: atlas.height,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let mut font = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &font_desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut font,
            )?;
            let font: ID3D12Resource = font.ok_or_else(windows::core::Error::empty)?;

            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0u64;
            device.GetCopyableFootprints(&font_desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
            let upload = upload_buffer(host, total)?;
            let mut mapped = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut mapped))?;
            let row = atlas.width as usize * 4;
            for y in 0..atlas.height as usize {
                std::ptr::copy_nonoverlapping(
                    atlas.data.as_ptr().add(y * row),
                    mapped.cast::<u8>().add(footprint.Offset as usize + y * footprint.Footprint.RowPitch as usize),
                    row,
                );
            }
            upload.Unmap(0, None);

            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 1,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            device.CreateShaderResourceView(&font, None, views.GetCPUDescriptorHandleForHeapStart());

            Ok(Gpu { root, pso, format, font, font_upload: Some((upload, footprint)), views })
        }
    }

    /// Records `draw` onto `back`, which is in the copy-destination state and
    /// is left in it.
    fn record(&mut self, host: &Host, list: &HostList, back: &ID3D12Resource, draw: &imgui::DrawData) -> windows::core::Result<()> {

        let (vertices, indices) = (draw.total_vtx_count as usize, draw.total_idx_count as usize);
        if vertices == 0 || indices == 0 {
            return Ok(());
        }
        let vertex_bytes = vertices * size_of::<imgui::DrawVert>();
        let index_bytes = indices * size_of::<imgui::DrawIdx>();
        let index_at = vertex_bytes.next_multiple_of(4);
        let buffer = upload_buffer(host, (index_at + index_bytes) as u64)?;
        list.keep(&buffer);

        // SAFETY: a mapped upload buffer large enough for every list's vertices and indices.
        unsafe {
            let mut mapped = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut mapped))?;
            let (mut v, mut i) = (mapped.cast::<u8>(), mapped.cast::<u8>().add(index_at));
            for draw_list in draw.draw_lists() {
                let (vtx, idx) = (draw_list.vtx_buffer(), draw_list.idx_buffer());
                std::ptr::copy_nonoverlapping(vtx.as_ptr().cast::<u8>(), v, size_of_val(vtx));
                std::ptr::copy_nonoverlapping(idx.as_ptr().cast::<u8>(), i, size_of_val(idx));
                v = v.add(size_of_val(vtx));
                i = i.add(size_of_val(idx));
            }
            buffer.Unmap(0, None);
        }

        list.keep(&self.root);
        list.keep(&self.pso);
        list.keep(&self.font);
        list.keep(&self.views);
        let cmd = &list.list;
        // SAFETY: an open list; live resources kept by the list until it has run.
        unsafe {
            if let Some((upload, footprint)) = self.font_upload.take() {
                list.keep(&upload);
                list.keep(&self.font);
                cmd.CopyTextureRegion(
                    &D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(&self.font),
                        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                    },
                    0,
                    0,
                    0,
                    &D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(&upload),
                        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
                    },
                    None,
                );
                cmd.ResourceBarrier(&[transition(&self.font, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)]);
            }
            cmd.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_RENDER_TARGET)]);

            let rtv = host.rtv(Some(back), None);
            cmd.OMSetRenderTargets(1, Some(&rtv), false, None);
            cmd.SetDescriptorHeaps(&[Some(self.views.clone())]);
            cmd.SetGraphicsRootSignature(&self.root);
            cmd.SetPipelineState(&self.pso);
            let [x, y] = draw.display_pos;
            let [w, h] = draw.display_size;
            let screen = [2.0 / w, -2.0 / h, -1.0 - x * 2.0 / w, 1.0 + y * 2.0 / h];
            cmd.SetGraphicsRoot32BitConstants(0, 4, screen.as_ptr().cast(), 0);
            cmd.SetGraphicsRootDescriptorTable(1, self.views.GetGPUDescriptorHandleForHeapStart());
            cmd.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            let address = buffer.GetGPUVirtualAddress();
            cmd.IASetVertexBuffers(
                0,
                Some(&[D3D12_VERTEX_BUFFER_VIEW {
                    BufferLocation: address,
                    SizeInBytes: vertex_bytes as u32,
                    StrideInBytes: size_of::<imgui::DrawVert>() as u32,
                }]),
            );
            cmd.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW {
                BufferLocation: address + index_at as u64,
                SizeInBytes: index_bytes as u32,
                Format: if size_of::<imgui::DrawIdx>() == 2 { DXGI_FORMAT_R16_UINT } else { DXGI_FORMAT_R32_UINT },
            }));
            cmd.RSSetViewports(&[D3D12_VIEWPORT { Width: w, Height: h, MaxDepth: 1.0, ..Default::default() }]);

            let (mut vertex_base, mut index_base) = (0usize, 0usize);
            for draw_list in draw.draw_lists() {
                for command in draw_list.commands() {
                    if let imgui::DrawCmd::Elements { count, cmd_params } = command {
                        let [l, t, r, b] = cmd_params.clip_rect;
                        let clip = windows::Win32::Foundation::RECT {
                            left: (l - x).max(0.0) as i32,
                            top: (t - y).max(0.0) as i32,
                            right: (r - x).min(w) as i32,
                            bottom: (b - y).min(h) as i32,
                        };
                        if clip.right <= clip.left || clip.bottom <= clip.top {
                            continue;
                        }
                        cmd.RSSetScissorRects(&[clip]);
                        cmd.DrawIndexedInstanced(
                            count as u32,
                            1,
                            (index_base + cmd_params.idx_offset) as u32,
                            (vertex_base + cmd_params.vtx_offset) as i32,
                            0,
                        );
                    }
                }
                vertex_base += draw_list.vtx_buffer().len();
                index_base += draw_list.idx_buffer().len();
            }

            cmd.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]);
        }
        Ok(())
    }
}

/// The presenter's lock serializes the ImGui context, including its creation.
pub(super) struct Debugger {
    imgui: Option<imgui::Context>,
    gpu: Option<Gpu>,
    failed: bool,
    last: Option<Instant>,
    logged: Instant,
    frame_ms: VecDeque<f32>,
    stages: Vec<(&'static str, VecDeque<f32>)>,
    label: String,
    visibility: u64,
    stages_enabled: bool,
    log: bool,
    hot: HotView,
}

/// The Buffers tab's rates per row, recomputed once a second from [`crate::prof::copied`] and
/// [`crate::prof::hot`]: CPU copy MB a frame, copy GB/s, and card upload MB/s.
#[derive(Default)]
struct HotView {
    at: Option<(Instant, u64)>,
    copied: std::collections::BTreeMap<(u64, u8), (u64, u64)>,
    uploaded: std::collections::BTreeMap<(u64, u8), u64>,
    rows: Vec<((u64, u8), f32, f32, crate::prof::Copied)>,
    upload_rate: std::collections::BTreeMap<(u64, u8), f32>,
    frame_mb: f32,
    steps_before: std::collections::BTreeMap<(bool, u8, u8), crate::prof::Steps>,
    destinations_before: std::collections::BTreeMap<u64, (u64, u64)>,
    /// Per frame over the last second: (fill, from, to), MB, steps, steps by size.
    steps: Vec<((bool, u8, u8), f32, f32, [f32; 5])>,
    /// Copy destinations per frame over the last second: buffer start, MB, steps.
    destinations: Vec<(u64, f32, f32)>,
    logged: Option<Instant>,
    /// The title frame of the last steps line.
    step_frame: u64,
}

impl HotView {
    fn tick(&mut self, now: Instant) {

        if self.at.is_some_and(|(at, _)| now.duration_since(at).as_secs_f32() < 1.0) {
            return;
        }
        let frame = crate::frame::current();
        let (secs, frames) = self.at.map_or((0.0, 0), |(at, f)| (now.duration_since(at).as_secs_f32(), frame.saturating_sub(f)));
        let copied = crate::prof::copied();
        self.rows = copied.iter().map(|(key, c)| {
            let (bytes, ns) = self.copied.get(key).copied().unwrap_or((0, 0));
            let (db, dn) = (c.bytes.saturating_sub(bytes), c.ns.saturating_sub(ns));
            let per_frame = if frames > 0 { db as f32 / 1e6 / frames as f32 } else { 0.0 };
            let gbs = if dn > 0 { db as f32 / dn as f32 } else { 0.0 };
            (*key, per_frame, gbs, *c)
        }).collect();
        self.rows.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.3.bytes.cmp(&a.3.bytes)));
        self.frame_mb = self.rows.iter().map(|r| r.1).sum();
        self.copied = copied.iter().map(|(key, c)| (*key, (c.bytes, c.ns))).collect();
        let hot = crate::prof::hot();
        self.upload_rate = hot.iter().map(|(key, h)| {
            let sent = h.bytes.saturating_sub(self.uploaded.get(key).copied().unwrap_or(0));
            (*key, if secs > 0.0 { sent as f32 / 1e6 / secs } else { 0.0 })
        }).collect();
        self.uploaded = hot.iter().map(|(key, h)| (*key, h.bytes)).collect();
        let per = |n: u64| if frames > 0 { n as f32 / frames as f32 } else { 0.0 };
        let (steps, destinations) = crate::prof::steps();
        self.steps = steps.iter().map(|(key, st)| {
            let was = self.steps_before.get(key).copied().unwrap_or_default();
            let sizes = std::array::from_fn(|i| per(st.sizes[i].saturating_sub(was.sizes[i])));
            (*key, per(st.bytes.saturating_sub(was.bytes)) / 1e6, per(st.n.saturating_sub(was.n)), sizes)
        }).collect();
        self.steps.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.destinations = destinations.iter().map(|(start, (bytes, n))| {
            let (b0, n0) = self.destinations_before.get(start).copied().unwrap_or((0, 0));
            (*start, per(bytes.saturating_sub(b0)) / 1e6, per(n.saturating_sub(n0)))
        }).collect();
        self.destinations.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.steps_before = steps.into_iter().collect();
        self.destinations_before = destinations.into_iter().collect();
        self.at = Some((now, frame));
        if self.logged.is_none_or(|at| now.duration_since(at).as_secs_f32() >= 5.0) && !self.steps.is_empty() {
            self.logged = Some(now);
            let rows: Vec<String> = self.steps.iter().take(10).map(|((fill, from, to), mb, n, sizes)| {
                format!("{} {}->{} {mb:.2}MB {n:.0} steps sizes {:?}", if *fill { "fill" } else { "copy" },
                    crate::prof::PLACES[*from as usize], crate::prof::PLACES[*to as usize], sizes.map(|v| v.round() as u32))
            }).collect();
            let top: Vec<String> = self.destinations.iter().take(8).map(|(start, mb, n)| format!("{start:#x} {mb:.2}MB {n:.0}")).collect();
            tracing::info!(target: "debugger", frame, steps = ?rows, destinations = ?top, "title copies and fills per frame, by where their ends live");
            let refreshed: Vec<String> = self.rows.iter().take(12).map(|((start, part), mb, gbs, c)| {
                format!("{} {start:#x} {:.1}MB {mb:.2}MB/fr {gbs:.1}GB/s {} {}", crate::prof::PARTS[*part as usize], c.size as f64 / 1e6,
                    ["shared", "card+cpu", "mapped"][c.kind.min(2) as usize], if c.open { "openable" } else { "view" })
            }).collect();
            tracing::info!(target: "debugger", frame, total_mb = self.frame_mb, buffers = ?refreshed, "refreshes from title memory per frame, by buffer");
            let frames = frame.saturating_sub(std::mem::replace(&mut self.step_frame, frame)).max(1) as f64;
            let kinds: Vec<String> = (0..9).map(|k| {
                let ns = crate::prof::STEP_NS[k].swap(0, Ordering::Relaxed);
                let n = crate::prof::STEP_N[k].swap(0, Ordering::Relaxed);
                format!("{} {:.2}ms {:.0}", crate::prof::STEP_KINDS[k], ns as f64 / 1e6 / frames, n as f64 / frames)
            }).collect();
            tracing::info!(target: "debugger", frame, steps = ?kinds, "submission steps per frame by kind: ms, steps (each from its start to the next's)");
        }
    }

    fn clear(&mut self) {
        crate::prof::hot_clear();
        crate::prof::copied_clear();
        crate::prof::steps_clear();
        *self = Self::default();
    }
}

// SAFETY: the presenter's mutex serializes every use of this context; no
// second ImGui context is used in this process. D3D12 objects are free-threaded.
unsafe impl Send for Debugger {}

impl Debugger {
    pub(super) fn new() -> Self {
        Self {
            imgui: None, gpu: None, failed: false, last: None, logged: Instant::now(),
            frame_ms: VecDeque::new(), stages: Vec::new(),
            label: std::env::var("VICTORY_RUN_LABEL").unwrap_or_else(|_| "unlabelled".into()),
            visibility: 0, stages_enabled: crate::switch::on("VICTORY_DEBUGGER_STAGES"), log: crate::switch::on("VICTORY_DEBUGGER_LOG"),
            hot: HotView::default(),
        }
    }

    fn reset(&mut self) {
        self.last = None;
        self.frame_ms.clear();
        self.stages.clear();
        crate::prof::stages_on(false);
    }

    pub(super) fn draw(&mut self, host: &Host, list: &HostList, back: &ID3D12Resource,
        (width, height): (u32, u32), format: DXGI_FORMAT, hwnd: windows::Win32::Foundation::HWND) {
        input::bind(hwnd.0 as usize, [width as f32, height as f32]);
        self.hot.tick(Instant::now());
        let visibility = VISIBILITY.load(Ordering::Relaxed);
        if self.visibility != visibility { self.visibility = visibility; self.reset(); }
        let show = shown().load(Ordering::Relaxed) && !self.failed
            && !crate::SETTINGS_MENU_OPEN.load(Ordering::Relaxed);
        // SAFETY: plain foreground-window query.
        let focused = unsafe { GetForegroundWindow() } == hwnd.0;
        crate::prof::stages_on(show && self.stages_enabled);
        if !show { self.last = None; input::release(); return; }
        let now = Instant::now();
        let since = self.last.replace(now).map(|last| (now - last).as_secs_f32() * 1000.0);
        let sample = if self.stages_enabled { crate::prof::stages_take() } else { Vec::new() };
        if let Some(ms) = since {
            let before = self.frame_ms.len();
            push(&mut self.frame_ms, ms);
            // Every stage has one bin per frame, including zero work. A newly
            // observed stage is backfilled over the existing rolling window.
            for (_, history) in &mut self.stages { push(history, 0.0); }
            for (name, ms) in sample {
                if let Some((_, history)) = self.stages.iter_mut().find(|(n, _)| *n == name) {
                    *history.back_mut().unwrap() += ms;
                } else {
                    let mut history = VecDeque::from(vec![0.0; before]);
                    push(&mut history, ms);
                    self.stages.push((name, history));
                }
            }
        }
        let imgui = self.imgui.get_or_insert_with(|| {
            let mut imgui = imgui::Context::create();
            imgui.set_ini_filename(None);
            imgui.set_log_filename(None);
            imgui.io_mut().config_flags |= imgui::ConfigFlags::NAV_ENABLE_KEYBOARD;
            imgui.io_mut().backend_flags |= imgui::BackendFlags::RENDERER_HAS_VTX_OFFSET;
            imgui.style_mut().window_rounding = 5.0;
            imgui
        });
        let io = imgui.io_mut();
        io.display_size = [width as f32, height as f32];
        io.font_global_scale = (height as f32 / 1080.0).max(1.0);
        io.delta_time = since.map_or(1.0 / 60.0, |ms| (ms / 1000.0).max(1e-4));
        io.mouse_draw_cursor = false;
        input::prepare(focused, io);
        if self.gpu.as_ref().is_none_or(|g| g.format != format) {
            let atlas = imgui.fonts().build_rgba32_texture();
            match Gpu::new(host, format, &atlas) {
                Ok(gpu) => self.gpu = Some(gpu),
                Err(e) => {
                    tracing::warn!(error = %e, "debugger panel initialization failed");
                    self.failed = true;
                    input::release();
                    crate::prof::stages_on(false);
                    return;
                }
            }
        }
        let ui = imgui.new_frame();
        let mut reset = false;
        let before = self.stages_enabled;
        let snapshot_clicked = panel(ui, &self.frame_ms, &self.stages, &mut self.label, &mut self.log, &mut self.stages_enabled, &mut reset, &mut self.hot);
        input::finish(ui.io(), focused);
        let reset = reset || before != self.stages_enabled;
        let draw = imgui.render();
        let record_began = Instant::now();
        if let Some(gpu) = &mut self.gpu {
            if let Err(e) = gpu.record(host, list, back, draw) {
                tracing::warn!(error = %e, "debugger panel drawing failed");
                self.failed = true;
                input::release();
                crate::prof::stages_on(false);
            }
        }
        if snapshot_clicked || (self.log && now.duration_since(self.logged).as_secs_f32() >= 1.0) {
            self.logged = now;
            let frames: Vec<_> = self.frame_ms.iter().copied().collect();
            let (mean, p99, max) = stats(&frames);
            let mut stages: Vec<_> = self.stages.iter().map(|(name, values)| {
                (*name, values.iter().sum::<f32>() / values.len().max(1) as f32)
            }).collect();
            stages.sort_by(|a, b| b.1.total_cmp(&a.1));
            tracing::info!(target: "debugger", label = %self.label, build = super::build_stamp(),
                frame = crate::frame::current(), samples = frames.len(), mean_ms = mean, p99_ms = p99, max_ms = max,
                record_ms = record_began.elapsed().as_secs_f64() * 1000.0,
                queued_pipelines = crate::pipeline::making(), dropped_window = crate::draw::dropped_now(),
                stages = ?stages, "debugger sample (rolling intervals; inclusive thread-ms, rows overlap)");
        }
        if reset { self.reset(); }
    }
}

impl Drop for Debugger {
    fn drop(&mut self) { input::release(); crate::prof::stages_on(false); }
}

fn push(history: &mut VecDeque<f32>, value: f32) {
    if history.len() == HISTORY { history.pop_front(); }
    history.push_back(value);
}

fn stats(values: &[f32]) -> (f32, f32, f32) {
    if values.is_empty() { return (0.0, 0.0, 0.0); }
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let p99 = sorted[(sorted.len() * 99).div_ceil(100).saturating_sub(1)];
    (mean, p99, sorted[sorted.len() - 1])
}

fn panel(ui: &imgui::Ui, frame_ms: &VecDeque<f32>, stages: &[(&'static str, VecDeque<f32>)],
    label: &mut String, log: &mut bool, stages_enabled: &mut bool, reset: &mut bool, hot: &mut HotView) -> bool {
    let scale = ui.io().font_global_scale;
    let mut snapshot = false;
    ui.window("VIctory debugger")
        .flags(imgui::WindowFlags::NO_FOCUS_ON_APPEARING)
        .position([16.0 * scale, 40.0 * scale], imgui::Condition::FirstUseEver)
        .size([(720.0 * scale).min(ui.io().display_size[0] - 32.0), (690.0 * scale).min(ui.io().display_size[1] - 80.0)], imgui::Condition::FirstUseEver)
        .bg_alpha(0.94)
        .build(|| {
            ui.text(format!("{} | build {} | frame {}", label, super::build_stamp(), crate::frame::current()));
            input::bounds(ui.window_pos(), ui.window_size());
            ui.text("` show/hide | click to interact | F1 settings | Alt+Enter fullscreen");
            ui.text(format!("Tracy: {} | local stage graphs: {}", crate::prof::status(), if *stages_enabled { "on (observer overhead)" } else { "off" }));
            ui.separator();
            let frames: Vec<_> = frame_ms.iter().copied().collect();
            let (mean, p99, max) = stats(&frames);
            ui.text(format!("{:.1} fps | mean {mean:.2} ms | p99 {p99:.2} | max {max:.2} | n={}",
                if mean > 0.0 { 1000.0 / mean } else { 0.0 }, frames.len()));
            ui.plot_lines("##frame", &frames).graph_size([0.0, 70.0 * scale])
                .scale_min(0.0).scale_max((p99 * 1.5).max(1.0)).overlay_text("presenter interval ms (includes observer cost)").build();
            if let Some(_tabs) = ui.tab_bar("debugger tabs") {
                if let Some(_tab) = ui.tab_item("Stages") {
                    if !*stages_enabled { ui.text("Enable local stage graphs in Controls; Tracy records the full timeline."); }
                    ui.text("Inclusive thread-ms / interval; nested and parallel rows overlap.");
                    ui.text("Active spans split at sampling boundary; zero-work bins included.");
                    ui.text(format!("Queued pipelines: {} | dropped draws: {} (engine window)", crate::pipeline::making(), crate::draw::dropped_now()));
                    ui.child_window("stage list").size([0.0, 0.0]).build(|| {
                        let mut ranked: Vec<_> = stages.iter().map(|(name, h)| {
                            let v: Vec<_> = h.iter().copied().collect();
                            let (mean, _, max) = stats(&v);
                            (*name, v, mean, max)
                        }).collect();
                        ranked.sort_by(|a, b| b.2.total_cmp(&a.2));
                        for (name, values, mean, max) in &ranked {
                            ui.plot_lines(format!("##{name}"), values).graph_size([115.0 * scale, 18.0 * scale]).scale_min(0.0).build();
                            ui.same_line();
                            ui.text(format!("{mean:7.2} avg {max:7.2} max  {name}"));
                        }
                    });
                }
                if let Some(_tab) = ui.tab_item("Steps") {
                    steps_tab(ui, hot);
                }
                if let Some(_tab) = ui.tab_item("Buffers") {
                    buffers_tab(ui, hot);
                }
                if let Some(_tab) = ui.tab_item("Controls") {
                    ui.input_text("Run label", label).build();
                    ui.checkbox("Log rolling samples every second", log);
                    ui.checkbox("Local stage graphs (adds observer overhead)", stages_enabled);
                    if ui.button("Start Tracy streaming client") { crate::prof::start_client(); }
                    ui.same_line();
                    if ui.button("Mark trace with run label") { crate::prof::mark(label); }
                    snapshot = ui.button("Log snapshot now");
                    ui.same_line();
                    *reset = ui.button("Reset sample window");
                    ui.separator();
                    ui.text("Live settings use the same apply path as the F1 menu.");
                    for (name, var, initial) in [
                        ("FPS line", "VICTORY_FPS_LINE", true),
                        ("Frame graph", "VICTORY_PERF_GRAPH", true),
                        ("F3 stats", "VICTORY_PANEL", false),
                    ] {
                        let mut on = std::env::var(var).map_or(initial, |v| v != "0" && !v.is_empty());
                        if ui.checkbox(name, &mut on) { super::menu::apply(var, if on { "1" } else { "0" }); }
                    }
                    let mut wait = std::env::var("VICTORY_PIPELINE_WAIT_MS").ok().and_then(|v| v.parse::<i32>().ok()).unwrap_or(30);
                    if ui.slider("New pipeline wait ms", 0, 500, &mut wait) { super::menu::apply("VICTORY_PIPELINE_WAIT_MS", &wait.to_string()); }
                    ui.text_wrapped("Other switches on this base are read at startup. Inspect them on Settings; use the F1 menu to restart with changes.");
                }
                if let Some(_tab) = ui.tab_item("Settings") {
                    ui.text_wrapped("Launch environment (not proof of effective engine state). Unset values use internal defaults. Restart-only switches are read-only here.");
                    ui.child_window("settings list").size([0.0, 0.0]).build(|| {
                        for (name, value) in super::menu::capture_settings() {
                            ui.text_wrapped(format!("{} = {value}", name.trim_start_matches("environment:")));
                        }
                    });
                }
            }
        });
    snapshot
}

/// The title's buffer copies and fills per frame, by where their source and destination live, and the copy
/// destinations that take most.
fn steps_tab(ui: &imgui::Ui, hot: &mut HotView) {

    ui.text_wrapped("The title's own buffer copies (title memory to title memory) and fills (title memory into a list's         upload memory), done on the CPU as submissions are prepared; per frame over the last second.         none = no buffer copy of ours, shared = PC memory, card+cpu = a CPU side sent to card memory, mapped = card memory the CPU writes.");
    let mut on = crate::prof::CENSUS.load(Ordering::Relaxed);
    if ui.checkbox("count steps", &mut on) {
        crate::prof::CENSUS.store(on, Ordering::Relaxed);
    }
    ui.same_line();
    if ui.button("Clear counts") {
        hot.clear();
    }
    let total: f32 = hot.steps.iter().map(|s| s.1).sum();
    ui.text(format!("{total:.1} MB a frame in {:.0} steps", hot.steps.iter().map(|s| s.2).sum::<f32>()));
    ui.text(format!("{:<5} {:<9} {:<9} {:>7} {:>7}  steps by size <256B <4K <64K <1M more", "", "from", "to", "MB/fr", "steps"));
    for ((fill, from, to), mb, n, sizes) in &hot.steps {
        ui.text(format!("{:<5} {:<9} {:<9} {mb:>7.2} {n:>7.0}  {:>5.0} {:>5.0} {:>5.0} {:>5.0} {:>5.0}",
            if *fill { "fill" } else { "copy" }, crate::prof::PLACES[*from as usize], crate::prof::PLACES[*to as usize],
            sizes[0], sizes[1], sizes[2], sizes[3], sizes[4]));
    }
    ui.separator();
    ui.text("Copy destinations, most first (MB a frame, steps a frame):");
    ui.child_window("destination list").size([0.0, 0.0]).build(|| {
        for (start, mb, n) in hot.destinations.iter().take(32) {
            ui.text(format!("{mb:>7.2} {n:>6.0}  {}", if *start == 0 { "no buffer copy".to_string() } else { format!("buffer {start:#x}") }));
        }
    });
}

/// Title buffers by what refreshes take of them from title memory each frame, most first, with each copy's
/// throughput, its upload rate, and a switch that moves
/// its copy into card memory the CPU writes directly ([`crate::shadow::move_to_card`]).
fn buffers_tab(ui: &imgui::Ui, hot: &mut HotView) {

    ui.text_wrapped("CPU copies of title memory into our copies, per buffer (the shared heap split into its frame ring and         two pools), over the last second, as refreshes report them. GB/s: while refreshing.         at: shared = PC memory, card+cpu = a CPU side sent to card memory, mapped = card memory the CPU writes.");
    if ui.button("Clear counts") {
        hot.clear();
    }
    ui.text(format!("{} buffers copied | {:.1} MB copied a frame | title frame {}", hot.rows.len(), hot.frame_mb, crate::frame::current()));
    ui.child_window("buffer list").size([0.0, 0.0]).build(|| {
        ui.text(format!("      {:>7} {:>6} {:>8} {:>7}  {:<8} buffer", "MB/fr", "GB/s", "MB total", "up MB/s", "at"));
        for (i, ((start, part), per_frame, gbs, c)) in hot.rows.iter().take(48).enumerate() {
            let _id = ui.push_id_usize(i);
            let mut card = crate::shadow::moved_to_card(*start);
            if ui.checkbox("card", &mut card) {
                crate::shadow::move_to_card(*start, card);
            }
            ui.same_line();
            let up = hot.upload_rate.get(&(*start, *part)).copied().unwrap_or(0.0);
            let at = ["shared", "card+cpu", "mapped"][c.kind.min(2) as usize];
            let name = crate::prof::PARTS[*part as usize];
            ui.text(format!("{per_frame:>7.2} {gbs:>6.1} {:>8.0} {up:>7.1}  {at:<8} {name} {start:#x} ({:.1} MB)",
                c.bytes as f64 / 1e6, c.size as f64 / 1e6));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p99_uses_nearest_rank_and_history_evicts_old_samples() {
        assert_eq!(stats(&[1.0, 2.0, 3.0, 100.0]), (26.5, 100.0, 100.0));
        let mut history = VecDeque::new();
        for i in 0..=HISTORY { push(&mut history, i as f32); }
        assert_eq!(history.len(), HISTORY);
        assert_eq!(history.front(), Some(&1.0));
        assert_eq!(history.back(), Some(&(HISTORY as f32)));
    }
}
