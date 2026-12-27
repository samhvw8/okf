//! `okf index`: generate and check per-folder `index.md` listings inside a marked block.

use crate::bundle;
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub const MARK_START: &str = "<!-- okf:index -->";
pub const MARK_END: &str = "<!-- /okf:index -->";

const DATED_FOLDERS: &[&str] = &[
    "decisions",
    "adr",
    "results",
    "benchmarks",
    "incidents",
    "releases",
    "research",
];

#[derive(Debug, Clone)]
struct ConceptEntry {
    file_name: String,
    title: String,
    description: String,
    iso_date: Option<String>,
    /// HH:MM of the event, when the concept's dated field carries one for the same day.
    iso_time: Option<String>,
    deprecated: bool,
}

/// Extract leading `YYYY-MM-DD` or `YYYY-MM` from a filename, if present.
fn filename_date(name: &str) -> Option<String> {
    let b = name.as_bytes();
    if b.len() >= 10
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[4] == b'-'
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[7] == b'-'
        && b[8..10].iter().all(|c| c.is_ascii_digit())
    {
        return Some(name[0..10].to_string());
    }
    if b.len() >= 7
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[4] == b'-'
        && b[5..7].iter().all(|c| c.is_ascii_digit())
    {
        return Some(name[0..7].to_string());
    }
    None
}

fn humanize_name(name: &str) -> String {
    let stem = name.strip_suffix(".md").unwrap_or(name);
    let mut out = String::new();
    for (i, part) in stem.split(['-', '_']).filter(|s| !s.is_empty()).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            if i == 0 {
                out.extend(first.to_uppercase());
            } else {
                out.push(first);
            }
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        "Index".to_string()
    } else {
        out
    }
}

/// Dates two or more dated entries share: those entries show their time (`YYYY-MM-DDTHH:MM`).
fn shared_dates(entries: &[ConceptEntry]) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut shared = BTreeSet::new();
    for d in entries.iter().filter_map(|e| e.iso_date.clone()) {
        if !seen.insert(d.clone()) {
            shared.insert(d);
        }
    }
    shared
}

fn by_newest(a: &ConceptEntry, b: &ConceptEntry) -> std::cmp::Ordering {
    b.iso_date.cmp(&a.iso_date).then_with(|| b.iso_time.cmp(&a.iso_time)).then_with(|| b.file_name.cmp(&a.file_name))
}

fn format_entry(e: &ConceptEntry, shared: &BTreeSet<String>) -> String {
    let mut desc = e.description.trim().to_string();
    let stamp = match (&e.iso_date, &e.iso_time) {
        (Some(d), Some(t)) if shared.contains(d) => Some(format!("{d}T{t}")),
        (d, _) => d.clone(),
    };
    if let Some(date) = &stamp {
        // Avoid duplicating leading ISO date if description already starts with it.
        if !desc.starts_with(date.as_str()) {
            let tag = if e.deprecated {
                format!("{date} (deprecated)")
            } else {
                date.clone()
            };
            if desc.is_empty() {
                desc = tag;
            } else {
                desc = format!("{tag}: {desc}");
            }
        }
    }
    let target = bundle::percent_encode_path(&e.file_name);
    if desc.is_empty() {
        format!("* [{}]({target})", e.title)
    } else {
        format!("* [{}]({target}) - {desc}", e.title)
    }
}

