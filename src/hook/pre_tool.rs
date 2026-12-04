//! `okf hook pre-tool`: PreToolUse hook for Claude Code and agy.
//! Emits a terse reminder (<= 75 chars) when an agent bypasses `okf`:
//! - Edit/Write on `.okf/log.md` -> `okf log add`
//! - Grep or Bash `rg`/`grep`/`cat`/`head`/`tail`/`sed`/`awk` on `.okf/` -> `okf find` / `okf show`
//! - `okf ... | head` or `| tail` -> drop the pipe
//! Silent on concept `.md` edits, `Read`/`read_file`, `git` commands, and any parse error.

use super::HookFormat;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

const REMIND_LOG_ADD: &str = "Use `okf log add \"<summary>\"` instead of editing .okf/log.md.";
const REMIND_OKF_READ: &str = "Use `okf find` / `okf show path:A-B` instead of grep/cat on .okf/.";
const REMIND_DROP_PIPE: &str = "okf output is already bounded; drop `| head`/`| tail`.";

pub fn run(input: &str, format: HookFormat) -> Vec<u8> {
    let msg = if std::env::var("OKF_NO_PRE_TOOL_HOOK").ok().as_deref() == Some("1") {
        None
    } else {
        evaluate(input)
    };
    render(msg, format)
}

fn render(msg: Option<&'static str>, format: HookFormat) -> Vec<u8> {
    match (format, msg) {
        (HookFormat::Claude, None) => Vec::new(),
        (HookFormat::Claude, Some(m)) => {
            let payload = json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "additionalContext": m,
                }
            });
            let mut s = serde_json::to_string(&payload).unwrap_or_default();
            s.push('\n');
            s.into_bytes()
        }
        (HookFormat::Agy, None) => b"{\"decision\":\"allow\"}\n".to_vec(),
        (HookFormat::Agy, Some(m)) => {
            let payload = json!({
                "decision": "allow",
                "reason": m,
            });
            let mut s = serde_json::to_string(&payload).unwrap_or_else(|_| "{\"decision\":\"allow\"}".to_string());
            s.push('\n');
            s.into_bytes()
        }
    }
}

fn evaluate(input: &str) -> Option<&'static str> {
    let v: Value = serde_json::from_str(input).ok()?;
    let obj = v.as_object()?;

    // Support both Claude Code (`tool_name`, `tool_input`) and agy (`toolCall.name`, `toolCall.args`).
    let (tool, args) = if let Some(tc) = obj.get("toolCall").and_then(Value::as_object) {
        let name = tc.get("name").and_then(Value::as_str)?;
        let a = tc.get("args").or_else(|| tc.get("arguments")).and_then(Value::as_object)?;
        (name, a)
    } else {
        let name = obj.get("tool_name").and_then(Value::as_str)?;
        let a = obj.get("tool_input").and_then(Value::as_object)?;
        (name, a)
    };

    match tool {
        "Edit" | "Write" | "edit_file" | "write_file" | "replace_file_content"
        | "multi_replace_file_content" | "write_to_file" => {
            let path = first_str(args, &["file_path", "path", "Path", "TargetFile"]);
            if is_okf_log_path(&path) {
                return Some(REMIND_LOG_ADD);
            }
            None
        }
        "Grep" | "grep" => {
            let path = first_str(args, &["path", "Path"]);
            if mentions_okf_dir(&path) {
                return Some(REMIND_OKF_READ);
            }
            None
        }
        "Bash" | "bash" | "run_command" => {
            let raw = first_str(args, &["command", "CommandLine"]);
            let cmd = unquote_json_str(&raw);
            eval_shell(&cmd)
        }
        _ => None,
    }
}

fn first_str(map: &serde_json::Map<String, Value>, keys: &[&str]) -> String {
    for k in keys {
        if let Some(s) = map.get(*k).and_then(Value::as_str) {
            if !s.is_empty() {
                return s.to_string();
            }
        }
    }
    String::new()
}

fn unquote_json_str(raw: &str) -> String {
    if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
        if let Ok(Value::String(s)) = serde_json::from_str::<Value>(raw) {
            return s;
        }
    }
    raw.to_string()
}

fn is_okf_log_path(path: &str) -> bool {
    let p = path.replace('\\', "/");
    p == ".okf/log.md" || p.ends_with("/.okf/log.md")
}

fn mentions_okf_dir(path: &str) -> bool {
    let p = path.replace('\\', "/");
    p == ".okf"
        || p.starts_with(".okf/")
        || p.ends_with("/.okf")
        || p.contains("/.okf/")
}

