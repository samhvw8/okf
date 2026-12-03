//! `okf hook stop`: Stop hook for Claude Code and agy.
//! Blocks a stop once when this session changed a repo that has a bundle and the bundle
//! did not change after that work, or when a new concept is missing from its index.

use super::{
    HookFormat, field_any, file_mtime, first_object, git, is_agent_ops_worker, load_baseline,
    load_no_update, now_epoch, parse_upkeep_config, read_git_head_fast, repo_hash,
    safe_session_id, state_root, steps_aside, strip_last, values,
};
use anyhow::{Result, anyhow};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// One tool call of this session that names paths, with its start and end (epoch seconds).
struct Use {
    key: String,
    start: Option<i64>,
    bg: bool,
    x: String,
    /// Written by a Claude Code REPL script (`isVirtual`, id `repl_...`): stamped when the
    /// script settled, not when the call ran.
    from_script: bool,
}

/// Settle events of REPL scripts in the transcript, as (settled, started) epoch seconds:
/// `<event kind="repl-eval" at="..." eval="N" ms="..." status="settled">`, escaped or not.
fn repl_script_spans(text: &str) -> Vec<(i64, i64)> {
    static EVAL: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r#"kind=\\?"repl-eval\\?" at=\\?"([0-9T:.\-]+Z)\\?" eval=\\?"\d+\\?" ms=\\?"(\d+)"#).expect("static pattern")
    });
    EVAL.captures_iter(text)
        .filter_map(|c| {
            let at = parse_iso(&c[1])?;
            let ms: i64 = c[2].parse().ok()?;
            Some((at, at - ms / 1000))
        })
        .collect()
}

/// Where a call written by a REPL script really started: its script's start from the settle
/// event at the same moment, else the latest REPL call at or before it, else its own stamp.
fn script_start(stamp: i64, spans: &[(i64, i64)], repl_calls: &[i64]) -> i64 {
    spans
        .iter()
        .filter(|(settled, _)| (settled - stamp).abs() <= 2)
        .map(|(_, started)| *started)
        .min()
        .or_else(|| repl_calls.iter().copied().filter(|&s| s <= stamp).max())
        .unwrap_or(stamp)
        .min(stamp)
}

/// Paths a call can name: `~`, `$HOME` or `/` followed by path characters.
const PATH_PATTERN: &str = r"(?:~|\$HOME|/)[A-Za-z0-9._@+/-]+";

/// Files that never need a bundle update: docs of agent config, and lock files.
const EXCLUDE_PATTERNS: [&str; 4] = [
    r" (.*/)?(CLAUDE|SKILL|AGENTS|README|CHANGELOG)\.md$",
    r" (.*/)?rules/[^/]+\.md$",
    r" (.*/)?\.claude/",
    r" (.*/)?(uv\.lock|poetry\.lock|package-lock\.json|pnpm-lock\.yaml|yarn\.lock|bun\.lockb?|Cargo\.lock|go\.sum|Gemfile\.lock|composer\.lock|mise\.lock|flake\.lock)$",
];

/// Default ignore globs: fonts, logs, lockfiles, and binaries/media/archives.
const DEFAULT_IGNORE_GLOBS: &[&str] = &[
    "**/*.woff",
    "**/*.woff2",
    "**/*.ttf",
    "**/*.otf",
    "**/*.eot",
    "**/*.log",
    "**/*.lock",
    "**/*.png",
    "**/*.jpg",
    "**/*.jpeg",
    "**/*.gif",
    "**/*.webp",
    "**/*.ico",
    "**/*.bmp",
    "**/*.pdf",
    "**/*.mp3",
    "**/*.mp4",
    "**/*.wav",
    "**/*.mov",
    "**/*.webm",
    "**/*.zip",
    "**/*.tar",
    "**/*.gz",
    "**/*.tgz",
    "**/*.bz2",
    "**/*.xz",
    "**/*.7z",
    "**/*.wasm",
    "**/*.so",
    "**/*.dylib",
    "**/*.dll",
    "**/*.exe",
    "**/*.o",
    "**/*.a",
    "**/*.pyc",
    "**/*.class",
    "**/*.jar",
    "**/*.bin",
    "**/*.dmg",
    "**/*.sqlite",
    "**/*.db",
];

