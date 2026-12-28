//! Two-phase SHA-256 CAS duplicate concept scanner and merger (`okf dedup`).
//!
//! Phase 1 (default / `--out <FILE>`): read-only scan that picks a canonical winner (`keep`)
//! by inbound link count, trust tier, status, and path order, and emits a manifest with
//! `approved: false` and SHA-256 hashes of both files.
//!
//! Phase 2 (`--apply <MANIFEST>`): applies ONLY entries where `approved: true`, verifying
//! SHA-256 hashes before modifying anything, merging `tags` and `aliases` into `keep`,
//! bumping `generated.at`, rewriting inbound markdown links across living notes, removing
//! (or with `--deprecate`, deprecating with `superseded_by`) `drop`, and appending one `log.md`
//! entry.

use crate::bundle::{LoadOpts, TrustTier, load_with, percent_decode, resolve_link};
use crate::correct::{
    DEFAULT_CORRECT_ACTOR, atomic_write, bump_generated_at, is_reserved_name, is_safe_inside,
    relative_link_path, sha256_hex,
};
use crate::graph;
use crate::search::Tokenizer;
use anyhow::{Result, bail};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub struct DedupOpts {
    pub bundle_root: PathBuf,
    pub out_manifest: Option<PathBuf>,
    pub apply_manifest: Option<PathBuf>,
    pub delete: bool,
    pub cross_type: bool,
    pub as_json: bool,
}

fn is_protected_dedup_path(rel: &str) -> bool {
    if crate::bundle::is_raw_rel(rel) || is_reserved_name(rel) {
        return true;
    }
    let parts: Vec<&str> = rel.split(['/', '\\']).collect();
    if parts.iter().any(|p| {
        p.eq_ignore_ascii_case("archive")
            || p.eq_ignore_ascii_case("results")
            || p.eq_ignore_ascii_case("sources")
    }) {
        return true;
    }
    parts
        .last()
        .is_some_and(|l| l.eq_ignore_ascii_case("skill-impact.md"))
}

fn norm_exact(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn doc_title_keys(tok: &Tokenizer, d: &crate::bundle::Doc) -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
    let mut exact = BTreeSet::new();
    let mut title_stems = BTreeSet::new();
    let mut combined_stems = BTreeSet::new();
    let stem = d.rel.rsplit('/').next().unwrap_or(&d.rel).trim_end_matches(".md");
    let title = if d.meta.title.trim().is_empty() { stem } else { d.meta.title.trim() };
    let e_title = norm_exact(title);
    if !e_title.is_empty() {
        exact.insert(e_title);
    }
    for t in tok.query_terms(title) {
        title_stems.insert(t.clone());
        combined_stems.insert(t);
    }
    for a in &d.meta.aliases {
        let ea = norm_exact(a);
        if !ea.is_empty() {
            exact.insert(ea);
        }
        for t in tok.query_terms(a) {
            combined_stems.insert(t);
        }
    }
    (exact, title_stems, combined_stems)
}

fn symmetric_jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f32;
    let union = a.union(b).count() as f32;
    if union == 0.0 { 0.0 } else { inter / union }
}

fn dropped_unique_lines(keep_text: &str, drop_text: &str) -> Vec<String> {
    let (_, kbody) = crate::validate::split_frontmatter(keep_text);
    let (_, dbody) = crate::validate::split_frontmatter(drop_text);
    let klines: HashSet<&str> = kbody
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    dbody
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !klines.contains(l))
        .map(|l| l.to_string())
        .collect()
}

fn tier_rank(t: TrustTier) -> u8 {
    match t {
        TrustTier::HumanReviewed => 2,
        TrustTier::MachineConfirmed => 1,
        TrustTier::Unverified => 0,
    }
}

fn is_draft(status: &str) -> bool {
    status.eq_ignore_ascii_case("draft")
}

