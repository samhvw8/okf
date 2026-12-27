//! Pre-publish DLP, secret, workstation-path, and air-gap link scanner (`okf sanitize`).
//!
//! Scans both raw text and a shadow-normalized view (stripping zero-width, bidi, Unicode tag
//! characters, and HTML comments while preserving newlines for exact line numbers). Raw secrets
//! are always redacted before appearing in any diagnostic output.

use crate::bundle::{LoadOpts, load_with, percent_decode};
use crate::graph;
use anyhow::Result;
use regex::Regex;
use serde_json::json;
use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;
use walkdir::WalkDir;

const SYNTHETIC_USERS: &[&str] = &[
    "user", "example", "alice", "bob", "your-user", "username", "runner", "ubuntu", "vscode", "dev",
];

static SECRET_RULES: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    vec![
        ("aws-access-key", Regex::new(r"\bAKIA[0-9A-Z]{16}\b").unwrap()),
        ("github-token", Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9_]{20,}|github_pat_[A-Za-z0-9_]{20,})\b").unwrap()),
        ("api-secret-key", Regex::new(r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}\b").unwrap()),
        ("google-api-key", Regex::new(r"\bAIza[0-9A-Za-z_-]{35}\b").unwrap()),
        ("slack-token", Regex::new(r"\bxox[baprs]-[0-9A-Za-z-]{10,}\b").unwrap()),
        ("private-key-pem", Regex::new(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----").unwrap()),
        ("bearer-jwt", Regex::new(r"\bBearer\s+eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b").unwrap()),
    ]
});

static UNIX_HOME_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/(?:Users|home)/([A-Za-z0-9._-]+)/").unwrap());
static WIN_HOME_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z]:\\Users\\([A-Za-z0-9._-]+)\\").unwrap());
static FILE_URI_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bfile:///").unwrap());
static MD_LINK_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\[[^\]]*\]\(([^)\s#"]+)(?:#[^)\s"]*)?(?:\s+"[^"]*")?\)"#).unwrap());

/// Strip zero-width, bidi, Unicode tag characters, and HTML comments (preserving newlines).
pub fn normalize_shadow_view(text: &str) -> String {
    let mut no_invisible = String::with_capacity(text.len());
    for c in text.chars() {
        let code = c as u32;
        let invisible = (0x200B..=0x200F).contains(&code)
            || code == 0xFEFF
            || code == 0x2060
            || code == 0x00AD
            || (0x202A..=0x202E).contains(&code)
            || (0x2066..=0x2069).contains(&code)
            || (0xE0000..=0xE007F).contains(&code);
        if !invisible {
            no_invisible.push(c);
        }
    }
    // Linear HTML comment strip preserving '\n' so line numbers match original file.
    let bytes = no_invisible.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"<!--") {
            if let Some(end_off) = no_invisible[i + 4..].find("-->") {
                let inner = &no_invisible[i + 4..i + 4 + end_off];
                for ch in inner.chars() {
                    if ch == '\n' {
                        out.push('\n');
                    }
                }
                i = i + 4 + end_off + 3;
                continue;
            }
            // Unclosed comment: preserve newlines only to end.
            for ch in no_invisible[i + 4..].chars() {
                if ch == '\n' {
                    out.push('\n');
                }
            }
            break;
        }
        let ch = no_invisible[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_secret(raw: &str) -> String {
    let head: String = raw.chars().take(4).collect();
    format!("{head}***")
}

fn link_escapes_bundle(from_rel: &str, target: &str) -> bool {
    if target.starts_with('/') {
        return target.starts_with("/Users/") || target.starts_with("/home/");
    }
    let mut depth: isize = match from_rel.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').filter(|s| !s.is_empty()).count() as isize,
        None => 0,
    };
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                depth -= 1;
                if depth < 0 {
                    return true;
                }
            }
            _ => depth += 1,
        }
    }
    false
}