/// The stop check's idea of a file that is not code: agent files, lock files, media, and
/// the bundle's own upkeep.ignore globs. okf stale uses it, so both give the same answer.
pub(crate) struct CodeFilter {
    excludes: Vec<Regex>,
    custom: Vec<String>,
}

impl CodeFilter {
    pub(crate) fn new(custom: &[String]) -> Result<Self> {
        let excludes = EXCLUDE_PATTERNS.iter().map(|p| Regex::new(p)).collect::<Result<_, _>>().map_err(|e| anyhow!("bad exclude pattern: {e}"))?;
        Ok(Self { excludes, custom: custom.to_vec() })
    }

    pub(crate) fn skips(&self, path: &str) -> bool {
        self.excludes.iter().any(|re| re.is_match(&format!(" {path}"))) || matches_ignore(path, &self.custom)
    }
}

fn matches_ignore(path: &str, custom_globs: &[String]) -> bool {
    for g in DEFAULT_IGNORE_GLOBS {
        if crate::gate::glob_match(g, path) {
            return true;
        }
    }
    for g in custom_globs {
        if crate::gate::glob_match(g, path) {
            return true;
        }
        // Also match bare filename globs like "*.generated.rs" against nested paths.
        if !g.contains('/') {
            let nested = format!("**/{g}");
            if crate::gate::glob_match(&nested, path) {
                return true;
            }
        }
    }
    false
}

