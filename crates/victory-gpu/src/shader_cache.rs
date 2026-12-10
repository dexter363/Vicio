//! Translated shaders kept on disk (decision 0003): under the configured
//! cache folder, keyed by the container's content and by the translator
//! (the BLAKE3 of its sources) and its settings, so a changed translator
//! never serves an old translation. Entries go through
//! `victory-pipeline`'s content-addressed cache, which writes them
//! atomically; an entry that does not read back is translated again.
//!
//! The entry is our own encoding of [`HostShader`]: a field added to it
//! must be added to `encode` and `decode` too (entries of older builds
//! are ignored anyway).

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use victory_pipeline::{Cache, CacheKey, Converter};
use victory_shader::emit::{HostShader, StaticSampler, UserData};
use victory_shader::resource::RootIndexedView;
use victory_shader::{HwStage, RootType, ShaderError};

static CACHE: OnceLock<Cache> = OnceLock::new();
static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);

/// Keeps translated shaders in `dir` from now on.
pub fn use_shader_cache(dir: PathBuf) {
    match Cache::open(dir) {
        Ok(cache) => {
            let _ = CACHE.set(cache);
        }
        Err(e) => tracing::warn!(error = %e, "no shader cache"),
    }
}

/// Shaders found in the cache and translated since the start.
pub(crate) fn counts() -> (u64, u64) {
    (HITS.load(Ordering::Relaxed), MISSES.load(Ordering::Relaxed))
}

/// What identifies a translation beside its container: the translator
/// (the BLAKE3 of its sources, `build.rs`), the settings it runs with, and
/// what it was told of the host. Not our executable: a rebuild of anything
/// else used to translate every shader again.
fn build() -> [u8; 32] {
    // The view heap's null slot differs by host GPU: a translation cached
    // without the clamp must not be served (`host_settings` below).
    crate::descriptor::host::probe_view_limit();
    static FIXED: OnceLock<Vec<u8>> = OnceLock::new();
    let fixed = FIXED.get_or_init(|| {
        let limit = victory_shader::emit::loop_limit();
        if limit != victory_shader::emit::DEFAULT_LOOP_LIMIT {
            tracing::warn!(
                limit,
                "VICTORY_SHADER_LOOP_LIMIT: translated loops stop sooner"
            );
        }
        let mut bytes = env!("VICTORY_TRANSLATOR").as_bytes().to_vec();
        bytes.extend_from_slice(&limit.to_le_bytes());
        // Which group barriers wait is part of the translation too.
        bytes.push(victory_shader::emit::group_sync());
        // So are the switches that pick the form of a wave64 program:
        // without them here a run with `VICTORY_WAVE_WIDE=0` was
        // served the translations an earlier run of the same
        // executable had cached with the switch unset.
        for name in [
            "VICTORY_WAVE_WIDE",
            "VICTORY_WAVE_DEEP_SKIPS",
            "VICTORY_WAVE_OWN_BITS",
            "VICTORY_WAVE_LOCAL",
            "VICTORY_F16_NEAREST",
            "VICTORY_FILTER_3D",
            "VICTORY_HELPER_OWN",
            "VICTORY_FIRSTLANE_OWN",
            "VICTORY_FIRST_HALF",
            "VICTORY_STRICT_JOINS",
            "VICTORY_MESH_OUTPUT_STRICT",
            "VICTORY_BVH_FENCES",
            "VICTORY_BVH_BOUNDS",
            "VICTORY_THREAD_TICKET",
        ] {
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(b'=');
            if let Some(value) = std::env::var_os(name) {
                bytes.extend_from_slice(value.as_encoded_bytes());
            }
            bytes.push(0);
        }
        // So is whether pixel programs keep the console's early depth test
        // (`VICTORY_EARLY_DEPTH=1`): only while it is on, so that the
        // translations cached without it are still served without it.
        if victory_shader::emit::early_depth() {
            tracing::info!(
                "VICTORY_EARLY_DEPTH=1: pixel programs whose console code tests depth before them get the host's early depth-stencil test"
            );
            bytes.extend_from_slice(b"VICTORY_EARLY_DEPTH=1");
            bytes.push(0);
        }
        // And which clean-up passes ran over the translated code.
        bytes.extend_from_slice(&victory_shader::emit::shader_opt().to_le_bytes());
        bytes
    });
    build_key(fixed, victory_shader::emit::host_settings())
}

