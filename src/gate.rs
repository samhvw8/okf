//! `okf gate`: path-based decision gating, status-edge detection, and log.md retired-name checks.

use crate::bundle::{Bundle, Doc};
use crate::graph::{Role, role};
use anyhow::Result;
use regex::Regex;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Pure-Rust glob matcher supporting `*`, `**`, `?`, and `{a,b}` brace alternation.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let pat = pattern.trim().trim_start_matches("./").trim_start_matches('/');
    let p = path.trim().trim_start_matches("./").trim_start_matches('/');
    for expanded in expand_braces(pat) {
        if glob_match_segments(
            &expanded.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>(),
            &p.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>(),
        ) {
            return true;
        }
    }
    false
}

fn expand_braces(pat: &str) -> Vec<String> {
    let Some(open) = pat.find('{') else {
        return vec![pat.to_string()];
    };
    let Some(rel_close) = pat[open + 1..].find('}') else {
        return vec![pat.to_string()];
    };
    let close = open + 1 + rel_close;
    let prefix = &pat[..open];
    let suffix = &pat[close + 1..];
    let mut out = Vec::new();
    for alt in pat[open + 1..close].split(',') {
        let joined = format!("{prefix}{alt}{suffix}");
        out.extend(expand_braces(&joined));
    }
    out
}

fn glob_match_segments(pat: &[&str], path: &[&str]) -> bool {
    if pat.is_empty() {
        return path.is_empty();
    }
    if pat[0] == "**" {
        if glob_match_segments(&pat[1..], path) {
            return true;
        }
        if !path.is_empty() {
            return glob_match_segments(pat, &path[1..]);
        }
        return false;
    }
    if path.is_empty() {
        return false;
    }
    if wild_match(pat[0], path[0]) {
        glob_match_segments(&pat[1..], &path[1..])
    } else {
        false
    }
}

fn wild_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[derive(Debug, Clone)]
pub struct GateMatch {
    pub doc_rel: String,
    pub title: String,
    pub status: String,
    pub superseded_by: String,
    pub matched_paths: Vec<String>,
    pub matched_globs: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RetiredItem {
    pub name: String,
    pub date: String,
    pub entry: String,
}

#[derive(Debug, Clone)]
pub struct RetiredHit {
    pub name: String,
    pub file: String,
    pub line: usize,
    pub log_date: String,
    pub log_entry: String,
}

#[derive(Debug, Clone)]
pub struct GateReport {
    pub matches: Vec<GateMatch>,
    pub replacements: Vec<(String, String)>, // (superseded_doc, replacement_doc)
    pub unused_globs: Vec<(String, String)>, // (doc_rel, glob)
    pub draft_warnings: Vec<String>,
    pub stale_warnings: Vec<(String, String)>, // (doc_rel, stale_after)
    pub conflicts: Vec<(String, Vec<String>)>, // (path, active_decision_docs)
    pub retired_hits: Vec<RetiredHit>,
}

fn is_stale(stale_after: &str, doc_date: &str, today_ymd: &str) -> bool {
    let s = stale_after.trim();
    if s.is_empty() {
        return false;
    }
    // ISO date YYYY-MM-DD
    if s.len() >= 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-' {
        return &s[..10] < today_ymd;
    }
    // Duration like "90d" relative to doc_date (YYYY-MM-DD)
    if let Some(days_str) = s.strip_suffix('d') {
        if let Ok(days) = days_str.parse::<i64>() {
            if let (Ok(d0), Ok(dt)) = (
                chrono::NaiveDate::parse_from_str(doc_date.get(..10).unwrap_or(""), "%Y-%m-%d"),
                chrono::NaiveDate::parse_from_str(today_ymd, "%Y-%m-%d"),
            ) {
                return (dt - d0).num_days() > days;
            }
        }
    }
    false
}

