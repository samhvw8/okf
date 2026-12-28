//! OKF v0.3 conformance validator, migrator, and timeline repairer.
//! `--migrate`, `--fix-log-order`, and `--fix-timelines` rewrite files in place
//! (LF written, BOM dropped).

use crate::pyc::{self, json_str, path_str, splitlines, strip, lstrip_bom, universal_newlines};
use crate::yaml11::{self, LoadError, Yv};
use anyhow::{Result, anyhow};
use chrono::{NaiveDate, NaiveTime};
use regex::{Captures, Regex};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

const OKF_VERSION: &str = "0.3";
const RECOMMENDED: [&str; 3] = ["title", "description", "tags"];
const STATUS_VALUES: [&str; 3] = ["draft", "stable", "deprecated"];
const ROOT_KEYS: [&str; 6] = ["okf_version", "title", "description", "license", "upkeep", "recursive"];
const MIGRATE_ACTOR: &str = "process:okf-migrate";

static RFC3339: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})(?:[Tt ](\d{2}):(\d{2})(?::(\d{2})(?:\.\d+)?)?(?:([Zz])|([+-])(\d{2}):?(\d{2})))?\n?$").unwrap());
static TS_NO_OFFSET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?\n?$").unwrap());
static ISO_DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})\n?$").unwrap());
static DATE_LIKE_HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:\d+[/.-]\d+[/.-]\d+|(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sep(?:tember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\.?\s+\d{1,2},?\s+\d{4}|\d{1,2}\s+(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sep(?:tember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\.?,?\s+\d{4})"
    )
    .unwrap()
});
static ACTOR_SHAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[^\s:/]+:\S+|\S+/\S+)\n?$").unwrap());
static SCHEME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]*:").unwrap());
static CITATIONS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^#{1,6}[ \t]+Citations[ \t]*$").unwrap());
static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^#{1,6}[ \t]").unwrap());
static FOOTNOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\^([^\]\s]+)\]").unwrap());
// The Python patterns carry a (?<!\!) lookbehind; find_links() applies it by hand.
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\[[^\]]*\]\(([^)\s]+)(?:\s+"[^"]*")?\)"#).unwrap());
static MD_LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\[([^\]]+)\]\(([^)\s]+)(?:\s+"[^"]*")?\)"#).unwrap());
static TIMESTAMP_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^timestamp:[ \t]*(.+?)[ \t]*$").unwrap());
static OKF_VERSION_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?m)^(okf_version:[ \t]*)(?:"0\.[12]"|'0\.[12]'|0\.[12])([ \t]+#.*|[ \t]*)$"#).unwrap());

#[derive(Default)]
struct Report {
    errors: Vec<String>,
    warnings: Vec<String>,
    concepts: usize,
    indexes: usize,
    logs: usize,
}

impl Report {
    fn err(&mut self, rel: &str, msg: &str) {
        self.errors.push(format!("{}: {}", rel, msg));
    }
    fn warn(&mut self, rel: &str, msg: &str) {
        self.warnings.push(format!("{}: {}", rel, msg));
    }
}

/// dict.get(key) where a stored None counts as absent (the `is None` tests).
fn nn(o: Option<&Yv>) -> Option<&Yv> {
    match o {
        Some(Yv::Null) | None => None,
        other => other,
    }
}

/// str(dict.get(key, default)): a missing key gives the default, a null gives "None".
fn sv_default(o: Option<&Yv>, default: &str) -> String {
    match o {
        None => default.to_string(),
        Some(v) => v.py_str(),
    }
}

/// `key in dict`.
fn has(m: &Yv, key: &str) -> bool {
    m.get(key).is_some()
}

/// Python's str.lower() for the one case that matters in re.IGNORECASE: long s.
fn fold(c: char) -> char {
    if c == '\u{17f}' { 's' } else { c.to_lowercase().next().unwrap_or(c) }
}

/// ACTOR_HUMANISH: ^(?:human|process)(?![A-Za-z0-9_]) under IGNORECASE.
fn humanish(s: &str) -> bool {
    let chars: Vec<char> = s.chars().map(fold).collect();
    for w in ["human", "process"] {
        let wc: Vec<char> = w.chars().collect();
        if chars.len() >= wc.len() && chars[..wc.len()] == wc[..] {
            let next = chars.get(wc.len()).copied();
            let boundary = match next {
                Some(c) => !(c.is_ascii_alphanumeric() || c == '_'),
                None => true,
            };
            if boundary {
                return true;
            }
        }
    }
    false
}

/// The `re.match` of a pattern with a lookbehind, applied the way findall() does.
fn find_links(re: &Regex, text: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos <= text.len() {
        let Some(c) = re.captures_at(text, pos) else { break };
        let m = c.get(0).unwrap();
        if m.start() > 0 && text.as_bytes()[m.start() - 1] == b'!' {
            pos = m.start() + 1;
            continue;
        }
        out.push((1..c.len()).map(|g| c.get(g).map(|x| x.as_str().to_string()).unwrap_or_default()).collect());
        pos = m.end();
    }
    out
}

/// CODE_SPAN.sub("", text): (`+)(?!`)(content)(?<!`)\1(?!`) with DOTALL and a
/// blank-line guard on the content. Done by hand: the regex crate has no backrefs.
fn strip_code_spans(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = String::new();
    let mut i = 0;
    let mut last = 0;
    while i < n {
        if chars[i] == '`' && (i == 0 || chars[i - 1] != '`') {
            let mut run = 0;
            while i + run < n && chars[i + run] == '`' {
                run += 1;
            }
            if let Some(end) = find_span_close(&chars, i + run, run) {
                out.extend(&chars[last..i]);
                i = end;
                last = end;
                continue;
            }
            i += run;
            continue;
        }
        i += 1;
    }
    out.extend(&chars[last..]);
    out
}

fn begins_blank_line(chars: &[char], q: usize) -> bool {
    if chars.get(q) != Some(&'\n') {
        return false;
    }
    let mut k = q + 1;
    while k < chars.len() && (chars[k] == ' ' || chars[k] == '\t') {
        k += 1;
    }
    chars.get(k) == Some(&'\n')
}

fn find_span_close(chars: &[char], start: usize, run: usize) -> Option<usize> {
    let n = chars.len();
    let mut j = start;
    loop {
        if j >= n || begins_blank_line(chars, j) {
            return None;
        }
        j += 1;
        if j + run <= n
            && chars[j..j + run].iter().all(|&c| c == '`')
            && chars[j - 1] != '`'
            && (j + run == n || chars[j + run] != '`')
        {
            return Some(j + run);
        }
    }
}

/// Fence opener or closer as FENCE_RUN matches it: up to 3 spaces, then 3+ ` or ~.
/// Returns the byte range of the fence run within the line.
fn fence_run(line: &str) -> Option<(usize, usize)> {
    let b = line.as_bytes();
    let mut k = 0;
    while k < b.len() && k < 3 && b[k] == b' ' {
        k += 1;
    }
    if k >= b.len() || (b[k] != b'`' && b[k] != b'~') {
        return None;
    }
    let c = b[k];
    let mut e = k;
    while e < b.len() && b[e] == c {
        e += 1;
    }
    if e - k >= 3 { Some((k, e)) } else { None }
}

fn strip_code(body: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut fence: Option<&str> = None;
    for line in splitlines(body, false) {
        let m = fence_run(line);
        if let Some(open) = fence {
            if let Some((s, e)) = m {
                let run = &line[s..e];
                if run.as_bytes()[0] == open.as_bytes()[0] && run.len() >= open.len() && strip(&line[e..]).is_empty() {
                    fence = None;
                }
            }
            continue;
        }
        if let Some((s, e)) = m {
            let run = &line[s..e];
            let backtick_later = run.starts_with('`') && line[e..].contains('`');
            if !backtick_later {
                fence = Some(run);
                continue;
            }
        }
        kept.push(line);
    }
    strip_code_spans(&kept.join("\n"))
}

pub fn split_frontmatter(text: &str) -> (Option<String>, String) {
    if !text.starts_with("---") {
        return (None, text.to_string());
    }
    let lines = splitlines(text, true);
    if strip(lines[0]) != "---" {
        return (None, text.to_string());
    }
    for i in 1..lines.len() {
        if strip(lines[i]) == "---" {
            return (Some(lines[1..i].concat()), lines[i + 1..].concat());
        }
    }
    (None, text.to_string())
}

/// _read_text: a bad file is a per-file error, not a crash.
fn read_text(path: &Path, rel: &str, r: &mut Report) -> Option<String> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            r.err(rel, &format!("cannot read file: {}", e));
            return None;
        }
    };
    match pyc::decode_utf8_py(&bytes) {
        Ok(s) => Some(lstrip_bom(&universal_newlines(s)).to_string()),
        Err(msg) => {
            r.err(rel, &format!("cannot read file: {}", msg));
            None
        }
    }
}

