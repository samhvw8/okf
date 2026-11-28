//! `okf hook`: the two Claude Code hooks that were bash scripts. `session-start`
//! is okf-docs.sh and `stop` is okf-stop.sh. Each reads the hook's JSON on stdin and
//! writes what the bash original writes. The JSON is read here, so no jq is needed.

mod session_start;
mod stop;

use anyhow::Result;
use clap::Subcommand;
use serde_json::{Deserializer, Map, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// The hook to run. Claude Code runs it from `hooks.json`.
#[derive(Subcommand)]
pub enum HookCmd {
    /// SessionStart: point the session at the project's OKF bundle (okf-docs.sh).
    SessionStart {
        /// Run even when the project ships `.claude/hooks/okf-docs.sh`.
        #[arg(long)]
        no_step_aside: bool,
    },
    /// Stop: block a stop once when the session changed a bundle's repo without its bundle (okf-stop.sh).
    Stop {
        /// Run even when the project ships `.claude/hooks/okf-stop.sh`.
        #[arg(long)]
        no_step_aside: bool,
    },
}

/// Read the hook input from stdin and write the hook output to stdout.
pub fn run(cmd: HookCmd) -> Result<()> {
    let mut raw = Vec::new();
    std::io::stdin().read_to_end(&mut raw)?;
    // Input that is not UTF-8 is not JSON for jq either: the bash hooks saw no input.
    let input = String::from_utf8(raw).unwrap_or_default();
    let out = match cmd {
        HookCmd::SessionStart { no_step_aside } => session_start::run(&input, no_step_aside)?,
        HookCmd::Stop { no_step_aside } => stop::run(&input, no_step_aside)?,
    };
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(&out)?;
    stdout.flush()?;
    Ok(())
}

/// Every JSON value in a text, in order, as jq's `inputs` reads them.
fn values(text: &str) -> impl Iterator<Item = serde_json::Result<Value>> + '_ {
    Deserializer::from_str(text).into_iter::<Value>()
}

/// The first JSON value of a text when it is an object; None for anything else.
fn first_object(text: &str) -> Option<Map<String, Value>> {
    match values(text).next()? {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

/// The text jq prints for `-r` after `// empty`: null and false print nothing.
fn jq_text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(true)) => "true".to_string(),
        Some(other) => other.to_string(),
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
fn find_git_root(dir: &str) -> Option<String> {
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
}