fn build_key(fixed: &[u8], host_settings: [u32; 4]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(fixed);
    for value in host_settings {
        hash.update(&value.to_le_bytes());
    }
    *hash.finalize().as_bytes()
}

/// What tells one set of translations from another ([`build`]).
pub(crate) fn translation() -> [u8; 32] {
    build()
}

/// Puts the translation of `container` into the cache before any title asks
/// for it (`victory shaders`): whether it was there already, or why it does
/// not translate. The host is opened first, as a run does: what the card
/// can do decides the form of some programs.
pub fn precompile(container: &[u8]) -> Result<bool, String> {
    host_shader_with_status(container).map(|(_, was_there)| was_there)
}

/// The translation of a console shader container, from the cache when
/// there is one.
pub(crate) fn host_shader(container: &[u8]) -> Result<HostShader, String> {
    host_shader_with_status(container).map(|(shader, _)| shader)
}

fn host_shader_with_status(container: &[u8]) -> Result<(HostShader, bool), String> {
    // Host capabilities must be installed before either cache key is made.
    // A failed host start must never create a persistent refusal under defaults.
    let host_ready = crate::host::host().is_some();
    match CACHE.get() {
        Some(cache) => cached_typed(cache, &build(), container, host_ready, victory_shader::emit::translate),
        None => victory_shader::emit::translate(container).map(|shader| (shader, false)).map_err(|e| e.to_string()),
    }
}

/// Typed deterministic refusals are metadata, separate from usable translations.
/// Generic converter failures and outer cache I/O errors are never stored here.
fn cached_typed(
    cache: &Cache,
    build: &[u8; 32],
    container: &[u8],
    host_ready: bool,
    translate: impl Fn(&[u8]) -> Result<HostShader, ShaderError> + Send + Sync,
) -> Result<(HostShader, bool), String> {
    let input = [&build[..], container].concat();
    let refused = Mutex::new(None);
    let translate_text = |bytes: &[u8]| translate(bytes).map_err(|e| {
        let kind = match &e {
            ShaderError::Unsupported { .. } => Some(1),
            ShaderError::Malformed(_) => Some(2),
            _ => None,
        };
        if host_ready {
            *refused.lock().unwrap_or_else(|e| e.into_inner()) = kind;
        }
        e.to_string()
    });
    let positive = Translate { translate: &translate_text, ran: AtomicBool::new(false) };
    let path = cache.path_for(&CacheKey::new(&positive, &input));
    if let Some(shader) = std::fs::read(&path).ok().and_then(|bytes| decode(&bytes)) {
        HITS.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(path = %path.display(), "shader from the cache");
        return Ok((shader, true));
    }
    if path.is_file() {
        let _ = std::fs::remove_file(&path);
    }
    let refusal = Refusal { record: &[] };
    let refusal_path = cache.path_for(&CacheKey::new(&refusal, &input));
    if host_ready && let Ok(bytes) = std::fs::read(&refusal_path) {
        if let Some(text) = decode_refusal(&bytes) {
            tracing::debug!(path = %refusal_path.display(), "shader refusal from the cache");
            return Err(text.to_owned());
        }
        let _ = std::fs::remove_file(&refusal_path);
    }
    let result = cached_with_status(cache, build, container, translate_text);
    if let Err(text) = &result
        && let Some(kind) = *refused.lock().unwrap_or_else(|e| e.into_inner())
    {
        // Preserve the exact converter error context returned on the first attempt.
        let record = encode_refusal(kind, text);
        if let Err(error) = cache.get_or_convert(&Refusal { record: &record }, &input) {
            tracing::warn!(error = %error, "shader refusal not saved");
        }
    }
    result
}

struct Refusal<'a> {
    record: &'a [u8],
}

