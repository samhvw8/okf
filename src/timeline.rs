//! Timelines are newest first (okf guide, "Timelines are newest first"). Checks and repairs
//! for the timelines a reader scans from the top: dated index entries, dated lists in a
//! concept, tables with a date column, and the timed entries inside one log.md date section.
//! A date compares as YYYY-MM-DD; two items on the same date compare by their HH:MM time
//! when both carry one. Items that cannot be compared keep their place.

use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Index,
    Concept,
    Log,
}

/// Extract `(date_heading, entry_text)` rows from `log.md`, keeping wrapped continuation lines attached.
pub fn log_entries(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut date = String::new();
    for l in text.lines() {
        if let Some(d) = l.strip_prefix("## ") {
            date = d.trim().to_string();
        } else if l.starts_with("* ") || l.starts_with("- ") {
            out.push((date.clone(), l[2..].to_string()));
        } else if !l.trim().is_empty()
            && !l.starts_with('#')
            && !l.starts_with("<!--")
            && let Some(last) = out.last_mut()
        {
            last.1.push(' ');
            last.1.push_str(l.trim());
        }
    }
    out
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Key {
    date: String,
    time: Option<String>,
}

impl Key {
    fn show(&self) -> String {
        match (&self.date[..], &self.time) {
            ("", Some(t)) => t.clone(),
            (d, Some(t)) => format!("{d}T{t}"),
            (d, None) => d.to_string(),
        }
    }
}

const DT: &str = r"(\d{4}-\d{2}-\d{2})(?:[T ](\d{2}:\d{2}))?";
static INDEX_ENTRY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^[*-] \[[^\]]*\]\([^)]*\)\s*(?:[-—–:]\s*)?(?:\*\*|\x60)?{DT}")).unwrap()
});
static LEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^[*-] (?:\*\*|\x60)?{DT}")).unwrap());
static CELL: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^(?:\*\*|\x60)?{DT}")).unwrap());
static LOG_TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[*-] (\d{2}:\d{2}) ").unwrap());
static DATE_HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bdate\b|^when$|^day$").unwrap());
static ORDERED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+[.)] ").unwrap());
static TABLE_SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\|[\s:|-]+\|?\s*$").unwrap());

/// One item of a timeline: lines [start, end) of the text, and its key when dated.
#[derive(Clone, Debug)]
struct Unit {
    start: usize,
    end: usize,
    key: Option<Key>,
}

#[derive(Debug)]
struct Block {
    label: String,
    units: Vec<Unit>,
    /// Undated units travel with the dated unit above them (concept lists), or keep their slot.
    attach: bool,
}

fn key_of(caps: regex::Captures) -> Key {
    Key { date: caps[1].to_string(), time: caps.get(2).map(|m| m.as_str().to_string()) }
}

fn list_key(line: &str, kind: Kind) -> Option<Key> {
    match kind {
        Kind::Log => LOG_TIME.captures(line).map(|c| Key { date: String::new(), time: Some(c[1].to_string()) }),
        _ => INDEX_ENTRY.captures(line).or_else(|| LEADING.captures(line)).map(key_of),
    }
}

fn is_item(line: &str) -> bool {
    line.starts_with("* ") || line.starts_with("- ")
}

/// A line that ends a list: blank, a heading, a table, a quote, a comment, a fence, a rule or a
/// numbered step.
fn breaks_list(line: &str) -> bool {
    let t = line.trim_end_matches('\r');
    t.trim().is_empty()
        || t.starts_with('#')
        || t.trim_start().starts_with('|')
        || t.starts_with('>')
        || t.starts_with("<!--")
        || t.trim_start().starts_with("\x60\x60\x60")
        || t.trim_start().starts_with("~~~")
        || t.starts_with("---")
        || ORDERED.is_match(t)
}

fn cells(row: &str) -> Vec<String> {
    let t = row.trim().trim_end_matches('\r');
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    t.split('|').map(|c| c.trim().to_string()).collect()
}