fn is_deprecated_or_sup(meta: &crate::bundle::Meta) -> bool {
    meta.is_superseded() || meta.status.eq_ignore_ascii_case("deprecated")
}

fn yaml_quote_if_needed(s: &str) -> String {
    if s.is_empty()
        || s.contains([':', '#', '"', '\'', '\n', '\r', '[', ']', '{', '}', ','])
        || s.starts_with([' ', '-', '?', '!', '*', '&', '@', '`', '|', '>', '%'])
        || s.ends_with(' ')
    {
        serde_json::to_string(s).unwrap_or_else(|_| format!("{s:?}"))
    } else {
        s.to_string()
    }
}

fn replace_or_insert_list_key(lines: &mut Vec<String>, key: &str, values: &[String]) {
    if values.is_empty() {
        return;
    }
    let rendered = format!(
        "{key}: [{}]",
        values.iter().map(|v| yaml_quote_if_needed(v)).collect::<Vec<_>>().join(", ")
    );
    let prefix = format!("{key}:");
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim_end_matches('\r');
        if let Some(after) = trimmed.strip_prefix(&prefix) {
            let val = after.trim();
            if val.is_empty() {
                let mut end = i + 1;
                while end < lines.len() {
                    let sub = lines[end].trim_end_matches('\r');
                    if sub.trim().is_empty() {
                        break;
                    }
                    if sub.len() == sub.trim_start().len() {
                        break;
                    }
                    end += 1;
                }
                lines.splice(i..end, std::iter::once(rendered));
                return;
            } else {
                lines[i] = rendered;
                return;
            }
        }
        i += 1;
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.push(rendered);
}

