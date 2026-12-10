//! Hot images: a `victory_hot.dll` built against this runtime supplies new
//! bodies for the reloadable functions (`victory_gpu::hot`). The loader polls
//! the file, loads a copy of each new version, matches its bodies to the
//! runtime's slots by name and signature and stages them; the slots change at
//! the next present. Images are never unloaded: a thread may still be inside
//! an older one.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};
use victory_gpu::hot::{HotFn, Swap};

/// This runtime's build identity (build.rs).
pub const IDENTITY: u64 = include!(concat!(env!("OUT_DIR"), "/identity.rs"));

/// The name of the function a hot image exports, returning its [`Table`].
pub const ENTRY: &str = "victory_hot_table";

#[repr(C)]
pub struct Table {
    pub identity: u64,
    pub entries: fn() -> &'static [HotFn],
}

pub type Entry = unsafe extern "C" fn() -> *const Table;

/// Images staged so far: the last one's generation.
pub static LOADED: AtomicU32 = AtomicU32::new(0);
/// Images refused (another runtime build, other functions, or not loadable).
pub static REFUSED: AtomicU32 = AtomicU32::new(0);

static SEEN: Mutex<Option<SystemTime>> = Mutex::new(None);
static COPIES: AtomicU32 = AtomicU32::new(0);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut std::ffi::c_void;
    fn GetProcAddress(module: *mut std::ffi::c_void, name: *const u8) -> *mut std::ffi::c_void;
    fn GetLastError() -> u32;
}

fn log(line: &str) {

    eprintln!("{line}");
    tracing::warn!("{line}");
}

/// Matches an image's bodies to the runtime's slots: all of them, each with
/// the same signature, or the image is refused.
fn matched(image: &'static [HotFn]) -> Result<(Vec<(&'static std::sync::atomic::AtomicPtr<()>, *const ())>, usize), String> {

    let runtime = victory_gpu::hot::hot_entries();
    let mut swaps = Vec::with_capacity(image.len());
    let mut names = std::collections::HashSet::new();
    for entry in image {
        if !names.insert(entry.name) || entry.body.is_null() {
            return Err(format!("invalid or duplicate reloadable function {}", entry.name));
        }
        let Some(slot) = runtime.iter().find(|r| r.name == entry.name) else {
            return Err(format!("it has the reloadable function {} that this runtime has no slot for; needs a restart", entry.name));
        };
        if slot.signature != entry.signature {
            return Err(format!(
                "{} is `{}` there and `{}` here; needs a restart",
                entry.name, entry.signature, slot.signature
            ));
        }
        let Some(cell) = slot.slot else { return Err(format!("{} has no slot here", entry.name)) };
        swaps.push((cell, entry.body));
    }
    if let Some(missing) = runtime.iter().find(|r| !image.iter().any(|e| e.name == r.name)) {
        return Err(format!("it lacks the reloadable function {}; needs a restart", missing.name));
    }

    // Every address is replaced, including entries whose private helpers changed
    // without changing the entry body's tokens. Count the actual publication.
    let replaced = swaps.len();
    Ok((swaps, replaced))
}

/// Where the executable looks for its hot image: `VICTORY_HOT_DLL`, or `victory_hot.dll` beside it.
pub fn default_path() -> Option<PathBuf> {

    if let Some(path) = std::env::var_os("VICTORY_HOT_DLL") {
        return Some(path.into());
    }

    Some(std::env::current_exe().ok()?.with_file_name("victory_hot.dll"))
}

