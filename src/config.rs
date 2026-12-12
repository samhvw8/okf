//! okf.config.toml: which bundles `okf find` and `okf hook prompt` search at a folder.
//!
//! Two files with this name, both read-only for okf:
//! - the user file, `$XDG_CONFIG_HOME/okf.config.toml` (else `~/.config/okf.config.toml`):
//!   `always` (bundles searched from everywhere) and `children` (the default depth);
//! - a project file, the nearest `okf.config.toml` from the cwd up to `$HOME`:
//!   `children`, `also` (bundles inside that folder) and `always = false`.
//!
//! Leak rule: a project file names only paths inside its own folder, and never adds
//! `always` bundles. A cloned repo must not pull the user's private bundles into a session.
//!
//! With no valid file the scope is not configured and callers keep their built-in rule.
//! The decision is in .okf/decisions/2026-12-01-search-scope-config.md.

use crate::bundle;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "okf.config.toml";
/// `children` is an integer from 0 to this: the depth the built-in down-scan uses.
pub const MAX_CHILDREN: i64 = 4;
/// A config file larger than this is refused.
const MAX_CONFIG_BYTES: u64 = 1 << 20;
/// How much of an index.md is read to look for okf_version.
const INDEX_HEAD_BYTES: u64 = 8192;
/// The built-in down-scan depth when no config is in effect.
pub const LEGACY_SCAN_DEPTH: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The nearest .okf/ from the cwd up to the git root.
    Own,
    /// A .okf/ below the anchor folder, within `children` levels.
    Child,
    /// Named by the project file's `also`.
    Also,
    /// Named by the user file's `always`.
    Always,
    /// No config: found by the built-in 4-level scan below the cwd.
    Scan,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Own => "own",
            Reason::Child => "child",
            Reason::Also => "also",
            Reason::Always => "always",
            Reason::Scan => "scan",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Member {
    /// Canonical bundle root.
    pub root: PathBuf,
    pub reason: Reason,
}

/// A config file that exists: read, or broken (then it counts as absent).
#[derive(Debug, Clone)]
pub struct FileReport {
    pub kind: &'static str,
    pub path: PathBuf,
    pub error: Option<String>,
}

/// One `always` or `also` entry that was ignored.
#[derive(Debug, Clone)]
pub struct Rejected {
    pub file: PathBuf,
    pub key: &'static str,
    pub entry: String,
    pub why: String,
}

#[derive(Debug, Clone)]
pub struct Scope {
    /// Canonical working directory.
    pub cwd: PathBuf,
    /// Where the user file is looked for.
    pub user_path: Option<PathBuf>,
    pub files: Vec<FileReport>,
    /// A valid user file exists, or a valid project file governs the cwd.
    pub configured: bool,
    /// The cwd's own bundle, exactly as `bundle::discover` returns it.
    pub own: Option<PathBuf>,
    /// Child bundles are searched below this folder.
    pub anchor: PathBuf,
    pub children: usize,
    /// "project", "user" or "default".
    pub children_from: &'static str,
    /// The project file said `always = false`.
    pub always_off: bool,
    /// The nearest project file is broken: the set is the own bundle only.
    pub narrowed: bool,
    /// False only when the user file says `symlink_guard = false`.
    pub symlink_guard: bool,
    /// The search set, own bundle first. Not filled by the built-in rule (see `legacy_members`).
    pub members: Vec<Member>,
    pub rejected: Vec<Rejected>,
}

impl Scope {
    /// One line per broken file and per rejected entry, each naming its file.
    pub fn errors(&self) -> Vec<String> {
        let mut out = Vec::new();
        for f in &self.files {
            if let Some(e) = &f.error {
                out.push(format!("{}: {e}", f.path.display()));
            }
        }
        for r in &self.rejected {
            out.push(format!("{}: {} entry {:?}: {}", r.file.display(), r.key, r.entry, r.why));
        }
        out
    }

    /// One line for stderr: the first error, and how many more `okf config` lists.
    pub fn error_summary(&self) -> Option<String> {
        let errors = self.errors();
        let first = errors.first()?;
        Some(match errors.len() - 1 {
            0 => first.clone(),
            n => format!("{first} (+{n} more: run okf config)"),
        })
    }

    /// Print `error_summary` on stderr. A closed stderr must not stop a hook or a search.
    pub fn warn(&self) {
        use std::io::Write;
        if let Some(s) = self.error_summary() {
            let _ = writeln!(std::io::stderr(), "okf: {s}");
        }
    }

