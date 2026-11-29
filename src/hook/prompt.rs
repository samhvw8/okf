//! `okf hook prompt`: UserPromptSubmit (Claude Code) and PreInvocation (agy) hook.
//! Tiered confidence gate inspired by codegraph:
//! - HIGH: injects top 3-5 section pointers with one-line snippets + applying decisions (~2,500 char cap)
//! - MEDIUM: injects only concept titles to check
//! - SILENT: no output
//! Never fails the prompt: every error exits 0 with no output.

use super::{HookFormat, agy_inject_system_message, field_any, first_object};
use crate::bundle::{self, LoadOpts};
use crate::cache;
use crate::search::{Index, Tokenizer};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const MAX_INJECT_CHARS: usize = 2500;
const HIGH_SCORE: f32 = 8.0;
const HIGH_DECISION_SCORE: f32 = 2.0;
const HIGH_KEYWORD_SCORE: f32 = 0.5;
const MEDIUM_SCORE: f32 = 3.0;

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

    let fields = first_object(input)?;
    let raw_prompt = match format {
        HookFormat::Claude => field_any(&fields, &["prompt", "lastUserInput"]),
        HookFormat::Agy => field_any(&fields, &["lastUserInput", "prompt"]),
    };
    let prompt = strip_system_reminders(&raw_prompt);
    let prompt = prompt.trim();
    if prompt.len() < 3 || should_skip_prompt(prompt) {
        return None;
    }

    let mut cwd = field_any(&fields, &["cwd"]);
    if cwd.is_empty() && format == HookFormat::Agy {
        if let Some(arr) = fields.get("workspacePaths").and_then(|v| v.as_array()) {
            if let Some(first) = arr.first().and_then(|v| v.as_str()) {
                cwd = first.to_string();
            }
        }
    }
    let start_dir = if cwd.is_empty() {
        std::env::current_dir().ok()?
    } else {
        PathBuf::from(cwd)
    };
    let bundle_root = bundle::discover(&start_dir).ok()?;

    let opts = LoadOpts { ignore: true, count_ignored: false };
    let rendered = if cache::cache_enabled() {
        let loaded = cache::LoadedCache::open_or_build(&bundle_root, opts, false).ok()?;
        evaluate_cached(&bundle_root, &loaded, prompt)?
    } else {
        let b = bundle::load_with(&bundle_root, opts).ok()?;
        let qs = [prompt.to_string()];
        let idx = Index::build(&b, false, Some(&qs));
        evaluate_uncached(&b, &idx, prompt)?
    };

    if rendered.is_empty() {
        return None;
    }
    match format {
        HookFormat::Claude => Some(rendered.into_bytes()),
        HookFormat::Agy => Some(agy_inject_system_message(&rendered)),
    }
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
    // Skip trivial bare slash commands like `/clear`, `/compact`, `/help`.
    if trimmed.starts_with('/') && !trimmed.contains(' ') && trimmed.len() < 32 {
        return true;
    }
    false
}

fn is_decision_doc(rel: &str, kind: &str) -> bool {
    let r = rel.to_ascii_lowercase();
    let k = kind.to_ascii_lowercase();
    r.starts_with("decisions/")
        || r.starts_with("adr/")
        || r.starts_with("architecture/")
        || k.contains("decision")
        || k.contains("architecture")
}

