//! okf changed: what changed in a bundle since a time, from okf's own journal.
//!
//! okf keeps, in the bundle's cache folder, a snapshot of each file's outline
//! (changes-state.json) and a journal of the differences it has seen (changes.jsonl).
//! Observing compares the files on disk with the snapshot and appends one event per added,
//! changed or removed file. It runs when a search cache rebuilds (something changed) and at
//! the start of okf changed. No git is needed. The journal knows nothing before its first run.

use crate::bundle::{self, LoadOpts};
use crate::cache;
use anyhow::{Result, bail};
use chrono::{Local, NaiveDate, NaiveDateTime, TimeZone};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

const STATE_FILE: &str = "changes-state.json";
const JOURNAL_FILE: &str = "changes.jsonl";
const LOCK_FILE: &str = "changes.lock";
/// A change of the snapshot's shape: an old snapshot is replaced and gives no events.
const STATE_VERSION: u64 = 1;
/// A lock older than this was left by a process that died.
const STALE_LOCK_SECS: u64 = 30;
/// Above this size the journal drops events older than JOURNAL_KEEP_DAYS.
const JOURNAL_MAX_BYTES: u64 = 2 * 1024 * 1024;
const JOURNAL_KEEP_DAYS: i64 = 180;
/// Files listed per bundle before the rest is counted.
const MAX_FILES_SHOWN: usize = 40;
const LOG_ENTRY_WIDTH: usize = 200;

#[derive(Clone, PartialEq)]
struct SecSnap {
    /// The slug, with ~N added from the second section of the same slug on.
    key: String,
    head: String,
    lines: usize,
    hash: u64,
}

#[derive(Clone)]
struct FileSnap {
    size: u64,
    mtime_ns: i128,
    hash: u64,
    title: String,
    lines: usize,
    secs: Vec<SecSnap>,
}

struct State {
    started: i64,
    observed: i64,
    files: BTreeMap<String, FileSnap>,
}

fn now_secs() -> i64 {
    Local::now().timestamp()
}

fn hex(h: u64) -> String {
    format!("{h:016x}")
}

fn unhex(v: &Value) -> u64 {
    v.as_str().and_then(|s| u64::from_str_radix(s, 16).ok()).unwrap_or(0)
}

fn snap_file(rel: &str, size: u64, mtime_ns: i128, text: &str) -> FileSnap {
    let d = bundle::parse_doc_no_links(rel.to_string(), text);
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let secs = d
        .sections
        .iter()
        .map(|s| {
            let n = seen.entry(s.slug.clone()).or_insert(0);
            *n += 1;
            let key = if *n == 1 { s.slug.clone() } else { format!("{}~{}", s.slug, n) };
            let body = format!("{}\x1e{}", s.headings.join("\x1f"), s.body);
            SecSnap { key, head: s.headings.last().cloned().unwrap_or_default(), lines: s.end + 1 - s.start, hash: cache::xxh64(body.as_bytes(), 0) }
        })
        .collect();
    FileSnap { size, mtime_ns, hash: cache::xxh64(text.as_bytes(), 0), title: d.meta.title.clone(), lines: text.lines().count(), secs }
}

fn state_to_json(s: &State) -> Value {
    let files: serde_json::Map<String, Value> = s
        .files
        .iter()
        .map(|(rel, f)| {
            let secs: Vec<Value> = f.secs.iter().map(|x| json!([x.key, x.head, x.lines, hex(x.hash)])).collect();
            (rel.clone(), json!({"size": f.size, "mtime": f.mtime_ns.to_string(), "hash": hex(f.hash), "title": f.title, "lines": f.lines, "secs": secs}))
        })
        .collect();
    json!({"version": STATE_VERSION, "started": s.started, "observed": s.observed, "files": files})
}

