//! `okf hook`: agent lifecycle hooks for Claude Code and agy (`session-start`, `stop`, `prompt`).
//! Reads hook JSON on stdin and writes hook output on stdout.

mod chatter;
mod pre_tool;
mod prompt;
mod session_start;
mod stop;
mod transcript;
pub(crate) use stop::CodeFilter;

/// When okf log --none last recorded that this repo needs no bundle update.
pub(crate) fn no_update_time(repo_root: &str) -> Option<i64> {
    load_no_update(repo_root).map(|n| n.at)
}

use anyhow::Result;
use clap::{Subcommand, ValueEnum};
use serde_json::{Deserializer, Map, Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

/// Output/input format for hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum HookFormat {
    Claude,
    Agy,
}

/// The hook to run.
#[derive(Subcommand)]
pub enum HookCmd {
    /// SessionStart: point the session at the project's OKF bundle and record a baseline.
    SessionStart {
        /// Run even when the project ships `.claude/hooks/okf-docs.sh`.
        #[arg(long)]
        no_step_aside: bool,
        /// Hook protocol format (claude or agy).
        #[arg(long, value_enum, default_value_t = HookFormat::Claude)]
        format: HookFormat,
    },
    /// Stop: block a stop once when the session changed a bundle's repo without updating the bundle.
    Stop {
        /// Run even when the project ships `.claude/hooks/okf-stop.sh`.
        #[arg(long)]
        no_step_aside: bool,
        /// Hook protocol format (claude or agy).
        #[arg(long, value_enum, default_value_t = HookFormat::Claude)]
        format: HookFormat,
    },
    /// UserPromptSubmit (Claude) / PreInvocation (agy): inject bundle answers or concept pointers.
    Prompt {
        /// Hook protocol format (claude or agy).
        #[arg(long, value_enum, default_value_t = HookFormat::Claude)]
        format: HookFormat,
    },
    /// PreToolUse (Claude / agy): terse reminder when bypassing okf.
    PreTool {
        /// Hook protocol format (claude or agy).
        #[arg(long, value_enum, default_value_t = HookFormat::Claude)]
        format: HookFormat,
    },
}

/// Read the hook input from stdin and write the hook output to stdout.
pub fn run(cmd: HookCmd) -> Result<()> {
    let mut raw = Vec::new();
    std::io::stdin().read_to_end(&mut raw)?;
    // Input that is not UTF-8 is not JSON for jq either: the bash hooks saw no input.
    let input = String::from_utf8(raw).unwrap_or_default();
    let out = match cmd {
        HookCmd::SessionStart { no_step_aside, format } => {
            session_start::run(&input, no_step_aside, format)?
        }
        HookCmd::Stop { no_step_aside, format } => stop::run(&input, no_step_aside, format)?,
        HookCmd::Prompt { format } => prompt::run(&input, format),
        HookCmd::PreTool { format } => pre_tool::run(&input, format),
    };
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(&out)?;
    stdout.flush()?;
    Ok(())
}

/// Wrap text in agy's `injectSteps` `systemMessage` envelope.
pub(crate) fn agy_inject_system_message(text: &str) -> Vec<u8> {
    let payload = json!({
        "injectSteps": [
            {
                "systemMessage": {
                    "systemMessage": text
                }
            }
        ]
    });
    let mut s = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
    s.push('\n');
    s.into_bytes()
}

/// Every JSON value in a text, in order, as jq's `inputs` reads them.
fn values(text: &str) -> impl Iterator<Item = serde_json::Result<Value>> + '_ {
    Deserializer::from_str(text).into_iter::<Value>()
}

/// The first JSON value of a text when it is an object; None for anything else.
pub(crate) fn first_object(text: &str) -> Option<Map<String, Value>> {
    match values(text).next()? {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

/// The text jq prints for `-r` after `// empty`: null and false print nothing.
pub(crate) fn jq_text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(true)) => "true".to_string(),
        Some(other) => other.to_string(),
    }
}

/// Return the first non-empty string field among the candidate keys (supports snake_case and camelCase).
pub(crate) fn field_any(fields: &Map<String, Value>, keys: &[&str]) -> String {
    for k in keys {
        let s = jq_text(fields.get(*k));
        if !s.is_empty() {
            return s;
        }
    }
    String::new()
}

