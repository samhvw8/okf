//! Auto-detecting transcript parser for `okf hook stop`.
//! Extracts the session's first timestamp and per-tool-call `(start, end, path)` windows.
//! Supports Claude Code (`assistant`/`user` JSONL, including REPL virtual settle spans)
//! and agy (`PLANNER_RESPONSE`/`GENERIC` JSONL). Add a new harness by adding a variant to
//! `TranscriptFormat` and a `parse_*_calls` function here.

use regex::Regex;
use serde_json::{Deserializer, Value};
use std::collections::HashMap;

fn json_values(text: &str) -> impl Iterator<Item = serde_json::Result<Value>> + '_ {
    Deserializer::from_str(text).into_iter::<Value>()
}

fn scalar_text(v: &Value) -> String {
    match v {
        Value::Null | Value::Bool(false) => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(true) => "true".to_string(),
        other => other.to_string(),
    }
}

/// Paths a call can name: `~`, `$HOME` or `/` followed by path characters.
const PATH_PATTERN: &str = r"(?:~|\$HOME|/)[A-Za-z0-9._@+/-]+";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TranscriptFormat {
    Claude,
    Agy,
}

fn detect_format(text: &str) -> TranscriptFormat {
    for value in json_values(text).take(32) {
        let Ok(Value::Object(m)) = value else { continue };
        match m.get("type").and_then(Value::as_str) {
            Some("PLANNER_RESPONSE" | "USER_INPUT" | "SYSTEM_MESSAGE") => {
                return TranscriptFormat::Agy;
            }
            Some("assistant" | "user" | "attachment" | "system") => {
                return TranscriptFormat::Claude;
            }
            _ => {}
        }
    }
    TranscriptFormat::Claude
}

/// The first timestamp of the transcript as written, and its epoch seconds (0 when not parsed).
pub(crate) fn first_timestamp(text: &str) -> (String, i64) {
    for value in json_values(text) {
        let Ok(value) = value else { break };
        let ts = match value {
            Value::Null => continue,
            Value::Object(m) => {
                let candidate = m.get("timestamp").or_else(|| m.get("created_at"));
                match candidate {
                    None | Some(Value::Null) | Some(Value::Bool(false)) => continue,
                    Some(ts) => ts.clone(),
                }
            }
            _ => break,
        };
        let epoch = match &ts {
            Value::String(s) => parse_iso(s).unwrap_or(0),
            _ => 0,
        };
        return (scalar_text(&ts), epoch);
    }
    (String::new(), 0)
}