fn check_actor(actor_raw: &str, where_: &str, rel: &str, r: &mut Report) {
    let actor = strip(actor_raw);
    if actor.is_empty() {
        return;
    }
    if humanish(actor) && !actor.starts_with("human:") && !actor.starts_with("process:") {
        r.warn(rel, &format!("§7 `{}` `{}` is a near-miss of `human:`/`process:` — §5.3 keys trust tiers off that exact lowercase prefix, so this silently reads as an agent", where_, actor));
    } else if !ACTOR_SHAPE.is_match(actor) {
        r.warn(rel, &format!("§7 `{}` `{}` matches no actor shape (`human:<id>`, `process:<id>`, or `<producer>/<version>`)", where_, actor));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TsError {
    NoOffset,
    Impossible,
    Invalid,
}

fn parse_iso_date_only(s: &str) -> Option<NaiveDate> {
    let caps = ISO_DATE.captures(strip(s))?;
    let y: i32 = caps[1].parse().ok()?;
    let m: u32 = caps[2].parse().ok()?;
    let d: u32 = caps[3].parse().ok()?;
    NaiveDate::from_ymd_opt(y, m, d)
}

fn parse_timestamp_utc(s: &str) -> std::result::Result<i64, TsError> {
    let trimmed = strip(s);
    let Some(caps) = RFC3339.captures(trimmed) else {
        return Err(if TS_NO_OFFSET.is_match(trimmed) { TsError::NoOffset } else { TsError::Invalid });
    };
    let y: i32 = caps[1].parse().map_err(|_| TsError::Invalid)?;
    let m: u32 = caps[2].parse().map_err(|_| TsError::Invalid)?;
    let d: u32 = caps[3].parse().map_err(|_| TsError::Invalid)?;
    let date = NaiveDate::from_ymd_opt(y, m, d).ok_or(TsError::Impossible)?;
    let Some(hh_m) = caps.get(4) else {
        let dt = date.and_hms_opt(0, 0, 0).ok_or(TsError::Impossible)?;
        return Ok(dt.and_utc().timestamp());
    };
    let hh: u32 = hh_m.as_str().parse().map_err(|_| TsError::Invalid)?;
    let mm: u32 = caps.get(5).unwrap().as_str().parse().map_err(|_| TsError::Invalid)?;
    let ss: u32 = caps.get(6).map(|m| m.as_str().parse().unwrap_or(99)).unwrap_or(0);
    if hh > 23 || mm > 59 || ss > 60 {
        return Err(TsError::Impossible);
    }
    let time = NaiveTime::from_hms_opt(hh, mm, ss.min(59)).ok_or(TsError::Impossible)?;
    let base_utc = date.and_time(time).and_utc().timestamp() + if ss == 60 { 1 } else { 0 };
    if caps.get(7).is_some() {
        return Ok(base_utc);
    }
    let sign = if caps.get(8).is_some_and(|m| m.as_str() == "-") { -1i64 } else { 1i64 };
    let tzh: i64 = caps.get(9).unwrap().as_str().parse().map_err(|_| TsError::Invalid)?;
    let tzm: i64 = caps.get(10).unwrap().as_str().parse().map_err(|_| TsError::Invalid)?;
    if tzh > 23 || tzm > 59 {
        return Err(TsError::Impossible);
    }
    Ok(base_utc - sign * (tzh * 3600 + tzm * 60))
}

fn check_instant(value: Option<&Yv>, where_: &str, rel: &str, r: &mut Report) {
    if let Some(v) = value {
        let s = v.py_str();
        match parse_timestamp_utc(&s) {
            Ok(_) => {}
            Err(TsError::NoOffset) => {
                r.warn(
                    rel,
                    &format!("§5 `{}` `{}` lacks the required offset (`Z` or `±HH:MM`)", where_, s),
                );
            }
            Err(TsError::Impossible) => {
                r.warn(
                    rel,
                    &format!("§5 `{}` `{}` has the shape of a timestamp but names no real date, time or instant", where_, s),
                );
            }
            Err(TsError::Invalid) => {
                r.warn(rel, &format!("§5.2 `{}` `{}` is not an RFC 3339 timestamp", where_, s));
            }
        }
    }
}

fn check_trust(meta: &Yv, rel: &str, r: &mut Report) {
    let mut gen_utc: Option<i64> = None;
    match nn(meta.get("generated")) {
        None => {
            if has(meta, "timestamp") {
                r.warn(rel, "legacy v0.1 `timestamp`: v0.2 and later record the last content change as `generated: {by, at}` (Appendix B)");
            } else {
                r.warn(rel, "recommended field `generated` is absent (§5.2)");
            }
        }
        Some(genr) if !genr.is_map() => {
            r.warn(rel, "§5.2 `generated` must be a mapping with `by` and `at`");
        }
        Some(genr) => {
            let by = sv_default(genr.get("by"), "");
            if strip(&by).is_empty() {
                r.warn(rel, "§5.2 `generated.by` is required within `generated`");
            } else {
                check_actor(&by, "generated.by", rel, r);
                let gen_at = nn(genr.get("at"));
                check_instant(gen_at, "generated.at", rel, r);
                if let Some(v) = gen_at {
                    gen_utc = parse_timestamp_utc(&v.py_str()).ok();
                }
            }
        }
    }
    let ver = match nn(meta.get("verified")) {
        None => return,
        Some(v) => v,
    };
    let entries: Vec<&Yv> = match ver {
        Yv::Map(_) => vec![ver],
        Yv::Seq(items) => items.iter().collect(),
        _ => {
            r.warn(rel, "§5.2 `verified` must be a `{by, at}` mapping or a list of them");
            return;
        }
    };
    for (i, entry) in entries.iter().enumerate() {
        let by = if entry.is_map() { sv_default(entry.get("by"), "") } else { String::new() };
        if !(entry.is_map() && !strip(&by).is_empty()) {
            r.warn(rel, "§5.2 every `verified` entry needs a `by` actor");
            continue;
        }
        check_actor(&by, &format!("verified[{}].by", i), rel, r);
        match nn(entry.get("at")) {
            None => {
                r.warn(
                    rel,
                    &format!("§5.2 `verified[{}]` has no `at`: both `by` and `at` are REQUIRED", i),
                );
            }
            Some(at_val) => {
                check_instant(Some(at_val), &format!("verified[{}].at", i), rel, r);
                if let (Some(gt), Ok(vt)) = (gen_utc, parse_timestamp_utc(&at_val.py_str())) {
                    if vt < gt {
                        r.warn(
                            rel,
                            &format!("§5.3 `verified[{}].at` precedes `generated.at`: only current verifications count toward the trust tier", i),
                        );
                    }
                }
            }
        }
    }
}

fn check_lifecycle(meta: &Yv, dir_abs: &Path, bundle_abs: &Path, rel: &str, legacy: bool, r: &mut Report) -> Result<()> {
    let mut is_deprecated = false;
    if let Some(status) = nn(meta.get("status")) {
        match status {
            Yv::Str(s) if STATUS_VALUES.contains(&s.as_str()) => {
                is_deprecated = s == "deprecated";
            }
            Yv::Seq(_) => return Err(anyhow!("TypeError: unhashable type: 'list'")),
            Yv::Map(_) => return Err(anyhow!("TypeError: unhashable type: 'dict'")),
            other => r.warn(rel, &format!("§5.4 unknown `status` `{}` (expected deprecated|draft|stable)", other.py_str())),
        }
    }
    if let Some(sup) = nn(meta.get("superseded_by")) {
        if !strip(&sup.py_str()).is_empty() {
            if !is_deprecated {
                r.warn(rel, "§5.4 `superseded_by` has meaning only with `status: deprecated`");
            }
            check_path_field("superseded_by", Some(sup), dir_abs, bundle_abs, rel, legacy, r);
        }
    }
    if let Some(stale) = nn(meta.get("stale_after")) {
        let s = stale.py_str();
        if parse_timestamp_utc(&s).is_err() {
            r.warn(rel, &format!("§5.5 `stale_after` `{}` is not an ISO 8601 datetime (a bare date is tolerated)", s));
        }
    }
    Ok(())
}

fn check_window(window: Option<&Yv>, where_: &str, rel: &str, r: &mut Report) {
    let w = match nn(window) {
        None => return,
        Some(w) => w,
    };
    if !w.is_map() {
        r.warn(rel, &format!("§5.1 `{}` `usage_window` must be a `{{from, to}}` mapping", where_));
        return;
    }
    for bound in ["from", "to"] {
        match nn(w.get(bound)) {
            None => r.warn(rel, &format!("§5.1 `{}` `usage_window` is missing `{}`", where_, bound)),
            Some(v) => {
                let s = v.py_str();
                if parse_timestamp_utc(&s).is_err() {
                    r.warn(rel, &format!("§5.1 `{}` `usage_window.{}` `{}` is not an ISO 8601 datetime (a bare date is tolerated)", where_, bound, s));
                }
            }
        }
    }
}

fn check_sources(meta: &Yv, body: &str, rel: &str, r: &mut Report) {
    if CITATIONS.is_match(body) {
        r.warn(rel, "legacy v0.1 `# Citations` body list: v0.2 and later record provenance in the `sources` frontmatter (Appendix B)");
    }
    let srcs = match nn(meta.get("sources")) {
        None => return,
        Some(s) => s,
    };
    let items = match srcs {
        Yv::Seq(v) => v,
        _ => {
            r.warn(rel, "§5.1 `sources` must be a list of entries");
            return;
        }
    };
    let mut ids: HashSet<String> = HashSet::new();
    for (i, src) in items.iter().enumerate() {
        if !src.is_map() {
            r.warn(rel, &format!("§5.1 `sources[{}]` must be a mapping", i));
            continue;
        }
        let resource = sv_default(src.get("resource"), "");
        if strip(&resource).is_empty() {
            r.warn(rel, &format!("§5.1 `sources[{}]` is missing the required `resource`", i));
        }
        if has(src, "id") {
            ids.insert(sv_default(src.get("id"), ""));
        }
        if let Some(author) = nn(src.get("author")) {
            check_actor(&author.py_str(), &format!("sources[{}].author", i), rel, r);
        }
        let window: Option<&Yv> = if has(src, "usage_window") {
            src.get("usage_window")
        } else {
            meta.get("usage_window")
        };
        if nn(src.get("usage_count")).is_some() && nn(window).is_none() {
            r.warn(rel, &format!("§5.1 `sources[{}].usage_count` has no `usage_window` framing it (a sibling of `sources`, or on the entry)", i));
        }
        check_window(window, &format!("sources[{}]", i), rel, r);
        if let Some(lm) = nn(src.get("last_modified")) {
            let s = lm.py_str();
            if parse_timestamp_utc(&s).is_err() {
                r.warn(rel, &format!("§5.1 `sources[{}].last_modified` `{}` is not an ISO 8601 datetime (a bare date is tolerated)", i, s));
            }
        }
    }
    let stripped = strip_code(body);
    let labels: BTreeSet<String> = FOOTNOTE.captures_iter(&stripped).map(|c| c[1].to_string()).collect();
    for label in labels {
        if !ids.contains(&label) {
            r.warn(rel, &format!("§5.1 footnote `[^{}]` matches no `sources[].id`", label));
        }
    }
}

/// Python's str.join-free lexical normalisation of an absolute path: drops `.`, pops `..`.
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn check_path_field(
    where_: &str,
    target_val: Option<&Yv>,
    dir_abs: &Path,
    bundle_abs: &Path,
    rel: &str,
    legacy: bool,
    r: &mut Report,
) {
    let Some(target) = nn(target_val) else { return };
    let t_raw = strip(&target.py_str()).to_string();
    if t_raw.is_empty() || SCHEME.is_match(&t_raw) || t_raw.starts_with("mailto:") {
        return;
    }
    let bare = t_raw.split('#').next().unwrap_or("");
    if bare.is_empty() {
        return;
    }
    #[cfg(not(feature = "python-parity"))]
    let decoded = crate::bundle::percent_decode(bare);
    #[cfg(not(feature = "python-parity"))]
    let bare = decoded.as_str();
    if bare.starts_with('/') {
        let candidate = lexical(&bundle_abs.join(bare.trim_start_matches('/')));
        if candidate.starts_with(bundle_abs) && !candidate.exists() {
            r.warn(rel, &format!("§6.2 `{}` points at `{}`, which does not exist", where_, bare));
        }
        return;
    }
    let rel_cand = lexical(&dir_abs.join(bare));
    if !rel_cand.starts_with(bundle_abs) {
        return;
    }
    if rel_cand.exists() {
        return;
    }
    let root_cand = lexical(&bundle_abs.join(bare));
    if root_cand.starts_with(bundle_abs) && root_cand.exists() {
        if legacy {
            r.warn(
                rel,
                &format!(
                    "§6.2 `{}` `{}` resolves only from the bundle root (the v0.2 reading, kept by the §12.1 fallback): v0.3 resolves a bare value from the file's directory, so `/{}` is required to keep this meaning under v0.3",
                    where_, bare, bare
                ),
            );
        } else {
            r.warn(
                rel,
                &format!(
                    "§6.2 `{}` `{}` names no file from this file's directory. Both path forms are valid (§13.2): if the bundle-root file is meant, did you mean `/{}`?",
                    where_, bare, bare
                ),
            );
        }
        return;
    }
    r.warn(rel, &format!("§6.2 `{}` points at `{}`, which does not exist", where_, bare));
}

fn check_computation(meta: &Yv, dir_abs: &Path, bundle_abs: &Path, rel: &str, legacy: bool, r: &mut Report) {
    let runtime = sv_default(meta.get("runtime"), "");
    if strip(&runtime).is_empty() {
        r.warn(rel, "§10.2 an Attested Computation concept requires `runtime`");
    }
    if let Some(params) = nn(meta.get("parameters")) {
        let entries: Vec<&Yv> = match params {
            Yv::Map(_) => vec![params],
            Yv::Seq(items) => items.iter().collect(),
            _ => {
                r.warn(rel, "§10.2 `parameters` must be a list of `{name, type, required}`");
                Vec::new()
            }
        };
        for (i, entry) in entries.iter().enumerate() {
            let mut missing = Vec::new();
            for key in ["name", "type"] {
                let ok = entry.is_map()
                    && nn(entry.get(key)).is_some_and(|v| !strip(&v.py_str()).is_empty());
                if !ok {
                    missing.push(format!("`{key}`"));
                }
            }
            if !missing.is_empty() {
                r.warn(
                    rel,
                    &format!("§10.2 `parameters[{}]` needs `name` and `type` (missing {})", i, missing.join(", ")),
                );
            }
        }
    }
    let mut fields: Vec<(String, Option<&Yv>)> = vec![("computation".to_string(), meta.get("computation"))];
    for key in ["executor", "attester"] {
        if let Some(block) = meta.get(key) {
            if block.is_map() {
                fields.push((format!("{}.resource", key), block.get("resource")));
            }
        }
    }
    for (where_, target) in fields {
        check_path_field(&where_, target, dir_abs, bundle_abs, rel, legacy, r);
    }
}

/// True when `path` is a concept `.md` file (or any `.md` with `type`) — returns whether it is a concept.
fn check_concept(path: &Path, rel: &str, bundle_abs: &Path, dir_abs: &Path, legacy: bool, r: &mut Report) -> Result<bool> {
    let Some(text) = read_text(path, rel, r) else { return Ok(false) };
    let (raw, body) = split_frontmatter(&text);
    let Some(raw) = raw else {
        r.warn(rel, "§3.2 no frontmatter: skipped as a non-concept (add frontmatter with a `type` to make it one)");
        return Ok(false);
    };
    let meta = match yaml11::safe_load_strict(&raw) {
        Ok(Yv::Null) => Yv::Map(Vec::new()),
        Ok(m) => m,
        Err(LoadError::Yaml(e)) => {
            if e.starts_with("duplicate key ") {
                r.err(rel, &format!("§4 frontmatter has a {e} (YAML 1.2 requires unique keys)"));
            } else {
                r.err(rel, &format!("§11.1 frontmatter is not valid YAML: {}", e).replace('\n', " "));
            }
            return Ok(false);
        }
        Err(LoadError::Fatal(e)) => return Err(anyhow!(e)),
    };
    if !meta.is_map() {
        r.err(rel, "§11.1 frontmatter must be a YAML mapping");
        return Ok(false);
    }
    let type_val = meta.get("type");
    let type_str = match type_val {
        Some(Yv::Str(s)) if !strip(s).is_empty() => Some(s.clone()),
        _ => None,
    };
    if type_str.is_none() {
        r.warn(rel, "§3.2 frontmatter has no non-empty string `type`: skipped as a non-concept");
        return Ok(false);
    }
    r.concepts += 1;
    for key in RECOMMENDED {
        if !has(&meta, key) {
            r.warn(rel, &format!("recommended field `{}` is absent (§4.1)", key));
        }
    }
    check_trust(&meta, rel, r);
    check_lifecycle(&meta, dir_abs, bundle_abs, rel, legacy, r)?;
    check_sources(&meta, &body, rel, r);
    if let Some(t) = &type_str {
        if strip(t) == "Attested Computation" {
            check_computation(&meta, dir_abs, bundle_abs, rel, legacy, r);
        }
    }
    Ok(true)
}

fn parse_semver_pair(s: &str) -> Option<(u32, u32)> {
    let s = strip(s).trim_start_matches(['v', 'V']);
    let mut parts = s.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor_raw = parts.next()?;
    let minor_digits: String = minor_raw.chars().take_while(|c| c.is_ascii_digit()).collect();
    let minor: u32 = minor_digits.parse().ok()?;
    Some((major, minor))
}

fn bundle_is_legacy(bundle: &Path) -> bool {
    let idx = bundle.join("index.md");
    let Ok(bytes) = fs::read(&idx) else { return true };
    let Ok(text) = pyc::decode_utf8_py(&bytes) else { return true };
    let text = lstrip_bom(&universal_newlines(text)).to_string();
    let (Some(raw), _) = split_frontmatter(&text) else { return true };
    let Ok(meta) = yaml11::safe_load_strict(&raw) else { return true };
    let Some(declared) = nn(meta.get("okf_version")) else { return true };
    match parse_semver_pair(&declared.py_str()) {
        Some((maj, min)) => (maj, min) <= (0, 2),
        None => false,
    }
}

fn check_index(path: &Path, rel: &str, is_root: bool, r: &mut Report) -> Result<()> {
    r.indexes += 1;
    let Some(text) = read_text(path, rel, r) else { return Ok(()) };
    let (raw, _) = split_frontmatter(&text);
    let Some(raw) = raw else { return Ok(()) };
    let loaded = match yaml11::safe_load_strict(&raw) {
        Ok(m) => m,
        Err(LoadError::Yaml(e)) => {
            if is_root {
                if e.starts_with("duplicate key ") {
                    r.err(rel, &format!("§4 frontmatter has a {e} (YAML 1.2 requires unique keys)"));
                } else {
                    r.err(rel, &format!("§11.1 root index.md frontmatter is not valid YAML: {}", e).replace('\n', " "));
                }
            } else {
                r.err(rel, "§11.1 the leading `---` block is not a YAML mapping, and an index.md below the bundle root has no frontmatter (§8): remove it");
            }
            return Ok(());
        }
        Err(LoadError::Fatal(e)) => return Err(anyhow!(e)),
    };
    if !is_root {
        match &loaded {
            Yv::Null => return Ok(()), // empty `---` rules
            Yv::Map(_) => {
                if has(&loaded, "okf_version") {
                    r.err(rel, "§8 an index.md below the bundle root has no frontmatter, and this one declares `okf_version`: it looks like a nested bundle root, so validate that directory separately (§11.1 rule 2)");
                } else {
                    r.err(rel, "§8 an index.md below the bundle root has no frontmatter: remove the block (§11.1 rule 2)");
                }
            }
            _ => {
                r.err(rel, "§11.1 the leading `---` block is not a YAML mapping, and an index.md below the bundle root has no frontmatter (§8): remove it");
            }
        }
        return Ok(());
    }
    // `yaml.safe_load(raw) or {}`: a falsy document becomes an empty mapping.
    let meta = if loaded.truthy() { loaded } else { Yv::Map(Vec::new()) };
    let Yv::Map(pairs) = &meta else {
        return Err(anyhow!("AttributeError: non-mapping root index.md frontmatter"));
    };
    let mut extra: Vec<Yv> = pairs
        .iter()
        .map(|(k, _)| k.clone())
        .filter(|k| !matches!(k, Yv::Str(s) if ROOT_KEYS.contains(&s.as_str()) || s.starts_with("x-")))
        .collect();
    if !extra.is_empty() {
        let sorted = sort_keys(&mut extra)?;
        r.warn(rel, &format!("§8.1 root index.md frontmatter has unknown key(s) {}: name extensions `x-<producer>-<name>` (§4.1)", sorted.py_repr()));
    }
    if let Some(declared) = nn(meta.get("okf_version")) {
        let s = declared.py_str();
        if s != OKF_VERSION {
            match parse_semver_pair(&s) {
                Some((maj, min)) if (maj, min) <= (0, 2) => {
                    r.warn(rel, &format!("§12.1 bundle declares `okf_version: \"{}\"`, older than v{}: checked as v{} with §12.1 fallbacks", s, OKF_VERSION, OKF_VERSION));
                }
                _ => {
                    r.warn(rel, &format!("§12 bundle declares `okf_version: \"{}\"`; checked against v{}", s, OKF_VERSION));
                }
            }
        }
    }
    Ok(())
}

/// sorted() over dict keys: strings, or numbers; anything else is a TypeError.
fn sort_keys(keys: &mut [Yv]) -> Result<Yv> {
    let all_str = keys.iter().all(|k| matches!(k, Yv::Str(_)));
    let numeric = |k: &Yv| match k {
        Yv::Int(n) => Some(*n as f64),
        Yv::BigInt(s) => s.parse::<f64>().ok(),
        Yv::Float(f) => Some(*f),
        Yv::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    };
    if all_str {
        keys.sort_by(|a, b| a.py_str().cmp(&b.py_str()));
    } else if keys.iter().all(|k| numeric(k).is_some()) {
        keys.sort_by(|a, b| numeric(a).partial_cmp(&numeric(b)).unwrap_or(std::cmp::Ordering::Equal));
    } else {
        return Err(anyhow!("TypeError: '<' not supported between instances of the key types"));
    }
    Ok(Yv::Seq(keys.to_vec()))
}

fn check_log(path: &Path, rel: &str, r: &mut Report) {
    r.logs += 1;
    let Some(text) = read_text(path, rel, r) else { return };
    let (raw, mut body) = split_frontmatter(&text);
    if let Some(raw) = raw {
        match yaml11::safe_load_strict(&raw) {
            Ok(Yv::Null) => body = text.clone(), // leading `---` rules
            Ok(Yv::Map(_)) => r.err(rel, "§9 log.md has no frontmatter: remove the block (§11.1 rule 2)"),
            _ => r.err(rel, "§11.1 the leading `---` block is not a YAML mapping, and log.md has no frontmatter (§9): remove it"),
        }
    }
    let mut dates: Vec<String> = Vec::new();
    let mut fence: Option<&str> = None;
    for line in splitlines(&body, false) {
        let m = fence_run(line);
        if let Some(open) = fence {
            if let Some((s, e)) = m {
                let run = &line[s..e];
                if run.as_bytes()[0] == open.as_bytes()[0] && run.len() >= open.len() && strip(&line[e..]).is_empty() {
                    fence = None;
                }
            }
            continue;
        }
        if let Some((s, e)) = m {
            let run = &line[s..e];
            if !(run.starts_with('`') && line[e..].contains('`')) {
                fence = Some(run);
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix("## ") {
            let heading = strip(rest);
            if ISO_DATE.is_match(heading) && parse_iso_date_only(heading).is_some() {
                dates.push(heading.to_string());
            } else if DATE_LIKE_HEADING.is_match(heading) {
                r.err(rel, &format!("§9 date heading `{}` is not an ISO 8601 `YYYY-MM-DD` date (§11.1 rule 2)", heading));
            } else {
                r.warn(rel, &format!("§9 heading `## {}` is not a `YYYY-MM-DD` date heading: §9 groups log.md entries under ISO 8601 date headings", heading));
            }
        }
    }
    for w in dates.windows(2) {
        if w[1] > w[0] {
            r.warn(
                rel,
                &format!(
                    "§9 date `{}` comes after older date `{}`; log.md is newest first (repair: --fix-log-order)",
                    w[1], w[0]
                ),
            );
            break;
        }
    }
    let mut seen: HashSet<&str> = HashSet::new();
    for d in &dates {
        if !seen.insert(d.as_str()) {
            r.warn(
                rel,
                &format!("§9 date heading `{}` appears more than once (repair: --fix-log-order)", d),
            );
            break;
        }
    }
}

/// collect_link_targets: fails soft, reads without BOM stripping.
fn collect_link_targets(path: &Path) -> Vec<String> {
    let Ok(bytes) = fs::read(path) else { return Vec::new() };
    let Ok(text) = pyc::decode_utf8_py(&bytes) else { return Vec::new() };
    let text = universal_newlines(text);
    let mut in_fence = false;
    let mut targets = Vec::new();
    for line in splitlines(&text, false) {
        let s = strip(line);
        if s.starts_with("```") || s.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        for caps in find_links(&LINK, line) {
            targets.push(caps[0].clone());
        }
    }
    targets
}

fn rel_of(p: &Path, root: &Path) -> String {
    match p.strip_prefix(root) {
        Ok(rest) => {
            let parts: Vec<String> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            if parts.is_empty() { ".".to_string() } else { parts.join("/") }
        }
        Err(_) => p.to_string_lossy().into_owned(),
    }
}

/// Resolve `rel` from canonical `base` like Python's `(base / rel).resolve()`:
/// follows symlinks component-by-component without altering non-symlink NFC/NFD names.
fn resolve_path_py(base: &Path, rel: &str) -> PathBuf {
    let mut cur = base.to_path_buf();
    for part in rel.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            cur.pop();
        } else {
            cur.push(part);
            let is_sym = fs::symlink_metadata(&cur)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            if is_sym {
                if let Ok(canon) = fs::canonicalize(&cur) {
                    cur = canon;
                }
            }
        }
    }
    cur
}

fn check_links(bundle_abs: &Path, files: &[(PathBuf, String)], r: &mut Report) {
    let existing: HashSet<String> = files.iter().map(|(_, rel)| rel.clone()).collect();
    for (path, rel) in files {
        let dir_abs = bundle_abs.join(rel.rsplit_once('/').map(|x| x.0).unwrap_or(""));
        for target in collect_link_targets(path) {
            let t = target.split('#').next().unwrap_or("");
            if t.is_empty() || t.ends_with('/') {
                continue;
            }
            if SCHEME.is_match(t) || t.starts_with("mailto:") {
                continue;
            }
            if !t.ends_with(".md") {
                continue;
            }
            let resolved = if t.starts_with('/') {
                t.trim_start_matches('/').to_string()
            } else {
                let cand = resolve_path_py(&dir_abs, t);
                if cand.starts_with(bundle_abs) {
                    rel_of(&cand, bundle_abs)
                } else {
                    t.to_string()
                }
            };
            if !existing.contains(&resolved) {
                #[cfg(not(feature = "python-parity"))]
                {
                    let decoded = crate::bundle::percent_decode(&resolved);
                    if existing.contains(&decoded) {
                        continue;
                    }
                }
                let on_disk = if t.starts_with('/') {
                    bundle_abs.join(t.trim_start_matches('/'))
                } else {
                    resolve_path_py(&dir_abs, t)
                };
                if on_disk.starts_with(bundle_abs) && on_disk.is_file() {
                    continue;
                }
                #[cfg(not(feature = "python-parity"))]
                {
                    let decoded_t = crate::bundle::percent_decode(t);
                    let on_disk_dec = if decoded_t.starts_with('/') {
                        bundle_abs.join(decoded_t.trim_start_matches('/'))
                    } else {
                        resolve_path_py(&dir_abs, &decoded_t)
                    };
                    if on_disk_dec.starts_with(bundle_abs) && on_disk_dec.is_file() {
                        continue;
                    }
                }
                r.warn(rel, &format!("cross-link target not found: `{}` (tolerated under §6.1)", target));
            }
        }
    }
}

/// Walk like Path.rglob("*.md"): every entry whose name ends in .md, files or
/// directories, descending into real directories but not symlinked ones.
fn rglob_md(root: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    walk_md(root, &mut out)?;
    Ok(out)
}

fn walk_md(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => continue,
            Err(e) => return Err(e.into()),
        };
        let fname = entry.file_name();
        let fname_str = fname.to_string_lossy();
        if fname_str.starts_with('.') {
            continue;
        }
        let p = entry.path();
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            walk_md(&p, out)?;
        }
        if fname_str.ends_with(".md") {
            out.push(p);
        }
    }
    Ok(())
}