    /// The configured set holds a bundle other than the cwd's own.
    pub fn has_extra(&self) -> bool {
        self.configured && self.members.iter().any(|m| m.reason != Reason::Own)
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        self.members.iter().map(|m| m.root.clone()).collect()
    }

    /// The canonical root of the own bundle, when it is in the set.
    pub fn own_root(&self) -> Option<&Path> {
        self.members.iter().find(|m| m.reason == Reason::Own).map(|m| m.root.as_path())
    }

    /// True when a valid project `okf.config.toml` governs this folder.
    pub fn has_valid_project_file(&self) -> bool {
        self.files.iter().any(|f| f.kind == "project" && f.error.is_none())
    }

    /// What the built-in rule searches when no config is in effect, for `okf config`.
    pub fn legacy_members(&self) -> Vec<Member> {
        match &self.own {
            Some(o) => vec![Member { root: canon(o), reason: Reason::Own }],
            None => bundle::discover_below(&self.cwd, LEGACY_SCAN_DEPTH)
                .into_iter()
                .map(|root| Member { root, reason: Reason::Scan })
                .collect(),
        }
    }
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn home_dir() -> Option<PathBuf> {
    let h = std::env::var_os("HOME")?;
    if h.is_empty() {
        return None;
    }
    Some(canon(Path::new(&h)))
}

fn user_file_path() -> Option<PathBuf> {
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
        let p = PathBuf::from(x);
        if p.is_absolute() {
            return Some(p.join(FILE_NAME));
        }
    }
    let h = std::env::var_os("HOME")?;
    if h.is_empty() {
        return None;
    }
    Some(PathBuf::from(h).join(".config").join(FILE_NAME))
}

/// The search scope at `cwd`, from the environment's `HOME` and `XDG_CONFIG_HOME`.
/// `okf find` and `okf hook prompt` both call this, so they search the same set.
pub fn resolve(cwd: &Path) -> Scope {
    resolve_with(cwd, home_dir().as_deref(), user_file_path().as_deref())
}

#[derive(Default)]
struct UserFile {
    always: Vec<String>,
    children: Option<usize>,
    symlink_guard: Option<bool>,
}

#[derive(Default)]
struct ProjectFile {
    children: Option<usize>,
    also: Vec<String>,
    always_off: bool,
}

fn parse_table(path: &Path) -> Result<toml::Table, String> {
    // Only a regular file of a sane size: a FIFO or a device would block or never end.
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read: {e}"))?;
    if !meta.is_file() {
        return Err("not a regular file".to_string());
    }
    if meta.len() > MAX_CONFIG_BYTES {
        return Err("larger than 1 MB".to_string());
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read: {e}"))?;
    text.parse::<toml::Table>().map_err(|e| {
        let line = e.span().map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1);
        match line {
            Some(n) => format!("invalid TOML at line {n}: {}", e.message()),
            None => format!("invalid TOML: {}", e.message()),
        }
    })
}

fn only_keys(t: &toml::Table, allowed: &[&str]) -> Result<(), String> {
    for k in t.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(format!("unknown key {k:?} (allowed: {})", allowed.join(", ")));
        }
    }
    Ok(())
}

fn children_of(t: &toml::Table) -> Result<Option<usize>, String> {
    match t.get("children") {
        None => Ok(None),
        Some(toml::Value::Integer(n)) if (0..=MAX_CHILDREN).contains(n) => Ok(Some(*n as usize)),
        Some(toml::Value::Integer(n)) => Err(format!("children must be an integer from 0 to {MAX_CHILDREN}, got {n}")),
        Some(v) => Err(format!("children must be an integer from 0 to {MAX_CHILDREN}, got a {}", v.type_str())),
    }
}

fn strings_of(t: &toml::Table, key: &str) -> Result<Vec<String>, String> {
    let bad = || format!("{key} must be an array of strings");
    match t.get(key) {
        None => Ok(Vec::new()),
        Some(toml::Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().map(str::to_string).ok_or_else(bad))
            .collect(),
        Some(_) => Err(bad()),
    }
}