/// Parse retired/renamed/deprecated identifier names from `log.md`.
pub fn parse_retired_names(log_text: &str) -> Vec<RetiredItem> {
    let bt_re = Regex::new(r"`([A-Za-z_][A-Za-z0-9_./:-]{3,})`").unwrap();
    let arrow_re = Regex::new(r"(?i)\b([A-Za-z_][A-Za-z0-9_.-]{3,})\s*(?:->|→|renamed\s+to|replaced\s+by)\s*").unwrap();
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut date = String::new();
    for line in log_text.lines() {
        if let Some(d) = line.strip_prefix("## ") {
            date = d.trim().to_string();
            continue;
        }
        let t = line.trim();
        let Some(body) = t.strip_prefix("* ").or_else(|| t.strip_prefix("- ")) else {
            continue;
        };
        let low = body.to_lowercase();
        let is_retire = low.starts_with("**removed**")
            || low.starts_with("**renamed**")
            || low.starts_with("**deprecated**")
            || low.starts_with("**retired**")
            || low.contains("removed ")
            || low.contains("renamed ")
            || low.contains("deprecated ")
            || low.contains("retired ");
        if !is_retire {
            continue;
        }
        // For "Renamed: `old` -> `new`", only the FIRST backtick before ->/to is retired.
        let before_arrow = body
            .split("->")
            .next()
            .unwrap_or(body)
            .split('→')
            .next()
            .unwrap_or(body);
        let mut found_any = false;
        for cap in bt_re.captures_iter(before_arrow) {
            let name = cap[1].to_string();
            if seen.insert(name.clone()) {
                out.push(RetiredItem { name, date: date.clone(), entry: body.to_string() });
                found_any = true;
            }
        }
        if !found_any {
            for cap in arrow_re.captures_iter(body) {
                let name = cap[1].to_string();
                if seen.insert(name.clone()) {
                    out.push(RetiredItem { name, date: date.clone(), entry: body.to_string() });
                }
            }
        }
    }
    out
}