/// Sorted (Path order: component by component) regular .md files with their bundle-relative names.
fn md_files(bundle: &Path) -> Result<Vec<(PathBuf, String)>> {
    let mut found: Vec<PathBuf> = rglob_md(bundle)?
        .into_iter()
        .filter(|p| fs::metadata(p).map(|m| m.is_file()).unwrap_or(false))
        .collect();
    found.sort_by(|a, b| a.strip_prefix(bundle).unwrap_or(a).cmp(b.strip_prefix(bundle).unwrap_or(b)));
    Ok(found
        .into_iter()
        .map(|p| {
            let rel = rel_of(&p, bundle);
            (p, rel)
        })
        .collect())
}

fn validate_report(bundle: &Path) -> Result<Report> {
    let mut r = Report::default();
    let bundle_abs = fs::canonicalize(bundle)?;
    let legacy = bundle_is_legacy(&bundle_abs);
    let files = md_files(bundle)?;
    for (path, rel) in &files {
        if !cfg!(feature = "python-parity") && crate::bundle::is_raw_rel(rel) {
            continue;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let parent_rel = rel.rsplit_once('/').map(|x| x.0).unwrap_or("");
        let dir_abs = bundle_abs.join(parent_rel);
        let (kind, check_tl) = if name == "index.md" {
            check_index(path, rel, !rel.contains('/'), &mut r)?;
            (crate::timeline::Kind::Index, true)
        } else if name == "log.md" {
            check_log(path, rel, &mut r);
            (crate::timeline::Kind::Log, true)
        } else {
            let is_concept = check_concept(path, rel, &bundle_abs, &dir_abs, legacy, &mut r)?;
            (crate::timeline::Kind::Concept, is_concept)
        };
        // Timelines are newest first (okf guide): not part of the Python validator.
        if cfg!(feature = "python-parity") || !check_tl {
            continue;
        }
        if let Ok(text) = fs::read_to_string(path) {
            for w in crate::timeline::check(&universal_newlines(&text), kind) {
                r.warn(rel, &w);
            }
        }
    }
    check_links(&bundle_abs, &files, &mut r);
    Ok(r)
}

/// migrate_text: rewrite one file's v0.1/v0.2 constructs. None when nothing changes.
fn migrate_text(text: &str, is_root_index: bool) -> Result<Option<String>> {
    let (raw, body) = match split_frontmatter(text) {
        (Some(raw), body) => (raw, body),
        _ => return Ok(None),
    };
    if is_root_index {
        let replacement = format!("${{1}}\"{}\"${{2}}", OKF_VERSION);
        let new_raw = OKF_VERSION_LINE.replacen(&raw, 1, replacement.as_str()).into_owned();
        return Ok(if new_raw == raw { None } else { Some(format!("---\n{}---\n{}", new_raw, body)) });
    }
    let meta = match yaml11::safe_load(&raw) {
        Ok(m) => m,
        Err(LoadError::Yaml(_)) => return Ok(None),
        Err(LoadError::Fatal(e)) => return Err(anyhow!(e)),
    };
    if !meta.is_map() {
        return Ok(None);
    }
    let mut new_raw = raw.clone();
    let mut new_body = body.clone();
    if !has(&meta, "generated") {
        new_raw = TIMESTAMP_LINE
            .replacen(&new_raw, 1, |caps: &Captures| {
                format!("generated:\n  by: {}\n  at: {}", MIGRATE_ACTOR, &caps[1])
            })
            .into_owned();
    }
    if !has(&meta, "sources") {
        let (r2, b2) = citations_to_sources(&new_raw, &new_body);
        new_raw = r2;
        new_body = b2;
    }
    if new_raw == raw && new_body == body {
        return Ok(None);
    }
    Ok(Some(format!("---\n{}---\n{}", new_raw, new_body)))
}

/// Hoist a v0.1 `# Citations` list into the `sources` family (§5.1, §13.1).
fn citations_to_sources(raw: &str, body: &str) -> (String, String) {
    let Some(heading) = CITATIONS.find(body) else {
        return (raw.to_string(), body.to_string());
    };
    let rest = &body[heading.end()..];
    let (section, tail) = match HEADING.find(rest) {
        Some(n) => (&rest[..n.start()], &rest[n.start()..]),
        None => (rest, ""),
    };
    let entries = find_links(&MD_LINK, section);
    if entries.is_empty() {
        return (raw.to_string(), body.to_string());
    }
    let mut block = String::from("sources:\n");
    for e in &entries {
        let (title, url) = (&e[0], &e[1]);
        block.push_str(&format!("  - resource: {}\n    title: {}\n", json_str(url), json_str(title)));
    }
    let kept = body[..heading.start()].trim_end_matches('\n');
    let new_body = if tail.is_empty() {
        format!("{}\n", kept)
    } else {
        format!("{}\n\n{}", kept, tail)
    };
    (format!("{}{}", raw, block), new_body)
}

/// True when `path` is a symlink whose target resolves outside `bundle_abs` (or cannot be resolved).
fn escapes_bundle(path: &Path, bundle_abs: &Path) -> bool {
    let is_sym = fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false);
    if !is_sym {
        return false;
    }
    match fs::canonicalize(path) {
        Ok(canon) => !canon.starts_with(bundle_abs),
        Err(_) => true,
    }
}