/// Normalized hook stdin payload across harnesses (Claude Code snake_case, agy camelCase,
/// or adapted payloads via `ccp hook-adapt`). Add new harness field aliases here once.
#[derive(Default)]
pub(crate) struct HookInput {
    pub session_id: String,
    pub cwd: String,
    pub prompt: String,
    pub transcript_path: String,
    pub stop_hook_active: bool,
}

impl HookInput {
    pub(crate) fn parse(input: &str, format: HookFormat) -> Option<Self> {
        let fields = first_object(input)?;
        let mut cwd = field_any(&fields, &["cwd"]);
        if cwd.is_empty() {
            if let Some(first) = fields
                .get("workspacePaths")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
            {
                cwd = first.to_string();
            }
        }
        let prompt = match format {
            HookFormat::Claude => field_any(&fields, &["prompt", "lastUserInput"]),
            HookFormat::Agy => field_any(&fields, &["lastUserInput", "prompt"]),
        };
        Some(Self {
            session_id: field_any(&fields, &["session_id", "conversationId"]),
            cwd,
            prompt,
            transcript_path: field_any(&fields, &["transcript_path", "transcriptPath"]),
            stop_hook_active: field_any(&fields, &["stop_hook_active", "continuationActive"]) == "true",
        })
    }

    pub(crate) fn parse_or_default(input: &str, format: HookFormat) -> Self {
        Self::parse(input, format).unwrap_or_default()
    }
}

/// POSIX `dirname`. A relative path with no slash gives "." (the caller must stop there).
fn dirname(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.starts_with('/') { "/".into() } else { ".".into() };
    }
    match t.rfind('/') {
        None => ".".into(),
        Some(i) => {
            let head = t[..i].trim_end_matches('/');
            if head.is_empty() { "/".into() } else { head.into() }
        }
    }
}

/// `${p%/*}` in bash and awk's `sub(/\/[^\/]*$/, "", p)`: drop the last slash and what follows.
fn strip_last(p: &str) -> String {
    match p.rfind('/') {
        Some(i) => p[..i].to_string(),
        None => p.to_string(),
    }
}

