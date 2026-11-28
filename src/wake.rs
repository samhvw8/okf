//! The bundle map in a fixed line budget.
//!
//! Every concept gets one line, "path — description", when the budget allows.
//! Otherwise a folder keeps the concepts the log touched most recently and folds
//! the rest into a count, so the map stays the same size as the bundle grows.

use crate::bundle::Bundle;
use std::collections::{BTreeMap, HashMap};

fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { s.chars().take(n).collect::<String>() + "…" }
}

fn fmt_num(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Last log date per concept path, read from log.md links.
fn last_touched(b: &Bundle) -> (HashMap<String, String>, Vec<(String, usize)>) {
    let mut m = HashMap::new();
    let mut dates = Vec::new();
    let Ok(text) = std::fs::read_to_string(b.root.join("log.md")) else { return (m, dates) };
    let mut date = String::new();
    for l in text.lines() {
        if let Some(d) = l.strip_prefix("## ") {
            date = d.trim().to_string();
            dates.push((date.clone(), 0));
            continue;
        }
        if l.starts_with("* ") || l.starts_with("- ") {
            if let Some(last) = dates.last_mut() {
                last.1 += 1;
            }
        }
        for p in crate::bundle::link_targets("log.md", l) {
            let e = m.entry(p).or_insert_with(|| date.clone());
            if date > *e {
                *e = date.clone();
            }
        }
    }
    (m, dates)
}

/// The map within both budgets: lines and characters. Long descriptions are cut,
/// and when the text is still too long, fewer concepts are shown per folder.
pub fn render(b: &Bundle, lines: usize, chars: usize) -> String {
    let mut budget = lines;
    loop {
        let out = render_lines(b, budget);
        if out.len() <= chars || budget <= 10 {
            return out;
        }
        budget = budget * 4 / 5;
    }
}

fn render_lines(b: &Bundle, budget: usize) -> String {
    let (touched, dates) = last_touched(b);
    // Folder -> concepts (not index, not log).
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, d) in b.docs.iter().enumerate() {
        if d.is_index || d.is_log {
            continue;
        }
        let dir = match d.rel.rfind('/') {
            Some(p) => d.rel[..p].to_string(),
            None => String::new(),
        };
        groups.entry(dir).or_default().push(i);
    }
    let total: usize = groups.values().map(|v| v.len()).sum();
    let header = 3 + groups.len() + b.ignored.len();
    let avail = budget.saturating_sub(header + 2).max(groups.len());
    // Share the budget across folders, at least one line each, the rest by size.
    let mut share: BTreeMap<&String, usize> = BTreeMap::new();
    if total <= avail {
        for (k, v) in &groups {
            share.insert(k, v.len());
        }
    } else {
        let mut left = avail;
        for k in groups.keys() {
            share.insert(k, 1);
            left = left.saturating_sub(1);
        }
        let rest: usize = groups.values().map(|v| v.len().saturating_sub(1)).sum::<usize>().max(1);
        for (k, v) in &groups {
            let extra = (v.len().saturating_sub(1) * left) / rest;
            *share.get_mut(k).unwrap() += extra;
        }
    }
    let mut out = String::new();
    out.push_str(&format!("OKF bundle {} — {} concepts. Search: okf find <words>. Read: okf show <path#section>.\n", b.root.display(), total));
    for (dir, idxs) in &groups {
        let n = share[dir].min(idxs.len());
        let mut sorted = idxs.clone();
        if n < idxs.len() {
            sorted.sort_by(|a, c| {
                let ta = touched.get(&b.docs[*a].rel).cloned().unwrap_or_default();
                let tc = touched.get(&b.docs[*c].rel).cloned().unwrap_or_default();
                tc.cmp(&ta)
            });
        }
        let name = if dir.is_empty() { "(root)".to_string() } else { format!("{dir}/") };
        let folded = idxs.len() - n;
        if folded > 0 {
            out.push_str(&format!("{name}  {} concepts, {} shown (most recently updated)\n", idxs.len(), n));
        } else {
            out.push_str(&format!("{name}\n"));
        }
        let mut shown: Vec<usize> = sorted.into_iter().take(n).collect();
        shown.sort_by(|a, c| b.docs[*a].rel.cmp(&b.docs[*c].rel));
        for i in shown {
            let d = &b.docs[i];
            let desc = if d.meta.description.is_empty() { d.meta.title.clone() } else { d.meta.description.clone() };
            let file = d.rel.rsplit('/').next().unwrap_or(&d.rel);
            out.push_str(&format!("  {} — {}\n", file, trunc(&desc, 90)));
        }
        if folded > 0 {
            out.push_str(&format!("  … {folded} more: okf find <words>, or ls {dir}\n"));
        }
    }
    for ig in &b.ignored {
        let noun = if ig.count == 1 { "concept" } else { "concepts" };
        out.push_str(&format!("{}  {} {noun}, not searched by default (okf find --all ...)\n", ig.pattern, fmt_num(ig.count)));
    }
    if !dates.is_empty() {
        let recent: Vec<String> = dates.iter().take(4).map(|(d, n)| format!("{d} ({n})")).collect();
        out.push_str(&format!("Log, newest dates (entries): {}. Read: okf log tail\n", recent.join(", ")));
    }
    out
}