fn migrate(bundle: &Path) -> Result<Vec<String>> {
    let bundle_abs = fs::canonicalize(bundle)?;
    let mut changed = Vec::new();
    for (path, rel) in md_files(bundle)? {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if name == "log.md" {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else { continue };
        let Ok(decoded) = pyc::decode_utf8_py(&bytes) else { continue };
        let text = universal_newlines(decoded);
        let is_root_index = name == "index.md" && !rel.contains('/');
        if name == "index.md" && !is_root_index {
            continue;
        }
        if let Some(new) = migrate_text(lstrip_bom(&text), is_root_index)? {
            if new != text {
                if escapes_bundle(&path, &bundle_abs) {
                    eprintln!("  \x1b[31m✗ not migrated\x1b[0m {}: symlink points outside bundle", rel);
                    continue;
                }
                fs::write(&path, &new)?;
                changed.push(rel);
            }
        }
    }
    Ok(changed)
}

/// Sort one log.md's date sections newest first. Ok(None) when nothing changes.
/// Ported verbatim from hub okf_validate.py::fix_log_order_text.
fn fix_log_order_text(text: &str) -> std::result::Result<Option<String>, String> {
    let lines = splitlines(text, false);
    if lines.iter().any(|l| {
        let t = l.trim_start();
        t.starts_with("```") || t.starts_with("~~~")
    }) {
        return Err("contains a fenced code block".to_string());
    }
    let mut head: Vec<&str> = Vec::new();
    let mut sections: Vec<(String, Vec<&str>)> = Vec::new();
    for &line in &lines {
        if let Some(rest) = line.strip_prefix("## ") {
            let date = strip(rest);
            if !ISO_DATE.is_match(date) {
                return Err(format!("heading `{}` is not an ISO date", date));
            }
            sections.push((date.to_string(), Vec::new()));
        } else if let Some(last) = sections.last_mut() {
            last.1.push(line);
        } else {
            head.push(line);
        }
    }

    fn trim<'a>(block: &[&'a str]) -> Vec<&'a str> {
        let mut s = 0;
        let mut e = block.len();
        while s < e && strip(block[s]).is_empty() {
            s += 1;
        }
        while e > s && strip(block[e - 1]).is_empty() {
            e -= 1;
        }
        block[s..e].to_vec()
    }

    let dates: Vec<&str> = sections.iter().map(|(d, _)| d.as_str()).collect();
    if dates.windows(2).all(|w| w[0] > w[1]) {
        return Ok(None);
    }

    let rising = dates.windows(2).filter(|w| w[0] < w[1]).count();
    let falling = dates.windows(2).filter(|w| w[0] > w[1]).count();
    let appended = rising > falling;
    let mut merged: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (date, body) in sections {
        let tb = trim(&body);
        let entry = merged.entry(date).or_default();
        if appended {
            let mut next = tb;
            next.extend(entry.iter().copied());
            *entry = next;
        } else {
            entry.extend(tb);
        }
    }

    let mut parts: Vec<String> = Vec::new();
    let th = trim(&head);
    if !th.is_empty() {
        parts.push(th.join("\n"));
    }
    for (date, body) in merged.iter().rev() {
        let mut block = Vec::with_capacity(1 + body.len());
        block.push(format!("## {}", date));
        for &ln in body {
            block.push(ln.to_string());
        }
        parts.push(block.join("\n"));
    }
    let new = format!("{}\n", parts.join("\n\n"));

    let mut before: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|ln| !strip(ln).is_empty() && !ln.starts_with("## "))
        .collect();
    before.sort();
    let after_lines = splitlines(&new, false);
    let mut after: Vec<&str> = after_lines
        .iter()
        .copied()
        .filter(|ln| !strip(ln).is_empty() && !ln.starts_with("## "))
        .collect();
    after.sort();
    if before != after {
        return Err("reorder would change entries".to_string());
    }
    if new == text {
        Ok(None)
    } else {
        Ok(Some(new))
    }
}

