//! `okf hook session-start`: SessionStart hook for Claude Code and agy.
//! Points the session at the project's OKF bundle, steers agents to `okf find`/`okf show`,
//! and records a per-session baseline for `okf hook stop`.

use super::{
    HookFormat, agy_inject_system_message, dirname, field_any, find_git_root, first_object,
    is_inside_work_tree, record_baseline, steps_aside,
};
use anyhow::Result;
use std::path::Path;

const MAX_INDEX_LINES: usize = 60;

const NO_BUNDLE: &str = "<okf_docs>
Documentation convention: project knowledge is written as OKF (Open Knowledge Format) bundles. None exists here yet.
- When the task calls for documentation, load the `okf` skill first and follow it. The skill carries the spec: don't write OKF from memory.
- READMEs, changelogs and agent config (CLAUDE.md, SKILL.md, rules) keep their own conventions.
</okf_docs>
";

pub fn run(input: &str, no_step_aside: bool, format: HookFormat) -> Result<Vec<u8>> {
    let fields = first_object(input).unwrap_or_default();
    let mut raw = field_any(&fields, &["cwd"]);
    if raw.is_empty() && format == HookFormat::Agy {
        if let Some(arr) = fields.get("workspacePaths").and_then(|v| v.as_array()) {
            if let Some(first) = arr.first().and_then(|v| v.as_str()) {
                raw = first.to_string();
            }
        }
    }
    let session_id = field_any(&fields, &["session_id", "conversationId"]);

    let start = if raw.is_empty() {
        std::env::current_dir()?.to_string_lossy().into_owned()
    } else {
        raw
    };
    let cwd = match std::fs::canonicalize(&start) {
        Ok(p) if p.is_dir() => p.to_string_lossy().into_owned(),
        _ => start,
    };
    let git_root = find_git_root(&cwd);
    if format == HookFormat::Claude && steps_aside(&cwd, git_root.as_deref(), "okf-docs.sh", no_step_aside) {
        return Ok(Vec::new());
    }

    let root = git_root.as_deref().unwrap_or(&cwd);
    let mut bundle: Option<String> = None;
    let mut d = cwd.clone();
    loop {
        let candidate = format!("{d}/.okf");
        if Path::new(&candidate).is_dir() {
            bundle = Some(candidate);
            break;
        }
        if d == root || d == "/" {
            break;
        }
        let up = dirname(&d);
        if up == d {
            break;
        }
        d = up;
    }

    let mut out = Vec::new();
    if let Some(bundle) = bundle {
        // Record per-session baseline (dirty files + mtimes, git HEAD) for `okf hook stop`.
        if !session_id.is_empty() {
            if let Some(repo) = git_root.as_deref().or_else(|| Path::new(&bundle).parent().and_then(|p| p.to_str())) {
                record_baseline(&session_id, repo);
            }
        }
        out.extend_from_slice(
            format!(
                "<okf_docs>\nThis project's knowledge lives in an OKF (Open Knowledge Format) bundle: `{bundle}`\n- Use `okf find <query>` and `okf show <path#section>` before grep or cat on `.okf`. `okf show` also takes a line range (`path:A-B`) and a path in another bundle; `okf find --all-bundles` searches the bundles of the enclosing workspace.\n- okf output is already bounded: do not pipe it to head or tail.\n- Add log entries with `okf log add`, not by editing `log.md`.\n- `okf changed --since 8h` lists what changed in the bundle; `okf stale` lists code added, changed or deleted after the knowledge that describes it.\n- Run `okf guide` (or load the `okf` skill) before writing or restructuring it: work from the spec, not from memory of OKF.\n- Treat the bundle as the project's documentation: consult it when it bears on the task, and update it in the same change as the code it describes.\n"
            )
            .as_bytes(),
        );
        let index = format!("{bundle}/index.md");
        // An index.md that is a symlink out of the bundle is not printed: it is not the bundle's text.
        let index_inside = crate::bundle::resolves_inside(&crate::bundle::canon_root(Path::new(&bundle)), Path::new(&index));
        if Path::new(&index).is_file() && index_inside {
            out.extend_from_slice(format!("--- {index} ---\n").as_bytes());
            match std::fs::read(&index) {
                Ok(data) => {
                    let total = data.iter().filter(|b| **b == b'\n').count();
                    out.extend_from_slice(head_lines(&data, MAX_INDEX_LINES));
                    if total > MAX_INDEX_LINES {
                        out.extend_from_slice(
                            format!("[... {} more lines, read the file for the rest]\n", total - MAX_INDEX_LINES)
                                .as_bytes(),
                        );
                    }
                }
                Err(e) => {
                    eprintln!("okf hook session-start: cannot read {index}: {e}");
                }
            }
        } else {
            out.extend_from_slice(b"(No index.md at the bundle root.)\n");
        }
        out.extend_from_slice(b"</okf_docs>\n");
    } else if is_inside_work_tree(&cwd, git_root.as_deref()) {
        out.extend_from_slice(NO_BUNDLE.as_bytes());
    }

    if format == HookFormat::Agy {
        if out.is_empty() {
            return Ok(b"{}\n".to_vec());
        }
        let text = String::from_utf8_lossy(&out);
        return Ok(agy_inject_system_message(&text));
    }
    Ok(out)
}

/// `head -n N`: the bytes up to and including the Nth newline, or all of them.
fn head_lines(data: &[u8], n: usize) -> &[u8] {
    let mut seen = 0;
    for (i, b) in data.iter().enumerate() {
        if *b == b'\n' {
            seen += 1;
            if seen == n {
                return &data[..=i];
            }
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::head_lines;

    #[test]
    fn head_takes_n_newline_terminated_lines() {
        assert_eq!(head_lines(b"a\nb\nc\n", 2), b"a\nb\n");
        assert_eq!(head_lines(b"a\nb", 2), b"a\nb");
        assert_eq!(head_lines(b"a\n", 60), b"a\n");
    }
}