/// The tool calls of the transcript that name paths, as `(start, end, path)`. A path `"."` stands
/// for the call itself. Format is detected from the transcript content so both native hooks and
/// adapted hooks (e.g. `ccp hook-adapt`) get accurate tool-call windows.
pub(crate) fn transcript_calls(text: &str, now: i64, home: &str) -> Vec<(i64, i64, String)> {
    match detect_format(text) {
        TranscriptFormat::Claude => parse_claude_calls(text, now, home),
        TranscriptFormat::Agy => parse_agy_calls(text, now, home),
    }
}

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
        Regex::new(r#"kind=\\?"repl-eval\\?" at=\\?"([0-9T:.\-]+Z)\\?" eval=\\?"\d+\\?" ms=\\?"(\d+)"#)
            .expect("static pattern")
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

/// Claude Code JSONL parser. Any unreadable line makes jq abort, so the whole result is empty then.
fn parse_claude_calls(text: &str, now: i64, home: &str) -> Vec<(i64, i64, String)> {
    let path_re = Regex::new(PATH_PATTERN).expect("static path pattern");
    let mut uses: Vec<Use> = Vec::new();
    let mut results: HashMap<String, Option<i64>> = HashMap::new();
    let script_spans = repl_script_spans(text);
    let mut repl_calls: Vec<i64> = Vec::new();
    for value in json_values(text) {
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

/// agy JSONL parser (`PLANNER_RESPONSE` with `tool_calls` and `GENERIC` results).
/// Each `PLANNER_RESPONSE` batch's end time is the `created_at` of the last consecutive
/// `GENERIC` result immediately following it (or the next `PLANNER_RESPONSE`, else `now`).
fn parse_agy_calls(text: &str, now: i64, home: &str) -> Vec<(i64, i64, String)> {
    let path_re = Regex::new(PATH_PATTERN).expect("static path pattern");
    let mut batches: Vec<(i64, Option<i64>, Vec<String>)> = Vec::new();

    for value in json_values(text) {
        let Ok(Value::Object(entry)) = value else { continue };
        let stamp = epoch_of(entry.get("created_at").or_else(|| entry.get("timestamp")));
        match entry.get("type").and_then(Value::as_str) {
            Some("PLANNER_RESPONSE") => {
                // Close any previous open batch with this turn's timestamp if it had no GENERIC.
                if let Some(prev) = batches.last_mut() {
                    if prev.1.is_none() {
                        prev.1 = stamp;
                    }
                }
                let Some(start) = stamp else { continue };
                let Some(Value::Array(tcs)) = entry.get("tool_calls") else { continue };
                let mut texts = Vec::new();
                for tc in tcs {
                    let Some(obj) = tc.as_object() else { continue };
                    let args_val = obj.get("args").or_else(|| obj.get("arguments"));
                    let Some(args) = args_val.and_then(Value::as_object) else { continue };
                    let mut parts = Vec::new();
                    for k in ["Path", "CommandLine", "file_path", "path", "command"] {
                        if let Some(raw) = args.get(k).and_then(Value::as_str) {
                            parts.push(unquote_agy_arg(raw));
                        }
                    }
                    if !parts.is_empty() {
                        texts.push(parts.join(" "));
                    }
                }
                if !texts.is_empty() {
                    batches.push((start, None, texts));
                }
            }
            Some("GENERIC") => {
                if let Some(prev) = batches.last_mut() {
                    if let Some(t) = stamp {
                        prev.1 = Some(prev.1.map_or(t, |cur| cur.max(t)));
                    }
                }
            }
            _ => {}
        }
    }

    let mut calls = Vec::new();
    for (s, end_opt, texts) in batches {
        let end = end_opt.unwrap_or(now).max(s);
        for x in texts {
            calls.push((s, end, ".".to_string()));
            for m in path_re.find_iter(&x) {
                calls.push((s, end, expand_home(m.as_str(), home)));
            }
        }
    }
    calls
}

/// agy's compact transcript often stores string args JSON-encoded (e.g. `"\"/path/to/file\""`).
fn unquote_agy_arg(raw: &str) -> String {
    if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
        if let Ok(Value::String(s)) = serde_json::from_str::<Value>(raw) {
            return s;
        }
    }
    raw.to_string()
}

/// The path with `~` or `$HOME` at its start replaced by the home folder (the bash sed step).
pub(crate) fn expand_home(p: &str, home: &str) -> String {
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
pub(crate) fn parse_iso(s: &str) -> Option<i64> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn agy_transcript_extracts_first_timestamp_and_tool_call_windows() {
        let mut t = String::new();
        t.push_str(r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-03T10:00:00Z","content":"fix bug"}"#);
        t.push('\n');
        t.push_str(r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-03T10:00:05Z","tool_calls":[{"name":"edit_file","args":{"Path":"\"/work/repo/src/lib.rs\""}},{"name":"run_command","args":{"CommandLine":"\"cd ~/other && cargo test\""}}]}"#);
        t.push('\n');
        t.push_str(r#"{"step_index":2,"type":"GENERIC","created_at":"2026-12-03T10:00:12Z","content":"ok"}"#);
        t.push('\n');

        let (since_str, since_epoch) = first_timestamp(&t);
        assert_eq!(since_str, "2026-12-03T10:00:00Z");
        assert_eq!(since_epoch, parse_iso("2026-12-03T10:00:00Z").unwrap());

        let calls = transcript_calls(&t, 9999999999, "/h");
        let start = parse_iso("2026-12-03T10:00:05Z").unwrap();
        let end = parse_iso("2026-12-03T10:00:12Z").unwrap();
        assert!(calls.contains(&(start, end, "/work/repo/src/lib.rs".to_string())), "{calls:?}");
        assert!(calls.contains(&(start, end, "/h/other".to_string())), "{calls:?}");
    }

    #[test]
    fn home_expansion_matches_the_sed_step() {
        assert_eq!(expand_home("~/x", "/h"), "/h/x");
        assert_eq!(expand_home("$HOME/x", "/h"), "/h/x");
        assert_eq!(expand_home("/a/b", "/h"), "/a/b");
    }
}
