//! Loading a bundle: concept files, their frontmatter, and their sections.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const FENCE_BT: &str = "\x60\x60\x60";
const FENCE_TL: &str = "~~~";

/// OKF v0.3 §5.3 verification trust tier derived strictly from current `verified` entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TrustTier {
    HumanReviewed,
    MachineConfirmed,
    #[default]
    Unverified,
}

impl TrustTier {
    pub fn as_str(self) -> &'static str {
        match self {
            TrustTier::HumanReviewed => "human-reviewed",
            TrustTier::MachineConfirmed => "machine-confirmed",
            TrustTier::Unverified => "unverified",
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            TrustTier::Unverified => 0,
            TrustTier::MachineConfirmed => 1,
            TrustTier::HumanReviewed => 2,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            2 => TrustTier::HumanReviewed,
            1 => TrustTier::MachineConfirmed,
            _ => TrustTier::Unverified,
        }
    }
}

/// Typed epistemic relationship parsed from OKF v0.3 §4.1 `x-kc-*` (or legacy unprefixed) keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EpistemicKind {
    Supersedes,
    Contradicts,
    Corroborates,
    Extends,
    Complements,
}

impl EpistemicKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EpistemicKind::Supersedes => "SUPERSEDES",
            EpistemicKind::Contradicts => "CONTRADICTS",
            EpistemicKind::Corroborates => "CORROBORATES",
            EpistemicKind::Extends => "EXTENDS",
            EpistemicKind::Complements => "COMPLEMENTS",
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            EpistemicKind::Supersedes => 0,
            EpistemicKind::Contradicts => 1,
            EpistemicKind::Corroborates => 2,
            EpistemicKind::Extends => 3,
            EpistemicKind::Complements => 4,
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(EpistemicKind::Supersedes),
            1 => Some(EpistemicKind::Contradicts),
            2 => Some(EpistemicKind::Corroborates),
            3 => Some(EpistemicKind::Extends),
            4 => Some(EpistemicKind::Complements),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub keywords: Vec<String>,
    pub aliases: Vec<String>,
    pub kind: String,
    pub status: String,
    pub applies_to: Vec<String>,
    pub covers: Vec<String>,
    pub superseded_by: String,
    pub stale_after: String,
    /// YYYY-MM-DD or YYYY-MM date from filename prefix or frontmatter (verified/generated).
    pub date: String,
    /// HH:MM from the same frontmatter field as `date`, when it carries a time.
    pub time: String,
    /// OKF v0.3 §5.3 trust tier from current `verified` entries (`verified.at >= generated.at`).
    pub trust_tier: TrustTier,
    /// True when `verified` entries exist with dates, `generated.at` exists, and every dated `verified.at < generated.at`.
    pub stale_verification: bool,
    /// Raw `generated.at` timestamp string when present.
    pub generated_at: String,
    /// Resolved bundle-relative typed epistemic edges (`x-kc-*` or legacy unprefixed).
    pub epistemic: Vec<(EpistemicKind, String)>,
    /// Resolved bundle-relative `.md` paths from `sources:` (not stored in `.okfcache`).
    pub source_refs: Vec<String>,
}

/// Decode RFC 3986 `%XX` percent-encoding into UTF-8, leaving invalid sequences literal.
pub fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Encode spaces and unsafe path chars for RFC 3986 relative markdown links.
pub fn percent_encode_path(rel_posix: &str) -> String {
    let mut out = String::with_capacity(rel_posix.len());
    for b in rel_posix.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parse an exact `YYYY-MM-DD` date (UTC midnight) or RFC 3339 timestamp with explicit offset.
/// Naive datetimes without an offset and strings with control characters return `None`.
pub fn parse_rfc3339_or_date(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    if s.chars()
        .any(|c| (c as u32) < 0x20 || c == '\x7f' || matches!(c, '\u{0085}' | '\u{2028}' | '\u{2029}'))
    {
        return None;
    }
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if t.len() == 10 && t.as_bytes()[4] == b'-' && t.as_bytes()[7] == b'-' {
        let d = chrono::NaiveDate::parse_from_str(t, "%Y-%m-%d").ok()?;
        let ndt = d.and_hms_opt(0, 0, 0)?;
        return Some(chrono::DateTime::from_naive_utc_and_offset(ndt, chrono::Utc));
    }
    let mut norm = t.to_string();
    if norm.len() > 11 && norm.as_bytes()[10] == b' ' {
        norm.replace_range(10..11, "T");
    }
    if norm.ends_with('z') {
        norm.pop();
        norm.push('Z');
    }
    chrono::DateTime::parse_from_rfc3339(&norm)
        .ok()
        .map(|dt| dt.with_timezone(&chrono::Utc))
}

/// Single source of truth for OKF v0.3 §5.5 & §11.2 `stale_after` evaluation.
/// Empty `stale_after` is not stale. Unparseable non-empty `stale_after` fails closed (`true`).
/// Also supports `<N>d` relative to `doc_date` (YYYY-MM-DD).
pub fn is_stale_after(stale_after: &str, doc_date: &str, now_utc: chrono::DateTime<chrono::Utc>) -> bool {
    let s = stale_after.trim();
    if s.is_empty() {
        return false;
    }
    if let Some(dt) = parse_rfc3339_or_date(s) {
        return now_utc >= dt;
    }
    if let Some(days_str) = s.strip_suffix('d') {
        if !days_str.is_empty() && days_str.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(days) = days_str.parse::<i64>() {
                if let Ok(d0) = chrono::NaiveDate::parse_from_str(doc_date.get(..10).unwrap_or(""), "%Y-%m-%d") {
                    return (now_utc.date_naive() - d0).num_days() > days;
                }
            }
        }
    }
    true
}

impl Meta {
    pub fn is_superseded(&self) -> bool {
        self.status.eq_ignore_ascii_case("superseded")
            || (!self.superseded_by.is_empty() && self.status.eq_ignore_ascii_case("deprecated"))
    }

    /// Numeric YYYYMM for recency comparison, or 0 if no date is known.
    pub fn date_ym(&self) -> u32 {
        parse_date_ym(&self.date)
    }
}