/// Collect all non-hidden directories inside `bundle_root` that contain concepts
/// (directly or in descendants), along with their direct concept entries and child dirs.
fn scan_bundle(bundle_root: &Path) -> Result<(BTreeMap<PathBuf, Vec<ConceptEntry>>, BTreeMap<PathBuf, Vec<String>>)> {
    let mut concepts_by_dir: BTreeMap<PathBuf, Vec<ConceptEntry>> = BTreeMap::new();
    let mut subdirs_with_concepts: BTreeSet<PathBuf> = BTreeSet::new();

    for entry in WalkDir::new(bundle_root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            let name = e.file_name().to_string_lossy();
            if name.starts_with('.') {
                return false;
            }
            if e.depth() == 1 && e.file_type().is_dir() && name.eq_ignore_ascii_case("raw") {
                return false;
            }
            true
        })
    {
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("md") {
            continue;
        }
        let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if fname == "index.md" || fname == "log.md" {
            continue;
        }
        let Some(parent) = path.parent() else { continue };
        let rel_dir = parent.strip_prefix(bundle_root).unwrap_or(Path::new("")).to_path_buf();
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let rel_file = path
            .strip_prefix(bundle_root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let doc = bundle::parse_doc_no_links(rel_file, &text);

        let folder_name = rel_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let fn_date = filename_date(fname);
        let iso_date = if fn_date.is_some() {
            fn_date
        } else if DATED_FOLDERS.contains(&folder_name.as_str()) && !doc.meta.date.is_empty() {
            Some(doc.meta.date.clone())
        } else {
            None
        };
        let iso_time = (iso_date.as_deref() == Some(doc.meta.date.as_str()) && !doc.meta.time.is_empty())
            .then(|| doc.meta.time.clone());

        let title = if doc.meta.title.trim().is_empty() {
            humanize_name(fname)
        } else {
            doc.meta.title.trim().to_string()
        };
        let deprecated = doc.meta.status.eq_ignore_ascii_case("deprecated")
            || doc.meta.status.eq_ignore_ascii_case("superseded");

        concepts_by_dir.entry(rel_dir.clone()).or_default().push(ConceptEntry {
            file_name: fname.to_string(),
            title,
            description: doc.meta.description.trim().to_string(),
            iso_date,
            iso_time,
            deprecated,
        });

        // Mark this dir and all its ancestors as having concepts.
        let mut cur = rel_dir.as_path();
        loop {
            subdirs_with_concepts.insert(cur.to_path_buf());
            match cur.parent() {
                Some(p) if cur != Path::new("") => cur = p,
                _ => break,
            }
        }
    }

    let mut children_by_dir: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for dir in &subdirs_with_concepts {
        if dir == Path::new("") {
            continue;
        }
        if let Some(parent) = dir.parent() {
            if let Some(name) = dir.file_name().and_then(|s| s.to_str()) {
                children_by_dir
                    .entry(parent.to_path_buf())
                    .or_default()
                    .push(name.to_string());
            }
        }
        concepts_by_dir.entry(dir.clone()).or_default();
    }
    if !subdirs_with_concepts.is_empty() {
        concepts_by_dir.entry(PathBuf::new()).or_default();
    }
    for kids in children_by_dir.values_mut() {
        kids.sort();
        kids.dedup();
    }
    Ok((concepts_by_dir, children_by_dir))
}

fn render_block(entries: &mut [ConceptEntry], child_dirs: &[String]) -> String {
    let mut dated: Vec<&ConceptEntry> = Vec::new();
    let mut undated: Vec<&ConceptEntry> = Vec::new();
    for e in entries.iter() {
        if e.iso_date.is_some() {
            dated.push(e);
        } else {
            undated.push(e);
        }
    }
    // Dated concepts: newest first (date, then time when both have one, then filename descending).
    let shared = shared_dates(entries);
    dated.sort_by(|a, b| by_newest(a, b));
    // Undated concepts: alphabetical by filename.
    undated.sort_by(|a, b| a.file_name.cmp(&b.file_name));

    let mut lines = Vec::new();
    lines.push(MARK_START.to_string());
    for e in dated {
        lines.push(format_entry(e, &shared));
    }
    for e in undated {
        lines.push(format_entry(e, &shared));
    }
    for sub in child_dirs {
        let enc = bundle::percent_encode_path(sub);
        lines.push(format!("* [{}]({enc}/index.md)", humanize_name(sub)));
    }
    lines.push(MARK_END.to_string());
    lines.join("\n")
}