fn blocks(lines: &[&str], kind: Kind) -> Vec<Block> {
    let mut out = Vec::new();
    let mut i = 0;
    // Frontmatter is not a timeline.
    if lines.first().map(|l| l.trim_end_matches('\r')) == Some("---") {
        if let Some(e) = lines.iter().skip(1).position(|l| matches!(l.trim_end_matches('\r'), "---" | "...")) {
            i = e + 2;
        }
    }
    let mut fence: Option<&str> = None;
    let mut section = String::new();
    while i < lines.len() {
        let l = lines[i].trim_end_matches('\r');
        let ts = l.trim_start();
        if let Some(f) = fence {
            if ts.starts_with(f) {
                fence = None;
            }
            i += 1;
            continue;
        }
        if ts.starts_with("\x60\x60\x60") || ts.starts_with("~~~") {
            fence = Some(if ts.starts_with('~') { "~~~" } else { "\x60\x60\x60" });
            i += 1;
            continue;
        }
        if let Some(h) = l.strip_prefix("## ") {
            section = h.trim().to_string();
        }
        if kind != Kind::Log && ts.starts_with('|') {
            let s = i;
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                i += 1;
            }
            if i - s >= 4 && TABLE_SEP.is_match(lines[s + 1]) {
                let hdr = cells(lines[s]);
                if let Some(col) = hdr.iter().position(|h| DATE_HEADER.is_match(h)) {
                    let units: Vec<Unit> = (s + 2..i)
                        .map(|n| Unit {
                            start: n,
                            end: n + 1,
                            key: cells(lines[n]).get(col).and_then(|c| CELL.captures(c)).map(key_of),
                        })
                        .collect();
                    out.push(Block { label: format!("table row (\x60{}\x60 column)", hdr[col]), units, attach: false });
                }
            }
            continue;
        }
        if is_item(l) {
            let mut units = Vec::new();
            while i < lines.len() {
                let l = lines[i].trim_end_matches('\r');
                if is_item(l) {
                    units.push(Unit { start: i, end: i + 1, key: list_key(l, kind) });
                } else if breaks_list(l) {
                    break;
                } else if let Some(u) = units.last_mut() {
                    u.end = i + 1; // continuation line or nested item
                }
                i += 1;
            }
            let label = match kind {
                Kind::Log => format!("log entry under \x60{section}\x60"),
                Kind::Index => "index entry".to_string(),
                Kind::Concept => "list item".to_string(),
            };
            out.push(Block { label, units, attach: kind == Kind::Concept });
            continue;
        }
        i += 1;
    }
    out
}

/// The first pair that breaks newest-first order: (older unit, newer unit after it).
fn violation(units: &[Unit]) -> Option<(&Unit, &Unit)> {
    let dated: Vec<&Unit> = units.iter().filter(|u| u.key.is_some()).collect();
    let mut last_time: Vec<(&str, &Unit)> = Vec::new();
    for (n, u) in dated.iter().enumerate() {
        let k = u.key.as_ref().unwrap();
        if n > 0 {
            let p = dated[n - 1];
            if k.date > p.key.as_ref().unwrap().date {
                return Some((p, u));
            }
        }
        if let Some(t) = &k.time {
            if let Some((_, p)) = last_time.iter().find(|(d, _)| *d == k.date) {
                if t > p.key.as_ref().unwrap().time.as_ref().unwrap() {
                    return Some((p, u));
                }
            }
            last_time.retain(|(d, _)| *d != k.date);
            last_time.push((k.date.as_str(), u));
        }
    }
    None
}

/// One warning per timeline that is not newest first.
pub fn check(text: &str, kind: Kind) -> Vec<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    for b in blocks(&lines, kind) {
        if let Some((a, z)) = violation(&b.units) {
            out.push(format!(
                "timeline — {} \x60{}\x60 (line {}) comes after older \x60{}\x60; timelines are newest first (repair: --fix-timelines)",
                b.label,
                z.key.as_ref().unwrap().show(),
                z.start + 1,
                a.key.as_ref().unwrap().show()
            ));
        }
    }
    out
}

/// Newest first, stable: by date, then by time among same-date items that both have one.
fn sort_newest_first<T: Clone>(items: &mut Vec<(Key, T)>) {
    items.sort_by(|a, b| b.0.date.cmp(&a.0.date));
    let mut s = 0;
    while s < items.len() {
        let mut e = s + 1;
        while e < items.len() && items[e].0.date == items[s].0.date {
            e += 1;
        }
        let slots: Vec<usize> = (s..e).filter(|&n| items[n].0.time.is_some()).collect();
        let mut timed: Vec<(Key, T)> = slots.iter().map(|&n| items[n].clone()).collect();
        timed.sort_by(|a, b| b.0.time.cmp(&a.0.time));
        for (slot, it) in slots.into_iter().zip(timed) {
            items[slot] = it;
        }
        s = e;
    }
}