pub fn run(input: &str, no_step_aside: bool, format: HookFormat) -> Result<Vec<u8>> {
    let fields = first_object(input).unwrap_or_default();
    let active = field_any(&fields, &["stop_hook_active", "continuationActive"]) == "true";
    let session = field_any(&fields, &["session_id", "conversationId"]);
    let transcript = field_any(&fields, &["transcript_path", "transcriptPath"]);
    let mut cwd = field_any(&fields, &["cwd"]);
    if cwd.is_empty() && format == HookFormat::Agy {
        if let Some(arr) = fields.get("workspacePaths").and_then(|v| v.as_array()) {
            if let Some(first) = arr.first().and_then(|v| v.as_str()) {
                cwd = first.to_string();
            }
        }
    }
    if active || session.is_empty() {
        return Ok(allow_output(format));
    }
    if format == HookFormat::Claude && steps_aside(&cwd, None, "okf-stop.sh", no_step_aside) {
        return Ok(allow_output(format));
    }

    let safe_session = safe_session_id(&session);
    let state = format!("{}/{safe_session}", state_root());
    std::fs::create_dir_all(&state).map_err(|e| anyhow!("okf hook stop: cannot create {state}: {e}"))?;

    let now = now_epoch();
    let home = std::env::var("HOME").unwrap_or_default();

    // Session start and this session's calls: from Claude transcript if present (Claude format),
    // else cwd any time (baseline narrows it).
    let use_transcript = format == HookFormat::Claude && !transcript.is_empty() && Path::new(&transcript).is_file();
    let transcript_text = if use_transcript {
        Some(read_transcript(&transcript))
    } else {
        None
    };
    let (since, since_epoch, calls) = if let Some(ref text) = transcript_text {
        let (since, since_epoch) = first_timestamp(text);
        let calls = transcript_calls(text, now, &home);
        (since, since_epoch, calls)
    } else {
        (String::new(), 0, vec![(0, now, ".".to_string())])
    };

    // Each path a call named, mapped to the folder that its bundle's repo is in.
    let cwd_root = if cwd.is_empty() { None } else { bundle_root(&cwd) };
    let mut roots: BTreeMap<String, String> = BTreeMap::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let paths: BTreeSet<&str> = calls.iter().map(|c| c.2.as_str()).filter(|p| *p != ".").collect();
    for p in paths {
        let d = if Path::new(p).is_dir() { p.to_string() } else { strip_last(p) };
        if !seen.insert(d.clone()) {
            continue;
        }
        if let Some(r) = bundle_root(&d) {
            roots.insert(d, r);
        }
    }

    // Windows per root: the spans of this session's calls that name that root.
    let mut windows: BTreeSet<(String, i64, i64)> = BTreeSet::new();
    for (s, e, p) in &calls {
        if p == "." {
            if let Some(c) = &cwd_root {
                windows.insert((c.clone(), *s, *e));
            }
            continue;
        }
        let mut d = p.clone();
        if !roots.contains_key(&d) {
            d = strip_last(&d);
        }
        if let Some(r) = roots.get(&d) {
            windows.insert((r.clone(), *s, *e));
        }
    }
    let root_names: Vec<String> = windows.iter().map(|w| w.0.clone()).collect::<BTreeSet<_>>().into_iter().collect();

    let excludes: Vec<Regex> = EXCLUDE_PATTERNS
        .iter()
        .map(|p| Regex::new(p))
        .collect::<Result<_, _>>()
        .map_err(|e| anyhow!("okf hook stop: bad exclude pattern: {e}"))?;

    let worker_pane = is_agent_ops_worker(transcript_text.as_deref());
    let mut report = String::new();
    let mut any_unindexed = false;

    for r in &root_names {
        if r.is_empty() {
            continue;
        }
        let bundle_dir = Path::new(r).join(".okf");
        let upkeep = parse_upkeep_config(&bundle_dir);
        if !upkeep.enforced {
            continue;
        }
        if upkeep.owner == "lead" && worker_pane {
            continue;
        }

        let spans: Vec<(i64, i64)> = windows.iter().filter(|w| &w.0 == r).map(|w| (w.1, w.2)).collect();
        let rhash = repo_hash(r);
        let marker = format!("{state}/{rhash}");
        let mark = read_mark(&marker);

        let baseline = load_baseline(&session, r);
        let no_update = load_no_update(r);

        // Determine effective start epoch for uncommitted file scan.
        let eff_since = match &baseline {
            Some(b) => since_epoch.max(b.started_at),
            None => since_epoch,
        };

        let mut timed = session_changes(r, eff_since);
        if let Some(b) = &baseline {
            // Filter out files that were already dirty at session start with the same or older mtime.
            timed.retain(|(t, p)| match b.dirty.get(p) {
                Some(&base_t) => *t > base_t,
                None => true,
            });
            // Commits made after baseline.head.
            if !b.head.is_empty() {
                let cur_head = read_git_head_fast(r);
                if !cur_head.is_empty() && cur_head != b.head {
                    timed.extend(git_log_range_changes(r, &b.head));
                }
            } else if !since.is_empty() {
                timed.extend(git_log_changes(r, &since));
            }
        } else if !since.is_empty() {
            timed.extend(git_log_changes(r, &since));
        }

        // Apply transcript-window filter (when transcript is present) and ignore filters.
        let timed: Vec<(i64, String)> = timed
            .into_iter()
            .filter(|(t, _)| !use_transcript || spans.iter().any(|(s, e)| *t >= *s - 2 && *t <= *e + 2))
            .filter(|(_, p)| {
                p.starts_with(".okf/")
                    || (!excludes.iter().any(|re| re.is_match(&format!(" {p}")))
                        && !matches_ignore(p, &upkeep.ignore))
            })
            .collect();

        // Check for new/changed concepts inside .okf/ that are missing from their index.md.
        let missing_concepts: Vec<String> = {
            let all_missing: BTreeSet<String> =
                crate::index::missing_from_index(&bundle_dir).into_iter().collect();
            if all_missing.is_empty() {
                Vec::new()
            } else {
                timed
                    .iter()
                    .filter(|(t, p)| *t > mark && p.starts_with(".okf/"))
                    .filter_map(|(_, p)| p.strip_prefix(".okf/"))
                    .filter(|rel| all_missing.contains(*rel))
                    .map(|s| s.to_string())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect()
            }
        };

        // A change counts only if it is newer than the latest bundle change, the last report,
        // and any `okf log --none` record.
        let mut base = timed
            .iter()
            .filter(|(t, p)| p.starts_with(".okf/") && *t > mark)
            .map(|(t, _)| *t)
            .fold(mark, i64::max);
        if let Some(nu) = &no_update {
            base = base.max(nu.at);
        }

        let mut changed: Vec<(i64, String)> = timed
            .iter()
            .filter(|(t, p)| !p.starts_with(".okf/") && *t > base)
            .cloned()
            .collect();

        // Also filter out files explicitly captured in `no_update.dirty` with unchanged mtime.
        if let Some(nu) = &no_update {
            changed.retain(|(t, p)| match nu.dirty.get(p) {
                Some(&nu_t) => *t > nu_t,
                None => true,
            });
        }

        // If the bundle uses `covers: [globs]` on concepts, map changed files to matching concepts.
        let mut covers_report: Option<Vec<String>> = None;
        if !changed.is_empty() {
            if let Ok(b) = crate::bundle::load(&bundle_dir) {
                let has_covers = b.docs.iter().any(|d| !d.is_index && !d.is_log && !d.meta.covers.is_empty());
                if has_covers {
                    let changed_files: BTreeSet<&str> = changed.iter().map(|(_, p)| p.as_str()).collect();
                    let mut matched_lines = Vec::new();
                    for d in &b.docs {
                        if d.is_index || d.is_log || d.meta.covers.is_empty() {
                            continue;
                        }
                        let mut hits: Vec<&str> = Vec::new();
                        for f in &changed_files {
                            if d.meta.covers.iter().any(|g| crate::gate::glob_match(g, f)) {
                                hits.push(f);
                            }
                        }
                        if !hits.is_empty() {
                            let sample: Vec<&str> = hits.iter().copied().take(3).collect();
                            let suffix = if hits.len() > 3 {
                                format!(", +{} more", hits.len() - 3)
                            } else {
                                String::new()
                            };
                            matched_lines.push(format!("  - {} (covers: {}{suffix})", d.rel, sample.join(", ")));
                        }
                    }
                    if matched_lines.is_empty() {
                        // Bundle uses covers and no concept matched -> stay silent on code changes.
                        changed.clear();
                    } else {
                        covers_report = Some(matched_lines);
                    }
                }
            }
        }

        if changed.is_empty() && missing_concepts.is_empty() {
            continue;
        }

        let newest_code = changed.iter().map(|(t, _)| *t).max().unwrap_or(0);
        let newest_okf = timed
            .iter()
            .filter(|(_, p)| p.starts_with(".okf/"))
            .map(|(t, _)| *t)
            .max()
            .unwrap_or(0);
        let newest = newest_code.max(newest_okf);
        std::fs::write(&marker, format!("{newest}\n"))
            .map_err(|e| anyhow!("okf hook stop: cannot write {marker}: {e}"))?;

        if !changed.is_empty() {
            if let Some(concept_lines) = covers_report {
                report.push_str(&format!(
                    "\n{r}/.okf — concepts covering files changed this session:\n{}",
                    concept_lines.join("\n")
                ));
            } else {
                let files: Vec<String> = changed
                    .iter()
                    .map(|(_, p)| p.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                let mut lines: Vec<String> = files.iter().take(10).map(|f| format!("  - {f}")).collect();
                if files.len() > 10 {
                    lines.push(format!("  - … and {} more", files.len() - 10));
                }
                report.push_str(&format!(
                    "\n{r}/.okf — changed this session after the bundle's latest update:\n{}",
                    lines.join("\n")
                ));
            }
        }

        if !missing_concepts.is_empty() {
            any_unindexed = true;
            let lines: Vec<String> = missing_concepts.iter().map(|c| format!("  - {c}")).collect();
            report.push_str(&format!(
                "\n{r}/.okf — new concepts missing from their index.md:\n{}",
                lines.join("\n")
            ));
        }
    }

    if report.is_empty() {
        return Ok(allow_output(format));
    }

    let index_line = if any_unindexed {
        "\n- Index new concepts: `okf index`"
    } else {
        ""
    };
    let reason = format!(
        "OKF check before stopping:{report}\n\nWays out:\n- Update affected concepts, add a log entry (`okf log add \"<summary>\"`), and validate (`okf validate .okf --strict`).{index_line}\n- If no bundle update is needed: `okf log --none \"<reason>\"`.\nA repo is checked again only for changes newer than these."
    );

    Ok(block_output(format, &reason))
}

fn allow_output(format: HookFormat) -> Vec<u8> {
    match format {
        HookFormat::Claude => Vec::new(),
        HookFormat::Agy => b"{}\n".to_vec(),
    }
}

fn block_output(format: HookFormat, reason: &str) -> Vec<u8> {
    match format {
        HookFormat::Claude => format!(
            "{{\n  \"decision\": \"block\",\n  \"reason\": {}\n}}\n",
            json_string(reason)
        )
        .into_bytes(),
        HookFormat::Agy => {
            let payload = json!({
                "decision": "continue",
                "reason": reason,
            });
            let mut s = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
            s.push('\n');
            s.into_bytes()
        }
    }
}

/// The transcript text, or empty when it cannot be read (reported on stderr).
fn read_transcript(path: &str) -> String {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) => {
            eprintln!("okf hook stop: cannot read transcript {path}: {e}");
            String::new()
        }
    }
}