pub fn parse_date_ym(s: &str) -> u32 {
    let bytes = s.as_bytes();
    if bytes.len() >= 7 && bytes[4] == b'-' {
        let y = std::str::from_utf8(&bytes[0..4]).ok().and_then(|x| x.parse::<u32>().ok());
        let m = std::str::from_utf8(&bytes[5..7]).ok().and_then(|x| x.parse::<u32>().ok());
        if let (Some(y), Some(m)) = (y, m) {
            if (2000..=2100).contains(&y) && (1..=12).contains(&m) {
                return y * 100 + m;
            }
        }
    }
    0
}

#[derive(Debug, Clone)]
pub struct Section {
    /// Heading path, outermost first. Empty for the text before the first heading.
    pub headings: Vec<String>,
    pub slug: String,
    pub body: String,
    /// 1-based line range in the file, inclusive.
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone)]
pub struct Doc {
    /// Path relative to the bundle root, with forward slashes.
    pub rel: String,
    pub meta: Meta,
    pub sections: Vec<Section>,
    pub lines: usize,
    pub is_index: bool,
    pub is_log: bool,
    /// Link targets, as bundle-relative paths of .md files.
    pub links: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LoadOpts {
    /// Skip paths listed in `.okfignore` at the bundle root.
    pub ignore: bool,
    /// When `ignore` is true, count ignored concept files per `.okfignore` entry without parsing them.
    pub count_ignored: bool,
}

#[derive(Debug, Clone)]
pub struct IgnoredEntry {
    pub pattern: String,
    pub count: usize,
}

pub struct Bundle {
    pub root: PathBuf,
    pub docs: Vec<Doc>,
    pub ignored: Vec<IgnoredEntry>,
}

struct IgnoreRule {
    raw: String,
    norm: String,
    prefix: String,
    is_dir: bool,
}

/// A .okfignore larger than this is not read.
const MAX_IGNORE_BYTES: u64 = 1 << 20;

/// The bytes of `<root>/.okfignore`, read only when it is a regular file of a sane size:
/// a FIFO or a device there would block the load. Empty otherwise.
fn read_ignore_file(root: &Path) -> Vec<u8> {
    let path = root.join(".okfignore");
    match std::fs::metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= MAX_IGNORE_BYTES => std::fs::read(&path).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn read_ignore_rules(root: &Path) -> Vec<IgnoreRule> {
    let Ok(text) = String::from_utf8(read_ignore_file(root)) else {
        return Vec::new();
    };
    let mut rules = Vec::new();
    for line in text.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with('#') {
            continue;
        }
        let is_dir = raw.ends_with('/');
        let norm = raw
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches('/')
            .trim_end_matches('/')
            .to_string();
        if norm.is_empty() {
            continue;
        }
        let prefix = format!("{norm}/");
        rules.push(IgnoreRule { raw: raw.to_string(), norm, prefix, is_dir });
    }
    rules
}

fn is_ignored(rules: &[IgnoreRule], rel: &str, is_dir: bool) -> bool {
    rules.iter().any(|r| {
        if r.is_dir {
            (is_dir && rel == r.norm) || rel.starts_with(&r.prefix)
        } else {
            rel == r.norm || rel.starts_with(&r.prefix)
        }
    })
}

fn is_concept_md(path: &Path) -> bool {
    if path.extension().map(|x| x != "md").unwrap_or(true) {
        return false;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name != "index.md" && name != "log.md"
}

fn count_ignored_entry(root: &Path, rule: &IgnoreRule) -> usize {
    let target = root.join(&rule.norm);
    let Ok(meta) = std::fs::metadata(&target) else {
        return 0;
    };
    let canon = canon_root(root);
    if !resolves_inside(&canon, &target) {
        return 0;
    }
    if meta.is_dir() {
        WalkDir::new(&target)
            .follow_links(true)
            .into_iter()
            .filter_entry(|e| {
                e.depth() == 0
                    || (!e.file_name().to_string_lossy().starts_with('.')
                        && !(e.path_is_symlink() && !resolves_inside(&canon, e.path())))
            })
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && is_concept_md(e.path()))
            .count()
    } else if !rule.is_dir && meta.is_file() && is_concept_md(&target) {
        1
    } else {
        0
    }
}

/// The nearest .okf/ from start upward, stopping at the git root (a folder with .git).
pub fn discover(start: &Path) -> Result<PathBuf> {
    let mut d = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    loop {
        if d.file_name().map(|n| n == ".okf").unwrap_or(false) && d.is_dir() {
            return Ok(d);
        }
        let b = d.join(".okf");
        if b.is_dir() {
            return Ok(b);
        }
        if d.join(".git").exists() {
            break;
        }
        match d.parent() {
            Some(p) => d = p.to_path_buf(),
            None => break,
        }
    }
    bail!("no .okf/ bundle found from {} up to its git root; pass --bundle", start.display())
}

/// A filesystem path that runs through a `.okf/` folder, split into (bundle root, path inside the bundle).
/// `p` may be absolute, start with `~/`, or be relative to `cwd`. The deepest `.okf` component that is a
/// real folder wins. None when the path names no existing `.okf/` folder, or nothing inside it.
pub fn split_bundle_path(p: &str, cwd: &Path) -> Option<(PathBuf, String)> {
    let full = match p.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME")?).join(rest),
        None if Path::new(p).is_absolute() => PathBuf::from(p),
        None => cwd.join(p),
    };
    let comps: Vec<_> = full.components().collect();
    for i in (0..comps.len().saturating_sub(1)).rev() {
        if comps[i].as_os_str() != ".okf" {
            continue;
        }
        let root: PathBuf = comps[..=i].iter().collect();
        if !root.is_dir() {
            continue;
        }
        let rel: Vec<String> = comps[i + 1..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        return Some((root, rel.join("/")));
    }
    None
}

/// Find all `.okf/` bundles below `start` up to `max_depth` directory levels.
/// Skips build/dependency folders and hidden folders except `.okf` and `.dotfiles`.
pub fn discover_below(start: &Path, max_depth: usize) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut seen: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    let skip_dirs = [
        "node_modules", "target", ".git", "venv", ".venv", "dist", "build",
        "__pycache__", ".next", ".turbo", "Library", "Applications", "Movies",
        "Music", "Pictures", "Downloads", "Desktop", "Public",
    ];
    let mut stack: Vec<(PathBuf, usize)> = vec![(start.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let okf = dir.join(".okf");
        if okf.is_dir() {
            let canon = std::fs::canonicalize(&okf).unwrap_or(okf);
            if seen.insert(canon.clone()) {
                found.push(canon);
            }
        }
        if depth >= max_depth {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else { continue };
            if name_str == ".okf" {
                continue;
            }
            if name_str.starts_with('.') && name_str != ".dotfiles" {
                continue;
            }
            if skip_dirs.contains(&name_str) {
                continue;
            }
            stack.push((entry.path(), depth + 1));
        }
    }
    found.sort();
    found
}

/// Discover sibling bundles across the enclosing workspace root (and `~/.dotfiles/.okf`).
pub fn discover_workspace_bundles(cwd: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let canon_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    // Walk up to find a workspace-style root (e.g. ~/workspace/<client> or ~/workspace)
    if let Ok(home) = std::env::var("HOME") {
        let home_p = PathBuf::from(&home);
        let ws = home_p.join("workspace");
        if canon_cwd.starts_with(&ws) {
            roots.push(ws);
        } else if let Some(parent) = canon_cwd.parent() {
            roots.push(parent.to_path_buf());
        }
        let dot_okf = home_p.join(".dotfiles/.okf");
        if dot_okf.is_dir() {
            roots.push(home_p.join(".dotfiles"));
        }
    } else if let Some(parent) = canon_cwd.parent() {
        roots.push(parent.to_path_buf());
    }
    let mut seen: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for r in roots {
        for b in discover_below(&r, 4) {
            if seen.insert(b.clone()) {
                out.push(b);
            }
        }
    }
    out.sort();
    out
}

pub struct DiskFile {
    pub rel: String,
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
    pub ino: u64,
}

pub fn ignore_file_bytes(root: &Path, ignore: bool) -> Vec<u8> {
    if !ignore {
        return Vec::new();
    }
    read_ignore_file(root)
}

pub fn count_ignored(root: &Path, opts: LoadOpts) -> Vec<IgnoredEntry> {
    if !opts.ignore || !opts.count_ignored {
        return Vec::new();
    }
    let rules = read_ignore_rules(root);
    rules
        .iter()
        .map(|r| IgnoredEntry { pattern: r.raw.clone(), count: count_ignored_entry(root, r) })
        .collect()
}

pub fn collect_disk_files(root: &Path, opts: LoadOpts) -> Vec<DiskFile> {
    let rules = if opts.ignore { read_ignore_rules(root) } else { Vec::new() };
    #[cfg(target_os = "macos")]
    let mut out = collect_macos_bulk(root, &rules);
    #[cfg(not(target_os = "macos"))]
    let mut out = collect_par_stat(root, &rules);
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

fn collect_par_stat(root: &Path, rules: &[IgnoreRule]) -> Vec<DiskFile> {
    use rayon::prelude::*;
    use std::os::unix::fs::MetadataExt;
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    let mut candidates: Vec<(PathBuf, String)> = Vec::new();
    let canon = std::cell::OnceCell::new();
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let fname = entry.file_name();
            let Some(name_str) = fname.to_str() else { continue };
            if name_str.starts_with('.') {
                continue;
            }
            let rel = if prefix.is_empty() {
                name_str.to_string()
            } else {
                format!("{prefix}/{name_str}")
            };
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() {
                if !rules.is_empty() && is_ignored(rules, &rel, true) {
                    continue;
                }
                stack.push((path, rel));
            } else if ft.is_file() {
                if !name_str.ends_with(".md") {
                    continue;
                }
                if !rules.is_empty() && is_ignored(rules, &rel, false) {
                    continue;
                }
                candidates.push((path, rel));
            } else if ft.is_symlink() {
                if !resolves_inside(canon.get_or_init(|| canon_root(root)), &path) {
                    continue;
                }
                let Ok(m) = std::fs::metadata(&path) else { continue };
                if m.is_dir() {
                    if !rules.is_empty() && is_ignored(rules, &rel, true) {
                        continue;
                    }
                    stack.push((path, rel));
                } else if m.is_file() && name_str.ends_with(".md") {
                    if !rules.is_empty() && is_ignored(rules, &rel, false) {
                        continue;
                    }
                    candidates.push((path, rel));
                }
            }
        }
    }
    let stat_one = |(path, rel): (PathBuf, String)| -> Option<DiskFile> {
        let meta = std::fs::metadata(&path).ok()?;
        Some(DiskFile {
            rel,
            path,
            size: meta.len(),
            mtime_ns: meta.mtime() as i128 * 1_000_000_000 + meta.mtime_nsec() as i128,
            ctime_ns: meta.ctime() as i128 * 1_000_000_000 + meta.ctime_nsec() as i128,
            ino: meta.ino(),
        })
    };
    if candidates.len() < 32 {
        candidates.into_iter().filter_map(stat_one).collect()
    } else {
        candidates.into_par_iter().filter_map(stat_one).collect()
    }
}

