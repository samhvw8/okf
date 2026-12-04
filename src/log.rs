//! log.md without reading it whole.

use anyhow::{Result, bail};
use clap::Subcommand;
use std::path::Path;

#[derive(Subcommand)]
pub enum LogCmd {
    /// The newest entries, with their dates.
    Tail {
        #[arg(short = 'n', long, default_value_t = 8)]
        n: usize,
        /// Cut each entry to this many characters (0 = whole).
        #[arg(long, default_value_t = 300)]
        width: usize,
    },
    /// Entries that match a regex (case-insensitive), newest first.
    Grep {
        pattern: String,
        #[arg(short = 'n', long, default_value_t = 20)]
        n: usize,
        #[arg(long, default_value_t = 300)]
        width: usize,
    },
    /// Add an entry, stamped with the local time (HH:MM), at the top of today's date section, creating the section if needed.
    /// Accepts `okf log add "<text>"` or `okf log add <bundle> "<text>"`.
    Add {
        /// Entry type, e.g. Update, Creation, Decision, Fix.
        #[arg(long = "type", default_value = "Update")]
        kind: String,
        /// Optional bundle path followed by entry text, or just the entry text.
        #[arg(required = true, num_args = 1..=2)]
        args: Vec<String>,
    },
}

/// Record "no bundle update needed" for the current repo changes in the hook state dir
/// (never in log.md) so `okf hook stop` is satisfied for these changes.
pub fn record_none(bundle_root: &Path, reason: &str) -> Result<()> {
    let reason = reason.trim();
    if reason.is_empty() {
        bail!("--none requires a non-empty reason");
    }
    if reason.contains('\n') {
        bail!("--none reason must be one line");
    }
    let repo_root = crate::gate::default_repo_root(bundle_root);
    let canon = std::fs::canonicalize(&repo_root).unwrap_or(repo_root);
    let repo_str = canon.to_string_lossy().into_owned();
    let path = crate::hook::record_no_update(&repo_str, reason)?;
    println!("Recorded no-update for {} ({path}): {reason}", canon.display());
    Ok(())
}

pub(crate) fn entries(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut date = String::new();
    for l in text.lines() {
        if let Some(d) = l.strip_prefix("## ") {
            date = d.trim().to_string();
        } else if l.starts_with("* ") || l.starts_with("- ") {
            out.push((date.clone(), l[2..].to_string()));
        } else if !l.trim().is_empty() && !l.starts_with('#') && !l.starts_with("<!--") {
            if let Some(last) = out.last_mut() {
                last.1.push(' ');
                last.1.push_str(l.trim());
            }
        }
    }
    out
}

fn cut(s: &str, w: usize) -> String {
    if w == 0 || s.chars().count() <= w { s.to_string() } else { s.chars().take(w).collect::<String>() + "…" }
}

pub fn run(root: &Path, cmd: LogCmd) -> Result<()> {
    let p = root.join("log.md");
    match cmd {
        LogCmd::Tail { n, width } => {
            let t = std::fs::read_to_string(&p)?;
            for (d, e) in entries(&t).into_iter().take(n) {
                println!("{d}  {}", cut(&e, width));
            }
        }
        LogCmd::Grep { pattern, n, width } => {
            let re = regex::RegexBuilder::new(&pattern).case_insensitive(true).build()?;
            let t = std::fs::read_to_string(&p)?;
            let hits: Vec<_> = entries(&t).into_iter().filter(|(_, e)| re.is_match(e)).collect();
            for (d, e) in hits.iter().take(n) {
                println!("{d}  {}", cut(e, width));
            }
            if hits.is_empty() {
                println!("No log entry matches {pattern:?}.");
            } else if hits.len() > n {
                println!("… {} more; raise -n", hits.len() - n);
            }
        }
        LogCmd::Add { kind, args } => {
            let text = match args.as_slice() {
                [msg] => msg.as_str(),
                [_, msg] => msg.as_str(),
                _ => bail!("okf log add takes [bundle] <text>"),
            };
            if text.contains('\n') {
                bail!("a log entry is one line");
            }
            let now = chrono::Local::now();
            let today = now.format("%Y-%m-%d").to_string();
            let t = if p.exists() { std::fs::read_to_string(&p)? } else { "# Update Log\n".to_string() };
            let entry = format!("* {} **{kind}**: {text}", now.format("%H:%M"));
            let lines: Vec<&str> = t.lines().collect();
            let first_date = lines.iter().position(|l| l.starts_with("## "));
            let mut out: Vec<String> = Vec::new();
            match first_date {
                Some(i) if lines[i][3..].trim() == today => {
                    out.extend(lines[..=i].iter().map(|s| s.to_string()));
                    out.push(entry);
                    out.extend(lines[i + 1..].iter().map(|s| s.to_string()));
                }
                Some(i) => {
                    out.extend(lines[..i].iter().map(|s| s.to_string()));
                    out.push(format!("## {today}"));
                    out.push(entry);
                    out.push(String::new());
                    out.extend(lines[i..].iter().map(|s| s.to_string()));
                }
                None => {
                    out.extend(lines.iter().map(|s| s.to_string()));
                    if out.last().map(|l| !l.is_empty()).unwrap_or(false) {
                        out.push(String::new());
                    }
                    out.push(format!("## {today}"));
                    out.push(entry);
                }
            }
            let mut s = out.join("\n");
            s.push('\n');
            let tmp = root.join(".log.md.tmp");
            std::fs::write(&tmp, s)?;
            std::fs::rename(&tmp, &p)?;
            println!("Added to {} under {today}.", p.display());
        }
    }
    Ok(())
}
