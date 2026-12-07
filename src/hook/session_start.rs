//! `okf hook session-start`: SessionStart hook for Claude Code and agy.
//! Points the session at the project's OKF bundle, steers agents to `okf find`/`okf show`,
//! and records a per-session baseline for `okf hook stop`.
//! With an okf.config.toml it also names the other bundles in the folder's search scope,
//! also when the folder has no bundle of its own (see `scope_lines`).

use super::{
    HookFormat, HookInput, agy_inject_system_message, dirname, find_git_root,
    is_inside_work_tree, record_baseline, steps_aside,
};
use anyhow::Result;
use std::path::{Path, PathBuf};

const MAX_INDEX_LINES: usize = 60;

const NO_BUNDLE: &str = "<okf_docs>
Documentation convention: project knowledge is written as OKF (Open Knowledge Format) bundles. None exists here yet.
- When the task calls for documentation, load the `okf` skill first and follow it. The skill carries the spec: don't write OKF from memory.
- READMEs, changelogs and agent config (CLAUDE.md, SKILL.md, rules) keep their own conventions.
</okf_docs>
";

pub fn run(input: &str, no_step_aside: bool, format: HookFormat) -> Result<Vec<u8>> {
    let hi = HookInput::parse_or_default(input, format);
    let raw = hi.cwd;
    let session_id = hi.session_id;
    // A compaction drops the blocks the prompt hook injected: let it show those concepts again.
    if super::first_object(input).is_some_and(|f| super::field_any(&f, &["source"]) == "compact") {
        super::prompt::forget_session(&session_id);
    }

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

    let scope = crate::config::resolve(Path::new(&cwd));
    // The other bundles okf.config.toml puts in this folder's search scope. Empty with no
    // config, a broken nearest project file, or an own-only set: the output is then unchanged.
    let extra = extra_bundles(&scope, bundle.as_deref());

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
        if !extra.is_empty() {
            out.extend_from_slice(b"- okf.config.toml adds these bundles to this folder's search scope; `okf find` and the prompt hook search them too, and `okf config` prints the scope:\n");
            out.extend_from_slice(scope_lines(&extra).as_bytes());
        }
        if !scope.has_valid_project_file() && scope.children == 0 {
            if let Some(project_dir) = Path::new(&bundle).parent() {
                let unscoped: Vec<_> = crate::config::unscoped_child_bundles(project_dir, Path::new(&bundle))
                    .into_iter()
                    .filter(|(b, _)| !scope.members.iter().any(|m| m.root == *b))
                    .collect();
                if !unscoped.is_empty() {
                    let count = unscoped.len();
                    let max_depth = unscoped.iter().map(|(_, d)| *d).max().unwrap_or(1);
                    let plural = if count == 1 { "" } else { "s" };
                    out.extend_from_slice(
                        format!(
                            "- Note: found {count} child `.okf/` bundle{plural} below this folder (depth up to {max_depth}) not included here; run `okf config init` to set up `okf.config.toml`.\n"
                        )
                        .as_bytes(),
                    );
                }
            }
        }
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
    } else if !extra.is_empty() {
        out.extend_from_slice(b"<okf_docs>\nProject knowledge is written as OKF (Open Knowledge Format) bundles. This folder has no bundle of its own, but okf.config.toml puts these bundles in its search scope (`okf config` prints it):\n");
        out.extend_from_slice(scope_lines(&extra).as_bytes());
        out.extend_from_slice(b"- Use `okf find <query>` to search them and `okf show <path#section>` with a path it prints, before grep or cat. The prompt hook searches them too.\n- okf output is already bounded: do not pipe it to head or tail.\n- When the task calls for documentation, load the `okf` skill (or run `okf guide`) first: work from the spec, not from memory of OKF.\n</okf_docs>\n");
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

/// The bundles of `config::resolve` other than the one session-start found itself, as
/// (reason, canonical root). Only a config in effect adds any: `members` is empty without one.
fn extra_bundles(scope: &crate::config::Scope, own: Option<&str>) -> Vec<(&'static str, PathBuf)> {
    let own = own.map(|o| Path::new(o).canonicalize().unwrap_or_else(|_| PathBuf::from(o)));
    scope
        .members
        .iter()
        .filter(|m| m.reason != crate::config::Reason::Own && Some(&m.root) != own.as_ref())
        .map(|m| (m.reason.as_str(), m.root.clone()))
        .collect()
}

/// One line per bundle: reason, path (`~/...` under the home folder), and the label
/// `okf find` puts on its hits.
fn scope_lines(extra: &[(&'static str, PathBuf)]) -> String {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).and_then(|h| Path::new(&h).canonicalize().ok());
    let mut s = String::new();
    for (reason, root) in extra {
        let shown = match home.as_deref().and_then(|h| root.strip_prefix(h).ok()) {
            Some(rel) => format!("~/{}", rel.display()),
            None => root.display().to_string(),
        };
        s.push_str(&format!("  - {reason} `{shown}` [{}]\n", crate::config::label(root)));
    }
    s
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
