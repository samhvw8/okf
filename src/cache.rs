//! On-disk per-bundle stat-validated index cache under `<bundle>/.okfcache/`.
//!
//! Safety guarantees:
//! - Build-time schema key (`build.rs`) over tokenizer/ranking/bundle/graph source,
//!   `rust-stemmers` version in `Cargo.lock`, and `FORMAT_VERSION`.
//! - Stat validation (`size`, `mtime_ns`, `ctime_ns`, `ino`) with 2s racy window
//!   and `xxh64` content-hash fallback on changed stats.
//! - Worktree seeding from the main worktree's `.okf/.okfcache` on cold start.
//! - Spot audit of 3 random cached files per warm run; mismatch deletes the cache
//!   and logs to `.okfcache/audit.log`.
//! - Verify-what-you-show re-stat of all shown hit/related files before printing.
//! - `xxh64` payload checksum, atomic temp+rename writes, silent RO fallback,
//!   and silent rebuild on corruption.

use crate::bundle::{self, Bundle, DiskFile, Doc, LoadOpts, Meta, Section};
use crate::graph::{Graph, Role};
use crate::search::{
    self, B, DEPRECATED_PENALTY, DOC_COV_BONUS_MAX, EXACT_MATCH_BOOST, Hit, INDEX_PENALTY, K1,
    META_ONLY_SEC_PENALTY, NAME_BOOST,
    PHRASE_BOOST, PR_ALPHA, SECOND_SECTION_SHARE, SUPERSEDED_PENALTY, Tokenizer,
};
use anyhow::Result;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"OKFCACH4";
pub const FORMAT_VERSION: u32 = 4;
const HEADER_LEN: usize = 104;
const RACY_NS: i128 = 2_000_000_000;
const SPOT_AUDIT_COUNT: usize = 3;

pub fn now_ns() -> i128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0)
}

pub fn cache_enabled() -> bool {
    match std::env::var("OKF_CACHE")
        .ok()
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("off") | Some("0") | Some("false") => false,
        _ => true,
    }
}

pub fn schema_key() -> u64 {
    let mut buf = Vec::with_capacity(32);
    buf.extend_from_slice(env!("OKF_BUILD_SCHEMA_KEY").as_bytes());
    buf.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    xxh64(&buf, 0x4F4B_4632)
}

use crate::usage::{RerankParams, UsagePrior};
pub(crate) use crate::usage::{atomic_write, ensure_cache_dir};
pub use crate::usage::{cache_dir, xxh64};

pub fn cache_filename(ignore: bool, include_log: bool) -> &'static str {
    match (ignore, include_log) {
        (true, false) => "index.bin",
        (true, true) => "index-log.bin",
        (false, false) => "index-all.bin",
        (false, true) => "index-all-log.bin",
    }
}

// --- XXH64 ---

const P1: u64 = 0x9E37_79B1_85EB_CA87;

#[inline]
fn rd_u32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

#[inline]
fn rd_u64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(off..off + 8)?.try_into().ok()?))
}

#[inline]
fn rd_i128(b: &[u8], off: usize) -> Option<i128> {
    Some(i128::from_le_bytes(b.get(off..off + 16)?.try_into().ok()?))
}

