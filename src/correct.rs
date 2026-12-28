//! Human verification stamping (`okf verify`) and safe tri-state fact sweeps (`okf correct`).
//!
//! - Authoritative concept (`--source`): replaces stale claims outside frontmatter/code and
//!   bumps `generated.at` in place (with a same-second collision guard so older `verified[].at`
//!   entries are cleanly invalidated per OKF v0.3 §5.3).
//! - Living restatements: replaces stale claims outside frontmatter/code/links with a relative
//!   RFC 3986 link to the authoritative concept.
//! - Historical records (`log.md`, `results/`, `sources/`, `deprecated`/`superseded`, and
//!   `type: result|source|meeting|log`): never modified, only reported.

use anyhow::{Result, bail};
use regex::Regex;
use serde_json::json;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use walkdir::WalkDir;

const K256: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Compact FIPS 180-4 SHA-256 hex digest (zero external crates).
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K256[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a); h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c); h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e); h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g); h[7] = h[7].wrapping_add(hh);
    }
    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

pub(crate) fn is_reserved_name(rel: &str) -> bool {
    let leaf = rel.rsplit('/').next().unwrap_or(rel);
    leaf.eq_ignore_ascii_case("index.md") || leaf.eq_ignore_ascii_case("log.md")
}

pub(crate) fn is_safe_inside(bundle_root: &Path, target: &Path) -> Result<PathBuf> {
    let canon_root = std::fs::canonicalize(bundle_root)?;
    let canon_target = std::fs::canonicalize(target)?;
    if !canon_target.starts_with(&canon_root) {
        bail!("refusing to touch {}: symlink points outside bundle", target.display());
    }
    Ok(canon_target)
}

pub(crate) fn atomic_write(path: &Path, content: &str) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("note");
    let tmp = parent.join(format!(".{fname}.okf-{}.tmp", std::process::id()));
    let mode = std::fs::metadata(path).ok().map(|m| m.permissions());
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
    }
    if let Some(perms) = mode {
        let _ = std::fs::set_permissions(&tmp, perms);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

fn valid_actor(actor: &str) -> bool {
    let re = Regex::new(r"^(?:[^\s:/]+:\S+|\S+/\S+)$").unwrap();
    if !re.is_match(actor) {
        return false;
    }
    if let Some(rest) = actor.strip_prefix("human:") {
        return !rest.trim().is_empty();
    }
    true
}

fn split_bom_and_fm(content: &str) -> (&str, Option<String>, String) {
    let (bom, rest) = match content.strip_prefix('\u{feff}') {
        Some(r) => ("\u{feff}", r),
        None => ("", content),
    };
    let (fm, body) = crate::validate::split_frontmatter(rest);
    (bom, fm, body)
}

fn max_verified_utc(fm: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let val = crate::yaml11::safe_load(fm).ok()?;
    let v = val.get("verified")?;
    let mut best: Option<chrono::DateTime<chrono::Utc>> = None;
    let mut consider = |entry: &crate::yaml11::Yv| {
        if let Some(at) = entry.get("at") {
            let s = match at {
                crate::yaml11::Yv::Str(s) => s.clone(),
                other => other.py_str(),
            };
            if let Some(dt) = crate::bundle::parse_rfc3339_or_date(&s) {
                if best.is_none_or(|b| dt > b) {
                    best = Some(dt);
                }
            }
        }
    };
    match v {
        crate::yaml11::Yv::Map(_) => consider(v),
        crate::yaml11::Yv::Seq(items) => {
            for item in items {
                consider(item);
            }
        }
        _ => {}
    }
    best
}

pub const DEFAULT_CORRECT_ACTOR: &str = concat!("okf/", env!("CARGO_PKG_VERSION"));

/// Update `generated.by` and `generated.at` in place (block or inline flow mapping), ensuring
/// the new timestamp is strictly later than any `verified[].at` at the same second so stale human
/// verification is invalidated per OKF v0.3 §5.2–§5.3.
pub fn bump_generated_at(content: &str, now_utc: chrono::DateTime<chrono::Utc>, actor: &str) -> String {
    let (bom, Some(fm), body) = split_bom_and_fm(content) else {
        return content.to_string();
    };
    let mut ts = chrono::DateTime::from_timestamp(now_utc.timestamp(), 0).unwrap_or(now_utc);
    if let Some(max_v) = max_verified_utc(&fm) {
        if ts.timestamp() <= max_v.timestamp() {
            ts = chrono::DateTime::from_timestamp(max_v.timestamp() + 1, 0)
                .unwrap_or(max_v + chrono::Duration::seconds(1));
        }
    }
    let ts_str = ts.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let nl = if fm.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = fm.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 2);
    let mut found_generated = false;
    let mut i = 0;
    while i < lines.len() {
        let raw_line = lines[i].trim_end_matches('\r');
        if let Some(after) = raw_line.strip_prefix("generated:") {
            found_generated = true;
            let val = after.trim();
            if val.starts_with('{') && val.ends_with('}') {
                let inner = val[1..val.len() - 1].trim();
                let mut parts: Vec<String> = Vec::new();
                let mut replaced_by = false;
                let mut replaced_at = false;
                for piece in inner.split(',') {
                    let p = piece.trim();
                    if p.is_empty() {
                        continue;
                    }
                    if p.starts_with("by:") {
                        parts.push(format!("by: {actor}"));
                        replaced_by = true;
                    } else if p.starts_with("at:") {
                        parts.push(format!("at: '{ts_str}'"));
                        replaced_at = true;
                    } else {
                        parts.push(p.to_string());
                    }
                }
                if !replaced_by {
                    parts.insert(0, format!("by: {actor}"));
                }
                if !replaced_at {
                    parts.push(format!("at: '{ts_str}'"));
                }
                out.push(format!("generated: {{ {} }}", parts.join(", ")));
                i += 1;
                continue;
            }
            if val.is_empty() {
                out.push(raw_line.to_string());
                i += 1;
                let mut replaced_by = false;
                let mut replaced_at = false;
                let mut indent = "  ".to_string();
                while i < lines.len() {
                    let sub = lines[i].trim_end_matches('\r');
                    if sub.trim().is_empty() {
                        break;
                    }
                    let leading_ws = sub.len() - sub.trim_start().len();
                    if leading_ws == 0 {
                        break;
                    }
                    indent = sub[..leading_ws].to_string();
                    let sub_t = sub.trim_start();
                    if sub_t.starts_with("by:") {
                        out.push(format!("{indent}by: {actor}"));
                        replaced_by = true;
                    } else if sub_t.starts_with("at:") {
                        out.push(format!("{indent}at: '{ts_str}'"));
                        replaced_at = true;
                    } else {
                        out.push(sub.to_string());
                    }
                    i += 1;
                }
                if !replaced_by {
                    out.push(format!("{indent}by: {actor}"));
                }
                if !replaced_at {
                    out.push(format!("{indent}at: '{ts_str}'"));
                }
                continue;
            }
        }
        out.push(raw_line.to_string());
        i += 1;
    }
    if !found_generated {
        while out.last().is_some_and(|l| l.is_empty()) {
            out.pop();
        }
        out.push("generated:".to_string());
        out.push(format!("  by: {actor}"));
        out.push(format!("  at: '{ts_str}'"));
    }
    let mut rebuilt = String::from(bom);
    rebuilt.push_str("---");
    rebuilt.push_str(nl);
    rebuilt.push_str(&out.join(nl));
    if !rebuilt.ends_with('\n') {
        rebuilt.push_str(nl);
    }
    rebuilt.push_str("---");
    rebuilt.push_str(nl);
    rebuilt.push_str(&body);
    rebuilt
}