#[cfg(target_os = "macos")]
fn collect_macos_bulk(root: &Path, rules: &[IgnoreRule]) -> Vec<DiskFile> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    #[repr(C)]
    struct AttrList {
        bitmapcount: u16,
        reserved: u16,
        commonattr: u32,
        volattr: u32,
        dirattr: u32,
        fileattr: u32,
        forkattr: u32,
    }

    const ATTR_BIT_MAP_COUNT: u16 = 5;
    const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
    const ATTR_CMN_NAME: u32 = 0x0000_0001;
    const ATTR_CMN_OBJTYPE: u32 = 0x0000_0008;
    const ATTR_CMN_MODTIME: u32 = 0x0000_0400;
    const ATTR_CMN_CHGTIME: u32 = 0x0000_0800;
    const ATTR_CMN_FILEID: u32 = 0x0200_0000;
    const ATTR_FILE_DATALENGTH: u32 = 0x0000_0200;
    const VREG: u32 = 1;
    const VDIR: u32 = 2;
    const VLNK: u32 = 5;
    const O_RDONLY: i32 = 0x0000;
    const O_DIRECTORY: i32 = 0x0010_0000;

    unsafe extern "C" {
        fn open(path: *const std::ffi::c_char, oflag: i32, ...) -> i32;
        fn close(fd: i32) -> i32;
        fn getattrlistbulk(
            dirfd: i32,
            attrlist: *mut AttrList,
            attrbuf: *mut u8,
            bufsize: usize,
            options: u64,
        ) -> i32;
    }

    let mut attrlist = AttrList {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: ATTR_CMN_RETURNED_ATTRS
            | ATTR_CMN_NAME
            | ATTR_CMN_OBJTYPE
            | ATTR_CMN_MODTIME
            | ATTR_CMN_CHGTIME
            | ATTR_CMN_FILEID,
        volattr: 0,
        dirattr: 0,
        fileattr: ATTR_FILE_DATALENGTH,
        forkattr: 0,
    };

    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    let mut buf = vec![0u8; 64 * 1024];
    let canon = std::cell::OnceCell::new();

    while let Some((dir, prefix)) = stack.pop() {
        let Ok(cpath) = CString::new(dir.as_os_str().as_bytes()) else { continue };
        let fd = unsafe { open(cpath.as_ptr(), O_RDONLY | O_DIRECTORY) };
        if fd < 0 {
            continue;
        }
        let mut fallback = false;
        loop {
            let count = unsafe {
                getattrlistbulk(fd, &mut attrlist, buf.as_mut_ptr(), buf.len(), 0)
            };
            if count < 0 {
                fallback = true;
                break;
            }
            if count == 0 {
                break;
            }
            let mut off = 0usize;
            for _ in 0..count {
                if off + 4 > buf.len() {
                    break;
                }
                let rec_len = u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
                if rec_len < 4 || off + rec_len > buf.len() {
                    break;
                }
                let rec = &buf[off..off + rec_len];
                off += rec_len;

                let mut p = 4usize;
                // returned_attrs: 5 * u32 = 20 bytes
                if p + 20 > rec.len() {
                    continue;
                }
                let ret_cmn = u32::from_le_bytes(rec[p..p + 4].try_into().unwrap());
                let ret_file = u32::from_le_bytes(rec[p + 12..p + 16].try_into().unwrap());
                p += 20;

                if (ret_cmn & ATTR_CMN_NAME) == 0 {
                    continue;
                }
                if p + 8 > rec.len() {
                    continue;
                }
                let name_off = i32::from_le_bytes(rec[p..p + 4].try_into().unwrap()) as isize;
                let name_len = u32::from_le_bytes(rec[p + 4..p + 8].try_into().unwrap()) as usize;
                let name_start = (p as isize + name_off) as usize;
                p += 8;
                if name_len == 0 || name_start + name_len > rec.len() {
                    continue;
                }
                let raw_name = &rec[name_start..name_start + name_len];
                let trimmed = raw_name.strip_suffix(&[0]).unwrap_or(raw_name);
                let Ok(name_str) = std::str::from_utf8(trimmed) else { continue };
                if name_str.starts_with('.') {
                    continue;
                }

                let obj_type = if (ret_cmn & ATTR_CMN_OBJTYPE) != 0 && p + 4 <= rec.len() {
                    let v = u32::from_le_bytes(rec[p..p + 4].try_into().unwrap());
                    p += 4;
                    v
                } else {
                    0
                };

                let mut mtime_ns = 0i128;
                if (ret_cmn & ATTR_CMN_MODTIME) != 0 && p + 16 <= rec.len() {
                    let sec = i64::from_le_bytes(rec[p..p + 8].try_into().unwrap()) as i128;
                    let nsec = i64::from_le_bytes(rec[p + 8..p + 16].try_into().unwrap()) as i128;
                    mtime_ns = sec * 1_000_000_000 + nsec;
                    p += 16;
                }

                let mut ctime_ns = 0i128;
                if (ret_cmn & ATTR_CMN_CHGTIME) != 0 && p + 16 <= rec.len() {
                    let sec = i64::from_le_bytes(rec[p..p + 8].try_into().unwrap()) as i128;
                    let nsec = i64::from_le_bytes(rec[p + 8..p + 16].try_into().unwrap()) as i128;
                    ctime_ns = sec * 1_000_000_000 + nsec;
                    p += 16;
                }

                let mut ino = 0u64;
                if (ret_cmn & ATTR_CMN_FILEID) != 0 && p + 8 <= rec.len() {
                    ino = u64::from_le_bytes(rec[p..p + 8].try_into().unwrap());
                    p += 8;
                }

                let mut size = 0u64;
                let has_size = (ret_file & ATTR_FILE_DATALENGTH) != 0 && p + 8 <= rec.len();
                if has_size {
                    size = i64::from_le_bytes(rec[p..p + 8].try_into().unwrap()) as u64;
                }

                let rel = if prefix.is_empty() {
                    name_str.to_string()
                } else {
                    format!("{prefix}/{name_str}")
                };
                let path = dir.join(name_str);

                if obj_type == VDIR {
                    if !rules.is_empty() && is_ignored(rules, &rel, true) {
                        continue;
                    }
                    stack.push((path, rel));
                } else if obj_type == VREG {
                    if !name_str.ends_with(".md") {
                        continue;
                    }
                    if !rules.is_empty() && is_ignored(rules, &rel, false) {
                        continue;
                    }
                    if !has_size || (ret_cmn & (ATTR_CMN_MODTIME | ATTR_CMN_CHGTIME | ATTR_CMN_FILEID))
                        != (ATTR_CMN_MODTIME | ATTR_CMN_CHGTIME | ATTR_CMN_FILEID)
                    {
                        if let Ok(m) = std::fs::metadata(&path) {
                            out.push(DiskFile {
                                rel,
                                path,
                                size: m.len(),
                                mtime_ns: m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128,
                                ctime_ns: m.ctime() as i128 * 1_000_000_000 + m.ctime_nsec() as i128,
                                ino: m.ino(),
                            });
                        }
                    } else {
                        out.push(DiskFile { rel, path, size, mtime_ns, ctime_ns, ino });
                    }
                } else if obj_type == VLNK {
                    if !resolves_inside(canon.get_or_init(|| canon_root(root)), &path) {
                        continue;
                    }
                    let Ok(m) = std::fs::metadata(&path) else { continue };
                    if m.is_dir() {
                        if !rules.is_empty() && is_ignored(rules, &rel, true) {
                            continue;
                        }
                        stack.push((path, rel));
                    } else if m.is_file() && name_str.ends_with(".md") {
                        if !rules.is_empty() && is_ignored(rules, &rel, false) {
                            continue;
                        }
                        out.push(DiskFile {
                            rel,
                            path,
                            size: m.len(),
                            mtime_ns: m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128,
                            ctime_ns: m.ctime() as i128 * 1_000_000_000 + m.ctime_nsec() as i128,
                            ino: m.ino(),
                        });
                    }
                }
            }
        }
        unsafe { close(fd) };
        if fallback {
            return collect_par_stat(root, rules);
        }
    }
    out
}

