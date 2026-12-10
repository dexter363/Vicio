//! Every pipeline the title has ever created, kept on disk
//! (`VICTORY_PIPELINE_BOOK=1`), and their host pipelines made ahead of a run
//! (`victory warm`), so that the driver's own cache on disk has them before
//! a draw asks for one.
//!
//! The title creates 84,000 pipelines while it loads and draws with some
//! 2,000 of them; which ones is known from earlier runs (`library`), and
//! those are made during loading. One met for the first time (a place never
//! seen, or everything after a change of the translator or of the driver) is
//! compiled when a draw wants it. Making all of them in the running title
//! (`VICTORY_EARLY_ALL=1`) ended it inside the driver's compiler; made here,
//! a compiler that crashes or hangs ends a child process, costs that pipeline
//! alone and is named in `warm-bad.txt`.
//!
//! Two files beside the library, both only ever added to (a torn end is cut
//! off): `known-shaders.bin` (stage, hash, length, container) and
//! `known-pipelines.bin` (length, then the key, the shaders' stages and
//! hashes, and the graphics state). They hold the title's own code: they stay
//! in the cache folder.

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::PCSTR;

use super::Shader;
use super::host::{GraphicsState, HostPipeline};

const SHADERS: &str = "known-shaders.bin";
const PIPELINES: &str = "known-pipelines.bin";
/// Stages by their number in the files.
const STAGES: [&str; 8] =
    ["vertex", "pixel", "domain", "hull", "geometry", "compute", "amplification", "mesh"];

/// `VICTORY_PIPELINE_BOOK=1`: the pipelines the title creates are kept.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PIPELINE_BOOK").is_some_and(|v| v == "1"))
}

struct Book {
    dir: PathBuf,
    keys: HashSet<[u8; 16]>,
    shaders: HashSet<[u8; 32]>,
    /// Not yet written: shaders, then pipelines.
    new: [Vec<u8>; 2],
    added: usize,
}

static BOOK: OnceLock<Option<Mutex<Book>>> = OnceLock::new();

fn book() -> Option<&'static Mutex<Book>> {
    BOOK.get_or_init(|| {
        let dir = super::library::folder().filter(|_| on())?;
        std::fs::create_dir_all(&dir).ok()?;
        if let Err(error) = claim_writer(&dir) {
            tracing::warn!(error = %error, "pipeline cache has another writer; title pipelines are not recorded");
            return None;
        }
        let mut keys = HashSet::new();
        let mut shaders = HashSet::new();
        let ends = [
            walk_shaders(&dir, |_, hash, _, _| drop(shaders.insert(hash))),
            walk_pipelines(&dir, |_, bytes| {
                keys.extend(bytes.first_chunk::<16>().copied());
            }),
        ];
        for (file, end) in [SHADERS, PIPELINES].iter().zip(ends) {
            let path = dir.join(file);
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > end)
                && let Ok(f) = std::fs::OpenOptions::new().write(true).open(&path)
            {
                let _ = f.set_len(end);
            }
        }
        tracing::info!(pipelines = keys.len(), shaders = shaders.len(), "title pipelines known from earlier runs");
        let spawned = std::thread::Builder::new().name("victory-known".into()).spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                flush();
            }
        });
        spawned.ok()?;
        Some(Mutex::new(Book { dir, keys, shaders, new: Default::default(), added: 0 }))
    })
    .as_ref()
}

/// The title created a pipeline.
pub(super) fn note(key: &str, shaders: &[Arc<Shader>], graphics: Option<&GraphicsState>) {
    let Some(book) = book() else { return };
    let mut id = [0u8; 16];
    for (at, b) in id.iter_mut().enumerate() {
        *b = key.get(2 * at..2 * at + 2).and_then(|x| u8::from_str_radix(x, 16).ok()).unwrap_or(0);
    }
    let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
    if shaders.is_empty() || !book.keys.insert(id) {
        return;
    }
    let mut entry = id.to_vec();
    entry.push(shaders.len() as u8);
    for s in shaders {
        let hash = *blake3::hash(&s.container).as_bytes();
        let stage = STAGES.iter().position(|&x| x == s.stage).unwrap_or(0) as u8;
        entry.push(stage);
        entry.extend(hash);
        if book.shaders.insert(hash) {
            let new = &mut book.new[0];
            new.push(stage);
            new.extend(hash);
            new.extend((s.container.len() as u32).to_le_bytes());
            new.extend(&s.container);
        }
    }
    entry.push(u8::from(graphics.is_some()));
    if let Some(g) = graphics {
        g.put(&mut entry);
    }
    book.new[1].extend((entry.len() as u32).to_le_bytes());
    book.new[1].extend(entry);
    book.added += 1;
}

/// Writes what was noted.
fn flush() {
    let Some(Some(book)) = BOOK.get() else { return };
    let (dir, new, added) = {
        let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
        if book.added == 0 {
            return;
        }
        (book.dir.clone(), std::mem::take(&mut book.new), std::mem::take(&mut book.added))
    };
    for (file, bytes) in [SHADERS, PIPELINES].iter().zip(&new) {
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(file))
            .and_then(|mut f| f.write_all(bytes));
        if let Err(e) = written {
            tracing::warn!(error = %e, file, "title pipelines not written down");
            return;
        }
    }
    tracing::info!(pipelines = added, "title pipelines written down");
}

/// Calls `f` with each container's stage, hash, place and length; where the
/// last whole one ends.
fn walk_shaders(dir: &Path, f: impl FnMut(u8, [u8; 32], u64, u32)) -> u64 {
    std::fs::File::open(dir.join(SHADERS))
        .map(|file| scan_shaders(file, f).unwrap_or_else(|(end, _)| end))
        .unwrap_or_default()
}