/// Polls `path` about once a second on a thread of its own.
pub fn watch(path: PathBuf) {
    let full = std::path::absolute(&path).unwrap_or(path);
    let mut control = Control::from_env();
    let _ = std::thread::Builder::new().name("victory-hot".into()).spawn(move || {
        let mut told = false;
        loop {
            // Once the process's log is up: tools/hot.ps1 -Bed reads this line.
            if !told && tracing::dispatcher::has_been_set() {
                told = true;
                tracing::info!(
                    "victory-hot: watching {} for pid {} with runtime identity {IDENTITY:016x}",
                    full.display(),
                    std::process::id()
                );
            }
            if let Some(control) = &mut control {
                if let Err(error) = control.poll(&full) {
                    tracing::warn!(%error, "hot control publication pending");
                }
            } else {
                poll(&full);
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// Loads `path` if it changed since the last poll that settled it.
pub fn poll(path: &Path) {

    let Ok(modified) = std::fs::metadata(path).and_then(|m| m.modified()) else { return };
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if *seen == Some(modified) {
        return;
    }

    match load(path, None, None, &[]) {
        Ok(_) => *seen = Some(modified),
        Err(Settled(reason)) => {
            *seen = Some(modified);
            REFUSED.fetch_add(1, Ordering::Relaxed);
            log(&format!("victory-hot: refused {}: {reason}", path.display()));
        }
        Err(Retry(reason)) => log(&format!("victory-hot: {} not loaded yet: {reason}", path.display())),
    }
}

enum Failure {
    Settled(String),
    Retry(String),
}
use Failure::{Retry, Settled};

struct RetainedImage {
    generation: u32,
    source: PathBuf,
    private: PathBuf,
    sha256: String,
}

fn check_requirements(requirements: &[(&str, &str)]) -> Result<(), Failure> {
    for &(name, expected) in requirements {
        let actual = std::env::var_os(name).unwrap_or_default();
        if actual != expected {
            return Err(Settled(format!("required runtime setting {name}={expected:?} differs from {actual:?}")));
        }
    }
    Ok(())
}

fn load(path: &Path, directory: Option<&Path>, expected_sha256: Option<&str>, requirements: &[(&str, &str)]) -> Result<RetainedImage, Failure> {
    // A restore loads a managed snapshot. Its derived name must not inherit
    // the previous snapshot's suffix on each restoration.
    let stem = if directory.is_some() { "hot" } else { path.file_stem().and_then(|s| s.to_str()).unwrap_or("hot") };
    let name = format!(
        "{stem}.{}.{}.dll",
        std::process::id(),
        COPIES.fetch_add(1, Ordering::Relaxed)
    );
    let copy = directory.map_or_else(|| path.with_file_name(&name), |directory| directory.join(&name));
    std::fs::copy(path, &copy).map_err(|e| Retry(format!("copy to {}: {e}", copy.display())))?;
    let hash = sha256(&std::fs::read(&copy).map_err(|e| Retry(e.to_string()))?).map_err(Settled)?;
    if expected_sha256.is_some_and(|expected| !hash.eq_ignore_ascii_case(expected)) {
        let _ = std::fs::remove_file(&copy);
        return Err(Settled("image SHA-256 differs from the request; active set unchanged".into()));
    }
    if let Err(error) = check_requirements(requirements) {
        let _ = std::fs::remove_file(&copy);
        return Err(error);
    }

    let wide: Vec<u16> = copy.as_os_str().encode_wide_nul();
    // SAFETY: a NUL-terminated wide path.
    let module = unsafe { LoadLibraryW(wide.as_ptr()) };
    if module.is_null() {
        // SAFETY: no other call in between.
        let error = unsafe { GetLastError() };
        let reason = format!("LoadLibraryW({}) failed, error {error}", copy.display());
        const ERROR_PROC_NOT_FOUND: u32 = 127;
        return Err(if error == ERROR_PROC_NOT_FOUND { Settled(format!("{reason}: imports what this runtime lacks; needs a restart")) } else { Retry(reason) });
    }

    let name = format!("{ENTRY}\0");
    // SAFETY: a loaded module and a NUL-terminated name.
    let entry = unsafe { GetProcAddress(module, name.as_ptr()) };
    if entry.is_null() {
        return Err(Settled(format!("{} exports no {ENTRY}", copy.display())));
    }

    // SAFETY: the entry of a hot image has the `Entry` signature; the identity is checked before anything else is read.
    let table = unsafe { &*std::mem::transmute::<*mut std::ffi::c_void, Entry>(entry)() };
    if table.identity != IDENTITY {
        return Err(Settled(format!(
            "built against runtime identity {:016x}, this runtime is {IDENTITY:016x}; needs a restart",
            table.identity
        )));
    }

    let (bodies, changed) = matched((table.entries)()).map_err(Settled)?;
    check_requirements(requirements)?;
    let generation = LOADED.fetch_add(1, Ordering::AcqRel) + 1;
    let image = format!(
        "{} ({})",
        path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
        copy.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
    );
    let line = format!(
        "victory-hot: staged {image} as generation {generation}: {changed} of {} slots changed, swapped at the next present",
        bodies.len()
    );
    eprintln!("{line}");
    tracing::info!("{line}");
    victory_gpu::hot::stage(Swap { image, generation, bodies, changed });

    Ok(RetainedImage { generation, source: path.to_owned(), private: copy, sha256: hash })
}

struct AppliedPatch {
    id: String,
    image: RetainedImage,
    requirements: Vec<(String, String)>,
}

enum Pending {
    Staged { patch: AppliedPatch, startup: bool },
    Rejected { id: String, error: String },
}

struct Control {
    directory: PathBuf,
    token: String,
    seen: std::collections::HashSet<String>,
    advertised: bool,
    initialized: bool,
    active: Option<AppliedPatch>,
    pending: Option<Pending>,
}

impl Control {
    fn from_env() -> Option<Self> {
        let directory = std::env::var_os("VICTORY_CONTROL_DIR").filter(|dir| !dir.is_empty())?;
        let directory = std::path::absolute(PathBuf::from(directory)).ok()?;
        let token = std::env::var("VICTORY_CONTROL_TOKEN").ok()?;
        if !valid_id(&token) { return None; }
        Some(Self { directory, token, seen: Default::default(), advertised: false, initialized: false, active: None, pending: None })
    }

    fn write(&self, name: &str, text: &str) -> io::Result<()> {
        let path = self.directory.join(name);
        let staging = path.with_extension("tmp");
        let mut file = std::fs::File::create(&staging)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(staging, path)
    }

    fn header(&self) -> String {
        format!("schema=1\npid={}\ntoken={}\n", std::process::id(), self.token)
    }

    fn applied(&self, patch: &AppliedPatch) -> String {
        let image = &patch.image;
        let mut text = format!(
            "{}id={}\nstatus=applied\ngeneration={}\nimage={}\nsha256={}\nsource={}\n",
            self.header(), patch.id, image.generation, image.private.display(), image.sha256, image.source.display()
        );
        for (name, value) in &patch.requirements {
            use std::fmt::Write as _;
            let _ = writeln!(text, "require:{name}={value}");
        }
        text
    }

    fn reject(&self, id: &str, error: &str) -> io::Result<()> {
        self.write("patch-receipt.txt", &format!(
            "{}id={id}\nstatus=rejected\nerror={}\n", self.header(), error.replace(['\r', '\n'], " ")
        ))
    }

    fn finish_pending(&mut self, active: u32) -> io::Result<()> {
        let Some(pending) = &self.pending else { return Ok(()) };
        let commit = match pending {
            Pending::Staged { patch, .. } if active < patch.image.generation => return Ok(()),
            Pending::Staged { patch, startup } if active == patch.image.generation => {
                // Keep the prior in-memory proof until all publications succeed.
                // Retrying a failed receipt cannot overwrite the previous selection.
                if let Some(prior) = &self.active {
                    self.write("previous-patch.txt", &self.applied(prior))?;
                }
                let text = self.applied(patch);
                self.write("active-patch.txt", &text)?;
                if !startup {
                    self.write("patch-receipt.txt", &text)?;
                }
                true
            }
            Pending::Staged { patch, startup } => {
                if !startup {
                    self.reject(&patch.id, "staged patch was superseded before acknowledgement")?;
                }
                false
            }
            Pending::Rejected { id, error } => {
                self.reject(id, error)?;
                false
            }
        };
        if let Some(Pending::Staged { patch, .. }) = self.pending.take() && commit {
            self.active = Some(patch);
        }
        Ok(())
    }

    fn startup_patch(&self, path: &Path) -> Result<AppliedPatch, String> {
        let proof = if path == self.directory.join("victory_hot.dll") {
            read_control_file(&self.directory.join("initial-patch.txt")).map_err(|error| error.to_string())?
        } else {
            None
        };
        let (hash, requirements) = match proof.as_deref() {
            Some(text) => {
                let (hash, requirements) = parse_initial(text, &self.token)?;
                (Some(hash), requirements)
            }
            None => (None, Vec::new()),
        };
        let image = load(path, Some(&self.directory), hash, &requirements)
            .map_err(|error| match error { Settled(reason) | Retry(reason) => reason })?;
        Ok(AppliedPatch {
            id: "startup".to_owned(), image,
            requirements: requirements.into_iter().map(|(name, value)| (name.to_owned(), value.to_owned())).collect(),
        })
    }

    fn initialize(&mut self, watched: &Path) {
        self.initialized = true;
        let initial = match watched.try_exists() {
            Ok(true) => Some(watched.to_owned()),
            Ok(false) => std::env::current_exe().ok().map(|exe| exe.with_file_name("victory_hot.dll")).filter(|file| file.is_file()),
            Err(error) => {
                log(&format!("victory-hot: initial image {} not accessible: {error}", watched.display()));
                None
            }
        };
        if let Some(path) = initial {
            match self.startup_patch(&path) {
                Ok(patch) => self.pending = Some(Pending::Staged { patch, startup: true }),
                Err(error) => log(&format!("victory-hot: initial image {} not staged: {error}", path.display())),
            }
        }
    }

    fn poll(&mut self, watched: &Path) -> io::Result<()> {
        if !self.advertised {
            std::fs::create_dir_all(&self.directory)?;
            self.write("hot-capabilities.txt", &format!("{}identity={IDENTITY:016x}\n", self.header()))?;
            self.advertised = true;
        }
        // A managed session stages only the startup image and explicit requests.
        if !self.initialized {
            self.initialize(watched);
        }
        if self.pending.is_some() {
            return self.finish_pending(victory_gpu::hot::active_generation());
        }
        let path = self.directory.join("patch-request.txt");
        let Ok(Some(text)) = read_control_file(&path) else { return Ok(()) };
        let Some((id, request)) = parse_request(&text, &self.token) else { return Ok(()) };
        if self.seen.contains(id) { return Ok(()); }
        let result = if self.seen.len() >= 4096 {
            Err("request limit reached; restart the runtime".to_owned())
        } else {
            self.seen.insert(id.to_owned());
            request.and_then(|request| {
                load(request.image, Some(&self.directory), Some(request.hash), &request.requirements)
                    .map(|image| AppliedPatch {
                        id: id.to_owned(), image,
                        requirements: request.requirements.into_iter().map(|(name, value)| (name.to_owned(), value.to_owned())).collect(),
                    })
                    .map_err(|error| match error { Settled(reason) | Retry(reason) => reason })
            })
        };
        self.pending = Some(match result {
            Ok(patch) => Pending::Staged { patch, startup: false },
            Err(error) => Pending::Rejected { id: id.to_owned(), error },
        });
        self.finish_pending(victory_gpu::hot::active_generation())
    }
}

struct Request<'a> {
    image: &'a Path,
    hash: &'a str,
    requirements: Vec<(&'a str, &'a str)>,
}

fn read_control_file(path: &Path) -> io::Result<Option<String>> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut text = String::new();
    file.take(65537).read_to_string(&mut text)?;
    if text.len() > 65536 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "hot control file exceeds 64 KiB"));
    }
    Ok(Some(text))
}

