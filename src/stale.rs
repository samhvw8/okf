//! okf stale: code that changed after the knowledge that describes it.
//!
//! For each bundle it lists every file of the project folder (the folder that holds .okf/),
//! following .gitignore, and compares change times. A concept names its code with covers:
//! globs or a resource: path. A file a concept names is compared with that concept; any
//! other file is compared with the newest change of the whole bundle. The time of a file is
//! its last commit when git tracks it and it has no uncommitted edit, else its mtime.

use crate::bundle::{LoadOpts, load_with};
use anyhow::{Result, bail};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};

/// Files listed under one concept or under "no concept" before "+N more".
const MAX_SHOWN: usize = 12;

pub struct StaleConcept {
    pub concept: String,
    pub time: i64,
    /// Newest first.
    pub files: Vec<(String, i64)>,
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
    pub unowned: Vec<(String, i64)>,
    /// (concept, resource) for a resource: path that is no longer there.
    pub gone: Vec<(String, String)>,
}

impl Report {
    /// A resource that is not found is shown and does not count: the file can be one git
    /// ignores, or one that is on another machine.
    pub fn is_stale(&self) -> bool {
        !self.concepts.is_empty() || !self.unowned.is_empty()
    }
}

fn mtime(p: &Path) -> Option<i64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(m.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// Every file of the project folder that .gitignore does not exclude, as (path relative to
/// the folder, mtime). Left out: .git, any .okf bundle, and a folder with a bundle of its own.
/// In a git work tree the list is git's own (tracked files, and untracked files git does not
/// ignore). Elsewhere it is a walk that reads the .gitignore files inside the folder.
fn project_files(project: &Path) -> Vec<(String, i64)> {
    if let Some(listed) = git_files(project) {
        let mut nested: HashMap<PathBuf, bool> = HashMap::new();
        let mut out = Vec::new();
        'file: for rel in listed {
            if rel.split('/').any(|p| p == ".okf" || p == ".okfcache") {
                continue;
            }
            // A folder below the project with a bundle of its own belongs to that bundle.
            let mut dir = Path::new(&rel).parent();
            while let Some(d) = dir.filter(|d| !d.as_os_str().is_empty()) {
                if *nested.entry(d.to_path_buf()).or_insert_with(|| project.join(d).join(".okf").is_dir()) {
                    continue 'file;
                }
                dir = d.parent();
            }
            let p = project.join(&rel);
            if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
                if let Some(t) = mtime(&p) {
                    out.push((rel, t));
                }
            }
        }
        return out;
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
    out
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

/// The last commit time of each wanted file git tracks and that has no uncommitted edit.
/// The log is read newest first and stopped when every wanted file has a time. None when
/// the folder is not in a git work tree with a commit.
fn commit_times(project: &Path, want: &HashSet<&str>) -> Option<HashMap<String, i64>> {
    use std::process::{Command, Stdio};
    let tracked: HashSet<String> = git_lines(project, &["ls-files"])?.into_iter().collect();
    let dirty: HashSet<String> = git_lines(project, &["diff", "--name-only", "--no-renames", "--relative", "HEAD", "--", "."])?.into_iter().collect();
    let mut left: HashSet<&str> = want.iter().copied().filter(|f| tracked.contains(*f) && !dirty.contains(*f)).collect();
    let mut times = HashMap::new();
    if left.is_empty() {
        return Some(times);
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
    Some(times)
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
    /// A relative path that is in neither the code folder nor the bundle.
    Gone,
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
    Claim::Gone
}

pub fn check(root: &Path, label: &str) -> Result<Report> {
    let mut rep = Report { label: label.to_string(), root: root.to_path_buf(), project: None, files_checked: 0, bundle_time: 0, reviewed: None, concepts: Vec::new(), unowned: Vec::new(), gone: Vec::new() };
    if root.file_name().is_none_or(|n| n != ".okf") {
        return Ok(rep);
    }
    let project = crate::gate::default_repo_root(root);
    let project = std::fs::canonicalize(&project).unwrap_or(project);
    let bundle = load_with(root, LoadOpts { ignore: false, count_ignored: false })?;
    let upkeep = crate::hook::parse_upkeep_config(root);
    let filter = crate::hook::CodeFilter::new(&upkeep.ignore)?;

    let code: Vec<(String, i64)> = project_files(&project).into_iter().filter(|(f, _)| !filter.skips(f)).collect();
    let docs: Vec<(String, i64)> = bundle.docs.iter().filter_map(|d| { let rel = format!(".okf/{}", d.rel); mtime(&project.join(&rel)).map(|t| (rel, t)) }).collect();
    let want: HashSet<&str> = code.iter().chain(docs.iter()).map(|(f, _)| f.as_str()).collect();
    let commits = commit_times(&project, &want).unwrap_or_default();
    let time = |f: &str, m: i64| commits.get(f).copied().unwrap_or(m);

    rep.files_checked = code.len();
    rep.bundle_time = docs.iter().map(|(f, m)| time(f, *m)).max().unwrap_or(0);
    rep.reviewed = crate::hook::no_update_time(&project.to_string_lossy());
    let floor = rep.reviewed.unwrap_or(0);
    let doc_time: HashMap<&str, i64> = docs.iter().map(|(f, m)| (f.as_str(), time(f, *m))).collect();

    // What each concept names: exact files, folders, and covers globs.
    let mut by_file: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_dir: Vec<(String, usize)> = Vec::new();
    let mut by_glob: Vec<(String, usize)> = Vec::new();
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
                Claim::Gone => {
                    if !rep.gone.iter().any(|(c, p)| c == &d.rel && p == &r) {
                        rep.gone.push((d.rel.clone(), r));
                    }
                }
                Claim::NotLocal => {}
            }
        }
    }

    let unowned_base = rep.bundle_time.max(floor);
    let oldest = concepts.iter().map(|c| c.1).min().unwrap_or(i64::MAX).min(unowned_base).max(floor);
    let mut stale: BTreeMap<usize, Vec<(String, i64)>> = BTreeMap::new();
    for (f, m) in &code {
        let t = time(f, *m);
        if t <= oldest {
            continue;
        }
        let mut owners: Vec<usize> = by_file.get(f).cloned().unwrap_or_default();
        owners.extend(by_dir.iter().filter(|(p, _)| f.starts_with(p.as_str())).map(|(_, id)| *id));
        owners.extend(by_glob.iter().filter(|(g, _)| crate::gate::glob_match(g, f)).map(|(_, id)| *id));
        owners.sort_unstable();
        owners.dedup();
        if owners.is_empty() {
            if t > unowned_base {
                rep.unowned.push((f.clone(), t));
            }
            continue;
        }
        for id in owners {
            if t > concepts[id].1.max(floor) {
                stale.entry(id).or_default().push((f.clone(), t));
            }
        }
    }
    let newest_first = |v: &mut Vec<(String, i64)>| v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    newest_first(&mut rep.unowned);
    for (id, mut files) in stale {
        newest_first(&mut files);
        rep.concepts.push(StaleConcept { concept: concepts[id].0.clone(), time: concepts[id].1, files });
    }
    rep.concepts.sort_by(|a, b| b.files[0].1.cmp(&a.files[0].1).then_with(|| a.concept.cmp(&b.concept)));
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
        let mut all = project_files(&project);
        all.sort();
        writeln!(out, "# {label}: {} files in {}", all.len(), project.display())?;
        for (f, _) in all {
            writeln!(out, "{} {f}", if filter.skips(&f) { "skip" } else { "code" })?;
        }
    }
    Ok(())
}