fn scan_shaders(file: std::fs::File, mut f: impl FnMut(u8, [u8; 32], u64, u32)) -> Result<u64, (u64, io::Error)> {
    let len = file.metadata().map_err(|error| (0, error))?.len();
    let mut file = std::io::BufReader::new(file);
    let mut at = 0;
    let mut head = [0u8; 37];
    loop {
        match file.read_exact(&mut head) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(error) => return Err((at, error)),
        }
        let size = u32::from_le_bytes([head[33], head[34], head[35], head[36]]);
        if at + 37 + u64::from(size) > len {
            break;
        }
        file.seek_relative(i64::from(size)).map_err(|error| (at, error))?;
        let mut hash = [0; 32];
        hash.copy_from_slice(&head[1..33]);
        f(head[0], hash, at + 37, size);
        at += 37 + u64::from(size);
    }
    Ok(at)
}


/// Calls `f` with each pipeline's number and entry; where the last whole one
/// ends.
fn walk_pipelines(dir: &Path, mut f: impl FnMut(usize, &[u8])) -> u64 {
    let bytes = std::fs::read(dir.join(PIPELINES)).unwrap_or_default();
    walk_pipeline_bytes(&bytes, |n, _, entry| f(n, entry))
}

fn walk_pipeline_bytes(bytes: &[u8], mut f: impl FnMut(usize, usize, &[u8])) -> u64 {
    let (mut at, mut n) = (0, 0);
    while let Some(head) = bytes.get(at..at + 4) {
        let size = u32::from_le_bytes(head.try_into().unwrap()) as usize;
        let start = at + 4;
        let Some(entry) = bytes.get(start..start + size) else { break };
        f(n, start, entry);
        (at, n) = (start + size, n + 1);
    }
    at as u64
}


/// How many pipelines are known in `dir`.
pub fn count(dir: &Path) -> usize {
    let mut n = 0;
    walk_pipelines(dir, |_, _| n += 1);
    n
}

/// The key of each pipeline known in `dir`, as the early list has it.
pub fn keys(dir: &Path) -> Vec<String> {
    let mut all = Vec::new();
    walk_pipelines(dir, |_, e| {
        all.push(e.get(..16).unwrap_or_default().iter().map(|b| format!("{b:02x}")).collect());
    });
    all
}

/// What a driver's cached pipelines depend on besides the title's: the
/// translator with its settings, and the driver.
pub fn fingerprint() -> String {
    let mut h = blake3::Hasher::new();
    h.update(&crate::shader_cache::translation());
    if let Some(host) = crate::host::host() {
        h.update(&host.driver().to_le_bytes());
    }
    h.finalize().to_hex()[..16].to_owned()
}

/// What a driver's cached pipelines depend on besides what is in each of them
/// (its name, [`names`]): the driver. Not the translator: a pipeline whose
/// translated code a change of the translator or its settings left as it was
/// keeps its name, and the driver keeps it by what is in it.
pub fn made_for() -> String {

    let mut h = blake3::Hasher::new();
    h.update(b"by name\n");
    if let Some(host) = crate::host::host() {
        h.update(&host.driver().to_le_bytes());
    }

    h.finalize().to_hex()[..16].to_owned()
}

/// The library name of each pipeline of `which` (numbers in the file), in that
/// order, as this process makes it (`HostPipeline::name_of`). `None` where it has
/// no host pipeline here. Named on `threads` threads; nothing is compiled.
pub fn names(dir: &Path, which: &[usize], threads: usize) -> Vec<Option<String>> {

    let mut places = HashMap::new();
    walk_shaders(dir, |_, hash, at, len| {
        places.insert(hash, (at, len));
    });
    let wanted: HashMap<usize, usize> = which.iter().enumerate().map(|(i, &n)| (n, i)).collect();
    let mut entries = vec![Vec::new(); which.len()];
    walk_pipelines(dir, |n, bytes| {
        if let Some(&i) = wanted.get(&n) {
            entries[i] = bytes.to_vec();
        }
    });

    let threads = threads.clamp(1, which.len().max(1));
    let (places, entries) = (&places, &entries);
    let mut named = vec![None; which.len()];
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|t| {
                s.spawn(move || {
                    let Ok(mut file) = std::fs::File::open(dir.join(SHADERS)) else { return Vec::new() };
                    let mut read = |hash: &[u8; 32]| {
                        let &(at, len) = places.get(hash)?;
                        let mut bytes = vec![0; len as usize];
                        file.seek(SeekFrom::Start(at)).ok()?;
                        file.read_exact(&mut bytes).ok()?;
                        Some(bytes)
                    };
                    (t..entries.len())
                        .step_by(threads)
                        .map(|i| {
                            let name = parse(&entries[i], &mut read)
                                .and_then(|(shaders, g)| HostPipeline::name_of(&shaders, g.as_deref()));
                            (i, name)
                        })
                        .collect()
                })
            })
            .collect();
        for worker in workers {
            for (i, name) in worker.join().unwrap_or_default() {
                named[i] = name;
            }
        }
    });

    named
}

fn pipeline_key(entry: &[u8]) -> String {
    entry.get(..16).unwrap_or_default().iter().map(|b| format!("{b:02x}")).collect()
}

/// Snapshot of the pipeline book and the shader offsets it references.
/// Workers verify the selected bytes at those offsets, so appends can coexist
/// with a warm run without silently accepting a rewritten entry.
pub struct BookSnapshot {
    pipelines: Vec<u8>,
    entries: Vec<(usize, usize)>,
    shaders: HashMap<[u8; 32], FileSpan>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileSpan {
    offset: u64,
    size: u32,
}

impl FileSpan {
    fn write(self, out: &mut impl Write) -> io::Result<()> {
        out.write_all(&self.offset.to_le_bytes())?;
        out.write_all(&self.size.to_le_bytes())
    }