type Fields<'a> = std::collections::BTreeMap<&'a str, &'a str>;

fn valid_sha256(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn parse_requirements(fields: Fields<'_>) -> Result<Vec<(&str, &str)>, String> {
    let mut requirements = Vec::new();
    for (key, value) in fields {
        let Some(name) = key.strip_prefix("require:") else { return Err("unknown patch request field".to_owned()) };
        let valid_name = name.strip_prefix("VICTORY_").is_some_and(|tail| {
            !tail.is_empty() && tail.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        });
        if !valid_name || value.contains(['\r', '\n', '\0']) {
            return Err("invalid required runtime setting".to_owned());
        }
        requirements.push((name, value));
    }
    Ok(requirements)
}

fn parse_initial<'a>(text: &'a str, token: &str) -> Result<(&'a str, Vec<(&'a str, &'a str)>), String> {
    let mut fields = Fields::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { return Err("invalid initial patch proof".to_owned()) };
        if fields.insert(key, value).is_some() {
            return Err("duplicate initial patch proof field".to_owned());
        }
    }
    if fields.remove("schema") != Some("1") || fields.remove("token") != Some(token) {
        return Err("initial patch proof belongs to a different session or schema".to_owned());
    }
    let hash = fields.remove("sha256").filter(|hash| valid_sha256(hash))
        .ok_or_else(|| "invalid initial patch SHA-256".to_owned())?;
    Ok((hash, parse_requirements(fields)?))
}