fn parse_user(path: &Path) -> Result<UserFile, String> {
    let t = parse_table(path)?;
    only_keys(&t, &["always", "children", "symlink_guard"])?;
    let symlink_guard = match t.get("symlink_guard") {
        None => None,
        Some(toml::Value::Boolean(b)) => Some(*b),
        Some(v) => return Err(format!("symlink_guard must be true or false, got a {}", v.type_str())),
    };
    Ok(UserFile { always: strings_of(&t, "always")?, children: children_of(&t)?, symlink_guard })
}

fn parse_project(path: &Path) -> Result<ProjectFile, String> {
    let t = parse_table(path)?;
    if t.contains_key("symlink_guard") {
        return Err("symlink_guard can only be set in the user file: a project cannot change what its own symlinks may reach".to_string());
    }
    only_keys(&t, &["children", "also", "always"])?;
    let always_off = match t.get("always") {
        None => false,
        Some(toml::Value::Boolean(b)) => !*b,
        Some(_) => {
            return Err(
                "always may only be false in a project file: it cannot add bundles from outside its folder".to_string(),
            );
        }
    };
    Ok(ProjectFile { children: children_of(&t)?, also: strings_of(&t, "also")?, always_off })
}

/// True when `dir/index.md` has `okf_version` frontmatter: the folder is a bundle root itself.
/// Reads only a regular file (after symlinks), and only its head, and looks for an
/// `okf_version:` key line in the frontmatter block.
pub fn is_bare_bundle_root(dir: &Path) -> bool {
    use std::io::Read;
    let index = dir.join("index.md");
    if !std::fs::metadata(&index).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let Ok(f) = std::fs::File::open(&index) else {
        return false;
    };
    let mut head = Vec::new();
    if f.take(INDEX_HEAD_BYTES).read_to_end(&mut head).is_err() {
        return false;
    }
    // A plain scan, no YAML parse: the head is untrusted and only one key matters.
    let text = String::from_utf8_lossy(&head);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return false;
    }
    for line in lines {
        let line = line.trim_end();
        if line == "---" || line == "..." {
            return false;
        }
        if ["okf_version:", "\"okf_version\":", "'okf_version':"].iter().any(|k| line.starts_with(k)) {
            return true;
        }
    }
    false
}

const OUTSIDE: &str = "resolves outside the project folder";

/// The canonical bundle root a config entry names: a `.okf` folder, a project folder
/// that holds `.okf`, or a folder that is a bundle root itself. With `inside` (the
/// canonical folder of a project file) the leak rule applies: the path is checked to be
/// inside that folder before anything in it is read, and the root it leads to again.
fn bundle_root_of(p: &Path, inside: Option<&Path>) -> Result<PathBuf, String> {
    let named_okf = p.file_name().is_some_and(|n| n == ".okf");
    let p = p.canonicalize().map_err(|_| "not found".to_string())?;
    let contained = |q: &Path| inside.is_none_or(|d| q.starts_with(d));
    if !contained(&p) {
        return Err(OUTSIDE.to_string());
    }
    if !p.is_dir() {
        return Err("not a folder".to_string());
    }
    if named_okf || p.file_name().is_some_and(|n| n == ".okf") {
        return Ok(p);
    }
    let okf = p.join(".okf");
    if okf.is_dir() {
        let root = okf.canonicalize().map_err(|e| format!("cannot resolve: {e}"))?;
        return if contained(&root) { Ok(root) } else { Err(OUTSIDE.to_string()) };
    }
    if is_bare_bundle_root(&p) {
        return Ok(p);
    }
    Err("not a bundle: no .okf/ folder in it and no index.md with okf_version".to_string())
}

fn user_entry(entry: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let p = if entry == "~" || entry.starts_with("~/") {
        let home = home.ok_or_else(|| "HOME is not set, so ~ cannot expand".to_string())?;
        home.join(entry.trim_start_matches('~').trim_start_matches('/'))
    } else if Path::new(entry).is_absolute() {
        PathBuf::from(entry)
    } else {
        return Err("must be an absolute path or start with ~/".to_string());
    };
    bundle_root_of(&p, None)
}

/// The leak rule. `dir` is the canonical folder of the project file.
fn project_entry(entry: &str, dir: &Path) -> Result<PathBuf, String> {
    if entry.starts_with('~') {
        return Err("a project file cannot use ~ paths: name a folder inside the project".to_string());
    }
    if Path::new(entry).is_absolute() {
        return Err("a project file cannot use absolute paths: name a folder inside the project".to_string());
    }
    bundle_root_of(&dir.join(entry), Some(dir))
}

