//! `okf keywords suggest`: propose `keywords:` per concept from replay events (query -> opened concept).
//! Prints proposals; never writes to any bundle file.

use crate::bundle;
use crate::search::Tokenizer;
use anyhow::Result;
use clap::Subcommand;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum KeywordsCmd {
    /// Propose missing keywords per concept from replay events JSONL (prints, never writes).
    Suggest {
        /// The bundle (.okf/ folder).
        bundle: PathBuf,
        /// Replay events JSONL file (each line: query + gold/opened/concept).
        #[arg(long)]
        events: PathBuf,
        /// Maximum suggested keywords per concept.
        #[arg(long, default_value_t = 8)]
        max: usize,
    },
}

pub fn run(cmd: KeywordsCmd) -> Result<()> {
    match cmd {
        KeywordsCmd::Suggest { bundle: dir, events, max } => suggest(&dir, &events, max),
    }
}

fn extract_targets(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["gold", "opened", "targets", "files", "concept", "file", "path", "target"] {
        match v.get(key) {
            Some(Value::String(s)) if !s.is_empty() => out.push(s.clone()),
            Some(Value::Array(arr)) => {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        if !s.is_empty() {
                            out.push(s.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Extract clean raw candidate words (preserving original spelling, lowercased, >= 3 chars,
/// not stop words, not purely digits/paths) alongside their stemmed/folded token for matching.
fn query_candidates(tok: &Tokenizer, query: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen_key = BTreeSet::new();
    for raw in query.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')) {
        let w = raw.trim_matches(|c| c == '-' || c == '_');
        if w.chars().count() < 3 || w.chars().count() > 40 {
            continue;
        }
        if w.chars().all(|c| c.is_ascii_digit() || c == '-' || c == '_') {
            continue;
        }
        let low = w.to_lowercase();
        let toks = tok.tokens_base(&low);
        if toks.is_empty() {
            continue;
        }
        let stem_key = toks[0].clone();
        if seen_key.insert(stem_key.clone()) {
            out.push((low, stem_key));
        }
    }
    out
}

pub fn suggest(bundle_dir: &Path, events_path: &Path, max_per_concept: usize) -> Result<()> {
    let root = if bundle_dir.join(".okf").is_dir() {
        bundle_dir.join(".okf")
    } else {
        bundle_dir.to_path_buf()
    };
    let canon_root = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let b = bundle::load(&root)?;
    let tok = Tokenizer::new();

    // Build set of existing tokens per concept (title + description + tags + keywords + aliases + headings + body + path).
    let mut concept_tokens: HashMap<String, BTreeSet<String>> = HashMap::new();
    for d in &b.docs {
        if d.is_index || d.is_log {
            continue;
        }
        let mut all_text = format!(
            "{} {} {} {} {} {}",
            d.rel.trim_end_matches(".md").replace('/', " "),
            d.meta.title,
            d.meta.description,
            d.meta.tags.join(" "),
            d.meta.keywords.join(" "),
            d.meta.aliases.join(" "),
        );
        for s in &d.sections {
            all_text.push(' ');
            all_text.push_str(&s.headings.join(" "));
            all_text.push(' ');
            all_text.push_str(&s.body);
        }
        let toks: BTreeSet<String> = tok.tokens(&all_text).into_iter().collect();
        concept_tokens.insert(d.rel.clone(), toks);
    }

    // Count missing query candidate words per opened concept.
    let mut counts: BTreeMap<String, HashMap<String, (usize, String)>> = BTreeMap::new();
    let file = std::fs::File::open(events_path)?;
    for line in BufReader::new(file).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        // If event specifies a bundle path, filter to events for this bundle.
        if let Some(ev_bundle) = v.get("bundle").and_then(Value::as_str) {
            if !ev_bundle.is_empty() {
                let ev_canon = std::fs::canonicalize(ev_bundle).unwrap_or_else(|_| PathBuf::from(ev_bundle));
                if ev_canon != canon_root {
                    continue;
                }
            }
        }
        let query = v.get("query").and_then(Value::as_str).unwrap_or("");
        if query.trim().is_empty() {
            continue;
        }
        let targets = extract_targets(&v);
        if targets.is_empty() {
            continue;
        }
        let cands = query_candidates(&tok, query);
        if cands.is_empty() {
            continue;
        }
        for raw_t in targets {
            let norm_t = raw_t
                .trim_start_matches('/')
                .strip_prefix(".okf/")
                .unwrap_or(raw_t.trim_start_matches('/'))
                .to_string();
            let Some(existing) = concept_tokens.get(&norm_t) else {
                continue;
            };
            let entry = counts.entry(norm_t).or_default();
            for (surface, stem_key) in &cands {
                if existing.contains(stem_key) {
                    continue;
                }
                let slot = entry.entry(stem_key.clone()).or_insert_with(|| (0, surface.clone()));
                slot.0 += 1;
            }
        }
    }

    if counts.is_empty() {
        println!("No keyword suggestions for {} from {}.", root.display(), events_path.display());
        return Ok(());
    }

    for (rel, map) in counts {
        let mut ranked: Vec<(usize, String)> = map
            .into_values()
            .collect();
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let top: Vec<String> = ranked.into_iter().take(max_per_concept).map(|(_, w)| w).collect();
        if top.is_empty() {
            continue;
        }
        println!("{rel}:");
        println!("  keywords: [{}]", top.join(", "));
    }
    Ok(())
}
