//! The link graph of a bundle and a weighted PageRank over it.
//!
//! Nodes are concept files (log.md is left out). An edge is a markdown link.
//! The teleport vector gives index files half the weight of a concept, so a rank
//! comes mostly from links, not from being a table of contents.

use crate::bundle::Bundle;
use rustc_hash::FxHashMap;

/// What a concept is, from its folder or its type.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Role {
    Decision,
    Architecture,
    Index,
    Other,
}

pub fn role(rel: &str, kind: &str, is_index: bool) -> Role {
    let k = kind.to_lowercase();
    let top = rel.split('/').next().unwrap_or("").to_lowercase();
    if is_index {
        Role::Index
    } else if k.contains("decision") || k == "adr" || top.contains("decision") || top == "adr" || top == "adrs" {
        Role::Decision
    } else if k.contains("architecture") || top.contains("architect") {
        Role::Architecture
    } else {
        Role::Other
    }
}

pub struct Graph {
    /// Neighbours by doc index, both directions, index files left out.
    pub near: Vec<Vec<usize>>,
    /// PageRank scaled so the mean concept is 1.0.
    pub rank: Vec<f32>,
    pub roles: Vec<Role>,
}

pub const DAMPING: f32 = 0.85;

impl Graph {
    pub fn build(b: &Bundle) -> Self {
        let n = b.docs.len();
        let at: FxHashMap<&str, usize> = b.docs.iter().enumerate().map(|(i, d)| (d.rel.as_str(), i)).collect();
        let roles: Vec<Role> = b.docs.iter().map(|d| role(&d.rel, &d.meta.kind, d.is_index)).collect();
        let mut out: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut near: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, d) in b.docs.iter().enumerate() {
            if d.is_log || crate::bundle::is_raw_rel(&d.rel) {
                continue;
            }
            for l in &d.links {
                let Some(&j) = at.get(l.as_str()) else { continue };
                if j == i || b.docs[j].is_log || crate::bundle::is_raw_rel(&b.docs[j].rel) {
                    continue;
                }
                if !out[i].contains(&j) {
                    out[i].push(j);
                }
                if !d.is_index && !b.docs[j].is_index {
                    if !near[i].contains(&j) {
                        near[i].push(j);
                    }
                    if !near[j].contains(&i) {
                        near[j].push(i);
                    }
                }
            }
        }
        // Teleport: where a reader starts. Index files half; log.md never.
        let mut tele: Vec<f32> = (0..n)
            .map(|i| {
                if b.docs[i].is_log {
                    return 0.0;
                }
                if roles[i] == Role::Index { 0.5 } else { 1.0 }
            })
            .collect();
        let ts: f32 = tele.iter().sum::<f32>().max(1e-9);
        tele.iter_mut().for_each(|t| *t /= ts);
        let mut pr = tele.clone();
        for _ in 0..40 {
            let mut next = vec![0.0f32; n];
            let mut dangling = 0.0;
            for i in 0..n {
                if out[i].is_empty() {
                    dangling += pr[i];
                    continue;
                }
                let share = DAMPING * pr[i] / out[i].len() as f32;
                for &j in &out[i] {
                    next[j] += share;
                }
            }
            let base = 1.0 - DAMPING + DAMPING * dangling;
            for i in 0..n {
                next[i] += base * tele[i];
            }
            let delta: f32 = next.iter().zip(&pr).map(|(a, b)| (a - b).abs()).sum();
            pr = next;
            if delta < 1e-6 {
                break;
            }
        }
        let live = b.docs.iter().filter(|d| !d.is_log).count().max(1) as f32;
        let rank = pr.iter().map(|p| p * live).collect();
        Graph { near, rank, roles }
    }
}

/// Summary node exported by [`audit`].
#[derive(Debug, Clone)]
pub struct AuditNode {
    pub rel: String,
    pub title: String,
    pub kind: String,
    pub status: String,
    pub trust_tier: &'static str,
    pub stale_verification: bool,
    pub expired_stale_after: bool,
    pub is_index: bool,
    pub pagerank: f32,
    pub in_degree: usize,
    pub out_degree: usize,
    pub tags: Vec<String>,
}

/// Directed edge exported by [`audit`].
#[derive(Debug, Clone)]
pub struct AuditEdge {
    pub source: String,
    pub target: String,
    pub kind: &'static str,
}

/// Unresolved `.md` link target aggregated across the bundle.
#[derive(Debug, Clone)]
pub struct WantedPage {
    pub target: String,
    pub count: usize,
    pub sources: Vec<String>,
}

/// Deprecated concept whose `superseded_by` chain is missing or broken.
#[derive(Debug, Clone)]
pub struct BrokenSupersession {
    pub concept: String,
    pub target: String,
    pub reason: &'static str,
}

/// Plain-text mention of an existing concept that is not yet linked.
#[derive(Debug, Clone)]
pub struct UnlinkedMention {
    pub file: String,
    pub target: String,
    pub matched_term: String,
    pub line: usize,
}

/// Trust-tier counts across non-index, non-log concepts.
#[derive(Debug, Clone, Default)]
pub struct TrustCounts {
    pub human_reviewed: usize,
    pub machine_confirmed: usize,
    pub unverified: usize,
    pub stale_verification: usize,
    pub expired_stale_after: usize,
}

