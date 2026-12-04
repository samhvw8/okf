//! `okf hook stop`: Stop hook for Claude Code and agy.
//! Blocks a stop once when this session changed a repo that has a bundle and the bundle
//! did not change after that work, or when a new concept is missing from its index.

use super::transcript::{first_timestamp, transcript_calls};
use super::{
    HookFormat, HookInput, file_mtime, git, is_agent_ops_worker, load_baseline, load_no_update,
    now_epoch, parse_upkeep_config, read_git_head_fast, repo_hash, safe_session_id, state_root,
    steps_aside, strip_last,
};
use anyhow::{Result, anyhow};
use regex::Regex;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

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
    let hi = HookInput::parse_or_default(input, format);
    let active = hi.stop_hook_active;
    let session = hi.session_id;
    let transcript = hi.transcript_path;
    let cwd = hi.cwd;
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

    // Session start and this session's calls: auto-detect Claude or agy transcript if present,
    // else cwd any time (baseline narrows it).
    let use_transcript = !transcript.is_empty() && Path::new(&transcript).is_file();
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
}
