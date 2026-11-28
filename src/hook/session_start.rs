//! okf-docs.sh in Rust: the SessionStart hook. Points the session at the project's
//! OKF bundle, or says that none exists yet. Output and exit code match the bash hook.

use super::{dirname, find_git_root, first_object, is_inside_work_tree, jq_text, steps_aside};
use anyhow::Result;
use std::path::Path;

/// The bash hook's MAX_INDEX_LINES.
const MAX_INDEX_LINES: usize = 60;

const NO_BUNDLE: &str = "<okf_docs>
Documentation convention: project knowledge is written as OKF (Open Knowledge Format) bundles. None exists here yet.
- When the task calls for documentation, load the `okf` skill first and follow it. The skill carries the spec: don't write OKF from memory.
- READMEs, changelogs and agent config (CLAUDE.md, SKILL.md, rules) keep their own conventions.
</okf_docs>
";

pub fn run(input: &str, no_step_aside: bool) -> Result<Vec<u8>> {
    let raw = first_object(input).map(|m| jq_text(m.get("cwd"))).unwrap_or_default();
    let start = if raw.is_empty() {
        std::env::current_dir()?.to_string_lossy().into_owned()
    } else {
        raw
    };
    // `cd "$cwd" && pwd -P`: the physical path of a directory, else the raw value.
    let cwd = match std::fs::canonicalize(&start) {
        Ok(p) if p.is_dir() => p.to_string_lossy().into_owned(),
        _ => start,
    };
    let git_root = find_git_root(&cwd);
    if steps_aside(&cwd, git_root.as_deref(), "okf-docs.sh", no_step_aside) {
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
            // The bash walk loops forever on a relative path with no slash. Stop here instead.
            break;
        }
        d = up;
    }

    let mut out = Vec::new();
    if let Some(bundle) = bundle {
        out.extend_from_slice(
            format!(
                "<okf_docs>\nThis project's knowledge lives in an OKF (Open Knowledge Format) bundle: `{bundle}`\n- Before reading, writing or restructuring it, load the `okf` skill and follow it. The skill carries the spec: work from it, not from memory of OKF.\n- Treat the bundle as the project's documentation: consult it when it bears on the task, and update it in the same change as the code it describes.\n"
            )
            .as_bytes(),
        );
        let index = format!("{bundle}/index.md");
        if Path::new(&index).is_file() {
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