/// `resolve` with the home folder and the user file path given, for tests.
pub fn resolve_with(cwd: &Path, home: Option<&Path>, user_path: Option<&Path>) -> Scope {
    let cwd = canon(cwd);
    let home = home.map(canon);
    let own = bundle::discover(&cwd).ok();
    let mut files: Vec<FileReport> = Vec::new();
    let mut rejected: Vec<Rejected> = Vec::new();

    let mut user: Option<(PathBuf, UserFile)> = None;
    if let Some(p) = user_path {
        if std::fs::symlink_metadata(p).is_ok() {
            match parse_user(p) {
                Ok(u) => {
                    files.push(FileReport { kind: "user", path: p.to_path_buf(), error: None });
                    user = Some((p.to_path_buf(), u));
                }
                Err(e) => files.push(FileReport { kind: "user", path: p.to_path_buf(), error: Some(e) }),
            }
        }
    }

    let symlink_guard = user.as_ref().and_then(|(_, u)| u.symlink_guard).unwrap_or(true);

    // The nearest project file from the cwd up to $HOME. Project files count only under
    // $HOME: with no HOME, or a cwd outside it, none is read. The user file is never a
    // project file. A broken nearest file stops the walk and narrows the set to the own
    // bundle: a file that cannot be read must not widen what is searched.
    let mut project: Option<(PathBuf, ProjectFile)> = None;
    let mut project_broken = false;
    let user_canon = user_path.and_then(|p| p.canonicalize().ok());
    if let Some(h) = home.as_deref().filter(|h| cwd.starts_with(h)) {
        for d in cwd.ancestors() {
            let f = d.join(FILE_NAME);
            let is_user_file = user_canon.is_some() && f.canonicalize().ok() == user_canon;
            if !is_user_file && std::fs::symlink_metadata(&f).is_ok() {
                match parse_project(&f) {
                    Ok(p) => {
                        files.push(FileReport { kind: "project", path: f, error: None });
                        project = Some((d.to_path_buf(), p));
                    }
                    Err(e) => {
                        files.push(FileReport { kind: "project", path: f, error: Some(e) });
                        project_broken = true;
                    }
                }
                break;
            }
            if d == h {
                break;
            }
        }
    }

    let configured = user.is_some() || project.is_some() || project_broken;
    let (children, children_from) = match (&project, &user) {
        _ if project_broken => (0, "default"),
        (Some((_, p)), _) if p.children.is_some() => (p.children.unwrap_or(0), "project"),
        (_, Some((_, u))) if u.children.is_some() => (u.children.unwrap_or(0), "user"),
        _ => (0, "default"),
    };
    let always_off = project_broken || project.as_ref().is_some_and(|(_, p)| p.always_off);
    // Child bundles are counted below the own bundle's project folder, or the cwd when it
    // has no bundle. When a project file gives the depth, they also stay inside that file's
    // folder: if the own bundle sits above it, the scan starts at the project file's folder.
    let mut anchor = own.as_deref().and_then(Path::parent).map(canon).unwrap_or_else(|| cwd.clone());
    let child_bound: Option<PathBuf> = match &project {
        Some((dir, _)) if children_from == "project" => Some(dir.clone()),
        _ => None,
    };
    if let Some(dir) = child_bound.as_deref().filter(|dir| !anchor.starts_with(dir)) {
        anchor = dir.to_path_buf();
    }

    let mut members: Vec<Member> = Vec::new();
    if project_broken {
        if let Some(o) = &own {
            members.push(Member { root: canon(o), reason: Reason::Own });
        }
    } else if configured {
        let add = |root: PathBuf, reason: Reason, members: &mut Vec<Member>| {
            if !members.iter().any(|m| m.root == root) {
                members.push(Member { root, reason });
            }
        };
        if let Some(o) = &own {
            add(canon(o), Reason::Own, &mut members);
        }
        // discover_below returns canonical paths. A .okf that is a symlink out of the
        // anchor folder is dropped: the leak rule holds for child bundles too.
        for b in bundle::discover_below(&anchor, children) {
            if b.starts_with(&anchor) && child_bound.as_deref().is_none_or(|d| b.starts_with(d)) {
                add(b, Reason::Child, &mut members);
            } else if !members.iter().any(|m| m.root == b) {
                // Reported against the file that set the depth.
                let file = match (&project, &user) {
                    (Some((dir, _)), _) if children_from == "project" => dir.join(FILE_NAME),
                    (_, Some((f, _))) => f.clone(),
                    _ => anchor.clone(),
                };
                rejected.push(Rejected {
                    file,
                    key: "children",
                    entry: b.to_string_lossy().into_owned(),
                    why: "a child .okf that is a symlink out of this folder".to_string(),
                });
            }
        }
        if let Some((dir, p)) = &project {
            let file = dir.join(FILE_NAME);
            for e in &p.also {
                match project_entry(e, dir) {
                    Ok(root) => add(root, Reason::Also, &mut members),
                    Err(why) => rejected.push(Rejected { file: file.clone(), key: "also", entry: e.clone(), why }),
                }
            }
        }
        if let (Some((file, u)), false) = (&user, always_off) {
            for e in &u.always {
                match user_entry(e, home.as_deref()) {
                    Ok(root) => add(root, Reason::Always, &mut members),
                    Err(why) => rejected.push(Rejected { file: file.clone(), key: "always", entry: e.clone(), why }),
                }
            }
        }
    }

    Scope {
        cwd,
        user_path: user_path.map(Path::to_path_buf),
        files,
        configured,
        own,
        anchor,
        children,
        children_from,
        always_off,
        narrowed: project_broken,
        symlink_guard,
        members,
        rejected,
    }
}

