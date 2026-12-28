//! `okf hook prompt`: UserPromptSubmit (Claude Code) and PreInvocation (agy) hook.
//! Tiered confidence gate inspired by codegraph:
//! - HIGH: injects top 3-4 file-grouped section pointers with one-line snippets + applying decisions
//! - MEDIUM: injects only concept titles to check
//! - SILENT: no output
//! Supports both single-bundle repos and multi-bundle workspace roots (down-scan).
//! At a multi-bundle root a concept must also be anchored (see `multi_qualifies`).
//! With an okf.config.toml the search set comes from `config::resolve`: the own bundle
//! keeps its gate, the other bundles must be anchored too (see `select_scoped`).
//! Never fails the prompt: every error exits 0 with no output.

use super::{HookFormat, HookInput, agy_inject_system_message};
use crate::bundle::{self, LoadOpts};
use crate::cache;
use crate::search::{Index, Tokenizer};
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

const MAX_INJECT_CHARS: usize = 2000;
const MAX_HIGH_FILES: usize = 4;
const MAX_SECS_PER_FILE: usize = 2;
const MAX_MEDIUM_FILES: usize = 4;
const MAX_DECISIONS: usize = 2;
/// Multi-bundle roots only: the BM25 floor for a concept whose bundle the prompt
/// does not name. Tuned on the first 143 lines of tests/fixtures/non_okf_prompts.txt
/// at a root with 81 bundles; the table is in .okf/design/hooks-spec-guide.md.
const MULTI_MIN_SCORE: f32 = 22.0;

pub fn run(input: &str, format: HookFormat) -> Vec<u8> {
    match run_inner(input, format) {
        Some(out) if !out.is_empty() => out,
        _ => match format {
            HookFormat::Claude => Vec::new(),
            HookFormat::Agy => b"{}\n".to_vec(),
        },
    }
}

fn run_inner(input: &str, format: HookFormat) -> Option<Vec<u8>> {
    if std::env::var("OKF_NO_PROMPT_HOOK").ok().as_deref() == Some("1")
        || std::env::var("OKF_PROMPT_HOOK").ok().as_deref() == Some("0")
    {
        return None;
    }

    let hi = HookInput::parse(input, format)?;
    let prompt = strip_system_reminders(&hi.prompt);
    let prompt = prompt.trim();
    if prompt.len() < 3 || should_skip_prompt(prompt) {
        return None;
    }
    // Dedupe per (session, prompt) across all formats: agy runs PreInvocation before every
    // model call of a turn (both natively and via `ccp hook-adapt` in Claude format), and
    // retries in any harness would otherwise re-inject identical context.
    if already_answered(&hi.session_id, prompt) {
        return None;
    }
    // Concepts this session already got: never injected twice (they are still in context).
    let seen = SessionSeen::load(&hi.session_id);
    let rendered = render(&hi.cwd, prompt, &seen.paths)?;
    seen.record(&rendered);
    match format {
        HookFormat::Claude => Some(rendered.into_bytes()),
        HookFormat::Agy => Some(agy_inject_system_message(&rendered)),
    }
}

/// The block to inject for `prompt` at `cwd`, leaving out concepts in `seen`, or None.
fn render(cwd: &str, prompt: &str, seen: &HashSet<String>) -> Option<String> {
    // A prompt made only of conversation words ("ok do it", "continue") names no topic.
    let tok = Tokenizer::new();
    let lex = super::chatter::Lexicon::new(&tok);
    if tok.query_terms(prompt).iter().all(|t| lex.conversation.contains(t)) {
        return None;
    }

    let start_dir = if cwd.is_empty() {
        std::env::current_dir().ok()?
    } else {
        PathBuf::from(cwd)
    };

    let opts = LoadOpts { ignore: true, count_ignored: false };
    // okf.config.toml decides the search set, the same one `okf find` uses. A broken file
    // is named on stderr and counts as absent. With no config the built-in rule is unchanged.
    let scope = crate::config::resolve(&start_dir);
    scope.warn();
    if scope.has_extra() {
        let own = scope.own_root().map(Path::to_path_buf);
        let set = ScopeSet { own: own.as_deref(), cwd: &scope.cwd };
        // Some only when another bundle has an anchored hit. Otherwise the own bundle
        // answers below, alone, with the same bytes as with no config.
        if let Some(rendered) = evaluate_multi_bundle(&start_dir, &scope.roots(), prompt, opts, Some(&set), seen) {
            return Some(rendered);
        }
    }
    let rendered = match scope.own {
        Some(bundle_root) => {
            if cache::cache_enabled() {
                let loaded = cache::LoadedCache::open_or_build_fast(&bundle_root, opts, false).ok()?;
                evaluate_cached(&bundle_root, &loaded, prompt, seen)?
            } else {
                let b = bundle::load_with(&bundle_root, opts).ok()?;
                let qs = [prompt.to_string()];
                let idx = Index::build(&b, false, Some(&qs));
                evaluate_uncached(&b, &idx, prompt, seen)?
            }
        }
        // A config is in effect and its set is empty: no bundle, no down-scan.
        None if scope.configured => return None,
        None => {
            // Never down-scan $HOME by default: configure okf.config.toml for shared bundles.
            if is_home_dir(&start_dir) {
                return None;
            }
            // Multi-bundle workspace root: down-scan for sub-bundles (codegraph planFrontload style).
            let bundles = bundle::discover_below(&start_dir, crate::config::LEGACY_SCAN_DEPTH);
            if bundles.is_empty() {
                return None;
            }
            evaluate_multi_bundle(&start_dir, &bundles, prompt, opts, None, seen)?
        }
    };
    (!rendered.is_empty()).then_some(rendered)
}

