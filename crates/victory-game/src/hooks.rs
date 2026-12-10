//! The hooks placed in the title's own code: where each function is, what
//! its first instructions are (what a detour compares before it writes, and
//! what it moves), and what the function means to the layer. Offsets are of
//! game_scarlett_master.exe 1.0.2.1.
//!
//! From larp (GPL-3.0-or-later), `larp-game` `hooks.rs`.

/// A title function to detour.
#[derive(Debug, Clone, Copy)]
pub struct Function {
    /// Its offset in the image.
    pub rva: usize,
    /// Its first whole instructions, five bytes or more: what the detour's
    /// jump displaces. None is a relative branch or a branch's target.
    pub entry: &'static [u8],
    /// Offsets in `entry` of the 32-bit displacements of RIP-relative
    /// operands.
    pub rip_relative: &'static [usize],
}

/// The title's shared tables of views, one per global shader block and
/// frame half (`g_desc_global_tables`): the first bind of a block in a
/// frame runs the block's setter and rewrites every entry of its table,
/// then sets the block's byte in `g_desc_global_table_written`; a bind
/// that finds the byte set binds the table's address alone. Nothing orders
/// the threads that record: each that binds a block before the first has
/// set its byte rewrites the same table, while one that has finished may be
/// recording draws that name it. The console reads the entries when the
/// card runs the draws; the layer reads them when a draw is recorded.
#[derive(Debug, Clone, Copy)]
pub struct GlobalTables {
    /// `desc_global_table_bind_gfx_q(context, block)` and
    /// `desc_global_table_bind_compute_q(context, block)`, two integer
    /// arguments each.
    pub binds: [Function; 2],
    /// Offset in the image of `g_desc_global_table_written`, a byte per
    /// block (bit 0: written this frame), and the number of blocks.
    pub written: usize,
    pub blocks: usize,
}