/// Reorder every log.md in place. Returns (rewritten, refused-with-reason).
fn fix_log_order(bundle: &Path) -> Result<(Vec<String>, Vec<String>)> {
    let bundle_abs = fs::canonicalize(bundle)?;
    let mut changed = Vec::new();
    let mut refused = Vec::new();
    for (path, rel) in md_files(bundle)? {
        if path.file_name().unwrap_or_default() != "log.md" {
            continue;
        }
        if escapes_bundle(&path, &bundle_abs) {
            refused.push(format!("{}: symlink points outside bundle", rel));
            continue;
        }
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                refused.push(format!("{}: {}", rel, e));
                continue;
            }
        };
        let decoded = match pyc::decode_utf8_py(&bytes) {
            Ok(s) => s,
            Err(e) => {
                refused.push(format!("{}: {}", rel, e));
                continue;
            }
        };
        let text = universal_newlines(decoded);
        match fix_log_order_text(&text) {
            Ok(Some(new)) => {
                fs::write(&path, &new)?;
                changed.push(rel);
            }
            Ok(None) => {}
            Err(reason) => {
                refused.push(format!("{}: {}", rel, reason));
            }
        }
    }
    Ok((changed, refused))
}

pub struct Opts {
    pub strict: bool,
    pub max_warnings: Option<i64>,
    pub migrate: bool,
    pub fix_log_order: bool,
    pub fix_timelines: bool,
    pub portable_links: bool,
    pub json: bool,
}