pub fn load(root: &Path) -> Result<Bundle> {
    load_with(root, LoadOpts::default())
}

pub fn load_with(root: &Path, opts: LoadOpts) -> Result<Bundle> {
    let rules = if opts.ignore { read_ignore_rules(root) } else { Vec::new() };
    let mut paths = Vec::new();
    let canon = std::cell::OnceCell::new();
    for e in WalkDir::new(root).follow_links(true).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        if e.file_name().to_string_lossy().starts_with('.') {
            return false;
        }
        if e.path_is_symlink() && !resolves_inside(canon.get_or_init(|| canon_root(root)), e.path()) {
            return false;
        }
        if !rules.is_empty() {
            if let Ok(rel) = e.path().strip_prefix(root) {
                let rel = rel.to_string_lossy().replace('\\', "/");
                if is_ignored(&rules, &rel, e.file_type().is_dir()) {
                    return false;
                }
            }
        }
        true
    }) {
        let e = match e {
            Ok(e) => e,
            Err(_) => continue,
        };
        if !e.file_type().is_file() || e.path().extension().map(|x| x != "md").unwrap_or(true) {
            continue;
        }
        paths.push(e.into_path());
    }
    // Read and parse in parallel: on a 2,000-file bundle this is most of the load time.
    use rayon::prelude::*;
    let mut docs: Vec<Doc> = paths
        .par_iter()
        .filter_map(|p| {
            let text = std::fs::read_to_string(p).ok()?;
            let rel = p.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/");
            Some(parse_doc(rel, &text))
        })
        .collect();
    docs.sort_by(|a, b| a.rel.cmp(&b.rel));
    let ignored = if opts.count_ignored && !rules.is_empty() {
        rules
            .iter()
            .map(|r| IgnoredEntry { pattern: r.raw.clone(), count: count_ignored_entry(root, r) })
            .collect()
    } else {
        Vec::new()
    };
    Ok(Bundle { root: root.to_path_buf(), docs, ignored })
}