/// Append a `{ by, at }` entry to frontmatter `verified` (upgrading a bare mapping to a list or
/// inserting a new `verified:` block when absent) while preserving all other bytes verbatim.
pub fn stamp_verified(content: &str, actor: &str, now_rfc3339: &str) -> Result<String> {
    let actor = actor.trim();
    if !valid_actor(actor) {
        bail!("invalid actor {actor:?}: expected `human:<id>`, `process:<id>`, `team:<id>`, or `<tool>/<version>`");
    }
    let (bom, Some(fm), body) = split_bom_and_fm(content) else {
        bail!("note has no YAML frontmatter");
    };
    let nl = if fm.contains("\r\n") { "\r\n" } else { "\n" };
    let new_item = format!("  - {{ by: '{actor}', at: '{now_rfc3339}' }}");
    let lines: Vec<&str> = fm.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 3);
    let mut found = false;
    let mut i = 0;
    while i < lines.len() {
        let raw = lines[i].trim_end_matches('\r');
        if let Some(after) = raw.strip_prefix("verified:") {
            found = true;
            let val = after.trim();
            if val.starts_with('{') && val.ends_with('}') {
                out.push("verified:".to_string());
                out.push(format!("  - {val}"));
                out.push(new_item.clone());
                i += 1;
                continue;
            }
            if val.is_empty() {
                i += 1;
                let mut block: Vec<String> = Vec::new();
                while i < lines.len() {
                    let sub = lines[i].trim_end_matches('\r');
                    if sub.trim().is_empty() {
                        break;
                    }
                    if sub.len() == sub.trim_start().len() {
                        break;
                    }
                    block.push(sub.to_string());
                    i += 1;
                }
                let is_seq = block.first().is_some_and(|l| l.trim_start().starts_with('-'));
                out.push("verified:".to_string());
                if is_seq {
                    out.extend(block);
                } else if !block.is_empty() {
                    for (bi, bl) in block.iter().enumerate() {
                        if bi == 0 {
                            out.push(format!("  - {}", bl.trim_start()));
                        } else {
                            out.push(format!("    {}", bl.trim_start()));
                        }
                    }
                }
                out.push(new_item.clone());
                continue;
            }
            out.push("verified:".to_string());
            out.push(format!("  - {val}"));
            out.push(new_item.clone());
            i += 1;
            continue;
        }
        out.push(raw.to_string());
        i += 1;
    }
    if !found {
        while out.last().is_some_and(|l| l.is_empty()) {
            out.pop();
        }
        out.push("verified:".to_string());
        out.push(new_item);
    }
    let mut rebuilt = String::from(bom);
    rebuilt.push_str("---");
    rebuilt.push_str(nl);
    rebuilt.push_str(&out.join(nl));
    if !rebuilt.ends_with('\n') {
        rebuilt.push_str(nl);
    }
    rebuilt.push_str("---");
    rebuilt.push_str(nl);
    rebuilt.push_str(&body);
    Ok(rebuilt)
}