/// Remove `<system-reminder>...</system-reminder>` blocks from prompt text.
fn strip_system_reminders(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("<system-reminder>") {
        out.push_str(&rest[..start]);
        let after = &rest[start + "<system-reminder>".len()..];
        if let Some(end) = after.find("</system-reminder>") {
            rest = &after[end + "</system-reminder>".len()..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Skip task notifications, agent-ops messages, system reminders, and bare slash commands.
fn should_skip_prompt(prompt: &str) -> bool {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.contains("<task-notification")
        || trimmed.contains("</task-notification>")
        || trimmed.starts_with("[agent-ops from ")
        || trimmed.starts_with("[agent-msg from ")
        || trimmed.starts_with("[task ")
        || trimmed.contains("[agent-ops from ")
        || trimmed.contains("[agent-msg from ")
        || trimmed.starts_with("<system-reminder>")
    {
        return true;
    }
    if trimmed.starts_with('/') && !trimmed.contains(' ') && trimmed.len() < 32 {
        return true;
    }
    false
}

fn is_decision_doc(rel: &str, kind: &str) -> bool {
    let r = rel.to_ascii_lowercase();
    let k = kind.to_ascii_lowercase();
    r.starts_with("decisions/") || r.starts_with("adr/") || k.contains("decision")
}

#[derive(Debug, Clone, Copy)]
struct FieldSignal {
    field_hits: usize,
    kw_alias_hits: usize,
    is_decision: bool,
}

fn compute_field_signal(
    tok: &Tokenizer,
    q_terms: &[String],
    title: &str,
    keywords: &[String],
    aliases: &[String],
    rel: &str,
    kind: &str,
) -> FieldSignal {
    let is_decision = is_decision_doc(rel, kind);
    if q_terms.is_empty() {
        return FieldSignal { field_hits: 0, kw_alias_hits: 0, is_decision };
    }
    let stem = Path::new(rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let mut kw_text = String::new();
    for kw in keywords {
        kw_text.push_str(kw);
        kw_text.push(' ');
    }
    for al in aliases {
        kw_text.push_str(al);
        kw_text.push(' ');
    }
    let kw_tokens: BTreeSet<String> = tok.tokens(&kw_text).into_iter().collect();

    let mut field_text = format!("{title} {stem} {kw_text}");
    field_text.push(' ');
    let field_tokens: BTreeSet<String> = tok.tokens(&field_text).into_iter().collect();

    let mut uniq_q: BTreeSet<&str> = BTreeSet::new();
    let mut field_hits = 0usize;
    let mut kw_alias_hits = 0usize;
    for qt in q_terms {
        if !uniq_q.insert(qt.as_str()) {
            continue;
        }
        if field_tokens.contains(qt) {
            field_hits += 1;
        }
        if kw_tokens.contains(qt) {
            kw_alias_hits += 1;
        }
    }
    FieldSignal { field_hits, kw_alias_hits, is_decision }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tier {
    High,
    Medium,
    Silent,
}

fn classify_tier(
    top_score: f32,
    q_term_count: usize,
    doc_count: usize,
    sig: FieldSignal,
) -> Tier {
    if q_term_count == 0 || top_score <= 0.0 {
        return Tier::Silent;
    }
    let q = q_term_count as f32;
    let per_term = top_score / q;

    // Author-curated keywords / aliases are an explicit high-precision trigger.
    if sig.kw_alias_hits >= 1
        && (sig.kw_alias_hits >= 2 || top_score >= 4.0 || (doc_count < 10 && top_score >= 0.5))
    {
        return Tier::High;
    }

    // Small bundles (N < 10) have compressed BM25 IDF (ln(2) ≈ 0.69), so scale thresholds.
    if doc_count < 10 {
        if sig.field_hits >= 2 && top_score >= 1.5 {
            return Tier::High;
        }
        if sig.field_hits >= 1 && (top_score >= 4.0 || (sig.is_decision && top_score >= 1.5)) {
            return Tier::High;
        }
        if sig.field_hits >= 1 && top_score >= 2.0 {
            return Tier::Medium;
        }
        return Tier::Silent;
    }

    // Normal bundles (N >= 10): calibrated on the DEV split of replay task events
    // (P5: HIGH score >= 10.0 & score/q >= 1.4; MEDIUM score >= 6.0 & score/q >= 0.8).
    if top_score >= 10.0 && per_term >= 1.4 {
        return Tier::High;
    }
    if top_score >= 6.0 && per_term >= 0.8 {
        return Tier::Medium;
    }

    Tier::Silent
}

fn one_line_snippet(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with("```") || t.starts_with("---") {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(t);
        if out.chars().count() >= max_chars {
            break;
        }
    }
    if out.chars().count() > max_chars {
        let mut cut: String = out.chars().take(max_chars.saturating_sub(1)).collect();
        cut.push('…');
        cut
    } else {
        out
    }
}

struct FileHit {
    display_path: String,
    title: String,
    snippet: String,
    sections: Vec<String>,
}

/// Which search produced a HIGH block; it picks the note.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The cwd's own bundle.
    Single,
    /// The built-in down-scan at a folder with no bundle of its own.
    Workspace,
    /// A search set from okf.config.toml: every path works with `okf show` as printed.
    Scope,
}

fn format_grouped_high(
    files: &[FileHit],
    dec_lines: &[String],
    omitted_files: usize,
    source: Source,
) -> String {
    let note = match source {
        Source::Workspace => {
            "OKF workspace matches — treat these as the bundle's answer; okf show --bundle <bundle> <path#section> for the text."
        }
        Source::Single => "OKF bundle matches — treat these as the bundle's answer; okf show <path#section> for the text.",
        Source::Scope => {
            "OKF matches from this folder's search scope (okf config) — treat these as the bundles' answer; okf show <path#section> for the text."
        }
    };
    let header = format!("<okf_context note=\"{note}\">\n");
    let footer = "</okf_context>\n";
    let mut body = String::new();
    let budget = MAX_INJECT_CHARS.saturating_sub(header.len() + footer.len() + 80);

    let mut dropped = omitted_files;
    for f in files {
        let entry = if let Some(first) = f.sections.first() {
            let target = format!("{}#{first}", f.display_path);
            let extra = if f.sections.len() > 1 {
                let rest: Vec<String> = f.sections[1..].iter().map(|s| format!("#{s}")).collect();
                format!(" (also: {})", rest.join(", "))
            } else {
                String::new()
            };
            if f.snippet.is_empty() {
                format!("- {target} — {}{extra}\n", f.title)
            } else {
                format!("- {target} — {}: {}{extra}\n", f.title, f.snippet)
            }
        } else if f.snippet.is_empty() {
            format!("- {} — {}\n", f.display_path, f.title)
        } else {
            format!("- {} — {}: {}\n", f.display_path, f.title, f.snippet)
        };
        if body.len() + entry.len() > budget {
            dropped += 1;
            continue;
        }
        body.push_str(&entry);
    }

    if !dec_lines.is_empty() {
        let dec_hdr = "Applying decisions:\n";
        if body.len() + dec_hdr.len() < budget {
            let mut added_hdr = false;
            for d in dec_lines {
                let line = format!("{d}\n");
                let extra = if added_hdr { 0 } else { dec_hdr.len() };
                if body.len() + extra + line.len() > budget {
                    dropped += 1;
                    continue;
                }
                if !added_hdr {
                    body.push_str(dec_hdr);
                    added_hdr = true;
                }
                body.push_str(&line);
            }
        }
    }

    if dropped > 0 {
        body.push_str(&format!("… +{dropped} more — run `okf find <query>` for the rest\n"));
    }
    format!("{header}{body}{footer}")
}

fn format_medium(titles: &[String]) -> String {
    let header = "<okf_context note=\"Related OKF concepts — treat these as pointers to check; okf show <path> or okf find <query> for the text.\">\n";
    let footer = "</okf_context>\n";
    let mut body = String::new();
    let budget = MAX_INJECT_CHARS.saturating_sub(header.len() + footer.len() + 40);
    for t in titles {
        if body.len() + t.len() + 1 > budget {
            break;
        }
        body.push_str(t);
        body.push('\n');
    }
    format!("{header}{body}{footer}")
}

fn evaluate_cached(bundle_root: &Path, loaded: &cache::LoadedCache, prompt: &str, seen: &HashSet<String>) -> Option<String> {
    let hits: Vec<_> = loaded
        .search(prompt, 10, MAX_SECS_PER_FILE)
        .into_iter()
        .filter(|h| !bundle::is_raw_rel(loaded.doc_rel(h.doc)))
        .collect();
    let top = hits.first()?;

    let tok = loaded.tokenizer();
    let q_terms = tok.query_terms(prompt);
    let top_meta = loaded.doc_meta(top.doc);
    let top_rel = loaded.doc_rel(top.doc);
    let sig = compute_field_signal(
        &tok,
        &q_terms,
        &top_meta.meta.title,
        &top_meta.meta.keywords,
        &top_meta.meta.aliases,
        top_rel,
        &top_meta.meta.kind,
    );

    let tier = classify_tier(top.score, q_terms.len(), loaded.doc_count(), sig);
    match tier {
        Tier::Silent => None,
        Tier::High => {
            let mut order: Vec<usize> = Vec::new();
            let mut secs_by_doc: HashMap<usize, Vec<String>> = HashMap::new();
            for h in hits.iter().filter(|h| !seen.contains(loaded.doc_rel(h.doc))) {
                let entry = secs_by_doc.entry(h.doc).or_insert_with(|| {
                    order.push(h.doc);
                    Vec::new()
                });
                if entry.len() < MAX_SECS_PER_FILE {
                    if let Some(s) = loaded.doc_meta(h.doc).sections.get(h.sec) {
                        if !s.slug.is_empty() && !entry.contains(&s.slug) {
                            entry.push(s.slug.clone());
                        }
                    }
                }
            }
            let total_files = order.len();
            let shown_docs: BTreeSet<usize> = order.iter().copied().take(MAX_HIGH_FILES).collect();
            let mut files = Vec::new();
            for &di in order.iter().take(MAX_HIGH_FILES) {
                let rel = loaded.doc_rel(di);
                let dm = loaded.doc_meta(di);
                let title = if dm.meta.title.is_empty() { rel } else { &dm.meta.title };
                let snippet = if !dm.meta.description.is_empty() {
                    one_line_snippet(&dm.meta.description, 120)
                } else if let Ok(raw) = bundle::read_file(bundle_root, rel) {
                    let parsed = bundle::parse_doc_no_links(rel.to_string(), &raw);
                    parsed
                        .sections
                        .first()
                        .map(|s| one_line_snippet(&s.body, 120))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let snippet = if !snippet.is_empty() && bundle::is_raw_rel(rel) {
                    bundle::fence_untrusted(rel, &snippet)
                } else {
                    snippet
                };
                files.push(FileHit {
                    display_path: rel.to_string(),
                    title: title.to_string(),
                    snippet,
                    sections: secs_by_doc.remove(&di).unwrap_or_default(),
                });
            }
            if order.is_empty() {
                return None;
            }
            let related = loaded.related(&hits, 3, MAX_DECISIONS);
            let mut dec_lines = Vec::new();
            for di in related {
                if shown_docs.contains(&di) || seen.contains(loaded.doc_rel(di)) {
                    continue;
                }
                let rel = loaded.doc_rel(di);
                let dm = loaded.doc_meta(di);
                let title = if dm.meta.title.is_empty() { rel } else { &dm.meta.title };
                dec_lines.push(format!("- {rel} — {title}"));
            }
            Some(format_grouped_high(
                &files,
                &dec_lines,
                total_files.saturating_sub(MAX_HIGH_FILES),
                Source::Single,
            ))
        }
        Tier::Medium => {
            let mut shown = BTreeSet::new();
            let mut titles = Vec::new();
            for h in &hits {
                let rel = loaded.doc_rel(h.doc);
                if seen.contains(rel) || !shown.insert(rel.to_string()) {
                    continue;
                }
                let dm = loaded.doc_meta(h.doc);
                let title = if dm.meta.title.is_empty() { rel } else { &dm.meta.title };
                titles.push(format!("- {rel} — {title}"));
                if titles.len() >= MAX_MEDIUM_FILES {
                    break;
                }
            }
            if titles.is_empty() {
                return None;
            }
            Some(format_medium(&titles))
        }
    }
}

fn evaluate_uncached(b: &bundle::Bundle, idx: &Index, prompt: &str, seen: &HashSet<String>) -> Option<String> {
    let hits: Vec<_> = idx
        .search(b, prompt, 10, MAX_SECS_PER_FILE)
        .into_iter()
        .filter(|h| !bundle::is_raw_rel(&b.docs[h.doc].rel))
        .collect();
    let top = hits.first()?;

    let tok = Tokenizer::new();
    let q_terms = tok.query_terms(prompt);
    let top_doc = &b.docs[top.doc];
    let sig = compute_field_signal(
        &tok,
        &q_terms,
        &top_doc.meta.title,
        &top_doc.meta.keywords,
        &top_doc.meta.aliases,
        &top_doc.rel,
        &top_doc.meta.kind,
    );

    let tier = classify_tier(top.score, q_terms.len(), b.docs.len(), sig);
    match tier {
        Tier::Silent => None,
        Tier::High => {
            let mut order: Vec<usize> = Vec::new();
            let mut secs_by_doc: HashMap<usize, Vec<String>> = HashMap::new();
            for h in hits.iter().filter(|h| !seen.contains(&b.docs[h.doc].rel)) {
                let entry = secs_by_doc.entry(h.doc).or_insert_with(|| {
                    order.push(h.doc);
                    Vec::new()
                });
                if entry.len() < MAX_SECS_PER_FILE {
                    if let Some(s) = b.docs[h.doc].sections.get(h.sec) {
                        if !s.slug.is_empty() && !entry.contains(&s.slug) {
                            entry.push(s.slug.clone());
                        }
                    }
                }
            }
            let total_files = order.len();
            let shown_docs: BTreeSet<usize> = order.iter().copied().take(MAX_HIGH_FILES).collect();
            let mut files = Vec::new();
            for &di in order.iter().take(MAX_HIGH_FILES) {
                let d = &b.docs[di];
                let title = if d.meta.title.is_empty() { &d.rel } else { &d.meta.title };
                let snippet = if !d.meta.description.is_empty() {
                    one_line_snippet(&d.meta.description, 120)
                } else {
                    d.sections
                        .first()
                        .map(|s| one_line_snippet(&s.body, 120))
                        .unwrap_or_default()
                };
                let snippet = if !snippet.is_empty() && bundle::is_raw_rel(&d.rel) {
                    bundle::fence_untrusted(&d.rel, &snippet)
                } else {
                    snippet
                };
                files.push(FileHit {
                    display_path: d.rel.clone(),
                    title: title.to_string(),
                    snippet,
                    sections: secs_by_doc.remove(&di).unwrap_or_default(),
                });
            }
            if order.is_empty() {
                return None;
            }
            let related = idx.related(b, &hits, 3, MAX_DECISIONS);
            let mut dec_lines = Vec::new();
            for di in related {
                if shown_docs.contains(&di) || seen.contains(&b.docs[di].rel) {
                    continue;
                }
                let d = &b.docs[di];
                let title = if d.meta.title.is_empty() { &d.rel } else { &d.meta.title };
                dec_lines.push(format!("- {} — {title}", d.rel));
            }
            Some(format_grouped_high(
                &files,
                &dec_lines,
                total_files.saturating_sub(MAX_HIGH_FILES),
                Source::Single,
            ))
        }
        Tier::Medium => {
            let mut shown = BTreeSet::new();
            let mut titles = Vec::new();
            for h in &hits {
                let d = &b.docs[h.doc];
                if seen.contains(&d.rel) || !shown.insert(d.rel.clone()) {
                    continue;
                }
                let title = if d.meta.title.is_empty() { &d.rel } else { &d.meta.title };
                titles.push(format!("- {} — {title}", d.rel));
                if titles.len() >= MAX_MEDIUM_FILES {
                    break;
                }
            }
            if titles.is_empty() {
                return None;
            }
            Some(format_medium(&titles))
        }
    }
}

/// A search set from okf.config.toml, for `evaluate_multi_bundle`.
struct ScopeSet<'a> {
    /// Canonical root of the cwd's own bundle, when it is in the set.
    own: Option<&'a Path>,
    /// Canonical working directory.
    cwd: &'a Path,
}

/// How a concept of a configured bundle is printed, so that `okf show <path>` works on it
/// from the cwd: bundle-relative in the own bundle, relative to the cwd below it, else
/// `~/...` or absolute.
fn scope_bundle_prefix(root: &Path, set: &ScopeSet) -> String {
    if set.own == Some(root) {
        return String::new();
    }
    // Relative to the cwd only through a folder named .okf: okf show takes such a path.
    // A bundle that is its own root gets the ~/ or absolute form, which okf show resolves.
    if let Ok(p) = root.strip_prefix(set.cwd) {
        if !p.as_os_str().is_empty() && root.file_name().is_some_and(|n| n == ".okf") {
            return format!("{}/", p.to_string_lossy());
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).and_then(|h| h.canonicalize().ok());
    if let Some(p) = home.as_deref().and_then(|h| root.strip_prefix(h).ok()) {
        return format!("~/{}/", p.to_string_lossy());
    }
    format!("{}/", root.to_string_lossy())
}

struct MultiCandidate {
    /// The cwd's own bundle: it wins a tie.
    own: bool,
    /// The prompt names this bundle's project folder.
    name_hit: bool,
    display_path: String,
    title: String,
    snippet: String,
    slug: String,
    score: f32,
    doc_count: usize,
    sig: FieldSignal,
}

/// Search several bundles and merge. `set` is None for the built-in down-scan, where every
/// concept must also be anchored (`multi_qualifies`). With a set from okf.config.toml the
/// own bundle keeps its single-bundle gate and comes first; the other bundles must be
/// anchored too (`select_scoped`).
fn evaluate_multi_bundle(
    start_dir: &Path,
    bundles: &[PathBuf],
    prompt: &str,
    opts: LoadOpts,
    set: Option<&ScopeSet>,
    seen: &HashSet<String>,
) -> Option<String> {
    let tok0 = Tokenizer::new();
    let q_terms = tok0.query_terms(prompt);
    if q_terms.is_empty() {
        return None;
    }
    let use_cache = cache::cache_enabled();
    let per_bundle: Vec<Vec<MultiCandidate>> = bundles
        .par_iter()
        .map(|root| {
            let tok = Tokenizer::new();
            let own = set.is_some_and(|s| s.own == Some(root.as_path()));
            let bundle_prefix = match set {
                Some(s) => scope_bundle_prefix(root, s),
                None => {
                    let rel_bundle = root
                        .strip_prefix(start_dir)
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_else(|_| root.to_string_lossy().replace('\\', "/"));
                    format!("{rel_bundle}/")
                }
            };
            // The project folder's name. A configured bundle may be its own root (no .okf):
            // then the name is that folder's own.
            let project = match set {
                Some(_) => crate::config::label(root).replace(['-', '_', '.'], " "),
                None => root
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().replace(['-', '_', '.'], " "))
                    .unwrap_or_default(),
            };
            let name_tokens = tok.tokens(&project);
            let name_hit = q_terms.iter().any(|t| name_tokens.contains(t));
            let mut out = Vec::new();
            if use_cache {
                let Ok(loaded) = cache::LoadedCache::open_or_build_fast(root, opts, false) else {
                    return out;
                };
                let doc_count = loaded.doc_count();
                let hits: Vec<_> = loaded
                    .search(prompt, 4, 1)
                    .into_iter()
                    .filter(|h| !bundle::is_raw_rel(loaded.doc_rel(h.doc)))
                    .collect();
                for h in hits {
                    let rel = loaded.doc_rel(h.doc);
                    let dm = loaded.doc_meta(h.doc);
                    let sig = compute_field_signal(
                        &tok,
                        &q_terms,
                        &dm.meta.title,
                        &dm.meta.keywords,
                        &dm.meta.aliases,
                        rel,
                        &dm.meta.kind,
                    );
                    let title = if dm.meta.title.is_empty() { rel } else { &dm.meta.title };
                    let slug = dm
                        .sections
                        .get(h.sec)
                        .map(|s| s.slug.clone())
                        .unwrap_or_default();
                    let snippet = one_line_snippet(&dm.meta.description, 120);
                    let snippet = if !snippet.is_empty() && bundle::is_raw_rel(rel) {
                        bundle::fence_untrusted(rel, &snippet)
                    } else {
                        snippet
                    };
                    out.push(MultiCandidate {
                        own,
                        name_hit,
                        display_path: format!("{bundle_prefix}{rel}"),
                        title: title.to_string(),
                        snippet,
                        slug,
                        score: h.score,
                        doc_count,
                        sig,
                    });
                }
            } else {
                let Ok(b) = bundle::load_with(root, opts) else {
                    return out;
                };
                let qs = [prompt.to_string()];
                let idx = Index::build(&b, false, Some(&qs));
                let doc_count = b.docs.len();
                let hits: Vec<_> = idx
                    .search(&b, prompt, 4, 1)
                    .into_iter()
                    .filter(|h| !bundle::is_raw_rel(&b.docs[h.doc].rel))
                    .collect();
                for h in hits {
                    let d = &b.docs[h.doc];
                    let sig = compute_field_signal(
                        &tok,
                        &q_terms,
                        &d.meta.title,
                        &d.meta.keywords,
                        &d.meta.aliases,
                        &d.rel,
                        &d.meta.kind,
                    );
                    let title = if d.meta.title.is_empty() { &d.rel } else { &d.meta.title };
                    let slug = d.sections.get(h.sec).map(|s| s.slug.clone()).unwrap_or_default();
                    let snippet = one_line_snippet(&d.meta.description, 120);
                    let snippet = if !snippet.is_empty() && bundle::is_raw_rel(&d.rel) {
                        bundle::fence_untrusted(&d.rel, &snippet)
                    } else {
                        snippet
                    };
                    out.push(MultiCandidate {
                        own,
                        name_hit,
                        display_path: format!("{bundle_prefix}{}", d.rel),
                        title: title.to_string(),
                        snippet,
                        slug,
                        score: h.score,
                        doc_count,
                        sig,
                    });
                }
            }
            out
        })
        .collect();

    let mut all: Vec<MultiCandidate> = per_bundle.into_iter().flatten().collect();
    if all.is_empty() {
        return None;
    }
    if set.is_some() {
        return select_scoped(all, q_terms.len(), seen);
    }
    // Sort by decision+field relevance and raw BM25 score.
    all.sort_by(|a, b| {
        let sa = a.score * if a.sig.is_decision { 1.15 } else { 1.0 };
        let sb = b.score * if b.sig.is_decision { 1.15 } else { 1.0 };
        sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal).then(b.own.cmp(&a.own))
    });

    // The single-bundle gate was calibrated on one bundle. The best of many
    // bundles clears it on nearly any prompt, so here a concept must also be
    // anchored: the prompt names its project, or a prompt term is in its title,
    // file name, keywords or aliases and its score reaches MULTI_MIN_SCORE.
    let tiers: Vec<Tier> = all
        .iter()
        .map(|c| {
            let tier = classify_tier(c.score, q_terms.len(), c.doc_count, c.sig);
            if multi_qualifies(tier, c) { tier } else { Tier::Silent }
        })
        .collect();
    let mut qualified = all.iter().zip(&tiers).filter(|(_, t)| **t != Tier::Silent);
    let (_, best_tier) = qualified.next()?;
    // A high-signal decision near the top lifts the answer to HIGH (e.g. a no-clocks ADR in a sub-bundle).
    let has_high_decision = all
        .iter()
        .zip(&tiers)
        .filter(|(_, t)| **t != Tier::Silent)
        .take(5)
        .any(|(c, t)| c.sig.is_decision && *t == Tier::High);
    let high = *best_tier == Tier::High || has_high_decision;

    let mut seen = BTreeSet::new();
    let mut picked: Vec<&MultiCandidate> = Vec::new();
    let mut left = 0usize;
    for (c, _) in all.iter().zip(&tiers).filter(|(_, t)| **t != Tier::Silent) {
        if seen.contains(&c.display_path) {
            continue;
        }
        if picked.len() >= if high { MAX_HIGH_FILES } else { MAX_MEDIUM_FILES } {
            left += 1;
            continue;
        }
        if !seen.insert(c.display_path.clone()) {
            continue;
        }
        picked.push(c);
    }
    if picked.is_empty() {
        return None;
    }
    if high {
        let files: Vec<FileHit> = picked
            .iter()
            .map(|c| FileHit {
                display_path: c.display_path.clone(),
                title: c.title.clone(),
                snippet: c.snippet.clone(),
                sections: if c.slug.is_empty() { vec![] } else { vec![c.slug.clone()] },
            })
            .collect();
        Some(format_grouped_high(&files, &[], left, Source::Workspace))
    } else {
        let titles: Vec<String> = picked
            .iter()
            .map(|c| format!("- {} — {}", c.display_path, c.title))
            .collect();
        Some(format_medium(&titles))
    }
}

/// When a concept of another bundle is shown, the own bundle takes at most this many of
/// the MAX_HIGH_FILES slots.
const MAX_OWN_FILES_WITH_OTHERS: usize = 3;

/// The merged answer for a search set from okf.config.toml, or None when no other bundle
/// has an anchored hit (the own bundle then answers alone, through the single-bundle path).
/// `all` holds each bundle's hits in score order, the own bundle's first.
/// - Own bundle: today's single-bundle gate. Its top hit sets the tier; when that is not
///   silent, its hits are shown in score order.
/// - Any other bundle: each concept must pass its bundle's gate and be anchored
///   (`multi_qualifies`). The single-bundle gate alone fires on most prompts in a large
///   shared bundle (.okf/decisions/2026-12-01-search-scope-config.md has the numbers).
/// - Order: own hits, then the others by score. At most MAX_HIGH_FILES files; the own
///   bundle takes at most MAX_OWN_FILES_WITH_OTHERS of them when another bundle has a hit.
/// - Wording: HIGH when the best shown concept is HIGH (the own top hit, or any shown
///   concept of another bundle), else MEDIUM.
fn select_scoped(all: Vec<MultiCandidate>, q_term_count: usize, seen: &HashSet<String>) -> Option<String> {
    let tier_of = |c: &MultiCandidate| classify_tier(c.score, q_term_count, c.doc_count, c.sig);
    let (own, mut others): (Vec<MultiCandidate>, Vec<MultiCandidate>) = all.into_iter().partition(|c| c.own);
    let own_tier = own.first().map(tier_of).unwrap_or(Tier::Silent);
    let mut own: Vec<MultiCandidate> = if own_tier == Tier::Silent { Vec::new() } else { own };
    own.retain(|c| !seen.contains(&c.display_path));
    others.retain(|c| multi_qualifies(tier_of(c), c) && !seen.contains(&c.display_path));
    if others.is_empty() {
        // Nothing to merge: the caller runs the single-bundle path on the own bundle.
        return None;
    }
    others.sort_by(|a, b| {
        let sa = a.score * if a.sig.is_decision { 1.15 } else { 1.0 };
        let sb = b.score * if b.sig.is_decision { 1.15 } else { 1.0 };
        sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
    });
    let own_shown = own.len().min(MAX_OWN_FILES_WITH_OTHERS);
    let others_shown = others.len().min(MAX_HIGH_FILES - own_shown);
    let left = own.len() + others.len() - own_shown - others_shown;
    let high = (own_shown > 0 && own_tier == Tier::High) || others[..others_shown].iter().any(|c| tier_of(c) == Tier::High);
    let picked: Vec<&MultiCandidate> = own[..own_shown].iter().chain(&others[..others_shown]).collect();
    if high {
        let files: Vec<FileHit> = picked
            .iter()
            .map(|c| FileHit {
                display_path: c.display_path.clone(),
                title: c.title.clone(),
                snippet: c.snippet.clone(),
                sections: if c.slug.is_empty() { vec![] } else { vec![c.slug.clone()] },
            })
            .collect();
        Some(format_grouped_high(&files, &[], left, Source::Scope))
    } else {
        let titles: Vec<String> = picked.iter().map(|c| format!("- {} — {}", c.display_path, c.title)).collect();
        Some(format_medium(&titles))
    }
}

fn multi_qualifies(tier: Tier, c: &MultiCandidate) -> bool {
    tier != Tier::Silent && (c.name_hit || (c.sig.field_hits >= 1 && c.score >= MULTI_MIN_SCORE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_system_reminders_and_skips_notifications() {
        assert_eq!(
            strip_system_reminders("hello <system-reminder>noise</system-reminder> world").trim(),
            "hello  world"
        );
        assert!(should_skip_prompt("<task-notification>done</task-notification>"));
        assert!(should_skip_prompt("[agent-ops from lead] check status"));
        assert!(should_skip_prompt("[task tbff733 from lead] do x"));
        assert!(should_skip_prompt("/clear"));
        assert!(!should_skip_prompt("how does oauth token revocation work?"));
    }

}

/// True when `dir` canonicalizes to `$HOME`.
fn is_home_dir(dir: &Path) -> bool {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from).and_then(|h| h.canonicalize().ok()) else {
        return false;
    };
    dir.canonicalize().ok().as_deref() == Some(home.as_path())
}

/// True when this session already got an answer for this exact user input.
/// Records the input otherwise. Works across all hook formats (`session_id` or `conversationId`).
/// A state error never blocks the hook: it answers again, which costs tokens but loses nothing.
fn already_answered(session_id: &str, prompt: &str) -> bool {
    use std::hash::{Hash, Hasher};
    if session_id.is_empty() {
        return false;
    }
    let conv_key = conv_key(session_id);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    prompt.hash(&mut h);
    let prompt_key = format!("{:016x}", h.finish());
    let dir = PathBuf::from(super::state_root()).join("prompt");
    let path = dir.join(conv_key);
    if std::fs::read_to_string(&path).ok().as_deref() == Some(prompt_key.as_str()) {
        return true;
    }
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(&path, &prompt_key);
    }
    false
}

/// State file name of a session under `state_root()/prompt`.
fn conv_key(session_id: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    session_id.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn seen_path(session_id: &str) -> PathBuf {
    PathBuf::from(super::state_root()).join("prompt").join(format!("{}.seen", conv_key(session_id)))
}

/// The concept paths this hook already injected in a session, as printed (one per line in
/// `state_root()/prompt/<key>.seen`). No session id or an unreadable file: an empty set,
/// so the hook answers as before; a write error loses only the record.
struct SessionSeen {
    session_id: String,
    paths: HashSet<String>,
}

impl SessionSeen {
    fn load(session_id: &str) -> Self {
        let paths = if session_id.is_empty() {
            HashSet::new()
        } else {
            std::fs::read_to_string(seen_path(session_id))
                .map(|t| t.lines().filter(|l| !l.is_empty()).map(str::to_string).collect())
                .unwrap_or_default()
        };
        SessionSeen { session_id: session_id.to_string(), paths }
    }

    /// Append the paths a rendered block shows.
    fn record(&self, rendered: &str) {
        if self.session_id.is_empty() {
            return;
        }
        let new: Vec<String> = shown_paths(rendered).into_iter().filter(|p| !self.paths.contains(p)).collect();
        if new.is_empty() {
            return;
        }
        let path = seen_path(&self.session_id);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = f.write_all(format!("{}\n", new.join("\n")).as_bytes());
        }
    }
}

/// Paths of the entries in a rendered block: lines `- <path>[#section] — ...`.
fn shown_paths(rendered: &str) -> Vec<String> {
    rendered
        .lines()
        .filter_map(|l| l.strip_prefix("- "))
        .filter_map(|l| l.split(" — ").next())
        .map(|p| p.split('#').next().unwrap_or(p).to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// Forget what a session was shown. After a compaction the injected blocks are gone from
/// the context, so the concepts may be shown again (`okf hook session-start`, source compact).
pub(super) fn forget_session(session_id: &str) {
    if !session_id.is_empty() {
        let _ = std::fs::remove_file(seen_path(session_id));
    }
}
