//! okf stale: code that changed after the knowledge that describes it.
//!
//! For each bundle it lists every file of the project folder (the folder that holds .okf/),
//! following .gitignore, and compares change times. A concept names its code with covers:
//! globs or a resource: path. A file a concept names is compared with that concept; any
//! other file is compared with the newest change of the whole bundle. The time of a file is
//! its last commit when git tracks it and it has no uncommitted edit, else its mtime.
//!
//! Each file in the report is added, changed or deleted, compared with the state at the time
//! of the knowledge. git's history gives this for a tracked file. For a file git has no
//! history of, the file's creation time gives added or changed. A deleted file is found only
//! with git: from a commit that removed it, or as a tracked file that is missing.

use crate::bundle::{LoadOpts, load_with};
use anyhow::{Result, bail};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};

/// Files listed under one concept or under "no concept" before "+N more".
const MAX_SHOWN: usize = 12;

/// What happened to a file after the knowledge it is compared with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The file was not there at the time of the knowledge.
    Added,
    Changed,
    /// The file was there at the time of the knowledge, and is not there now.
    Deleted,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Added => "added",
            Kind::Changed => "changed",
            Kind::Deleted => "deleted",
        }
    }
}

pub struct Change {
    pub path: String,
    pub time: i64,
    pub kind: Kind,
    /// A git submodule: one entry, changed when a commit moves its pointer.
    pub submodule: bool,
}

pub struct StaleConcept {
    pub concept: String,
    pub time: i64,
    /// Newest first.
    pub files: Vec<Change>,
}

pub struct DepDrift {
    pub concept: String,
    pub concept_date: String,
    pub newer_deps: Vec<(String, String)>,
}

pub struct Report {
    pub label: String,
    pub root: PathBuf,
    /// None: the bundle is the folder itself, so there is no code folder to compare with.
    pub project: Option<PathBuf>,
    pub files_checked: usize,
    pub bundle_time: i64,
    /// The time of the last okf log --none record, when there is one.
    pub reviewed: Option<i64>,
    pub concepts: Vec<StaleConcept>,
    pub unowned: Vec<Change>,
    /// (concept, resource) for a resource: path that is not there, and that git does not
    /// show as deleted after the concept.
    pub gone: Vec<(String, String)>,
    /// (concept, stale_after) for non-deprecated concepts past their OKF v0.3 §5.5 `stale_after`
    /// deadline (or with an unparseable non-empty `stale_after`, failing closed).
    pub expired: Vec<(String, String)>,
    /// Concepts whose referenced/linked concepts inside the same bundle have a newer timestamp.
    /// Populated when `--drift` is passed.
    pub dep_drift: Vec<DepDrift>,
}

impl Report {
    /// A resource that is not found is shown and does not count: the file can be one git
    /// ignores, or one that is on another machine.
    pub fn is_stale(&self) -> bool {
        !self.concepts.is_empty() || !self.unowned.is_empty() || !self.expired.is_empty()
    }

    pub fn has_drift(&self) -> bool {
        !self.dep_drift.is_empty()
    }
}