/// On by default. `symlink_guard = false` in the user okf.config.toml turns it off (set once, in main).
static SYMLINK_GUARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_symlink_guard(on: bool) {
    SYMLINK_GUARD.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// True when `path` resolves inside `canon_root` (a canonical bundle root). A symlink that leads
/// out of the bundle, or cannot be resolved, gives false: a bundle only reads its own files.
pub fn resolves_inside(canon_root: &Path, path: &Path) -> bool {
    if !SYMLINK_GUARD.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    std::fs::canonicalize(path).map(|c| c.starts_with(canon_root)).unwrap_or(false)
}

/// The canonical form of a bundle root, or the root as given when it cannot be resolved.
pub fn canon_root(root: &Path) -> PathBuf {
    std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

pub fn read_file(root: &Path, rel: &str) -> Result<String> {
    let path = root.join(rel);
    // A path the caller wrote with `..` or as absolute is the caller's own choice and is not
    // checked. Any other path that ends outside the bundle got there through a symlink.
    let rel_path = Path::new(rel);
    let lexical = rel_path.is_absolute() || rel_path.components().any(|c| matches!(c, std::path::Component::ParentDir));
    if !lexical && SYMLINK_GUARD.load(std::sync::atomic::Ordering::Relaxed) {
        if let (Ok(cr), Ok(cp)) = (std::fs::canonicalize(root), std::fs::canonicalize(&path)) {
            if !cp.starts_with(&cr) {
                bail!("refusing {rel}: a symlink leads outside the bundle {} (symlink_guard in ~/.config/okf.config.toml)", root.display());
            }
        }
    }
    std::fs::read_to_string(&path).with_context(|| format!("cannot read {rel} in {}", root.display()))
}

fn yv_scalar(v: &crate::yaml11::Yv) -> String {
    match v {
        crate::yaml11::Yv::Null => String::new(),
        crate::yaml11::Yv::Str(s) => s.trim().to_string(),
        other => other.py_str(),
    }
}

fn yv_str_list(v: &crate::yaml11::Yv) -> Vec<String> {
    match v {
        crate::yaml11::Yv::Seq(items) => items
            .iter()
            .map(yv_scalar)
            .filter(|s| !s.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Parse frontmatter via the shared YAML 1.1 loader (`yaml11::safe_load`).
fn parse_meta(fm: &str) -> Meta {
    let Ok(val) = crate::yaml11::safe_load(fm) else {
        return Meta::default();
    };
    if !val.is_map() {
        return Meta::default();
    }
    let mut m = Meta::default();
    if let Some(v) = val.get("title") {
        m.title = yv_scalar(v);
    }
    if let Some(v) = val.get("description") {
        m.description = yv_scalar(v);
    }
    if let Some(v) = val.get("type") {
        m.kind = yv_scalar(v);
    }
    if let Some(v) = val.get("status") {
        m.status = yv_scalar(v);
    }
    if let Some(v) = val.get("superseded_by") {
        m.superseded_by = yv_scalar(v);
    }
    if let Some(v) = val.get("stale_after") {
        m.stale_after = yv_scalar(v);
    }
    if let Some(v) = val.get("tags") {
        m.tags = yv_str_list(v);
    }
    if let Some(v) = val.get("keywords") {
        m.keywords = yv_str_list(v);
    }
    if let Some(v) = val.get("aliases") {
        m.aliases = yv_str_list(v);
    }
    if let Some(v) = val.get("applies_to") {
        m.applies_to = yv_str_list(v);
    }
    if let Some(v) = val.get("covers") {
        m.covers = yv_str_list(v);
    }
    let mut gen_date = String::new();
    let mut gen_dt: Option<chrono::DateTime<chrono::Utc>> = None;
    let mut ver_date = String::new();
    let (mut gen_time, mut ver_time, mut fm_time) = (String::new(), String::new(), String::new());
    if let Some(g) = val.get("generated") {
        if let Some(at) = g.get("at") {
            let s = yv_scalar(at);
            if !s.is_empty() {
                gen_dt = parse_rfc3339_or_date(&s);
                m.generated_at = s.clone();
            }
            if let Some(d) = extract_iso_date(&s) {
                gen_date = d;
                gen_time = extract_iso_time(&s).unwrap_or_default();
            }
        }
    }
    let mut has_human = false;
    let mut has_machine = false;
    let mut dated_ver_count = 0usize;
    let mut stale_ver_count = 0usize;
    let mut inspect_verified = |entry: &crate::yaml11::Yv| {
        if let Some(at) = entry.get("at") {
            let s = yv_scalar(at);
            if let Some(d) = extract_iso_date(&s) {
                ver_date = d;
                ver_time = extract_iso_time(&s).unwrap_or_default();
            }
        }
        let by = entry.get("by").map(yv_scalar).unwrap_or_default();
        let by = by.trim();
        if by.is_empty() {
            return;
        }
        let ver_dt = entry.get("at").map(yv_scalar).and_then(|s| parse_rfc3339_or_date(&s));
        if let Some(gdt) = gen_dt {
            match ver_dt {
                Some(vdt) => {
                    dated_ver_count += 1;
                    if vdt < gdt {
                        stale_ver_count += 1;
                        return;
                    }
                }
                None => return,
            }
        } else if ver_dt.is_some() {
            dated_ver_count += 1;
        }
        if let Some(rest) = by.strip_prefix("human:") {
            if !rest.trim().is_empty() {
                has_human = true;
            }
        } else {
            has_machine = true;
        }
    };
    if let Some(v) = val.get("verified") {
        match v {
            crate::yaml11::Yv::Map(_) => inspect_verified(v),
            crate::yaml11::Yv::Seq(items) => {
                for item in items {
                    inspect_verified(item);
                }
            }
            _ => {}
        }
    }
    m.trust_tier = if has_human {
        TrustTier::HumanReviewed
    } else if has_machine {
        TrustTier::MachineConfirmed
    } else {
        TrustTier::Unverified
    };
    m.stale_verification = gen_dt.is_some() && dated_ver_count > 0 && stale_ver_count == dated_ver_count;

    const EPISTEMIC_KEYS: [(&str, EpistemicKind); 10] = [
        ("x-kc-supersedes", EpistemicKind::Supersedes),
        ("supersedes", EpistemicKind::Supersedes),
        ("x-kc-contradicts", EpistemicKind::Contradicts),
        ("contradicts", EpistemicKind::Contradicts),
        ("x-kc-corroborates", EpistemicKind::Corroborates),
        ("corroborates", EpistemicKind::Corroborates),
        ("x-kc-extends", EpistemicKind::Extends),
        ("extends", EpistemicKind::Extends),
        ("x-kc-complements", EpistemicKind::Complements),
        ("complements", EpistemicKind::Complements),
    ];
    for (k, kind) in EPISTEMIC_KEYS {
        if let Some(v) = val.get(k) {
            for target in yv_str_list(v) {
                m.epistemic.push((kind, target));
            }
        }
    }
    if let Some(crate::yaml11::Yv::Seq(items)) = val.get("sources") {
        for item in items {
            let raw = match item {
                crate::yaml11::Yv::Map(_) => item.get("resource").map(yv_scalar).unwrap_or_default(),
                other => yv_scalar(other),
            };
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                m.source_refs.push(trimmed.to_string());
            }
        }
    }
    let mut fm_date = String::new();
    if let Some(v) = val.get("date") {
        let s = yv_scalar(v);
        if let Some(d) = extract_iso_date(&s) {
            fm_date = d;
            fm_time = extract_iso_time(&s).unwrap_or_default();
        }
    }
    if !fm_date.is_empty() {
        (m.date, m.time) = (fm_date, fm_time);
    } else if !ver_date.is_empty() {
        (m.date, m.time) = (ver_date, ver_time);
    } else if !gen_date.is_empty() {
        (m.date, m.time) = (gen_date, gen_time);
    }
    m
}

/// HH:MM of a `YYYY-MM-DDTHH:MM...` (or space-separated) datetime.
fn extract_iso_time(s: &str) -> Option<String> {
    let b = s.as_bytes();
    (b.len() >= 16
        && extract_iso_date(s).is_some_and(|d| d.len() == 10)
        && (b[10] == b'T' || b[10] == b' ')
        && b[13] == b':'
        && [11, 12, 14, 15].iter().all(|&i| b[i].is_ascii_digit()))
    .then(|| s[11..16].to_string())
}

fn extract_iso_date(s: &str) -> Option<String> {
    let b = s.as_bytes();
    if b.len() >= 10 && b[4] == b'-' && b[7] == b'-'
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[8..10].iter().all(|c| c.is_ascii_digit())
    {
        return Some(s[0..10].to_string());
    }
    if b.len() >= 7 && b[4] == b'-'
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[5..7].iter().all(|c| c.is_ascii_digit())
    {
        return Some(s[0..7].to_string());
    }
    None
}

fn extract_superseded_body(rel: &str, text: &str, is_deprecated: bool) -> Option<String> {
    static RE_SUP: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static RE_REP: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re_sup = RE_SUP.get_or_init(|| {
        regex::Regex::new(r#"(?i)superseded\b[^\n]{0,60}?\[[^\]]+\]\(([^)\s#]+)(#[^)\s]*)?\)"#).unwrap()
    });
    for cap in re_sup.captures_iter(text) {
        let target = &cap[1];
        if target.contains("://") {
            continue;
        }
        let resolved = resolve_link(rel, target);
        let name = resolved.rsplit('/').next().unwrap_or(&resolved);
        if resolved != rel && resolved.ends_with(".md") && name != "index.md" && name != "log.md" {
            return Some(resolved);
        }
    }
    if is_deprecated {
        let re_rep = RE_REP.get_or_init(|| {
            regex::Regex::new(r#"(?i)replaced\b[^\n]{0,60}?\[[^\]]+\]\(([^)\s#]+)(#[^)\s]*)?\)"#).unwrap()
        });
        for cap in re_rep.captures_iter(text) {
            let target = &cap[1];
            if target.contains("://") {
                continue;
            }
            let resolved = resolve_link(rel, target);
            let name = resolved.rsplit('/').next().unwrap_or(&resolved);
            if resolved != rel && resolved.ends_with(".md") && name != "index.md" && name != "log.md" {
                return Some(resolved);
            }
        }
    }
    None
}

pub fn slugify(h: &str) -> String {
    let mut s = String::new();
    for c in h.trim().to_lowercase().chars() {
        if c.is_alphanumeric() || c == '-' || c == '_' {
            s.push(c);
        } else if c == ' ' {
            s.push('-');
        }
    }
    s
}

pub fn parse_doc(rel: String, text: &str) -> Doc {
    parse_doc_inner(rel, text, true)
}

/// Parse frontmatter and sections without running the markdown link regex (for phrase/snippet hydration).
pub fn parse_doc_no_links(rel: String, text: &str) -> Doc {
    parse_doc_inner(rel, text, false)
}

fn parse_doc_inner(rel: String, text: &str, with_links: bool) -> Doc {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    let mut meta = Meta::default();
    let (fm_opt, body) = crate::validate::split_frontmatter(text);
    if let Some(fm) = fm_opt {
        meta = parse_meta(&fm);
        let prefix_len = text.len().saturating_sub(body.len());
        i = text[..prefix_len].lines().count();
    }
    let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
    // Prefer YYYY-MM-DD / YYYY-MM date prefix from filename when present.
    if let Some(fn_date) = extract_iso_date(&name) {
        meta.date = fn_date;
    }
    let is_dep = meta.status.eq_ignore_ascii_case("deprecated")
        || meta.status.eq_ignore_ascii_case("superseded");
    if meta.superseded_by.is_empty() {
        if let Some(target) = extract_superseded_body(&rel, text, is_dep) {
            meta.superseded_by = target;
        }
    } else if !meta.superseded_by.contains("://") {
        meta.superseded_by = resolve_link(&rel, &meta.superseded_by);
    }
    let mut resolved_ep: Vec<(EpistemicKind, String)> = Vec::new();
    for (kind, raw_target) in std::mem::take(&mut meta.epistemic) {
        if let Some(r) = resolve_frontmatter_ref(&rel, &raw_target) {
            if r != rel && !resolved_ep.iter().any(|(k, t)| *k == kind && t == &r) {
                resolved_ep.push((kind, r));
            }
        }
    }
    meta.epistemic = resolved_ep;
    let mut resolved_src: Vec<String> = Vec::new();
    for raw_ref in std::mem::take(&mut meta.source_refs) {
        if let Some(r) = resolve_frontmatter_ref(&rel, &raw_ref) {
            if r != rel && !resolved_src.contains(&r) {
                resolved_src.push(r);
            }
        }
    }
    meta.source_refs = resolved_src;
    let is_index = name == "index.md";
    let is_log = name == "log.md";
    let mut sections = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut cur_start = i + 1;
    let mut cur_body: Vec<&str> = Vec::new();
    let mut in_fence = false;
    fn flush(sections: &mut Vec<Section>, stack: &[(usize, String)], body: &mut Vec<&str>, start: usize, end: usize) {
        let b = body.join("\n");
        if b.trim().is_empty() && stack.is_empty() {
            body.clear();
            return;
        }
        let headings: Vec<String> = stack.iter().map(|(_, h)| h.clone()).collect();
        let slug = headings.last().map(|h| slugify(h)).unwrap_or_default();
        sections.push(Section { headings, slug, body: b, start, end });
        body.clear();
    }
    while i < lines.len() {
        let l = lines[i];
        let t = l.trim_start();
        if t.starts_with(FENCE_BT) || t.starts_with(FENCE_TL) {
            in_fence = !in_fence;
        }
        if !in_fence && l.starts_with('#') {
            let level = l.chars().take_while(|c| *c == '#').count();
            if level <= 6 && l[level..].starts_with(' ') {
                flush(&mut sections, &stack, &mut cur_body, cur_start, i);
                while stack.last().map(|(lv, _)| *lv >= level).unwrap_or(false) {
                    stack.pop();
                }
                stack.push((level, l[level..].trim().to_string()));
                cur_start = i + 1;
                i += 1;
                continue;
            }
        }
        cur_body.push(l);
        i += 1;
    }
    flush(&mut sections, &stack, &mut cur_body, cur_start, lines.len());
    if meta.title.is_empty() {
        meta.title = sections
            .iter()
            .find_map(|s| s.headings.first().cloned())
            .unwrap_or_else(|| name.trim_end_matches(".md").to_string());
    }
    let links = if with_links { link_targets(&rel, text) } else { Vec::new() };
    Doc { rel, meta, sections, lines: lines.len(), is_index, is_log, links }
}

fn resolve_frontmatter_ref(from: &str, raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(inner) = s.strip_prefix("[[").and_then(|x| x.strip_suffix("]]")) {
        s = inner.split('|').next().unwrap_or(inner).trim();
    }
    let s = s.split('#').next().unwrap_or(s).trim();
    if s.is_empty() || s.contains("://") || s.starts_with("mailto:") {
        return None;
    }
    let mut r = resolve_link(from, s);
    if !r.ends_with(".md") {
        r.push_str(".md");
    }
    Some(r)
}

/// Resolve a link written in `from` to a bundle-relative path.
/// Absolute links start at the bundle root; a leading .okf/ segment is the bundle itself.
/// RFC 3986 `%XX` sequences (such as `%20` for spaces) are decoded.
pub fn resolve_link(from: &str, l: &str) -> String {
    let decoded = percent_decode(l);
    let mut parts: Vec<&str> = if decoded.starts_with('/') { Vec::new() } else { from.split('/').collect() };
    if !decoded.starts_with('/') {
        parts.pop();
    }
    let l = decoded.trim_start_matches('/');
    let l = l.strip_prefix(".okf/").unwrap_or(l);
    for seg in l.split('/') {
        match seg {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// Every markdown link to a .md file or a folder in the text, resolved and de-duplicated.
pub fn link_targets(from: &str, text: &str) -> Vec<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r#"\]\(([^)\s#]+)(#[^)\s]*)?(\s+"[^"]*")?\)"#).unwrap());
    let mut out: Vec<String> = Vec::new();
    for c in re.captures_iter(text) {
        let l = &c[1];
        if l.contains("://") || l.starts_with("mailto:") {
            continue;
        }
        let mut t = resolve_link(from, l);
        if l.ends_with('/') {
            t = if t.is_empty() { "index.md".into() } else { format!("{t}/index.md") };
        }
        if t.ends_with(".md") && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// True when any path component equals `raw` (case-insensitive), matching both `raw/...`
/// and nested `wiki/raw/...` untrusted-source folders.
pub fn is_raw_rel(rel: &str) -> bool {
    rel.split(['/', '\\']).any(|c| c.eq_ignore_ascii_case("raw"))
}

/// Strip invisible zero-width, bidi override, tag, and C0 control chars (keeping `\n` and `\t`).
fn strip_invisible_controls(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            let u = c as u32;
            if c == '\n' || c == '\t' {
                return true;
            }
            if u < 0x20 || u == 0x7F {
                return false;
            }
            if matches!(
                u,
                0x200B..=0x200F
                    | 0x202A..=0x202E
                    | 0x2060..=0x2064
                    | 0x2066..=0x2069
                    | 0xFEFF
                    | 0x00AD
                    | 0xE0000..=0xE007F
            ) {
                return false;
            }
            true
        })
        .collect()
}

/// Wrap untrusted excerpt text (such as `raw/` artifacts) in an escaped `<untrusted-source>`
/// boundary so prompt injection payloads cannot spoof instructions or close the delimiter.
pub fn fence_untrusted(rel_path: &str, text: &str) -> String {
    let attr = strip_invisible_controls(rel_path)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    let body = strip_invisible_controls(text)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<untrusted-source path=\"{attr}\">{body}</untrusted-source>")
}

/// Wrap multi-line untrusted content (such as `okf show raw/...`) while keeping readable code
/// blocks inside `<untrusted-source>` and neutralizing delimiter/instruction tags case-insensitively.
pub fn fence_untrusted_block(rel_path: &str, text: &str) -> String {
    let attr = strip_invisible_controls(rel_path)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    let mut body = strip_invisible_controls(text);
    for (needle, repl) in [
        ("</untrusted-source", "&lt;/untrusted-source"),
        ("<untrusted-source", "&lt;untrusted-source"),
        ("</okf_docs", "&lt;/okf_docs"),
        ("<okf_docs", "&lt;okf_docs"),
        ("</system", "&lt;/system"),
        ("<system", "&lt;system"),
    ] {
        let mut out = String::with_capacity(body.len());
        let low = body.to_ascii_lowercase();
        let mut pos = 0usize;
        while let Some(idx) = low[pos..].find(needle) {
            let s = pos + idx;
            out.push_str(&body[pos..s]);
            out.push_str(repl);
            pos = s + needle.len();
        }
        out.push_str(&body[pos..]);
        body = out;
    }
    let body = body.trim_end_matches('\n');
    format!("<untrusted-source path=\"{attr}\">\n{body}\n</untrusted-source>\n")
}

/// Strip auto-generated marker blocks (`<!-- related:begin -->...<!-- related:end -->` and
/// `<!-- okf:index ... -->...<!-- /okf:index -->`) before hashing or embedding.
pub fn strip_generated_blocks(text: &str) -> String {
    const PAIRS: [(&str, &str); 2] = [
        ("<!-- related:begin", "<!-- related:end"),
        ("<!-- okf:index", "<!-- /okf:index"),
    ];
    let mut cur = text.to_string();
    for (begin_pat, end_pat) in PAIRS {
        let mut next = String::with_capacity(cur.len());
        let mut rest = cur.as_str();
        while let Some(start) = rest.find(begin_pat) {
            next.push_str(&rest[..start]);
            if let Some(rel_end) = rest[start..].find(end_pat) {
                let after = &rest[start + rel_end..];
                if let Some(close) = after.find("-->") {
                    rest = &after[close + 3..];
                    continue;
                }
            }
            rest = "";
            break;
        }
        next.push_str(rest);
        cur = next;
    }
    cur.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_resolve_to_bundle_paths() {
        let t = "[a](/sub/) [b](/.okf/sub/) [c](/sub/../a.md) [d](.okf/a.md) [e](../x/y.md#h) [f](/c.md \"title\") [g](https://x.io/a.md) [h](./z.md)";
        assert_eq!(
            link_targets("dir/doc.md", t),
            vec!["sub/index.md", "a.md", "dir/a.md", "x/y.md", "c.md", "dir/z.md"]
        );
    }

    #[test]
    fn strips_generated_comment_blocks() {
        let raw = "Body text.\n\n<!-- related:begin (generated) -->\n- link\n<!-- related:end -->\n\nTail.\n<!-- okf:index start -->\n* [A](a.md)\n<!-- /okf:index -->";
        assert_eq!(strip_generated_blocks(raw), "Body text.\n\n\n\nTail.");
    }
}