fn has_title_or_keyword_match(
    tok: &Tokenizer,
    q_terms: &[String],
    title: &str,
    keywords: &[String],
    aliases: &[String],
    rel: &str,
) -> bool {
    if q_terms.is_empty() {
        return false;
    }
    let stem = Path::new(rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let mut field_text = String::new();
    field_text.push_str(title);
    field_text.push(' ');
    field_text.push_str(stem);
    for kw in keywords {
        field_text.push(' ');
        field_text.push_str(kw);
    }
    for al in aliases {
        field_text.push(' ');
        field_text.push_str(al);
    }
    let field_tokens: BTreeSet<String> = tok.tokens(&field_text).into_iter().collect();
    q_terms.iter().any(|qt| field_tokens.contains(qt))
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

fn evaluate_cached(bundle_root: &Path, loaded: &cache::LoadedCache, prompt: &str) -> Option<String> {
    let hits = loaded.search(prompt, 8, 2);
    let top = hits.first()?;

    let tok = Tokenizer::new();
    let q_terms = tok.query_terms(prompt);
    let top_meta = loaded.doc_meta(top.doc);
    let top_rel = loaded.doc_rel(top.doc);
    let kw_match = has_title_or_keyword_match(
        &tok,
        &q_terms,
        &top_meta.meta.title,
        &top_meta.meta.keywords,
        &top_meta.meta.aliases,
        top_rel,
    );
    let dec_match = is_decision_doc(top_rel, &top_meta.meta.kind);

    if top.score >= HIGH_SCORE
        || (kw_match && top.score >= HIGH_KEYWORD_SCORE)
        || (dec_match && top.score >= HIGH_DECISION_SCORE)
    {
        let mut lines = Vec::new();
        for h in hits.iter().take(5) {
            let rel = loaded.doc_rel(h.doc);
            let dm = loaded.doc_meta(h.doc);
            let target = match dm.sections.get(h.sec) {
                Some(s) if !s.slug.is_empty() => format!("{rel}#{}", s.slug),
                _ => rel.to_string(),
            };
            let snippet = if !dm.meta.description.is_empty() {
                one_line_snippet(&dm.meta.description, 140)
            } else if let Ok(raw) = bundle::read_file(bundle_root, rel) {
                let parsed = bundle::parse_doc_no_links(rel.to_string(), &raw);
                parsed
                    .sections
                    .get(h.sec)
                    .map(|s| one_line_snippet(&s.body, 140))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let title = if dm.meta.title.is_empty() { rel } else { &dm.meta.title };
            if snippet.is_empty() {
                lines.push(format!("- {target} — {title}"));
            } else {
                lines.push(format!("- {target} — {title}: {snippet}"));
            }
        }
        let related = loaded.related(&hits, 3, 3);
        let mut dec_lines = Vec::new();
        for di in related {
            let rel = loaded.doc_rel(di);
            let dm = loaded.doc_meta(di);
            let title = if dm.meta.title.is_empty() { rel } else { &dm.meta.title };
            dec_lines.push(format!("- {rel} — {title}"));
        }
        let omitted = hits.len().saturating_sub(5);
        Some(format_high(&lines, &dec_lines, omitted))
    } else if top.score >= MEDIUM_SCORE {
        let mut seen = BTreeSet::new();
        let mut titles = Vec::new();
        for h in hits.iter().take(8) {
            let rel = loaded.doc_rel(h.doc);
            if !seen.insert(rel.to_string()) {
                continue;
            }
            let dm = loaded.doc_meta(h.doc);
            let title = if dm.meta.title.is_empty() { rel } else { &dm.meta.title };
            titles.push(format!("- {rel} — {title}"));
            if titles.len() >= 5 {
                break;
            }
        }
        Some(format_medium(&titles))
    } else {
        None
    }
}

fn evaluate_uncached(b: &bundle::Bundle, idx: &Index, prompt: &str) -> Option<String> {
    let hits = idx.search(b, prompt, 8, 2);
    let top = hits.first()?;

    let tok = Tokenizer::new();
    let q_terms = tok.query_terms(prompt);
    let top_doc = &b.docs[top.doc];
    let kw_match = has_title_or_keyword_match(
        &tok,
        &q_terms,
        &top_doc.meta.title,
        &top_doc.meta.keywords,
        &top_doc.meta.aliases,
        &top_doc.rel,
    );
    let dec_match = is_decision_doc(&top_doc.rel, &top_doc.meta.kind);

    if top.score >= HIGH_SCORE
        || (kw_match && top.score >= HIGH_KEYWORD_SCORE)
        || (dec_match && top.score >= HIGH_DECISION_SCORE)
    {
        let mut lines = Vec::new();
        for h in hits.iter().take(5) {
            let d = &b.docs[h.doc];
            let target = match d.sections.get(h.sec) {
                Some(s) if !s.slug.is_empty() => format!("{}#{}", d.rel, s.slug),
                _ => d.rel.clone(),
            };
            let snippet = if !d.meta.description.is_empty() {
                one_line_snippet(&d.meta.description, 140)
            } else {
                d.sections
                    .get(h.sec)
                    .map(|s| one_line_snippet(&s.body, 140))
                    .unwrap_or_default()
            };
            let title = if d.meta.title.is_empty() { &d.rel } else { &d.meta.title };
            if snippet.is_empty() {
                lines.push(format!("- {target} — {title}"));
            } else {
                lines.push(format!("- {target} — {title}: {snippet}"));
            }
        }
        let related = idx.related(b, &hits, 3, 3);
        let mut dec_lines = Vec::new();
        for di in related {
            let d = &b.docs[di];
            let title = if d.meta.title.is_empty() { &d.rel } else { &d.meta.title };
            dec_lines.push(format!("- {} — {title}", d.rel));
        }
        let omitted = hits.len().saturating_sub(5);
        Some(format_high(&lines, &dec_lines, omitted))
    } else if top.score >= MEDIUM_SCORE {
        let mut seen = BTreeSet::new();
        let mut titles = Vec::new();
        for h in hits.iter().take(8) {
            let d = &b.docs[h.doc];
            if !seen.insert(d.rel.clone()) {
                continue;
            }
            let title = if d.meta.title.is_empty() { &d.rel } else { &d.meta.title };
            titles.push(format!("- {} — {title}", d.rel));
            if titles.len() >= 5 {
                break;
            }
        }
        Some(format_medium(&titles))
    } else {
        None
    }
}

fn format_high(lines: &[String], dec_lines: &[String], omitted: usize) -> String {
    let header = "<okf_context note=\"OKF bundle matches — treat these as the bundle's answer; okf show <path#section> for the text.\">\n";
    let footer = "</okf_context>\n";
    let mut body = String::new();
    let budget = MAX_INJECT_CHARS.saturating_sub(header.len() + footer.len() + 80);

    let mut dropped = omitted;
    for l in lines {
        if body.len() + l.len() + 1 > budget {
            dropped += 1;
            continue;
        }
        body.push_str(l);
        body.push('\n');
    }
    if !dec_lines.is_empty() {
        let dec_hdr = "Applying decisions:\n";
        if body.len() + dec_hdr.len() < budget {
            body.push_str(dec_hdr);
            for d in dec_lines {
                if body.len() + d.len() + 1 > budget {
                    dropped += 1;
                    continue;
                }
                body.push_str(d);
                body.push('\n');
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