fn rel_encoded_link(from_rel: &str, to_rel: &str) -> String {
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
    crate::bundle::percent_encode_path(&rel_parts.join("/"))
}

/// Convert unambiguous Obsidian `[[target#anchor|label]]` wikilinks in living `.md` files to
/// portable RFC 3986 `%20`-encoded relative Markdown links. Skips fenced code, inline code,
/// `![[embed]]` transclusions, frontmatter, and reserved `index.md`/`log.md` files.
fn fix_portable_links(bundle: &Path) -> Result<(Vec<String>, Vec<String>)> {
    let bundle_abs = fs::canonicalize(bundle)?;
    let files = md_files(bundle)?;
    let mut by_rel_noext: HashMap<String, String> = HashMap::new();
    let mut by_stem: HashMap<String, Vec<String>> = HashMap::new();
    let mut by_title: HashMap<String, Vec<String>> = HashMap::new();
    let mut title_of: HashMap<String, String> = HashMap::new();

    for (path, rel) in &files {
        let leaf = rel.rsplit('/').next().unwrap_or(rel);
        if leaf.eq_ignore_ascii_case("index.md") || leaf.eq_ignore_ascii_case("log.md") {
            continue;
        }
        let noext = rel.trim_end_matches(".md");
        by_rel_noext.insert(noext.to_lowercase(), rel.clone());
        let stem = leaf.trim_end_matches(".md");
        by_stem.entry(stem.to_lowercase()).or_default().push(rel.clone());
        if let Ok(text) = fs::read_to_string(path) {
            let doc = crate::bundle::parse_doc_no_links(rel.clone(), &text);
            if !doc.meta.title.trim().is_empty() {
                title_of.insert(rel.clone(), doc.meta.title.clone());
                by_title.entry(doc.meta.title.trim().to_lowercase()).or_default().push(rel.clone());
            } else {
                title_of.insert(rel.clone(), stem.to_string());
            }
        } else {
            title_of.insert(rel.clone(), stem.to_string());
        }
    }

    let mut rewritten = Vec::new();
    let mut skipped = Vec::new();

    for (path, rel) in files {
        let leaf = rel.rsplit('/').next().unwrap_or(&rel);
        if leaf.eq_ignore_ascii_case("index.md") || leaf.eq_ignore_ascii_case("log.md") {
            continue;
        }
        if escapes_bundle(&path, &bundle_abs) {
            skipped.push(format!("{rel}: symlink points outside bundle"));
            continue;
        }
        let Ok(raw_text) = fs::read_to_string(&path) else {
            continue;
        };
        if !raw_text.contains("[[") {
            continue;
        }
        let (bom, rest) = match raw_text.strip_prefix('\u{feff}') {
            Some(r) => ("\u{feff}", r),
            None => ("", raw_text.as_str()),
        };
        let (_, body) = split_frontmatter(rest);
        let prefix_len = raw_text.len().saturating_sub(body.len());
        let mut new_body = String::with_capacity(body.len());
        let mut file_changed = false;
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
                new_body.push_str(chunk);
                continue;
            }
            if t.starts_with("```") {
                let run = t.bytes().take_while(|&b| b == b'`').count();
                if !t[run..].contains('`') {
                    fence = Some(('`', run));
                    new_body.push_str(chunk);
                    continue;
                }
            } else if t.starts_with("~~~") {
                fence = Some(('~', t.bytes().take_while(|&b| b == b'~').count()));
                new_body.push_str(chunk);
                continue;
            }
            if !line.contains("[[") {
                new_body.push_str(chunk);
                continue;
            }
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
            while pos < n {
                let Some(off) = line[pos..].find("[[") else {
                    line_out.push_str(&line[pos..]);
                    break;
                };
                let start = pos + off;
                let is_embed = start > 0 && bytes[start - 1] == b'!';
                if protected[start] || is_embed {
                    line_out.push_str(&line[pos..start + 2]);
                    pos = start + 2;
                    continue;
                }
                let Some(end_off) = line[start + 2..].find("]]") else {
                    line_out.push_str(&line[pos..]);
                    break;
                };
                let end = start + 2 + end_off + 2;
                let inner = &line[start + 2..start + 2 + end_off];
                let (target_part, label_opt) = match inner.split_once('|') {
                    Some((tp, lp)) => (tp.trim(), Some(lp.trim())),
                    None => (inner.trim(), None),
                };
                let (raw_tgt, anchor_opt) = match target_part.split_once('#') {
                    Some((rt, anc)) => (rt.trim(), Some(anc.trim())),
                    None => (target_part, None),
                };
                if raw_tgt.is_empty() || raw_tgt.contains('\n') {
                    line_out.push_str(&line[pos..end]);
                    pos = end;
                    continue;
                }
                let lookup_key = raw_tgt.trim_start_matches('/').trim_end_matches(".md").to_lowercase();
                let resolved = if let Some(exact) = by_rel_noext.get(&lookup_key) {
                    Some(exact.as_str())
                } else if let Some(cands) = by_stem.get(&lookup_key) {
                    if cands.len() == 1 {
                        Some(cands[0].as_str())
                    } else {
                        skipped.push(format!("{rel}: ambiguous wikilink [[{inner}]]"));
                        None
                    }
                } else if let Some(cands) = by_title.get(&lookup_key) {
                    if cands.len() == 1 {
                        Some(cands[0].as_str())
                    } else {
                        skipped.push(format!("{rel}: ambiguous wikilink [[{inner}]]"));
                        None
                    }
                } else {
                    skipped.push(format!("{rel}: unresolved wikilink [[{inner}]]"));
                    None
                };
                if let Some(target_rel) = resolved {
                    let mut href = rel_encoded_link(&rel, target_rel);
                    if let Some(anc) = anchor_opt.filter(|a| !a.is_empty()) {
                        href.push('#');
                        href.push_str(&crate::bundle::slugify(anc));
                    }
                    let label = label_opt
                        .filter(|l| !l.is_empty())
                        .map(str::to_string)
                        .or_else(|| title_of.get(target_rel).cloned())
                        .unwrap_or_else(|| raw_tgt.to_string());
                    line_out.push_str(&line[pos..start]);
                    line_out.push_str(&format!("[{label}]({href})"));
                    file_changed = true;
                } else {
                    line_out.push_str(&line[pos..end]);
                }
                pos = end;
            }
            new_body.push_str(&line_out);
            new_body.push_str(nl);
        }

        if file_changed {
            let _ = bom;
            let updated = format!("{}{new_body}", &raw_text[..prefix_len]);
            let tmp = path.with_extension("md.okf-portable.tmp");
            fs::write(&tmp, &updated)?;
            if let Err(e) = fs::rename(&tmp, &path) {
                let _ = fs::remove_file(&tmp);
                return Err(e.into());
            }
            rewritten.push(rel);
        }
    }
    Ok((rewritten, skipped))
}

