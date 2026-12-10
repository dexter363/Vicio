//! victory.exe exports `D3D12SDKVersion` and `D3D12SDKPath` (main.rs): Windows'
//! Direct3D 12 reads them from the process's executable to load Microsoft's
//! newer runtime from `D3D12\` beside it. An executable exports nothing by
//! itself, so the linker is told to. `VictoryInputSourceQuery` and
//! `VictoryInputSetKeyboardPad` (victory-hle's gameinput) are exported the same
//! way for input plugins.
//!
//! Direct3D 12 reads `D3D12SDKVersion` when `d3d12.dll` is loaded. Imported the
//! usual way, it is loaded before `main` runs, so the version `main` sets from
//! the `D3D12` folder (or Windows' own, without one) came too late and every
//! start asked for 614. Loaded on its first use instead, it reads that version.
fn main() {

    println!("cargo:rustc-env=VICTORY_BUILD={}", build_stamp());
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKVersion,DATA");
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKPath,DATA");
        if std::env::var_os("CARGO_CFG_VICTORY_HOT").is_none() {
            println!("cargo:rustc-link-arg-bins=/EXPORT:VictoryInputSourceQuery");
            println!("cargo:rustc-link-arg-bins=/EXPORT:VictoryInputSetKeyboardPad");
        } else {
            println!("cargo:rustc-link-arg-bins=/EXPORT:VictoryInputSourceQuery=victory_runtime.VictoryInputSourceQuery");
            println!("cargo:rustc-link-arg-bins=/EXPORT:VictoryInputSetKeyboardPad=victory_runtime.VictoryInputSetKeyboardPad");
        }
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:d3d12.dll");
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
    }
}

/// The commit, `+dirty` with uncommitted changes to tracked files, and the
/// branch, shown in the window title and the log header; `unknown` outside a
/// git checkout.
fn build_stamp() -> String {

    let git = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git").args(args).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };

    if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={dir}/HEAD");
        println!("cargo:rerun-if-changed={dir}/index");
    }

    let Some(commit) = git(&["rev-parse", "--short=8", "HEAD"]) else { return "unknown".into() };
    let dirty = git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();

    format!("{commit}{} {branch}", if dirty { "+dirty" } else { "" })
}