    fn read(input: &mut impl Read) -> io::Result<Self> {
        Ok(Self {
            offset: u64::from_le_bytes(read_bytes(input)?),
            size: u32::from_le_bytes(read_bytes(input)?),
        })
    }

    fn bytes(self, file: &mut (impl Read + Seek), file_len: u64, hash: &[u8; 32]) -> io::Result<Vec<u8>> {
        let size = u64::from(self.size);
        if self.offset.checked_add(size).is_none_or(|end| end > file_len) {
            return Err(invalid_book("warm batch record is outside the book"));
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        Read::take(file, size).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size || blake3::hash(&bytes).as_bytes() != hash {
            return Err(invalid_book("warm batch record changed in the book"));
        }
        Ok(bytes)
    }
}

fn invalid_book(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_bytes<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

impl BookSnapshot {
    pub fn open(dir: &Path) -> io::Result<Self> {
        let pipelines = match std::fs::read(dir.join(PIPELINES)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        let mut entries = Vec::new();
        walk_pipeline_bytes(&pipelines, |_, at, entry| entries.push((at, entry.len())));
        let mut shaders = HashMap::new();
        if !entries.is_empty() {
            match std::fs::File::open(dir.join(SHADERS)) {
                Ok(file) => {
                    scan_shaders(file, |_, hash, offset, size| {
                        shaders.insert(hash, FileSpan { offset, size });
                    }).map_err(|(_, error)| error)?;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(Self { pipelines, entries, shaders })
    }

    fn entry(&self, n: usize) -> Option<&[u8]> {
        let &(at, len) = self.entries.get(n)?;
        Some(&self.pipelines[at..at + len])
    }

    pub fn keys(&self) -> Vec<String> {
        self.entries.iter().map(|&(at, len)| pipeline_key(&self.pipelines[at..at + len])).collect()
    }

    pub fn batch(&self, which: &[usize]) -> io::Result<WarmBatch> {
        if which.is_empty() || which.len() > WARM_BATCH_LIMIT {
            return Err(invalid_book("invalid number of pipelines in warm batch"));
        }
        let mut entries = Vec::with_capacity(which.len());
        let mut shaders = HashMap::new();
        let mut seen = HashSet::new();
        for &n in which {
            let &(at, len) = self.entries.get(n).ok_or_else(|| invalid_book("unknown warm batch pipeline"))?;
            if !seen.insert(n) {
                return Err(invalid_book("duplicate warm batch pipeline"));
            }
            let entry = &self.pipelines[at..at + len];
            entries.push((n, FileSpan { offset: at as u64, size: len as u32 }, *blake3::hash(entry).as_bytes()));
            let (stages, _) = checked_stages(entry)?;
            {
                for (_, hash) in stages {
                    let &span = self.shaders.get(&hash).ok_or_else(|| invalid_book("warm batch references a missing shader"))?;
                    shaders.insert(hash, span);
                }
            }
        }
        Ok(WarmBatch { entries, shaders })
    }

    /// Compute names for this snapshot without creating host pipelines.
    pub fn names(&self, dir: &Path, which: &[usize], threads: usize) -> Vec<Option<String>> {
        let threads = threads.clamp(1, which.len().max(1));
        let mut named = vec![None; which.len()];
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads).map(|t| scope.spawn(move || {
                let Ok(mut file) = std::fs::File::open(dir.join(SHADERS)) else { return Vec::new() };
                let Ok(len) = file.metadata().map(|meta| meta.len()) else { return Vec::new() };
                let mut read = |hash: &[u8; 32]| self.shaders.get(hash)?.bytes(&mut file, len, hash).ok();
                (t..which.len()).step_by(threads).map(|i| {
                    let name = self.entry(which[i]).and_then(|entry| parse(entry, &mut read))
                        .and_then(|(shaders, graphics)| HostPipeline::name_of(&shaders, graphics.as_deref()));
                    (i, name)
                }).collect()
            })).collect();
            for worker in workers {
                for (i, name) in worker.join().unwrap_or_default() {
                    named[i] = name;
                }
            }
        });
        named
    }
}

/// Pipelines one compiler process may handle before its memory is reclaimed.
pub const WARM_BATCH_LIMIT: usize = 40;
const BATCH_MAGIC: &[u8; 8] = b"VDWARM01";

pub struct WarmBatch {
    entries: Vec<(usize, FileSpan, [u8; 32])>,
    shaders: HashMap<[u8; 32], FileSpan>,
}

struct BatchData {
    entries: Vec<(usize, Vec<u8>)>,
    shaders: HashMap<[u8; 32], Vec<u8>>,
}

impl WarmBatch {
    pub fn write(&self, mut out: impl Write) -> io::Result<()> {
        out.write_all(BATCH_MAGIC)?;
        out.write_all(&(self.entries.len() as u32).to_le_bytes())?;
        out.write_all(&(self.shaders.len() as u32).to_le_bytes())?;
        for (n, span, hash) in &self.entries {
            out.write_all(&(*n as u64).to_le_bytes())?;
            span.write(&mut out)?;
            out.write_all(hash)?;
        }
        for (hash, span) in &self.shaders {
            out.write_all(hash)?;
            span.write(&mut out)?;
        }
        out.flush()
    }

    pub fn read(mut input: impl Read) -> io::Result<Self> {
        if &read_bytes::<8>(&mut input)? != BATCH_MAGIC {
            return Err(invalid_book("unsupported warm batch format"));
        }
        let count = u32::from_le_bytes(read_bytes(&mut input)?) as usize;
        let shader_count = u32::from_le_bytes(read_bytes(&mut input)?) as usize;
        if count == 0 || count > WARM_BATCH_LIMIT || shader_count > count * usize::from(u8::MAX) {
            return Err(invalid_book("invalid warm batch counts"));
        }
        let mut seen = HashSet::new();
        let mut entries = Vec::with_capacity(count);
        let mut shaders = HashMap::with_capacity(shader_count);
        for _ in 0..count {
            let n = usize::try_from(u64::from_le_bytes(read_bytes(&mut input)?))
                .map_err(|_| invalid_book("invalid warm batch pipeline number"))?;
            if !seen.insert(n) {
                return Err(invalid_book("duplicate warm batch pipeline"));
            }
            entries.push((n, FileSpan::read(&mut input)?, read_bytes(&mut input)?));
        }
        for _ in 0..shader_count {
            let hash = read_bytes(&mut input)?;
            let span = FileSpan::read(&mut input)?;
            if shaders.insert(hash, span).is_some() {
                return Err(invalid_book("duplicate warm batch shader"));
            }
        }
        if input.read(&mut [0])? != 0 {
            return Err(invalid_book("unexpected data after warm batch"));
        }
        Ok(Self { entries, shaders })
    }

    fn selected(&self, dir: &Path) -> io::Result<BatchData> {
        let mut pipeline_file = std::fs::File::open(dir.join(PIPELINES))?;
        let pipeline_len = pipeline_file.metadata()?.len();
        let mut shader_file = if self.shaders.is_empty() {
            None
        } else {
            let file = std::fs::File::open(dir.join(SHADERS))?;
            let len = file.metadata()?.len();
            Some((file, len))
        };
        self.selected_from(&mut pipeline_file, pipeline_len, shader_file.as_mut().map(|(file, len)| (file, *len)))
    }

    fn selected_from<R: Read + Seek>(
        &self,
        pipeline_file: &mut R,
        pipeline_len: u64,
        shader_file: Option<(&mut R, u64)>,
    ) -> io::Result<BatchData> {
        let entries = self.entries.iter().map(|&(n, span, hash)| {
            Ok((n, span.bytes(pipeline_file, pipeline_len, &hash)?))
        }).collect::<io::Result<Vec<_>>>()?;
        let mut shaders = HashMap::with_capacity(self.shaders.len());
        if let Some((file, len)) = shader_file {
            for (&hash, &span) in &self.shaders {
                shaders.insert(hash, span.bytes(file, len, &hash)?);
            }
        } else if !self.shaders.is_empty() {
            return Err(invalid_book("warm batch has no shader reader"));
        }
        for (_, entry) in &entries {
            let (mut stages, _) = checked_stages(entry)?;
            if stages.any(|(_, hash)| !shaders.contains_key(&hash)) {
                return Err(invalid_book("warm batch references a missing shader"));
            }
        }
        Ok(BatchData { entries, shaders })
    }

    pub fn make(&self, dir: &Path, mut each: impl FnMut(usize, Option<(f64, bool)>)) -> io::Result<()> {
        let BatchData { entries, shaders } = self.selected(dir)?;
        let mut read = |hash: &[u8; 32]| shaders.get(hash).cloned();
        for (n, entry) in entries {
            make_entry(n, &entry, &mut read, &mut each);
        }
        Ok(())
    }
}


/// Own the cache's books and warm receipts for this process's lifetime.
/// Read-only compiler children use the parent's verified assignments instead.
pub fn claim_writer(dir: &Path) -> io::Result<()> {
    super::library::claim_writer(dir)
}

/// The translations of earlier runs are in `dir` (the pipeline library is
/// not used: what is made here is the driver's to keep).
pub fn use_translations(dir: PathBuf) {
    crate::shader_cache::use_shader_cache(dir);
}

/// The translations and the host pipeline library of a run are in the cache
/// folder `shaders`'s neighbours: what [`make`] makes from now on is stored in
/// that library (`victory preload`), which the runs load at their start.
pub fn use_library(shaders: PathBuf) {
    super::library::use_pipeline_cache(shaders.with_file_name("pipelines"));
    crate::shader_cache::use_shader_cache(shaders);
}

/// Writes the library [`use_library`] filled.
pub fn keep_library() {
    super::library::save(true);
}

/// Asks for a save of the library at most every 20 s, so a stopped precache keeps what it made.
pub fn keep_library_soon() {
    super::library::save_soon();
}

/// Makes the host pipelines of those of `which` (numbers in the file) and
/// lets each go again: the driver's cache on disk keeps them. `each` is told
/// the number before, and what came of it after: milliseconds and whether
/// there is one.
pub fn make(dir: &Path, which: &[usize], mut each: impl FnMut(usize, Option<(f64, bool)>)) {
    let books = Books::open(dir, which);
    let Some(mut file) = books.reader() else { return };
    for &n in which {
        if !books.has(n) {
            continue;
        }
        each(n, None);
        let began = std::time::Instant::now();
        let made = books.make(&mut file, n);
        each(n, Some((began.elapsed().as_secs_f64() * 1e3, made)));
    }
}

/// The books read once for many workers: where each shader lies in the shader
/// book, and the entries of the wanted pipelines. Each worker reads shaders
/// through its own [`Books::reader`].
pub struct Books {
    shaders: std::path::PathBuf,
    places: HashMap<[u8; 32], (u8, u64, u32)>,
    entries: HashMap<usize, Vec<u8>>,
}

impl Books {
    pub fn open(dir: &Path, which: &[usize]) -> Books {

        let mut places = HashMap::new();
        walk_shaders(dir, |stage, hash, at, len| drop(places.insert(hash, (stage, at, len))));
        let wanted: HashSet<usize> = which.iter().copied().collect();
        let mut entries = HashMap::new();
        walk_pipelines(dir, |n, bytes| {
            if wanted.contains(&n) {
                entries.insert(n, bytes.to_vec());
            }
        });
        Books { shaders: dir.join(SHADERS), places, entries }
    }

    pub fn has(&self, n: usize) -> bool {
        self.entries.contains_key(&n)
    }

    pub fn reader(&self) -> Option<std::fs::File> {
        std::fs::File::open(&self.shaders).ok()
    }

    /// Makes pipeline `n` and lets it go again; whether there is one.
    pub fn make(&self, file: &mut std::fs::File, n: usize) -> bool {

        let Some(entry) = self.entries.get(&n) else { return false };
        let mut read = |hash: &[u8; 32]| {
            let &(_, at, len) = self.places.get(hash)?;
            let mut bytes = vec![0; len as usize];
            file.seek(SeekFrom::Start(at)).ok()?;
            file.read_exact(&mut bytes).ok()?;
            Some(bytes)
        };
        parse(entry, &mut read)
            .and_then(|(shaders, g)| HostPipeline::new(&shaders, g.as_deref()))
            .is_some()
    }
}

fn make_entry(
    n: usize,
    entry: &[u8],
    read: &mut impl FnMut(&[u8; 32]) -> Option<Vec<u8>>,
    each: &mut impl FnMut(usize, Option<(f64, bool)>),
) {
    each(n, None);
    let began = std::time::Instant::now();
    let made = parse(entry, read)
        .and_then(|(shaders, graphics)| HostPipeline::new(&shaders, graphics.as_deref()))
        .is_some();
    each(n, Some((began.elapsed().as_secs_f64() * 1e3, made)));
}

fn shader_stages(entry: &[u8]) -> Option<(impl Iterator<Item = (u8, [u8; 32])> + '_, &[u8])> {
    let (&count, rest) = entry.get(16..)?.split_first()?;
    let (stages, rest) = rest.split_at_checked(usize::from(count) * 33)?;
    Some((stages.chunks_exact(33).map(|stage| (stage[0], stage[1..].try_into().unwrap())), rest))
}

fn checked_stages(entry: &[u8]) -> io::Result<(impl Iterator<Item = (u8, [u8; 32])> + '_, &[u8])> {
    let (stages, rest) = shader_stages(entry).ok_or_else(|| invalid_book("incomplete warm pipeline descriptor"))?;
    for (stage, _) in stages {
        if usize::from(stage) >= STAGES.len() {
            return Err(invalid_book("invalid warm pipeline shader stage"));
        }
    }
    match rest.split_first() {
        Some((&0, [])) => {}
        Some((&1, state)) if GraphicsState::get(state).is_some() => {}
        _ => return Err(invalid_book("invalid warm pipeline graphics state")),
    }
    Ok(shader_stages(entry).expect("validated shader stages"))
}

#[allow(clippy::type_complexity)]
fn parse(
    entry: &[u8],
    read: &mut impl FnMut(&[u8; 32]) -> Option<Vec<u8>>,
) -> Option<(Vec<Arc<Shader>>, Option<Box<GraphicsState>>)> {
    let mut rest = entry.get(16..)?;
    let (&count, after) = rest.split_first()?;
    rest = after;
    let mut shaders = Vec::new();
    for _ in 0..count {
        let (head, after) = rest.split_first_chunk::<33>()?;
        rest = after;
        let mut hash = [0; 32];
        hash.copy_from_slice(&head[1..]);
        shaders.push(super::shader(STAGES.get(usize::from(head[0]))?, &read(&hash)?));
    }
    let (&graphics, rest) = rest.split_first()?;
    let g = match graphics {
        0 => None,
        _ => Some(Box::new(GraphicsState::get(rest)?)),
    };
    Some((shaders, g))
}

/// Calls `$f` with each number of a graphics state but its input elements',
/// as a place of 32 bits, in one order.
macro_rules! numbers {
    ($g:expr, $f:ident) => {{
        $f!($g.blend.AlphaToCoverageEnable.0);
        $f!($g.blend.IndependentBlendEnable.0);
        for t in &mut $g.blend.RenderTarget {
            $f!(t.BlendEnable.0);
            $f!(t.LogicOpEnable.0);
            $f!(t.SrcBlend.0);
            $f!(t.DestBlend.0);
            $f!(t.BlendOp.0);
            $f!(t.SrcBlendAlpha.0);
            $f!(t.DestBlendAlpha.0);
            $f!(t.BlendOpAlpha.0);
            $f!(t.LogicOp.0);
            $f!(t.RenderTargetWriteMask);
        }
        $f!($g.sample_mask);
        $f!($g.rasterizer.FillMode.0);
        $f!($g.rasterizer.CullMode.0);
        $f!($g.rasterizer.FrontCounterClockwise.0);
        $f!($g.rasterizer.DepthBias);
        $f!($g.rasterizer.DepthClipEnable.0);
        $f!($g.rasterizer.MultisampleEnable.0);
        $f!($g.rasterizer.AntialiasedLineEnable.0);
        $f!($g.rasterizer.ForcedSampleCount);
        $f!($g.rasterizer.ConservativeRaster.0);
        $f!($g.depth.DepthEnable.0);
        $f!($g.depth.DepthWriteMask.0);
        $f!($g.depth.DepthFunc.0);
        $f!($g.depth.StencilEnable.0);
        $f!($g.depth.StencilReadMask);
        $f!($g.depth.StencilWriteMask);
        for face in [&mut $g.depth.FrontFace, &mut $g.depth.BackFace] {
            $f!(face.StencilFailOp.0);
            $f!(face.StencilDepthFailOp.0);
            $f!(face.StencilPassOp.0);
            $f!(face.StencilFunc.0);
        }
        $f!($g.strip_cut.0);
        $f!($g.topology.0);
        $f!($g.targets.NumRenderTargets);
        for format in &mut $g.targets.RTFormats {
            $f!(format.0);
        }
        $f!($g.depth_format.0);
        $f!($g.samples.Count);
        $f!($g.samples.Quality);
    }};
}

impl GraphicsState {
    /// The state as bytes.
    fn put(&self, out: &mut Vec<u8>) {
        out.push(u8::from(self.depth_bounds));
        for f in [self.rasterizer.DepthBiasClamp, self.rasterizer.SlopeScaledDepthBias] {
            out.extend(f.to_le_bytes());
        }
        let mut plain = GraphicsState {
            blend: self.blend,
            sample_mask: self.sample_mask,
            rasterizer: self.rasterizer,
            depth: self.depth,
            strip_cut: self.strip_cut,
            topology: self.topology,
            targets: self.targets,
            depth_format: self.depth_format,
            samples: self.samples,
            ..Default::default()
        };
        macro_rules! write {
            ($x:expr) => {
                out.extend(($x as u32).to_le_bytes())
            };
        }
        numbers!(plain, write);
        out.push(self.inputs.len() as u8);
        for (e, name) in self.inputs.iter().zip(&self.names) {
            let name = name.as_bytes();
            out.push(name.len() as u8);
            out.extend(name);
            for v in [
                e.SemanticIndex,
                e.Format.0 as u32,
                e.InputSlot,
                e.AlignedByteOffset,
                e.InputSlotClass.0 as u32,
                e.InstanceDataStepRate,
            ] {
                out.extend(v.to_le_bytes());
            }
        }
    }

    fn get(bytes: &[u8]) -> Option<GraphicsState> {
        let mut g = GraphicsState::default();
        let (&bounds, mut rest) = bytes.split_first()?;
        g.depth_bounds = bounds != 0;
        let mut next = || {
            let (head, after) = rest.split_first_chunk::<4>()?;
            rest = after;
            Some(u32::from_le_bytes(*head))
        };
        g.rasterizer.DepthBiasClamp = f32::from_bits(next()?);
        g.rasterizer.SlopeScaledDepthBias = f32::from_bits(next()?);
        macro_rules! read {
            ($x:expr) => {
                $x = next()? as _
            };
        }
        numbers!(g, read);
        let (&count, mut rest) = rest.split_first()?;
        let mut elements = Vec::new();
        for _ in 0..count {
            let (&len, after) = rest.split_first()?;
            let (name, after) = after.split_at_checked(usize::from(len))?;
            let (numbers, after) = after.split_first_chunk::<24>()?;
            rest = after;
            let mut v = [0u32; 6];
            for (v, b) in v.iter_mut().zip(numbers.chunks_exact(4)) {
                *v = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
            elements.push((CString::new(name).ok()?, v));
        }
        g.names = elements.iter().map(|e| e.0.clone()).collect();
        g.inputs = g
            .names
            .iter()
            .zip(&elements)
            .map(|(name, (_, v))| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr().cast()),
                SemanticIndex: v[0],
                Format: DXGI_FORMAT(v[1] as i32),
                InputSlot: v[2],
                AlignedByteOffset: v[3],
                InputSlotClass: D3D12_INPUT_CLASSIFICATION(v[4] as i32),
                InstanceDataStepRate: v[5],
            })
            .collect();
        Some(g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_shader(dir: &Path, bytes: &[u8]) -> [u8; 32] {
        let hash = *blake3::hash(bytes).as_bytes();
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(SHADERS)).unwrap();
        file.write_all(&[0]).unwrap();
        file.write_all(&hash).unwrap();
        file.write_all(&(bytes.len() as u32).to_le_bytes()).unwrap();
        file.write_all(bytes).unwrap();
        hash
    }

    fn add_pipeline(dir: &Path, key: u8, hashes: &[[u8; 32]]) -> Vec<u8> {
        let mut entry = vec![key; 16];
        entry.push(hashes.len() as u8);
        for hash in hashes {
            entry.push(0);
            entry.extend_from_slice(hash);
        }
        entry.push(0);
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(PIPELINES)).unwrap();
        file.write_all(&(entry.len() as u32).to_le_bytes()).unwrap();
        file.write_all(&entry).unwrap();
        entry
    }

    fn open_for_test(path: &Path) -> std::fs::File {
        std::fs::OpenOptions::new().write(true).open(path).unwrap()
    }

    struct CountedReader {
        inner: io::Cursor<Vec<u8>>,
        read: usize,
    }

    impl Read for CountedReader {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let n = self.inner.read(out)?;
            self.read += n;
            Ok(n)
        }
    }

    impl Seek for CountedReader {
        fn seek(&mut self, at: SeekFrom) -> io::Result<u64> {
            self.inner.seek(at)
        }
    }

    #[test]
    fn warm_batch_reads_only_assigned_records_and_unique_dependencies() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let a = add_shader(dir, b"selected shader");
        let unused = add_shader(dir, &vec![42; 1024 * 1024]);
        let first = add_pipeline(dir, 1, &[a, a]);
        add_pipeline(dir, 2, &[unused]);
        let third = add_pipeline(dir, 3, &[a]);
        let snapshot = BookSnapshot::open(dir).unwrap();
        let batch = snapshot.batch(&[2, 0]).unwrap();
        let mut pipelines = CountedReader { inner: io::Cursor::new(std::fs::read(dir.join(PIPELINES)).unwrap()), read: 0 };
        let mut shaders = CountedReader { inner: io::Cursor::new(std::fs::read(dir.join(SHADERS)).unwrap()), read: 0 };
        let (pipeline_len, shader_len) = (pipelines.inner.get_ref().len() as u64, shaders.inner.get_ref().len() as u64);
        let selected = batch.selected_from(&mut pipelines, pipeline_len, Some((&mut shaders, shader_len))).unwrap();
        assert_eq!(selected.entries, [(2, third.clone()), (0, first.clone())]);
        assert_eq!(pipelines.read, first.len() + third.len());
        assert_eq!(shaders.read, b"selected shader".len());
        // The same parent index can form the next batch without opening either book.
        std::fs::remove_file(dir.join(PIPELINES)).unwrap();
        std::fs::remove_file(dir.join(SHADERS)).unwrap();
        assert_eq!(snapshot.batch(&[0]).unwrap().entries.len(), 1);
        assert_eq!(snapshot.keys().len(), 3);
    }