/// The user file's `symlink_guard` (default true): when true, a symlink inside a bundle that
/// leads out of the bundle is not read. Only the user file sets it; a missing or broken user
/// file keeps the guard on.
pub fn symlink_guard() -> bool {
    let Some(p) = user_file_path() else { return true };
    if std::fs::symlink_metadata(&p).is_err() {
        return true;
    }
    parse_user(&p).ok().and_then(|u| u.symlink_guard).unwrap_or(true)
}

/// A short name for a bundle in merged results: the project folder of a `.okf`,
/// or the folder's own name when it is a bundle root itself.
pub fn label(root: &Path) -> String {
    let named = if root.file_name().is_some_and(|n| n == ".okf") { root.parent() } else { Some(root) };
    named.and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("bundle").to_string()
}

/// An absolute or `~/` path that runs through a bundle root with no `.okf` in it
/// (a folder whose index.md has okf_version), split into (bundle root, path inside it).
/// The deepest such folder wins. Relative paths are left to the default bundle.
pub fn split_bare_bundle_path(p: &str) -> Option<(PathBuf, String)> {
    let full = match p.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME")?).join(rest),
        None if Path::new(p).is_absolute() => PathBuf::from(p),
        None => return None,
    };
    for dir in full.ancestors().skip(1) {
        if dir.parent().is_none() {
            break;
        }
        if is_bare_bundle_root(dir) {
            let rel = full.strip_prefix(dir).ok()?.to_string_lossy().replace('\\', "/");
            return (!rel.is_empty()).then(|| (dir.to_path_buf(), rel));
        }
    }
    None
}