impl Converter for Refusal<'_> {
    fn id(&self) -> &'static str { "shader.refusal" }
    fn version(&self) -> u32 { 1 }
    fn convert(&self, _input: &[u8]) -> anyhow::Result<Vec<u8>> { Ok(self.record.to_vec()) }
}

fn encode_refusal(kind: u8, text: &str) -> Vec<u8> {
    let mut record = b"VSF1".to_vec();
    record.push(kind);
    record.extend((text.len() as u32).to_le_bytes());
    record.extend(text.as_bytes());
    record
}

fn decode_refusal(bytes: &[u8]) -> Option<&str> {
    if bytes.get(..4)? != b"VSF1" || !matches!(bytes.get(4)?, 1 | 2) {
        return None;
    }
    let len = u32::from_le_bytes(bytes.get(5..9)?.try_into().ok()?) as usize;
    if len == 0 || len > 65_536 || bytes.len() != 9 + len {
        return None;
    }
    std::str::from_utf8(bytes.get(9..)?).ok()
}

/// The cache entry's converter: the build and the container in, the
/// encoded translation out. `ran` tells a miss from a hit.
struct Translate<F> {
    translate: F,
    ran: AtomicBool,
}

impl<F: Fn(&[u8]) -> Result<HostShader, String> + Send + Sync> Converter for Translate<F> {
    fn id(&self) -> &'static str {
        "shader.dxil"
    }
    fn version(&self) -> u32 {
        // The build fingerprint in the input does the versioning.
        1
    }
    fn convert(&self, input: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.ran.store(true, Ordering::Relaxed);
        let shader = (self.translate)(&input[32..]).map_err(anyhow::Error::msg)?;
        Ok(encode(&shader))
    }
}

#[cfg(test)]
fn cached(
    cache: &Cache,
    build: &[u8; 32],
    container: &[u8],
    translate: impl Fn(&[u8]) -> Result<HostShader, String> + Send + Sync,
) -> Result<HostShader, String> {
    cached_with_status(cache, build, container, translate).map(|(shader, _)| shader)
}

fn cached_with_status(
    cache: &Cache,
    build: &[u8; 32],
    container: &[u8],
    translate: impl Fn(&[u8]) -> Result<HostShader, String> + Send + Sync,
) -> Result<(HostShader, bool), String> {
    let input = [&build[..], container].concat();
    let converter = Translate {
        translate,
        ran: AtomicBool::new(false),
    };
    for _ in 0..2 {
        let path = cache
            .get_or_convert(&converter, &input)
            .map_err(|e| format!("{e:#}"))?;
        if let Some(shader) = std::fs::read(&path).ok().and_then(|b| decode(&b)) {
            let (counter, what) = if converter.ran.load(Ordering::Relaxed) {
                (&MISSES, "translated and cached")
            } else {
                (&HITS, "from the cache")
            };
            counter.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(path = %path.display(), "shader {what}");
            return Ok((shader, !converter.ran.load(Ordering::Relaxed)));
        }
        tracing::debug!(path = %path.display(), "unreadable shader cache entry; translating again");
        let _ = std::fs::remove_file(&path);
    }
    MISSES.fetch_add(1, Ordering::Relaxed);
    (converter.translate)(container).map(|shader| (shader, false))
}

const MAGIC: &[u8; 4] = b"VSH1";
const STAGES: [HwStage; 8] = [
    HwStage::Ls,
    HwStage::Hs,
    HwStage::Es,
    HwStage::Gs,
    HwStage::Vs,
    HwStage::Ps,
    HwStage::Ms,
    HwStage::Cs,
];

fn root_code(r: RootType) -> u32 {
    match r {
        RootType::Constants => 0,
        RootType::Descriptor => 1,
        RootType::Table => 2,
        RootType::ImmediateSampler => 3,
        RootType::ResourceHeap => 4,
        RootType::SamplerHeap => 5,
        RootType::Other(x) => 6 + x,
    }
}

fn root_type(code: u32) -> RootType {
    match code {
        0 => RootType::Constants,
        1 => RootType::Descriptor,
        2 => RootType::Table,
        3 => RootType::ImmediateSampler,
        4 => RootType::ResourceHeap,
        5 => RootType::SamplerHeap,
        x => RootType::Other(x - 6),
    }
}