/// The first timestamp of the transcript as written, and its epoch seconds (0 when not parsed).
fn first_timestamp(text: &str) -> (String, i64) {
    for value in values(text) {
        let Ok(value) = value else { break };
        let ts = match value {
            Value::Null => continue,
            Value::Object(m) => match m.get("timestamp") {
                None | Some(Value::Null) | Some(Value::Bool(false)) => continue,
                Some(ts) => ts.clone(),
            },
            _ => break,
        };
        let epoch = match &ts {
            Value::String(s) => parse_iso(s).unwrap_or(0),
            _ => 0,
        };
        return (super::jq_text(Some(&ts)), epoch);
    }
    (String::new(), 0)
}

/// The tool calls of the transcript that name paths, as (start, end, path). A path "." stands
/// for the call itself. Any unreadable line makes jq abort, so the whole result is empty then.
fn transcript_calls(text: &str, now: i64, home: &str) -> Vec<(i64, i64, String)> {
    let path_re = Regex::new(PATH_PATTERN).expect("static path pattern");
    let mut uses: Vec<Use> = Vec::new();
    let mut results: HashMap<String, Option<i64>> = HashMap::new();
    let script_spans = repl_script_spans(text);
    let mut repl_calls: Vec<i64> = Vec::new();
    for value in values(text) {
        let entry = match value {
            Ok(Value::Object(e)) => e,
            Ok(Value::Null) => continue,
            _ => return Vec::new(),
        };
        let stamp = epoch_of(entry.get("timestamp"));
        let kind = entry.get("type").and_then(Value::as_str);
        let is_virtual = entry.get("isVirtual") == Some(&Value::Bool(true));
        match kind {
            Some("assistant") => {
                let content = match entry.get("message") {
                    None | Some(Value::Null) => None,
                    Some(Value::Object(m)) => m.get("content"),
                    Some(_) => return Vec::new(),
                };
                let Some(Value::Array(items)) = content else { continue };
                for item in items {
                    let it = match item {
                        Value::Object(it) => it,
                        Value::Null => continue,
                        _ => return Vec::new(),
                    };
                    if it.get("type").and_then(Value::as_str) != Some("tool_use") {
                        continue;
                    }
                    let input = match it.get("input") {
                        None | Some(Value::Null) => None,
                        Some(Value::Object(m)) => Some(m),
                        Some(_) => return Vec::new(),
                    };
                    let bg = input.and_then(|m| m.get("run_in_background")) == Some(&Value::Bool(true));
                    let x = input
                        .map(|m| {
                            ["file_path", "path", "command"]
                                .iter()
                                .filter_map(|k| m.get(*k).and_then(Value::as_str))
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default();
                    let key = key_text(it.get("id"));
                    let from_script = is_virtual || key.starts_with("repl_");
                    if !from_script && it.get("name").and_then(Value::as_str) == Some("REPL") {
                        repl_calls.extend(stamp);
                    }
                    uses.push(Use { key, start: stamp, bg, x, from_script });
                }
            }
            Some("user") => {
                let content = match entry.get("message") {
                    None | Some(Value::Null) => None,
                    Some(Value::Object(m)) => m.get("content"),
                    Some(_) => return Vec::new(),
                };
                let Some(Value::Array(items)) = content else { continue };
                for item in items {
                    let it = match item {
                        Value::Object(it) => it,
                        Value::Null => continue,
                        _ => return Vec::new(),
                    };
                    if it.get("type").and_then(Value::as_str) != Some("tool_result") {
                        continue;
                    }
                    let Some(Value::String(id)) = it.get("tool_use_id") else {
                        return Vec::new();
                    };
                    results.insert(id.clone(), stamp);
                }
            }
            _ => {}
        }
    }

    let mut calls = Vec::new();
    for u in uses {
        let Some(s) = u.start else { continue };
        let s = if u.from_script { script_start(s, &script_spans, &repl_calls) } else { s };
        let end = if u.bg {
            now
        } else {
            results.get(&u.key).copied().flatten().unwrap_or(now)
        };
        calls.push((s, end, ".".to_string()));
        for m in path_re.find_iter(&u.x) {
            calls.push((s, end, expand_home(m.as_str(), home)));
        }
    }
    calls
}

/// The path with `~` or `$HOME` at its start replaced by the home folder (the bash sed step).
fn expand_home(p: &str, home: &str) -> String {
    match p.strip_prefix('~').or_else(|| p.strip_prefix("$HOME")) {
        Some(rest) => format!("{home}{rest}"),
        None => p.to_string(),
    }
}

/// A tool_use_id as the key jq builds for it (from_entries): strings as they are.
fn key_text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "null".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// Epoch seconds of a timestamp value, or None when it is not a parsable string.
fn epoch_of(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::String(s)) => parse_iso(s),
        _ => None,
    }
}