/// Compare two concept timestamps (preferring RFC 3339 when both parse, else YYYY-MM-DD prefix).
fn doc_time_key(meta: &crate::bundle::Meta) -> (Option<chrono::DateTime<chrono::Utc>>, String) {
    let raw = if !meta.generated_at.is_empty() {
        meta.generated_at.as_str()
    } else {
        meta.date.as_str()
    };
    let dt = crate::bundle::parse_rfc3339_or_date(raw);
    let ymd = raw.get(..10).filter(|s| s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-').unwrap_or("").to_string();
    (dt, ymd)
}

fn find_expired_and_drift(bundle: &crate::bundle::Bundle, want_drift: bool) -> (Vec<(String, String)>, Vec<DepDrift>) {
    let now_utc = chrono::Utc::now();
    let mut expired = Vec::new();
    for d in &bundle.docs {
        if d.is_index || d.is_log || d.meta.is_superseded() || d.meta.status.eq_ignore_ascii_case("deprecated") {
            continue;
        }
        if crate::bundle::is_stale_after(&d.meta.stale_after, &d.meta.date, now_utc) {
            expired.push((d.rel.clone(), d.meta.stale_after.clone()));
        }
    }
    expired.sort();

    let mut dep_drift = Vec::new();
    if want_drift {
        let mut by_rel: HashMap<&str, (Option<chrono::DateTime<chrono::Utc>>, String)> = HashMap::new();
        for d in &bundle.docs {
            if !d.is_index && !d.is_log {
                by_rel.insert(d.rel.as_str(), doc_time_key(&d.meta));
            }
        }
        for d in &bundle.docs {
            if d.is_index || d.is_log || d.meta.is_superseded() || d.meta.status.eq_ignore_ascii_case("deprecated") {
                continue;
            }
            let (c_dt, c_ymd) = doc_time_key(&d.meta);
            if c_dt.is_none() && c_ymd.is_empty() {
                continue;
            }
            let c_disp = if !d.meta.generated_at.is_empty() { d.meta.generated_at.clone() } else { c_ymd.clone() };
            let mut newer: BTreeMap<String, String> = BTreeMap::new();
            for target in d
                .links
                .iter()
                .chain(d.meta.source_refs.iter())
                .chain(d.meta.epistemic.iter().map(|(_, t)| t))
            {
                if target == &d.rel {
                    continue;
                }
                let Some((dep_dt, dep_ymd)) = by_rel.get(target.as_str()) else { continue };
                let is_newer = match (c_dt, *dep_dt) {
                    (Some(a), Some(b)) => b > a,
                    _ => !c_ymd.is_empty() && !dep_ymd.is_empty() && dep_ymd > &c_ymd,
                };
                if is_newer {
                    let dep_disp = if let Some(b) = dep_dt {
                        b.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                    } else {
                        dep_ymd.clone()
                    };
                    newer.insert(target.clone(), dep_disp);
                }
            }
            if !newer.is_empty() {
                dep_drift.push(DepDrift {
                    concept: d.rel.clone(),
                    concept_date: c_disp,
                    newer_deps: newer.into_iter().collect(),
                });
            }
        }
        dep_drift.sort_by(|a, b| a.concept.cmp(&b.concept));
    }
    (expired, dep_drift)
}

fn mtime(p: &Path) -> Option<i64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(m.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// The creation time of a file, where the file system records one.
#[cfg(not(target_os = "linux"))]
fn born(p: &Path) -> Option<i64> {
    let m = std::fs::metadata(p).ok()?.created().ok()?;
    Some(m.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// The creation time of a file, where the file system records one. The statx call is made
/// here because std gives no creation time on a musl build, and the release binaries are musl.
#[cfg(target_os = "linux")]
fn born(p: &Path) -> Option<i64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: statx is a plain struct of integers, so all zeroes is a valid value.
    let mut st: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: the path is a NUL-terminated string that outlives the call, and st is a
    // writable statx struct; the kernel writes only inside it.
    let r = unsafe { libc::syscall(libc::SYS_statx, libc::AT_FDCWD, c.as_ptr(), 0, libc::STATX_BTIME, &mut st as *mut libc::statx) };
    (r == 0 && st.stx_mask & libc::STATX_BTIME != 0).then_some(st.stx_btime.tv_sec)
}

/// A folder below the project that holds a bundle of its own, on the way to the file.
fn in_nested_bundle(project: &Path, rel: &str, seen: &mut HashMap<PathBuf, bool>) -> bool {
    let mut dir = Path::new(rel).parent();
    while let Some(d) = dir.filter(|d| !d.as_os_str().is_empty()) {
        if *seen.entry(d.to_path_buf()).or_insert_with(|| project.join(d).join(".okf").is_dir()) {
            return true;
        }
        dir = d.parent();
    }
    false
}

/// Every file of the project folder that .gitignore does not exclude, as (path relative to
/// the folder, mtime). Left out: .git, any .okf bundle, and a folder with a bundle of its own.
/// In a git work tree the list is git's own (tracked files, and untracked files git does not
/// ignore). Elsewhere it is a walk that reads the .gitignore files inside the folder.
/// The second value names the entries that are git submodules: git lists a submodule as one
/// entry, and the files inside it belong to the other repository.
fn project_files(project: &Path) -> (Vec<(String, i64)>, HashSet<String>) {
    let mut subs = HashSet::new();
    if let Some(listed) = git_files(project) {
        let mut nested: HashMap<PathBuf, bool> = HashMap::new();
        let mut out = Vec::new();
        for rel in listed {
            if rel.split('/').any(|p| p == ".okf" || p == ".okfcache") {
                continue;
            }
            // A folder below the project with a bundle of its own belongs to that bundle.
            if in_nested_bundle(project, &rel, &mut nested) {
                continue;
            }
            let p = project.join(&rel);
            let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
            if m.is_file() {
                if let Some(t) = mtime(&p) {
                    out.push((rel, t));
                }
            } else if m.is_dir() && !rel.ends_with('/') {
                // A tracked folder is a submodule. An untracked repository ends with a slash.
                subs.insert(rel.clone());
                out.push((rel, 0));
            }
        }
        return (out, subs);
    }
    let root = project.to_path_buf();
    let walker = ignore::WalkBuilder::new(project)
        .hidden(false)
        .require_git(false)
        .parents(false)
        .ignore(false)
        .git_global(false)
        .git_exclude(false)
        .follow_links(false)
        .filter_entry(move |e| {
            if e.depth() == 0 {
                return true;
            }
            let name = e.file_name().to_string_lossy();
            if matches!(name.as_ref(), ".git" | ".okf" | ".okfcache") {
                return false;
            }
            // A repo or worktree of its own inside the folder is not this project's code.
            if e.path().join(".git").exists() {
                return false;
            }
            !(e.file_type().is_some_and(|t| t.is_dir()) && e.path() != root && e.path().join(".okf").is_dir())
        })
        .build();
    let mut out = Vec::new();
    for e in walker.flatten() {
        if !e.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Ok(rel) = e.path().strip_prefix(project) else { continue };
        let Some(t) = mtime(e.path()) else { continue };
        out.push((rel.to_string_lossy().replace('\\', "/"), t));
    }
    (out, subs)
}

/// git's list of the files under the folder: tracked, and untracked but not ignored.
/// None when the folder is not in a git work tree.
fn git_files(project: &Path) -> Option<Vec<String>> {
    use std::process::{Command, Stdio};
    let o = Command::new("git").arg("-C").arg(project).args(["ls-files", "-z", "-co", "--exclude-standard"]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    if !o.status.success() {
        return None;
    }
    let mut files: Vec<String> = o.stdout.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
    files.sort();
    files.dedup();
    Some(files)
}

fn git_lines(dir: &Path, args: &[&str]) -> Option<Vec<String>> {
    use std::process::{Command, Stdio};
    let o = Command::new("git").arg("-C").arg(dir).args(["-c", "core.quotepath=off"]).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).lines().map(str::to_string).collect())
}

/// What git knows about the folder.
#[derive(Default)]
struct Git {
    /// The last commit time of each wanted file git tracks and that has no uncommitted edit.
    times: HashMap<String, i64>,
    tracked: HashSet<String>,
    /// Each path that differs from HEAD, with git's status letter (A, M, D, T).
    dirty: HashMap<String, char>,
}

/// A status line of git: a letter, a tab, a path.
fn status_line(line: &str) -> Option<(char, &str)> {
    let (s, path) = line.split_once('\t')?;
    Some((s.chars().next()?, path))
}

/// The log is read newest first and stopped when every wanted file has a time. None when
/// the folder is not in a git work tree with a commit.
fn git_state(project: &Path, want: &HashSet<&str>) -> Option<Git> {
    use std::process::{Command, Stdio};
    let tracked: HashSet<String> = git_lines(project, &["ls-files"])?.into_iter().collect();
    let dirty: HashMap<String, char> = git_lines(project, &["diff", "--name-status", "--no-renames", "--relative", "HEAD", "--", "."])?.iter().filter_map(|l| status_line(l).map(|(s, p)| (p.to_string(), s))).collect();
    let mut left: HashSet<&str> = want.iter().copied().filter(|f| tracked.contains(*f) && !dirty.contains_key(*f)).collect();
    let mut times = HashMap::new();
    if left.is_empty() {
        return Some(Git { times, tracked, dirty });
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(project)
        .args(["-c", "core.quotepath=off", "log", "--format=%x01%ct", "--name-only", "--no-renames", "--relative", "--", "."])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut ts = 0i64;
    for line in BufReader::new(child.stdout.take()?).lines() {
        let Ok(line) = line else { break };
        if let Some(t) = line.strip_prefix('\u{1}') {
            ts = t.trim().parse().unwrap_or(0);
        } else if left.remove(line.as_str()) {
            times.insert(line, ts);
            if left.is_empty() {
                break;
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Some(Git { times, tracked, dirty })
}

/// Each commit after the given time that added or removed a file: path to (commit time,
/// true for added). Empty without git.
fn git_events(project: &Path, since: i64) -> HashMap<String, Vec<(i64, bool)>> {
    let since = format!("--since={}", since.max(1) - 1);
    let mut out: HashMap<String, Vec<(i64, bool)>> = HashMap::new();
    let Some(lines) = git_lines(project, &["log", &since, "--diff-filter=AD", "--format=%x01%ct", "--name-status", "--no-renames", "--relative", "--", "."]) else { return out };
    let mut ts = 0i64;
    for line in &lines {
        if let Some(t) = line.strip_prefix('\u{1}') {
            ts = t.trim().parse().unwrap_or(0);
        } else if let Some((s, path)) = status_line(line) {
            out.entry(path.to_string()).or_default().push((ts, s == 'A'));
        }
    }
    out
}

/// The time of the nearest folder above a path that is still there: a folder's time moves
/// when an entry leaves it, so it is the best time for a deletion git has not committed.
fn folder_time(project: &Path, rel: &str) -> i64 {
    let mut dir = Path::new(rel).parent();
    while let Some(d) = dir {
        if let Some(t) = mtime(&project.join(d)) {
            return t;
        }
        dir = d.parent();
    }
    0
}

/// The resource: values in a concept's frontmatter (top level or nested).
fn resources(text: &str) -> Vec<String> {
    let Some(rest) = text.strip_prefix("---") else { return Vec::new() };
    let fm = rest.split("\n---").next().unwrap_or("");
    let mut out = Vec::new();
    for line in fm.lines() {
        let l = line.trim_start().trim_start_matches("- ");
        if let Some(v) = l.strip_prefix("resource:") {
            let v = v.trim().trim_matches(|c| c == '"' || c == '\'');
            if !v.is_empty() {
                out.push(v.to_string());
            }
        }
    }
    out
}

/// A path made of normal parts only, or None when it leaves the folder it is relative to.
fn normal(p: &Path) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

enum Claim {
    File(String),
    /// With a trailing slash.
    Dir(String),
    Glob(String),
    /// A relative path that is in neither the code folder nor the bundle, with the places
    /// in the code folder where it could have been.
    Gone(Vec<String>),
    /// Not code of this project: a URL, a scheme (git:, process:, human:), another
    /// concept of the bundle, or a path outside the project folder.
    NotLocal,
}

/// What a resource: value names. A leading slash is the bundle root in OKF, so such a
/// value is a concept first, and code only when the code folder has that path.
fn claim(raw: &str, project: &Path, concept_dir: &str) -> Claim {
    let raw = raw.split('#').next().unwrap_or("").trim();
    let scheme = raw.split_once(':').is_some_and(|(s, _)| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.')));
    if raw.is_empty() || scheme || raw.starts_with('~') || raw.contains(char::is_whitespace) {
        return Claim::NotLocal;
    }
    let found = |c: &str| {
        let p = project.join(c);
        if p.is_dir() {
            Some(Claim::Dir(if c.is_empty() { String::new() } else { format!("{c}/") }))
        } else if p.is_file() {
            Some(Claim::File(c.to_string()))
        } else {
            None
        }
    };
    let in_bundle = |c: &str| c.starts_with(".okf/") || c == ".okf";
    if raw.starts_with('/') {
        let c = match Path::new(raw).strip_prefix(project) {
            Ok(inside) => normal(inside),
            Err(_) => normal(Path::new(raw.trim_start_matches('/'))),
        };
        return c.filter(|c| !in_bundle(c)).and_then(|c| found(&c)).unwrap_or(Claim::NotLocal);
    }
    let mut cands: Vec<String> = Vec::new();
    if !raw.starts_with("./") && !raw.starts_with("../") {
        cands.extend(normal(Path::new(raw)));
    }
    cands.extend(normal(&Path::new(concept_dir).join(raw)));
    if raw.contains('*') {
        return cands.into_iter().next().map(Claim::Glob).unwrap_or(Claim::NotLocal);
    }
    if cands.is_empty() {
        return Claim::NotLocal;
    }
    for c in &cands {
        if in_bundle(c) {
            if project.join(c).exists() {
                return Claim::NotLocal;
            }
        } else if let Some(hit) = found(c) {
            return hit;
        }
    }
    // Bundle-relative without the slash (papers/x.pdf next to the bundle's index).
    if project.join(".okf").join(raw).exists() {
        return Claim::NotLocal;
    }
    Claim::Gone(cands.into_iter().filter(|c| !in_bundle(c)).collect())
}

pub fn check(root: &Path, label: &str, want_drift: bool) -> Result<Report> {
    let mut rep = Report {
        label: label.to_string(),
        root: root.to_path_buf(),
        project: None,
        files_checked: 0,
        bundle_time: 0,
        reviewed: None,
        concepts: Vec::new(),
        unowned: Vec::new(),
        gone: Vec::new(),
        expired: Vec::new(),
        dep_drift: Vec::new(),
    };
    let bundle = load_with(root, LoadOpts { ignore: false, count_ignored: false })?;
    let (expired, dep_drift) = find_expired_and_drift(&bundle, want_drift);
    rep.expired = expired;
    rep.dep_drift = dep_drift;
    if root.file_name().is_none_or(|n| n != ".okf") {
        return Ok(rep);
    }
    let project = crate::gate::default_repo_root(root);
    let project = std::fs::canonicalize(&project).unwrap_or(project);
    let upkeep = crate::hook::parse_upkeep_config(root);
    let filter = crate::hook::CodeFilter::new(&upkeep.ignore)?;

    let (listed, subs) = project_files(&project);
    let code: Vec<(String, i64)> = listed.into_iter().filter(|(f, _)| !filter.skips(f)).collect();
    let docs: Vec<(String, i64)> = bundle.docs.iter().filter_map(|d| { let rel = format!(".okf/{}", d.rel); mtime(&project.join(&rel)).map(|t| (rel, t)) }).collect();
    let want: HashSet<&str> = code.iter().chain(docs.iter()).map(|(f, _)| f.as_str()).collect();
    let git = git_state(&project, &want);
    let in_git = git.is_some();
    let git = git.unwrap_or_default();
    let time = |f: &str, m: i64| git.times.get(f).copied().unwrap_or(m);

    rep.files_checked = code.len();
    rep.bundle_time = docs.iter().map(|(f, m)| time(f, *m)).max().unwrap_or(0);
    rep.reviewed = crate::hook::no_update_time(&project.to_string_lossy());
    let floor = rep.reviewed.unwrap_or(0);
    let doc_time: HashMap<&str, i64> = docs.iter().map(|(f, m)| (f.as_str(), time(f, *m))).collect();

    // What each concept names: exact files, folders, and covers globs.
    let mut by_file: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_dir: Vec<(String, usize)> = Vec::new();
    let mut by_glob: Vec<(String, usize)> = Vec::new();
    // A resource that is not there: (where it could have been, concept, index in rep.gone).
    let mut by_gone: Vec<(String, usize, usize)> = Vec::new();
    let mut concepts: Vec<(String, i64)> = Vec::new();
    for d in &bundle.docs {
        if d.is_index || d.is_log {
            continue;
        }
        let rel = format!(".okf/{}", d.rel);
        let Some(&t) = doc_time.get(rel.as_str()) else { continue };
        let id = concepts.len();
        concepts.push((d.rel.clone(), t));
        for g in &d.meta.covers {
            by_glob.push((g.trim_start_matches("./").trim_start_matches('/').to_string(), id));
        }
        let dir = Path::new(&rel).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let text = std::fs::read_to_string(project.join(&rel)).unwrap_or_default();
        for r in resources(&text) {
            match claim(&r, &project, &dir) {
                Claim::File(f) => by_file.entry(f).or_default().push(id),
                Claim::Dir(p) => by_dir.push((p, id)),
                Claim::Glob(g) => by_glob.push((g, id)),
                Claim::Gone(cands) => {
                    let at = rep.gone.iter().position(|(c, p)| c == &d.rel && p == &r).unwrap_or_else(|| {
                        rep.gone.push((d.rel.clone(), r.clone()));
                        rep.gone.len() - 1
                    });
                    by_gone.extend(cands.into_iter().map(|c| (c, id, at)));
                }
                Claim::NotLocal => {}
            }
        }
    }

    let unowned_base = rep.bundle_time.max(floor);
    let oldest = concepts.iter().map(|c| c.1).min().unwrap_or(i64::MAX).min(unowned_base).max(floor);
    // Added and removed files since the oldest knowledge, from git's history.
    let events = if in_git { git_events(&project, oldest) } else { HashMap::new() };
    // The first add or removal of a path after a time: Some(true) when it is an add.
    let first_after = |f: &str, b: i64| events.get(f).and_then(|v| v.iter().filter(|(t, _)| *t > b).min_by_key(|(t, _)| *t)).map(|(_, add)| *add);
    // Added or changed, for a file that is there now, compared with the state at time b.
    let kind = |f: &str, b: i64| match first_after(f, b) {
        Some(true) => Kind::Added,
        Some(false) => Kind::Changed,
        // In HEAD, with no add after b: the file was there at b.
        None if git.tracked.contains(f) && git.dirty.get(f) != Some(&'A') => Kind::Changed,
        // git has no history of the file: its creation time decides. Without one, a file
        // git does not track is new, and a file in a folder without git is changed.
        None => match born(&project.join(f)) {
            Some(t) if t > b => Kind::Added,
            Some(_) => Kind::Changed,
            None if in_git => Kind::Added,
            None => Kind::Changed,
        },
    };

    // Each path to compare: (path, time, deleted). A submodule that differs from HEAD has
    // no time (its pointer moved and no commit records when), so it is left out.
    let mut items: Vec<(String, i64, bool)> = code.iter().filter(|(f, _)| !subs.contains(f) || git.times.contains_key(f)).map(|(f, m)| (f.clone(), time(f, *m), false)).collect();
    let mut deleted: HashMap<String, i64> = HashMap::new();
    for (f, evs) in &events {
        if let Some(t) = evs.iter().filter(|(_, add)| !*add).map(|(t, _)| *t).max() {
            deleted.insert(f.clone(), t);
        }
    }
    for (f, s) in &git.dirty {
        if *s == 'D' {
            deleted.insert(f.clone(), folder_time(&project, f));
        }
    }
    let mut nested: HashMap<PathBuf, bool> = HashMap::new();
    for (f, t) in deleted {
        let here = std::fs::symlink_metadata(project.join(&f)).is_ok();
        if here || f.split('/').any(|p| p == ".okf" || p == ".okfcache") || filter.skips(&f) || in_nested_bundle(&project, &f, &mut nested) {
            continue;
        }
        items.push((f, t, true));
    }

    let mut stale: BTreeMap<usize, Vec<Change>> = BTreeMap::new();
    let mut explained: HashSet<usize> = HashSet::new();
    for (f, t, gone) in &items {
        let (t, gone) = (*t, *gone);
        if t <= oldest {
            continue;
        }
        let sub = subs.contains(f);
        // A submodule is a folder: a folder claim or a glob for the files below it owns it.
        let below = format!("{f}/");
        let mut owners: Vec<usize> = by_file.get(f).cloned().unwrap_or_default();
        owners.extend(by_dir.iter().filter(|(p, _)| f.starts_with(p.as_str()) || (sub && below.starts_with(p.as_str()))).map(|(_, id)| *id));
        owners.extend(by_glob.iter().filter(|(g, _)| crate::gate::glob_match(g, f) || (sub && crate::gate::glob_match(g, &format!("{below}_")))).map(|(_, id)| *id));
        if gone {
            for (c, id, at) in &by_gone {
                if f == c || f.starts_with(&format!("{c}/")) {
                    owners.push(*id);
                    if t > concepts[*id].1.max(floor) {
                        explained.insert(*at);
                    }
                }
            }
        }
        owners.sort_unstable();
        owners.dedup();
        // None: the file was added and removed after the knowledge, so nothing differs.
        let change = |b: i64| {
            if !gone {
                return Some(Change { path: f.clone(), time: t, kind: kind(f, b), submodule: sub });
            }
            (first_after(f, b) != Some(true)).then(|| Change { path: f.clone(), time: t, kind: Kind::Deleted, submodule: false })
        };
        if owners.is_empty() {
            if t > unowned_base {
                rep.unowned.extend(change(unowned_base));
            }
            continue;
        }
        for id in owners {
            let b = concepts[id].1.max(floor);
            if t > b {
                stale.entry(id).or_default().extend(change(b));
            }
        }
    }
    // A missing resource that git shows as deleted is in the lists above.
    let mut at = 0;
    rep.gone.retain(|_| {
        at += 1;
        !explained.contains(&(at - 1))
    });
    let newest_first = |v: &mut Vec<Change>| v.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| a.path.cmp(&b.path)));
    newest_first(&mut rep.unowned);
    for (id, mut files) in stale {
        if files.is_empty() {
            continue;
        }
        newest_first(&mut files);
        rep.concepts.push(StaleConcept { concept: concepts[id].0.clone(), time: concepts[id].1, files });
    }
    rep.concepts.sort_by(|a, b| b.files[0].time.cmp(&a.files[0].time).then_with(|| a.concept.cmp(&b.concept)));
    rep.project = Some(project);
    Ok(rep)
}

/// okf stale --files: every file the check reads, with "code" or "skip" (not code by the
/// stop check's rules or the bundle's upkeep.ignore), so a user can see what .gitignore left.
pub fn files(bundles: &[(PathBuf, String, String)], out: &mut Vec<u8>) -> Result<()> {
    for (root, label, _) in bundles {
        if root.file_name().is_none_or(|n| n != ".okf") {
            writeln!(out, "# {label}: the bundle is the folder itself, no code folder")?;
            continue;
        }
        let project = crate::gate::default_repo_root(root);
        let filter = crate::hook::CodeFilter::new(&crate::hook::parse_upkeep_config(root).ignore)?;
        let (mut all, _) = project_files(&project);
        all.sort();
        writeln!(out, "# {label}: {} files in {}", all.len(), project.display())?;
        for (f, _) in all {
            writeln!(out, "{} {f}", if filter.skips(&f) { "skip" } else { "code" })?;
        }
    }
    Ok(())
}

fn list(out: &mut Vec<u8>, files: &[Change]) -> Result<()> {
    for c in files.iter().take(MAX_SHOWN) {
        writeln!(out, "    {}  {:<7}  {}{}", crate::changes::fmt_full(c.time), c.kind.word(), c.path, if c.submodule { " (submodule)" } else { "" })?;
    }
    if files.len() > MAX_SHOWN {
        writeln!(out, "    ... {} more", files.len() - MAX_SHOWN)?;
    }
    Ok(())
}

/// okf stale: one report per bundle. With check, an error (exit 1) when any bundle is stale
/// (or has dependency drift when `want_drift` is set).
pub fn run(bundles: &[(PathBuf, String, String)], as_json: bool, check_only: bool, want_drift: bool, out: &mut Vec<u8>) -> Result<()> {
    let reports: Vec<Report> = bundles.iter().map(|(root, label, _)| check(root, label, want_drift)).collect::<Result<_>>()?;
    let stale = reports.iter().filter(|r| r.is_stale() || (want_drift && r.has_drift())).count();
    let with_code = reports.iter().filter(|r| r.project.is_some()).count();
    let code_stale = reports.iter().filter(|r| !r.concepts.is_empty() || !r.unowned.is_empty()).count();
    if as_json {
        let pairs = |v: &[Change]| {
            v.iter()
                .map(|c| {
                    let mut j = json!({"path": c.path, "changed": c.time, "kind": c.kind.word()});
                    if c.submodule {
                        j["submodule"] = json!(true);
                    }
                    j
                })
                .collect::<Vec<_>>()
        };
        let v: Vec<_> = reports
            .iter()
            .map(|r| {
                let mut obj = json!({
                    "bundle": r.root, "label": r.label, "project": r.project, "stale": r.is_stale(),
                    "files_checked": r.files_checked, "bundle_changed": r.bundle_time, "reviewed": r.reviewed,
                    "concepts": r.concepts.iter().map(|c| json!({"concept": c.concept, "changed": c.time, "newer_code": pairs(&c.files)})).collect::<Vec<_>>(),
                    "no_concept": pairs(&r.unowned),
                    "resource_not_found": r.gone.iter().map(|(c, p)| json!({"concept": c, "resource": p})).collect::<Vec<_>>(),
                    "expired": r.expired.iter().map(|(c, sa)| json!({"concept": c, "stale_after": sa})).collect::<Vec<_>>(),
                });
                if want_drift {
                    obj["dep_drift"] = json!(r.dep_drift.iter().map(|d| json!({
                        "concept": d.concept,
                        "concept_date": d.concept_date,
                        "newer_dependencies": d.newer_deps.iter().map(|(f, t)| json!({"file": f, "updated": t})).collect::<Vec<_>>(),
                    })).collect::<Vec<_>>());
                }
                obj
            })
            .collect();
        writeln!(out, "{}", serde_json::to_string_pretty(&json!({"stale_bundles": stale, "bundles": v}))?)?;
    } else {
        if stale == 0 {
            writeln!(out, "Up to date: no code is newer than its knowledge ({with_code} bundle(s) with a code folder checked).")?;
        } else if stale == code_stale && with_code > 0 {
            writeln!(out, "{stale} of {with_code} bundle(s) have code newer than their knowledge.")?;
        } else {
            writeln!(out, "{stale} bundle(s) are stale ({with_code} with a code folder checked).")?;
        }
        for r in &reports {
            let Some(project) = &r.project else {
                if !r.is_stale() && !(want_drift && r.has_drift()) {
                    writeln!(out, "\n{}: up to date (standalone bundle, no code folder beside it)", r.label)?;
                } else {
                    writeln!(out, "\n{}: standalone bundle ({} expired, {} dependency drift)", r.label, r.expired.len(), r.dep_drift.len())?;
                    for (c, sa) in &r.expired {
                        writeln!(out, "  {c}: expired stale_after ({sa})")?;
                    }
                    if want_drift {
                        for d in &r.dep_drift {
                            writeln!(out, "  {c} ({cd}) cites newer concept(s):", c = d.concept, cd = d.concept_date)?;
                            for (f, t) in d.newer_deps.iter().take(MAX_SHOWN) {
                                writeln!(out, "    {t}  {f}")?;
                            }
                        }
                    }
                }
                continue;
            };
            if !r.is_stale() && !(want_drift && r.has_drift()) {
                writeln!(out, "\n{}: up to date ({} files in {}, bundle last changed {})", r.label, r.files_checked, project.display(), crate::changes::fmt_full(r.bundle_time))?;
                for (c, p) in &r.gone {
                    writeln!(out, "  {c}: resource {p} is not in the code folder")?;
                }
                continue;
            }
            writeln!(out, "\n{}: {} concept(s) older than their code, {} changed file(s) no concept names", r.label, r.concepts.len(), r.unowned.len())?;
            writeln!(out, "  code folder {} ({} files), bundle last changed {}", project.display(), r.files_checked, crate::changes::fmt_full(r.bundle_time))?;
            let mut seen: HashMap<&str, Kind> = HashMap::new();
            for c in r.concepts.iter().flat_map(|c| c.files.iter()).chain(r.unowned.iter()) {
                // A file two concepts name can be added for one and changed for the other.
                seen.entry(c.path.as_str()).and_modify(|k| if c.kind == Kind::Added { *k = Kind::Added }).or_insert(c.kind);
            }
            let count = |k: Kind| seen.values().filter(|v| **v == k).count();
            writeln!(out, "  {} added, {} changed, {} deleted", count(Kind::Added), count(Kind::Changed), count(Kind::Deleted))?;
            if let Some(t) = r.reviewed {
                writeln!(out, "  okf log --none recorded {}: older changes do not count", crate::changes::fmt_full(t))?;
            }
            for c in &r.concepts {
                writeln!(out, "  {} (changed {}) is older than:", c.concept, crate::changes::fmt_full(c.time))?;
                list(out, &c.files)?;
            }
            if !r.unowned.is_empty() {
                writeln!(out, "  Changed after the bundle, and no concept names them (covers: or resource:):")?;
                list(out, &r.unowned)?;
            }
            for (c, sa) in &r.expired {
                writeln!(out, "  {c}: expired stale_after ({sa})")?;
            }
            if want_drift {
                for d in &r.dep_drift {
                    writeln!(out, "  {c} ({cd}) cites newer concept(s):", c = d.concept, cd = d.concept_date)?;
                    for (f, t) in d.newer_deps.iter().take(MAX_SHOWN) {
                        writeln!(out, "    {t}  {f}")?;
                    }
                    if d.newer_deps.len() > MAX_SHOWN {
                        writeln!(out, "    ... {} more", d.newer_deps.len() - MAX_SHOWN)?;
                    }
                }
            }
            for (c, p) in &r.gone {
                writeln!(out, "  {c}: resource {p} is not in the code folder")?;
            }
        }
        if stale > 0 {
            writeln!(out, "\nNext: update the concepts and add a log entry (okf log add \"...\"). When no update is needed: okf log --none \"<reason>\".")?;
        }
    }
    if check_only && stale > 0 {
        if stale == code_stale && with_code > 0 {
            bail!("{stale} bundle(s) have code newer than their knowledge");
        }
        bail!("{stale} bundle(s) are stale");
    }
    Ok(())
}