fn scan_text(
    rel: &str,
    text: &str,
    check_links: bool,
    findings: &mut BTreeSet<(String, usize, &'static str, String)>,
) {
    let is_raw_file = rel.to_ascii_lowercase().starts_with("raw/");
    for (idx, line) in text.lines().enumerate() {
        let lineno = idx + 1;
        for (rule, re) in SECRET_RULES.iter() {
            for m in re.find_iter(line) {
                findings.insert((
                    rel.to_string(),
                    lineno,
                    "secret",
                    format!("{rule}: {}", redact_secret(m.as_str())),
                ));
            }
        }
        for cap in UNIX_HOME_RE.captures_iter(line) {
            let user = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            if !SYNTHETIC_USERS.iter().any(|u| u.eq_ignore_ascii_case(user)) {
                findings.insert((
                    rel.to_string(),
                    lineno,
                    "workstation-path",
                    format!("local home path: {}", cap.get(0).unwrap().as_str()),
                ));
            }
        }
        for cap in WIN_HOME_RE.captures_iter(line) {
            let user = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            if !SYNTHETIC_USERS.iter().any(|u| u.eq_ignore_ascii_case(user)) {
                findings.insert((
                    rel.to_string(),
                    lineno,
                    "workstation-path",
                    format!("local Windows path: {}", cap.get(0).unwrap().as_str()),
                ));
            }
        }
        if FILE_URI_RE.is_match(line) {
            findings.insert((
                rel.to_string(),
                lineno,
                "workstation-path",
                "file:/// URI".to_string(),
            ));
        }
        if check_links {
            for cap in MD_LINK_RE.captures_iter(line) {
                let raw_t = cap.get(1).map(|m| m.as_str()).unwrap_or("");
                if raw_t.contains("://") || raw_t.starts_with("mailto:") {
                    continue;
                }
                let decoded = percent_decode(raw_t);
                if link_escapes_bundle(rel, &decoded) {
                    findings.insert((
                        rel.to_string(),
                        lineno,
                        "airgap-link",
                        format!("link escapes bundle root: {raw_t}"),
                    ));
                    continue;
                }
                if !is_raw_file {
                    let resolved = crate::bundle::resolve_link(rel, &decoded);
                    if resolved.to_ascii_lowercase().starts_with("raw/") {
                        findings.insert((
                            rel.to_string(),
                            lineno,
                            "airgap-link",
                            format!("compiled concept links into private raw/: {raw_t}"),
                        ));
                    }
                }
            }
        }
    }
}

pub fn run(bundle_root: &Path, strict: bool, as_json: bool, include_all: bool, out: &mut Vec<u8>) -> Result<i32> {
    let canon_root = std::fs::canonicalize(bundle_root)?;
    let mut findings: BTreeSet<(String, usize, &'static str, String)> = BTreeSet::new();
    let mut files_scanned = 0usize;

    let ignored_set: BTreeSet<String> = if !include_all {
        load_with(&canon_root, LoadOpts { ignore: true, count_ignored: false })?
            .docs
            .into_iter()
            .map(|d| d.rel)
            .collect()
    } else {
        BTreeSet::new()
    };

    for entry in WalkDir::new(&canon_root).follow_links(false).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() && !entry.file_type().is_symlink() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let Ok(rel_p) = path.strip_prefix(&canon_root) else { continue };
        let rel = rel_p.to_string_lossy().replace('\\', "/");
        if rel.split('/').any(|s| s.starts_with('.') || s == ".okfcache") {
            continue;
        }
        if !include_all && !ignored_set.is_empty() && !ignored_set.contains(&rel) {
            continue;
        }
        if entry.file_type().is_symlink() {
            if let Ok(target) = std::fs::canonicalize(path) {
                if !target.starts_with(&canon_root) {
                    findings.insert((
                        rel,
                        1,
                        "airgap-link",
                        "symlink points outside bundle root".to_string(),
                    ));
                }
            }
            continue;
        }
        let Ok(raw_text) = std::fs::read_to_string(path) else { continue };
        files_scanned += 1;
        scan_text(&rel, &raw_text, true, &mut findings);
        let shadow = normalize_shadow_view(&raw_text);
        if shadow != raw_text {
            scan_text(&rel, &shadow, false, &mut findings);
        }
    }

    if strict {
        let b = load_with(&canon_root, LoadOpts { ignore: !include_all, count_ignored: false })?;
        let audit = graph::audit(&b, false);
        for w in audit.wanted_pages {
            for src in w.sources {
                findings.insert((
                    src,
                    1,
                    "broken-link",
                    format!("target not found: {}", w.target),
                ));
            }
        }
    }

    let passed = findings.is_empty();
    if as_json {
        let vs: Vec<_> = findings
            .iter()
            .map(|(file, line, cat, detail)| {
                json!({
                    "file": file,
                    "line": line,
                    "category": cat,
                    "detail": detail,
                })
            })
            .collect();
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&json!({
                "passed": passed,
                "strict": strict,
                "files_scanned": files_scanned,
                "violation_count": vs.len(),
                "violations": vs,
            }))?
        )?;
    } else if passed {
        writeln!(
            out,
            "Sanitize passed: {files_scanned} file(s) scanned, 0 violations{}.",
            if strict { " (strict)" } else { "" }
        )?;
    } else {
        writeln!(
            out,
            "Sanitize FAILED: {} violation(s) across {files_scanned} file(s):",
            findings.len()
        )?;
        for (file, line, cat, detail) in &findings {
            writeln!(out, "  {file}:{line}  [{cat}]  {detail}")?;
        }
    }
    Ok(if passed { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_view_strips_zero_width_and_comments_preserving_newlines() {
        let s = "gh\u{200b}p_12345\n<!--\nhidden\n-->ok\u{feff}done";
        let sh = normalize_shadow_view(s);
        assert_eq!(sh, "ghp_12345\n\n\nokdone");
        assert_eq!(sh.lines().count(), s.lines().count());
    }

    #[test]
    fn redact_never_exposes_full_token() {
        let tok = format!("{}{}", "AKIA", "IOSFODNN7EXAMPLE");
        let r = redact_secret(&tok);
        assert_eq!(r, "AKIA***");
        assert!(!r.contains("IOSFODNN7"));
    }
}