/// Sort every timeline newest first in place. Returns (rewritten, refused-with-reason).
fn fix_timelines(bundle: &Path) -> Result<(Vec<String>, Vec<String>)> {
    let bundle_abs = fs::canonicalize(bundle)?;
    let mut changed = Vec::new();
    let mut refused = Vec::new();
    for (path, rel) in md_files(bundle)? {
        if escapes_bundle(&path, &bundle_abs) {
            refused.push(format!("{}: symlink points outside bundle", rel));
            continue;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let kind = match name.as_str() {
            "index.md" => crate::timeline::Kind::Index,
            "log.md" => crate::timeline::Kind::Log,
            _ => crate::timeline::Kind::Concept,
        };
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                refused.push(format!("{}: {}", rel, e));
                continue;
            }
        };
        if text.contains('\r') {
            refused.push(format!("{}: has CRLF line ends", rel));
            continue;
        }
        if let Some(new) = crate::timeline::fix(&text, kind) {
            fs::write(&path, &new)?;
            changed.push(rel);
        }
    }
    Ok((changed, refused))
}

fn json_list(items: &[String], indent: &str) -> String {
    if items.is_empty() {
        return "[]".to_string();
    }
    let inner: Vec<String> = items.iter().map(|s| format!("{}  {}", indent, json_str(s))).collect();
    format!("[\n{}\n{}]", inner.join(",\n"), indent)
}