/// `okf config`: what was read, the search set at the cwd with the reason for each
/// bundle, and every error. Returns the number of errors.
pub fn report(scope: &Scope, json: bool, out: &mut Vec<u8>) -> std::io::Result<usize> {
    use std::io::Write;
    let errors = scope.errors();
    let members = if scope.configured { scope.members.clone() } else { scope.legacy_members() };
    if json {
        let files: Vec<_> = scope
            .files
            .iter()
            .map(|f| {
                serde_json::json!({"kind": f.kind, "path": f.path.to_string_lossy(),
                    "status": if f.error.is_some() { "error" } else { "read" }, "error": f.error})
            })
            .collect();
        let mut errs: Vec<serde_json::Value> = scope
            .files
            .iter()
            .filter_map(|f| f.error.as_ref().map(|e| serde_json::json!({"file": f.path.to_string_lossy(), "error": e})))
            .collect();
        errs.extend(scope.rejected.iter().map(|r| {
            serde_json::json!({"file": r.file.to_string_lossy(), "key": r.key, "entry": r.entry, "error": r.why})
        }));
        let v = serde_json::json!({
            "cwd": scope.cwd.to_string_lossy(),
            "configured": scope.configured,
            "user_file": scope.user_path.as_ref().map(|p| p.to_string_lossy()),
            "files": files,
            "children": scope.children,
            "children_from": scope.children_from,
            "anchor": scope.anchor.to_string_lossy(),
            "always": !scope.always_off,
            "narrowed": scope.narrowed,
            "symlink_guard": scope.symlink_guard,
            "bundles": members.iter().map(|m| serde_json::json!({"path": m.root.to_string_lossy(), "reason": m.reason.as_str()})).collect::<Vec<_>>(),
            "errors": errs,
        });
        writeln!(out, "{v}")?;
        return Ok(errors.len());
    }
    writeln!(out, "Config files:")?;
    let user_read = scope.files.iter().any(|f| f.kind == "user");
    if !user_read {
        match &scope.user_path {
            Some(p) => writeln!(out, "  user     {}  (not there)", p.display())?,
            None => writeln!(out, "  user     (HOME is not set)")?,
        }
    }
    for f in &scope.files {
        let status = match (&f.error, f.kind) {
            (None, _) => "read",
            (Some(_), "project") => "ERROR: only the own bundle is searched here",
            (Some(_), _) => "ERROR, ignored",
        };
        writeln!(out, "  {:<8} {}  ({status})", f.kind, f.path.display())?;
    }
    if !scope.files.iter().any(|f| f.kind == "project") {
        writeln!(out, "  project  (no {FILE_NAME} from {} up to the home folder)", scope.cwd.display())?;
    }
    if scope.narrowed {
        writeln!(out, "Search scope at {} (the nearest project file is broken, so the own bundle only):", scope.cwd.display())?;
    } else if scope.configured {
        let off = if scope.always_off { "; always = false" } else { "" };
        writeln!(
            out,
            "Search scope at {} (children = {} from {}, counted below {}{off}):",
            scope.cwd.display(),
            scope.children,
            match scope.children_from {
                "project" => "the project file",
                "user" => "the user file",
                _ => "the default",
            },
            scope.anchor.display()
        )?;
    } else {
        writeln!(
            out,
            "No config in effect at {}. Built-in rule: the nearest .okf/ from the cwd up to the git root, else every .okf/ up to {LEGACY_SCAN_DEPTH} levels below the cwd:",
            scope.cwd.display()
        )?;
    }
    if members.is_empty() {
        writeln!(out, "  (no bundle)")?;
    }
    for m in &members {
        writeln!(out, "  {:<8} {}", m.reason.as_str(), m.root.display())?;
    }
    if !scope.symlink_guard {
        writeln!(out, "Symlink guard: OFF (symlink_guard = false in the user file). A symlink inside a bundle may read files outside it.")?;
    }
    if !errors.is_empty() {
        writeln!(out, "Errors:")?;
        for e in &errors {
            writeln!(out, "  {e}")?;
        }
    }
    Ok(errors.len())
}

#[cfg(feature = "cli")]
#[derive(clap::Subcommand)]
pub enum ConfigCmd {
    /// Preview or write okf.config.toml for a monorepo, workspace, or user config.
    Init {
        /// Project or workspace folder (default: current directory).
        #[arg(value_name = "DIR")]
        dir: Option<PathBuf>,
        /// Write okf.config.toml. Without it, okf prints what it would write and changes nothing.
        #[arg(long)]
        yes: bool,
        /// Overwrite an existing okf.config.toml (requires --yes).
        #[arg(long)]
        force: bool,
        /// Target the user config file (~/.config/okf.config.toml or $XDG_CONFIG_HOME/okf.config.toml).
        #[arg(long, conflicts_with_all = ["dir", "also", "no_always"])]
        user: bool,
        /// Child bundle search depth (0 to 4). Default: detected from child bundles or monorepo layout.
        #[arg(long)]
        children: Option<usize>,
        /// Extra relative bundle paths inside the project folder (repeat, or comma-separated).
        #[arg(long, value_delimiter = ',')]
        also: Vec<String>,
        /// Set `always = false` in the project file so the user's global `always` list is skipped here.
        #[arg(long)]
        no_always: bool,
        /// Global `always` bundle paths (repeat, or comma-separated; requires --user).
        #[arg(long, value_delimiter = ',', requires = "user")]
        always: Vec<String>,
    },
}