/// Little-endian words and length-prefixed lists.
fn encode(s: &HostShader) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    let word = |out: &mut Vec<u8>, v: u32| out.extend(v.to_le_bytes());
    let stage = STAGES.iter().position(|&x| x == s.stage).unwrap_or(0) as u32;
    word(&mut out, stage);
    word(&mut out, s.dxil.len() as u32);
    out.extend(&s.dxil);
    word(&mut out, s.user_data.len() as u32);
    for u in &s.user_data {
        for v in [u.index, u32::from(u.slot), root_code(u.root), u.dword] {
            word(&mut out, v);
        }
    }
    word(&mut out, s.samplers.len() as u32);
    for sampler in &s.samplers {
        for &v in sampler {
            word(&mut out, v);
        }
    }
    word(&mut out, s.static_samplers.len() as u32);
    for t in &s.static_samplers {
        let [u, v, w] = t.address;
        let words = [
            t.filter,
            u,
            v,
            w,
            t.mip_lod_bias.to_bits(),
            t.max_anisotropy,
            t.comparison,
            t.border,
            t.min_lod.to_bits(),
            t.max_lod.to_bits(),
        ];
        for v in words {
            word(&mut out, v);
        }
    }
    for slots in [&s.root_cbvs, &s.root_srvs, &s.root_uavs] {
        word(&mut out, slots.len() as u32);
        out.extend(slots);
    }
    word(&mut out, s.root_indexed_views.len() as u32);
    for view in &s.root_indexed_views {
        for value in [
            u32::from(view.table_slot),
            u32::from(view.constant_slot),
            view.constant_dword,
            view.byte_offset,
            u32::from(view.shift),
        ] {
            word(&mut out, value);
        }
    }
    out
}