#[inline]
fn rd_f32(b: &[u8], off: usize) -> Option<f32> {
    Some(f32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

// --- Binary helpers ---

struct Writer(Vec<u8>);

impl Writer {
    fn new() -> Self {
        Self(Vec::new())
    }
    fn with_capacity(n: usize) -> Self {
        Self(Vec::with_capacity(n))
    }
    #[inline]
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    #[inline]
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    #[inline]
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    #[inline]
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    #[inline]
    fn i128(&mut self, v: i128) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    #[inline]
    fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    #[inline]
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.0.extend_from_slice(s.as_bytes());
    }
    #[inline]
    fn strs(&mut self, ss: &[String]) {
        self.u32(ss.len() as u32);
        for s in ss {
            self.str(s);
        }
    }
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, p: 0 }
    }
    #[inline]
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.p)?;
        self.p += 1;
        Some(v)
    }
    #[inline]
    fn u16(&mut self) -> Option<u16> {
        let v = u16::from_le_bytes(self.b.get(self.p..self.p + 2)?.try_into().ok()?);
        self.p += 2;
        Some(v)
    }
    #[inline]
    fn u32(&mut self) -> Option<u32> {
        let v = u32::from_le_bytes(self.b.get(self.p..self.p + 4)?.try_into().ok()?);
        self.p += 4;
        Some(v)
    }
    #[inline]
    fn u64(&mut self) -> Option<u64> {
        let v = u64::from_le_bytes(self.b.get(self.p..self.p + 8)?.try_into().ok()?);
        self.p += 8;
        Some(v)
    }
    #[inline]
    fn i128(&mut self) -> Option<i128> {
        let v = i128::from_le_bytes(self.b.get(self.p..self.p + 16)?.try_into().ok()?);
        self.p += 16;
        Some(v)
    }
    #[inline]
    fn f32(&mut self) -> Option<f32> {
        let v = f32::from_le_bytes(self.b.get(self.p..self.p + 4)?.try_into().ok()?);
        self.p += 4;
        Some(v)
    }
    #[inline]
    fn str_slice(&mut self) -> Option<&'a str> {
        let n = self.u32()? as usize;
        let s = std::str::from_utf8(self.b.get(self.p..self.p + n)?).ok()?;
        self.p += n;
        Some(s)
    }
    #[inline]
    fn string(&mut self) -> Option<String> {
        Some(self.str_slice()?.to_string())
    }
    #[inline]
    fn strings(&mut self) -> Option<Vec<String>> {
        let n = self.u32()? as usize;
        let mut out = Vec::with_capacity(n.min(4096));
        for _ in 0..n {
            out.push(self.string()?);
        }
        Some(out)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stamp {
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
    pub ino: u64,
}

impl Stamp {
    pub fn from_disk(f: &DiskFile) -> Self {
        Self { size: f.size, mtime_ns: f.mtime_ns, ctime_ns: f.ctime_ns, ino: f.ino }
    }
    pub fn stat(path: &Path) -> Option<Self> {
        let m = std::fs::metadata(path).ok()?;
        Some(Self {
            size: m.len(),
            mtime_ns: m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128,
            ctime_ns: m.ctime() as i128 * 1_000_000_000 + m.ctime_nsec() as i128,
            ino: m.ino(),
        })
    }
}

fn role_to_u8(r: Role) -> u8 {
    match r {
        Role::Decision => 0,
        Role::Architecture => 1,
        Role::Index => 2,
        Role::Other => 3,
    }
}

fn u8_to_role(v: u8) -> Role {
    match v {
        0 => Role::Decision,
        1 => Role::Architecture,
        2 => Role::Index,
        _ => Role::Other,
    }
}

// --- Audit log ---

fn append_audit_log(dir: &Path, rel: &str, reason: &str) {
    let _ = ensure_cache_dir(dir);
    let log_path = dir.join("audit.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path) {
        let ts = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%z");
        let _ = writeln!(f, "{ts} mismatch rel={rel} reason={reason}");
    }
}

// --- Worktree seeding ---

fn try_seed_from_worktree(bundle_root: &Path, cdir: &Path, filename: &str) -> Option<Vec<u8>> {
    if std::env::var("OKF_CACHE_DIR").ok().map(|s| !s.trim().is_empty()).unwrap_or(false) {
        return None;
    }
    let canon_bundle = std::fs::canonicalize(bundle_root).ok()?;
    let mut cur = canon_bundle.as_path();
    let wt_root = loop {
        let dotgit = cur.join(".git");
        if dotgit.is_file() {
            break cur.to_path_buf();
        }
        if dotgit.is_dir() {
            // Main worktree, not a linked worktree.
            return None;
        }
        cur = cur.parent()?;
    };
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--git-common-dir"])
        .current_dir(&wt_root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let common_str = String::from_utf8(out.stdout).ok()?;
    let common_raw = PathBuf::from(common_str.trim());
    let common_dir = if common_raw.is_absolute() {
        common_raw
    } else {
        wt_root.join(common_raw)
    };
    let common_canon = std::fs::canonicalize(common_dir).ok()?;
    let main_root = common_canon.parent()?;
    let rel_bundle = canon_bundle.strip_prefix(&wt_root).ok()?;
    let src = main_root.join(rel_bundle).join(".okfcache").join(filename);
    if !src.is_file() {
        return None;
    }
    let bytes = std::fs::read(&src).ok()?;
    let dst = cdir.join(filename);
    atomic_write(cdir, &dst, &bytes);
    Some(bytes)
}

// --- Parsed Header & Stamp Row ---

struct Header {
    built_at_ns: i128,
    entry_count: usize,
    vocab_count: usize,
    avglen: f32,
    include_log: bool,
    inverted_offset: usize,
}

#[derive(Clone, Copy)]
struct StampRow {
    rel_off: usize,
    rel_len: usize,
    stamp: Stamp,
    content_hash: u64,
    doc_meta_off: usize,
    doc_meta_len: usize,
    fwd_off: usize,
    fwd_len: usize,
    pagerank: f32,
    role: Role,
    is_index: bool,
    is_log: bool,
    is_deprecated: bool,
    is_superseded: bool,
    date_ym: u32,
    title_exact_hash: u64,
}

#[derive(Clone)]
pub struct CachedSectionMeta {
    pub headings: Vec<String>,
    pub slug: String,
    pub start: usize,
    pub end: usize,
    pub body_len: usize,
}

#[derive(Clone)]
pub struct CachedDocMeta {
    pub lines: usize,
    pub meta: Meta,
    pub links: Vec<String>,
    pub near: Vec<usize>,
    pub sections: Vec<CachedSectionMeta>,
}

fn encode_doc_meta(w: &mut Writer, d: &Doc, near: &[usize]) {
    w.u32(d.lines as u32);
    w.str(&d.meta.title);
    w.str(&d.meta.description);
    w.str(&d.meta.kind);
    w.str(&d.meta.status);
    w.str(&d.meta.superseded_by);
    w.str(&d.meta.stale_after);
    w.str(&d.meta.date);
    w.u8(d.meta.trust_tier.to_u8());
    w.u8(u8::from(d.meta.stale_verification));
    w.str(&d.meta.generated_at);
    w.u32(d.meta.epistemic.len() as u32);
    for (k, t) in &d.meta.epistemic {
        w.u8(k.to_u8());
        w.str(t);
    }
    w.strs(&d.meta.tags);
    w.strs(&d.meta.keywords);
    w.strs(&d.meta.aliases);
    w.strs(&d.meta.applies_to);
    w.strs(&d.meta.covers);
    w.strs(&d.links);
    w.u32(near.len() as u32);
    for &n in near {
        w.u32(n as u32);
    }
    w.u32(d.sections.len() as u32);
    for s in &d.sections {
        w.strs(&s.headings);
        w.str(&s.slug);
        w.u32(s.start as u32);
        w.u32(s.end as u32);
        w.u32(s.body.len() as u32);
    }
}

fn decode_doc_meta(bytes: &[u8]) -> Option<CachedDocMeta> {
    let mut r = Reader::new(bytes);
    let lines = r.u32()? as usize;
    let title = r.string()?;
    let description = r.string()?;
    let kind = r.string()?;
    let status = r.string()?;
    let superseded_by = r.string()?;
    let stale_after = r.string()?;
    let date = r.string()?;
    let trust_tier = crate::bundle::TrustTier::from_u8(r.u8()?);
    let stale_verification = r.u8()? != 0;
    let generated_at = r.string()?;
    let ep_len = r.u32()? as usize;
    let mut epistemic = Vec::with_capacity(ep_len.min(4096));
    for _ in 0..ep_len {
        let k_raw = r.u8()?;
        let t = r.string()?;
        if let Some(k) = crate::bundle::EpistemicKind::from_u8(k_raw) {
            epistemic.push((k, t));
        }
    }
    let tags = r.strings()?;
    let keywords = r.strings()?;
    let aliases = r.strings()?;
    let applies_to = r.strings()?;
    let covers = r.strings()?;
    let links = r.strings()?;
    let near_len = r.u32()? as usize;
    let mut near = Vec::with_capacity(near_len.min(4096));
    for _ in 0..near_len {
        near.push(r.u32()? as usize);
    }
    let sec_len = r.u32()? as usize;
    let mut sections = Vec::with_capacity(sec_len.min(4096));
    for _ in 0..sec_len {
        let headings = r.strings()?;
        let slug = r.string()?;
        let start = r.u32()? as usize;
        let end = r.u32()? as usize;
        let body_len = r.u32()? as usize;
        sections.push(CachedSectionMeta { headings, slug, start, end, body_len });
    }
    Some(CachedDocMeta {
        lines,
        meta: Meta {
            title,
            description,
            tags,
            keywords,
            aliases,
            kind,
            status,
            applies_to,
            covers,
            superseded_by,
            stale_after,
            date,
            // Not cached: only `okf index` reads it, from a fresh parse.
            time: String::new(),
            trust_tier,
            stale_verification,
            generated_at,
            epistemic,
            source_refs: Vec::new(),
        },
        links,
        near,
        sections,
    })
}

fn parse_header_and_stamps(
    buf: &[u8],
    expected_schema: u64,
    expected_ignore_hash: u64,
    expected_include_log: bool,
) -> Option<(Header, Vec<StampRow>, usize, usize, usize)> {
    if buf.len() < HEADER_LEN || &buf[0..8] != MAGIC {
        return None;
    }
    if rd_u32(buf, 8)? != FORMAT_VERSION {
        return None;
    }
    let stored_checksum = rd_u64(buf, 12)?;
    let schema = rd_u64(buf, 20)?;
    if schema != expected_schema {
        return None;
    }
    let ignore_hash = rd_u64(buf, 28)?;
    if ignore_hash != expected_ignore_hash {
        return None;
    }
    let flags = rd_u32(buf, 68)?;
    let include_log = (flags & 1) != 0;
    if include_log != expected_include_log {
        return None;
    }
    // Verify full payload checksum
    if xxh64(&buf[20..], 0) != stored_checksum {
        return None;
    }

    let built_at_ns = rd_i128(buf, 36)?;
    let doc_count = rd_u32(buf, 52)? as usize;
    let entry_count = rd_u32(buf, 56)? as usize;
    let vocab_count = rd_u32(buf, 60)? as usize;
    let avglen = rd_f32(buf, 64)?;
    let stamps_offset = rd_u64(buf, 72)? as usize;
    let docs_offset = rd_u64(buf, 80)? as usize;
    let inverted_offset = rd_u64(buf, 88)? as usize;
    let forward_offset = rd_u64(buf, 96)? as usize;

    if stamps_offset < HEADER_LEN
        || docs_offset < stamps_offset
        || inverted_offset < docs_offset
        || forward_offset < inverted_offset
        || forward_offset > buf.len()
    {
        return None;
    }

    let mut r = Reader { b: buf, p: stamps_offset };
    let mut stamps = Vec::with_capacity(doc_count.min(65536));
    for _ in 0..doc_count {
        let rel_len = r.u32()? as usize;
        let rel_off = r.p;
        std::str::from_utf8(buf.get(rel_off..rel_off + rel_len)?).ok()?;
        r.p += rel_len;
        let size = r.u64()?;
        let mtime_ns = r.i128()?;
        let ctime_ns = r.i128()?;
        let ino = r.u64()?;
        let content_hash = r.u64()?;
        let doc_meta_off = docs_offset.checked_add(r.u64()? as usize)?;
        let doc_meta_len = r.u32()? as usize;
        if doc_meta_off.checked_add(doc_meta_len)? > inverted_offset {
            return None;
        }
        let fwd_off = forward_offset.checked_add(r.u64()? as usize)?;
        let fwd_len = r.u32()? as usize;
        if fwd_off.checked_add(fwd_len)? > buf.len() {
            return None;
        }
        let pagerank = r.f32()?;
        let role = u8_to_role(r.u8()?);
        let dflags = r.u8()?;
        let _pad = r.u16()?;
        let date_ym = r.u32()?;
        let title_exact_hash = r.u64()?;
        stamps.push(StampRow {
            rel_off,
            rel_len,
            stamp: Stamp { size, mtime_ns, ctime_ns, ino },
            content_hash,
            doc_meta_off,
            doc_meta_len,
            fwd_off,
            fwd_len,
            pagerank,
            role,
            is_index: (dflags & 1) != 0,
            is_log: (dflags & 2) != 0,
            is_deprecated: (dflags & 4) != 0,
            is_superseded: (dflags & 8) != 0,
            date_ym,
            title_exact_hash,
        });
    }

    // Validate inverted index layout offsets
    let entry_meta_off = inverted_offset;
    let entry_meta_bytes = entry_count.checked_mul(12)?;
    let vocab_index_off = entry_meta_off.checked_add(entry_meta_bytes)?;
    let vocab_index_bytes = vocab_count.checked_mul(16)?;
    let vocab_str_len_off = vocab_index_off.checked_add(vocab_index_bytes)?;
    let vocab_str_len = rd_u32(buf, vocab_str_len_off)? as usize;
    let vocab_str_off = vocab_str_len_off + 4;
    let inv_postings_off = vocab_str_off.checked_add(vocab_str_len)?;
    if inv_postings_off > forward_offset {
        return None;
    }

    let header = Header {
        built_at_ns,
        entry_count,
        vocab_count,
        avglen,
        include_log,
        inverted_offset,
    };
    Some((header, stamps, vocab_index_off, vocab_str_off, inv_postings_off))
}

// --- CacheBuf (std::fs::read vs memmap2) ---

enum CacheBuf {
    Vec(Vec<u8>),
    Mmap(memmap2::Mmap),
}

impl std::ops::Deref for CacheBuf {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &[u8] {
        match self {
            CacheBuf::Vec(v) => v,
            CacheBuf::Mmap(m) => m,
        }
    }
}

fn read_cache_buf(path: &Path) -> Option<CacheBuf> {
    if std::env::var("OKF_MMAP").ok().as_deref() == Some("0") {
        std::fs::read(path).ok().map(CacheBuf::Vec)
    } else {
        let f = std::fs::File::open(path).ok()?;
        let mm = unsafe { memmap2::Mmap::map(&f).ok()? };
        Some(CacheBuf::Mmap(mm))
    }
}

// --- LoadedCache ---

pub struct LoadedCache {
    pub root: PathBuf,
    buf: CacheBuf,
    header: Header,
    stamps: Vec<StampRow>,
    vocab_index_off: usize,
    vocab_str_off: usize,
    inv_postings_off: usize,
    tok: Tokenizer,
}

impl LoadedCache {
    pub fn open_or_build(root: &Path, opts: LoadOpts, include_log: bool) -> Result<Self> {
        Self::open_or_build_inner(root, opts, include_log, true)
    }

    /// Latency-sensitive hook path: full stat + mtime + schema + payload checksum validation,
    /// skipping the 3-file random spot-audit re-parse to stay under the 15 ms prompt-hook budget.
    pub fn open_or_build_fast(root: &Path, opts: LoadOpts, include_log: bool) -> Result<Self> {
        Self::open_or_build_inner(root, opts, include_log, false)
    }

    fn open_or_build_inner(
        root: &Path,
        opts: LoadOpts,
        include_log: bool,
        run_spot_audit: bool,
    ) -> Result<Self> {
        let timing = std::env::var_os("OKF_TIMING").is_some();
        let t0 = std::time::Instant::now();
        let disk_files = bundle::collect_disk_files(root, opts);
        let t_walk = t0.elapsed();
        let ignore_bytes = bundle::ignore_file_bytes(root, opts.ignore);
        let ignore_hash = if opts.ignore { xxh64(&ignore_bytes, 0) } else { 0 };
        let expected_schema = schema_key();
        let cdir = cache_dir(root);
        let fname = cache_filename(opts.ignore, include_log);
        let cpath = cdir.join(fname);

        // Try existing cache, or seed from main worktree on cold start.
        let t1 = std::time::Instant::now();
        let raw_buf = match read_cache_buf(&cpath) {
            Some(b) => Some(b),
            None => try_seed_from_worktree(root, &cdir, fname).map(CacheBuf::Vec),
        };
        let t_read = t1.elapsed();

        if let Some(buf) = raw_buf {
            let t2 = std::time::Instant::now();
            if let Some((header, stamps, vi_off, vs_off, ip_off)) =
                parse_header_and_stamps(&buf, expected_schema, ignore_hash, include_log)
            {
                let t_parse = t2.elapsed();
                // Check if warm path applies (exact file set, all stamps match, none racy).
                if disk_files.len() == stamps.len() {
                    let t3 = std::time::Instant::now();
                    let cutoff = header.built_at_ns - RACY_NS;
                    let all_warm = disk_files.iter().zip(stamps.iter()).all(|(df, sr)| {
                        let rel = std::str::from_utf8(&buf[sr.rel_off..sr.rel_off + sr.rel_len])
                            .unwrap_or("");
                        let stamp_ok = rel == df.rel && sr.stamp == Stamp::from_disk(df);
                        if !stamp_ok {
                            return false;
                        }
                        if sr.stamp.mtime_ns < cutoff {
                            return true;
                        }
                        // On nanosecond-precision filesystems (APFS/ext4), a subsecond mtime
                        // strictly before the cache write cannot collide within a 1s tick.
                        !run_spot_audit
                            && sr.stamp.mtime_ns % 1_000_000_000 != 0
                            && sr.stamp.mtime_ns < header.built_at_ns
                    });
                    let t_cmp = t3.elapsed();
                    if all_warm {
                        let loaded = LoadedCache {
                            root: root.to_path_buf(),
                            buf,
                            header,
                            stamps,
                            vocab_index_off: vi_off,
                            vocab_str_off: vs_off,
                            inv_postings_off: ip_off,
                            tok: Tokenizer::new(),
                        };
                        let t4 = std::time::Instant::now();
                        // Safety (c): spot audit 3 random cached files.
                        if run_spot_audit {
                            if let Some((bad_rel, reason)) = loaded.spot_audit() {
                                let _ = std::fs::remove_file(&cpath);
                                append_audit_log(&cdir, &bad_rel, &reason);
                                return Self::build_fresh(
                                    root,
                                    &disk_files,
                                    ignore_hash,
                                    expected_schema,
                                    include_log,
                                    &cdir,
                                    &cpath,
                                    None,
                                );
                            }
                        }
                        if timing {
                            eprintln!(
                                "[timing warm] walk={:.2}ms read={:.2}ms parse+cksum={:.2}ms cmp={:.2}ms audit={:.2}ms",
                                t_walk.as_secs_f64() * 1e3,
                                t_read.as_secs_f64() * 1e3,
                                t_parse.as_secs_f64() * 1e3,
                                t_cmp.as_secs_f64() * 1e3,
                                t4.elapsed().as_secs_f64() * 1e3,
                            );
                        }
                        return Ok(loaded);
                    }
                }

                // A file set or a stamp that differs from the cache: record what changed for
                // `okf changed`. A rebuild for the racy-mtime window alone has nothing to record.
                let files_differ = disk_files.len() != stamps.len()
                    || disk_files.iter().zip(stamps.iter()).any(|(df, sr)| {
                        buf.get(sr.rel_off..sr.rel_off + sr.rel_len).and_then(|b| std::str::from_utf8(b).ok()) != Some(df.rel.as_str())
                            || sr.stamp != Stamp::from_disk(df)
                    });
                if files_differ {
                    crate::changes::observe(root);
                }
                // Incremental rebuild reusing unchanged / same-hash cached entries.
                let old = LoadedCache {
                    root: root.to_path_buf(),
                    buf,
                    header,
                    stamps,
                    vocab_index_off: vi_off,
                    vocab_str_off: vs_off,
                    inv_postings_off: ip_off,
                    tok: Tokenizer::new(),
                };
                return Self::build_fresh(
                    root,
                    &disk_files,
                    ignore_hash,
                    expected_schema,
                    include_log,
                    &cdir,
                    &cpath,
                    Some(&old),
                );
            }
        }

        // Cold or corrupt cache: build from scratch. The change journal starts here when
        // the bundle has none.
        crate::changes::observe(root);
        Self::build_fresh(
            root,
            &disk_files,
            ignore_hash,
            expected_schema,
            include_log,
            &cdir,
            &cpath,
            None,
        )
    }

    /// Indexed sections, the same count as `Index::n_entries`.
    #[inline]
    pub fn entry_count(&self) -> usize {
        self.header.entry_count
    }

    #[inline]
    pub fn doc_count(&self) -> usize {
        self.stamps.len()
    }

    pub fn doc_rel(&self, doc_id: usize) -> &str {
        let sr = &self.stamps[doc_id];
        std::str::from_utf8(&self.buf[sr.rel_off..sr.rel_off + sr.rel_len]).unwrap_or("")
    }

    fn find_doc_id(&self, rel: &str) -> Option<usize> {
        let mut lo = 0usize;
        let mut hi = self.stamps.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.doc_rel(mid).cmp(rel) {
                std::cmp::Ordering::Equal => return Some(mid),
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        None
    }

    fn default_zero_sec(&self, doc_id: usize) -> usize {
        if self.doc_meta(doc_id).sections.is_empty() {
            usize::MAX
        } else {
            0
        }
    }

    pub fn doc_meta(&self, doc_id: usize) -> CachedDocMeta {
        let sr = &self.stamps[doc_id];
        decode_doc_meta(&self.buf[sr.doc_meta_off..sr.doc_meta_off + sr.doc_meta_len])
            .expect("validated doc_meta slice")
    }

    #[inline]
    fn vocab_term(&self, tid: usize) -> &str {
        let base = self.vocab_index_off + tid * 16;
        let off = u32::from_le_bytes(self.buf[base..base + 4].try_into().unwrap()) as usize;
        let len = u32::from_le_bytes(self.buf[base + 4..base + 8].try_into().unwrap()) as usize;
        std::str::from_utf8(&self.buf[self.vocab_str_off + off..self.vocab_str_off + off + len])
            .unwrap_or("")
    }

    fn lookup_term(&self, term: &str) -> Option<(usize, usize)> {
        let mut lo = 0usize;
        let mut hi = self.header.vocab_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let t = self.vocab_term(mid);
            match t.cmp(term) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let base = self.vocab_index_off + mid * 16;
                    let post_off =
                        u32::from_le_bytes(self.buf[base + 8..base + 12].try_into().unwrap())
                            as usize;
                    let df = u32::from_le_bytes(self.buf[base + 12..base + 16].try_into().unwrap())
                        as usize;
                    return Some((post_off, df));
                }
            }
        }
        None
    }

    #[inline]
    fn vocab_entry(&self, tid: usize) -> (&str, usize, usize) {
        let base = self.vocab_index_off + tid * 16;
        let post_off = u32::from_le_bytes(self.buf[base + 8..base + 12].try_into().unwrap()) as usize;
        let df = u32::from_le_bytes(self.buf[base + 12..base + 16].try_into().unwrap()) as usize;
        (self.vocab_term(tid), post_off, df)
    }

    fn lower_bound_vocab(&self, prefix: &str) -> usize {
        let mut lo = 0usize;
        let mut hi = self.header.vocab_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.vocab_term(mid) < prefix {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    fn expand_oov(&self, term: &str, allow_substr: bool) -> Vec<(String, usize, usize, f32)> {
        if !term.is_ascii() {
            if let Some(fb) = self.tok.folded_fallback(term) {
                if let Some((post_off, df)) = self.lookup_term(&fb) {
                    if df > 0 {
                        return vec![(fb, post_off, df, 0.7)];
                    }
                }
            }
            return Vec::new();
        }
        let mut selected: Vec<(String, usize, usize, f32)> = Vec::new();
        if term.len() >= search::PREFIX_MIN_LEN {
            let mut prefs: Vec<(&str, usize, usize)> = Vec::new();
            let mut tid = self.lower_bound_vocab(term);
            while tid < self.header.vocab_count {
                let (cand, post_off, df) = self.vocab_entry(tid);
                if !cand.starts_with(term) {
                    break;
                }
                if cand != term && df > 0 {
                    prefs.push((cand, post_off, df));
                }
                tid += 1;
            }
            prefs.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then(a.2.cmp(&b.2)).then(a.0.cmp(b.0)));
            for (c, post_off, df) in prefs.into_iter().take(search::PREFIX_CAP) {
                selected.push((c.to_string(), post_off, df, search::PREFIX_WEIGHT));
            }
        }
        if term.len() >= search::DL1_MIN_LEN {
            let mut typs: Vec<(&str, usize, usize)> = Vec::new();
            for tid in 0..self.header.vocab_count {
                let (cand, post_off, df) = self.vocab_entry(tid);
                if df > 0
                    && cand.len().abs_diff(term.len()) <= 1
                    && cand.is_ascii()
                    && !selected.iter().any(|(s, _, _, _)| s == cand)
                    && search::damerau_levenshtein_le1(term, cand)
                {
                    typs.push((cand, post_off, df));
                }
            }
            typs.sort_by(|a, b| a.2.cmp(&b.2).then(a.0.len().cmp(&b.0.len())).then(a.0.cmp(b.0)));
            for (c, post_off, df) in typs.into_iter().take(search::DL1_CAP) {
                selected.push((c.to_string(), post_off, df, search::DL1_WEIGHT));
            }
        }
        if allow_substr && term.len() >= search::SUBSTR_MIN_LEN {
            let mut subs: Vec<(&str, usize, usize)> = Vec::new();
            for tid in 0..self.header.vocab_count {
                let (cand, post_off, df) = self.vocab_entry(tid);
                if df > 0
                    && cand.len() > term.len()
                    && cand.is_ascii()
                    && cand.contains(term)
                    && !selected.iter().any(|(s, _, _, _)| s == cand)
                {
                    subs.push((cand, post_off, df));
                }
            }
            subs.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then(a.2.cmp(&b.2)).then(a.0.cmp(b.0)));
            for (c, post_off, df) in subs.into_iter().take(search::SUBSTR_CAP) {
                selected.push((c.to_string(), post_off, df, search::SUBSTR_WEIGHT));
            }
        }
        selected
    }

    #[inline]
    fn entry_meta(&self, eid: u32) -> (usize, usize, f32) {
        let base = self.header.inverted_offset + (eid as usize) * 12;
        let doc = u32::from_le_bytes(self.buf[base..base + 4].try_into().unwrap()) as usize;
        let sec_raw = u32::from_le_bytes(self.buf[base + 4..base + 8].try_into().unwrap());
        let sec = if sec_raw == u32::MAX { usize::MAX } else { sec_raw as usize };
        let len = f32::from_le_bytes(self.buf[base + 8..base + 12].try_into().unwrap());
        (doc, sec, len)
    }

    /// Safety (c): spot-audit 3 random cached files. Returns `Some((rel, reason))` on corruption.
    fn spot_audit(&self) -> Option<(String, String)> {
        let n = self.stamps.len();
        if n == 0 {
            return None;
        }
        let mut rng = (now_ns() as u64) ^ ((std::process::id() as u64).wrapping_mul(P1));
        let count = SPOT_AUDIT_COUNT.min(n);
        let mut picked = Vec::with_capacity(count);
        for _ in 0..count {
            // xorshift64*
            rng ^= rng >> 12;
            rng ^= rng << 25;
            rng ^= rng >> 27;
            let mut idx = (rng.wrapping_mul(0x2545_F491_4F6C_DD1D) as usize) % n;
            while picked.contains(&idx) {
                idx = (idx + 1) % n;
            }
            picked.push(idx);
        }

        let tok = Tokenizer::new();
        for idx in picked {
            let sr = &self.stamps[idx];
            let rel = self.doc_rel(idx);
            let path = self.root.join(rel);
            let Some(st_before) = Stamp::stat(&path) else {
                // File was deleted concurrently after initial walk.
                continue;
            };
            if st_before != sr.stamp {
                // Concurrent edit after initial walk.
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Some(st_after) = Stamp::stat(&path) else {
                continue;
            };
            if st_after != st_before {
                // Modified mid-read.
                continue;
            }
            let h = xxh64(&bytes, 0);
            if h != sr.content_hash {
                return Some((rel.to_string(), format!("hash_mismatch cached={:016x} actual={h:016x}", sr.content_hash)));
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let fresh_doc = bundle::parse_doc(rel.to_string(), text);
            let cached_meta = self.doc_meta(idx);
            if fresh_doc.lines != cached_meta.lines
                || fresh_doc.meta.title != cached_meta.meta.title
                || fresh_doc.meta.description != cached_meta.meta.description
                || fresh_doc.meta.status != cached_meta.meta.status
                || fresh_doc.meta.kind != cached_meta.meta.kind
                || fresh_doc.meta.tags != cached_meta.meta.tags
                || fresh_doc.meta.keywords != cached_meta.meta.keywords
                || fresh_doc.meta.aliases != cached_meta.meta.aliases
                || fresh_doc.meta.covers != cached_meta.meta.covers
                || fresh_doc.links != cached_meta.links
                || fresh_doc.sections.len() != cached_meta.sections.len()
            {
                return Some((rel.to_string(), "doc_meta_mismatch".to_string()));
            }
            if fresh_doc.is_log && !self.header.include_log {
                continue;
            }
            let fresh_secs = search::tokenize_doc(&tok, &fresh_doc);
            let fwd_slice = &self.buf[sr.fwd_off..sr.fwd_off + sr.fwd_len];
            let mut r = Reader::new(fwd_slice);
            let Some(c_sec_count) = r.u32() else {
                return Some((rel.to_string(), "fwd_decode_error".to_string()));
            };
            if c_sec_count as usize != fresh_secs.len() {
                return Some((rel.to_string(), "sec_count_mismatch".to_string()));
            }
            for (sec_idx, len, tf) in &fresh_secs {
                let Some(c_sec_raw) = r.u32() else {
                    return Some((rel.to_string(), "fwd_decode_error".to_string()));
                };
                let c_sec = if c_sec_raw == u32::MAX { usize::MAX } else { c_sec_raw as usize };
                let Some(c_len) = r.f32() else {
                    return Some((rel.to_string(), "fwd_decode_error".to_string()));
                };
                let Some(c_tf_count) = r.u32() else {
                    return Some((rel.to_string(), "fwd_decode_error".to_string()));
                };
                if c_sec != *sec_idx || (c_len - *len).abs() > 1e-4 || c_tf_count as usize != tf.len() {
                    return Some((rel.to_string(), "sec_tf_mismatch".to_string()));
                }
                for _ in 0..c_tf_count {
                    let Some(tid) = r.u32() else {
                        return Some((rel.to_string(), "fwd_decode_error".to_string()));
                    };
                    let Some(w) = r.f32() else {
                        return Some((rel.to_string(), "fwd_decode_error".to_string()));
                    };
                    let term = self.vocab_term(tid as usize);
                    match tf.get(term) {
                        Some(&fw) if (fw - w).abs() <= 1e-4 => {}
                        _ => return Some((rel.to_string(), format!("term_weight_mismatch term={term}"))),
                    }
                }
            }
        }
        None
    }

    /// Safety (b): verify-what-you-show. Re-stat every file that will be printed.
    pub fn verify_shown(&self, hits: &[Hit], related: &[usize]) -> bool {
        let mut checked: Vec<usize> = Vec::with_capacity(hits.len() + related.len());
        for h in hits {
            if !checked.contains(&h.doc) {
                checked.push(h.doc);
            }
        }
        for &d in related {
            if !checked.contains(&d) {
                checked.push(d);
            }
        }
        for doc_id in checked {
            let sr = &self.stamps[doc_id];
            let path = self.root.join(self.doc_rel(doc_id));
            match Stamp::stat(&path) {
                Some(st) if st == sr.stamp => {}
                _ => return false,
            }
        }
        true
    }

    /// Re-hydrate a single doc from disk without running link regex (for exact phrase check and snippets).
    pub fn hydrate_doc(&self, doc_id: usize) -> Option<Doc> {
        let rel = self.doc_rel(doc_id);
        let text = std::fs::read_to_string(self.root.join(rel)).ok()?;
        Some(bundle::parse_doc_no_links(rel.to_string(), &text))
    }

    pub fn tokenizer(&self) -> &Tokenizer {
        &self.tok
    }

    /// In-place BM25 search over the inverted index with exact upper-bound phrase checking.
    pub fn search(&self, q: &str, limit: usize, per_file: usize) -> Vec<Hit> {
        self.search_spec(&search::QuerySpec::plain(q), limit, per_file)
    }

    /// `search` for a parsed `--query` (see `Index::search_spec`): the same weights and
    /// filters. Weights change the base score only, so the phrase upper bound stays exact.
    pub fn search_spec(&self, spec: &search::QuerySpec, limit: usize, per_file: usize) -> Vec<Hit> {
        self.search_spec_with_mode(spec, limit, per_file, false).0
    }

    /// Fuzzy/subword variant for `okf find` only (disabled in `okf hook prompt`).
    pub fn search_spec_fuzzy(&self, spec: &search::QuerySpec, limit: usize, per_file: usize) -> (Vec<Hit>, Vec<(String, Vec<String>)>) {
        self.search_spec_with_mode(spec, limit, per_file, true)
    }

    fn search_spec_with_mode(&self, spec: &search::QuerySpec, limit: usize, per_file: usize, fuzzy: bool) -> (Vec<Hit>, Vec<(String, Vec<String>)>) {
        let q = spec.text.as_str();
        let terms = self.tok.query_terms(q);
        if terms.is_empty() || self.header.entry_count == 0 {
            return (vec![], vec![]);
        }
        let n = self.header.entry_count as f32;

        let accumulate = |allow_substr: bool| -> (FxHashMap<u32, (f32, f32, bool)>, FxHashMap<u32, SmallVec<[(u16, f32); 8]>>, f32, Vec<(String, Vec<String>)>) {
            let mut acc: FxHashMap<u32, (f32, f32, bool)> = FxHashMap::default();
            let mut acc_terms: FxHashMap<u32, SmallVec<[(u16, f32); 8]>> = FxHashMap::default();
            let mut idf_sum = 0.0f32;
            let mut approx: Vec<(String, Vec<String>)> = Vec::new();
            for (ti, t) in terms.iter().enumerate() {
                let wm = spec.weight(t);
                if let Some((post_off, df)) = self.lookup_term(t) {
                    let df_f = df as f32;
                    let idf = ((n - df_f + 0.5) / (df_f + 0.5) + 1.0).ln() * wm;
                    idf_sum += idf;
                    let mut p = self.inv_postings_off + post_off;
                    for _ in 0..df {
                        let eid = u32::from_le_bytes(self.buf[p..p + 4].try_into().unwrap());
                        let raw_f = f32::from_le_bytes(self.buf[p + 4..p + 8].try_into().unwrap());
                        p += 8;
                        let f = raw_f.abs();
                        let (_, _, len) = self.entry_meta(eid);
                        let norm = K1 * (1.0 - B + B * len / self.header.avglen);
                        let contrib = idf * f * (K1 + 1.0) / (f + norm);
                        let e = acc.entry(eid).or_insert((0.0, 0.0, false));
                        e.0 += contrib;
                        e.1 += idf;
                        if raw_f > 0.0 {
                            e.2 = true;
                        }
                        acc_terms.entry(eid).or_default().push((ti as u16, idf));
                    }
                } else {
                    let fb_idf = ((n + 0.5) / 0.5 + 1.0).ln() * wm;
                    idf_sum += fb_idf;
                    if !fuzzy {
                        continue;
                    }
                    let exps = self.expand_oov(t, allow_substr);
                    if exps.is_empty() {
                        continue;
                    }
                    let matched_names: Vec<String> = exps.iter().map(|(c, _, _, _)| c.clone()).collect();
                    approx.push((t.clone(), matched_names));
                    // Take MAX contribution per entry across expansions of this single query term.
                    let mut best: FxHashMap<u32, (f32, f32, bool)> = FxHashMap::default();
                    for (_, post_off, df, weight) in exps {
                        let df_f = df as f32;
                        let cand_idf = ((n - df_f + 0.5) / (df_f + 0.5) + 1.0).ln() * wm;
                        let mut p = self.inv_postings_off + post_off;
                        for _ in 0..df {
                            let eid = u32::from_le_bytes(self.buf[p..p + 4].try_into().unwrap());
                            let raw_f = f32::from_le_bytes(self.buf[p + 4..p + 8].try_into().unwrap());
                            p += 8;
                            let f = raw_f.abs();
                            let (_, _, len) = self.entry_meta(eid);
                            let norm = K1 * (1.0 - B + B * len / self.header.avglen);
                            let contrib = weight * cand_idf * f * (K1 + 1.0) / (f + norm);
                            let own = raw_f > 0.0;
                            best.entry(eid)
                                .and_modify(|cur| {
                                    if contrib > cur.0 {
                                        cur.0 = contrib;
                                        cur.1 = cand_idf * weight;
                                    }
                                    cur.2 |= own;
                                })
                                .or_insert((contrib, cand_idf * weight, own));
                        }
                    }
                    for (eid, (contrib, idf_share, own)) in best {
                        let e = acc.entry(eid).or_insert((0.0, 0.0, false));
                        e.0 += contrib;
                        e.1 += idf_share;
                        e.2 |= own;
                        acc_terms.entry(eid).or_default().push((ti as u16, idf_share));
                    }
                }
            }
            (acc, acc_terms, idf_sum.max(1e-6), approx)
        };

        let (mut acc, mut acc_terms, mut idf_sum, mut approx) = accumulate(false);
        if fuzzy
            && acc.is_empty()
            && !spec.has_filters()
            && terms.iter().any(|t| t.len() >= search::SUBSTR_MIN_LEN && self.lookup_term(t).is_none())
        {
            (acc, acc_terms, idf_sum, approx) = accumulate(true);
        }
        if spec.has_filters() {
            // Which entries hold each filter token, read from its postings (strict, never fuzzy).
            let mut holders: FxHashMap<&str, rustc_hash::FxHashSet<u32>> = FxHashMap::default();
            for t in spec.filter_tokens() {
                let mut set = rustc_hash::FxHashSet::default();
                if let Some((post_off, df)) = self.lookup_term(t) {
                    let mut p = self.inv_postings_off + post_off;
                    for _ in 0..df {
                        set.insert(u32::from_le_bytes(self.buf[p..p + 4].try_into().unwrap()));
                        p += 8;
                    }
                }
                holders.insert(t, set);
            }
            acc.retain(|eid, _| spec.passes_terms(|t| holders.get(t).is_some_and(|s| s.contains(eid))));
        }
        if acc.is_empty() {
            if !spec.has_filters() && terms.len() >= crate::usage::ZERO_HIT_MIN_TERMS {
                if let Some(usage) = UsagePrior::load(&self.root) {
                    let mut out = Vec::new();
                    for (rel, _) in usage.recent_fallback(limit.min(5)) {
                        if let Some(di) = self.find_doc_id(rel) {
                            let sr = &self.stamps[di];
                            if !sr.is_index && !sr.is_superseded && !sr.is_deprecated {
                                out.push(Hit { doc: di, sec: self.default_zero_sec(di), score: 0.0 });
                                if out.len() >= limit {
                                    break;
                                }
                            }
                        }
                    }
                    return (out, approx);
                }
            }
            return (vec![], vec![]);
        }

        let needs_raw = spec.needs_raw();
        let allow_doc_cov = !q.contains('|');
        let phrases = search::extract_phrases(q);
        let q_exact = search::norm_exact(q);
        let q_exact_hash = xxh64(q_exact.as_bytes(), 0xE7A1);

        // Group base section scores by doc_id (apply per-doc multipliers once per doc).
        let mut by_doc: FxHashMap<usize, Vec<(u32, usize, f32)>> = FxHashMap::default();
        for (eid, (bm25_sum, matched_idf, own_matched)) in acc {
            let (doc_id, sec_id, _) = self.entry_meta(eid);
            let mut s = bm25_sum * (0.5 + 0.5 * (matched_idf / idf_sum));
            if !own_matched && sec_id != usize::MAX {
                s *= META_ONLY_SEC_PENALTY;
            }
            by_doc.entry(doc_id).or_default().push((eid, sec_id, s));
        }

        // Apply per-doc boosts/penalties once per doc and compute base file scores.
        let usage = UsagePrior::load(&self.root);
        let mut doc_cands: Vec<(usize, f32, bool, Vec<(u32, usize, f32)>)> =
            Vec::with_capacity(by_doc.len());
        for (doc_id, mut secs) in by_doc {
            let sr = &self.stamps[doc_id];
            let mut mult = 1.0f32;
            let mut is_stem_or_exact = false;
            let rel = self.doc_rel(doc_id);
            let stem = rel.trim_end_matches(".md").to_lowercase();
            let file_stem = stem.rsplit('/').next().unwrap_or("");
            let (name_boosted, stem_matched) = search::match_name_boost(&self.tok, q, spec, rel);
            if name_boosted {
                mult *= NAME_BOOST;
            }
            if stem_matched {
                is_stem_or_exact = true;
            }
            if !sr.is_index && q_exact.len() >= 2 {
                if sr.title_exact_hash == q_exact_hash || search::norm_exact(file_stem) == q_exact {
                    mult *= EXACT_MATCH_BOOST;
                    is_stem_or_exact = true;
                }
            }
            if sr.is_index {
                mult *= INDEX_PENALTY;
            }
            if sr.is_superseded {
                mult *= SUPERSEDED_PENALTY;
            } else if sr.is_deprecated {
                mult *= DEPRECATED_PENALTY;
            }
            if mult != 1.0 {
                for (_, _, s) in &mut secs {
                    *s *= mult;
                }
            }
            secs.sort_by(|a, b| {
                b.2.partial_cmp(&a.2)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.0.cmp(&b.0))
            });
            let base_f = if allow_doc_cov && phrases.is_empty() && !needs_raw {
                file_score_from_secs(&secs, sr.pagerank, &acc_terms, idf_sum)
            } else {
                file_score_no_cov(&secs, sr.pagerank)
            };
            doc_cands.push((doc_id, base_f, is_stem_or_exact, secs));
        }

        doc_cands.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });

        if phrases.is_empty() && !needs_raw {
            if let Some(u) = &usage {
                if let Some(&(top_doc, top_lex, top_named, _)) = doc_cands.first() {
                    let _ = top_doc;
                    let second_lex = doc_cands.get(1).map(|&(_, s, _, _)| s).unwrap_or(0.0);
                    let denom = top_lex.max(1e-6);
                    let anchors: Vec<(&str, f32)> = doc_cands
                        .iter()
                        .take(3)
                        .enumerate()
                        .map(|(i, &(d, s, _, _))| (self.doc_rel(d), (s / denom) / ((i + 1) as f32)))
                        .collect();
                    let ctx = u.prepare_rerank(
                        &anchors,
                        RerankParams {
                            top_lex_score: top_lex,
                            second_lex_score: second_lex,
                            raw_word_count: crate::usage::raw_query_words(q),
                            idf_sum,
                            top_has_name_or_exact: top_named,
                        },
                    );
                    for (doc_id, f, _, _) in &mut doc_cands {
                        let sr = &self.stamps[*doc_id];
                        let suppressed = sr.is_index || sr.is_superseded;
                        *f = ctx.score_doc(self.doc_rel(*doc_id), *f, suppressed);
                    }
                    if !spec.has_filters() {
                        let present: rustc_hash::FxHashSet<usize> = doc_cands.iter().map(|(d, _, _, _)| *d).collect();
                        for (rel, z_score) in ctx.zero_lex_candidates() {
                            if let Some(di) = self.find_doc_id(rel) {
                                if present.contains(&di) {
                                    continue;
                                }
                                let sr = &self.stamps[di];
                                if sr.is_index || sr.is_superseded || sr.is_deprecated {
                                    continue;
                                }
                                let sec = self.default_zero_sec(di);
                                doc_cands.push((di, z_score, false, vec![(u32::MAX, sec, 0.0)]));
                            }
                        }
                    }
                    doc_cands.sort_by(|a, b| {
                        b.1.partial_cmp(&a.1)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then(a.0.cmp(&b.0))
                    });
                }
            }
            let flat: Vec<(usize, f32, Vec<(u32, usize, f32)>)> =
                doc_cands.into_iter().map(|(d, f, _, s)| (d, f, s)).collect();
            return (flatten_hits(flat, limit, per_file), approx);
        }

        let hydrate_one = |doc_id: usize, mut secs: Vec<(u32, usize, f32)>| -> Option<(f32, Vec<(u32, usize, f32)>)> {
            let hydrated = self.hydrate_doc(doc_id);
            if needs_raw && hydrated.is_none() {
                return None;
            }
            if let Some(d) = hydrated {
                let mut boosted = false;
                let mut failed: Vec<u32> = Vec::new();
                for (eid, sec_id, score) in &mut secs {
                    let raw = if *sec_id == usize::MAX {
                        format!("{} {}", d.meta.title, d.meta.description).to_lowercase()
                    } else if let Some(s) = d.sections.get(*sec_id) {
                        format!(
                            "{} {} {} {}",
                            d.meta.title,
                            d.meta.description,
                            s.headings.join(" "),
                            s.body
                        )
                        .to_lowercase()
                    } else {
                        String::new()
                    };
                    if needs_raw && !spec.passes_raw(&raw) {
                        failed.push(*eid);
                        continue;
                    }
                    let mut matched_phrase = phrases.iter().any(|p| raw.contains(p.as_str()));
                    if !matched_phrase && !raw.is_ascii() && phrases.iter().any(|p| p.is_ascii()) {
                        let folded_raw = search::fold_diacritics(&raw);
                        matched_phrase = phrases.iter().any(|p| p.is_ascii() && folded_raw.contains(p.as_str()));
                    }
                    if matched_phrase {
                        *score *= PHRASE_BOOST;
                        boosted = true;
                    }
                }
                if !failed.is_empty() {
                    secs.retain(|(eid, _, _)| !failed.contains(eid));
                    if secs.is_empty() {
                        return None;
                    }
                }
                if boosted {
                    secs.sort_by(|a, b| {
                        b.2.partial_cmp(&a.2)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then(a.0.cmp(&b.0))
                    });
                }
            }
            let exact_f = if allow_doc_cov {
                file_score_from_secs(&secs, self.stamps[doc_id].pagerank, &acc_terms, idf_sum)
            } else {
                file_score_no_cov(&secs, self.stamps[doc_id].pagerank)
            };
            Some((exact_f, secs))
        };

        let Some(u) = &usage else {
            // Exact upper-bound phrase check (unchanged static path when no usage.log exists).
            let mut confirmed: Vec<(usize, f32, Vec<(u32, usize, f32)>)> = Vec::new();
            let mut cutoff = 0.0f32;
            let mut have_enough = false;

            for (doc_id, base_f, _, secs) in doc_cands {
                if have_enough && base_f * (PHRASE_BOOST + 0.0001) * DOC_COV_BONUS_MAX < cutoff {
                    break;
                }
                let Some((exact_f, secs)) = hydrate_one(doc_id, secs) else {
                    continue;
                };
                let pos = confirmed
                    .binary_search_by(|item| {
                        exact_f
                            .partial_cmp(&item.1)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then(item.0.cmp(&doc_id))
                    })
                    .unwrap_or_else(|p| p);
                confirmed.insert(pos, (doc_id, exact_f, secs));
                let mut total_hits = 0usize;
                for (_, fscore, sc) in &confirmed {
                    total_hits += sc.len().min(per_file);
                    if total_hits >= limit {
                        have_enough = true;
                        cutoff = *fscore;
                        break;
                    }
                }
            }
            return (flatten_hits(confirmed, limit, per_file), approx);
        };

        // Two-phase exact upper-bound phrase check with usage prior:
        // Phase A: confirm exact top-3 lexical docs to pin top_lex_score and co-access anchors.
        let mut hydrated_map: FxHashMap<usize, Option<(f32, Vec<(u32, usize, f32)>)>> = FxHashMap::default();
        let mut lex_top: Vec<(usize, f32, bool)> = Vec::new();
        for (doc_id, base_f, is_named, secs) in &doc_cands {
            if lex_top.len() >= 3 && base_f * (PHRASE_BOOST + 0.0001) * DOC_COV_BONUS_MAX < lex_top[2].1 {
                break;
            }
            let res = hydrate_one(*doc_id, secs.clone());
            if let Some((exact_f, _)) = &res {
                let pos = lex_top
                    .binary_search_by(|item| {
                        exact_f
                            .partial_cmp(&item.1)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then(item.0.cmp(doc_id))
                    })
                    .unwrap_or_else(|p| p);
                lex_top.insert(pos, (*doc_id, *exact_f, *is_named));
            }
            hydrated_map.insert(*doc_id, res);
        }
        let Some(&(_, top_lex, top_named)) = lex_top.first() else {
            return (vec![], approx);
        };
        let second_lex = lex_top.get(1).map(|&(_, s, _)| s).unwrap_or(0.0);
        let denom = top_lex.max(1e-6);
        let anchors: Vec<(&str, f32)> = lex_top
            .iter()
            .take(3)
            .enumerate()
            .map(|(i, &(d, s, _))| (self.doc_rel(d), (s / denom) / ((i + 1) as f32)))
            .collect();
        let ctx = u.prepare_rerank(
            &anchors,
            RerankParams {
                top_lex_score: top_lex,
                second_lex_score: second_lex,
                raw_word_count: crate::usage::raw_query_words(q),
                idf_sum,
                top_has_name_or_exact: top_named,
            },
        );

        // Phase B: sort by exact upper bound under usage prior and hydrate only candidates >= cutoff.
        let mut present: rustc_hash::FxHashSet<usize> = rustc_hash::FxHashSet::default();
        let mut ranked_cands: Vec<(usize, f32, bool, Vec<(u32, usize, f32)>)> = Vec::with_capacity(doc_cands.len());
        for (doc_id, base_f, _, secs) in doc_cands {
            present.insert(doc_id);
            let sr = &self.stamps[doc_id];
            let suppressed = sr.is_index || sr.is_superseded;
            if let Some(cached_opt) = hydrated_map.remove(&doc_id) {
                if let Some((exact_f, exact_secs)) = cached_opt {
                    let exact_final = ctx.score_doc(self.doc_rel(doc_id), exact_f, suppressed);
                    ranked_cands.push((doc_id, exact_final, true, exact_secs));
                }
            } else {
                let ub = ctx.score_doc(self.doc_rel(doc_id), base_f * (PHRASE_BOOST + 0.0001) * DOC_COV_BONUS_MAX, suppressed);
                ranked_cands.push((doc_id, ub, false, secs));
            }
        }
        if !spec.has_filters() {
            for (rel, z_score) in ctx.zero_lex_candidates() {
                if let Some(di) = self.find_doc_id(rel) {
                    if present.contains(&di) {
                        continue;
                    }
                    let sr = &self.stamps[di];
                    if sr.is_index || sr.is_superseded || sr.is_deprecated {
                        continue;
                    }
                    let sec = self.default_zero_sec(di);
                    ranked_cands.push((di, z_score, true, vec![(u32::MAX, sec, 0.0)]));
                }
            }
        }
        ranked_cands.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });

        let mut confirmed: Vec<(usize, f32, Vec<(u32, usize, f32)>)> = Vec::new();
        let mut cutoff = 0.0f32;
        let mut have_enough = false;
        for (doc_id, score_or_ub, already_exact, secs) in ranked_cands {
            if have_enough && score_or_ub < cutoff {
                break;
            }
            let (exact_final, exact_secs) = if already_exact {
                (score_or_ub, secs)
            } else {
                let Some((exact_f, exact_secs)) = hydrate_one(doc_id, secs) else {
                    continue;
                };
                let sr = &self.stamps[doc_id];
                let suppressed = sr.is_index || sr.is_superseded;
                (ctx.score_doc(self.doc_rel(doc_id), exact_f, suppressed), exact_secs)
            };
            let pos = confirmed
                .binary_search_by(|item| {
                    exact_final
                        .partial_cmp(&item.1)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then(item.0.cmp(&doc_id))
                })
                .unwrap_or_else(|p| p);
            confirmed.insert(pos, (doc_id, exact_final, exact_secs));
            let mut total_hits = 0usize;
            for (_, fscore, sc) in &confirmed {
                total_hits += sc.len().min(per_file);
                if total_hits >= limit {
                    have_enough = true;
                    cutoff = *fscore;
                    break;
                }
            }
        }

        (flatten_hits(confirmed, limit, per_file), approx)
    }

    pub fn search_many_fuzzy(&self, queries: &[String], limit: usize, per_file: usize) -> (Vec<Hit>, Vec<(String, Vec<String>)>) {
        let fuzzy = true;
        if queries.len() == 1 {
            return self.search_spec_with_mode(&search::QuerySpec::plain(&queries[0]), limit, per_file, fuzzy);
        }
        let mut fused: FxHashMap<(usize, usize), f32> = FxHashMap::default();
        let mut approx: Vec<(String, Vec<String>)> = Vec::new();
        for q in queries {
            let (qh, qa) = self.search_spec_with_mode(&search::QuerySpec::plain(q), limit * 2, per_file, fuzzy);
            for (qt, ms) in qa {
                if !approx.iter().any(|(x, _)| x == &qt) {
                    approx.push((qt, ms));
                }
            }
            for (rank, h) in qh.iter().enumerate() {
                *fused.entry((h.doc, h.sec)).or_insert(0.0) += 1.0 / (10.0 + rank as f32);
            }
        }
        let mut file_best: FxHashMap<usize, f32> = FxHashMap::default();
        for ((d, _), s) in &fused {
            let e = file_best.entry(*d).or_insert(0.0);
            *e = e.max(*s);
        }
        let mut v: Vec<Hit> = fused
            .into_iter()
            .map(|((doc, sec), score)| Hit { doc, sec, score })
            .collect();
        v.sort_by(|a, c| {
            file_best[&c.doc]
                .partial_cmp(&file_best[&a.doc])
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.doc.cmp(&c.doc))
                .then(c.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal))
        });
        let mut per: FxHashMap<usize, usize> = FxHashMap::default();
        let mut out = Vec::new();
        for h in v {
            let c = per.entry(h.doc).or_insert(0);
            if *c >= per_file {
                continue;
            }
            *c += 1;
            out.push(h);
            if out.len() >= limit {
                break;
            }
        }
        (out, approx)
    }

    pub fn search_with_context(&self, q: &str, ctx: Option<&str>, limit: usize, per_file: usize) -> Vec<Hit> {
        self.search_with_context_mode(q, ctx, limit, per_file, false).0
    }

    pub fn search_with_context_fuzzy(&self, q: &str, ctx: Option<&str>, limit: usize, per_file: usize) -> (Vec<Hit>, Vec<(String, Vec<String>)>) {
        self.search_with_context_mode(q, ctx, limit, per_file, true)
    }

    pub fn search_files(&self, q: &str, limit: usize) -> Vec<search::FileHit> {
        let hits = self.search(q, limit, 1);
        search::dedup_file_hits(&hits, |d| self.doc_rel(d).to_string())
    }

    pub fn search_files_fuzzy(&self, q: &str, limit: usize) -> (Vec<search::FileHit>, Vec<(String, Vec<String>)>) {
        self.search_files_spec_fuzzy(&search::QuerySpec::plain(q), limit)
    }

    pub fn search_files_spec_fuzzy(&self, spec: &search::QuerySpec, limit: usize) -> (Vec<search::FileHit>, Vec<(String, Vec<String>)>) {
        let (hits, approx) = self.search_spec_fuzzy(spec, limit, 1);
        (search::dedup_file_hits(&hits, |d| self.doc_rel(d).to_string()), approx)
    }

    fn search_with_context_mode(&self, q: &str, ctx: Option<&str>, limit: usize, per_file: usize, fuzzy: bool) -> (Vec<Hit>, Vec<(String, Vec<String>)>) {
        let Some(c) = ctx.map(str::trim).filter(|s| !s.is_empty()) else {
            return self.search_spec_with_mode(&search::QuerySpec::plain(q), limit, per_file, fuzzy);
        };
        if self.tok.query_terms(q).len() > 3 {
            return self.search_spec_with_mode(&search::QuerySpec::plain(q), limit, per_file, fuzzy);
        }
        let (deep, approx) = self.search_spec_with_mode(&search::QuerySpec::plain(q), (limit * 2).max(search::CONTEXT_POOL), per_file, fuzzy);
        let secondary = self.search(c, limit * 2, per_file);
        (search::fuse_context(deep, secondary, limit, per_file), approx)
    }

    /// The query words that no indexed entry holds (see `search::unmatched_words`).
    pub fn unmatched_words(&self, q: &str) -> Vec<String> {
        search::unmatched_words(&self.tok, q, |t| self.lookup_term(t).is_some_and(|(_, df)| df > 0))
    }

    pub fn related(&self, hits: &[Hit], top_files: usize, max: usize) -> Vec<usize> {
        let mut shown: Vec<usize> = Vec::new();
        for h in hits {
            if !shown.contains(&h.doc) {
                shown.push(h.doc);
            }
        }
        let mut cand: FxHashMap<usize, f32> = FxHashMap::default();
        for (rank, &d) in shown.iter().take(top_files).enumerate() {
            let w = 1.0 / (rank as f32 + 1.0);
            let meta = self.doc_meta(d);
            for &n in &meta.near {
                let sr = &self.stamps[n];
                if shown.contains(&n) || sr.is_deprecated || sr.is_superseded {
                    continue;
                }
                if matches!(sr.role, Role::Decision | Role::Architecture) {
                    *cand.entry(n).or_insert(0.0) += w * sr.pagerank.clamp(0.25, 8.0).powf(0.5);
                }
            }
        }
        let mut v: Vec<(usize, f32)> = cand.into_iter().collect();
        v.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        v.into_iter().take(max).map(|(d, _)| d).collect()
    }

    /// Fast lightweight `Bundle` for `wake`: decodes only `title` and `description` per doc.
    pub fn to_wake_bundle(&self, opts: LoadOpts) -> Bundle {
        let mut docs = Vec::with_capacity(self.stamps.len());
        for (i, sr) in self.stamps.iter().enumerate() {
            let rel = self.doc_rel(i).to_string();
            let (title, description) = if sr.is_index || sr.is_log {
                (String::new(), String::new())
            } else {
                let mut r = Reader::new(&self.buf[sr.doc_meta_off..sr.doc_meta_off + sr.doc_meta_len]);
                let _lines = r.u32();
                let title = r.string().unwrap_or_default();
                let description = r.string().unwrap_or_default();
                (title, description)
            };
            docs.push(Doc {
                rel,
                meta: Meta { title, description, ..Default::default() },
                sections: Vec::new(),
                lines: 0,
                is_index: sr.is_index,
                is_log: sr.is_log,
                links: Vec::new(),
            });
        }
        let ignored = bundle::count_ignored(&self.root, opts);
        Bundle { root: self.root.clone(), docs, ignored }
    }

    /// Build a lightweight `Bundle` from cached metadata (no `.md` files read) for `links`.
    pub fn to_meta_bundle(&self, opts: LoadOpts) -> Bundle {
        let mut docs = Vec::with_capacity(self.stamps.len());
        for (i, sr) in self.stamps.iter().enumerate() {
            let rel = self.doc_rel(i).to_string();
            let dm = self.doc_meta(i);
            let sections = dm
                .sections
                .into_iter()
                .map(|s| Section {
                    headings: s.headings,
                    slug: s.slug,
                    body: String::new(),
                    start: s.start,
                    end: s.end,
                })
                .collect();
            docs.push(Doc {
                rel,
                meta: dm.meta,
                sections,
                lines: dm.lines,
                is_index: sr.is_index,
                is_log: sr.is_log,
                links: dm.links,
            });
        }
        let ignored = bundle::count_ignored(&self.root, opts);
        Bundle { root: self.root.clone(), docs, ignored }
    }

    // --- Builder (cold or incremental) ---

    fn build_fresh(
        root: &Path,
        disk_files: &[DiskFile],
        ignore_hash: u64,
        expected_schema: u64,
        include_log: bool,
        cdir: &Path,
        cpath: &Path,
        old: Option<&LoadedCache>,
    ) -> Result<Self> {
        let old_map: FxHashMap<&str, usize> = match old {
            Some(o) => (0..o.stamps.len()).map(|i| (o.doc_rel(i), i)).collect(),
            None => FxHashMap::default(),
        };
        let old_cutoff = old.map(|o| o.header.built_at_ns - RACY_NS).unwrap_or(i128::MIN);

        enum DocWork {
            Reused {
                old_idx: usize,
                stamp: Stamp,
                content_hash: u64,
            },
            Fresh {
                stamp: Stamp,
                content_hash: u64,
                doc: Doc,
                secs: Vec<(usize, f32, FxHashMap<String, f32>)>,
            },
        }

        let old_stamps: &[StampRow] = old.map(|o| o.stamps.as_slice()).unwrap_or(&[]);

        // Classify clean (stamp matches & not racy) vs dirty (needs read/hash/parse) first,
        // so 1-file-edited or small bundles never spin up a rayon thread pool!
        let mut dirty_indices: Vec<usize> = Vec::new();
        let mut work: Vec<Option<DocWork>> = Vec::with_capacity(disk_files.len());
        for (i, df) in disk_files.iter().enumerate() {
            let st = Stamp::from_disk(df);
            if let Some(&oi) = old_map.get(df.rel.as_str()) {
                let osr = &old_stamps[oi];
                if osr.stamp == st && st.mtime_ns < old_cutoff {
                    work.push(Some(DocWork::Reused {
                        old_idx: oi,
                        stamp: st,
                        content_hash: osr.content_hash,
                    }));
                    continue;
                }
            }
            work.push(None);
            dirty_indices.push(i);
        }

        let process_dirty = |tok: &Tokenizer, i: usize| -> Option<DocWork> {
            let df = &disk_files[i];
            let st = Stamp::from_disk(df);
            let bytes = std::fs::read(&df.path).ok()?;
            let h = xxh64(&bytes, 0);
            if let Some(&oi) = old_map.get(df.rel.as_str()) {
                if h == old_stamps[oi].content_hash {
                    return Some(DocWork::Reused {
                        old_idx: oi,
                        stamp: st,
                        content_hash: h,
                    });
                }
            }
            let text = String::from_utf8(bytes).ok()?;
            let doc = bundle::parse_doc(df.rel.clone(), &text);
            let secs = if doc.is_log && !include_log {
                Vec::new()
            } else {
                search::tokenize_doc(tok, &doc)
            };
            Some(DocWork::Fresh { stamp: st, content_hash: h, doc, secs })
        };

        let n_dirty = dirty_indices.len();
        if n_dirty <= 4 {
            let tok = Tokenizer::new();
            for &i in &dirty_indices {
                work[i] = process_dirty(&tok, i);
            }
        } else {
            let max_threads = if n_dirty <= 128 { 4 } else { 8 };
            let avail = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
            let n_threads = max_threads.min(avail).max(1);
            let dirty_results: Vec<Option<DocWork>> = if let Ok(pool) =
                rayon::ThreadPoolBuilder::new().num_threads(n_threads).build()
            {
                pool.install(|| {
                    dirty_indices
                        .par_iter()
                        .map_init(Tokenizer::new, |tok, &i| process_dirty(tok, i))
                        .collect()
                })
            } else {
                dirty_indices
                    .par_iter()
                    .map_init(Tokenizer::new, |tok, &i| process_dirty(tok, i))
                    .collect()
            };
            for (i, res) in dirty_indices.into_iter().zip(dirty_results.into_iter()) {
                work[i] = res;
            }
        }

        // Collect surviving docs (in sorted `rel` order) and build Graph.
        let mut active: Vec<(&DiskFile, DocWork)> = Vec::with_capacity(disk_files.len());
        for (df, w) in disk_files.iter().zip(work.into_iter()) {
            if let Some(w) = w {
                active.push((df, w));
            }
        }
        let doc_count = active.len();

        // Build lightweight Bundle for Graph::build (needs rel, kind, is_index, is_log, links).
        let mut graph_docs: Vec<Doc> = Vec::with_capacity(doc_count);
        for (df, w) in &active {
            match w {
                DocWork::Fresh { doc, .. } => {
                    graph_docs.push(Doc {
                        rel: doc.rel.clone(),
                        meta: Meta {
                            kind: doc.meta.kind.clone(),
                            status: doc.meta.status.clone(),
                            ..Default::default()
                        },
                        sections: Vec::new(),
                        lines: 0,
                        is_index: doc.is_index,
                        is_log: doc.is_log,
                        links: doc.links.clone(),
                    });
                }
                DocWork::Reused { old_idx, .. } => {
                    let o = old.unwrap();
                    let osr = &o.stamps[*old_idx];
                    let dm = o.doc_meta(*old_idx);
                    graph_docs.push(Doc {
                        rel: df.rel.clone(),
                        meta: Meta {
                            kind: dm.meta.kind,
                            status: dm.meta.status,
                            ..Default::default()
                        },
                        sections: Vec::new(),
                        lines: 0,
                        is_index: osr.is_index,
                        is_log: osr.is_log,
                        links: dm.links,
                    });
                }
            }
        }
        let graph = Graph::build(&Bundle {
            root: root.to_path_buf(),
            docs: graph_docs,
            ignored: Vec::new(),
        });

        // Build unified vocab + per-entry postings.
        let mut vocab_map: FxHashMap<String, u32> = FxHashMap::default();
        let mut vocab_list: Vec<String> = Vec::new();
        let mut intern = |term: &str| -> u32 {
            if let Some(&id) = vocab_map.get(term) {
                id
            } else {
                let id = vocab_list.len() as u32;
                vocab_list.push(term.to_string());
                vocab_map.insert(term.to_string(), id);
                id
            }
        };

        // Pre-intern old vocab if any doc was reused.
        let mut old_to_new_tid: Vec<u32> = Vec::new();
        if let Some(o) = old {
            old_to_new_tid.reserve(o.header.vocab_count);
            for tid in 0..o.header.vocab_count {
                let id = intern(o.vocab_term(tid));
                old_to_new_tid.push(id);
            }
        }

        // Collect per-doc section postings using temporary term IDs.
        let mut entry_meta_vec: Vec<(u32, u32, f32)> = Vec::new();
        let mut per_doc_secs: Vec<Vec<(u32, f32, Vec<(u32, f32)>)>> =
            Vec::with_capacity(doc_count);
        let mut len_sum = 0.0f32;

        for (di, (_, w)) in active.iter().enumerate() {
            match w {
                DocWork::Fresh { secs, .. } => {
                    let mut dsecs = Vec::with_capacity(secs.len());
                    for (sec_idx, len, tf) in secs {
                        let sec_u32 = if *sec_idx == usize::MAX { u32::MAX } else { *sec_idx as u32 };
                        entry_meta_vec.push((di as u32, sec_u32, *len));
                        len_sum += *len;
                        let mut pairs = Vec::with_capacity(tf.len());
                        for (term, &weight) in tf {
                            let tid = intern(term);
                            pairs.push((tid, weight));
                        }
                        dsecs.push((sec_u32, *len, pairs));
                    }
                    per_doc_secs.push(dsecs);
                }
                DocWork::Reused { old_idx, .. } => {
                    let o = old.unwrap();
                    let osr = &o.stamps[*old_idx];
                    let fwd = &o.buf[osr.fwd_off..osr.fwd_off + osr.fwd_len];
                    let mut r = Reader::new(fwd);
                    let sec_count = r.u32().unwrap_or(0) as usize;
                    let mut dsecs = Vec::with_capacity(sec_count);
                    for _ in 0..sec_count {
                        let sec_u32 = r.u32().unwrap_or(0);
                        let len = r.f32().unwrap_or(8.0);
                        let tf_count = r.u32().unwrap_or(0) as usize;
                        entry_meta_vec.push((di as u32, sec_u32, len));
                        len_sum += len;
                        let mut pairs = Vec::with_capacity(tf_count);
                        for _ in 0..tf_count {
                            let otid = r.u32().unwrap_or(0) as usize;
                            let weight = r.f32().unwrap_or(0.0);
                            pairs.push((old_to_new_tid[otid], weight));
                        }
                        dsecs.push((sec_u32, len, pairs));
                    }
                    per_doc_secs.push(dsecs);
                }
            }
        }

        // Count DF per temporary term ID and prune unused terms (df == 0).
        let mut raw_df = vec![0u32; vocab_list.len()];
        for dsecs in &per_doc_secs {
            for (_, _, pairs) in dsecs {
                for &(tid, _) in pairs {
                    raw_df[tid as usize] += 1;
                }
            }
        }

        // Sort active terms lexicographically so binary search works directly on the file!
        let mut sorted_old_tids: Vec<usize> = (0..vocab_list.len())
            .filter(|&i| raw_df[i] > 0)
            .collect();
        sorted_old_tids.sort_unstable_by(|&a, &b| vocab_list[a].cmp(&vocab_list[b]));
        let vocab_count = sorted_old_tids.len();
        let mut remap = vec![u32::MAX; vocab_list.len()];
        for (new_tid, &old_tid) in sorted_old_tids.iter().enumerate() {
            remap[old_tid] = new_tid as u32;
        }

        // Build inverted postings via 2-pass counting sort!
        let mut df_sorted = vec![0u32; vocab_count];
        let mut total_postings = 0usize;
        for (new_tid, &old_tid) in sorted_old_tids.iter().enumerate() {
            let c = raw_df[old_tid];
            df_sorted[new_tid] = c;
            total_postings += c as usize;
        }
        let mut post_starts = vec![0usize; vocab_count];
        let mut cursor = 0usize;
        for tid in 0..vocab_count {
            post_starts[tid] = cursor;
            cursor += df_sorted[tid] as usize;
        }
        let mut post_write = post_starts.clone();
        let mut inv_postings: Vec<(u32, f32)> = vec![(0, 0.0); total_postings];

        // Also build Section 4 (forward postings) with remapped term IDs!
        let mut fwd_buf = Writer::new();
        let mut fwd_spans: Vec<(u64, u32)> = Vec::with_capacity(doc_count);
        let mut eid = 0u32;
        for dsecs in &per_doc_secs {
            let start = fwd_buf.0.len() as u64;
            fwd_buf.u32(dsecs.len() as u32);
            for (sec_u32, len, pairs) in dsecs {
                fwd_buf.u32(*sec_u32);
                fwd_buf.f32(*len);
                fwd_buf.u32(pairs.len() as u32);
                for &(old_tid, weight) in pairs {
                    let new_tid = remap[old_tid as usize];
                    fwd_buf.u32(new_tid);
                    fwd_buf.f32(weight);
                    let pos = post_write[new_tid as usize];
                    inv_postings[pos] = (eid, weight);
                    post_write[new_tid as usize] = pos + 1;
                }
                eid += 1;
            }
            let blen = (fwd_buf.0.len() as u64 - start) as u32;
            fwd_spans.push((start, blen));
        }

        // Build Section 2 (docs_meta).
        let mut docs_buf = Writer::new();
        let mut doc_spans: Vec<(u64, u32)> = Vec::with_capacity(doc_count);
        for (di, (_, w)) in active.iter().enumerate() {
            let start = docs_buf.0.len() as u64;
            match w {
                DocWork::Fresh { doc, .. } => {
                    encode_doc_meta(&mut docs_buf, doc, &graph.near[di]);
                }
                DocWork::Reused { old_idx, .. } => {
                    let o = old.unwrap();
                    let dm = o.doc_meta(*old_idx);
                    docs_buf.u32(dm.lines as u32);
                    docs_buf.str(&dm.meta.title);
                    docs_buf.str(&dm.meta.description);
                    docs_buf.str(&dm.meta.kind);
                    docs_buf.str(&dm.meta.status);
                    docs_buf.str(&dm.meta.superseded_by);
                    docs_buf.str(&dm.meta.stale_after);
                    docs_buf.str(&dm.meta.date);
                    docs_buf.u8(dm.meta.trust_tier.to_u8());
                    docs_buf.u8(u8::from(dm.meta.stale_verification));
                    docs_buf.str(&dm.meta.generated_at);
                    docs_buf.u32(dm.meta.epistemic.len() as u32);
                    for (k, t) in &dm.meta.epistemic {
                        docs_buf.u8(k.to_u8());
                        docs_buf.str(t);
                    }
                    docs_buf.strs(&dm.meta.tags);
                    docs_buf.strs(&dm.meta.keywords);
                    docs_buf.strs(&dm.meta.aliases);
                    docs_buf.strs(&dm.meta.applies_to);
                    docs_buf.strs(&dm.meta.covers);
                    docs_buf.strs(&dm.links);
                    docs_buf.u32(graph.near[di].len() as u32);
                    for &n in &graph.near[di] {
                        docs_buf.u32(n as u32);
                    }
                    docs_buf.u32(dm.sections.len() as u32);
                    for s in &dm.sections {
                        docs_buf.strs(&s.headings);
                        docs_buf.str(&s.slug);
                        docs_buf.u32(s.start as u32);
                        docs_buf.u32(s.end as u32);
                        docs_buf.u32(s.body_len as u32);
                    }
                }
            }
            let blen = (docs_buf.0.len() as u64 - start) as u32;
            doc_spans.push((start, blen));
        }

        // Build Section 1 (stamps).
        let mut stamps_buf = Writer::new();
        for (di, (df, w)) in active.iter().enumerate() {
            let (st, ch, is_index, is_log, is_dep, is_sup, date_ym, title_exact_hash) = match w {
                DocWork::Fresh { stamp, content_hash, doc, .. } => (
                    *stamp,
                    *content_hash,
                    doc.is_index,
                    doc.is_log,
                    doc.meta.status.eq_ignore_ascii_case("deprecated"),
                    doc.meta.is_superseded(),
                    doc.meta.date_ym(),
                    xxh64(search::norm_exact(&doc.meta.title).as_bytes(), 0xE7A1),
                ),
                DocWork::Reused { old_idx, stamp, content_hash } => {
                    let osr = &old.unwrap().stamps[*old_idx];
                    (
                        *stamp,
                        *content_hash,
                        osr.is_index,
                        osr.is_log,
                        osr.is_deprecated,
                        osr.is_superseded,
                        osr.date_ym,
                        osr.title_exact_hash,
                    )
                }
            };
            stamps_buf.str(&df.rel);
            stamps_buf.u64(st.size);
            stamps_buf.i128(st.mtime_ns);
            stamps_buf.i128(st.ctime_ns);
            stamps_buf.u64(st.ino);
            stamps_buf.u64(ch);
            stamps_buf.u64(doc_spans[di].0);
            stamps_buf.u32(doc_spans[di].1);
            stamps_buf.u64(fwd_spans[di].0);
            stamps_buf.u32(fwd_spans[di].1);
            stamps_buf.f32(graph.rank[di]);
            stamps_buf.u8(role_to_u8(graph.roles[di]));
            let dflags = (is_index as u8)
                | ((is_log as u8) << 1)
                | ((is_dep as u8) << 2)
                | ((is_sup as u8) << 3);
            stamps_buf.u8(dflags);
            stamps_buf.u16(0);
            stamps_buf.u32(date_ym);
            stamps_buf.u64(title_exact_hash);
        }

        // Build Section 3 (inverted).
        let mut vocab_strings = Vec::new();
        let mut vocab_index = Writer::with_capacity(vocab_count * 16);
        for (new_tid, &old_tid) in sorted_old_tids.iter().enumerate() {
            let term = &vocab_list[old_tid];
            let t_off = vocab_strings.len() as u32;
            let t_len = term.len() as u32;
            vocab_strings.extend_from_slice(term.as_bytes());
            let p_off = (post_starts[new_tid] * 8) as u32;
            vocab_index.u32(t_off);
            vocab_index.u32(t_len);
            vocab_index.u32(p_off);
            vocab_index.u32(df_sorted[new_tid]);
        }

        let mut inv_buf = Writer::with_capacity(
            entry_meta_vec.len() * 12 + vocab_index.0.len() + 4 + vocab_strings.len() + total_postings * 8,
        );
        for &(doc_u32, sec_u32, len) in &entry_meta_vec {
            inv_buf.u32(doc_u32);
            inv_buf.u32(sec_u32);
            inv_buf.f32(len);
        }
        inv_buf.0.extend_from_slice(&vocab_index.0);
        inv_buf.u32(vocab_strings.len() as u32);
        inv_buf.0.extend_from_slice(&vocab_strings);
        for &(peid, pw) in &inv_postings {
            inv_buf.u32(peid);
            inv_buf.f32(pw);
        }

        // Assemble final file.
        let built_at_ns = now_ns();
        let entry_count = entry_meta_vec.len();
        let avglen = if entry_count == 0 { 1.0 } else { len_sum / entry_count as f32 };
        let stamps_offset = HEADER_LEN as u64;
        let docs_offset = stamps_offset + stamps_buf.0.len() as u64;
        let inverted_offset = docs_offset + docs_buf.0.len() as u64;
        let forward_offset = inverted_offset + inv_buf.0.len() as u64;

        let mut out = Writer::with_capacity(forward_offset as usize + fwd_buf.0.len());
        out.0.extend_from_slice(MAGIC);
        out.u32(FORMAT_VERSION);
        out.u64(0); // placeholder for payload_checksum
        out.u64(expected_schema);
        out.u64(ignore_hash);
        out.i128(built_at_ns);
        out.u32(doc_count as u32);
        out.u32(entry_count as u32);
        out.u32(vocab_count as u32);
        out.f32(avglen);
        out.u32(include_log as u32);
        out.u64(stamps_offset);
        out.u64(docs_offset);
        out.u64(inverted_offset);
        out.u64(forward_offset);
        debug_assert_eq!(out.0.len(), HEADER_LEN);

        out.0.extend_from_slice(&stamps_buf.0);
        out.0.extend_from_slice(&docs_buf.0);
        out.0.extend_from_slice(&inv_buf.0);
        out.0.extend_from_slice(&fwd_buf.0);

        let checksum = xxh64(&out.0[20..], 0);
        out.0[12..20].copy_from_slice(&checksum.to_le_bytes());

        // Atomic write; silently ignored if read-only.
        atomic_write(cdir, cpath, &out.0);

        let (header, stamps, vi_off, vs_off, ip_off) =
            parse_header_and_stamps(&out.0, expected_schema, ignore_hash, include_log)
                .expect("freshly serialized cache must parse");
        Ok(LoadedCache {
            root: root.to_path_buf(),
            buf: CacheBuf::Vec(out.0),
            header,
            stamps,
            vocab_index_off: vi_off,
            vocab_str_off: vs_off,
            inv_postings_off: ip_off,
            tok: Tokenizer::new(),
        })
    }
}