/// `okf verify <path> [--by actor] [--json]`
pub fn verify_note(
    bundle_root: &Path,
    note_arg: &str,
    actor_opt: Option<&str>,
    as_json: bool,
    out: &mut Vec<u8>,
) -> Result<()> {
    let raw_rel = note_arg.trim().replace('\\', "/");
    let rel = raw_rel.strip_prefix("./").unwrap_or(&raw_rel).trim_start_matches('/');
    if is_reserved_name(rel) {
        bail!("cannot verify reserved OKF metadata file `{rel}`");
    }
    let target = bundle_root.join(rel);
    if !target.exists() {
        bail!("note not found: {}", target.display());
    }
    let canon_target = is_safe_inside(bundle_root, &target)?;
    let canon_root = std::fs::canonicalize(bundle_root)?;
    let rel_norm = canon_target
        .strip_prefix(&canon_root)
        .unwrap_or(&canon_target)
        .to_string_lossy()
        .replace('\\', "/");
    if is_reserved_name(&rel_norm) {
        bail!("cannot verify reserved OKF metadata file `{rel_norm}`");
    }

    let actor = match actor_opt {
        Some(a) if !a.trim().is_empty() => a.trim().to_string(),
        _ => {
            let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
            if user.trim().is_empty() {
                bail!("no --by actor given and $USER is unset");
            }
            format!("human:{}", user.trim())
        }
    };
    let old_text = std::fs::read_to_string(&canon_target)?;
    let before_doc = crate::bundle::parse_doc_no_links(rel_norm.clone(), &old_text);
    let mut ts = chrono::Utc::now();
    if let Some(gdt) = crate::bundle::parse_rfc3339_or_date(&before_doc.meta.generated_at) {
        if ts < gdt {
            ts = gdt;
        }
    }
    let ts_str = ts.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let new_text = stamp_verified(&old_text, &actor, &ts_str)?;
    let after_doc = crate::bundle::parse_doc_no_links(rel_norm.clone(), &new_text);
    atomic_write(&canon_target, &new_text)?;

    if as_json {
        let j = json!({
            "success": true,
            "file": rel_norm,
            "actor": actor,
            "at": ts_str,
            "previous_trust_tier": before_doc.meta.trust_tier.as_str(),
            "trust_tier": after_doc.meta.trust_tier.as_str(),
        });
        writeln!(out, "{}", serde_json::to_string_pretty(&j)?)?;
    } else {
        writeln!(
            out,
            "Verified {rel_norm} as {actor} at {ts_str} ({} -> {})",
            before_doc.meta.trust_tier.as_str(),
            after_doc.meta.trust_tier.as_str()
        )?;
    }
    Ok(())
}

pub struct CorrectOpts {
    pub bundle_root: PathBuf,
    pub fact: String,
    pub old_claim: String,
    pub new_claim: String,
    pub source: String,
    pub by: Option<String>,
    pub apply: bool,
    pub all_matches: bool,
    pub plan_out: Option<PathBuf>,
    pub apply_plan: Option<PathBuf>,
    pub as_json: bool,
}

fn historical_reason(rel: &str, meta: &crate::bundle::Meta) -> Option<&'static str> {
    if crate::bundle::is_raw_rel(rel) {
        return Some("raw");
    }
    let parts: Vec<&str> = rel.split(['/', '\\']).collect();
    if parts.iter().any(|p| p.eq_ignore_ascii_case("archive")) {
        return Some("archive");
    }
    let leaf = parts.last().copied().unwrap_or(rel);
    if leaf.eq_ignore_ascii_case("log.md") {
        return Some("log");
    }
    if leaf.eq_ignore_ascii_case("skill-impact.md") {
        return Some("ledger");
    }
    if leaf.eq_ignore_ascii_case("agents.md")
        || leaf.eq_ignore_ascii_case("claude.md")
        || leaf.eq_ignore_ascii_case("gemini.md")
        || leaf.eq_ignore_ascii_case("skill.md")
    {
        return Some("instruction");
    }
    if parts.iter().any(|p| p.eq_ignore_ascii_case("results")) {
        return Some("result");
    }
    if parts.iter().any(|p| p.eq_ignore_ascii_case("sources")) {
        return Some("source");
    }
    if meta.is_superseded()
        || meta.status.eq_ignore_ascii_case("deprecated")
        || meta.status.eq_ignore_ascii_case("archived")
        || meta.status.eq_ignore_ascii_case("superseded")
    {
        return Some("status");
    }
    if matches!(
        meta.kind.trim().to_lowercase().as_str(),
        "result" | "source" | "meeting" | "log" | "results" | "sources"
    ) {
        return Some("type");
    }
    None
}

fn is_short_claim(old_claim: &str) -> bool {
    if old_claim.contains('`') {
        return false;
    }
    let trimmed = old_claim.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-') {
        return true;
    }
    trimmed.split_whitespace().count() == 1
}