/// Sort every timeline newest first. None when nothing changes. Every line is kept.
pub fn fix(text: &str, kind: Kind) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut new: Vec<&str> = lines.clone();
    for b in blocks(&lines, kind) {
        if violation(&b.units).is_none() {
            continue;
        }
        let span = |u: &Unit| (u.start, u.end);
        let order: Vec<(usize, usize)> = if b.attach {
            // Leading undated units stay on top; each dated unit carries the undated ones below it.
            let mut head = Vec::new();
            let mut groups: Vec<(Key, Vec<(usize, usize)>)> = Vec::new();
            for u in &b.units {
                match (&u.key, groups.last_mut()) {
                    (Some(k), _) => groups.push((k.clone(), vec![span(u)])),
                    (None, Some(g)) => g.1.push(span(u)),
                    (None, None) => head.push(span(u)),
                }
            }
            sort_newest_first(&mut groups);
            head.into_iter().chain(groups.into_iter().flat_map(|g| g.1)).collect()
        } else {
            let mut dated: Vec<(Key, (usize, usize))> =
                b.units.iter().filter_map(|u| u.key.clone().map(|k| (k, span(u)))).collect();
            sort_newest_first(&mut dated);
            let mut it = dated.into_iter().map(|d| d.1);
            b.units.iter().map(|u| if u.key.is_some() { it.next().unwrap() } else { span(u) }).collect()
        };
        let start = b.units.first().unwrap().start;
        let mut at = start;
        for (s, e) in order {
            for n in s..e {
                new[at] = lines[n];
                at += 1;
            }
        }
    }
    let mut before = lines.clone();
    let mut after = new.clone();
    before.sort_unstable();
    after.sort_unstable();
    assert_eq!(before, after, "timeline fix must keep every line");
    let out = new.join("\n");
    if out == text { None } else { Some(out) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_entries_oldest_first_are_flagged_and_fixed() {
        let t = "# Decisions\n\n* [A](a.md) - 2026-11-13: a\n* [B](b.md) - 2026-11-14: b\n* [U](u.md) - undated\n";
        let w = check(t, Kind::Index);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("\x602026-11-14\x60 (line 4) comes after older \x602026-11-13\x60"), "{}", w[0]);
        let f = fix(t, Kind::Index).unwrap();
        assert_eq!(f, "# Decisions\n\n* [B](b.md) - 2026-11-14: b\n* [A](a.md) - 2026-11-13: a\n* [U](u.md) - undated\n");
        assert!(check(&f, Kind::Index).is_empty());
        assert_eq!(fix(&f, Kind::Index), None);
    }

    #[test]
    fn same_date_items_order_by_time() {
        let t = "* [A](a.md) - 2026-11-29T09:10: a\n* [B](b.md) - 2026-11-29T14:30: b\n* [C](c.md) - 2026-11-28: c\n";
        assert_eq!(check(t, Kind::Index).len(), 1);
        assert_eq!(fix(t, Kind::Index).unwrap(), "* [B](b.md) - 2026-11-29T14:30: b\n* [A](a.md) - 2026-11-29T09:10: a\n* [C](c.md) - 2026-11-28: c\n");
        // Same date, no time: nothing to compare, no warning.
        assert!(check("* [A](a.md) - 2026-11-29: a\n* [B](b.md) - 2026-11-29: b\n", Kind::Index).is_empty());
    }

    #[test]
    fn concept_list_keeps_undated_bullets_with_their_dated_bullet() {
        let t = "# History\n\n- 2026-08-27: first audit.\n- symptoms drove it.\n  more text\n- 2026-09-24: second audit.\n- deferred items.\n";
        let f = fix(t, Kind::Concept).unwrap();
        assert_eq!(f, "# History\n\n- 2026-09-24: second audit.\n- deferred items.\n- 2026-08-27: first audit.\n- symptoms drove it.\n  more text\n");
    }

    #[test]
    fn table_with_date_column_sorts_descending() {
        let t = "| Date | Change |\n|---|---|\n| 2026-09-23 | a |\n| 2026-09-24 | b |\n| 2025-05-11 | c |\n";
        let w = check(t, Kind::Concept);
        assert!(w[0].starts_with("timeline — table row (\x60Date\x60 column)"), "{}", w[0]);
        assert_eq!(fix(t, Kind::Concept).unwrap(), "| Date | Change |\n|---|---|\n| 2026-09-24 | b |\n| 2026-09-23 | a |\n| 2025-05-11 | c |\n");
    }

    #[test]
    fn log_timed_entries_inside_a_date_are_checked() {
        let t = "# Update Log\n\n## 2026-11-29\n* 09:10 **Fix**: a\n* **Update**: untimed\n* 14:30 **Update**: b\n\n## 2026-11-28\n* 23:00 **Fix**: c\n";
        let w = check(t, Kind::Log);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("log entry under \x602026-11-29\x60 \x6014:30\x60"), "{}", w[0]);
        assert_eq!(fix(t, Kind::Log).unwrap(), "# Update Log\n\n## 2026-11-29\n* 14:30 **Update**: b\n* **Update**: untimed\n* 09:10 **Fix**: a\n\n## 2026-11-28\n* 23:00 **Fix**: c\n");
        // Untimed entries alone are legacy: never flagged.
        assert!(check("## 2026-11-29\n* **Fix**: a\n* **Update**: b\n", Kind::Log).is_empty());
    }

    #[test]
    fn procedures_fences_and_frontmatter_are_not_timelines() {
        let t = "---\ntype: X\nlist:\n- 2026-01-01\n- 2026-02-01\n---\n1. 2026-01-01 step\n2. 2026-02-01 step\n\n\x60\x60\x60\n- 2026-01-01\n- 2026-02-01\n\x60\x60\x60\n";
        assert!(check(t, Kind::Concept).is_empty());
        assert_eq!(fix(t, Kind::Concept), None);
    }
}