/// Full bundle-wide graph and health audit returned by [`audit`].
#[derive(Debug, Clone)]
pub struct GraphAudit {
    pub nodes: Vec<AuditNode>,
    pub edges: Vec<AuditEdge>,
    pub orphans: Vec<String>,
    pub wanted_pages: Vec<WantedPage>,
    pub broken_supersessions: Vec<BrokenSupersession>,
    pub trust_counts: TrustCounts,
    pub epistemic_edge_counts: std::collections::BTreeMap<&'static str, usize>,
    pub unlinked_mentions: Vec<UnlinkedMention>,
}

const MENTION_STOPWORDS: &[&str] = &[
    "overview", "notes", "index", "guide", "readme", "summary", "design", "setup", "config",
    "status", "tests", "draft", "stable", "deprecated", "decision", "decisions", "reference",
    "getting started", "update log", "architecture", "results", "patterns", "concepts",
    "entities", "sources", "synthesis", "template", "history", "changelog", "notes summary",
];

fn mask_inline_code_and_links(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = bytes.to_vec();
    let n = bytes.len();
    let mut i = 0;
    // Mask inline code spans `...`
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
                    for b in &mut out[start..j + ticks] {
                        *b = b' ';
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
    // Mask markdown links [...](...) and wikilinks [[...]]
    i = 0;
    while i < n {
        if out[i] == b'[' && i + 1 < n && out[i + 1] == b'[' {
            if let Some(rel_end) = std::str::from_utf8(&out[i + 2..]).ok().and_then(|s| s.find("]]")) {
                let end = i + 2 + rel_end + 2;
                for b in &mut out[i..end] {
                    *b = b' ';
                }
                i = end;
                continue;
            }
        } else if out[i] == b'[' {
            if let Some(mid) = out[i + 1..].iter().position(|&b| b == b']') {
                let m = i + 1 + mid;
                if m + 1 < n && out[m + 1] == b'(' {
                    if let Some(end_rel) = out[m + 2..].iter().position(|&b| b == b')') {
                        let end = m + 2 + end_rel + 1;
                        for b in &mut out[i..end] {
                            *b = b' ';
                        }
                        i = end;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    // Mask URLs http(s)://...
    let s = String::from_utf8_lossy(&out).into_owned();
    let mut chars: Vec<char> = s.chars().collect();
    for scheme in ["https://", "http://"] {
        let mut pos = 0;
        while let Some(found) = s[pos..].find(scheme) {
            let byte_start = pos + found;
            let byte_end = s[byte_start..]
                .find(|c: char| c.is_whitespace() || c == ')' || c == ']' || c == '>' || c == '"')
                .map(|off| byte_start + off)
                .unwrap_or(s.len());
            let ch_start = s[..byte_start].chars().count();
            let ch_end = s[..byte_end].chars().count();
            for ch in &mut chars[ch_start..ch_end] {
                *ch = ' ';
            }
            pos = byte_end;
        }
    }
    chars.into_iter().collect()
}

fn scan_unlinked_mentions(b: &Bundle, at: &FxHashMap<&str, usize>) -> Vec<UnlinkedMention> {
    let mut term_to_target: Vec<(String, String)> = Vec::new();
    let mut seen_terms: std::collections::HashSet<String> = std::collections::HashSet::new();
    for d in &b.docs {
        if d.is_index || d.is_log || crate::bundle::is_raw_rel(&d.rel) {
            continue;
        }
        let stem = d.rel.rsplit('/').next().unwrap_or(&d.rel).trim_end_matches(".md");
        let mut cands: Vec<&str> = vec![stem];
        if !d.meta.title.trim().is_empty() {
            cands.push(d.meta.title.trim());
        }
        for a in &d.meta.aliases {
            if !a.trim().is_empty() {
                cands.push(a.trim());
            }
        }
        for raw in cands {
            let term = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            if term.chars().count() < 4 || term.contains(['[', ']', '(', ')', '`', '\n', '\r']) {
                continue;
            }
            let low = term.to_lowercase();
            if MENTION_STOPWORDS.contains(&low.as_str()) {
                continue;
            }
            if seen_terms.insert(low) {
                term_to_target.push((term, d.rel.clone()));
            }
        }
    }
    if term_to_target.is_empty() {
        return Vec::new();
    }
    // Sort longest first so Aho-Corasick LeftmostLongest prefers specific concept names.
    term_to_target.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    let patterns: Vec<&str> = term_to_target.iter().map(|(t, _)| t.as_str()).collect();
    let Ok(ac) = aho_corasick::AhoCorasickBuilder::new()
        .ascii_case_insensitive(true)
        .match_kind(aho_corasick::MatchKind::LeftmostLongest)
        .build(&patterns)
    else {
        return Vec::new();
    };

    let mut mentions = Vec::new();
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    for d in &b.docs {
        if d.is_index || d.is_log || crate::bundle::is_raw_rel(&d.rel) {
            continue;
        }
        let path = b.root.join(&d.rel);
        let Ok(raw_text) = std::fs::read_to_string(&path) else { continue };
        let text = raw_text.strip_prefix('\u{feff}').unwrap_or(&raw_text);
        let (_, body) = crate::validate::split_frontmatter(text);
        let fm_lines = text[..text.len().saturating_sub(body.len())].lines().count();

        let mut linked: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for l in &d.links {
            if at.contains_key(l.as_str()) {
                linked.insert(l.as_str());
            }
        }
        for (_, t) in &d.meta.epistemic {
            if at.contains_key(t.as_str()) {
                linked.insert(t.as_str());
            }
        }

        let mut in_fence: Option<char> = None;
        for (idx, line) in body.lines().enumerate() {
            let trimmed = line.trim_start();
            if let Some(fc) = in_fence {
                if trimmed.starts_with(fc) && trimmed.bytes().take_while(|&b| b == fc as u8).count() >= 3 {
                    in_fence = None;
                }
                continue;
            }
            if trimmed.starts_with("```") {
                in_fence = Some('`');
                continue;
            }
            if trimmed.starts_with("~~~") {
                in_fence = Some('~');
                continue;
            }
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let masked = mask_inline_code_and_links(line);
            if masked.trim().is_empty() {
                continue;
            }
            let mut seen_on_line: std::collections::HashSet<&str> = std::collections::HashSet::new();
            for m in ac.find_iter(&masked) {
                let target = term_to_target[m.pattern().as_usize()].1.as_str();
                if target == d.rel || linked.contains(target) || seen_on_line.contains(target) {
                    continue;
                }
                let prev_ok = masked[..m.start()].chars().next_back().is_none_or(|c| !is_word(c));
                let next_ok = masked[m.end()..].chars().next().is_none_or(|c| !is_word(c));
                if !prev_ok || !next_ok {
                    continue;
                }
                seen_on_line.insert(target);
                mentions.push(UnlinkedMention {
                    file: d.rel.clone(),
                    target: target.to_string(),
                    matched_term: masked[m.start()..m.end()].to_string(),
                    line: fm_lines + idx + 1,
                });
            }
        }
    }
    mentions.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.line.cmp(&b.line)).then_with(|| a.target.cmp(&b.target)));
    mentions
}

/// Build a bundle-wide graph and health audit (PageRank, trust tiers, orphans, wanted pages,
/// broken supersession chains, epistemic edges, and optional unlinked prose mentions).
pub fn audit(b: &Bundle, include_mentions: bool) -> GraphAudit {
    let g = Graph::build(b);
    let now_utc = chrono::Utc::now();
    let at: FxHashMap<&str, usize> = b.docs.iter().enumerate().map(|(i, d)| (d.rel.as_str(), i)).collect();

    let mut edges: Vec<AuditEdge> = Vec::new();
    let mut edge_seen: std::collections::HashSet<(String, String, &'static str)> = std::collections::HashSet::new();
    let mut epistemic_edge_counts: std::collections::BTreeMap<&'static str, usize> = std::collections::BTreeMap::new();
    let mut in_deg: Vec<usize> = vec![0; b.docs.len()];
    let mut out_deg: Vec<usize> = vec![0; b.docs.len()];
    let mut non_index_in: Vec<usize> = vec![0; b.docs.len()];
    let mut wanted_map: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    let mut broken_supersessions: Vec<BrokenSupersession> = Vec::new();

    let mut push_edge = |src_i: usize, dst_i: usize, kind: &'static str, count_ep: bool| {
        if src_i == dst_i
            || b.docs[src_i].is_log
            || b.docs[dst_i].is_log
            || crate::bundle::is_raw_rel(&b.docs[src_i].rel)
            || crate::bundle::is_raw_rel(&b.docs[dst_i].rel)
        {
            return;
        }
        let src = b.docs[src_i].rel.clone();
        let dst = b.docs[dst_i].rel.clone();
        if edge_seen.insert((src.clone(), dst.clone(), kind)) {
            out_deg[src_i] += 1;
            in_deg[dst_i] += 1;
            if !b.docs[src_i].is_index {
                non_index_in[dst_i] += 1;
            }
            if count_ep {
                *epistemic_edge_counts.entry(kind).or_insert(0) += 1;
                non_index_in[src_i] = non_index_in[src_i].max(1);
            }
            edges.push(AuditEdge { source: src, target: dst, kind });
        }
    };

    for (i, d) in b.docs.iter().enumerate() {
        if d.is_log || crate::bundle::is_raw_rel(&d.rel) {
            continue;
        }
        for l in &d.links {
            if l.ends_with("/log.md") || l == "log.md" || crate::bundle::is_raw_rel(l) {
                continue;
            }
            if let Some(&j) = at.get(l.as_str()) {
                push_edge(i, j, "LINKS_TO", false);
            } else {
                let srcs = wanted_map.entry(l.clone()).or_default();
                if !srcs.contains(&d.rel) {
                    srcs.push(d.rel.clone());
                }
            }
        }
        if !d.meta.superseded_by.is_empty() {
            match at.get(d.meta.superseded_by.as_str()) {
                Some(&rep) => {
                    push_edge(rep, i, "SUPERSEDES", true);
                    if b.docs[rep].meta.is_superseded() || b.docs[rep].meta.status.eq_ignore_ascii_case("deprecated") {
                        broken_supersessions.push(BrokenSupersession {
                            concept: d.rel.clone(),
                            target: d.meta.superseded_by.clone(),
                            reason: "target is also deprecated/superseded",
                        });
                    }
                }
                None => {
                    broken_supersessions.push(BrokenSupersession {
                        concept: d.rel.clone(),
                        target: d.meta.superseded_by.clone(),
                        reason: "target does not exist",
                    });
                }
            }
        } else if d.meta.status.eq_ignore_ascii_case("deprecated") {
            broken_supersessions.push(BrokenSupersession {
                concept: d.rel.clone(),
                target: String::new(),
                reason: "deprecated concept has no superseded_by",
            });
        }
        for (kind, target) in &d.meta.epistemic {
            if let Some(&j) = at.get(target.as_str()) {
                push_edge(i, j, kind.as_str(), true);
            }
        }
    }

    let mut nodes = Vec::new();
    let mut orphans = Vec::new();
    let mut trust_counts = TrustCounts::default();
    for (i, d) in b.docs.iter().enumerate() {
        if d.is_log || crate::bundle::is_raw_rel(&d.rel) {
            continue;
        }
        let expired = !d.is_index
            && !d.meta.is_superseded()
            && !d.meta.status.eq_ignore_ascii_case("deprecated")
            && crate::bundle::is_stale_after(&d.meta.stale_after, &d.meta.date, now_utc);
        if !d.is_index {
            match d.meta.trust_tier {
                crate::bundle::TrustTier::HumanReviewed => trust_counts.human_reviewed += 1,
                crate::bundle::TrustTier::MachineConfirmed => trust_counts.machine_confirmed += 1,
                crate::bundle::TrustTier::Unverified => trust_counts.unverified += 1,
            }
            if d.meta.stale_verification {
                trust_counts.stale_verification += 1;
            }
            if expired {
                trust_counts.expired_stale_after += 1;
            }
            if !d.meta.is_superseded()
                && !d.meta.status.eq_ignore_ascii_case("deprecated")
                && non_index_in[i] == 0
            {
                orphans.push(d.rel.clone());
            }
        }
        nodes.push(AuditNode {
            rel: d.rel.clone(),
            title: d.meta.title.clone(),
            kind: d.meta.kind.clone(),
            status: d.meta.status.clone(),
            trust_tier: d.meta.trust_tier.as_str(),
            stale_verification: d.meta.stale_verification,
            expired_stale_after: expired,
            is_index: d.is_index,
            pagerank: (g.rank[i] * 1000.0).round() / 1000.0,
            in_degree: in_deg[i],
            out_degree: out_deg[i],
            tags: d.meta.tags.clone(),
        });
    }
    orphans.sort();
    broken_supersessions.sort_by(|a, b| a.concept.cmp(&b.concept));

    let mut wanted_pages: Vec<WantedPage> = wanted_map
        .into_iter()
        .map(|(target, mut sources)| {
            sources.sort();
            WantedPage { count: sources.len(), target, sources }
        })
        .collect();
    wanted_pages.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.target.cmp(&b.target)));

    let unlinked_mentions = if include_mentions {
        scan_unlinked_mentions(b, &at)
    } else {
        Vec::new()
    };

    GraphAudit {
        nodes,
        edges,
        orphans,
        wanted_pages,
        broken_supersessions,
        trust_counts,
        epistemic_edge_counts,
        unlinked_mentions,
    }
}

pub fn render_text(audit: &GraphAudit, out: &mut Vec<u8>) -> anyhow::Result<()> {
    use std::io::Write;
    let concepts = audit.nodes.iter().filter(|n| !n.is_index).count();
    let indexes = audit.nodes.len().saturating_sub(concepts);
    let ep_total: usize = audit.epistemic_edge_counts.values().sum();
    writeln!(
        out,
        "Graph: {concepts} concept(s), {indexes} index(es), {} edge(s) ({ep_total} epistemic)",
        audit.edges.len()
    )?;
    let tc = &audit.trust_counts;
    writeln!(
        out,
        "Trust: {} human-reviewed, {} machine-confirmed, {} unverified ({} stale verification, {} expired stale_after)",
        tc.human_reviewed, tc.machine_confirmed, tc.unverified, tc.stale_verification, tc.expired_stale_after
    )?;
    if !audit.epistemic_edge_counts.is_empty() {
        let parts: Vec<String> = audit.epistemic_edge_counts.iter().map(|(k, v)| format!("{k}={v}")).collect();
        writeln!(out, "Epistemic edges: {}", parts.join(", "))?;
    }
    let mut hubs: Vec<&AuditNode> = audit.nodes.iter().filter(|n| !n.is_index).collect();
    hubs.sort_by(|a, b| b.pagerank.partial_cmp(&a.pagerank).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.rel.cmp(&b.rel)));
    if !hubs.is_empty() {
        writeln!(out, "\nTop hubs (PageRank):")?;
        for n in hubs.iter().take(8) {
            writeln!(out, "  {:>6.3}  in={:<3} out={:<3}  {}  [{}]", n.pagerank, n.in_degree, n.out_degree, n.rel, n.trust_tier)?;
        }
    }
    if !audit.orphans.is_empty() {
        writeln!(out, "\nOrphans ({}):", audit.orphans.len())?;
        for o in audit.orphans.iter().take(15) {
            writeln!(out, "  {o}")?;
        }
        if audit.orphans.len() > 15 {
            writeln!(out, "  ... {} more", audit.orphans.len() - 15)?;
        }
    }
    if !audit.wanted_pages.is_empty() {
        writeln!(out, "\nWanted pages ({}):", audit.wanted_pages.len())?;
        for w in audit.wanted_pages.iter().take(15) {
            writeln!(out, "  {:>2}x  {}  (from {})", w.count, w.target, w.sources.join(", "))?;
        }
        if audit.wanted_pages.len() > 15 {
            writeln!(out, "  ... {} more", audit.wanted_pages.len() - 15)?;
        }
    }
    if !audit.broken_supersessions.is_empty() {
        writeln!(out, "\nBroken supersessions ({}):", audit.broken_supersessions.len())?;
        for s in &audit.broken_supersessions {
            if s.target.is_empty() {
                writeln!(out, "  {}  ({})", s.concept, s.reason)?;
            } else {
                writeln!(out, "  {} -> {}  ({})", s.concept, s.target, s.reason)?;
            }
        }
    }
    if !audit.unlinked_mentions.is_empty() {
        writeln!(out, "\nUnlinked mentions ({}):", audit.unlinked_mentions.len())?;
        for m in audit.unlinked_mentions.iter().take(25) {
            writeln!(out, "  {}:{}  {:?} -> {}", m.file, m.line, m.matched_term, m.target)?;
        }
        if audit.unlinked_mentions.len() > 25 {
            writeln!(out, "  ... {} more", audit.unlinked_mentions.len() - 25)?;
        }
    }
    Ok(())
}

pub fn render_json(audit: &GraphAudit, out: &mut Vec<u8>) -> anyhow::Result<()> {
    use serde_json::json;
    use std::io::Write;
    let payload = json!({
        "stats": {
            "nodes": audit.nodes.len(),
            "concepts": audit.nodes.iter().filter(|n| !n.is_index).count(),
            "edges": audit.edges.len(),
            "orphans": audit.orphans.len(),
            "wanted_pages": audit.wanted_pages.len(),
            "broken_supersessions": audit.broken_supersessions.len(),
            "unlinked_mentions": audit.unlinked_mentions.len(),
        },
        "trust_tier_counts": {
            "human-reviewed": audit.trust_counts.human_reviewed,
            "machine-confirmed": audit.trust_counts.machine_confirmed,
            "unverified": audit.trust_counts.unverified,
            "stale_verification": audit.trust_counts.stale_verification,
            "expired_stale_after": audit.trust_counts.expired_stale_after,
        },
        "epistemic_edge_counts": audit.epistemic_edge_counts,
        "nodes": audit.nodes.iter().map(|n| json!({
            "id": n.rel,
            "title": n.title,
            "type": n.kind,
            "status": n.status,
            "trust_tier": n.trust_tier,
            "stale_verification": n.stale_verification,
            "expired_stale_after": n.expired_stale_after,
            "is_index": n.is_index,
            "pagerank": n.pagerank,
            "in_degree": n.in_degree,
            "out_degree": n.out_degree,
            "tags": n.tags,
        })).collect::<Vec<_>>(),
        "edges": audit.edges.iter().map(|e| json!({
            "source": e.source,
            "target": e.target,
            "type": e.kind,
        })).collect::<Vec<_>>(),
        "orphans": audit.orphans,
        "wanted_pages": audit.wanted_pages.iter().map(|w| json!({
            "target": w.target,
            "count": w.count,
            "sources": w.sources,
        })).collect::<Vec<_>>(),
        "broken_supersessions": audit.broken_supersessions.iter().map(|b| json!({
            "concept": b.concept,
            "target": b.target,
            "reason": b.reason,
        })).collect::<Vec<_>>(),
        "unlinked_mentions": audit.unlinked_mentions.iter().map(|m| json!({
            "file": m.file,
            "target": m.target,
            "matched_term": m.matched_term,
            "line": m.line,
        })).collect::<Vec<_>>(),
    });
    writeln!(out, "{}", serde_json::to_string_pretty(&payload)?)?;
    Ok(())
}

/// Emit a zero-CDN, self-contained single-file HTML 2D force-directed graph explorer.
pub fn render_html(audit: &GraphAudit, title: &str) -> String {
    use serde_json::json;
    let data = json!({
        "title": title,
        "orphans": audit.orphans,
        "nodes": audit.nodes.iter().map(|n| json!({
            "id": n.rel,
            "title": n.title,
            "type": if n.kind.is_empty() { if n.is_index { "Index" } else { "Concept" } } else { &n.kind },
            "status": n.status,
            "trust": n.trust_tier,
            "stale": n.expired_stale_after || n.stale_verification,
            "index": n.is_index,
            "rank": n.pagerank,
            "in": n.in_degree,
            "out": n.out_degree,
            "tags": n.tags,
        })).collect::<Vec<_>>(),
        "edges": audit.edges.iter().map(|e| json!({
            "s": e.source,
            "t": e.target,
            "k": e.kind,
        })).collect::<Vec<_>>(),
    });
    // Prevent premature closing of the inline <script> block.
    let json_safe = serde_json::to_string(&data).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    let title_esc = title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title_esc} — OKF Graph</title>
<style>
:root {{
  --bg: #f6f7f9; --panel: #ffffff; --ink: #1a1f29; --muted: #5a6475; --line: #d8dee8;
  --accent: #2563eb; --ok: #15803d; --warn: #b45309; --bad: #b91c1c; --edge: #9aa6b8;
}}
@media (prefers-color-scheme: dark) {{
  :root:not([data-theme="light"]) {{
    --bg: #0f131a; --panel: #161c26; --ink: #e7ecf3; --muted: #93a0b4; --line: #273142;
    --accent: #60a5fa; --ok: #4ade80; --warn: #fbbf24; --bad: #f87171; --edge: #3d4b63;
  }}
}}
:root[data-theme="dark"] {{
  --bg: #0f131a; --panel: #161c26; --ink: #e7ecf3; --muted: #93a0b4; --line: #273142;
  --accent: #60a5fa; --ok: #4ade80; --warn: #fbbf24; --bad: #f87171; --edge: #3d4b63;
}}
* {{ box-sizing: border-box; }}
html, body {{ margin: 0; height: 100%; font: 13px/1.45 -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; background: var(--bg); color: var(--ink); }}
.app {{ display: grid; grid-template-columns: 1fr 310px; grid-template-rows: 48px 1fr; height: 100vh; }}
header {{ grid-column: 1 / -1; display: flex; align-items: center; gap: 10px; padding: 0 14px; background: var(--panel); border-bottom: 1px solid var(--line); }}
header h1 {{ font-size: 14px; margin: 0; white-space: nowrap; }}
header input {{ flex: 1; max-width: 280px; padding: 5px 9px; border: 1px solid var(--line); border-radius: 6px; background: var(--bg); color: var(--ink); }}
.chip {{ padding: 3px 8px; border: 1px solid var(--line); border-radius: 999px; background: var(--bg); color: var(--ink); cursor: pointer; font-size: 12px; }}
.chip.active {{ background: var(--accent); border-color: var(--accent); color: #fff; }}
.stats {{ margin-left: auto; color: var(--muted); font-size: 12px; white-space: nowrap; }}
main {{ position: relative; overflow: hidden; }}
canvas {{ display: block; width: 100%; height: 100%; cursor: grab; }}
canvas:active {{ cursor: grabbing; }}
aside {{ background: var(--panel); border-left: 1px solid var(--line); padding: 14px; overflow-y: auto; }}
aside h2 {{ font-size: 14px; margin: 0 0 6px; }}
.meta {{ color: var(--muted); font-size: 12px; margin-bottom: 10px; }}
.badge {{ display: inline-block; padding: 1px 6px; border-radius: 4px; border: 1px solid var(--line); margin: 0 4px 4px 0; font-size: 11px; }}
.badge.human {{ border-color: var(--ok); color: var(--ok); }}
.badge.warn {{ border-color: var(--warn); color: var(--warn); }}
.badge.bad {{ border-color: var(--bad); color: var(--bad); }}
.sec {{ margin-top: 12px; font-weight: 600; font-size: 11px; text-transform: uppercase; color: var(--muted); letter-spacing: .04em; }}
ul {{ list-style: none; padding: 0; margin: 4px 0 0; }}
li a {{ display: block; padding: 3px 4px; border-radius: 4px; color: var(--accent); text-decoration: none; cursor: pointer; word-break: break-word; }}
li a:hover {{ background: var(--bg); }}
.legend {{ position: absolute; left: 10px; bottom: 10px; display: flex; gap: 10px; flex-wrap: wrap; padding: 5px 9px; border-radius: 6px; background: var(--panel); border: 1px solid var(--line); font-size: 11px; color: var(--muted); }}
.dot {{ display: inline-block; width: 8px; height: 8px; border-radius: 50%; margin-right: 4px; }}
@media (max-width: 780px) {{ .app {{ grid-template-columns: 1fr; grid-template-rows: auto 58vh 1fr; }} aside {{ border-left: 0; border-top: 1px solid var(--line); }} header {{ flex-wrap: wrap; padding: 8px; }} }}
</style>
</head>
<body>
<div class="app">
  <header>
    <h1>{title_esc}</h1>
    <input id="q" type="search" placeholder="Search title, path, tag...">
    <button class="chip" id="f-ep">Epistemic only</button>
    <button class="chip" id="f-or">Orphans</button>
    <button class="chip" id="f-ix">Hide indexes</button>
    <button class="chip" id="theme">Theme: auto</button>
    <span class="stats" id="stats"></span>
  </header>
  <main>
    <canvas id="cv"></canvas>
    <div class="legend">
      <span><i class="dot" style="background:#2563eb"></i>Concept</span>
      <span><i class="dot" style="background:#7c3aed"></i>Decision</span>
      <span><i class="dot" style="background:#15803d"></i>Human-reviewed</span>
      <span><i class="dot" style="background:#b45309"></i>Deprecated/stale</span>
      <span><i class="dot" style="background:#b91c1c"></i>SUPERSEDES / CONTRADICTS</span>
    </div>
  </main>
  <aside id="info">
    <h2>Select a node</h2>
    <p class="meta">Drag to pan, scroll to zoom, click any node to inspect links and trust tier.</p>
  </aside>
</div>
<script id="graph-data" type="application/json">{json_safe}</script>
<script>
(() => {{
  const DATA = JSON.parse(document.getElementById('graph-data').textContent);
  const orphanSet = new Set(DATA.orphans || []);
  const cv = document.getElementById('cv');
  const ctx = cv.getContext('2d');
  const qEl = document.getElementById('q');
  const infoEl = document.getElementById('info');
  const statsEl = document.getElementById('stats');
  let epOnly = false, orOnly = false, hideIx = false;
  let themeModes = ['auto', 'light', 'dark'], themeIdx = 0;
  let sel = null, hover = null, tx = 0, ty = 0, zoom = 1;
  let dragging = false, lx = 0, ly = 0, sx = 0, sy = 0;

  const nodes = DATA.nodes.map((n, i) => {{
    const a = (i / Math.max(1, DATA.nodes.length)) * Math.PI * 2;
    const r = 140 + (i % 7) * 28;
    return Object.assign({{}}, n, {{ x: Math.cos(a) * r, y: Math.sin(a) * r, vx: 0, vy: 0 }});
  }});
  const byId = new Map(nodes.map(n => [n.id, n]));
  const edges = DATA.edges.filter(e => byId.has(e.s) && byId.has(e.t));
  statsEl.textContent = `${{nodes.length}} nodes · ${{edges.length}} edges · ${{orphanSet.size}} orphans`;

  const edgeColor = k => ({{
    SUPERSEDES: '#b91c1c', CONTRADICTS: '#dc2626', CORROBORATES: '#15803d',
    EXTENDS: '#2563eb', COMPLEMENTS: '#0891b2'
  }}[k] || getComputedStyle(document.documentElement).getPropertyValue('--edge').trim());

  const nodeColor = n => {{
    if (n.status === 'deprecated' || n.status === 'superseded' || n.stale) return '#b45309';
    if (n.trust === 'human-reviewed') return '#15803d';
    if ((n.type || '').toLowerCase().includes('decision') || n.id.includes('decision')) return '#7c3aed';
    if (n.index) return '#64748b';
    return '#2563eb';
  }};

  const visible = n => {{
    if (hideIx && n.index) return false;
    if (orOnly && !orphanSet.has(n.id)) return false;
    const q = qEl.value.trim().toLowerCase();
    if (!q) return true;
    return n.id.toLowerCase().includes(q) || n.title.toLowerCase().includes(q) ||
      (n.tags || []).some(t => t.toLowerCase().includes(q));
  }};

  function resize() {{
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const r = cv.parentElement.getBoundingClientRect();
    cv.width = Math.max(1, Math.floor(r.width * dpr));
    cv.height = Math.max(1, Math.floor(r.height * dpr));
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  }}
  window.addEventListener('resize', resize);
  resize();

  let ticks = 0;
  function step() {{
    if (ticks < 220) {{
      ticks++;
      for (let i = 0; i < nodes.length; i++) {{
        const a = nodes[i];
        a.vx -= a.x * 0.002;
        a.vy -= a.y * 0.002;
        for (let j = i + 1; j < nodes.length; j++) {{
          const b = nodes[j];
          const dx = b.x - a.x, dy = b.y - a.y;
          const d2 = dx * dx + dy * dy + 40;
          const f = 1400 / d2;
          const d = Math.sqrt(d2);
          const fx = (dx / d) * f, fy = (dy / d) * f;
          a.vx -= fx; a.vy -= fy; b.vx += fx; b.vy += fy;
        }}
      }}
      for (const e of edges) {{
        const a = byId.get(e.s), b = byId.get(e.t);
        const dx = b.x - a.x, dy = b.y - a.y;
        const d = Math.sqrt(dx * dx + dy * dy) || 1;
        const target = e.k === 'LINKS_TO' ? 110 : 85;
        const f = (d - target) * 0.015;
        a.vx += (dx / d) * f; a.vy += (dy / d) * f;
        b.vx -= (dx / d) * f; b.vy -= (dy / d) * f;
      }}
      for (const n of nodes) {{
        n.vx *= 0.85; n.vy *= 0.85;
        n.x += n.vx; n.y += n.vy;
      }}
    }}
  }}

  function draw() {{
    step();
    const r = cv.parentElement.getBoundingClientRect();
    const cx = r.width / 2 + tx, cy = r.height / 2 + ty;
    ctx.clearRect(0, 0, r.width, r.height);
    const active = new Set(nodes.filter(visible).map(n => n.id));
    const nbrs = new Set();
    if (sel) {{
      nbrs.add(sel.id);
      edges.forEach(e => {{ if (e.s === sel.id) nbrs.add(e.t); if (e.t === sel.id) nbrs.add(e.s); }});
    }}
    ctx.save();
    ctx.translate(cx, cy);
    ctx.scale(zoom, zoom);
    for (const e of edges) {{
      if (epOnly && e.k === 'LINKS_TO') continue;
      if (!active.has(e.s) || !active.has(e.t)) continue;
      const a = byId.get(e.s), b = byId.get(e.t);
      const hi = sel && (e.s === sel.id || e.t === sel.id);
      ctx.globalAlpha = sel ? (hi ? 0.95 : 0.1) : (e.k === 'LINKS_TO' ? 0.35 : 0.85);
      ctx.strokeStyle = edgeColor(e.k);
      ctx.lineWidth = e.k === 'LINKS_TO' ? (hi ? 1.8 : 0.9) : (hi ? 2.6 : 1.7);
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
      ctx.stroke();
    }}
    const ink = getComputedStyle(document.documentElement).getPropertyValue('--ink').trim();
    for (const n of nodes) {{
      if (!active.has(n.id)) continue;
      const rad = Math.max(4.5, Math.min(14, 4.5 + Math.sqrt(n.rank || 0.2) * 3.5));
      const dim = sel && !nbrs.has(n.id);
      ctx.globalAlpha = dim ? 0.18 : 1;
      ctx.fillStyle = nodeColor(n);
      ctx.beginPath();
      ctx.arc(n.x, n.y, rad, 0, Math.PI * 2);
      ctx.fill();
      if (sel === n || hover === n) {{
        ctx.strokeStyle = ink;
        ctx.lineWidth = 2;
        ctx.stroke();
      }}
      if (zoom > 0.7 || sel === n || hover === n || n.rank >= 1.5) {{
        ctx.font = '11px -apple-system, BlinkMacSystemFont, sans-serif';
        ctx.fillStyle = ink;
        ctx.fillText(n.title || n.id, n.x + rad + 4, n.y + 4);
      }}
    }}
    ctx.restore();
    requestAnimationFrame(draw);
  }}
  requestAnimationFrame(draw);

  const pick = (ev) => {{
    const rect = cv.getBoundingClientRect();
    const mx = (ev.clientX - rect.left - rect.width / 2 - tx) / zoom;
    const my = (ev.clientY - rect.top - rect.height / 2 - ty) / zoom;
    let best = null, bestD = 18 / zoom;
    for (const n of nodes) {{
      if (!visible(n)) continue;
      const d = Math.hypot(n.x - mx, n.y - my);
      if (d < bestD) {{ best = n; bestD = d; }}
    }}
    return best;
  }};

  const esc = s => String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;');
  function show(n) {{
    sel = n;
    if (!n) {{ infoEl.innerHTML = '<h2>Select a node</h2><p class="meta">Drag to pan, scroll to zoom, click any node to inspect.</p>'; return; }}
    const out = edges.filter(e => e.s === n.id);
    const inc = edges.filter(e => e.t === n.id);
    const badges = [
      `<span class="badge">${{esc(n.type)}}</span>`,
      `<span class="badge ${{n.trust === 'human-reviewed' ? 'human' : ''}}">${{esc(n.trust)}}</span>`,
      n.status ? `<span class="badge ${{n.status === 'deprecated' ? 'warn' : ''}}">${{esc(n.status)}}</span>` : '',
      n.stale ? `<span class="badge bad">stale</span>` : '',
      orphanSet.has(n.id) ? `<span class="badge warn">orphan</span>` : ''
    ].join('');
    const listHtml = (arr, key) => arr.length
      ? `<ul>${{arr.map(e => `<li><a data-id="${{esc(e[key])}}">${{e.k !== 'LINKS_TO' ? `[${{esc(e.k)}}] ` : ''}}${{esc(e[key])}}</a></li>`).join('')}}</ul>`
      : '<p class="meta">None</p>';
    infoEl.innerHTML = `<h2>${{esc(n.title)}}</h2><div class="meta">${{esc(n.id)}} · PR ${{n.rank}} · in ${{n.in}} / out ${{n.out}}</div><div>${{badges}}</div>`
      + `<div class="sec">Outbound (${{out.length}})</div>${{listHtml(out, 't')}}`
      + `<div class="sec">Inbound (${{inc.length}})</div>${{listHtml(inc, 's')}}`;
    infoEl.querySelectorAll('a[data-id]').forEach(a => a.onclick = () => {{ const target = byId.get(a.dataset.id); if (target) {{ show(target); tx = -target.x * zoom; ty = -target.y * zoom; }} }});
  }}

  cv.addEventListener('mousedown', e => {{ dragging = true; lx = sx = e.clientX; ly = sy = e.clientY; }});
  window.addEventListener('mouseup', () => dragging = false);
  window.addEventListener('mousemove', e => {{
    if (dragging) {{ tx += e.clientX - lx; ty += e.clientY - ly; lx = e.clientX; ly = e.clientY; }}
    else {{ hover = pick(e); cv.style.cursor = hover ? 'pointer' : 'grab'; }}
  }});
  cv.addEventListener('click', e => {{ if (Math.hypot(e.clientX - sx, e.clientY - sy) < 4) show(pick(e)); }});
  cv.addEventListener('wheel', e => {{ e.preventDefault(); zoom = Math.max(0.25, Math.min(3.5, zoom * (e.deltaY < 0 ? 1.12 : 0.89))); }}, {{ passive: false }});

  const bind = (id, fn) => {{ const el = document.getElementById(id); el.onclick = () => {{ fn(el); }}; }};
  bind('f-ep', el => {{ epOnly = !epOnly; el.classList.toggle('active', epOnly); }});
  bind('f-or', el => {{ orOnly = !orOnly; el.classList.toggle('active', orOnly); }});
  bind('f-ix', el => {{ hideIx = !hideIx; el.classList.toggle('active', hideIx); }});
  bind('theme', el => {{
    themeIdx = (themeIdx + 1) % themeModes.length;
    const m = themeModes[themeIdx];
    el.textContent = 'Theme: ' + m;
    if (m === 'auto') document.documentElement.removeAttribute('data-theme');
    else document.documentElement.setAttribute('data-theme', m);
  }});
}})();
</script>
</body>
</html>
"##
    )
}