/// Child `.okf/` bundles inside `project_dir` (up to `MAX_CHILDREN` levels below it),
/// excluding `own_bundle` and any symlink that resolves outside `project_dir`.
/// Returns sorted `(canonical_bundle_root, depth)` pairs.
#[cfg(feature = "cli")]
pub fn unscoped_child_bundles(project_dir: &Path, own_bundle: &Path) -> Vec<(PathBuf, usize)> {
    let canon_proj = canon(project_dir);
    let canon_own = canon(own_bundle);
    let mut out = Vec::new();
    for b in bundle::discover_below(&canon_proj, MAX_CHILDREN as usize) {
        if b == canon_own || !b.starts_with(&canon_proj) {
            continue;
        }
        let bundle_parent = b.parent().unwrap_or(&b);
        let depth = bundle_parent
            .strip_prefix(&canon_proj)
            .map(|rel| rel.components().count())
            .unwrap_or(1)
            .clamp(1, MAX_CHILDREN as usize);
        out.push((b, depth));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[cfg(feature = "cli")]
fn read_head(path: &Path, max_bytes: u64) -> Option<String> {
    use std::io::Read;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let f = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    f.take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(feature = "cli")]
fn detect_monorepo_marker(dir: &Path) -> Option<&'static str> {
    for file in ["pnpm-workspace.yaml", "turbo.json", "nx.json", "lerna.json", "go.work", "rush.json"] {
        if dir.join(file).is_file() {
            return Some(file);
        }
    }
    if let Some(cargo) = read_head(&dir.join("Cargo.toml"), 65_536) {
        if cargo.lines().any(|l| {
            let t = l.trim();
            t == "[workspace]" || t.starts_with("[workspace.")
        }) {
            return Some("Cargo.toml [workspace]");
        }
    }
    if let Some(pkg) = read_head(&dir.join("package.json"), 65_536) {
        if pkg.contains("\"workspaces\"") {
            return Some("package.json workspaces");
        }
    }
    for sub in ["packages", "apps", "services", "crates", "modules"] {
        if dir.join(sub).is_dir() {
            return Some(sub);
        }
    }
    None
}

#[cfg(feature = "cli")]
fn toml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\x7f' => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(feature = "cli")]
fn toml_string_array(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|s| toml_quote(s)).collect();
    format!("[{}]", quoted.join(", "))
}

#[cfg(feature = "cli")]
fn dedup_preserve(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
    out
}