fn decode(bytes: &[u8]) -> Option<HostShader> {
    struct Reader<'a>(&'a [u8]);
    impl<'a> Reader<'a> {
        fn take(&mut self, n: usize) -> Option<&'a [u8]> {
            let (head, rest) = self.0.split_at_checked(n)?;
            self.0 = rest;
            Some(head)
        }
        fn word(&mut self) -> Option<u32> {
            Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
        }
        fn list(&mut self) -> Option<Vec<u8>> {
            let n = self.word()? as usize;
            Some(self.take(n)?.to_vec())
        }
    }
    let mut r = Reader(bytes);
    if r.take(4)? != MAGIC {
        return None;
    }
    let stage = *STAGES.get(r.word()? as usize)?;
    let dxil = r.list()?;
    let n = r.word()? as usize;
    let mut user_data = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        user_data.push(UserData {
            index: r.word()?,
            slot: u8::try_from(r.word()?).ok()?,
            root: root_type(r.word()?),
            dword: r.word()?,
        });
    }
    let n = r.word()? as usize;
    let mut samplers = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        samplers.push([r.word()?, r.word()?, r.word()?, r.word()?]);
    }
    let n = r.word()? as usize;
    let mut static_samplers = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        static_samplers.push(StaticSampler {
            filter: r.word()?,
            address: [r.word()?, r.word()?, r.word()?],
            mip_lod_bias: f32::from_bits(r.word()?),
            max_anisotropy: r.word()?,
            comparison: r.word()?,
            border: r.word()?,
            min_lod: f32::from_bits(r.word()?),
            max_lod: f32::from_bits(r.word()?),
        });
    }
    let root_cbvs = r.list()?;
    let root_srvs = r.list()?;
    let root_uavs = r.list()?;
    let n = r.word()? as usize;
    let mut root_indexed_views = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        root_indexed_views.push(RootIndexedView {
            table_slot: u8::try_from(r.word()?).ok()?,
            constant_slot: u8::try_from(r.word()?).ok()?,
            constant_dword: r.word()?,
            byte_offset: r.word()?,
            shift: u8::try_from(r.word()?).ok().filter(|&s| s < 32)?,
        });
    }
    r.0.is_empty().then_some(HostShader {
        stage,
        dxil,
        user_data,
        samplers,
        static_samplers,
        root_cbvs,
        root_srvs,
        root_uavs,
        root_indexed_views,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shader() -> HostShader {
        HostShader {
            stage: HwStage::Ps,
            dxil: b"DXBC and the rest".to_vec(),
            user_data: vec![UserData {
                index: 8,
                slot: 1,
                root: RootType::Table,
                dword: 0,
            }],
            samplers: vec![[0x400, 0xc0_0000, 0x18f0_0000, 0]],
            static_samplers: vec![StaticSampler::from_words([
                0x400,
                0xc0_0000,
                0x18f0_0000,
                0,
            ])],
            root_cbvs: vec![2],
            root_srvs: vec![0, 3],
            root_uavs: vec![1],
            root_indexed_views: vec![RootIndexedView {
                table_slot: 1,
                constant_slot: 2,
                constant_dword: 3,
                byte_offset: 32,
                shift: 5,
            }],
        }
    }

    #[test]
    fn translations_come_back_from_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let build = [7u8; 32];
        let container = b"a console container".as_slice();
        let runs = AtomicU64::new(0);
        let translate = |_: &[u8]| {
            runs.fetch_add(1, Ordering::Relaxed);
            Ok(shader())
        };
        assert_eq!(cached(&cache, &build, container, translate), Ok(shader()));
        assert_eq!(cached(&cache, &build, container, translate), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 1, "the second came from disk");

        // Another build translates again.
        assert_eq!(cached(&cache, &[8; 32], container, translate), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 2);

        // A damaged entry is a miss, translated and stored again.
        for e in walk(dir.path()) {
            std::fs::write(e, b"VSH1 broken").unwrap();
        }
        assert_eq!(cached(&cache, &build, container, translate), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 3);
        assert_eq!(cached(&cache, &build, container, translate), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 3);

        // Failures are not stored.
        let fail = |_: &[u8]| Err::<HostShader, _>("unsupported".to_owned());
        assert!(cached(&cache, &build, b"other", fail).is_err());
    }

    #[test]
    fn typed_refusals_survive_reopening_with_the_original_error_context() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let calls = AtomicU64::new(0);
        let fail = |_: &[u8]| {
            calls.fetch_add(1, Ordering::Relaxed);
            Err(ShaderError::Unsupported { offset: 42, what: "test operation" })
        };
        let first = cached_typed(&cache, &[7; 32], b"program", true, fail).unwrap_err();
        assert_eq!(first, "converter shader.dxil v1: GFX10 code at 0x2a: test operation is not supported");
        let reopened = Cache::open(dir.path()).unwrap();
        assert_eq!(cached_typed(&reopened, &[7; 32], b"program", true, fail).unwrap_err(), first);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn refusal_keys_include_source_converter_settings_and_host_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let calls = AtomicU64::new(0);
        let fail = |_: &[u8]| {
            calls.fetch_add(1, Ordering::Relaxed);
            Err(ShaderError::Malformed("test program"))
        };
        let base = build_key(b"converter A; settings A", [32, 1024, 512, 0]);
        for (build, source) in [
            (base, b"program A".as_slice()),
            (base, b"program A".as_slice()),
            (base, b"program B".as_slice()),
            (build_key(b"converter B; settings A", [32, 1024, 512, 0]), b"program A".as_slice()),
            (build_key(b"converter A; settings B", [32, 1024, 512, 0]), b"program A".as_slice()),
            (build_key(b"converter A; settings A", [64, 1024, 512, 0]), b"program A".as_slice()),
        ] {
            assert!(cached_typed(&cache, &build, source, true, fail).is_err());
        }
        assert_eq!(calls.load(Ordering::Relaxed), 5);
    }

    #[test]
    fn refusal_format_version_is_separate_from_positive_entries() {
        struct PreviousRefusal;
        impl Converter for PreviousRefusal {
            fn id(&self) -> &'static str { "shader.refusal" }
            fn version(&self) -> u32 { 0 }
            fn convert(&self, _: &[u8]) -> anyhow::Result<Vec<u8>> { Ok(encode_refusal(2, "old refusal")) }
        }
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let build = [7; 32];
        let input = [&build[..], b"program"].concat();
        let previous = cache.get_or_convert(&PreviousRefusal, &input).unwrap();
        let current = cache.path_for(&CacheKey::new(&Refusal { record: &[] }, &input));
        assert_ne!(previous, current);
        assert_eq!(cached_typed(&cache, &build, b"program", true, |_| Ok(shader())), Ok((shader(), false)));
        assert!(!current.exists(), "a positive translation must not publish refusal metadata");
    }

    #[test]
    fn usable_positive_translation_takes_precedence_over_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let build = [7; 32];
        assert!(cached_typed(&cache, &build, b"program", true, |_| Err(ShaderError::Malformed("old refusal"))).is_err());
        cached(&cache, &build, b"program", |_| Ok(shader())).unwrap();
        assert_eq!(cached_typed(&cache, &build, b"program", true, |_| panic!("the usable positive entry must win")), Ok((shader(), true)));
    }

    #[test]
    fn damaged_refusal_metadata_retries_translation() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let build = [7; 32];
        assert!(cached_typed(&cache, &build, b"program", true, |_| Err(ShaderError::Malformed("old refusal"))).is_err());
        let input = [&build[..], b"program"].concat();
        let path = cache.path_for(&CacheKey::new(&Refusal { record: &[] }, &input));
        std::fs::write(&path, b"VSF1 truncated").unwrap();
        assert_eq!(cached_typed(&cache, &build, b"program", true, |_| Ok(shader())), Ok((shader(), false)));
        assert!(!path.exists());
        let record = encode_refusal(1, "context");
        assert_eq!(decode_refusal(&record), Some("context"));
        assert_eq!(decode_refusal(&record[..record.len() - 1]), None);
        assert_eq!(decode_refusal(&[record.as_slice(), b"extra"].concat()), None);
        assert_eq!(decode_refusal(&encode_refusal(3, "unknown kind")), None);
        let mut bad_utf8 = encode_refusal(2, "x");
        *bad_utf8.last_mut().unwrap() = 255;
        assert_eq!(decode_refusal(&bad_utf8), None);
    }

    #[test]
    fn other_errors_and_uninitialized_host_do_not_store_refusals() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let calls = AtomicU64::new(0);
        for _ in 0..2 {
            for kind in 0..3 {
                assert!(cached_typed(&cache, &[7; 32], &[kind], kind != 0, |_| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Err(match kind {
                        0 => ShaderError::Unsupported { offset: 0, what: "host is not initialized" },
                        1 => ShaderError::NotDxbc,
                        _ => ShaderError::Isa { offset: 1, reason: "unknown instruction" },
                    })
                }).is_err());
            }
        }
        assert_eq!(calls.load(Ordering::Relaxed), 6);
        assert!(walk(dir.path()).is_empty());
    }

    #[test]
    fn outer_cache_io_failure_does_not_become_a_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let build = [7; 32];
        let input = [&build[..], b"program"].concat();
        let converter = Translate { translate: |_: &[u8]| Ok(shader()), ran: AtomicBool::new(false) };
        let path = cache.path_for(&CacheKey::new(&converter, &input));
        let blocker = path.parent().unwrap();
        std::fs::write(blocker, b"not a directory").unwrap();
        assert!(cached_typed(&cache, &build, b"program", true, |_| Ok(shader())).is_err());
        let refusal = cache.path_for(&CacheKey::new(&Refusal { record: &[] }, &input));
        assert!(!refusal.exists());
        std::fs::remove_file(blocker).unwrap();
        assert_eq!(cached_typed(&cache, &build, b"program", true, |_| Ok(shader())), Ok((shader(), false)));
        assert_eq!(cached_typed(&cache, &build, b"program", true, |_| panic!("already cached")), Ok((shader(), true)));
    }

    fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                files.extend(walk(&e.path()));
            } else {
                files.push(e.path());
            }
        }
        files
    }

    #[test]
    fn entries_round_trip_and_reject_damage() {
        let bytes = encode(&shader());
        assert_eq!(decode(&bytes), Some(shader()));
        assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
        assert_eq!(decode(&[bytes.as_slice(), &[0]].concat()), None);
        assert_eq!(decode(b"VSH0"), None);
    }
}