fn list(out: &mut Vec<u8>, files: &[(String, i64)]) -> Result<()> {
    for (f, t) in files.iter().take(MAX_SHOWN) {
        writeln!(out, "    {}  {f}", crate::changes::fmt_full(*t))?;
    }
    if files.len() > MAX_SHOWN {
        writeln!(out, "    ... {} more", files.len() - MAX_SHOWN)?;
    }
    Ok(())
}

/// okf stale: one report per bundle. With check, an error (exit 1) when any bundle is stale.
pub fn run(bundles: &[(PathBuf, String, String)], as_json: bool, check_only: bool, out: &mut Vec<u8>) -> Result<()> {
    let reports: Vec<Report> = bundles.iter().map(|(root, label, _)| check(root, label)).collect::<Result<_>>()?;
    let stale = reports.iter().filter(|r| r.is_stale()).count();
    if as_json {
        let pairs = |v: &[(String, i64)]| v.iter().map(|(f, t)| json!({"path": f, "changed": t})).collect::<Vec<_>>();
        let v: Vec<_> = reports
            .iter()
            .map(|r| {
                json!({
                    "bundle": r.root, "label": r.label, "project": r.project, "stale": r.is_stale(),
                    "files_checked": r.files_checked, "bundle_changed": r.bundle_time, "reviewed": r.reviewed,
                    "concepts": r.concepts.iter().map(|c| json!({"concept": c.concept, "changed": c.time, "newer_code": pairs(&c.files)})).collect::<Vec<_>>(),
                    "no_concept": pairs(&r.unowned),
                    "resource_not_found": r.gone.iter().map(|(c, p)| json!({"concept": c, "resource": p})).collect::<Vec<_>>(),
                })
            })
            .collect();
        writeln!(out, "{}", serde_json::to_string_pretty(&json!({"stale_bundles": stale, "bundles": v}))?)?;
    } else {
        let with_code = reports.iter().filter(|r| r.project.is_some()).count();
        if stale == 0 {
            writeln!(out, "Up to date: no code is newer than its knowledge ({with_code} bundle(s) with a code folder checked).")?;
        } else {
            writeln!(out, "{stale} of {with_code} bundle(s) have code newer than their knowledge.")?;
        }
        for r in &reports {
            let Some(project) = &r.project else {
                writeln!(out, "\n{}: not checked, the bundle is the folder itself (no code folder beside it)", r.label)?;
                continue;
            };
            if !r.is_stale() {
                writeln!(out, "\n{}: up to date ({} files in {}, bundle last changed {})", r.label, r.files_checked, project.display(), crate::changes::fmt_full(r.bundle_time))?;
                for (c, p) in &r.gone {
                    writeln!(out, "  {c}: resource {p} is not in the code folder")?;
                }
                continue;
            }
            writeln!(out, "\n{}: {} concept(s) older than their code, {} changed file(s) no concept names", r.label, r.concepts.len(), r.unowned.len())?;
            writeln!(out, "  code folder {} ({} files), bundle last changed {}", project.display(), r.files_checked, crate::changes::fmt_full(r.bundle_time))?;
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
            for (c, p) in &r.gone {
                writeln!(out, "  {c}: resource {p} is not in the code folder")?;
            }
        }
        if stale > 0 {
            writeln!(out, "\nNext: update the concepts and add a log entry (okf log add \"...\"). When no update is needed: okf log --none \"<reason>\".")?;
        }
    }
    if check_only && stale > 0 {
        bail!("{stale} bundle(s) have code newer than their knowledge");
    }
    Ok(())
}
