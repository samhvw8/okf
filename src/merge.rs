//! OKF-aware Git 3-way merge driver (`okf merge-driver %O %A %B [--mode auto|log|index]`).
//!
//! Resolves routine concurrent inserts at the top of `log.md` (union by `## YYYY-MM-DD` date
//! heading and bullet identity, respecting deletions vs base) and `index.md` (union of section
//! link bullets by target, respecting deletions vs base). Returns exit code `0` on clean merge
//! (writing atomically to `%A`) or `1` when falling back to Git conflict markers.

use crate::correct::atomic_write;
use anyhow::Result;
use clap::ValueEnum;
use regex::Regex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum MergeMode {
    Auto,
    Log,
    Index,
}

static LOG_DATE_HEADING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^##\s+(?:\[(\d{4}-\d{2}-\d{2})\]|(\d{4}-\d{2}-\d{2}))\s*$").unwrap());
static INDEX_LINK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[*-]\s+\[[^\]]*\]\(([^)\s#]+)(?:#[^)\s]*)?\)").unwrap());

pub fn print_setup_hint(out: &mut Vec<u8>) -> Result<()> {
    writeln!(out, "# Add to .gitattributes:")?;
    writeln!(out, ".okf/log.md merge=okf")?;
    writeln!(out, ".okf/**/index.md merge=okf")?;
    writeln!(out, ".okf/index.md merge=okf")?;
    writeln!(out)?;
    writeln!(out, "# Configure git locally:")?;
    writeln!(out, "git config merge.okf.name \"OKF-aware merge driver\"")?;
    writeln!(out, "git config merge.okf.driver \"okf merge-driver %O %A %B --path %P\"")?;
    Ok(())
}

fn bullet_id(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn detect_mode(ours: &str, theirs: &str, path_hint: Option<&str>) -> Option<MergeMode> {
    if let Some(p) = path_hint {
        let leaf = p.rsplit('/').next().unwrap_or(p).to_ascii_lowercase();
        if leaf == "log.md" {
            return Some(MergeMode::Log);
        }
        if leaf == "index.md" {
            return Some(MergeMode::Index);
        }
    }
    let has_log_dates = |t: &str| t.lines().any(|l| LOG_DATE_HEADING_RE.is_match(l));
    if has_log_dates(ours) || has_log_dates(theirs) {
        return Some(MergeMode::Log);
    }
    let link_lines = |t: &str| t.lines().filter(|l| INDEX_LINK_RE.is_match(l.trim_start())).count();
    if link_lines(ours) >= 1 || link_lines(theirs) >= 1 {
        return Some(MergeMode::Index);
    }
    None
}

struct ParsedLog {
    preamble: String,
    sections: BTreeMap<String, Vec<String>>,
}

fn parse_log(raw: &str) -> Option<ParsedLog> {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut preamble_lines: Vec<&str> = Vec::new();
    let mut sections: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current_date: Option<String> = None;
    let mut fence: Option<(char, usize)> = None;

    for line in text.lines() {
        let t = line.trim_start();
        if let Some((fc, flen)) = fence {
            let run = t.bytes().take_while(|&b| b == fc as u8).count();
            if run >= flen && t[run..].trim().is_empty() {
                fence = None;
            }
            match &current_date {
                Some(d) => sections.entry(d.clone()).or_default().push(line.to_string()),
                None => preamble_lines.push(line),
            }
            continue;
        }
        if t.starts_with("```") {
            let run = t.bytes().take_while(|&b| b == b'`').count();
            if !t[run..].contains('`') {
                fence = Some(('`', run));
            }
        } else if t.starts_with("~~~") {
            fence = Some(('~', t.bytes().take_while(|&b| b == b'~').count()));
        }
        if fence.is_none() && line.starts_with("## ") {
            if let Some(cap) = LOG_DATE_HEADING_RE.captures(line) {
                let d = cap.get(1).or_else(|| cap.get(2)).unwrap().as_str().to_string();
                current_date = Some(d.clone());
                sections.entry(d).or_default();
                continue;
            }
            // Non-ISO heading outside code fence: fall back to git conflict markers.
            return None;
        }
        match &current_date {
            Some(d) => {
                if !line.trim().is_empty() {
                    sections.entry(d.clone()).or_default().push(line.to_string());
                }
            }
            None => preamble_lines.push(line),
        }
    }
    while preamble_lines.last().is_some_and(|l| l.trim().is_empty()) {
        preamble_lines.pop();
    }
    Some(ParsedLog {
        preamble: preamble_lines.join("\n"),
        sections,
    })
}

pub fn merge_log(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let bom = if ours.starts_with('\u{feff}') { "\u{feff}" } else { "" };
    let b = parse_log(base)?;
    let o = parse_log(ours)?;
    let t = parse_log(theirs)?;

    let preamble = if o.preamble == t.preamble || t.preamble == b.preamble {
        o.preamble
    } else if o.preamble == b.preamble {
        t.preamble
    } else {
        return None;
    };

    let mut all_dates: Vec<String> = b
        .sections
        .keys()
        .chain(o.sections.keys())
        .chain(t.sections.keys())
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    // Newest date first.
    all_dates.sort_by(|x, y| y.cmp(x));

    let mut merged_sections: Vec<(String, Vec<String>)> = Vec::new();
    for d in all_dates {
        let base_lines = b.sections.get(&d).map(Vec::as_slice).unwrap_or(&[]);
        let ours_lines = o.sections.get(&d).map(Vec::as_slice).unwrap_or(&[]);
        let theirs_lines = t.sections.get(&d).map(Vec::as_slice).unwrap_or(&[]);

        let base_ids: HashSet<String> = base_lines.iter().map(|l| bullet_id(l)).collect();
        let ours_ids: HashSet<String> = ours_lines.iter().map(|l| bullet_id(l)).collect();
        let theirs_ids: HashSet<String> = theirs_lines.iter().map(|l| bullet_id(l)).collect();

        let mut seen: HashSet<String> = HashSet::new();
        let mut out_lines: Vec<String> = Vec::new();
        for line in ours_lines.iter().chain(theirs_lines.iter()) {
            let id = bullet_id(line);
            if id.is_empty() || seen.contains(&id) {
                continue;
            }
            // Deleted on either side relative to base.
            if base_ids.contains(&id) && (!ours_ids.contains(&id) || !theirs_ids.contains(&id)) {
                continue;
            }
            seen.insert(id);
            out_lines.push(line.clone());
        }
        if !out_lines.is_empty() {
            merged_sections.push((d, out_lines));
        }
    }

    let mut out = String::from(bom);
    if !preamble.is_empty() {
        out.push_str(&preamble);
        out.push('\n');
    }
    for (d, lines) in merged_sections {
        if !out.is_empty() && !out.ends_with("\n\n") && out != bom {
            out.push('\n');
        }
        out.push_str(&format!("## {d}\n"));
        for l in lines {
            out.push_str(&l);
            out.push('\n');
        }
    }
    Some(out)
}

#[derive(Clone)]
struct IndexSection {
    heading: String,
    prose: Vec<String>,
    /// Ordered (target_key, full_line).
    links: Vec<(String, String)>,
}

fn parse_index_body(body: &str) -> Vec<IndexSection> {
    let mut sections: Vec<IndexSection> = Vec::new();
    let mut cur = IndexSection {
        heading: String::new(),
        prose: Vec::new(),
        links: Vec::new(),
    };
    let mut has_cur = false;
    for line in body.lines() {
        if line.starts_with('#') {
            if has_cur {
                sections.push(cur);
            }
            cur = IndexSection {
                heading: line.to_string(),
                prose: Vec::new(),
                links: Vec::new(),
            };
            has_cur = true;
            continue;
        }
        has_cur = true;
        let t = line.trim_start();
        if let Some(cap) = INDEX_LINK_RE.captures(t) {
            let key = cap.get(1).unwrap().as_str().to_string();
            cur.links.push((key, line.to_string()));
        } else {
            cur.prose.push(line.to_string());
        }
    }
    if has_cur {
        sections.push(cur);
    }
    sections
}

fn trim_blank_edges(lines: &[String]) -> Vec<String> {
    let mut s = 0;
    let mut e = lines.len();
    while s < e && lines[s].trim().is_empty() {
        s += 1;
    }
    while e > s && lines[e - 1].trim().is_empty() {
        e -= 1;
    }
    lines[s..e].to_vec()
}

pub fn merge_index(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let (bom, o_rest) = match ours.strip_prefix('\u{feff}') {
        Some(r) => ("\u{feff}", r),
        None => ("", ours),
    };
    let b_rest = base.strip_prefix('\u{feff}').unwrap_or(base);
    let t_rest = theirs.strip_prefix('\u{feff}').unwrap_or(theirs);

    let (b_fm, b_body) = crate::validate::split_frontmatter(b_rest);
    let (o_fm, o_body) = crate::validate::split_frontmatter(o_rest);
    let (t_fm, t_body) = crate::validate::split_frontmatter(t_rest);

    let fm = if o_fm == t_fm || t_fm == b_fm {
        o_fm
    } else if o_fm == b_fm {
        t_fm
    } else {
        return None;
    };

    let b_secs = parse_index_body(&b_body);
    let o_secs = parse_index_body(&o_body);
    let t_secs = parse_index_body(&t_body);

    let b_map: HashMap<&str, &IndexSection> = b_secs.iter().map(|s| (s.heading.as_str(), s)).collect();
    let o_map: HashMap<&str, &IndexSection> = o_secs.iter().map(|s| (s.heading.as_str(), s)).collect();
    let t_map: HashMap<&str, &IndexSection> = t_secs.iter().map(|s| (s.heading.as_str(), s)).collect();

    let mut order: Vec<String> = Vec::new();
    let mut seen_h: HashSet<String> = HashSet::new();
    for s in o_secs.iter().chain(t_secs.iter()) {
        if seen_h.insert(s.heading.clone()) {
            order.push(s.heading.clone());
        }
    }

    let mut out_secs: Vec<IndexSection> = Vec::new();
    for h in order {
        let bs = b_map.get(h.as_str()).copied();
        let os = o_map.get(h.as_str()).copied();
        let ts = t_map.get(h.as_str()).copied();

        let sec_eq = |a: &IndexSection, c: &IndexSection| {
            trim_blank_edges(&a.prose) == trim_blank_edges(&c.prose) && a.links == c.links
        };

        let (o_cur, t_cur) = match (bs, os, ts) {
            (Some(bv), Some(ov), None) => {
                if sec_eq(bv, ov) {
                    continue; // Deleted cleanly on theirs.
                }
                return None; // Modify vs delete.
            }
            (Some(bv), None, Some(tv)) => {
                if sec_eq(bv, tv) {
                    continue; // Deleted cleanly on ours.
                }
                return None; // Delete vs modify.
            }
            (None, Some(ov), None) => {
                out_secs.push(ov.clone());
                continue;
            }
            (None, None, Some(tv)) => {
                out_secs.push(tv.clone());
                continue;
            }
            (_, Some(ov), Some(tv)) => (ov, tv),
            (_, None, None) => continue,
        };

        let b_prose = bs.map(|x| trim_blank_edges(&x.prose)).unwrap_or_default();
        let o_prose = trim_blank_edges(&o_cur.prose);
        let t_prose = trim_blank_edges(&t_cur.prose);
        let prose = if o_prose == t_prose || t_prose == b_prose {
            o_prose
        } else if o_prose == b_prose {
            t_prose
        } else {
            return None;
        };

        let b_links: HashMap<&str, &str> = bs
            .map(|x| x.links.iter().map(|(k, l)| (k.as_str(), l.as_str())).collect())
            .unwrap_or_default();
        let o_links: HashMap<&str, &str> = o_cur.links.iter().map(|(k, l)| (k.as_str(), l.as_str())).collect();
        let t_links: HashMap<&str, &str> = t_cur.links.iter().map(|(k, l)| (k.as_str(), l.as_str())).collect();

        let mut merged_links: Vec<(String, String)> = Vec::new();
        let mut seen_k: HashSet<String> = HashSet::new();
        for (k, _) in o_cur.links.iter().chain(t_cur.links.iter()) {
            if !seen_k.insert(k.clone()) {
                continue;
            }
            let bv = b_links.get(k.as_str()).copied();
            let ov = o_links.get(k.as_str()).copied();
            let tv = t_links.get(k.as_str()).copied();
            let chosen = match (bv, ov, tv) {
                (Some(_), Some(_), None) | (Some(_), None, Some(_)) => continue,
                (None, Some(l), None) | (None, None, Some(l)) => l,
                (_, Some(ol), Some(tl)) if ol == tl => ol,
                (Some(bl), Some(ol), Some(tl)) if tl == bl => ol,
                (Some(bl), Some(ol), Some(tl)) if ol == bl => tl,
                _ => return None, // Conflicting edit on same link entry.
            };
            merged_links.push((k.clone(), chosen.to_string()));
        }
        out_secs.push(IndexSection {
            heading: h,
            prose,
            links: merged_links,
        });
    }

    let mut out = String::from(bom);
    if let Some(f) = fm {
        out.push_str("---\n");
        out.push_str(&f);
        if !f.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("---\n");
    }
    for (idx, s) in out_secs.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if !s.heading.is_empty() {
            out.push_str(&s.heading);
            out.push('\n');
        }
        if !s.prose.is_empty() {
            if !s.heading.is_empty() {
                out.push('\n');
            }
            for p in &s.prose {
                out.push_str(p);
                out.push('\n');
            }
        }
        if !s.links.is_empty() {
            if !s.heading.is_empty() || !s.prose.is_empty() {
                out.push('\n');
            }
            for (_, l) in &s.links {
                out.push_str(l);
                out.push('\n');
            }
        }
    }
    Some(out)
}

/// Run the 3-way merge driver. Writes atomically to `ours` (`%A`) and returns `0` on clean
/// merge, or leaves `ours` unchanged and returns `1` to fall back to Git conflict markers.
pub fn run(base: &Path, ours: &Path, theirs: &Path, mode: MergeMode, path_hint: Option<&str>) -> Result<i32> {
    let b = std::fs::read_to_string(base)?;
    let o = std::fs::read_to_string(ours)?;
    let t = std::fs::read_to_string(theirs)?;
    let eff = match mode {
        MergeMode::Auto => match detect_mode(&o, &t, path_hint) {
            Some(m) => m,
            None => return Ok(1),
        },
        other => other,
    };
    let merged = match eff {
        MergeMode::Log => merge_log(&b, &o, &t),
        MergeMode::Index => merge_index(&b, &o, &t),
        MergeMode::Auto => unreachable!(),
    };
    match merged {
        Some(content) => {
            atomic_write(ours, &content)?;
            Ok(0)
        }
        None => Ok(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_log_unions_same_and_new_dates_and_respects_deletions() {
        let base = "# Log\n\n## 2026-12-01\n* 09:00 **Keep**: stayed\n* 08:00 **Drop**: removed\n";
        let ours = "# Log\n\n## 2026-12-02\n* 10:00 **Ours**: added ours\n\n## 2026-12-01\n* 09:00 **Keep**: stayed\n";
        let theirs = "# Log\n\n## 2026-12-03\n* 11:00 **Theirs**: added theirs\n\n## 2026-12-01\n* 09:00 **Keep**: stayed\n* 08:00 **Drop**: removed\n";
        let m = merge_log(base, ours, theirs).unwrap();
        assert!(m.contains("## 2026-12-03\n* 11:00 **Theirs**: added theirs"), "{m}");
        assert!(m.contains("## 2026-12-02\n* 10:00 **Ours**: added ours"), "{m}");
        assert!(m.contains("## 2026-12-01\n* 09:00 **Keep**: stayed"), "{m}");
        assert!(!m.contains("Drop"), "{m}");
        assert!(m.find("2026-12-03").unwrap() < m.find("2026-12-02").unwrap());
    }

    #[test]
    fn merge_index_unions_links_and_conflicts_on_diverging_same_link() {
        let base = "---\nokf_version: '0.3'\n---\n\n# Docs\n\n* [A](a.md) - old\n";
        let ours = "---\nokf_version: '0.3'\n---\n\n# Docs\n\n* [A](a.md) - old\n* [B](b.md) - ours\n";
        let theirs = "---\nokf_version: '0.3'\n---\n\n# Docs\n\n* [A](a.md) - old\n* [C](c.md) - theirs\n";
        let m = merge_index(base, ours, theirs).unwrap();
        assert!(m.contains("* [B](b.md) - ours") && m.contains("* [C](c.md) - theirs"), "{m}");

        let ours_c = "---\nokf_version: '0.3'\n---\n\n# Docs\n\n* [A](a.md) - ours edit\n";
        let theirs_c = "---\nokf_version: '0.3'\n---\n\n# Docs\n\n* [A](a.md) - theirs edit\n";
        assert!(merge_index(base, ours_c, theirs_c).is_none());
    }
}
