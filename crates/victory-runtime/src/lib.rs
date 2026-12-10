//! The hot build's one runtime dylib (`victory_runtime.dll`): the workspace
//! crates victory.exe uses, so that the executable and every hot image share a
//! single copy of each crate's statics, and the loader that swaps hot images
//! in. Built only with `--cfg victory_hot` (tools/hot.ps1).

#![cfg(victory_hot)]

pub use anyhow;
pub use blake3;
pub use clap;
pub use memchr;
pub use tracing;
pub use victory_core;
pub use victory_formats;
pub use victory_game;
pub use victory_gpu;
pub use victory_hle;
pub use victory_loader;
pub use victory_pe;
pub use victory_pipeline;
pub use victory_shader;
pub use walkdir;

#[cfg(windows)]
pub mod hot;