fn parse_request<'a>(text: &'a str, token: &str) -> Option<(&'a str, Result<Request<'a>, String>)> {
    let mut fields = Fields::new();
    let mut malformed = false;
    for line in text.lines() {
        if let Some((key, value)) = line.split_once('=') {
            if fields.insert(key, value).is_some() {
                if matches!(key, "id" | "token") { return None; }
                malformed = true;
            }
        } else {
            malformed = true;
        }
    }
    let &id = fields.get("id")?;
    if !valid_id(id) || fields.get("token") != Some(&token) { return None; }
    let result = (|| {
        if malformed || fields.remove("schema") != Some("1") { return Err("invalid patch request schema".to_owned()); }
        fields.remove("id");
        fields.remove("token");
        let (Some(image), Some(hash)) = (fields.remove("image"), fields.remove("sha256")) else {
            return Err("missing image or SHA-256".to_owned());
        };
        let image = Path::new(image);
        if !valid_sha256(hash) || !image.is_absolute() {
            return Err("invalid image path or SHA-256".to_owned());
        }
        Ok(Request { image, hash, requirements: parse_requirements(fields)? })
    })();
    Some((id, result))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// CNG is part of Windows. The launcher verifies the package and the runtime verifies
// its private snapshot again before native initialization can execute.
fn sha256(bytes: &[u8]) -> Result<String, String> {
    use std::ffi::c_void;
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptOpenAlgorithmProvider(handle: *mut *mut c_void, name: *const u16, provider: *const u16, flags: u32) -> i32;
        fn BCryptCloseAlgorithmProvider(handle: *mut c_void, flags: u32) -> i32;
        fn BCryptCreateHash(provider: *mut c_void, hash: *mut *mut c_void, object: *mut u8, object_len: u32, secret: *mut u8, secret_len: u32, flags: u32) -> i32;
        fn BCryptHashData(hash: *mut c_void, input: *const u8, len: u32, flags: u32) -> i32;
        fn BCryptFinishHash(hash: *mut c_void, output: *mut u8, len: u32, flags: u32) -> i32;
        fn BCryptDestroyHash(hash: *mut c_void) -> i32;
    }
    let len = u32::try_from(bytes.len()).map_err(|_| "patch image exceeds CNG input limit")?;
    let mut algorithm = std::ptr::null_mut();
    let mut hash = std::ptr::null_mut();
    let name: Vec<u16> = "SHA256\0".encode_utf16().collect();
    let mut digest = [0u8; 32];
    // SAFETY: pointers and lengths refer to live buffers; every acquired CNG handle is closed.
    let status = unsafe {
        let mut status = BCryptOpenAlgorithmProvider(&mut algorithm, name.as_ptr(), std::ptr::null(), 0);
        if status >= 0 { status = BCryptCreateHash(algorithm, &mut hash, std::ptr::null_mut(), 0, std::ptr::null_mut(), 0, 0); }
        if status >= 0 { status = BCryptHashData(hash, bytes.as_ptr(), len, 0); }
        if status >= 0 { status = BCryptFinishHash(hash, digest.as_mut_ptr(), 32, 0); }
        if !hash.is_null() { BCryptDestroyHash(hash); }
        if !algorithm.is_null() { BCryptCloseAlgorithmProvider(algorithm, 0); }
        status
    };
    if status < 0 { return Err(format!("SHA-256 failed with CNG status {status:#x}")); }
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

trait WideNul {
    fn encode_wide_nul(&self) -> Vec<u16>;
}

impl WideNul for std::ffi::OsStr {
    fn encode_wide_nul(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().chain(Some(0)).collect()
    }
}