fn set_scalar_key(lines: &mut Vec<String>, key: &str, value: &str) {
    let rendered = format!("{key}: {}", yaml_quote_if_needed(value));
    let prefix = format!("{key}:");
    for line in lines.iter_mut() {
        if line.trim_end_matches('\r').starts_with(&prefix) {
            *line = rendered;
            return;
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.push(rendered);
}

fn merge_frontmatter_metadata(keep_text: &str, extra_tags: &[String], extra_aliases: &[String]) -> String {
    let (bom, rest) = match keep_text.strip_prefix('\u{feff}') {
        Some(r) => ("\u{feff}", r),
        None => ("", keep_text),
    };
    let (Some(fm), body) = crate::validate::split_frontmatter(rest) else {
        return keep_text.to_string();
    };
    let doc = crate::bundle::parse_doc_no_links("keep.md".into(), keep_text);
    let mut tags = doc.meta.tags.clone();
    let mut tags_changed = false;
    for t in extra_tags {
        if !t.is_empty() && !tags.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            tags.push(t.clone());
            tags_changed = true;
        }
    }
    let mut aliases = doc.meta.aliases.clone();
    let mut aliases_changed = false;
    for a in extra_aliases {
        if !a.is_empty() && !aliases.iter().any(|x| x.eq_ignore_ascii_case(a)) {
            aliases.push(a.clone());
            aliases_changed = true;
        }
    }
    if !tags_changed && !aliases_changed {
        return keep_text.to_string();
    }
    let nl = if fm.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = fm.split('\n').map(|s| s.trim_end_matches('\r').to_string()).collect();
    if tags_changed {
        replace_or_insert_list_key(&mut lines, "tags", &tags);
    }
    if aliases_changed {
        replace_or_insert_list_key(&mut lines, "aliases", &aliases);
    }
    let mut out = String::from(bom);
    out.push_str("---");
    out.push_str(nl);
    out.push_str(&lines.join(nl));
    if !out.ends_with('\n') {
        out.push_str(nl);
    }
    out.push_str("---");
    out.push_str(nl);
    out.push_str(&body);
    out
}

fn mark_deprecated(drop_text: &str, keep_rel: &str) -> String {
    let (bom, rest) = match drop_text.strip_prefix('\u{feff}') {
        Some(r) => ("\u{feff}", r),
        None => ("", drop_text),
    };
    let (Some(fm), body) = crate::validate::split_frontmatter(rest) else {
        return drop_text.to_string();
    };
    let nl = if fm.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = fm.split('\n').map(|s| s.trim_end_matches('\r').to_string()).collect();
    set_scalar_key(&mut lines, "status", "deprecated");
    set_scalar_key(&mut lines, "superseded_by", &format!("/{keep_rel}"));
    let mut out = String::from(bom);
    out.push_str("---");
    out.push_str(nl);
    out.push_str(&lines.join(nl));
    if !out.ends_with('\n') {
        out.push_str(nl);
    }
    out.push_str("---");
    out.push_str(nl);
    out.push_str(&body);
    out
}

/// Rewrite markdown links inside `body` whose resolved target matches `drop_rel` to point at
/// `keep_rel` (preserving label, optional `#fragment`, and title, skipping fences & inline code).
fn rewrite_links_in_body(file_rel: &str, body: &str, drop_rel: &str, keep_rel: &str) -> (String, usize) {
    let re = Regex::new(r#"(!?\[[^\]]*\]\()([^)\s#"]+)(#[^)\s"]*)?(\s+"[^"]*")?(\))"#).unwrap();
    let new_rel = relative_link_path(file_rel, keep_rel);
    let mut out = String::with_capacity(body.len());
    let mut rewritten = 0usize;
    let mut fence: Option<(char, usize)> = None;
    for chunk in body.split_inclusive('\n') {
        let (line, nl) = match chunk.strip_suffix("\r\n") {
            Some(l) => (l, "\r\n"),
            None => match chunk.strip_suffix('\n') {
                Some(l) => (l, "\n"),
                None => (chunk, ""),
            },
        };
        let t = line.trim_start();
        if let Some((fc, flen)) = fence {
            let run = t.bytes().take_while(|&b| b == fc as u8).count();
            if run >= flen && t[run..].trim().is_empty() {
                fence = None;
            }
            out.push_str(chunk);
            continue;
        }
        if t.starts_with("```") {
            let run = t.bytes().take_while(|&b| b == b'`').count();
            if !t[run..].contains('`') {
                fence = Some(('`', run));
                out.push_str(chunk);
                continue;
            }
        } else if t.starts_with("~~~") {
            let run = t.bytes().take_while(|&b| b == b'~').count();
            fence = Some(('~', run));
            out.push_str(chunk);
            continue;
        }
        if !line.contains("](") {
            out.push_str(chunk);
            continue;
        }
        // Mark inline code spans to skip.
        let bytes = line.as_bytes();
        let n = bytes.len();
        let mut protected = vec![false; n];
        let mut i = 0;
        while i < n {
            if bytes[i] == b'`' {
                let mut ticks = 0;
                while i + ticks < n && bytes[i + ticks] == b'`' {
                    ticks += 1;
                }
                let start = i;
                let mut j = i + ticks;
                let mut closed = false;
                while j + ticks <= n {
                    if bytes[j..j + ticks].iter().all(|&b| b == b'`')
                        && (j + ticks == n || bytes[j + ticks] != b'`')
                    {
                        for p in &mut protected[start..j + ticks] {
                            *p = true;
                        }
                        i = j + ticks;
                        closed = true;
                        break;
                    }
                    j += 1;
                }
                if !closed {
                    i += ticks;
                }
            } else {
                i += 1;
            }
        }
        let mut line_out = String::with_capacity(line.len());
        let mut pos = 0usize;
        for caps in re.captures_iter(line) {
            let whole = caps.get(0).unwrap();
            let prefix = caps.get(1).unwrap().as_str();
            let raw_target = caps.get(2).unwrap().as_str();
            let frag = caps.get(3).map(|m| m.as_str()).unwrap_or("");
            let title_part = caps.get(4).map(|m| m.as_str()).unwrap_or("");
            let suffix = caps.get(5).unwrap().as_str();

            if protected[whole.start()] || prefix.starts_with('!') || raw_target.contains("://") || raw_target.starts_with("mailto:") {
                continue;
            }
            let resolved = resolve_link(file_rel, &percent_decode(raw_target));
            if resolved == drop_rel {
                line_out.push_str(&line[pos..whole.start()]);
                line_out.push_str(prefix);
                line_out.push_str(&new_rel);
                line_out.push_str(frag);
                line_out.push_str(title_part);
                line_out.push_str(suffix);
                pos = whole.end();
                rewritten += 1;
            }
        }
        line_out.push_str(&line[pos..]);
        out.push_str(&line_out);
        out.push_str(nl);
    }
    (out, rewritten)
}

pub fn run(opts: &DedupOpts, out: &mut Vec<u8>) -> Result<i32> {
    if let Some(manifest_path) = &opts.apply_manifest {
        return run_apply(opts, manifest_path, out);
    }
    run_scan(opts, out)
}

fn run_scan(opts: &DedupOpts, out: &mut Vec<u8>) -> Result<i32> {
    let canon_root = std::fs::canonicalize(&opts.bundle_root)?;
    let b = load_with(&canon_root, LoadOpts { ignore: true, count_ignored: false })?;
    let audit = graph::audit(&b, false);
    let in_deg: HashMap<&str, usize> = audit.nodes.iter().map(|n| (n.rel.as_str(), n.in_degree)).collect();
    let tok = Tokenizer::new();

    let candidates: Vec<(usize, &crate::bundle::Doc, BTreeSet<String>, BTreeSet<String>, BTreeSet<String>)> = b
        .docs
        .iter()
        .enumerate()
        .filter(|(_, d)| {
            !d.is_index && !d.is_log && !is_deprecated_or_sup(&d.meta) && !is_protected_dedup_path(&d.rel)
        })
        .map(|(i, d)| {
            let (exact, t_stems, c_stems) = doc_title_keys(&tok, d);
            (i, d, exact, t_stems, c_stems)
        })
        .collect();

    let mut seen_pairs: HashSet<(String, String)> = HashSet::new();
    let mut entries: Vec<Value> = Vec::new();

    for ai in 0..candidates.len() {
        let (_, d, a_exact, a_title, a_comb) = &candidates[ai];
        let a_kind = d.meta.kind.trim().to_ascii_lowercase();
        for (_, other, b_exact, b_title, b_comb) in &candidates[ai + 1..] {
            let exact = !a_exact.is_disjoint(b_exact);
            let b_kind = other.meta.kind.trim().to_ascii_lowercase();
            let same_type = a_kind.is_empty() || b_kind.is_empty() || a_kind == b_kind;
            if !exact && !opts.cross_type && !same_type {
                continue;
            }
            let (sim, reason) = if exact {
                (1.0f32, "exact normalized title/alias match".to_string())
            } else {
                let tj = if a_title.len() >= 2 && b_title.len() >= 2 {
                    symmetric_jaccard(a_title, b_title)
                } else {
                    0.0
                };
                let cj = if a_comb.len() >= 2 && b_comb.len() >= 2 {
                    symmetric_jaccard(a_comb, b_comb)
                } else {
                    0.0
                };
                let jac = tj.max(cj);
                if jac < 0.65 {
                    continue;
                }
                (jac, format!("symmetric title/alias Jaccard ({jac:.2} >= 0.65)"))
            };
            let pair = if d.rel <= other.rel {
                (d.rel.clone(), other.rel.clone())
            } else {
                (other.rel.clone(), d.rel.clone())
            };
            if !seen_pairs.insert(pair) {
                continue;
            }
            // Choose canonical winner deterministically.
            let key_of = |doc: &crate::bundle::Doc| {
                (
                    std::cmp::Reverse(in_deg.get(doc.rel.as_str()).copied().unwrap_or(0)),
                    std::cmp::Reverse(tier_rank(doc.meta.trust_tier)),
                    is_draft(&doc.meta.status),
                    doc.rel.len(),
                    doc.rel.clone(),
                )
            };
            let (keep, drop) = if key_of(d) <= key_of(other) { (*d, *other) } else { (*other, *d) };
            let keep_bytes = std::fs::read(canon_root.join(&keep.rel)).unwrap_or_default();
            let drop_bytes = std::fs::read(canon_root.join(&drop.rel)).unwrap_or_default();
            entries.push(json!({
                "keep": keep.rel,
                "drop": drop.rel,
                "similarity": (sim * 10_000.0).round() / 10_000.0,
                "reason": reason,
                "keep_sha256": sha256_hex(&keep_bytes),
                "drop_sha256": sha256_hex(&drop_bytes),
                "approved": false,
            }));
        }
    }
    entries.sort_by(|a, b| {
        let sa = a["similarity"].as_f64().unwrap_or(0.0);
        let sb = b["similarity"].as_f64().unwrap_or(0.0);
        sb.partial_cmp(&sa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a["keep"].as_str().cmp(&b["keep"].as_str()))
            .then_with(|| a["drop"].as_str().cmp(&b["drop"].as_str()))
    });

    let manifest = json!({
        "bundle": canon_root,
        "count": entries.len(),
        "entries": entries,
    });
    if let Some(dest) = &opts.out_manifest {
        if std::fs::symlink_metadata(dest).is_ok_and(|m| m.file_type().is_symlink()) {
            bail!("refusing symlink manifest path: {}", dest.display());
        }
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            if std::fs::symlink_metadata(parent).is_ok_and(|m| m.file_type().is_symlink()) {
                bail!("refusing symlink manifest parent: {}", parent.display());
            }
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(&manifest)?;
        atomic_write(dest, &format!("{body}\n"))?;
    }

    if opts.as_json {
        writeln!(out, "{}", serde_json::to_string_pretty(&manifest)?)?;
    } else if let Some(dest) = &opts.out_manifest {
        writeln!(
            out,
            "Found {} duplicate candidate pair(s). Wrote manifest to {} (set \"approved\": true to merge, then run okf dedup --apply {}).",
            entries.len(),
            dest.display(),
            dest.display()
        )?;
    } else if entries.is_empty() {
        writeln!(out, "No duplicate concept pairs found.")?;
    } else {
        writeln!(out, "Duplicate candidates ({}):", entries.len())?;
        for e in &entries {
            writeln!(
                out,
                "  keep={}  drop={}  [sim={:.2}]  {}",
                e["keep"].as_str().unwrap_or(""),
                e["drop"].as_str().unwrap_or(""),
                e["similarity"].as_f64().unwrap_or(0.0),
                e["reason"].as_str().unwrap_or("")
            )?;
        }
    }
    Ok(0)
}

fn run_apply(opts: &DedupOpts, manifest_path: &Path, out: &mut Vec<u8>) -> Result<i32> {
    if std::fs::symlink_metadata(manifest_path).is_ok_and(|m| m.file_type().is_symlink()) {
        bail!("refusing symlink manifest path: {}", manifest_path.display());
    }
    let canon_root = std::fs::canonicalize(&opts.bundle_root)?;
    let raw = std::fs::read_to_string(manifest_path)?;
    let manifest: Value = serde_json::from_str(&raw)?;
    let items = manifest
        .get("entries")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow::anyhow!("manifest missing `entries` array"))?;

    let mut merged: Vec<Value> = Vec::new();
    let mut cas_conflicts: Vec<String> = Vec::new();
    let mut total_rewritten = 0usize;
    let now_utc = chrono::Utc::now();

    for item in items {
        if item.get("approved").and_then(|v| v.as_bool()) != Some(true) {
            continue;
        }
        let keep_rel = item.get("keep").and_then(|v| v.as_str()).unwrap_or("").trim();
        let drop_rel = item.get("drop").and_then(|v| v.as_str()).unwrap_or("").trim();
        let keep_sha = item.get("keep_sha256").and_then(|v| v.as_str()).unwrap_or("");
        let drop_sha = item.get("drop_sha256").and_then(|v| v.as_str()).unwrap_or("");
        if keep_rel.is_empty() || drop_rel.is_empty() || keep_rel == drop_rel {
            continue;
        }
        if is_reserved_name(keep_rel) || is_reserved_name(drop_rel) {
            bail!("refusing to merge reserved OKF file: keep={keep_rel} drop={drop_rel}");
        }
        let keep_path = canon_root.join(keep_rel);
        let drop_path = canon_root.join(drop_rel);
        if !keep_path.is_file() || !drop_path.is_file() {
            cas_conflicts.push(format!("{keep_rel} <- {drop_rel} (missing file)"));
            continue;
        }
        let keep_canon = is_safe_inside(&canon_root, &keep_path)?;
        let drop_canon = is_safe_inside(&canon_root, &drop_path)?;
        let keep_bytes = std::fs::read(&keep_canon)?;
        let drop_bytes = std::fs::read(&drop_canon)?;
        if sha256_hex(&keep_bytes) != keep_sha || sha256_hex(&drop_bytes) != drop_sha {
            cas_conflicts.push(format!("{keep_rel} <- {drop_rel} (sha256 mismatch)"));
            continue;
        }
        let keep_text = String::from_utf8(keep_bytes)?;
        let drop_text = String::from_utf8(drop_bytes)?;
        let keep_doc = crate::bundle::parse_doc_no_links(keep_rel.to_string(), &keep_text);
        let drop_doc = crate::bundle::parse_doc_no_links(drop_rel.to_string(), &drop_text);

        let mut extra_aliases: Vec<String> = drop_doc.meta.aliases.clone();
        let drop_stem = drop_rel.rsplit('/').next().unwrap_or(drop_rel).trim_end_matches(".md");
        if !drop_doc.meta.title.trim().is_empty()
            && !drop_doc.meta.title.eq_ignore_ascii_case(&keep_doc.meta.title)
        {
            extra_aliases.push(drop_doc.meta.title.clone());
        } else if !drop_stem.eq_ignore_ascii_case(&keep_doc.meta.title) {
            extra_aliases.push(drop_stem.to_string());
        }
        let mut dedup_aliases = Vec::new();
        let mut seen_a = BTreeSet::new();
        for a in extra_aliases {
            if seen_a.insert(a.to_lowercase()) {
                dedup_aliases.push(a);
            }
        }
        let mut new_keep = merge_frontmatter_metadata(&keep_text, &drop_doc.meta.tags, &dedup_aliases);
        new_keep = bump_generated_at(&new_keep, now_utc, DEFAULT_CORRECT_ACTOR);

        // Plan all inbound link rewrites across living notes with per-file SHA-256 CAS.
        let mut link_writes: Vec<(PathBuf, String, String, String, usize)> = Vec::new();
        for entry in WalkDir::new(&canon_root).follow_links(false).into_iter().filter_map(|e| e.ok()) {
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let Ok(rel_p) = p.strip_prefix(&canon_root) else { continue };
            let rel = rel_p.to_string_lossy().replace('\\', "/");
            if rel.split('/').any(|s| s.starts_with('.') || s == ".okfcache")
                || rel == drop_rel
                || is_protected_dedup_path(&rel)
            {
                continue;
            }
            if is_safe_inside(&canon_root, p).is_err() {
                continue;
            }
            let Ok(raw_bytes) = std::fs::read(p) else { continue };
            let Ok(txt) = String::from_utf8(raw_bytes.clone()) else { continue };
            let (bom, rest) = match txt.strip_prefix('\u{feff}') {
                Some(r) => ("\u{feff}", r),
                None => ("", txt.as_str()),
            };
            let (_, body) = crate::validate::split_frontmatter(rest);
            let prefix_len = txt.len().saturating_sub(body.len());
            let _ = bom;
            let (new_body, count) = rewrite_links_in_body(&rel, &body, drop_rel, keep_rel);
            if count > 0 {
                let updated = format!("{}{new_body}", &txt[..prefix_len]);
                link_writes.push((p.to_path_buf(), rel, sha256_hex(&raw_bytes), updated, count));
            }
        }
        // Recheck SHA-256 on keep, drop, and every link-rewrite target before any write.
        let mut pair_conflict = false;
        if sha256_hex(&std::fs::read(&keep_canon).unwrap_or_default()) != keep_sha {
            cas_conflicts.push(format!("{keep_rel} changed on disk before write"));
            pair_conflict = true;
        }
        if sha256_hex(&std::fs::read(&drop_canon).unwrap_or_default()) != drop_sha {
            cas_conflicts.push(format!("{drop_rel} changed on disk before write"));
            pair_conflict = true;
        }
        for (p, rel, old_sha, _, _) in &link_writes {
            if sha256_hex(&std::fs::read(p).unwrap_or_default()) != *old_sha {
                cas_conflicts.push(format!("{rel} changed on disk before link rewrite"));
                pair_conflict = true;
            }
        }
        if pair_conflict {
            continue;
        }

        atomic_write(&keep_canon, &new_keep)?;
        let mut pair_rewritten = 0usize;
        for (p, _, old_sha, updated, count) in link_writes {
            if sha256_hex(&std::fs::read(&p).unwrap_or_default()) != old_sha {
                cas_conflicts.push(format!("{} changed mid-apply", p.display()));
                break;
            }
            atomic_write(&p, &updated)?;
            pair_rewritten += count;
        }
        total_rewritten += pair_rewritten;

        let do_delete = opts.delete;
        let unique_lines = if do_delete {
            dropped_unique_lines(&keep_text, &drop_text)
        } else {
            Vec::new()
        };
        if do_delete {
            std::fs::remove_file(&drop_canon)?;
        } else {
            let mut dep = mark_deprecated(&drop_text, keep_rel);
            dep = bump_generated_at(&dep, now_utc, DEFAULT_CORRECT_ACTOR);
            atomic_write(&drop_canon, &dep)?;
        }
        let mut row = json!({
            "keep": keep_rel,
            "drop": drop_rel,
            "action": if do_delete { "removed" } else { "deprecated" },
            "rewritten_links": pair_rewritten,
        });
        if do_delete {
            row["dropped_unique_lines"] = json!(unique_lines);
        }
        merged.push(row);
    }

    if !merged.is_empty() {
        let msg = format!(
            "Merged {} duplicate pair(s) (rewrote {} link(s))",
            merged.len(),
            total_rewritten
        );
        crate::log::add_entry(&canon_root, "Update", &msg)?;
    }

    if opts.as_json {
        let j = json!({
            "applied": !merged.is_empty(),
            "merged": merged,
            "rewritten_links": total_rewritten,
            "cas_conflict": !cas_conflicts.is_empty(),
            "cas_conflicts": cas_conflicts,
        });
        writeln!(out, "{}", serde_json::to_string_pretty(&j)?)?;
    } else {
        writeln!(
            out,
            "Merged {} approved duplicate pair(s), rewrote {} inbound link(s).",
            merged.len(),
            total_rewritten
        )?;
        for m in &merged {
            writeln!(
                out,
                "  {} <- {} ({}, {} link(s))",
                m["keep"].as_str().unwrap_or(""),
                m["drop"].as_str().unwrap_or(""),
                m["action"].as_str().unwrap_or(""),
                m["rewritten_links"].as_u64().unwrap_or(0)
            )?;
        }
        for c in &cas_conflicts {
            writeln!(out, "  [conflict] {c}")?;
        }
    }
    Ok(if !cas_conflicts.is_empty() { 1 } else { 0 })
}