fn eval_shell(cmd: &str) -> Option<&'static str> {
    static OKF_CMD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|[;&|(\n]\s*)okf\s+").expect("okf cmd regex"));
    static OKF_PIPE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|[;&|(\n]\s*)okf\s+[^\n|;&]*\|\s*(?:head|tail)\b").expect("okf pipe regex")
    });
    static OKF_DIR_IN_CMD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?:^|[\s"'`/])\.okf(?:/|[\s"'`]|$)"#).expect("okf dir regex"));
    static BYPASS_TOOL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(?:rg|grep|cat|head|tail|sed|awk)\b").expect("bypass tool regex"));
    static GIT_SEGMENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*git\b").expect("git segment regex"));

    if OKF_CMD.is_match(cmd) {
        return OKF_PIPE.is_match(cmd).then_some(REMIND_DROP_PIPE);
    }

    // Check segment-by-segment so `git diff .okf/log.md` stays silent while `cat .okf/index.md` warns.
    for seg in cmd.split(&[';', '\n'][..]).flat_map(|s| s.split("&&")).flat_map(|s| s.split("||")) {
        if GIT_SEGMENT.is_match(seg) {
            continue;
        }
        if OKF_DIR_IN_CMD.is_match(seg) && BYPASS_TOOL.is_match(seg) {
            return Some(REMIND_OKF_READ);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_stay_ultra_short() {
        for msg in [REMIND_LOG_ADD, REMIND_OKF_READ, REMIND_DROP_PIPE] {
            assert!(msg.len() <= 75, "message too long ({} chars): {msg}", msg.len());
        }
    }

    #[test]
    fn positive_cases_claude_and_agy() {
        let edit_log = r#"{"tool_name":"Edit","tool_input":{"file_path":"/repo/.okf/log.md"}}"#;
        let out = String::from_utf8(run(edit_log, HookFormat::Claude)).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["hookSpecificOutput"]["additionalContext"].as_str(), Some(REMIND_LOG_ADD));

        let agy_edit = r#"{"toolCall":{"name":"edit_file","args":{"Path":".okf/log.md"}}}"#;
        let out = String::from_utf8(run(agy_edit, HookFormat::Agy)).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["decision"].as_str(), Some("allow"));
        assert_eq!(v["reason"].as_str(), Some(REMIND_LOG_ADD));

        let grep_okf = r#"{"tool_name":"Grep","tool_input":{"pattern":"foo","path":"/repo/.okf/design"}}"#;
        assert_eq!(evaluate(grep_okf), Some(REMIND_OKF_READ));

        let bash_rg = r#"{"tool_name":"Bash","tool_input":{"command":"rg -n foo .okf/"}}"#;
        assert_eq!(evaluate(bash_rg), Some(REMIND_OKF_READ));

        let agy_cmd = r#"{"toolCall":{"name":"run_command","args":{"CommandLine":"\"sed -n 1,20p .okf/log.md\""}}}"#;
        assert_eq!(evaluate(agy_cmd), Some(REMIND_OKF_READ));

        let pipe_head = r#"{"tool_name":"Bash","tool_input":{"command":"okf find foo | head -20"}}"#;
        assert_eq!(evaluate(pipe_head), Some(REMIND_DROP_PIPE));
    }

    #[test]
    fn negative_cases_stay_silent() {
        assert!(run(r#"{"tool_name":"Edit","tool_input":{"file_path":"/repo/.okf/design/api.md"}}"#, HookFormat::Claude).is_empty());
        assert!(run(r#"{"tool_name":"Read","tool_input":{"file_path":"/repo/.okf/log.md"}}"#, HookFormat::Claude).is_empty());
        assert!(run(r#"{"tool_name":"Bash","tool_input":{"command":"git diff .okf/log.md"}}"#, HookFormat::Claude).is_empty());
        assert!(run(r#"{"tool_name":"Bash","tool_input":{"command":"git log -n 5 -- .okf/"}}"#, HookFormat::Claude).is_empty());
        assert!(run(r#"{"tool_name":"Bash","tool_input":{"command":"okf show design/api.md:1-30"}}"#, HookFormat::Claude).is_empty());
        assert!(run("not json", HookFormat::Claude).is_empty());
        assert_eq!(
            String::from_utf8(run(r#"{"toolCall":{"name":"read_file","args":{"Path":".okf/index.md"}}}"#, HookFormat::Agy)).unwrap(),
            "{\"decision\":\"allow\"}\n"
        );
    }
}