pub(crate) fn relative_link_path(from_rel: &str, to_rel: &str) -> String {
    let from_dir: Vec<&str> = match from_rel.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').filter(|s| !s.is_empty()).collect(),
        None => Vec::new(),
    };
    let to_parts: Vec<&str> = to_rel.split('/').filter(|s| !s.is_empty()).collect();
    let mut common = 0;
    while common < from_dir.len() && common < to_parts.len() && from_dir[common] == to_parts[common] {
        common += 1;
    }
    let mut rel_parts: Vec<&str> = Vec::new();
    for _ in common..from_dir.len() {
        rel_parts.push("..");
    }
    rel_parts.extend_from_slice(&to_parts[common..]);
    let joined = rel_parts.join("/");
    crate::bundle::percent_encode_path(&joined)
}

fn word_boundary_ok(text: &str, start: usize, end: usize) -> bool {
    let first_ch = text[start..end].chars().next();
    let last_ch = text[start..end].chars().next_back();
    let first_alnum = first_ch.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let last_alnum = last_ch.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let prev_ok = !first_alnum
        || text[..start].chars().next_back().is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
    let next_ok = !last_alnum
        || text[end..].chars().next().is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
    if !prev_ok || !next_ok {
        return false;
    }
    // Version-number boundary: prevent "1.2" from matching inside "1.2.3".
    if first_ch.is_some_and(|c| c.is_ascii_digit()) {
        let before = &text[..start];
        if before.ends_with('.') && before[..before.len() - 1].chars().next_back().is_some_and(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    if last_ch.is_some_and(|c| c.is_ascii_digit()) {
        let after = &text[end..];
        if after.starts_with('.') && after[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    true
}

/// Mask CommonMark protected spans across the full body in precedence order:
/// HTML comments, fenced code blocks (erroring on unclosed fence if `body` holds `old_claim`),
/// multi-line inline code spans (unless `old_claim` itself contains `` ` ``), 4-space indented
/// code blocks, and (optionally) markdown links, wikilinks, and autolinks.
fn replace_in_body(body: &str, old_claim: &str, replacement: &str, skip_links: bool) -> Result<(String, usize)> {
    if old_claim.is_empty() || !body.contains(old_claim) {
        return Ok((body.to_string(), 0));
    }
    let bytes = body.as_bytes();
    let n = bytes.len();
    let mut protected = vec![false; n];

    // 1. HTML comments (<!-- ... -->), across newlines.
    let mut i = 0usize;
    while i + 4 <= n {
        if &bytes[i..i + 4] == b"<!--" {
            if let Some(rel_end) = body[i + 4..].find("-->") {
                let end = i + 4 + rel_end + 3;
                for p in &mut protected[i..end] {
                    *p = true;
                }
                i = end;
                continue;
            } else {
                for p in &mut protected[i..n] {
                    *p = true;
                }
                break;
            }
        }
        i += 1;
    }

    // 2. Fenced code blocks (0-3 leading spaces + ``` or ~~~). Abort on unclosed fence.
    let mut offset = 0usize;
    let mut fence: Option<(u8, usize, usize)> = None;
    for chunk in body.split_inclusive('\n') {
        let chunk_end = offset + chunk.len();
        let line = chunk.trim_end_matches(['\r', '\n']);
        if !protected[offset] {
            let lead_spaces = line.bytes().take_while(|&b| b == b' ').count();
            let t = if lead_spaces <= 3 { &line[lead_spaces..] } else { "" };
            if let Some((fc, flen, start)) = fence {
                for p in &mut protected[offset..chunk_end] {
                    *p = true;
                }
                if lead_spaces <= 3 {
                    let run = t.bytes().take_while(|&b| b == fc).count();
                    if run >= flen && t[run..].trim().is_empty() {
                        let _ = start;
                        fence = None;
                    }
                }
            } else if t.starts_with("```") {
                let run = t.bytes().take_while(|&b| b == b'`').count();
                if !t[run..].contains('`') {
                    fence = Some((b'`', run, offset));
                    for p in &mut protected[offset..chunk_end] {
                        *p = true;
                    }
                }
            } else if t.starts_with("~~~") {
                let run = t.bytes().take_while(|&b| b == b'~').count();
                fence = Some((b'~', run, offset));
                for p in &mut protected[offset..chunk_end] {
                    *p = true;
                }
            }
        } else if fence.is_some() {
            for p in &mut protected[offset..chunk_end] {
                *p = true;
            }
        }
        offset = chunk_end;
    }
    if let Some((_, _, start)) = fence {
        let line_no = body[..start].bytes().filter(|&b| b == b'\n').count() + 1;
        bail!("unclosed code fence at line {line_no}; aborting sweep");
    }

    // 3. CommonMark multi-line inline code spans (unless old_claim explicitly contains backticks).
    if !old_claim.contains('`') {
        i = 0;
        while i < n {
            if !protected[i] && bytes[i] == b'`' {
                let mut ticks = 0;
                while i + ticks < n && bytes[i + ticks] == b'`' {
                    ticks += 1;
                }
                let start = i;
                let mut j = i + ticks;
                let mut closed = false;
                while j + ticks <= n {
                    if !protected[j]
                        && bytes[j..j + ticks].iter().all(|&b| b == b'`')
                        && (j + ticks == n || bytes[j + ticks] != b'`')
                        && (j == 0 || bytes[j - 1] != b'`')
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
    }

    // 4. 4-space (or tab) indented code blocks following start-of-body, blank line, or code block.
    offset = 0;
    let mut prev_blank = true;
    let mut in_indented = false;
    for chunk in body.split_inclusive('\n') {
        let chunk_end = offset + chunk.len();
        let line = chunk.trim_end_matches(['\r', '\n']);
        if protected[offset] {
            prev_blank = false;
            in_indented = false;
            offset = chunk_end;
            continue;
        }
        let is_blank = line.trim().is_empty();
        let is_indented = line.starts_with("    ") || line.starts_with('\t');
        if is_indented && (prev_blank || in_indented) {
            for p in &mut protected[offset..chunk_end] {
                *p = true;
            }
            in_indented = true;
            prev_blank = false;
        } else if is_blank {
            prev_blank = true;
            in_indented = false;
        } else {
            prev_blank = false;
            in_indented = false;
        }
        offset = chunk_end;
    }

    // 5. Optional markdown links [...](...), wikilinks [[...]], and <https://...> autolinks.
    if skip_links {
        i = 0;
        while i < n {
            if protected[i] {
                i += 1;
                continue;
            }
            if bytes[i] == b'[' && i + 1 < n && bytes[i + 1] == b'[' {
                if let Some(end_rel) = body[i + 2..].find("]]") {
                    let end = i + 2 + end_rel + 2;
                    for p in &mut protected[i..end] {
                        *p = true;
                    }
                    i = end;
                    continue;
                }
            } else if bytes[i] == b'[' {
                if let Some(mid_rel) = body[i + 1..].find(']') {
                    let m = i + 1 + mid_rel;
                    if m + 1 < n && bytes[m + 1] == b'(' {
                        if let Some(end_rel) = body[m + 2..].find(')') {
                            let end = m + 2 + end_rel + 1;
                            if !body[i..end].contains('\n') {
                                for p in &mut protected[i..end] {
                                    *p = true;
                                }
                                i = end;
                                continue;
                            }
                        }
                    }
                }
            } else if bytes[i] == b'<' {
                let tail = &body[i + 1..];
                if tail.starts_with("http://") || tail.starts_with("https://") || tail.starts_with("mailto:") {
                    if let Some(end_rel) = tail.find('>') {
                        let end = i + 1 + end_rel + 1;
                        if !body[i..end].contains([' ', '\n']) {
                            for p in &mut protected[i..end] {
                                *p = true;
                            }
                            i = end;
                            continue;
                        }
                    }
                }
            }
            i += 1;
        }
    }

    let mut out = String::with_capacity(body.len());
    let mut count = 0usize;
    let mut pos = 0usize;
    while let Some(rel_idx) = body[pos..].find(old_claim) {
        let s = pos + rel_idx;
        let e = s + old_claim.len();
        let in_protected = protected[s..e].iter().any(|&p| p);
        if !in_protected && word_boundary_ok(body, s, e) {
            out.push_str(&body[pos..s]);
            out.push_str(replacement);
            pos = e;
            count += 1;
        } else {
            let step = body[s..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            out.push_str(&body[pos..s + step]);
            pos = s + step;
        }
    }
    out.push_str(&body[pos..]);
    Ok((out, count))
}

fn unified_diff(rel: &str, old_text: &str, new_text: &str) -> String {
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let mut out = format!("--- a/{rel}\n+++ b/{rel}\n");
    let max_len = old_lines.len().max(new_lines.len());
    let mut i = 0;
    while i < max_len {
        let ol = old_lines.get(i).copied();
        let nl = new_lines.get(i).copied();
        if ol != nl {
            out.push_str(&format!("@@ line {} @@\n", i + 1));
            if let Some(l) = ol {
                out.push_str(&format!("-{l}\n"));
            }
            if let Some(l) = nl {
                out.push_str(&format!("+{l}\n"));
            }
        }
        i += 1;
    }
    out
}

fn normalize_rel(p: &str) -> String {
    let s = p.trim().replace('\\', "/");
    let mut parts = Vec::new();
    for c in Path::new(s.trim_start_matches('/')).components() {
        match c {
            Component::Normal(x) => parts.push(x.to_string_lossy().into_owned()),
            Component::ParentDir => { parts.pop(); }
            _ => {}
        }
    }
    parts.join("/")
}

fn apply_plan_file(canon_root: &Path, plan_path: &Path, as_json: bool, out: &mut Vec<u8>) -> Result<i32> {
    let raw = std::fs::read_to_string(plan_path)?;
    let plan: serde_json::Value = serde_json::from_str(&raw)?;
    let fact = plan["fact"].as_str().unwrap_or("");
    let old_claim = plan["old_claim"].as_str().unwrap_or("");
    let new_claim = plan["new_claim"].as_str().unwrap_or("");
    let source_rel = plan["source"].as_str().unwrap_or("");
    let edits = plan["edits"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("invalid plan file: missing edits array"))?;

    let mut auth_files = Vec::new();
    let mut rest_files = Vec::new();
    let mut cas_conflicts = Vec::new();
    struct PlanEdit {
        rel: String,
        path: PathBuf,
        old_sha256: String,
        new_text: String,
        is_authoritative: bool,
    }
    let mut loaded: Vec<PlanEdit> = Vec::new();
    for e in edits {
        let rel = normalize_rel(e["path"].as_str().unwrap_or(""));
        let sha = e["old_sha256"].as_str().unwrap_or("").to_string();
        let new_text = e["new_text"].as_str().unwrap_or("").to_string();
        let is_auth = e["is_authoritative"].as_bool().unwrap_or(false);
        if rel.is_empty() || is_reserved_name(&rel) {
            bail!("invalid plan entry path: {rel:?}");
        }
        let path = canon_root.join(&rel);
        is_safe_inside(canon_root, &path)?;
        let cur = std::fs::read(&path).unwrap_or_default();
        if sha256_hex(&cur) != sha {
            cas_conflicts.push(rel.clone());
        }
        if is_auth {
            auth_files.push(rel.clone());
        } else {
            rest_files.push(rel.clone());
        }
        loaded.push(PlanEdit { rel, path, old_sha256: sha, new_text, is_authoritative: is_auth });
    }
    let mut applied = false;
    if cas_conflicts.is_empty() && !loaded.is_empty() {
        for p in &loaded {
            is_safe_inside(canon_root, &p.path)?;
            let cur = std::fs::read(&p.path).unwrap_or_default();
            if sha256_hex(&cur) != p.old_sha256 {
                cas_conflicts.push(p.rel.clone());
                break;
            }
            atomic_write(&p.path, &p.new_text)?;
        }
        if cas_conflicts.is_empty() {
            let msg = format!(
                "Fact sweep ({fact}): updated {} authoritative, refactored {} restatement(s) (from plan)",
                auth_files.len(),
                rest_files.len()
            );
            crate::log::add_entry(canon_root, "Update", &msg)?;
            applied = true;
        }
    }
    let _ = loaded.iter().any(|p| p.is_authoritative);
    if as_json {
        let j = json!({
            "fact": fact,
            "stale_claim": old_claim,
            "replacement": new_claim,
            "source": source_rel,
            "dry_run": false,
            "applied": applied,
            "from_plan": plan_path,
            "cas_conflict": !cas_conflicts.is_empty(),
            "cas_conflicts": cas_conflicts,
            "authoritative_updated": auth_files,
            "restatements_refactored": rest_files,
        });
        writeln!(out, "{}", serde_json::to_string_pretty(&j)?)?;
    } else {
        let mode = if applied { "Applied plan" } else if !cas_conflicts.is_empty() { "Aborted (CAS conflict)" } else { "Nothing to update" };
        writeln!(out, "{mode}: fact {fact:?} ({old_claim:?} -> {new_claim:?})")?;
        for c in &cas_conflicts {
            writeln!(out, "  [conflict] {c} changed on disk before apply")?;
        }
    }
    Ok(if !cas_conflicts.is_empty() { 1 } else { 0 })
}

/// Execute a dry-run, `--plan`, `--apply-plan`, or `--apply` tri-state fact sweep.
/// Returns exit code (0 ok, 1 CAS conflict).
pub fn correct_fact(opts: &CorrectOpts, out: &mut Vec<u8>) -> Result<i32> {
    let canon_root = std::fs::canonicalize(&opts.bundle_root)?;
    if let Some(plan_path) = &opts.apply_plan {
        return apply_plan_file(&canon_root, plan_path, opts.as_json, out);
    }
    if opts.old_claim.is_empty() {
        bail!("--old must be non-empty");
    }
    let actor = opts.by.as_deref().unwrap_or(DEFAULT_CORRECT_ACTOR).trim().to_string();
    if !valid_actor(&actor) {
        bail!("invalid --by actor {actor:?}: expected <producer>/<version> or <kind>:<id>");
    }
    let source_rel = normalize_rel(&opts.source);
    if is_reserved_name(&source_rel) {
        bail!("--source cannot be reserved OKF metadata file `{source_rel}`");
    }
    let source_path = canon_root.join(&source_rel);
    if !source_path.is_file() {
        bail!("authoritative --source file not found: {}", source_path.display());
    }
    is_safe_inside(&canon_root, &source_path)?;
    let source_text = std::fs::read_to_string(&source_path)?;
    let source_doc = crate::bundle::parse_doc_no_links(source_rel.clone(), &source_text);
    if let Some(reason) = historical_reason(&source_rel, &source_doc.meta) {
        bail!("refusing historical --source `{source_rel}` (reason: {reason})");
    }

    let mut md_files: Vec<(String, PathBuf)> = Vec::new();
    for entry in WalkDir::new(&canon_root).follow_links(false).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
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
        md_files.push((rel, path.to_path_buf()));
    }
    md_files.sort_by(|a, b| a.0.cmp(&b.0));

    let now_utc = chrono::Utc::now();
    struct PlannedWrite {
        rel: String,
        path: PathBuf,
        sha256: String,
        new_text: String,
        diff: String,
        is_authoritative: bool,
    }
    let mut planned: Vec<PlannedWrite> = Vec::new();
    let mut historical_preserved: Vec<String> = Vec::new();
    let mut historical_reasons: std::collections::BTreeMap<String, &'static str> = std::collections::BTreeMap::new();

    for (rel, path) in &md_files {
        let raw_bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(_) => continue,
        };
        let Ok(old_text) = String::from_utf8(raw_bytes.clone()) else { continue };
        let doc = crate::bundle::parse_doc_no_links(rel.clone(), &old_text);
        let (bom, fm_opt, body) = split_bom_and_fm(&old_text);
        let _ = bom;

        if rel != &source_rel {
            if let Some(reason) = historical_reason(rel, &doc.meta) {
                if body.contains(&opts.old_claim) {
                    historical_preserved.push(rel.clone());
                    historical_reasons.insert(rel.clone(), reason);
                }
                continue;
            }
            if is_reserved_name(rel) {
                continue;
            }
        }

        if rel == &source_rel {
            let (new_body, count) = replace_in_body(&body, &opts.old_claim, &opts.new_claim, false)
                .map_err(|e| anyhow::anyhow!("{rel}: {e}"))?;
            if count == 0 {
                continue;
            }
            let prefix_len = old_text.len().saturating_sub(body.len());
            let mut updated = format!("{}{new_body}", &old_text[..prefix_len]);
            if fm_opt.is_some() {
                updated = bump_generated_at(&updated, now_utc, &actor);
            }
            let diff = unified_diff(rel, &old_text, &updated);
            planned.push(PlannedWrite {
                rel: rel.clone(),
                path: path.clone(),
                sha256: sha256_hex(&raw_bytes),
                new_text: updated,
                diff,
                is_authoritative: true,
            });
        } else {
            let link_target = relative_link_path(rel, &source_rel);
            let link_rep = format!("[{}]({link_target})", opts.new_claim);
            let (new_body, count) = replace_in_body(&body, &opts.old_claim, &link_rep, true)
                .map_err(|e| anyhow::anyhow!("{rel}: {e}"))?;
            if count == 0 {
                continue;
            }
            let prefix_len = old_text.len().saturating_sub(body.len());
            let mut updated = format!("{}{new_body}", &old_text[..prefix_len]);
            if fm_opt.is_some() {
                updated = bump_generated_at(&updated, now_utc, &actor);
            }
            let diff = unified_diff(rel, &old_text, &updated);
            planned.push(PlannedWrite {
                rel: rel.clone(),
                path: path.clone(),
                sha256: sha256_hex(&raw_bytes),
                new_text: updated,
                diff,
                is_authoritative: false,
            });
        }
    }

    let auth_files: Vec<String> = planned.iter().filter(|p| p.is_authoritative).map(|p| p.rel.clone()).collect();
    let rest_files: Vec<String> = planned.iter().filter(|p| !p.is_authoritative).map(|p| p.rel.clone()).collect();
    if opts.apply && is_short_claim(&opts.old_claim) && rest_files.len() > 1 && !opts.all_matches {
        bail!(
            "refusing --apply for short/numeric claim {:?} affecting {} restatements; pass --all-matches or a more specific phrase",
            opts.old_claim,
            rest_files.len()
        );
    }

    if let Some(plan_dest) = &opts.plan_out {
        let plan_json = json!({
            "schema_version": 1,
            "bundle": canon_root,
            "fact": opts.fact,
            "old_claim": opts.old_claim,
            "new_claim": opts.new_claim,
            "source": source_rel,
            "by": actor,
            "historical_preserved": historical_preserved,
            "historical_reasons": historical_reasons,
            "edits": planned.iter().map(|p| json!({
                "path": p.rel,
                "old_sha256": p.sha256,
                "new_text": p.new_text,
                "diff": p.diff,
                "is_authoritative": p.is_authoritative,
            })).collect::<Vec<_>>(),
        });
        atomic_write(plan_dest, &format!("{}\n", serde_json::to_string_pretty(&plan_json)?))?;
    }

    let mut cas_conflicts: Vec<String> = Vec::new();
    let mut applied = false;

    if opts.apply && !planned.is_empty() {
        for p in &planned {
            let cur_bytes = std::fs::read(&p.path).unwrap_or_default();
            if sha256_hex(&cur_bytes) != p.sha256 {
                cas_conflicts.push(p.rel.clone());
            }
        }
        if cas_conflicts.is_empty() {
            for p in &planned {
                is_safe_inside(&canon_root, &p.path)?;
                let cur_bytes = std::fs::read(&p.path).unwrap_or_default();
                if sha256_hex(&cur_bytes) != p.sha256 {
                    cas_conflicts.push(p.rel.clone());
                    break;
                }
                atomic_write(&p.path, &p.new_text)?;
            }
            if cas_conflicts.is_empty() {
                let msg = format!(
                    "Fact sweep ({}): updated {} authoritative, refactored {} restatement(s), preserved {} historical",
                    opts.fact,
                    auth_files.len(),
                    rest_files.len(),
                    historical_preserved.len()
                );
                crate::log::add_entry(&canon_root, "Update", &msg)?;
                applied = true;
            }
        }
    }

    if opts.as_json {
        let j = json!({
            "fact": opts.fact,
            "stale_claim": opts.old_claim,
            "replacement": opts.new_claim,
            "source": source_rel,
            "by": actor,
            "dry_run": !opts.apply,
            "applied": applied,
            "plan": opts.plan_out,
            "cas_conflict": !cas_conflicts.is_empty(),
            "cas_conflicts": cas_conflicts,
            "authoritative_updated": auth_files,
            "restatements_refactored": rest_files,
            "historical_preserved": historical_preserved,
            "historical_reasons": historical_reasons,
            "diffs": planned.iter().map(|p| json!({"file": p.rel, "diff": p.diff})).collect::<Vec<_>>(),
        });
        writeln!(out, "{}", serde_json::to_string_pretty(&j)?)?;
    } else {
        let mode = if !opts.apply { "Dry run (pass --apply to write)" } else if applied { "Applied" } else if !cas_conflicts.is_empty() { "Aborted (CAS conflict)" } else { "Nothing to update" };
        writeln!(out, "{mode}: fact {:?} ({:?} -> {:?})", opts.fact, opts.old_claim, opts.new_claim)?;
        writeln!(
            out,
            "  {} authoritative, {} living restatement(s), {} historical preserved",
            auth_files.len(),
            rest_files.len(),
            historical_preserved.len()
        )?;
        for h in &historical_preserved {
            let reason = historical_reasons.get(h).copied().unwrap_or("historical");
            writeln!(out, "  [preserved: {reason}] {h}")?;
        }
        for p in &planned {
            write!(out, "\n{}", p.diff)?;
        }
        for c in &cas_conflicts {
            writeln!(out, "  [conflict] {c} changed on disk before apply")?;
        }
    }
    Ok(if !cas_conflicts.is_empty() { 1 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_abc_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn replace_skips_inline_code_fences_and_links() {
        let body = "Use old_val here.\nKeep `old_val` and [old_val](a.md).\n```\nold_val\n```\nDone old_val.\n";
        let (out, n) = replace_in_body(body, "old_val", "[new_val](src.md)", true).unwrap();
        assert_eq!(n, 2);
        assert!(out.contains("Use [new_val](src.md) here."));
        assert!(out.contains("Keep `old_val` and [old_val](a.md)."));
        assert!(out.contains("```\nold_val\n```"));
        assert!(out.contains("Done [new_val](src.md)."));
    }

    #[test]
    fn replace_allows_explicit_backticked_identifier() {
        let body = "Use `profile.ParseAutoAccount` here.\nKeep prose profile.ParseAutoAccount alone.\n```\n`profile.ParseAutoAccount`\n```\n";
        let (out, n) = replace_in_body(
            body,
            "`profile.ParseAutoAccount`",
            "`profile.ParseAccountSelector`",
            true,
        )
        .unwrap();
        assert_eq!(n, 1);
        assert!(out.contains("Use `profile.ParseAccountSelector` here."));
        assert!(out.contains("Keep prose profile.ParseAutoAccount alone."));
        assert!(out.contains("```\n`profile.ParseAutoAccount`\n```"));
    }

    #[test]
    fn replace_protects_multiline_code_comments_indented_and_aborts_unclosed_fence() {
        let body = "<!-- old_val -->\nSee ``wrapped\nold_val`` ok.\n\n    old_val indented\n\nFix old_val now.\n";
        let (out, n) = replace_in_body(body, "old_val", "new_val", true).unwrap();
        assert_eq!(n, 1);
        assert!(out.contains("<!-- old_val -->"));
        assert!(out.contains("``wrapped\nold_val``"));
        assert!(out.contains("    old_val indented"));
        assert!(out.contains("Fix new_val now."));

        let unclosed = "Text old_val\n```\nunclosed\n";
        assert!(replace_in_body(unclosed, "old_val", "new_val", true).is_err());

        let (ver, vn) = replace_in_body("Bump 1.2 not 1.2.3 or 0.1.2.", "1.2", "1.3", true).unwrap();
        assert_eq!(vn, 1);
        assert_eq!(ver, "Bump 1.3 not 1.2.3 or 0.1.2.");
    }

    #[test]
    fn bump_generated_at_advances_past_same_second_verification() {
        let doc = "---\ntitle: T\ntype: Concept\ngenerated: { by: a/1, at: '2026-12-01T10:00:00Z' }\nverified:\n  - { by: 'human:sam', at: '2026-12-01T10:00:00Z' }\n---\nBody\n";
        let ts = chrono::DateTime::parse_from_rfc3339("2026-12-01T10:00:00Z").unwrap().with_timezone(&chrono::Utc);
        let updated = bump_generated_at(doc, ts, DEFAULT_CORRECT_ACTOR);
        let parsed = crate::bundle::parse_doc_no_links("a.md".into(), &updated);
        assert!(parsed.meta.stale_verification, "expected stale_verification=true after bump: {updated}");
        assert_eq!(parsed.meta.trust_tier, crate::bundle::TrustTier::Unverified);
        assert!(updated.contains(&format!("by: {DEFAULT_CORRECT_ACTOR}")), "{updated}");
    }
}