fn state_from_json(v: &Value) -> Option<State> {
    if v.get("version")?.as_u64()? != STATE_VERSION {
        return None;
    }
    let mut files = BTreeMap::new();
    for (rel, f) in v.get("files")?.as_object()? {
        let secs = f
            .get("secs")?
            .as_array()?
            .iter()
            .filter_map(|x| {
                let a = x.as_array()?;
                Some(SecSnap { key: a.first()?.as_str()?.to_string(), head: a.get(1)?.as_str()?.to_string(), lines: a.get(2)?.as_u64()? as usize, hash: unhex(a.get(3)?) })
            })
            .collect();
        files.insert(
            rel.clone(),
            FileSnap {
                size: f.get("size")?.as_u64()?,
                mtime_ns: f.get("mtime")?.as_str()?.parse().ok()?,
                hash: unhex(f.get("hash")?),
                title: f.get("title")?.as_str()?.to_string(),
                lines: f.get("lines")?.as_u64()? as usize,
                secs,
            },
        );
    }
    Some(State { started: v.get("started")?.as_i64()?, observed: v.get("observed")?.as_i64()?, files })
}

/// The section differences between two snapshots of one file, in the new file's order,
/// then the removed sections.
fn diff_secs(old: &[SecSnap], new: &[SecSnap]) -> Vec<Value> {
    let mut out = Vec::new();
    for n in new {
        match old.iter().find(|o| o.key == n.key) {
            None => out.push(json!({"slug": n.key, "head": n.head, "op": "added", "lines": n.lines})),
            Some(o) if o.hash != n.hash => out.push(json!({"slug": n.key, "head": n.head, "op": "changed", "lines": n.lines, "was": o.lines})),
            Some(_) => {}
        }
    }
    for o in old {
        if !new.iter().any(|n| n.key == o.key) {
            out.push(json!({"slug": o.key, "head": o.head, "op": "removed", "was": o.lines}));
        }
    }
    out
}

struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// One observer at a time. A second process skips: the first one records the change.
fn take_lock(dir: &Path) -> Option<Lock> {
    let p = dir.join(LOCK_FILE);
    for _ in 0..2 {
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(_) => return Some(Lock(p)),
            Err(_) => {
                let stale = std::fs::metadata(&p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e.as_secs() > STALE_LOCK_SECS);
                if !stale {
                    return None;
                }
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    None
}

fn append_journal(dir: &Path, events: &[Value]) -> bool {
    if events.is_empty() {
        return true;
    }
    let mut s = String::new();
    for e in events {
        s.push_str(&e.to_string());
        s.push('\n');
    }
    let p = dir.join(JOURNAL_FILE);
    let ok = std::fs::OpenOptions::new().create(true).append(true).open(&p).and_then(|mut f| f.write_all(s.as_bytes())).is_ok();
    if ok && std::fs::metadata(&p).is_ok_and(|m| m.len() > JOURNAL_MAX_BYTES) {
        // Keep the start marker and the recent events.
        let floor = now_secs() - JOURNAL_KEEP_DAYS * 86_400;
        if let Ok(t) = std::fs::read_to_string(&p) {
            let kept: String = t
                .lines()
                .filter(|l| serde_json::from_str::<Value>(l).is_ok_and(|v| v["kind"] == "start" || v["at"].as_i64().unwrap_or(0) >= floor))
                .map(|l| format!("{l}\n"))
                .collect();
            cache::atomic_write(dir, &p, kept.as_bytes());
        }
    }
    ok
}

/// Compare the bundle's files with the snapshot and append what changed to the journal.
/// Never fails: a cache folder that cannot be written means no journal, and
/// read_events then says so. log.md is left out; its entries are read by time.
pub fn observe(root: &Path) {
    let dir = cache::cache_dir(root);
    if cache::ensure_cache_dir(&dir).is_err() {
        return;
    }
    let Some(_lock) = take_lock(&dir) else { return };
    let now = now_secs();
    let disk: Vec<bundle::DiskFile> = bundle::collect_disk_files(root, LoadOpts { ignore: false, count_ignored: false }).into_iter().filter(|f| f.rel != "log.md").collect();
    let state_path = dir.join(STATE_FILE);
    let old = std::fs::read_to_string(&state_path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| state_from_json(&v));
    let read_snap = |f: &bundle::DiskFile| std::fs::read_to_string(&f.path).ok().map(|t| snap_file(&f.rel, f.size, f.mtime_ns, &t));

    let Some(old) = old else {
        // First run, or a snapshot from another version: record the state, no events.
        let files: BTreeMap<String, FileSnap> = disk.par_iter().filter_map(|f| read_snap(f).map(|s| (f.rel.clone(), s))).collect();
        let mut first = vec![json!({"at": now, "kind": "start"})];
        first.extend(git_worktree_events(root, now));
        if append_journal(&dir, &first) {
            cache::atomic_write(&dir, &state_path, state_to_json(&State { started: now, observed: now, files }).to_string().as_bytes());
        }
        return;
    };

    let touched: Vec<&bundle::DiskFile> = disk.iter().filter(|f| old.files.get(&f.rel).is_none_or(|p| p.size != f.size || p.mtime_ns != f.mtime_ns)).collect();
    let removed: Vec<&String> = old.files.keys().filter(|rel| disk.binary_search_by(|f| f.rel.as_str().cmp(rel.as_str())).is_err()).collect();
    if touched.is_empty() && removed.is_empty() {
        return;
    }
    let snaps: Vec<(&bundle::DiskFile, Option<FileSnap>)> = touched.par_iter().map(|f| (*f, read_snap(f))).collect();
    let mut files = old.files.clone();
    let mut events: Vec<Value> = Vec::new();
    for (f, snap) in snaps {
        let Some(snap) = snap else { continue };
        // The file's own change time when okf was not looking; else the time okf saw it.
        let mtime = (f.mtime_ns / 1_000_000_000) as i64;
        let at = if mtime > old.observed && mtime <= now { mtime } else { now };
        match old.files.get(&f.rel) {
            None => events.push(json!({"at": at, "seen": now, "file": f.rel, "kind": "added", "title": snap.title, "lines": snap.lines, "hash": hex(snap.hash)})),
            Some(prev) if prev.hash != snap.hash => {
                events.push(json!({"at": at, "seen": now, "file": f.rel, "kind": "changed", "title": snap.title, "lines": snap.lines, "was": prev.lines, "hash": hex(snap.hash), "secs": diff_secs(&prev.secs, &snap.secs)}));
            }
            Some(_) => {}
        }
        files.insert(f.rel.clone(), snap);
    }
    for rel in removed {
        let prev = &old.files[rel];
        events.push(json!({"at": now, "seen": now, "file": rel, "kind": "removed", "title": prev.title, "was": prev.lines}));
        files.remove(rel);
    }
    // The journal first: a crash before the snapshot is written repeats an event, and
    // read_events drops a repeat by its hash. The other order would lose it.
    if append_journal(&dir, &events) {
        cache::atomic_write(&dir, &state_path, state_to_json(&State { started: old.started, observed: now, files }).to_string().as_bytes());
    }
}

fn git_out(root: &Path, args: &[&str]) -> Option<String> {
    use std::process::{Command, Stdio};
    let o = Command::new("git").arg("-C").arg(root).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The edits git has not committed, as journal events: HEAD against each file on disk,
/// dated by the file's own change time. Written once, when a bundle's journal starts, so
/// the journal also holds what was changed and not committed before it began. Empty when
/// git does not track the bundle.
fn git_worktree_events(root: &Path, now: i64) -> Vec<Value> {
    let inner = || -> Option<Vec<Value>> {
        let prefix = git_out(root, &["rev-parse", "--show-prefix"])?.trim().to_string();
        let status = git_out(root, &["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--", "."])?;
        let dirty: Vec<String> = status
            .split('\0')
            .filter(|e| e.len() > 3)
            .filter_map(|e| e[3..].strip_prefix(prefix.as_str()).map(str::to_string))
            .filter(|rel| rel.ends_with(".md") && rel != "log.md")
            .collect();
        // A bundle with no commit yet has no HEAD: every file would read as added.
        git_out(root, &["rev-parse", "--verify", "-q", "HEAD"])?;
        let heads = git_texts(root, &dirty.iter().map(|rel| format!("HEAD:{prefix}{rel}")).collect::<Vec<_>>())?;
        let mut events = Vec::new();
        for (rel, head) in dirty.iter().zip(heads) {
            let path = root.join(rel);
            let disk = std::fs::read_to_string(&path).ok();
            let at = std::fs::metadata(&path).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(now, |d| (d.as_secs() as i64).min(now));
            let old = head.as_deref().map(|t| snap_file(rel, 0, 0, t));
            let new = disk.as_deref().map(|t| snap_file(rel, 0, 0, t));
            match (old, new) {
                (None, Some(n)) => events.push(json!({"at": at, "seen": now, "file": rel, "kind": "added", "title": n.title, "lines": n.lines, "from": "git-worktree"})),
                (Some(o), None) => events.push(json!({"at": at, "seen": now, "file": rel, "kind": "removed", "title": o.title, "was": o.lines, "from": "git-worktree"})),
                (Some(o), Some(n)) if o.hash != n.hash => events.push(json!({"at": at, "seen": now, "file": rel, "kind": "changed", "title": n.title, "lines": n.lines, "was": o.lines, "secs": diff_secs(&o.secs, &n.secs), "from": "git-worktree"})),
                _ => {}
            }
        }
        events.sort_by_key(|e| e["at"].as_i64().unwrap_or(0));
        Some(events)
    };
    inner().unwrap_or_default()
}

/// The text of each `<rev>:<path>` from one git process; None for a path that commit lacks.
fn git_texts(root: &Path, specs: &[String]) -> Option<Vec<Option<String>>> {
    use std::process::{Command, Stdio};
    if specs.is_empty() {
        return Some(Vec::new());
    }
    let mut child = Command::new("git").arg("-C").arg(root).args(["cat-file", "--batch"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let input = specs.join("\n") + "\n";
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    let bytes = out.stdout;
    let mut texts: Vec<Option<String>> = Vec::with_capacity(specs.len());
    let mut i = 0;
    while texts.len() < specs.len() && i < bytes.len() {
        let end = i + bytes[i..].iter().position(|b| *b == b'\n')?;
        let header = std::str::from_utf8(&bytes[i..end]).ok()?;
        i = end + 1;
        let mut parts = header.rsplit(' ');
        let (last, kind) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        match (kind, last.parse::<usize>()) {
            ("blob", Ok(size)) if i + size <= bytes.len() => {
                texts.push(Some(String::from_utf8_lossy(&bytes[i..i + size]).into_owned()));
                i += size + 1;
            }
            (_, Ok(size)) if header.split(' ').count() == 3 => {
                texts.push(None); // a tree or another object at that path
                i += size + 1;
            }
            _ => texts.push(None), // "<spec> missing": no such file in that commit
        }
    }
    if texts.len() != specs.len() {
        return None;
    }
    Some(texts)
}

/// The commits in [since, until] that touched a bundle git tracks, as one event per file
/// in the journal's shape: the file before the first of those commits against the file
/// after the last. None when the bundle is not in a git work tree, git does not track it,
/// or git is not installed. Uncommitted edits are not in it: see `git_worktree_events`.
fn git_events(root: &Path, since: i64, until: i64) -> Option<Vec<Value>> {
    if since > until {
        return Some(Vec::new());
    }
    let git = |args: &[&str]| git_out(root, args);
    let prefix = git(&["rev-parse", "--show-prefix"])?.trim().to_string();
    if git(&["ls-files", "--", "index.md"])?.trim().is_empty() && git(&["ls-files", "--", "."])?.trim().is_empty() {
        return None;
    }
    let log = git(&["log", &format!("--since=@{since}"), &format!("--until=@{until}"), "--format=%x01%H %ct", "--name-status", "--no-renames", "--relative", "--", "."])?;
    // Newest commit first. Per file: its newest commit and status, and its oldest.
    struct Seen {
        new_commit: String,
        new_status: char,
        at: i64,
        old_commit: String,
        old_status: char,
    }
    let mut files: BTreeMap<String, Seen> = BTreeMap::new();
    let (mut commit, mut at) = (String::new(), 0i64);
    for l in log.lines() {
        if let Some(h) = l.strip_prefix('\x01') {
            let mut p = h.split(' ');
            commit = p.next().unwrap_or("").to_string();
            at = p.next().and_then(|t| t.parse().ok()).unwrap_or(0);
            continue;
        }
        let Some((status, rel)) = l.split_once('\t') else { continue };
        if !rel.ends_with(".md") || rel == "log.md" || commit.is_empty() {
            continue;
        }
        let st = status.chars().next().unwrap_or('M');
        match files.get_mut(rel) {
            Some(s) => {
                s.old_commit = commit.clone();
                s.old_status = st;
            }
            None => {
                files.insert(rel.to_string(), Seen { new_commit: commit.clone(), new_status: st, at, old_commit: commit.clone(), old_status: st });
            }
        }
    }
    // One git process reads every old and new text.
    let mut specs: Vec<String> = Vec::new();
    for (rel, s) in &files {
        specs.push(format!("{}^:{prefix}{rel}", s.old_commit));
        specs.push(format!("{}:{prefix}{rel}", s.new_commit));
    }
    let texts = git_texts(root, &specs)?;
    let mut events: Vec<Value> = Vec::new();
    for (n, (rel, s)) in files.iter().enumerate() {
        let old = if s.old_status == 'A' { None } else { texts[2 * n].as_deref().map(|t| snap_file(rel, 0, 0, t)) };
        let new = if s.new_status == 'D' { None } else { texts[2 * n + 1].as_deref().map(|t| snap_file(rel, 0, 0, t)) };
        match (old, new) {
            (None, Some(n)) => events.push(json!({"at": s.at, "file": rel, "kind": "added", "title": n.title, "lines": n.lines})),
            (Some(o), None) => events.push(json!({"at": s.at, "file": rel, "kind": "removed", "title": o.title, "was": o.lines})),
            (Some(o), Some(n)) if o.hash != n.hash => events.push(json!({"at": s.at, "file": rel, "kind": "changed", "title": n.title, "lines": n.lines, "was": o.lines, "secs": diff_secs(&o.secs, &n.secs)})),
            _ => {}
        }
    }
    Some(events)
}

/// One file's changes inside a window, merged from its events.
pub struct FileChange {
    pub file: String,
    pub title: String,
    /// "added", "changed" or "removed".
    pub kind: &'static str,
    pub at: i64,
    pub lines: usize,
    /// (slug key, heading, op, lines now, lines before).
    pub secs: Vec<(String, String, &'static str, usize, usize)>,
}

pub struct BundleChanges {
    /// When the journal began; None when there is no journal (the cache folder is read-only).
    pub started: Option<i64>,
    /// The part of the window before the journal began was read from git commits.
    pub from_git: bool,
    pub files: Vec<FileChange>,
}

fn op_of(s: &str) -> &'static str {
    match s {
        "added" => "added",
        "removed" => "removed",
        _ => "changed",
    }
}

/// What changed in [since, until]: the journal's events, and, for the part of the window
/// before the journal began, the commits of a bundle that git tracks. Merged per file,
/// newest file first.
pub fn read_events(root: &Path, since: i64, until: i64) -> BundleChanges {
    let dir = cache::cache_dir(root);
    let text = std::fs::read_to_string(dir.join(JOURNAL_FILE)).unwrap_or_default();
    let mut started = None;
    let mut by_file: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    // git first: its commits are older than every journal event.
    let journal_start = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v["kind"] == "start").filter_map(|v| v["at"].as_i64()).min();
    let gap_end = journal_start.map_or(until, |s| s.min(until));
    let mut from_git = false;
    if journal_start.is_none_or(|s| s > since) {
        if let Some(evs) = git_events(root, since, gap_end) {
            from_git = true;
            for v in evs {
                if let Some(file) = v["file"].as_str().map(str::to_string) {
                    by_file.entry(file).or_default().push(v);
                }
            }
        }
    }
    let mut last_hash: BTreeMap<String, String> = BTreeMap::new();
    for l in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        let at = v["at"].as_i64().unwrap_or(0);
        if v["kind"] == "start" {
            started = Some(started.map_or(at, |s: i64| s.min(at)));
            continue;
        }
        let Some(file) = v["file"].as_str().map(str::to_string) else { continue };
        // The same content recorded twice (a crash between journal and snapshot): once.
        if let Some(h) = v["hash"].as_str() {
            if last_hash.get(&file).is_some_and(|p| p == h) {
                continue;
            }
            last_hash.insert(file.clone(), h.to_string());
        } else {
            last_hash.remove(&file);
        }
        if at >= since && at <= until {
            by_file.entry(file).or_default().push(v);
        }
    }
    let mut files: Vec<FileChange> = Vec::new();
    for (file, evs) in by_file {
        let first = op_of(evs[0]["kind"].as_str().unwrap_or(""));
        let last_ev = evs.last().expect("not empty");
        let last = op_of(last_ev["kind"].as_str().unwrap_or(""));
        let kind = match (first, last) {
            ("added", "removed") => continue, // made and deleted inside the window
            (_, "removed") => "removed",
            ("added", _) => "added",
            _ => "changed",
        };
        let mut secs: Vec<(String, String, &'static str, usize, usize)> = Vec::new();
        if kind == "changed" {
            for e in &evs {
                for s in e["secs"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                    let key = s["slug"].as_str().unwrap_or("").to_string();
                    let head = s["head"].as_str().unwrap_or("").to_string();
                    let op = op_of(s["op"].as_str().unwrap_or(""));
                    let lines = s["lines"].as_u64().unwrap_or(0) as usize;
                    let was = s["was"].as_u64().unwrap_or(0) as usize;
                    match secs.iter().position(|x| x.0 == key) {
                        None => secs.push((key, head, op, lines, was)),
                        Some(i) => {
                            let prev = secs[i].2;
                            match (prev, op) {
                                ("added", "removed") => {
                                    secs.remove(i);
                                }
                                ("added", _) => secs[i] = (key, head, "added", lines, 0),
                                ("removed", "added") => secs[i] = (key, head, "changed", lines, secs[i].4),
                                (_, "removed") => secs[i] = (key, head, "removed", 0, secs[i].4),
                                _ => secs[i] = (key, head, "changed", lines, secs[i].4),
                            }
                        }
                    }
                }
            }
        }
        files.push(FileChange {
            file,
            title: last_ev["title"].as_str().unwrap_or("").to_string(),
            kind,
            at: last_ev["at"].as_i64().unwrap_or(0),
            lines: last_ev["lines"].as_u64().or(last_ev["was"].as_u64()).unwrap_or(0) as usize,
            secs,
        });
    }
    files.sort_by(|a, b| b.at.cmp(&a.at).then(a.file.cmp(&b.file)));
    BundleChanges { started, from_git, files }
}

/// A time for --since or --until: a span back from now (90min, 8h, 2d, 1w), today,
/// yesterday, a date, or a date with a time. For --until a bare date means the end of that day.
pub fn parse_when(s: &str, end_of_day: bool) -> Result<i64> {
    let t = s.trim();
    let now = Local::now();
    let local = |dt: NaiveDateTime| -> Result<i64> {
        match Local.from_local_datetime(&dt).earliest() {
            Some(x) => Ok(x.timestamp()),
            None => bail!("{s:?} is not a real local time"),
        }
    };
    let day = |d: NaiveDate| -> Result<i64> {
        let start = local(d.and_hms_opt(0, 0, 0).expect("midnight"))?;
        Ok(if end_of_day { start + 86_400 - 1 } else { start })
    };
    match t {
        "now" => return Ok(now.timestamp()),
        "today" => return day(now.date_naive()),
        "yesterday" => return day(now.date_naive().pred_opt().expect("a day before")),
        _ => {}
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < t.len() && !t[digits..].contains(['-', ':', 'T', ' ']) {
        let n: i64 = t[..digits].parse().map_err(|_| anyhow::anyhow!("bad number in {s:?}"))?;
        let unit = match &t[digits..] {
            "min" | "m" => 60,
            "h" => 3_600,
            "d" => 86_400,
            "w" => 7 * 86_400,
            u => bail!("unknown unit {u:?} in {s:?}: use min, h, d or w, such as 8h"),
        };
        return Ok(now.timestamp() - n * unit);
    }
    if let Ok(d) = NaiveDate::parse_from_str(t, "%Y-%m-%d") {
        return day(d);
    }
    for f in ["%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(t, f) {
            return local(dt);
        }
    }
    bail!("cannot read the time {s:?}: write 8h, 2d, 1w, today, yesterday, 2026-11-25 or 2026-11-25T09:30")
}

/// The log.md entries inside the window, newest first, as (shown time, text). An entry
/// with no time of its own counts when its day touches the window.
fn log_entries(root: &Path, since: i64, until: i64) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(root.join("log.md")) else { return Vec::new() };
    let mut out = Vec::new();
    for (date, entry) in crate::timeline::log_entries(&text) {
        let Ok(d) = NaiveDate::parse_from_str(date.split_whitespace().next().unwrap_or(""), "%Y-%m-%d") else { continue };
        let hm = entry.get(..5).filter(|p| p.as_bytes()[2] == b':' && entry[5..].starts_with(' ')).and_then(|p| chrono::NaiveTime::parse_from_str(p, "%H:%M").ok());
        let to_ts = |dt: NaiveDateTime| Local.from_local_datetime(&dt).earliest().map(|x| x.timestamp());
        let inside = match hm {
            Some(t) => to_ts(d.and_time(t)).is_some_and(|ts| ts >= since - 59 && ts <= until),
            None => to_ts(d.and_hms_opt(0, 0, 0).expect("midnight")).is_some_and(|start| start + 86_399 >= since && start <= until),
        };
        if inside {
            let shown: String = if entry.chars().count() > LOG_ENTRY_WIDTH { entry.chars().take(LOG_ENTRY_WIDTH).collect::<String>() + "…" } else { entry };
            out.push((date, shown));
        }
    }
    out
}

fn fmt_time(ts: i64) -> String {
    let Some(t) = Local.timestamp_opt(ts, 0).earliest() else { return "?".to_string() };
    if t.date_naive() == Local::now().date_naive() { t.format("%H:%M").to_string() } else { t.format("%m-%d %H:%M").to_string() }
}

pub fn fmt_full(ts: i64) -> String {
    Local.timestamp_opt(ts, 0).earliest().map(|t| t.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_else(|| "?".to_string())
}

fn sec_name(key: &str) -> String {
    if key.is_empty() { "(text before the first heading)".to_string() } else { format!("#{key}") }
}

/// okf changed: observe every bundle of the set, then print what its journal and its
/// log.md hold for the window. bundles is (root, label, reason); own marks the cwd's bundle.
pub fn run(bundles: &[(PathBuf, String, String)], own: Option<&Path>, since: i64, until: i64, as_json: bool, out: &mut Vec<u8>) -> Result<()> {
    if since > until {
        bail!("--since ({}) is after --until ({})", fmt_full(since), fmt_full(until));
    }
    let per: Vec<(BundleChanges, Vec<(String, String)>)> = bundles
        .par_iter()
        .map(|(root, _, _)| {
            observe(root);
            (read_events(root, since, until), log_entries(root, since, until))
        })
        .collect();

    if as_json {
        let arr: Vec<Value> = bundles
            .iter()
            .zip(&per)
            .map(|((root, label, reason), (ch, log))| {
                let files: Vec<Value> = ch
                    .files
                    .iter()
                    .map(|f| {
                        let secs: Vec<Value> = f.secs.iter().map(|s| json!({"section": s.0, "heading": s.1, "op": s.2, "lines": s.3, "lines_before": s.4})).collect();
                        json!({"path": f.file, "title": f.title, "kind": f.kind, "at": f.at, "lines": f.lines, "sections": secs})
                    })
                    .collect();
                let log: Vec<Value> = log.iter().map(|(d, e)| json!({"date": d, "entry": e})).collect();
                json!({"bundle": root.to_string_lossy(), "bundle_name": label, "reason": reason, "journal_start": ch.started, "git_backfill": ch.from_git, "files": files, "log": log})
            })
            .collect();
        writeln!(out, "{}", json!({"since": since, "until": until, "bundles": arr}))?;
        return Ok(());
    }

    let n_files: usize = per.iter().map(|(c, _)| c.files.len()).sum();
    let n_secs: usize = per.iter().map(|(c, _)| c.files.iter().map(|f| f.secs.len()).sum::<usize>()).sum();
    let n_log: usize = per.iter().map(|(_, l)| l.len()).sum();
    let n_changed = per.iter().filter(|(c, l)| !c.files.is_empty() || !l.is_empty()).count();
    let window = if until >= now_secs() - 1 { format!("since {}", fmt_full(since)) } else { format!("from {} to {}", fmt_full(since), fmt_full(until)) };
    if n_changed == 0 {
        writeln!(out, "No change {window} in {} bundle{}.", bundles.len(), if bundles.len() == 1 { "" } else { "s" })?;
    } else {
        writeln!(out, "Changed {window}: {n_changed} of {} bundle{}, {n_files} file{}, {n_secs} section{}, {n_log} log entr{}.", bundles.len(), if bundles.len() == 1 { "" } else { "s" }, if n_files == 1 { "" } else { "s" }, if n_secs == 1 { "" } else { "s" }, if n_log == 1 { "y" } else { "ies" })?;
    }
    let mut quiet: Vec<String> = Vec::new();
    let mut read_one: Option<String> = None;
    for ((root, label, reason), (ch, log)) in bundles.iter().zip(&per) {
        let is_own = own == Some(root.as_path());
        let name = if is_own { format!("{label} (own)") } else { format!("[{label}] ({reason})") };
        // What the journal cannot answer for this window.
        let gap = match (ch.started, ch.from_git) {
            (None, true) => Some("no journal (the cache folder cannot be written): file changes come from git commits, and uncommitted edits are unknown".to_string()),
            (None, false) => Some("no journal: the cache folder cannot be written, so file changes are unknown".to_string()),
            (Some(s), true) if s > since => Some(format!("the journal starts {}: changes before it come from git (commits, and uncommitted edits by their file time)", fmt_full(s))),
            (Some(s), false) if s > since => Some(format!("the journal starts {}: file changes before it are unknown", fmt_full(s))),
            _ => None,
        };
        if ch.files.is_empty() && log.is_empty() {
            quiet.push(match &gap {
                Some(g) => format!("{name}: {g}"),
                None => name,
            });
            continue;
        }
        writeln!(out)?;
        writeln!(out, "{name}  {}", root.display())?;
        for f in ch.files.iter().take(MAX_FILES_SHOWN) {
            let mark = match f.kind {
                "added" => "+",
                "removed" => "-",
                _ => "~",
            };
            let detail = match f.kind {
                "added" => format!("added {}, {} lines", fmt_time(f.at), f.lines),
                "removed" => format!("removed {}", fmt_time(f.at)),
                _ if f.secs.is_empty() => format!("{}, frontmatter only", fmt_time(f.at)),
                _ => fmt_time(f.at),
            };
            writeln!(out, "  {mark} {}  {}  [{detail}]", f.file, f.title)?;
            for (key, head, op, lines, was) in &f.secs {
                let (m, d) = match *op {
                    "added" => ("+", format!("{lines} lines")),
                    "removed" => ("-", format!("was {was} lines")),
                    _ if lines == was => ("~", format!("{lines} lines")),
                    _ => ("~", format!("{was} -> {lines} lines")),
                };
                writeln!(out, "      {m} {}  {head}  ({d})", sec_name(key))?;
                if read_one.is_none() && *op != "removed" && !key.is_empty() && !key.contains('~') {
                    let target = format!("{}#{key}", f.file);
                    read_one = Some(if is_own { format!("okf show {target}") } else { format!("okf --bundle {} show {target}", root.display()) });
                }
            }
            if read_one.is_none() && f.kind == "added" {
                read_one = Some(if is_own { format!("okf show {}", f.file) } else { format!("okf --bundle {} show {}", root.display(), f.file) });
            }
        }
        if ch.files.len() > MAX_FILES_SHOWN {
            writeln!(out, "  … {} more files: okf --bundle {} changed", ch.files.len() - MAX_FILES_SHOWN, root.display())?;
        }
        if !log.is_empty() {
            writeln!(out, "  Log:")?;
            for (d, e) in log {
                writeln!(out, "    {d}  {e}")?;
            }
        }
        if let Some(g) = gap {
            writeln!(out, "  Note: {g}.")?;
        }
    }
    if !quiet.is_empty() {
        writeln!(out)?;
        writeln!(out, "No change: {}", quiet.join("; "))?;
    }
    if let Some(r) = read_one {
        writeln!(out, "Read one: {r}")?;
    }
    Ok(())
}
