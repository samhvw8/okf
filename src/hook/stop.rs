//! okf-stop.sh in Rust: the Stop hook. Blocks a stop once when this session changed a
//! repo that has a bundle and the bundle did not change after that work. The rules and
//! the output match the bash hook (its header gives the reasons). No jq is needed.

use super::{first_object, git, jq_text, steps_aside, strip_last, values};
use anyhow::{Result, anyhow};
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// One tool call of this session that names paths, with its start and end (epoch seconds).
struct Use {
    key: String,
    start: Option<i64>,
    bg: bool,
    x: String,
}

/// Paths a call can name: `~`, `$HOME` or `/` followed by path characters.
const PATH_PATTERN: &str = r"(?:~|\$HOME|/)[A-Za-z0-9._@+/-]+";

/// Files that never need a bundle update: docs of agent config, and lock files.
const EXCLUDE_PATTERNS: [&str; 4] = [
    r" (.*/)?(CLAUDE|SKILL|AGENTS|README|CHANGELOG)\.md$",
    r" (.*/)?rules/[^/]+\.md$",
    r" (.*/)?\.claude/",
    r" (.*/)?(uv\.lock|poetry\.lock|package-lock\.json|pnpm-lock\.yaml|yarn\.lock|bun\.lockb?|Cargo\.lock|go\.sum|Gemfile\.lock|composer\.lock|mise\.lock)$",
];

pub fn run(input: &str, no_step_aside: bool) -> Result<Vec<u8>> {
    let fields = first_object(input).unwrap_or_default();
    let text_of = |k: &str| jq_text(fields.get(k));
    let active = text_of("stop_hook_active") == "true";
    let session = text_of("session_id");
    let transcript = text_of("transcript_path");
    let cwd = text_of("cwd");
    if active || session.is_empty() {
        return Ok(Vec::new());
    }
    if steps_aside(&cwd, None, "okf-stop.sh", no_step_aside) {
        return Ok(Vec::new());
    }

    let safe_session = if session.contains('/') || session.contains('\\') || session.contains("..") || session == "." {
        format!("s-{}", &sha1_hex(session.as_bytes())[..16])
    } else {
        session
    };
    let tmp = std::env::var("TMPDIR").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/tmp".to_string());
    let state = format!("{tmp}/okf-stop/{safe_session}");
    std::fs::create_dir_all(&state).map_err(|e| anyhow!("okf hook stop: cannot create {state}: {e}"))?;

    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
    let home = std::env::var("HOME").unwrap_or_default();

    // Session start and this session's calls: from the transcript, else the cwd any time.
    let (since, since_epoch, calls) = if Path::new(&transcript).is_file() {
        let text = read_transcript(&transcript);
        let (since, since_epoch) = first_timestamp(&text);
        let calls = transcript_calls(&text, now, &home);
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

    let mut report = String::new();
    for r in &root_names {
        if r.is_empty() {
            continue;
        }
        let spans: Vec<(i64, i64)> = windows.iter().filter(|w| &w.0 == r).map(|w| (w.1, w.2)).collect();
        // The marker holds the newest change already reported for this root.
        let marker = format!("{state}/{}", &sha1_hex(r.as_bytes())[..16]);
        let mark = read_mark(&marker);

        let mut timed = session_changes(r, since_epoch);
        if !since.is_empty() {
            timed.extend(git_log_changes(r, &since));
        }
        let timed: Vec<(i64, String)> = timed
            .into_iter()
            .filter(|(t, _)| spans.iter().any(|(s, e)| *t >= *s - 2 && *t <= *e + 2))
            .filter(|(_, p)| !excludes.iter().any(|re| re.is_match(&format!(" {p}"))))
            .collect();

        // A change counts only if it is newer than the latest bundle change and the last report.
        let base = timed
            .iter()
            .filter(|(t, p)| p.starts_with(".okf/") && *t > mark)
            .map(|(t, _)| *t)
            .fold(mark, i64::max);
        let changed: Vec<(i64, String)> = timed
            .into_iter()
            .filter(|(t, p)| !p.starts_with(".okf/") && *t > base)
            .collect();
        if changed.is_empty() {
            continue;
        }

        let newest = changed.iter().map(|(t, _)| *t).max().unwrap_or(0);
        std::fs::write(&marker, format!("{newest}\n"))
            .map_err(|e| anyhow!("okf hook stop: cannot write {marker}: {e}"))?;

        let files: Vec<String> = changed.iter().map(|(_, p)| p.clone()).collect::<BTreeSet<_>>().into_iter().collect();
        let mut lines: Vec<String> = files.iter().take(10).map(|f| format!("  - {f}")).collect();
        if files.len() > 10 {
            lines.push(format!("  - … and {} more", files.len() - 10));
        }
        report.push_str(&format!(
            "\n{r}/.okf — changed this session after the bundle's latest update:\n{}",
            lines.join("\n")
        ));
    }

    if report.is_empty() {
        return Ok(Vec::new());
    }
    let reason = format!(
        "OKF check before stopping:{report}\n\nIf these changes affect anything the bundle describes, load the `okf` skill, update the affected concepts, add a log.md entry at the top (newest first, like git log), and run the validator. If they don't, say so in one line and stop. A repo is checked again only for changes newer than these."
    );
    Ok(format!("{{\n  \"decision\": \"block\",\n  \"reason\": {}\n}}\n", json_string(&reason)).into_bytes())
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
        return (jq_text(Some(&ts)), epoch);
    }
    (String::new(), 0)
}

