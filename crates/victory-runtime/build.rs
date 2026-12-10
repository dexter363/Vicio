//! The runtime's build identity: a hash of every runtime crate's sources and
//! manifest, the lock file, the toolchain and the code-generation settings. A
//! hot image carries the identity it was compiled against; the loader refuses
//! one that differs from its own. Hot modules (`hot_*.rs`) are left out: an
//! image brings its own copy of them. The hashed files are listed in
//! `identity-files.txt` beside `identity.rs`, for `tools/hot.ps1`.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

const CRATES: &[&str] = &[
    "victory-core",
    "victory-pe",
    "victory-loader",
    "victory-hle",
    "victory-gpu",
    "victory-pipeline",
    "victory-shader",
    "victory-game",
    "victory-formats",
    "victory-runtime",
];

fn hot_module(path: &Path) -> bool {

    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.starts_with("hot_") && name.ends_with(".rs")
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {

    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, out);
        } else if !hot_module(&path) {
            out.push(path);
        }
    }
}

fn main() {

    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let crates = here.parent().unwrap_or(&here).to_path_buf();
    let root = crates.parent().unwrap_or(&crates).to_path_buf();

    let mut all = vec![root.join("Cargo.lock"), root.join("Cargo.toml"), root.join("rust-toolchain.toml")];
    for name in CRATES {
        let dir = crates.join(name);
        all.push(dir.join("Cargo.toml"));
        all.push(dir.join("build.rs"));
        println!("cargo:rerun-if-changed={}", dir.join("src").display());
        files(&dir.join("src"), &mut all);
    }
    all.retain(|path| path.exists());
    all.sort();

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for path in &all {
        println!("cargo:rerun-if-changed={}", path.display());
        path.strip_prefix(&root).unwrap_or(path).hash(&mut hasher);
        std::fs::read(path).unwrap_or_default().hash(&mut hasher);
    }
    for key in ["CARGO_ENCODED_RUSTFLAGS", "OPT_LEVEL", "DEBUG", "TARGET", "RUSTC", "CARGO_CFG_FEATURE"] {
        println!("cargo:rerun-if-env-changed={key}");
        std::env::var(key).unwrap_or_default().hash(&mut hasher);
    }
    for (key, _) in std::env::vars().filter(|(k, _)| k.starts_with("CARGO_FEATURE_")) {
        key.hash(&mut hasher);
    }

    let listed: String = all
        .iter()
        .map(|path| format!("{}
", path.strip_prefix(&root).unwrap_or(path).display()))
        .collect();

    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default());
    std::fs::write(out.join("identity.rs"), format!("0x{:016x}u64", hasher.finish())).expect("write identity.rs");
    std::fs::write(out.join("identity-files.txt"), listed).expect("write identity-files.txt");
}