    #[test]
    fn warm_batch_rejects_incomplete_descriptors_before_any_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let entry = add_pipeline(dir, 1, &[]);
        let mut batch = BookSnapshot::open(dir).unwrap().batch(&[0]).unwrap();
        let mut truncated = entry;
        truncated.pop();
        let mut bytes = (truncated.len() as u32).to_le_bytes().to_vec();
        bytes.extend_from_slice(&truncated);
        std::fs::write(dir.join(PIPELINES), bytes).unwrap();
        batch.entries[0].1.size = truncated.len() as u32;
        batch.entries[0].2 = *blake3::hash(&truncated).as_bytes();
        assert!(batch.make(dir, |_, _| panic!("incomplete descriptor must report nothing")).is_err());
        assert!(BookSnapshot::open(dir).unwrap().batch(&[0]).is_err());
    }

    #[test]
    #[ignore = "bounded synthetic preparation comparison"]
    fn warm_batch_index_read_comparison() {
        const PIPELINE_COUNT: usize = 12000;
        const SHADER_COUNT: usize = 128;
        const SHADER_BYTES: usize = 4096;
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let hashes: Vec<_> = (0..SHADER_COUNT).map(|n| add_shader(dir, &vec![n as u8; SHADER_BYTES])).collect();
        for n in 0..PIPELINE_COUNT {
            add_pipeline(dir, n as u8, &[hashes[n % SHADER_COUNT], hashes[(n + 1) % SHADER_COUNT]]);
        }
        let which: Vec<_> = (0..PIPELINE_COUNT).collect();
        let chunks = which.chunks(WARM_BATCH_LIMIT).len();
        let pipeline_bytes = std::fs::metadata(dir.join(PIPELINES)).unwrap().len();
        let baseline = std::time::Instant::now();
        let mut old_payload_bytes = 0usize;
        for chunk in which.chunks(WARM_BATCH_LIMIT) {
            let books = Books::open(dir, chunk);
            let mut file = books.reader().unwrap();
            for n in chunk {
                let entry = &books.entries[n];
                for (_, hash) in shader_stages(entry).unwrap().0 {
                    let &(_, at, len) = &books.places[&hash];
                    let mut bytes = vec![0; len as usize];
                    file.seek(SeekFrom::Start(at)).unwrap();
                    file.read_exact(&mut bytes).unwrap();
                    old_payload_bytes += bytes.len();
                    std::hint::black_box(bytes);
                }
            }
        }
        let baseline_ms = baseline.elapsed().as_secs_f64() * 1000.0;
        let began = std::time::Instant::now();
        let snapshot = BookSnapshot::open(dir).unwrap();
        let (mut selected_records, mut descriptor_bytes, mut payload_bytes) = (0, 0usize, 0usize);
        for chunk in which.chunks(WARM_BATCH_LIMIT) {
            let selected = snapshot.batch(chunk).unwrap().selected(dir).unwrap();
            selected_records += selected.entries.len();
            descriptor_bytes += selected.entries.iter().map(|(_, bytes)| bytes.len()).sum::<usize>();
            payload_bytes += selected.shaders.values().map(Vec::len).sum::<usize>();
            std::hint::black_box(selected);
        }
        assert_eq!(selected_records, PIPELINE_COUNT);
        assert_eq!(payload_bytes, chunks * 41 * SHADER_BYTES);
        println!("warm-index fixture pipelines={PIPELINE_COUNT} shaders={SHADER_COUNT} shader_bytes={SHADER_BYTES} chunks={chunks}");
        println!("warm-index baseline pipeline_records_indexed={} shader_records_indexed={} pipeline_book_bytes={} shader_payload_bytes={old_payload_bytes} elapsed_ms={baseline_ms:.3}", chunks * PIPELINE_COUNT, chunks * SHADER_COUNT, chunks as u64 * pipeline_bytes);
        println!("warm-index batch pipeline_records_indexed={PIPELINE_COUNT} shader_records_indexed={SHADER_COUNT} pipeline_book_bytes={pipeline_bytes} assigned_descriptor_bytes={descriptor_bytes} shader_payload_bytes={payload_bytes} elapsed_ms={:.3}", began.elapsed().as_secs_f64() * 1000.0);
    }