/// jq's sub of the first fraction, then fromdateiso8601: parse a Z time, with or without a fraction.
fn parse_iso(s: &str) -> Option<i64> {
    let cleaned = drop_fraction(s);
    chrono::NaiveDateTime::parse_from_str(&cleaned, "%Y-%m-%dT%H:%M:%SZ")
        .ok()
        .map(|d| d.and_utc().timestamp())
}

fn drop_fraction(s: &str) -> String {
    let b = s.as_bytes();
    for i in 0..b.len() {
        if b[i] == b'.' && b.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            return format!("{}{}", &s[..i], &s[j..]);
        }
    }
    s.to_string()
}

/// The bundle's repo root for a folder: the nearest folder up with a .git, if it has a bundle.
fn bundle_root(dir: &str) -> Option<String> {
    let mut d = dir.to_string();
    while !Path::new(&d).is_dir() && d != "/" {
        let up = strip_last(&d);
        let up = if up.is_empty() { "/".to_string() } else { up };
        if up == d {
            return None;
        }
        d = up;
    }
    if d == "/" {
        return None;
    }
    let phys = std::fs::canonicalize(&d).ok()?;
    let mut cur: &Path = &phys;
    while !cur.join(".git").exists() {
        cur = cur.parent()?;
    }
    let r = cur.to_string_lossy().into_owned();
    if Path::new(&format!("{r}/.okf")).is_dir() { Some(r) } else { None }
}