pub const GLOBAL_TABLES: GlobalTables = GlobalTables {
    // Each begins with four pushes (r15, r14, r13, r12).
    binds: [
        Function { rva: 0x4D_5880, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
        Function { rva: 0x10_2830, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
    ],
    written: 0x765_1190,
    blocks: 62,
};

/// What describes the title's descriptor tables to the layer
/// (`victory_gpu` `tablefill`). A transient table is filled whole by one of
/// two functions and bound right after, in the same call on the same thread.
#[derive(Debug, Clone, Copy)]
pub struct DescriptorTables {
    /// `descriptor_table_fill(binding block, layout, table)` (graphics, and
    /// dispatches on a graphics context) and
    /// `cctx_descriptor_table_fill_impl` (async compute), the same
    /// arguments; neither returns a value. Each is reached only through the
    /// jump of its thunk, and writes every entry the layout names into the
    /// table, which nothing writes after.
    pub fills: [Function; 2],
}

pub const DESCRIPTOR_TABLES: DescriptorTables = DescriptorTables {
    // Each begins with eight pushes and the frame's allocation; the first
    // four pushes (r15, r14, r13, r12) are displaced.
    fills: [
        Function { rva: 0x4D9_EFD0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
        Function { rva: 0x4EE_C8E0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
    ],
};

/// `frame_render_phases_create()`: builds every render phase once, in the
/// session start that follows the start press. Its constructors create the
/// title's second batch of pipelines, and it ends by waiting for all its
/// pipeline jobs (`shd_pso_jobs_wait_all`).
pub const RENDER_PHASES_CREATE: Function =
    // `push r15`, `push r14`, `push rsi`, `push rdi`; `push rbx` and
    // `sub rsp, 40h` follow.
    Function { rva: 0x1D8_7EF0, entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57], rip_relative: &[] };

/// Offset in the image of the watchdog's heartbeat: a time three of the
/// title's functions store there as it advances. The watchdog thread looks at
/// it once a second and ends the process when it has not changed for 30 looks
/// in a row; only the watchdog reads it, and only to see whether it changed.
pub const WATCHDOG_HEARTBEAT: usize = 0x71B_6338;

/// The streaming pager's statements about its physical chunks, the bytes
/// the GPU reads of a streamed resource (`victory_gpu` `streamed`).
#[derive(Debug, Clone, Copy)]
pub struct StreamedChunks {
    /// `xmem_pager_writeback_ranges_if_unaliased_q(map)`: every store's
    /// place function ends with it, on the resource's map, once the
    /// resource is built. It walks the map's physical chunks and on the
    /// console writes their cache lines back only when the pager's two
    /// windows are one: the title's own point at which those chunks are
    /// final.
    pub place: Function,
    /// `xmem_stream_free_single_chunk_q(address, size, is_physical)`:
    /// gives one chunk's range back to the pager (its address space is
    /// free at once, for the next hand-out).
    pub release: Function,
    /// `xmem_resource_map_release_q(manager, map)`: releases a resource's
    /// chunks, the last first. Chunks under `tiny_below` bytes go back to
    /// the tiny slab one by one (`release` sees only a slab block that
    /// empties), and a map with a page count goes back whole, neither
    /// through `release`.
    pub release_map: Function,
    /// Offsets in the image of the title's globals: window A's base (the
    /// CPU's), the windows' size, window B's base (the GPU's).
    pub window_a: usize,
    pub window_size: usize,
    pub window_b: usize,
    /// The resource map: byte +0 the virtual chunks' count, +1 the
    /// physical chunks', a page count of two bytes at `map_pages_at`, and
    /// from `map_chunks_at` chunks of `map_chunk_len` bytes
    /// `{source, destination, size}`, the physical ones after the virtual
    /// ones; a destination is an address in window A.
    pub map_pages_at: usize,
    pub map_chunks_at: usize,
    pub map_chunk_len: usize,
    pub tiny_below: usize,
}

pub const STREAMED_CHUNKS: StreamedChunks = StreamedChunks {
    place: Function {
        rva: 0x50F_75C0,
        // The load of window A's base, RIP-relative (then the compare
        // with window B's, a short branch and a return).
        entry: &[0x48, 0x8B, 0x05, 0xF9, 0x64, 0xD2, 0x04],
        rip_relative: &[3],
    },
    // The frame's allocation.
    release: Function { rva: 0x4F8_EB60, entry: &[0x48, 0x81, 0xEC, 0x98, 0x00, 0x00, 0x00], rip_relative: &[] },
    // Five pushes.
    release_map: Function { rva: 0x4F8_EA40, entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] },
    window_a: 0x9E1_DAC0,
    window_size: 0x9E1_DAC8,
    window_b: 0x9E1_DAD0,
    map_pages_at: 2,
    map_chunks_at: 16,
    map_chunk_len: 24,
    tiny_below: 0x801,
};

/// The title's statements that a range of its graphics heap is written
/// (`victory_gpu` `heapfeed`). Each function is reached only by direct calls,
/// a function pointer or a jump to its entry, and none has an inlined copy,
/// so a detour at the entry sees every call.
#[derive(Debug, Clone, Copy)]
pub struct HeapEvents {
    /// `xmem_cache_writeback_range(address, len) -> u64`: the only cache
    /// write-back form for the heap; [address, address + len) is final at the
    /// call. The frame heaps' write-back job calls it with [base, base +
    /// bottom cursor) of heaps 1 to 3 and the whole gpupool region.
    pub writeback: Function,
    /// `frameheap_flip()`: moves each frame heap to its next buffer. Runs on
    /// the update thread with the render thread idle; at its entry base and
    /// cursors of the ending frame still stand.
    pub flip: Function,
    /// `frame_gpuqueue_enqueue_lists(batch, ...) -> u64`: the graphics
    /// queue's enqueue; at its entry the pages on the freed chains of the
    /// batch's entries are final. Also the nested enqueue of `kick` and
    /// `end_phase_submit`, after the list close and the trim of the cursor.
    pub enqueue_lists: Function,
    /// `frame_gpuqueue_enqueue_batch(queue, batch, ...) -> u64`: the compute
    /// queues' enqueue; the same chains.
    pub enqueue_batch: Function,
    /// `frame_gpuqueue_discard_batch_items_q(queue, batch) -> u64`: a batch
    /// never executed; its freed pages go back to the free list.
    pub discard_batch: Function,
    /// `gctx_kick_q(cmdbuf, &token, ctx) -> u64`: a graphics context's
    /// mid-frame enqueue that keeps its page; calls `enqueue_lists` on the
    /// same thread.
    pub kick: Function,
    /// `cctx_kick_async_q(cmdbuf, &token, cctx) -> u64`: an async compute
    /// context's enqueue that keeps its page; the batch may be enqueued later
    /// on another thread.
    pub kick_async: Function,
    /// `gctx_end_phase_submit(ctx)`: when the context's byte at
    /// `submit_flag_at` is `submit_flag`, closes its lists keeping the page
    /// and calls `enqueue_lists` on the same thread.
    pub end_phase_submit: Function,
    /// The writers of material constants in the matcb pool, each
    /// `fn(material, ...)`, whose bytes are final at their return:
    /// `gbuf_material_cb_instances_create_q(material)` (every block and the
    /// texture-index table), `gbuf_material_set_cb_param_q(material, u8 param,
    /// source, size)` (one block), `gbuf_material_copy_param_q(material, u8
    /// param, source material, u8 source param)` (a constant parameter's
    /// block), `gbuf_material_set_texture_index_q(material, slot) -> u64` and
    /// `gbuf_material_rebuild_texture_indices_q(material)` (the table).
    pub material_create: Function,
    pub material_set_param: Function,
    pub material_copy_param: Function,
    pub material_set_texture: Function,
    pub material_rebuild_textures: Function,
    /// `gbuf_material_bind_instances_q(material, ctx, descriptor)`: binds the
    /// table and the blocks the descriptor names and stamps each named
    /// handle; a handle not stamped since it was written is bound for the
    /// first time. Once per draw.
    pub material_bind: Function,
    /// `gpupool_record48_rebuild_q(set) -> u64`: writes one 48-byte record of
    /// the record pool when the set's word at `rebuild_at` is negative at
    /// entry; returns the record's index in its low bits.
    pub record_rebuild: Function,
    /// `drawpacket_build(item, model, u8, u32, u8 on the stack) -> u64`:
    /// writes the draw record at item `draw_record_at` on every path.
    pub drawpacket_build: Function,
    /// `frameheap_view_finish_fill_items(vis) -> u64`: stores the instances
    /// of a view's entities not culled on the card into the per-LOD lists of
    /// their drawpacket items (frame heap 5); final at its return.
    pub view_finish: Function,
    /// `desc_view_pool_free(slot) -> u64`: gives a slot of the view heap's
    /// pool of single views back by storing the free list's link into the
    /// first `view_link` bytes of the slot's 32-byte record, `slot` its
    /// address. Its callers reach it through a jump and a tail call.
    pub view_pool_free: Function,
    pub view_link: usize,
    pub view_items: ViewItems,
    pub frame_heaps: FrameHeapGlobals,
    pub transient: TransientPages,
    pub materials: MaterialInstances,
    pub record_pool: RecordPool,
    /// Offset in the drawpacket item of the draw record's address, and the
    /// record's size.
    pub draw_record_at: usize,
    pub draw_record: usize,
}

/// The instance lists a view's finish job fills on the CPU.
#[derive(Debug, Clone, Copy)]
pub struct ViewItems {
    /// Offset in `vis` of the view's id (an i32).
    pub view_at: usize,
    /// `g_frameheap_view_cpu_instance_lists` (offset in the image): per view,
    /// `list_stride` bytes apart, a u32 count at `count_at` and the address
    /// of the entries at `entries_at`.
    pub lists: usize,
    pub list_stride: usize,
    pub count_at: usize,
    pub entries_at: usize,
    /// An entry's size, and where it holds its entity.
    pub entry: usize,
    pub entry_entity_at: usize,
    /// An entity is passed over when the byte at `skip_at` has `skip_bit`.
    pub skip_at: usize,
    pub skip_bit: u8,
    /// An entity's drawpacket items: a u32 count at `item_count_at`, their
    /// addresses from `items_at`, at most `items_most` stored.
    pub item_count_at: usize,
    pub items_at: usize,
    pub items_most: usize,
    /// The u32 of an item that names its view (the bits from `view_shift`
    /// up) and its sub-item (`sub_mask` at `sub_shift`).
    pub item_key_at: usize,
    pub view_shift: u32,
    pub sub_shift: u32,
    pub sub_mask: u32,
    /// An item's per-LOD lists: `lods` addresses from `lod_lists_at`, each of
    /// as many `list_entry`-byte entries as the u32 at `record_count_at` of
    /// the item's draw record says.
    pub lod_lists_at: usize,
    pub lods: usize,
    pub list_entry: usize,
    pub record_count_at: usize,
}

/// The frame heaps as the title's globals hold them (offsets in the image).
#[derive(Debug, Clone, Copy)]
pub struct FrameHeapGlobals {
    /// `g_frameheap_base`: per heap the current buffer's base, eight bytes.
    pub base: usize,
    /// `g_frameheap_state`: per heap eight bytes, the low dword the bottom
    /// cursor, a byte offset from the base.
    pub state: usize,
    /// The heaps the CPU writes bottom up and the write-back job writes back.
    pub written_back: [usize; 3],
}

/// The transient pool and what the enqueues read of its pages.
#[derive(Debug, Clone, Copy)]
pub struct TransientPages {
    /// Offsets in the image, written once by `transient_pool_init`:
    /// `g_transient_pool_base` (u64), `g_transient_page_count` and
    /// `g_transient_page_size` (u32 each).
    pub pool_base: usize,
    pub page_count: usize,
    pub page_size: usize,
    /// In a submit batch: its first entry. In an entry: the next entry and
    /// the head of its freed page chain. In a page record: the next record
    /// and the page's memory.
    pub batch_entries_at: usize,
    pub entry_next_at: usize,
    pub entry_freed_at: usize,
    pub page_next_at: usize,
    pub page_memory_at: usize,
    /// In an entry: the head of the chain of pages first taken while it was
    /// its context's newest entry; in a page record: the next on that chain.
    pub entry_taken_at: usize,
    pub page_next_taken_at: usize,
    /// In a context's page state (`cmdbuf`): the current page record, the
    /// top-down cursor and the bytes left (u32).
    pub page_at: usize,
    pub cursor_at: usize,
    pub left_at: usize,
    /// The granule of the trim before a keep-enqueue: the cursor is lowered
    /// by `min(cursor % trim, bytes left)`.
    pub trim: usize,
    /// In a graphics context: its page state, and the byte
    /// `gctx_end_phase_submit` acts on when it is `submit_flag`.
    pub context_cmdbuf_at: usize,
    pub submit_flag_at: usize,
    pub submit_flag: u8,
}

/// A material's constant instances in the matcb pool. P = *material, S = *P;
/// the handles H at `handles_at` in the material (`{ptr, stamp}`, `handle`
/// bytes each): block i at H[i], the texture-index table at H[n].
#[derive(Debug, Clone, Copy)]
pub struct MaterialInstances {
    pub handles_at: usize,
    pub handle: usize,
    pub stamp_at: usize,
    /// In S: n, the count of constant blocks (a byte); the pointer to their
    /// sizes (u16 each); the pointer to the parameter table, whose entry for
    /// parameter p (from 1) is at `param_stride * (p - 1)` and holds its
    /// block's index (u16) at `param_block_at` and its kind (a byte) at
    /// `param_kind_at`.
    pub block_count_at: usize,
    pub block_sizes_at: usize,
    pub params_at: usize,
    pub param_stride: usize,
    pub param_block_at: usize,
    pub param_kind_at: usize,
    pub param_constant: u8,
    /// In P: the texture-index table's slots (a byte; `table_slot` bytes
    /// each).
    pub table_slots_at: usize,
    pub table_slot: usize,
    /// In the bind descriptor (bytes): the table's root constant
    /// (`no_root_constant`: none) and its view flag; then the count c of
    /// texture indices, the c indices, the count m of blocks and the m block
    /// indices.
    pub bind_root_at: usize,
    pub bind_view_at: usize,
    pub bind_textures_at: usize,
    pub no_root_constant: u8,
}

/// The record pool as `gpupool_record48_rebuild_q` writes it.
#[derive(Debug, Clone, Copy)]
pub struct RecordPool {
    /// In the set: the word that is negative when a record is to be written.
    pub rebuild_at: usize,
    /// The bits of the return value that are the record's index.
    pub index_mask: u64,
    /// Offset in the image of the pool's descriptor (a pointer); in it the
    /// records' base and their stride (u32); a record's size.
    pub pool: usize,
    pub records_at: usize,
    pub stride_at: usize,
    pub record: usize,
}

pub const HEAP_EVENTS: HeapEvents = HeapEvents {
    // lea rax, [rdx+rcx-1].
    writeback: Function { rva: 0x4E4_B670, entry: &[0x48, 0x8D, 0x44, 0x0A, 0xFF], rip_relative: &[] },
    // movzx eax, byte [rip+...], RIP-relative.
    flip: Function { rva: 0x267_84B0, entry: &[0x0F, 0xB6, 0x05, 0x4D, 0x5E, 0x13, 0x05], rip_relative: &[3] },
    // push r15, r14, r13.
    enqueue_lists: Function { rva: 0x2A_42D0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    enqueue_batch: Function { rva: 0x60_7530, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    discard_batch: Function { rva: 0x1F_6130, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    // push r15, r14, rsi.
    kick: Function { rva: 0x5_7300, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] },
    kick_async: Function { rva: 0x9_4460, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] },
    // push rsi, rbx; sub rsp, 28h.
    end_phase_submit: Function { rva: 0x6_0780, entry: &[0x56, 0x53, 0x48, 0x83, 0xEC, 0x28], rip_relative: &[] },
    // push r15, r14, r13.
    material_create: Function { rva: 0x4F9_66A0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    material_set_param: Function { rva: 0x4F9_6890, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    // push r15, r14, r12.
    material_copy_param: Function { rva: 0x128_08C0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54], rip_relative: &[] },
    material_set_texture: Function { rva: 0x4F6_69B0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54], rip_relative: &[] },
    // push rbp, r15, r14.
    material_rebuild_textures: Function { rva: 0x249_A790, entry: &[0x55, 0x41, 0x57, 0x41, 0x56], rip_relative: &[] },
    // push r15, r14, r13.
    material_bind: Function { rva: 0x4DA_8BD0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    // push r14, rsi, rdi, rbx.
    record_rebuild: Function { rva: 0x4F3_F640, entry: &[0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] },
    // push r15, r14, r13.
    drawpacket_build: Function { rva: 0x35A_3B80, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    view_finish: Function { rva: 0x3_1890, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    // mov rax, rcx; sub rax, [the pool's base], RIP-relative.
    view_pool_free: Function {
        rva: 0x4FB_0580,
        entry: &[0x48, 0x89, 0xC8, 0x48, 0x2B, 0x05, 0x5E, 0x6F, 0x63, 0x02],
        rip_relative: &[6],
    },
    view_link: 4,
    view_items: ViewItems {
        view_at: 0x184,
        lists: 0x856_3F08,
        list_stride: 16,
        count_at: 4,
        entries_at: 8,
        entry: 24,
        entry_entity_at: 8,
        skip_at: 0x33C,
        skip_bit: 4,
        item_count_at: 0x2B0,
        items_at: 0x160,
        items_most: 23,
        item_key_at: 0xA0,
        view_shift: 25,
        sub_shift: 23,
        sub_mask: 3,
        lod_lists_at: 0x28,
        lods: 4,
        list_entry: 4,
        record_count_at: 32,
    },
    frame_heaps: FrameHeapGlobals { base: 0x77A_E310, state: 0x77A_E340, written_back: [1, 2, 3] },
    transient: TransientPages {
        pool_base: 0x75D_F1B8,
        page_count: 0x75D_F1C8,
        page_size: 0x75D_F1CC,
        batch_entries_at: 0x58,
        entry_next_at: 0x70,
        entry_freed_at: 0x68,
        page_next_at: 0x38,
        page_memory_at: 0x10,
        entry_taken_at: 0x60,
        page_next_taken_at: 0x30,
        page_at: 0x88,
        cursor_at: 0x90,
        left_at: 0x98,
        trim: 0x80,
        context_cmdbuf_at: 0x1_2780,
        submit_flag_at: 0xC,
        submit_flag: 1,
    },
    materials: MaterialInstances {
        handles_at: 0x30,
        handle: 16,
        stamp_at: 8,
        block_count_at: 0,
        block_sizes_at: 24,
        params_at: 80,
        param_stride: 16,
        param_block_at: 8,
        param_kind_at: 12,
        param_constant: 3,
        table_slots_at: 3325,
        table_slot: 4,
        bind_root_at: 0,
        bind_view_at: 1,
        bind_textures_at: 2,
        no_root_constant: 0xFF,
    },
    record_pool: RecordPool { rebuild_at: 16, index_mask: 0x3F_FFFF, pool: 0x8F2_37C8, records_at: 16, stride_at: 32, record: 48 },
    draw_record_at: 0x60,
    draw_record: 92,
};