fn collect_repo_files(repo_root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    for e in WalkDir::new(repo_root).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        let name = e.file_name().to_string_lossy();
        !matches!(name.as_ref(), ".git" | ".okf" | ".okfcache" | "target" | "node_modules" | ".venv" | "venv")
    }) {
        let Ok(e) = e else { continue };
        if e.file_type().is_file() {
            if let Ok(rel) = e.path().strip_prefix(repo_root) {
                files.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    files
}

fn normalize_input_path(p: &str, repo_root: &Path) -> String {
    let p_norm = p.replace('\\', "/");
    let repo_str = repo_root.to_string_lossy().replace('\\', "/");
    let stripped = p_norm
        .strip_prefix(&format!("{repo_str}/"))
        .unwrap_or(&p_norm)
        .trim_start_matches("./")
        .trim_start_matches('/');
    stripped.to_string()
}

pub fn evaluate(
    bundle: &Bundle,
    repo_root: &Path,
    paths: &[String],
    diff_path: Option<&Path>,
    check_globs: bool,
    today_override: Option<&str>,
) -> Result<GateReport> {
    let today = today_override
        .map(|s| s.to_string())
        .unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string());
    let norm_paths: Vec<String> = paths.iter().map(|p| normalize_input_path(p, repo_root)).collect();

    let mut matches: Vec<GateMatch> = Vec::new();
    let mut replacements: Vec<(String, String)> = Vec::new();
    let mut draft_warnings: Vec<String> = Vec::new();
    let mut stale_warnings: Vec<(String, String)> = Vec::new();
    let mut active_by_path: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut matched_rels: BTreeSet<String> = BTreeSet::new();

    for d in &bundle.docs {
        if d.is_index || d.is_log || d.meta.applies_to.is_empty() {
            continue;
        }
        let mut m_paths = Vec::new();
        let mut m_globs = Vec::new();
        for p in &norm_paths {
            for g in &d.meta.applies_to {
                if glob_match(g, p) {
                    if !m_paths.contains(p) {
                        m_paths.push(p.clone());
                    }
                    if !m_globs.contains(g) {
                        m_globs.push(g.clone());
                    }
                }
            }
        }
        if m_paths.is_empty() {
            continue;
        }
        matched_rels.insert(d.rel.clone());
        let is_sup = d.meta.is_superseded();
        let is_dep = d.meta.status.eq_ignore_ascii_case("deprecated");
        let is_draft = d.meta.status.eq_ignore_ascii_case("draft");

        if is_sup || !d.meta.superseded_by.is_empty() {
            replacements.push((d.rel.clone(), d.meta.superseded_by.clone()));
        }
        if is_draft {
            draft_warnings.push(d.rel.clone());
        }
        if is_stale(&d.meta.stale_after, &d.meta.date, &today) {
            stale_warnings.push((d.rel.clone(), d.meta.stale_after.clone()));
        }

        let r = role(&d.rel, &d.meta.kind, d.is_index);
        if !is_sup && !is_dep && matches!(r, Role::Decision | Role::Architecture) {
            for mp in &m_paths {
                active_by_path.entry(mp.clone()).or_default().push(d.rel.clone());
            }
        }

        matches.push(GateMatch {
            doc_rel: d.rel.clone(),
            title: d.meta.title.clone(),
            status: d.meta.status.clone(),
            superseded_by: d.meta.superseded_by.clone(),
            matched_paths: m_paths,
            matched_globs: m_globs,
        });
    }

    // Pull in replacement docs for any matched superseded decision if not already matched.
    let doc_map: BTreeMap<&str, &Doc> = bundle.docs.iter().map(|d| (d.rel.as_str(), d)).collect();
    for (sup_doc, rep_rel) in &replacements {
        if !rep_rel.is_empty() && !matched_rels.contains(rep_rel) {
            if let Some(rep) = doc_map.get(rep_rel.as_str()) {
                matched_rels.insert(rep.rel.clone());
                matches.push(GateMatch {
                    doc_rel: rep.rel.clone(),
                    title: rep.meta.title.clone(),
                    status: rep.meta.status.clone(),
                    superseded_by: rep.meta.superseded_by.clone(),
                    matched_paths: vec![format!("(replacement for {sup_doc})")],
                    matched_globs: vec![],
                });
            }
        }
    }

    // Conflict detection: 2+ active decisions applying to the same path with overlapping tags
    // (or both Role::Decision) without superseding each other.
    let mut conflicts: Vec<(String, Vec<String>)> = Vec::new();
    for (path, docs) in active_by_path {
        let dec_docs: Vec<String> = docs
            .into_iter()
            .filter(|rel| {
                doc_map
                    .get(rel.as_str())
                    .map(|d| role(&d.rel, &d.meta.kind, d.is_index) == Role::Decision)
                    .unwrap_or(false)
            })
            .collect();
        if dec_docs.len() >= 2 {
            // Check if any pair shares a tag or both have empty tags (same topic)
            let mut has_conflict = false;
            for i in 0..dec_docs.len() {
                for j in (i + 1)..dec_docs.len() {
                    let da = doc_map[dec_docs[i].as_str()];
                    let db = doc_map[dec_docs[j].as_str()];
                    if da.meta.superseded_by == db.rel || db.meta.superseded_by == da.rel {
                        continue;
                    }
                    let ta: BTreeSet<String> = da.meta.tags.iter().map(|t| t.to_lowercase()).collect();
                    let tb: BTreeSet<String> = db.meta.tags.iter().map(|t| t.to_lowercase()).collect();
                    if ta.is_empty() || tb.is_empty() || !ta.is_disjoint(&tb) {
                        has_conflict = true;
                    }
                }
            }
            if has_conflict {
                conflicts.push((path, dec_docs));
            }
        }
    }

    // Unused glob check across repo files
    let mut unused_globs: Vec<(String, String)> = Vec::new();
    if check_globs && repo_root.is_dir() {
        let repo_files = collect_repo_files(repo_root);
        for d in &bundle.docs {
            if d.is_index || d.is_log || d.meta.applies_to.is_empty() {
                continue;
            }
            for g in &d.meta.applies_to {
                if !repo_files.iter().any(|rf| glob_match(g, rf)) {
                    unused_globs.push((d.rel.clone(), g.clone()));
                }
            }
        }
    }

    // Retired-name check from log.md
    let mut retired_hits: Vec<RetiredHit> = Vec::new();
    let log_path = bundle.root.join("log.md");
    if let Ok(log_text) = std::fs::read_to_string(&log_path) {
        let retired = parse_retired_names(&log_text);
        if !retired.is_empty() {
            let compiled: Vec<(&RetiredItem, Regex)> = retired
                .iter()
                .filter_map(|item| {
                    let pat = format!(r"\b{}\b", regex::escape(&item.name));
                    Regex::new(&pat).ok().map(|re| (item, re))
                })
                .collect();

            if let Some(dp) = diff_path {
                let text = if dp == Path::new("-") {
                    let mut s = String::new();
                    std::io::stdin().read_to_string(&mut s)?;
                    s
                } else {
                    std::fs::read_to_string(dp)?
                };
                let is_unified_diff = text.lines().any(|l| l.starts_with("+++ ") || l.starts_with("@@ "));
                let mut cur_file = dp.to_string_lossy().to_string();
                for (idx, line) in text.lines().enumerate() {
                    if let Some(f) = line.strip_prefix("+++ b/").or_else(|| line.strip_prefix("+++ ")) {
                        cur_file = f.trim().to_string();
                        continue;
                    }
                    if is_unified_diff && (!line.starts_with('+') || line.starts_with("+++")) {
                        continue;
                    }
                    for (item, re) in &compiled {
                        if re.is_match(line) {
                            retired_hits.push(RetiredHit {
                                name: item.name.clone(),
                                file: cur_file.clone(),
                                line: idx + 1,
                                log_date: item.date.clone(),
                                log_entry: item.entry.clone(),
                            });
                        }
                    }
                }
            } else {
                for p in &norm_paths {
                    let full = repo_root.join(p);
                    let Ok(text) = std::fs::read_to_string(&full) else { continue };
                    let mut seen_in_file: BTreeSet<String> = BTreeSet::new();
                    for (idx, line) in text.lines().enumerate() {
                        for (item, re) in &compiled {
                            if !seen_in_file.contains(&item.name) && re.is_match(line) {
                                seen_in_file.insert(item.name.clone());
                                retired_hits.push(RetiredHit {
                                    name: item.name.clone(),
                                    file: p.clone(),
                                    line: idx + 1,
                                    log_date: item.date.clone(),
                                    log_entry: item.entry.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(GateReport {
        matches,
        replacements,
        unused_globs,
        draft_warnings,
        stale_warnings,
        conflicts,
        retired_hits,
    })
}

pub fn render(report: &GateReport, as_json: bool) -> String {
    if as_json {
        let v = json!({
            "matches": report.matches.iter().map(|m| json!({
                "doc": m.doc_rel,
                "title": m.title,
                "status": m.status,
                "superseded_by": m.superseded_by,
                "matched_paths": m.matched_paths,
                "matched_globs": m.matched_globs,
            })).collect::<Vec<_>>(),
            "replacements": report.replacements.iter().map(|(a, b)| json!({"superseded": a, "replacement": b})).collect::<Vec<_>>(),
            "unused_globs": report.unused_globs.iter().map(|(d, g)| json!({"doc": d, "glob": g})).collect::<Vec<_>>(),
            "draft_warnings": report.draft_warnings,
            "stale_warnings": report.stale_warnings.iter().map(|(d, s)| json!({"doc": d, "stale_after": s})).collect::<Vec<_>>(),
            "conflicts": report.conflicts.iter().map(|(p, ds)| json!({"path": p, "decisions": ds})).collect::<Vec<_>>(),
            "retired_hits": report.retired_hits.iter().map(|h| json!({
                "name": h.name,
                "file": h.file,
                "line": h.line,
                "log_date": h.log_date,
                "log_entry": h.log_entry,
            })).collect::<Vec<_>>(),
        });
        return format!("{}\n", serde_json::to_string(&v).unwrap());
    }

    let mut out = String::new();
    if report.matches.is_empty() {
        out.push_str("No applies_to rules matched the given paths.\n");
    } else {
        out.push_str("Matched rules (check before editing):\n");
        for m in &report.matches {
            let st = if !m.superseded_by.is_empty() {
                format!(" [superseded -> {}]", m.superseded_by)
            } else if !m.status.is_empty() && !m.status.eq_ignore_ascii_case("stable") {
                format!(" [{}]", m.status)
            } else {
                String::new()
            };
            out.push_str(&format!("  {}  {}{st}\n", m.doc_rel, m.title));
            if !m.matched_paths.is_empty() {
                out.push_str(&format!("    paths: {}\n", m.matched_paths.join(", ")));
            }
        }
    }
    for (sup, rep) in &report.replacements {
        if rep.is_empty() {
            out.push_str(&format!("WARNING superseded: {sup} is marked superseded (no replacement link)\n"));
        } else {
            out.push_str(&format!("WARNING superseded: {sup} is superseded by {rep}\n"));
        }
    }
    for (path, docs) in &report.conflicts {
        out.push_str(&format!(
            "WARNING conflict: {} active decisions apply to {path}: {}\n",
            docs.len(),
            docs.join(", ")
        ));
    }
    for d in &report.draft_warnings {
        out.push_str(&format!("WARNING draft: {d} has status: draft (not yet ratified)\n"));
    }
    for (d, sa) in &report.stale_warnings {
        out.push_str(&format!("WARNING stale: {d} passed stale_after ({sa})\n"));
    }
    for (d, g) in &report.unused_globs {
        out.push_str(&format!("WARNING unused-glob: {d} applies_to {g:?} matches 0 files\n"));
    }
    for h in &report.retired_hits {
        out.push_str(&format!(
            "WARNING retired-name: `{}` used at {}:{} (log.md {}: {})\n",
            h.name, h.file, h.line, h.log_date, h.log_entry
        ));
    }
    out
}

pub fn default_repo_root(bundle_root: &Path) -> PathBuf {
    bundle_root.parent().unwrap_or(bundle_root).to_path_buf()
}