/// `okf validate`: returns the process exit code. Crashes (Python tracebacks) are Err.
pub fn run(bundle: &Path, opts: &Opts) -> Result<i32> {
    let bstr = path_str(&bundle.to_string_lossy());
    if !bundle.is_dir() {
        eprintln!("error: {} is not a directory", bstr);
        return Ok(2);
    }
    let migrated = if opts.migrate { migrate(bundle)? } else { Vec::new() };
    let (log_reordered, log_refused) = if opts.fix_log_order || opts.fix_timelines {
        fix_log_order(bundle)?
    } else {
        (Vec::new(), Vec::new())
    };
    let (tl_reordered, tl_refused) = if opts.fix_timelines {
        fix_timelines(bundle)?
    } else {
        (Vec::new(), Vec::new())
    };
    let (pl_rewritten, pl_skipped) = if opts.portable_links {
        fix_portable_links(bundle)?
    } else {
        (Vec::new(), Vec::new())
    };
    let r = validate_report(bundle)?;
    let conformant = r.errors.is_empty();
    let max_warn = if opts.strict { Some(0) } else { opts.max_warnings };
    let failed = !r.errors.is_empty() || max_warn.is_some_and(|m| (r.warnings.len() as i64) > m);
    if opts.json {
        let mut s = String::from("{\n");
        s.push_str(&format!("  \"bundle\": {},\n", json_str(&bstr)));
        s.push_str(&format!("  \"conformant\": {},\n", conformant));
        s.push_str(&format!("  \"passed\": {},\n", !failed));
        s.push_str(&format!("  \"counts\": {{\n    \"concepts\": {},\n    \"indexes\": {},\n    \"logs\": {}\n  }},\n", r.concepts, r.indexes, r.logs));
        s.push_str(&format!("  \"errors\": {},\n", json_list(&r.errors, "  ")));
        s.push_str(&format!("  \"warnings\": {},\n", json_list(&r.warnings, "  ")));
        s.push_str(&format!("  \"migrated\": {},\n", json_list(&migrated, "  ")));
        s.push_str(&format!("  \"log_reordered\": {},\n", json_list(&log_reordered, "  ")));
        s.push_str(&format!("  \"log_refused\": {}", json_list(&log_refused, "  ")));
        if opts.fix_timelines {
            s.push_str(&format!(",\n  \"timelines_reordered\": {}", json_list(&tl_reordered, "  ")));
            s.push_str(&format!(",\n  \"timelines_refused\": {}", json_list(&tl_refused, "  ")));
        }
        if opts.portable_links {
            s.push_str(&format!(",\n  \"portable_links_rewritten\": {}", json_list(&pl_rewritten, "  ")));
            s.push_str(&format!(",\n  \"portable_links_skipped\": {}", json_list(&pl_skipped, "  ")));
        }
        s.push_str("\n}");
        println!("{}", s);
        return Ok(if failed { 1 } else { 0 });
    }
    if opts.migrate {
        for rel in &migrated {
            println!("  \x1b[36m→ migrated\x1b[0m  {}", rel);
        }
        let suffix = if migrated.is_empty() { String::new() } else { format!(", `generated.by` recorded as `{}`", MIGRATE_ACTOR) };
        println!("  migrated {} file(s) to v{}{}", migrated.len(), OKF_VERSION, suffix);
        if !migrated.is_empty() {
            println!("  note: per-claim attribution (the `[^id]` footnotes of §5.1) is not recoverable from a v0.1 `# Citations` list — sources moved up, but which claim cited which was never encoded.");
        }
    }
    if opts.fix_log_order || opts.fix_timelines {
        for rel in &log_reordered {
            println!("  \x1b[36m→ reordered\x1b[0m {}", rel);
        }
        for msg in &log_refused {
            println!("  \x1b[31m✗ not reordered\x1b[0m {} — fix it by hand", msg);
        }
        println!("  reordered {} log.md file(s) newest first", log_reordered.len());
    }
    if opts.fix_timelines {
        for rel in &tl_reordered {
            println!("  \x1b[36m→ timelines\x1b[0m {}", rel);
        }
        for msg in &tl_refused {
            println!("  \x1b[31m✗ timelines not sorted\x1b[0m {} — fix it by hand", msg);
        }
        println!("  sorted timelines newest first in {} file(s)", tl_reordered.len());
    }
    if opts.portable_links {
        for rel in &pl_rewritten {
            println!("  \x1b[36m→ portable\x1b[0m  {}", rel);
        }
        for msg in &pl_skipped {
            println!("  \x1b[33m! skipped\x1b[0m   {}", msg);
        }
        println!("  converted wikilinks in {} file(s)", pl_rewritten.len());
    }
    println!("OKF v{} conformance — {}", OKF_VERSION, bstr);
    println!("  concepts: {}   index.md: {}   log.md: {}", r.concepts, r.indexes, r.logs);
    for e in &r.errors {
        println!("  \x1b[31m✗ ERROR\x1b[0m  {}", e);
    }
    for w in &r.warnings {
        println!("  \x1b[33m! warn \x1b[0m  {}", w);
    }
    if conformant && r.warnings.is_empty() {
        println!("  \x1b[32m✓ conformant — no issues\x1b[0m");
    } else if conformant {
        println!("  \x1b[32m✓ conformant\x1b[0m ({} warning(s))", r.warnings.len());
    } else {
        println!("  \x1b[31m✗ non-conformant\x1b[0m ({} error(s))", r.errors.len());
    }
    Ok(if failed { 1 } else { 0 })
}