    #[test]
    fn warm_batch_selects_original_descriptors_and_deduplicates_shader_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let a = add_shader(dir, b"first shader");
        let b = add_shader(dir, b"second shader");
        let unused = add_shader(dir, b"other shader");
        let first = add_pipeline(dir, 1, &[a, a]);
        add_pipeline(dir, 2, &[unused]);
        let third = add_pipeline(dir, 3, &[b, a]);
        let snapshot = BookSnapshot::open(dir).unwrap();
        assert_eq!(snapshot.keys(), keys(dir));

        let order = [2, 0];
        let mut bytes = Vec::new();
        snapshot.batch(&order).unwrap().write(&mut bytes).unwrap();
        let batch = WarmBatch::read(bytes.as_slice()).unwrap();
        let selected = batch.selected(dir).unwrap();
        assert_eq!(selected.entries, [(2, third), (0, first)]);
        assert_eq!(selected.shaders.len(), 2);
        assert_eq!(selected.shaders[&a], b"first shader");
        assert_eq!(selected.shaders[&b], b"second shader");
    }

    #[test]
    fn warm_batch_allows_appends_and_rejects_changes_before_emitting_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let a = add_shader(dir, b"first shader");
        let original = add_pipeline(dir, 1, &[a]);
        let snapshot = BookSnapshot::open(dir).unwrap();
        let batch = snapshot.batch(&[0]).unwrap();

        let b = add_shader(dir, b"later shader");
        add_pipeline(dir, 2, &[b]);
        std::fs::OpenOptions::new().append(true).open(dir.join(PIPELINES)).unwrap().write_all(&[8, 0, 0, 0, 99]).unwrap();
        assert_eq!(batch.selected(dir).unwrap().entries, [(0, original.clone())]);
        assert_eq!(BookSnapshot::open(dir).unwrap().keys().len(), 2);

        let mut pipeline_file = open_for_test(&dir.join(PIPELINES));
        pipeline_file.seek(SeekFrom::Start(4)).unwrap();
        pipeline_file.write_all(&[9]).unwrap();
        assert!(batch.make(dir, |_, _| panic!("rewritten descriptor must report nothing")).is_err());

        pipeline_file.seek(SeekFrom::Start(4)).unwrap();
        pipeline_file.write_all(&original).unwrap();
        let mut shader_file = open_for_test(&dir.join(SHADERS));
        shader_file.seek(SeekFrom::Start(37)).unwrap();
        shader_file.write_all(b"m").unwrap();
        assert!(batch.make(dir, |_, _| panic!("rewritten shader must report nothing")).is_err());
    }

    #[test]
    fn warm_batch_rejects_missing_worker_shader_before_emitting_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let shader = add_shader(dir, b"referenced shader");
        add_pipeline(dir, 1, &[]);
        add_pipeline(dir, 2, &[shader]);

        let mut batch = BookSnapshot::open(dir).unwrap().batch(&[0, 1]).unwrap();
        batch.shaders.clear();
        let mut encoded = Vec::new();
        batch.write(&mut encoded).unwrap();
        let received = WarmBatch::read(encoded.as_slice()).unwrap();

        let mut receipts = 0;
        let error = received.make(dir, |_, _| receipts += 1).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "warm batch references a missing shader");
        assert_eq!(receipts, 0);
    }

    #[test]
    fn warm_batch_rejects_truncation_extra_data_and_invalid_counts() {
        let dir = tempfile::tempdir().unwrap();
        add_pipeline(dir.path(), 1, &[]);
        let snapshot = BookSnapshot::open(dir.path()).unwrap();
        assert!(snapshot.batch(&[]).is_err());
        assert!(snapshot.batch(&[0, 0]).is_err());
        assert!(snapshot.batch(&[1]).is_err());
        add_pipeline(dir.path(), 2, &[[0; 32]]);
        let missing_shader = BookSnapshot::open(dir.path()).unwrap();
        assert!(missing_shader.batch(&[1]).is_err());
        assert!(snapshot.batch(&[0; WARM_BATCH_LIMIT + 1]).is_err());
        let mut encoded = Vec::new();
        snapshot.batch(&[0]).unwrap().write(&mut encoded).unwrap();
        assert!(WarmBatch::read(&encoded[..encoded.len() - 1]).is_err());
        encoded.push(0);
        assert!(WarmBatch::read(encoded.as_slice()).is_err());
        encoded[8..12].copy_from_slice(&((WARM_BATCH_LIMIT + 1) as u32).to_le_bytes());
        assert!(WarmBatch::read(encoded.as_slice()).is_err());
    }



    #[test]
    fn a_state_comes_back_as_it_was() {
        let mut g = GraphicsState { sample_mask: 7, depth_bounds: true, ..Default::default() };
        g.rasterizer.DepthBias = -3;
        g.rasterizer.SlopeScaledDepthBias = 1.25;
        g.blend.RenderTarget[3].RenderTargetWriteMask = 5;
        g.depth.StencilReadMask = 9;
        g.targets.NumRenderTargets = 2;
        g.targets.RTFormats[1] = DXGI_FORMAT_R8_UNORM;
        g.depth_format = DXGI_FORMAT_D32_FLOAT;
        g.names = vec![CString::new("POSITION").unwrap(), CString::new("T").unwrap()];
        g.inputs = g
            .names
            .iter()
            .enumerate()
            .map(|(n, name)| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr().cast()),
                SemanticIndex: n as u32,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 2,
                AlignedByteOffset: D3D12_APPEND_ALIGNED_ELEMENT,
                InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                InstanceDataStepRate: 4,
            })
            .collect();
        let mut bytes = Vec::new();
        g.put(&mut bytes);
        let back = GraphicsState::get(&bytes).expect("whole");
        assert_eq!(back.describe(), g.describe());
        assert!(GraphicsState::get(&bytes[..bytes.len() - 1]).is_none());
        assert!(GraphicsState::get(&bytes[..9]).is_none());
    }

    #[test]
    fn a_torn_end_is_not_read() {
        let dir = std::env::temp_dir().join(format!("victory-known-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut bytes = Vec::new();
        for n in 0..3u8 {
            bytes.extend(20u32.to_le_bytes());
            bytes.extend([n; 20]);
        }
        std::fs::write(dir.join(PIPELINES), &bytes[..bytes.len() - 5]).unwrap();
        assert_eq!(count(&dir), 2);
        assert_eq!(keys(&dir)[1], "01".repeat(16));
        assert_eq!(walk_pipelines(&dir, |_, _| ()), 48);
        let mut shader = vec![5u8];
        shader.extend([9; 32]);
        shader.extend(4u32.to_le_bytes());
        shader.extend([1, 2, 3, 4]);
        let one = shader.len() as u64;
        shader.extend_from_slice(&shader.clone()[..20]);
        std::fs::write(dir.join(SHADERS), &shader).unwrap();
        let mut seen = Vec::new();
        assert_eq!(walk_shaders(&dir, |stage, hash, at, len| seen.push((stage, hash[0], at, len))), one);
        assert_eq!(seen, [(5, 9, 37, 4)]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