#[inline]
fn file_score_no_cov(secs: &[(u32, usize, f32)], pagerank: f32) -> f32 {
    let mut f = 0.0f32;
    if let Some(s0) = secs.first() {
        f = s0.2;
    }
    if let Some(s1) = secs.get(1) {
        f += SECOND_SECTION_SHARE * s1.2;
    }
    f * pagerank.clamp(0.25, 8.0).powf(PR_ALPHA)
}

#[inline]
fn file_score_from_secs(
    secs: &[(u32, usize, f32)],
    pagerank: f32,
    acc_terms: &FxHashMap<u32, SmallVec<[(u16, f32); 8]>>,
    idf_sum: f32,
) -> f32 {
    let mut f = 0.0f32;
    let mut best_idf = 0.0f32;
    if let Some(s0) = secs.first() {
        f = s0.2;
        if let Some(th) = acc_terms.get(&s0.0) {
            best_idf = th.iter().map(|&(_, idf)| idf).sum();
        }
    }
    if let Some(s1) = secs.get(1) {
        f += SECOND_SECTION_SHARE * s1.2;
    }
    if secs.len() > 1 {
        let mut union: FxHashMap<u16, f32> = FxHashMap::default();
        for &(eid, _, _) in secs {
            if let Some(th) = acc_terms.get(&eid) {
                for &(ti, idf) in th {
                    union.entry(ti).and_modify(|cur| *cur = cur.max(idf)).or_insert(idf);
                }
            }
        }
        let union_idf: f32 = union.values().sum();
        if union_idf > best_idf {
            let sec_cov = 0.5 + 0.5 * (best_idf / idf_sum);
            let doc_cov = 0.5 + 0.5 * (union_idf / idf_sum);
            f *= (doc_cov / sec_cov).min(DOC_COV_BONUS_MAX);
        }
    }
    f * pagerank.clamp(0.25, 8.0).powf(PR_ALPHA)
}

fn flatten_hits(
    docs: Vec<(usize, f32, Vec<(u32, usize, f32)>)>,
    limit: usize,
    per_file: usize,
) -> Vec<Hit> {
    let mut out = Vec::with_capacity(limit);
    for (doc_id, _, secs) in docs {
        for (_, sec_id, score) in secs.into_iter().take(per_file) {
            out.push(Hit { doc: doc_id, sec: sec_id, score });
            if out.len() >= limit {
                return out;
            }
        }
    }
    out
}
