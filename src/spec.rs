//! `okf spec`: the OKF v0.3 spec and its Apache-2.0 license, embedded byte for byte from
//! skills/okf/reference/. Routed through `out` so full `okf spec` paginates via `--part`.

use anyhow::{Result, bail};

const SPEC: &str = include_str!("../skills/okf/reference/SPEC.md");
const LICENSE: &str = include_str!("../skills/okf/reference/APACHE-2.0.txt");

pub fn run(section: Option<&str>, license: bool, out: &mut Vec<u8>) -> Result<()> {
    let text = if license {
        LICENSE
    } else if let Some(want) = section {
        match section_of(SPEC, want) {
            Some(part) => part,
            None => bail!("okf spec: no section \"{want}\". Give a number such as 4.1, or a heading such as Frontmatter"),
        }
    } else {
        SPEC
    };
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

/// The part of a Markdown document under one heading: the heading through the line before the
/// next heading of the same or a higher level. The heading matches by its number (4.1), by its
/// text (Frontmatter), or by a prefix of its text (Appendix A). Headings inside code fences do not count.
pub fn section_of<'a>(doc: &'a str, want: &str) -> Option<&'a str> {
    let heads = headings(doc);
    let i = heads.iter().position(|h| heading_matches(&h.text, want))?;
    let (start, level) = (heads[i].start, heads[i].level);
    let end = heads[i + 1..]
        .iter()
        .find(|h| h.level <= level)
        .map_or(doc.len(), |h| h.start);
    Some(&doc[start..end])
}

/// The text of every level-2 heading of a document, in order.
pub fn topics_of(doc: &str) -> Vec<String> {
    headings(doc).into_iter().filter(|h| h.level == 2).map(|h| h.text).collect()
}

struct Heading {
    start: usize,
    level: usize,
    text: String,
}

fn fence_run(line: &str) -> Option<(u8, usize)> {
    let b = line.as_bytes();
    let ch = *b.first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let len = b.iter().take_while(|&&x| x == ch).count();
    (len >= 3).then_some((ch, len))
}

fn headings(doc: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut pos = 0;
    for line in doc.split_inclusive('\n') {
        let t = line.trim_end_matches(['\n', '\r']);
        let trimmed = t.trim_start();
        if let Some((fch, flen)) = fence {
            if let Some((ch, len)) = fence_run(trimmed) {
                if ch == fch && len >= flen && trimmed[len..].trim().is_empty() {
                    fence = None;
                }
            }
        } else if let Some((ch, len)) = fence_run(trimmed) {
            fence = Some((ch, len));
        } else {
            let level = t.bytes().take_while(|b| *b == b'#').count();
            if (1..=6).contains(&level) && t[level..].starts_with(' ') {
                out.push(Heading { start: pos, level, text: t[level..].trim().to_string() });
            }
        }
        pos += line.len();
    }
    out
}

fn heading_matches(text: &str, want: &str) -> bool {
    let want = want.trim().trim_start_matches('§').trim().to_lowercase();
    if want.is_empty() {
        return false;
    }
    let t = text.to_lowercase();
    if t == want {
        return true;
    }
    let n = t.bytes().take_while(|b| b.is_ascii_digit() || *b == b'.').count();
    let id = t[..n].trim_end_matches('.');
    let rest = t[n..].trim();
    if !id.is_empty() && id == want.trim_end_matches('.') {
        return true;
    }
    if !rest.is_empty() && rest == want {
        return true;
    }
    let numeric = want.starts_with(|c: char| c.is_ascii_digit());
    !numeric && t.starts_with(&want) && t[want.len()..].starts_with(|c: char| !c.is_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_by_number_runs_to_the_next_peer() {
        let part = section_of(SPEC, "4.1").expect("4.1 exists");
        assert!(part.starts_with("### 4.1 Frontmatter"));
        assert!(!part.contains("### 4.2"));
    }

    #[test]
    fn section_by_heading_text_and_prefix() {
        assert!(section_of(SPEC, "frontmatter").is_some());
        assert!(section_of(SPEC, "Appendix A").expect("appendix").starts_with("## Appendix A"));
        assert!(section_of(SPEC, "no such part").is_none());
    }

    #[test]
    fn fenced_lines_are_not_headings() {
        let doc = "# T\n\n```\n# Schema\n```\n\n## Real\nbody\n";
        assert!(section_of(doc, "Schema").is_none());
        assert_eq!(section_of(doc, "Real"), Some("## Real\nbody\n"));
    }
}