/// Uncommitted paths of the repo that changed at or after `t`, as (time, path).
/// A deleted file counts by the time of its folder.
fn session_changes(repo: &str, t: i64) -> Vec<(i64, String)> {
    let Some(status) = git(repo, &["status", "--porcelain", "-uall", "-z"]) else {
        return Vec::new();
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

    let mut file_times: BTreeMap<String, i64> = BTreeMap::new();
    for f in &files {
        if let Some(m) = file_mtime(repo, f) {
            file_times.insert(f.clone(), m);
        }
    }
    let mut folder_times: BTreeMap<String, i64> = BTreeMap::new();
    for f in &files {
        if file_times.contains_key(f) {
            continue;
        }
        let d = folder_of(f);
        if let Some(m) = file_mtime(repo, &d) {
            folder_times.insert(d, m);
        }
    }

    let mut out = Vec::new();
    for f in &files {
        let time = match file_times.get(f) {
            Some(&m) => Some(m),
            None => folder_times.get(&folder_of(f)).copied(),
        };
        if let Some(m) = time {
            if m >= t {
                out.push((m, f.clone()));
            }
        }
    }
    out
}

/// The folder of a repo path: the part before the last slash, or "." for a top-level file.
fn folder_of(path: &str) -> String {
    let s = strip_last(path);
    if s == path { ".".to_string() } else { s }
}

/// Files changed in commits since `since` (ISO timestamp), as (commit time, path).
fn git_log_changes(repo: &str, since: &str) -> Vec<(i64, String)> {
    let Some(log) = git(
        repo,
        &["log", &format!("--since={since}"), "--name-only", "--format=format:%x01%ct"],
    ) else {
        return Vec::new();
    };
    parse_git_log_output(&log)
}

/// Files changed in commits after `base_head` up to HEAD, as (commit time, path).
fn git_log_range_changes(repo: &str, base_head: &str) -> Vec<(i64, String)> {
    let range = format!("{base_head}..HEAD");
    let Some(log) = git(repo, &["log", &range, "--name-only", "--format=format:%x01%ct"]) else {
        return Vec::new();
    };
    parse_git_log_output(&log)
}

fn parse_git_log_output(log: &[u8]) -> Vec<(i64, String)> {
    let log = String::from_utf8_lossy(log);
    let mut out = Vec::new();
    let mut commit: Option<i64> = None;
    for line in log.lines() {
        if let Some(ct) = line.strip_prefix('\x01') {
            commit = ct.parse().ok();
            continue;
        }
        if line.split_whitespace().next().is_none() {
            continue;
        }
        if let Some(t) = commit {
            out.push((t, line.to_string()));
        }
    }
    out
}

/// The newest change time already reported for a root, from its marker (0 when none).
fn read_mark(path: &str) -> i64 {
    let Ok(text) = std::fs::read_to_string(path) else { return 0 };
    let first = text.split('\n').next().unwrap_or("");
    if !first.is_empty() && first.bytes().all(|b| b.is_ascii_digit()) {
        first.parse().unwrap_or(0)
    } else {
        0
    }
}

/// A JSON string as jq -c prints it: escapes quotes, backslashes and control characters.
fn json_string(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '\x08' => o.push_str("\\b"),
            '\x0c' => o.push_str("\\f"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                o.push_str(&format!("{}u{:04x}", '\x5c', c as u32));
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_string_escapes_like_jq() {
        assert_eq!(json_string("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
        assert_eq!(json_string("\x7f"), format!("\"{}u007f\"", '\x5c'));
    }

    #[test]
    fn iso_times_parse_with_or_without_fraction() {
        assert_eq!(parse_iso("1970-01-01T00:00:10Z"), Some(10));
        assert_eq!(parse_iso("1970-01-01T00:00:10.123Z"), Some(10));
        assert_eq!(parse_iso("nope"), None);
    }

    /// A Claude Code REPL script writes the tool calls it made as "virtual" transcript entries,
    /// all stamped when the script settles. Their window must reach back to the script's start,
    /// or a bundle update made early in a long script falls outside every window.
    fn repl_transcript(with_event: bool) -> String {
        let mut t = String::new();
        t.push_str(r#"{"type":"user","timestamp":"2026-11-29T14:00:00.000Z","message":{"role":"user","content":"go"}}"#);
        t.push('\n');
        t.push_str(r#"{"type":"assistant","timestamp":"2026-11-29T14:01:30.000Z","message":{"content":[{"type":"tool_use","id":"toolu_1","name":"REPL","input":{"code":"await work()"}}]}}"#);
        t.push('\n');
        t.push_str(r#"{"type":"user","timestamp":"2026-11-29T14:01:30.100Z","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"(dispatched #666)"}]}}"#);
        t.push('\n');
        if with_event {
            t.push_str(r#"{"type":"queue-operation","operation":"enqueue","timestamp":"2026-11-29T14:02:18.019Z","content":"<event kind=\"repl-eval\" at=\"2026-11-29T14:02:18.019Z\" eval=\"666\" ms=\"45757\" status=\"settled\">"}"#);
            t.push('\n');
        }
        t.push_str(r#"{"type":"assistant","isVirtual":true,"timestamp":"2026-11-29T14:02:18.020Z","message":{"content":[{"type":"tool_use","id":"repl_a","name":"Bash","input":{"command":"cd /work/repo && okf log add x"}}]}}"#);
        t.push('\n');
        t.push_str(r#"{"type":"user","isVirtual":true,"timestamp":"2026-11-29T14:02:18.020Z","message":{"content":[{"type":"tool_result","tool_use_id":"repl_a","content":"ok"}]}}"#);
        t.push('\n');
        t
    }

    #[test]
    fn repl_virtual_calls_span_their_script_from_the_settle_event() {
        let calls = transcript_calls(&repl_transcript(true), 0, "/h");
        let c = calls.iter().find(|c| c.2 == "/work/repo").expect("call for /work/repo");
        let settle = parse_iso("2026-11-29T14:02:18Z").unwrap();
        assert_eq!((c.0, c.1), (settle - 45, settle), "{calls:?}");
    }

    #[test]
    fn repl_virtual_calls_without_an_event_start_at_the_latest_repl_call() {
        let calls = transcript_calls(&repl_transcript(false), 0, "/h");
        let c = calls.iter().find(|c| c.2 == "/work/repo").expect("call for /work/repo");
        assert_eq!(c.0, parse_iso("2026-11-29T14:01:30Z").unwrap(), "{calls:?}");
    }

    #[test]
    fn home_expansion_matches_the_sed_step() {
        assert_eq!(expand_home("~/x", "/h"), "/h/x");
        assert_eq!(expand_home("$HOME/x", "/h"), "/h/x");
        assert_eq!(expand_home("/a/b", "/h"), "/a/b");
    }
}