/// Preview or write `okf.config.toml` (`okf config init`).
#[cfg(feature = "cli")]
pub fn init(cmd: &ConfigCmd, cwd: &Path, out: &mut Vec<u8>) -> anyhow::Result<()> {
    use std::io::Write;
    let ConfigCmd::Init { dir, yes, force, user, children, also, no_always, always } = cmd;
    if let Some(n) = children {
        if *n > MAX_CHILDREN as usize {
            anyhow::bail!("children must be an integer from 0 to {MAX_CHILDREN}, got {n}");
        }
    }

    let (target, toml, summary_lines, outside_home, verify_dir) = if *user {
        let target = user_file_path()
            .ok_or_else(|| anyhow::anyhow!("HOME is not set, so the user config path cannot be resolved"))?;
        let home = home_dir();
        let always = dedup_preserve(always);
        for e in &always {
            if let Err(why) = user_entry(e, home.as_deref()) {
                anyhow::bail!("invalid --always entry {e:?}: {why}");
            }
        }
        let depth = children.unwrap_or(0);
        let mut toml = String::from(
            "# User search scope for okf (`okf find` and `okf hook prompt`).\n# Check with: okf config\n",
        );
        if always.is_empty() {
            toml.push_str("# always = [\"~/notes/knowledge\", \"~/infra/.okf\"]\n");
        } else {
            toml.push_str(&format!("always = {}\n", toml_string_array(&always)));
        }
        toml.push_str(&format!("children = {depth}\n"));
        let mut summary = vec![format!("  target   user config ({})", target.display())];
        summary.push(format!("  children {depth}"));
        if !always.is_empty() {
            summary.push(format!("  always   {}", always.join(", ")));
        }
        (target, toml, summary, false, cwd.to_path_buf())
    } else {
        let raw_dir = match dir {
            Some(d) if d.is_absolute() => d.clone(),
            Some(d) => cwd.join(d),
            None => cwd.to_path_buf(),
        };
        if !raw_dir.is_dir() {
            anyhow::bail!("{} is not a folder", raw_dir.display());
        }
        let target_dir = canon(&raw_dir);
        let target = target_dir.join(FILE_NAME);
        if let Some(up) = user_file_path() {
            let same_existing = up.canonicalize().ok().is_some_and(|c| c == target);
            let same_parent = up.parent().map(canon) == Some(target_dir.clone())
                && up.file_name() == Some(std::ffi::OsStr::new(FILE_NAME));
            if same_existing || same_parent {
                anyhow::bail!(
                    "{} is the user config path; pass --user to initialize the user config file",
                    target.display()
                );
            }
        }

        let outside_home = home_dir().is_none_or(|h| !target_dir.starts_with(&h));
        let has_root_okf = target_dir.join(".okf").is_dir();
        let children_found = unscoped_child_bundles(&target_dir, &target_dir.join(".okf"));
        let (depth, depth_reason) = if let Some(n) = children {
            (*n, "from --children".to_string())
        } else if let Some(max_d) = children_found.iter().map(|(_, d)| *d).max() {
            (max_d, format!("from {} child .okf/ bundle{}", children_found.len(), if children_found.len() == 1 { "" } else { "s" }))
        } else if let Some(marker) = detect_monorepo_marker(&target_dir) {
            (2usize, format!("from monorepo marker ({marker})"))
        } else {
            (1usize, "default for a workspace folder".to_string())
        };

        let mut also_list = dedup_preserve(also);
        if has_root_okf && depth > 0 && !also_list.iter().any(|e| e == ".okf") {
            also_list.insert(0, ".okf".to_string());
        }
        for e in &also_list {
            if let Err(why) = project_entry(e, &target_dir) {
                anyhow::bail!("invalid --also entry {e:?}: {why}");
            }
        }

        let mut toml = String::from(
            "# okf search scope for this folder (`okf find` and `okf hook prompt`).\n# Check with: okf config\n",
        );
        toml.push_str(&format!("children = {depth}\n"));
        if !also_list.is_empty() {
            toml.push_str(&format!("also = {}\n", toml_string_array(&also_list)));
        }
        if *no_always {
            toml.push_str("always = false\n");
        }

        let mut summary = vec![
            format!("  root .okf/ {}", if has_root_okf { "present" } else { "none" }),
            format!("  children   {depth} ({depth_reason})"),
        ];
        for (b, d) in &children_found {
            let rel = b.strip_prefix(&target_dir).unwrap_or(b);
            summary.push(format!("    - {} (depth {d})", rel.display()));
        }
        if !also_list.is_empty() {
            summary.push(format!("  also       {}", also_list.join(", ")));
        }
        if *no_always {
            summary.push("  always     false".to_string());
        }
        (target, toml, summary, outside_home, target_dir)
    };

    let exists = std::fs::symlink_metadata(&target).is_ok();
    if !yes {
        if exists {
            writeln!(out, "{} already exists (pass --yes --force to overwrite):", target.display())?;
        } else {
            writeln!(out, "Would write {}:", target.display())?;
        }
        if outside_home {
            writeln!(
                out,
                "Warning: {} is outside $HOME, so okf will not read this project file automatically.",
                target.parent().unwrap_or(&target).display()
            )?;
        }
        for line in &summary_lines {
            writeln!(out, "{line}")?;
        }
        writeln!(out)?;
        write!(out, "{toml}")?;
        writeln!(out)?;
        if exists {
            writeln!(out, "Run again with --yes --force to overwrite this file.")?;
        } else {
            writeln!(out, "Run again with --yes to write this file.")?;
        }
        return Ok(());
    }

    if exists && !force {
        anyhow::bail!(
            "{} already exists; pass --force to overwrite (or edit it directly)",
            target.display()
        );
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&target, &toml)?;

    let scope = resolve(&verify_dir);
    let target_canon = canon(&target);
    if let Some(f) = scope.files.iter().find(|f| canon(&f.path) == target_canon && f.error.is_some()) {
        if let Some(err) = &f.error {
            anyhow::bail!("{}: {err}", target.display());
        }
    }
    if let Some(r) = scope.rejected.iter().find(|r| canon(&r.file) == target_canon) {
        anyhow::bail!("{}: {} entry {:?}: {}", target.display(), r.key, r.entry, r.why);
    }

    writeln!(out, "Wrote {}", target.display())?;
    if outside_home {
        writeln!(
            out,
            "Warning: {} is outside $HOME, so okf will not read this project file automatically.",
            target.parent().unwrap_or(&target).display()
        )?;
    }
    let count = if scope.configured { scope.members.len() } else { scope.legacy_members().len() };
    writeln!(
        out,
        "Verified with okf config ({count} bundle{} in scope). Run `okf config` to inspect.",
        if count == 1 { "" } else { "s" }
    )?;
    Ok(())
}