/// Splice `block` into `existing` between `MARK_START` and `MARK_END`, leaving all
/// hand-written text outside the markers untouched.
fn splice_marked_block(existing: &str, block: &str) -> String {
    if let (Some(start), Some(end_rel)) = (existing.find(MARK_START), existing.find(MARK_END)) {
        if end_rel >= start {
            let after_end = end_rel + MARK_END.len();
            let mut out = String::with_capacity(existing.len() + block.len());
            out.push_str(&existing[..start]);
            out.push_str(block);
            out.push_str(&existing[after_end..]);
            if !out.ends_with('\n') {
                out.push('\n');
            }
            return out;
        }
    }
    let trimmed = existing.trim_end_matches('\n');
    if trimmed.is_empty() {
        format!("{block}\n")
    } else {
        format!("{trimmed}\n\n{block}\n")
    }
}

/// Generate/update each folder's `index.md` inside `bundle_root`. Returns the count of updated files.
/// Update each folder's index.md.
///
/// A folder index that already carries the `<!-- okf:index -->` markers gets the
/// generated block replaced. A hand-written index without markers is never given a
/// second copy of its list: only concepts and sub-folders it does not link yet are
/// added, as plain lines at its end. `adopt` instead appends the full marked block
/// to an unmarked index, for an owner who wants the list generated from now on.
pub fn generate(bundle_root: &Path, adopt: bool) -> Result<Vec<PathBuf>> {
    let (mut concepts_by_dir, children_by_dir) = scan_bundle(bundle_root)?;
    let mut updated = Vec::new();

    for (rel_dir, entries) in &mut concepts_by_dir {
        let child_dirs = children_by_dir.get(rel_dir).map(|v| v.as_slice()).unwrap_or(&[]);
        if entries.is_empty() && child_dirs.is_empty() {
            continue;
        }
        let block = render_block(entries, child_dirs);
        let index_path = if rel_dir.as_os_str().is_empty() {
            bundle_root.join("index.md")
        } else {
            bundle_root.join(rel_dir).join("index.md")
        };

        let new_content = if index_path.is_file() {
            let existing = std::fs::read_to_string(&index_path)?;
            if existing.contains(MARK_START) || adopt {
                splice_marked_block(&existing, &block)
            } else {
                let dir_rel = rel_dir.to_string_lossy().replace('\\', "/");
                append_missing(&existing, &dir_rel, entries, child_dirs)
            }
        } else {
            let heading = if rel_dir.as_os_str().is_empty() {
                "Index".to_string()
            } else {
                let name = rel_dir.file_name().and_then(|s| s.to_str()).unwrap_or("Index");
                humanize_name(name)
            };
            format!("# {heading}\n\n{block}\n")
        };

        let unchanged = index_path
            .is_file()
            .then(|| std::fs::read_to_string(&index_path).ok())
            .flatten()
            .is_some_and(|old| old == new_content);
        if !unchanged {
            let tmp = index_path.with_file_name(".index.md.tmp");
            std::fs::write(&tmp, &new_content)?;
            std::fs::rename(&tmp, &index_path)?;
            updated.push(index_path);
        }
    }
    Ok(updated)
}