/// The tool calls of the transcript that name paths, as (start, end, path). A path "." stands
/// for the call itself. Any unreadable line makes jq abort, so the whole result is empty then.
fn transcript_calls(text: &str, now: i64, home: &str) -> Vec<(i64, i64, String)> {
    let path_re = Regex::new(PATH_PATTERN).expect("static path pattern");
    let mut uses: Vec<Use> = Vec::new();
    let mut results: HashMap<String, Option<i64>> = HashMap::new();
    for value in values(text) {
        let entry = match value {
            Ok(Value::Object(e)) => e,
            Ok(Value::Null) => continue,
            _ => return Vec::new(),
        };
        let stamp = epoch_of(entry.get("timestamp"));
        let kind = entry.get("type").and_then(Value::as_str);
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
                    uses.push(Use { key: key_text(it.get("id")), start: stamp, bg, x });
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

/// The mtime (epoch seconds, not following symlinks) of a path under base, if it exists.
fn mtime(base: &str, rel: &str) -> Option<i64> {
    if rel.is_empty() {
        return None;
    }
    let meta = std::fs::symlink_metadata(Path::new(base).join(rel)).ok()?;
    let secs = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(secs as i64)
}

/// Uncommitted paths of the repo that changed at or after `t`, as (time, path).
/// A deleted file counts by the time of its folder.
fn session_changes(repo: &str, t: i64) -> Vec<(i64, String)> {
    let Some(status) = git(repo, &["status", "--porcelain", "-uall", "-z"]) else {
        return Vec::new();
    };
    let status = String::from_utf8_lossy(&status).into_owned();
    // A rename or copy entry is followed by its old name, which no longer exists.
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
        if let Some(m) = mtime(repo, f) {
            file_times.insert(f.clone(), m);
        }
    }
    let mut folder_times: BTreeMap<String, i64> = BTreeMap::new();
    for f in &files {
        if file_times.contains_key(f) {
            continue;
        }
        let d = folder_of(f);
        if let Some(m) = mtime(repo, &d) {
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

/// Files a session's commits changed since the session began, as (commit time, path).
fn git_log_changes(repo: &str, since: &str) -> Vec<(i64, String)> {
    let Some(log) = git(
        repo,
        &["log", &format!("--since={since}"), "--name-only", "--format=format:%x01%ct"],
    ) else {
        return Vec::new();
    };
    let log = String::from_utf8_lossy(&log).into_owned();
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

/// SHA-1 of the bytes, in hex. The marker file names match the bash hook's `shasum`.
fn sha1_hex(data: &[u8]) -> String {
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
    fn sha1_matches_known_vectors() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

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

    #[test]
    fn home_expansion_matches_the_sed_step() {
        assert_eq!(expand_home("~/x", "/h"), "/h/x");
        assert_eq!(expand_home("$HOME/x", "/h"), "/h/x");
        assert_eq!(expand_home("/a/b", "/h"), "/a/b");
    }
}
