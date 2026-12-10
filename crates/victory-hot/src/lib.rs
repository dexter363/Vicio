//! The hot image of the hot build: the hot modules of the runtime crates,
//! compiled against `victory_runtime.dll`. `tools/hot.ps1 -Action reload`
//! rebuilds it while victory.exe runs; the loader in `victory_runtime::hot`
//! stages it and the slots change at the next present.

#![cfg(all(windows, victory_hot))]

use victory_runtime::hot::{IDENTITY, Table};

#[path = "../../victory-gpu/src/queue/hot_submit.rs"]
mod hot_submit;
#[path = "../../victory-gpu/src/host/hot_place.rs"]
mod hot_place;
#[path = "../../victory-gpu/src/descriptor/hot_view.rs"]
mod hot_view;
#[path = "../../victory-gpu/src/shadow/hot_update.rs"]
mod hot_update;
#[path = "../../victory-gpu/src/texture/hot_upload.rs"]
mod hot_upload;

victory_runtime::victory_gpu::hot_section!();

static TABLE: Table = Table { identity: IDENTITY, entries: hot_entries };

#[unsafe(no_mangle)]
pub extern "C" fn victory_hot_table() -> *const Table {

    &TABLE
}