/// Extract markdown link targets `(...md)` from an index.md text, normalized relative to `dir_rel`.
fn linked_targets(index_text: &str, dir_rel: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let bytes = index_text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b']' && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
            if let Some(close) = index_text[i + 2..].find(')') {
                let raw = index_text[i + 2..i + 2 + close].trim();
                let target = raw.split('#').next().unwrap_or("").trim();
                let target = target.trim_matches(|c| c == '<' || c == '>');
                let decoded = bundle::percent_decode(target);
                let target = decoded.as_str();
                if target.ends_with(".md") && !target.contains("://") {
                    let norm = if let Some(abs) = target.strip_prefix('/') {
                        abs.strip_prefix(".okf/").unwrap_or(abs).to_string()
                    } else if let Some(stripped) = target.strip_prefix("./") {
                        if dir_rel.is_empty() {
                            stripped.to_string()
                        } else {
                            format!("{dir_rel}/{stripped}")
                        }
                    } else if dir_rel.is_empty() {
                        target.strip_prefix(".okf/").unwrap_or(target).to_string()
                    } else {
                        format!("{dir_rel}/{target}")
                    };
                    out.insert(norm);
                }
                i = i + 2 + close + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Return sorted bundle-relative paths of concepts missing from their folder's `index.md`
/// (or from the root `index.md` when their folder has no `index.md`).
pub fn missing_from_index(bundle_root: &Path) -> Vec<String> {
    let Ok((concepts_by_dir, _)) = scan_bundle(bundle_root) else {
        return Vec::new();
    };
    let root_index_links = std::fs::read_to_string(bundle_root.join("index.md"))
        .map(|t| linked_targets(&t, ""))
        .unwrap_or_default();

    let mut missing = Vec::new();
    for (rel_dir, entries) in &concepts_by_dir {
        let dir_rel = rel_dir.to_string_lossy().replace('\\', "/");
        let folder_index_path = if dir_rel.is_empty() {
            bundle_root.join("index.md")
        } else {
            bundle_root.join(rel_dir).join("index.md")
        };
        let has_folder_index = !dir_rel.is_empty() && folder_index_path.is_file();
        let folder_links = if has_folder_index {
            std::fs::read_to_string(&folder_index_path)
                .map(|t| linked_targets(&t, &dir_rel))
                .unwrap_or_default()
        } else {
            BTreeSet::new()
        };

        for e in entries {
            let rel_path = if dir_rel.is_empty() {
                e.file_name.clone()
            } else {
                format!("{dir_rel}/{}", e.file_name)
            };
            let indexed = if has_folder_index {
                folder_links.contains(&rel_path)
            } else {
                root_index_links.contains(&rel_path)
            };
            if !indexed {
                missing.push(rel_path);
            }
        }
    }
    missing.sort();
    missing
}

/// The unmarked-index path of `generate`: the existing text plus one line per
/// concept or sub-folder it does not link yet, in the generated order. Unchanged
/// text when nothing is missing.
fn append_missing(existing: &str, dir_rel: &str, entries: &[ConceptEntry], child_dirs: &[String]) -> String {
    let linked = linked_targets(existing, dir_rel);
    let rel = |e: &ConceptEntry| {
        if dir_rel.is_empty() { e.file_name.clone() } else { format!("{dir_rel}/{}", e.file_name) }
    };
    let mut dated: Vec<&ConceptEntry> = Vec::new();
    let mut undated: Vec<&ConceptEntry> = Vec::new();
    for e in entries.iter().filter(|e| !linked.contains(&rel(e))) {
        if e.iso_date.is_some() { dated.push(e) } else { undated.push(e) }
    }
    let shared = shared_dates(entries);
    dated.sort_by(|a, b| by_newest(a, b));
    undated.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    let mut lines: Vec<String> = dated.into_iter().chain(undated).map(|e| format_entry(e, &shared)).collect();
    for sub in child_dirs {
        let enc = bundle::percent_encode_path(sub);
        let linked_dir = [
            format!("]({sub}/"),
            format!("]({sub})"),
            format!("](./{sub}/"),
            format!("](./{sub})"),
            format!("]({enc}/"),
            format!("]({enc})"),
            format!("](./{enc}/"),
            format!("](./{enc})"),
        ]
        .iter()
        .any(|p| existing.contains(p.as_str()));
        if !linked_dir {
            lines.push(format!("* [{}]({enc}/index.md)", humanize_name(sub)));
        }
    }
    if lines.is_empty() {
        return existing.to_string();
    }
    let trimmed = existing.trim_end_matches('\n');
    format!("{trimmed}\n{}\n", lines.join("\n"))
}