/// Stdout of `git -C dir args`, or None when git fails.
fn git(dir: &str, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// True when `git -C dir args` exits 0.
fn git_ok(dir: &str, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// True when GIT_DIR or GIT_WORK_TREE is set and non-empty.
fn has_git_env() -> bool {
    std::env::var_os("GIT_DIR").is_some_and(|v| !v.is_empty())
        || std::env::var_os("GIT_WORK_TREE").is_some_and(|v| !v.is_empty())
}

/// `git rev-parse --show-toplevel`, with the trailing newlines `$(...)` drops.
fn git_toplevel_exec(dir: &str) -> Option<String> {
    let out = git(dir, &["rev-parse", "--show-toplevel"])?;
    let top = String::from_utf8_lossy(&out).trim_end_matches('\n').to_string();
    (!top.is_empty()).then_some(top)
}

/// Find the git worktree root for `dir` via a pure-Rust walk up for `.git`.
/// Falls back to `git` only when GIT_DIR or GIT_WORK_TREE is set.
/// Returns None when `dir` is not inside a work tree (including inside `.git/`).
pub(crate) fn find_git_root(dir: &str) -> Option<String> {
    if has_git_env() {
        return git_toplevel_exec(dir);
    }
    let phys = std::fs::canonicalize(dir).ok()?;
    if !phys.is_dir() {
        return None;
    }
    if phys.components().any(|c| c.as_os_str() == ".git") {
        return None;
    }
    let mut cur: &Path = &phys;
    loop {
        if cur.join(".git").exists() {
            return Some(cur.to_string_lossy().into_owned());
        }
        cur = cur.parent()?;
    }
}

/// True when `dir` is inside a git work tree, using the already-computed `git_root`
/// unless GIT_DIR or GIT_WORK_TREE is set.
fn is_inside_work_tree(dir: &str, git_root: Option<&str>) -> bool {
    if has_git_env() {
        git_ok(dir, &["rev-parse", "--is-inside-work-tree"])
    } else {
        git_root.is_some()
    }
}

/// The project folder: CLAUDE_PROJECT_DIR, else the git root of cwd.
/// True when that folder ships its own copy of the hook in a different folder from this binary:
/// the binary then steps aside (unless `no_step_aside` is set).
fn steps_aside(cwd: &str, git_root: Option<&str>, hook_file: &str, no_step_aside: bool) -> bool {
    if no_step_aside {
        return false;
    }
    let proj = match std::env::var("CLAUDE_PROJECT_DIR") {
        Ok(p) if !p.is_empty() => p,
        _ => match git_root {
            Some(r) => r.to_string(),
            None => find_git_root(if cwd.is_empty() { "." } else { cwd }).unwrap_or_default(),
        },
    };
    if proj.is_empty() {
        return false;
    }
    let hooks_dir = Path::new(&proj).join(".claude/hooks");
    let hook_path = hooks_dir.join(hook_file);
    if !hook_path.is_file() {
        return false;
    }
    // Keep bash's same-folder test: if the binary itself lives in the project's .claude/hooks/, do not step aside.
    if let (Ok(exe), Ok(hooks_canon)) = (std::env::current_exe(), std::fs::canonicalize(&hooks_dir)) {
        if let Some(exe_dir) = exe.parent().and_then(|d| std::fs::canonicalize(d).ok()) {
            if exe_dir == hooks_canon {
                return false;
            }
        }
    }
    // If the project's hook file is a shim that invokes `okf hook ...`, do not step aside.
    if let Ok(content) = std::fs::read_to_string(&hook_path) {
        if content.contains("hook session-start") || content.contains("hook stop") {
            return false;
        }
    }
    true
}

/// Hook state root: `$TMPDIR/okf-stop` (falling back to `/tmp/okf-stop`).
pub(crate) fn state_root() -> String {
    let tmp = std::env::var("TMPDIR")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/tmp".to_string());
    format!("{tmp}/okf-stop")
}

/// Sanitize a session/conversation ID so it cannot escape the state directory.
pub(crate) fn safe_session_id(session: &str) -> String {
    if session.contains('/') || session.contains('\\') || session.contains("..") || session == "." {
        format!("s-{}", &sha1_hex(session.as_bytes())[..16])
    } else {
        session.to_string()
    }
}

pub(crate) fn repo_hash(repo_root: &str) -> String {
    sha1_hex(repo_root.as_bytes())[..16].to_string()
}

/// Current epoch seconds.
pub(crate) fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Pure-Rust HEAD commit hash reader (handles normal repos and linked worktrees).
pub(crate) fn read_git_head_fast(repo_root: &str) -> String {
    let dot_git = Path::new(repo_root).join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else if dot_git.is_file() {
        let Ok(content) = std::fs::read_to_string(&dot_git) else {
            return String::new();
        };
        let Some(rest) = content.trim().strip_prefix("gitdir:") else {
            return String::new();
        };
        let p = PathBuf::from(rest.trim());
        if p.is_absolute() { p } else { Path::new(repo_root).join(p) }
    } else {
        return String::new();
    };

    let Ok(head) = std::fs::read_to_string(git_dir.join("HEAD")) else {
        return String::new();
    };
    let head = head.trim();
    if let Some(ref_path) = head.strip_prefix("ref:") {
        let ref_name = ref_path.trim();
        // Check loose ref in git_dir, then common dir (for worktrees).
        if let Ok(sha) = std::fs::read_to_string(git_dir.join(ref_name)) {
            return sha.trim().to_string();
        }
        let commondir = std::fs::read_to_string(git_dir.join("commondir"))
            .ok()
            .map(|c| {
                let p = PathBuf::from(c.trim());
                if p.is_absolute() { p } else { git_dir.join(p) }
            });
        if let Some(cd) = &commondir {
            if let Ok(sha) = std::fs::read_to_string(cd.join(ref_name)) {
                return sha.trim().to_string();
            }
            if let Some(sha) = lookup_packed_ref(&cd.join("packed-refs"), ref_name) {
                return sha;
            }
        }
        if let Some(sha) = lookup_packed_ref(&git_dir.join("packed-refs"), ref_name) {
            return sha;
        }
        String::new()
    } else {
        head.to_string()
    }
}

fn lookup_packed_ref(packed_path: &Path, ref_name: &str) -> Option<String> {
    let text = std::fs::read_to_string(packed_path).ok()?;
    for line in text.lines() {
        if line.starts_with('#') || line.starts_with('^') {
            continue;
        }
        let mut parts = line.split_whitespace();
        if let (Some(sha), Some(name)) = (parts.next(), parts.next()) {
            if name == ref_name {
                return Some(sha.to_string());
            }
        }
    }
    None
}

/// The mtime (epoch seconds, not following symlinks) of a path under base, if it exists.
pub(crate) fn file_mtime(base: &str, rel: &str) -> Option<i64> {
    if rel.is_empty() {
        return None;
    }
    let meta = std::fs::symlink_metadata(Path::new(base).join(rel)).ok()?;
    let secs = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(secs as i64)
}

/// Uncommitted paths and their mtimes (or folder mtime for deleted files) in `repo`.
pub(crate) fn dirty_files_snapshot(repo: &str) -> BTreeMap<String, i64> {
    let Some(status) = git(repo, &["status", "--porcelain", "-uall", "-z"]) else {
        return BTreeMap::new();
    };
    let status = String::from_utf8_lossy(&status).into_owned();
    let mut files: Vec<String> = Vec::new();
    let mut skip = false;
    for entry in status.split('\0').filter(|e| !e.is_empty()) {
        if skip {
            files.push(entry.to_string());
            skip = false;
            continue;
        }
        if entry.starts_with('R') || entry.starts_with('C') {
            skip = true;
        }
        if entry.chars().count() > 3 {
            files.push(entry.chars().skip(3).collect());
        }
    }
    let mut out = BTreeMap::new();
    for f in files {
        let t = file_mtime(repo, &f).or_else(|| {
            let parent = strip_last(&f);
            let dir = if parent == f { "." } else { &parent };
            file_mtime(repo, dir)
        });
        if let Some(m) = t {
            out.insert(f, m);
        }
    }
    out
}

#[derive(Debug, Clone)]
pub(crate) struct Baseline {
    pub started_at: i64,
    pub head: String,
    pub dirty: BTreeMap<String, i64>,
}

pub(crate) fn record_baseline(session_id: &str, repo_root: &str) {
    if session_id.is_empty() || repo_root.is_empty() {
        return;
    }
    let safe = safe_session_id(session_id);
    let dir = format!("{}/{safe}", state_root());
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = format!("{dir}/baseline-{}.json", repo_hash(repo_root));
    // Keep the first baseline for a session (don't overwrite if session-start fires again).
    if Path::new(&path).is_file() {
        return;
    }
    let head = read_git_head_fast(repo_root);
    let dirty = dirty_files_snapshot(repo_root);
    let payload = json!({
        "started_at": now_epoch(),
        "head": head,
        "dirty": dirty,
    });
    let _ = std::fs::write(&path, payload.to_string());
}

pub(crate) fn load_baseline(session_id: &str, repo_root: &str) -> Option<Baseline> {
    if session_id.is_empty() || repo_root.is_empty() {
        return None;
    }
    let safe = safe_session_id(session_id);
    let path = format!("{}/{safe}/baseline-{}.json", state_root(), repo_hash(repo_root));
    let text = std::fs::read_to_string(&path).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let started_at = v.get("started_at")?.as_i64()?;
    let head = v.get("head").and_then(Value::as_str).unwrap_or("").to_string();
    let mut dirty = BTreeMap::new();
    if let Some(obj) = v.get("dirty").and_then(Value::as_object) {
        for (k, val) in obj {
            if let Some(t) = val.as_i64() {
                dirty.insert(k.clone(), t);
            }
        }
    }
    Some(Baseline { started_at, head, dirty })
}

#[derive(Debug, Clone)]
pub(crate) struct NoUpdateRecord {
    pub at: i64,
    pub dirty: BTreeMap<String, i64>,
}

/// Record "no bundle update needed" for `repo_root` in the hook state dir (never in log.md).
pub fn record_no_update(repo_root: &str, reason: &str) -> Result<String> {
    let dir = state_root();
    std::fs::create_dir_all(&dir)?;
    let path = format!("{dir}/none-{}.json", repo_hash(repo_root));
    let head = read_git_head_fast(repo_root);
    let dirty = dirty_files_snapshot(repo_root);
    let payload = json!({
        "at": now_epoch(),
        "head": head,
        "reason": reason,
        "dirty": dirty,
    });
    std::fs::write(&path, payload.to_string())?;
    Ok(path)
}

pub(crate) fn load_no_update(repo_root: &str) -> Option<NoUpdateRecord> {
    let path = format!("{}/none-{}.json", state_root(), repo_hash(repo_root));
    let text = std::fs::read_to_string(&path).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let at = v.get("at")?.as_i64()?;
    let mut dirty = BTreeMap::new();
    if let Some(obj) = v.get("dirty").and_then(Value::as_object) {
        for (k, val) in obj {
            if let Some(t) = val.as_i64() {
                dirty.insert(k.clone(), t);
            }
        }
    }
    Some(NoUpdateRecord { at, dirty })
}

#[derive(Debug, Clone)]
pub(crate) struct UpkeepConfig {
    pub enforced: bool,
    pub ignore: Vec<String>,
    pub owner: String, // "lead" or "any"
}

impl Default for UpkeepConfig {
    fn default() -> Self {
        Self {
            enforced: true,
            ignore: Vec::new(),
            owner: "any".to_string(),
        }
    }
}

/// Parse `upkeep` config from `<bundle_root>/index.md` frontmatter.
/// Supports scalar (`enforced` / `off` / `false`) or mapping (`enforced`, `ignore`, `owner`).
pub(crate) fn parse_upkeep_config(bundle_root: &Path) -> UpkeepConfig {
    let mut cfg = UpkeepConfig::default();
    let Ok(text) = std::fs::read_to_string(bundle_root.join("index.md")) else {
        return cfg;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else {
        return cfg;
    };
    let Some(end) = rest.find("\n---") else {
        return cfg;
    };
    let fm = &rest[..end];
    let Ok(val) = crate::yaml11::safe_load(fm) else {
        return cfg;
    };
    let Some(upkeep) = val.get("x-okf-skills-upkeep").or_else(|| val.get("upkeep")) else {
        return cfg;
    };
    match upkeep {
        crate::yaml11::Yv::Bool(b) => {
            cfg.enforced = *b;
        }
        crate::yaml11::Yv::Str(s) => {
            let low = s.trim().to_ascii_lowercase();
            if matches!(low.as_str(), "false" | "off" | "none" | "disabled" | "no") {
                cfg.enforced = false;
            }
        }
        crate::yaml11::Yv::Map(_) => {
            if let Some(e) = upkeep.get("enforced") {
                match e {
                    crate::yaml11::Yv::Bool(b) => cfg.enforced = *b,
                    crate::yaml11::Yv::Str(s) => {
                        let low = s.trim().to_ascii_lowercase();
                        if matches!(low.as_str(), "false" | "off" | "none" | "disabled" | "no") {
                            cfg.enforced = false;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(ig) = upkeep.get("ignore") {
                if let crate::yaml11::Yv::Seq(items) = ig {
                    for it in items {
                        if let crate::yaml11::Yv::Str(s) = it {
                            let s = s.trim();
                            if !s.is_empty() {
                                cfg.ignore.push(s.to_string());
                            }
                        }
                    }
                } else if let crate::yaml11::Yv::Str(s) = ig {
                    let s = s.trim();
                    if !s.is_empty() {
                        cfg.ignore.push(s.to_string());
                    }
                }
            }
            if let Some(crate::yaml11::Yv::Str(owner)) = upkeep.get("owner") {
                let low = owner.trim().to_ascii_lowercase();
                if low == "lead" || low == "any" {
                    cfg.owner = low;
                }
            }
        }
        _ => {}
    }
    cfg
}

/// Detect whether the current terminal pane is a worker under an agent-ops lead
/// by reading termctl's `registry.json` (read-only), or checking the transcript's
/// first user message for a harness-ops task brief.
pub(crate) fn is_agent_ops_worker(transcript_text: Option<&str>) -> bool {
    if is_worker_in_termctl_registry() {
        return true;
    }
    if let Some(text) = transcript_text {
        if is_worker_transcript(text) {
            return true;
        }
    }
    false
}

fn is_worker_in_termctl_registry() -> bool {
    let candidates = all_current_pane_ids();
    if candidates.is_empty() {
        return false;
    }
    let state_dir = std::env::var("TERMCTL_STATE_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|s| !s.is_empty())
                .map(|h| PathBuf::from(h).join(".local/state/termctl"))
        });
    let Some(state_dir) = state_dir else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(state_dir.join("registry.json")) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return false;
    };

    let matches_any = |pane: &str, owner: &str| -> bool {
        if owner.is_empty() || pane.is_empty() {
            return false;
        }
        candidates.iter().any(|(full_id, native_id)| {
            (pane == full_id || pane == native_id) && owner != full_id && owner != native_id
        })
    };

    // v3 format: leases map
    if let Some(leases) = v.get("leases").and_then(Value::as_object) {
        for lease in leases.values() {
            let state = lease.get("state").and_then(Value::as_str).unwrap_or("");
            if !matches!(state, "active" | "running") {
                continue;
            }
            let pane = lease.get("pane").and_then(Value::as_str).unwrap_or("");
            let owner = lease.get("owner").and_then(Value::as_str).unwrap_or("");
            if matches_any(pane, owner) {
                return true;
            }
        }
    }
    // v2 fallback: tasks map
    if let Some(tasks) = v.get("tasks").and_then(Value::as_object) {
        for task in tasks.values() {
            let status = task.get("status").and_then(Value::as_str).unwrap_or("");
            if !matches!(status, "running" | "active") {
                continue;
            }
            let pane = task.get("pane").and_then(Value::as_str).unwrap_or("");
            let owner = task.get("owner").and_then(Value::as_str).unwrap_or("");
            if matches_any(pane, owner) {
                return true;
            }
        }
    }
    false
}

/// True when the transcript's first user message is a harness-ops worker brief
/// (e.g. `[task t... from ...] ... Role: leaf` or `harness-ops task done`).
fn is_worker_transcript(text: &str) -> bool {
    for value in values(text) {
        let Ok(Value::Object(entry)) = value else { continue };
        if entry.get("type").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let Some(msg) = entry.get("message").and_then(Value::as_object) else { continue };
        let content_str = match msg.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|it| it.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => continue,
        };
        let t = content_str.trim();
        if t.starts_with("[task ")
            && (t.contains("Role: leaf") || t.contains("harness-ops task done"))
        {
            return true;
        }
        return false;
    }
    false
}

/// Collect all candidate `(prefixed_id, native_id)` pairs from terminal env vars.
fn all_current_pane_ids() -> Vec<(String, String)> {
    let mut out = Vec::new();
    if std::env::var("TMUX").ok().is_some_and(|s| !s.is_empty()) {
        if let Ok(p) = std::env::var("TMUX_PANE") {
            if !p.is_empty() {
                out.push((format!("tmux:{p}"), p));
            }
        }
    }
    if let Ok(id) = std::env::var("HC_TERMINAL_ID") {
        if !id.is_empty() {
            out.push((format!("hc:{id}"), id));
        }
    }
    if let Ok(id) = std::env::var("REX_SESSION") {
        if !id.is_empty() {
            out.push((format!("rex:{id}"), id));
        }
    }
    if let Ok(s) = std::env::var("ITERM_SESSION_ID") {
        if !s.is_empty() {
            let native = match s.find(':') {
                Some(i) => s[i + 1..].to_string(),
                None => s,
            };
            if !native.is_empty() {
                out.push((format!("iterm2:{native}"), native));
            }
        }
    }
    out
}

/// SHA-1 of the bytes, in hex. The marker file names match the bash hook's `shasum`.
pub(crate) fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            *word = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        for (slot, v) in h.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(v);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirname_matches_posix() {
        assert_eq!(dirname("/a/b"), "/a");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(dirname("/"), "/");
        assert_eq!(dirname("/x/"), "/");
        assert_eq!(dirname("a"), ".");
        assert_eq!(dirname("a/b"), "a");
    }

    #[test]
    fn strip_last_drops_the_last_component() {
        assert_eq!(strip_last("/a/b"), "/a");
        assert_eq!(strip_last("/x"), "");
        assert_eq!(strip_last("file"), "file");
    }

    #[test]
    fn jq_text_treats_null_and_false_as_empty() {
        assert_eq!(jq_text(None), "");
        assert_eq!(jq_text(Some(&Value::Bool(false))), "");
        assert_eq!(jq_text(Some(&Value::Bool(true))), "true");
        assert_eq!(jq_text(Some(&Value::String("x".into()))), "x");
    }

    #[test]
    fn first_object_reads_only_objects() {
        assert!(first_object("{\"cwd\":\"/a\"}").is_some());
        assert!(first_object("[1]").is_none());
        assert!(first_object("{bad").is_none());
        assert!(first_object("").is_none());
    }

    #[test]
    fn sha1_matches_known_vectors() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }
}
