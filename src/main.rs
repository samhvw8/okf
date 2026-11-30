//! okf: read an OKF bundle the cheap way.

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod bundle;
mod cache;
mod gate;
mod graph;
mod index;
mod keywords;
mod log;
mod search;
mod wake;
mod init;
mod pyc;
mod validate;
mod timeline;
mod yaml11;
mod guide;
mod hook;
mod spec;

use anyhow::{Result, bail};
use bundle::{Bundle, LoadOpts, discover, load, load_with};
use clap::{Parser, Subcommand};
use search::Index;
use std::io::{BufRead, Write};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "okf", version, about = "Read an OKF bundle the cheap way: a map, ranked search, one-section reads, and the log without reading log.md.")]
struct Cli {
    /// The bundle (.okf/ folder). Default: the nearest .okf/ from the cwd up to the git root.
    #[arg(long, global = true)]
    bundle: Option<PathBuf>,
    /// Which part of a long output to print (see the footer of part 1).
    #[arg(long, global = true)]
    part: Option<usize>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// The bundle map in a fixed budget, for browsing. To answer a question, start with find.
    Wake {
        /// Most lines to print.
        #[arg(long, default_value_t = 80)]
        lines: usize,
        /// Most characters to print (about 4 per token).
        #[arg(long, default_value_t = 3000)]
        chars: usize,
        /// Include paths listed in .okfignore.
        #[arg(long)]
        all: bool,
    },
    /// Ranked sections for a query: words, an identifier, or a grep-style a|b pattern.
    /// Several quoted phrasings ("a b" "c d") are searched in one call and merged.
    Find {
        query: Vec<String>,
        #[arg(short = 'n', long, default_value_t = 8)]
        limit: usize,
        /// Previous message; used only when the query has <= 3 content terms.
        #[arg(long)]
        context: Option<String>,
        /// Search across all `.okf/` bundles under this workspace directory.
        #[arg(long)]
        workspace: Option<PathBuf>,
        /// Search across all sibling bundles in the enclosing workspace (and ~/.dotfiles).
        #[arg(long)]
        all_bundles: bool,
        /// Also search log.md entries.
        #[arg(long)]
        log: bool,
        #[arg(long)]
        json: bool,
        /// Include paths listed in .okfignore.
        #[arg(long)]
        all: bool,
    },
    /// One section (path#heading), or a file's outline (path), or the whole file (--all).
    Show {
        target: String,
        #[arg(long)]
        all: bool,
    },
    /// Links out of a concept and into it.
    Links { path: String },
    /// log.md without reading it: tail, grep, add, or --none "<reason>".
    Log {
        /// Record "no bundle update needed" for current changes in the hook state dir (never in log.md).
        #[arg(long, value_name = "REASON")]
        none: Option<String>,
        #[command(subcommand)]
        cmd: Option<log::LogCmd>,
    },
    /// Generate or check each folder's index.md listing inside <!-- okf:index --> markers.
    Index {
        /// Exit 1 and list concepts missing from their index without writing.
        #[arg(long)]
        check: bool,
        /// Append the full generated block to a hand-written index.md that has no markers yet (default: add only the missing lines).
        #[arg(long)]
        adopt: bool,
    },
    /// Keyword tools: propose missing keywords from replay events.
    Keywords {
        #[command(subcommand)]
        cmd: keywords::KeywordsCmd,
    },
    /// Check paths (or a diff) against applies_to rules, decision status edges, and retired names in log.md.
    Gate {
        paths: Vec<String>,
        /// Repository root for checking unused globs and reading edited files (default: parent of .okf/).
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Optional diff or text file (or "-" for stdin) to scan for retired names from log.md.
        #[arg(long)]
        diff: Option<PathBuf>,
        /// Skip checking whether applies_to globs match at least one file in the repo.
        #[arg(long)]
        no_glob_check: bool,
        #[arg(long)]
        json: bool,
    },
    /// Hook entry points for Claude Code: session-start and stop. Reads the hook JSON on stdin.
    Hook {
        #[command(subcommand)]
        cmd: hook::HookCmd,
    },
    /// The OKF v0.2 spec, embedded from SPEC.md. --section prints one part, --license the Apache-2.0 text.
    Spec {
        /// A section by number or heading, such as 4.1 or Frontmatter.
        #[arg(long)]
        section: Option<String>,
        /// Print the Apache-2.0 license instead.
        #[arg(long, conflicts_with = "section")]
        license: bool,
    },
    /// The operating guide for OKF work. A topic (such as Produce or Validate) prints one part.
    Guide {
        topic: Option<String>,
    },
    /// Evaluation: read {"bundle","query","limit"} JSON lines, write ranked files as JSON lines.
    #[command(hide = true)]
    Batch,
    /// Check a bundle against OKF v0.2 conformance (the same checks and output as okf_validate.py).
    Validate {
        /// The bundle folder (the .okf/ folder).
        #[arg(value_name = "BUNDLE")]
        dir: PathBuf,
        /// Treat warnings as errors.
        #[arg(long)]
        strict: bool,
        /// Fail when warnings exceed N.
        #[arg(long, value_name = "N", allow_hyphen_values = true)]
        max_warnings: Option<i64>,
        /// Rewrite v0.1 constructs to v0.2 in place, then validate.
        #[arg(long)]
        migrate: bool,
        /// Reorder log.md date sections newest first and merge repeated dates, then validate.
        #[arg(long)]
        fix_log_order: bool,
        /// Sort every timeline newest first (log.md dates and timed entries, dated index entries,
        /// dated lists, tables with a date column), keeping every line, then validate. Implies --fix-log-order.
        #[arg(long)]
        fix_timelines: bool,
        /// Print a JSON report.
        #[arg(long)]
        json: bool,
    },
    /// Scaffold a starter OKF v0.2 bundle from the templates folder.
    Init {
        /// The directory to create the bundle in.
        target: PathBuf,
        /// Bundle title (default: the humanized directory name).
        #[arg(long)]
        title: Option<String>,
        /// Scaffold even if the target already has .md files.
        #[arg(long)]
        force: bool,
        /// Templates folder (default: $OKF_TEMPLATES).
        #[arg(long, value_name = "DIR")]
        templates: Option<PathBuf>,
    },
    /// Print one template file (concept, index, log, init/index, init/log, init/getting-started).
    Template {
        name: String,
        /// Templates folder (default: $OKF_TEMPLATES).
        #[arg(long, value_name = "DIR")]
        templates: Option<PathBuf>,
    },
}

/// `show path#section` prints the whole section only when it is this small.
const SHOW_MAX_LINES: usize = 60;
const SHOW_MAX_CHARS: usize = 3000;

/// Every harness cuts long tool output, each a different piece: Claude Code drops
/// the middle past 30,000 characters, pi drops the head past 50 KB, Codex keeps
/// about 10,000 tokens. So any output is handed over in parts that fit all of them,
/// and the instruction for the next part is the last line, the one piece all keep.
/// (Same transport limits as OptMem's memo.)
const PART_CHARS: usize = 20_000;
const PART_LINES: usize = 500;

fn paginate(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let (mut cur, mut size, mut n) = (String::new(), 0, 0);
    for line in text.lines() {
        let len = line.len() + 1;
        if n > 0 && (n >= PART_LINES || size + len > PART_CHARS) {
            parts.push(std::mem::take(&mut cur));
            size = 0;
            n = 0;
        }
        cur.push_str(line);
        cur.push('\n');
        size += len;
        n += 1;
    }
    if !cur.is_empty() || parts.is_empty() {
        parts.push(cur);
    }
    parts
}

/// The command line that prints part `k`, for the footer.
fn part_command(k: usize) -> String {
    let mut args: Vec<String> = Vec::new();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == "--part" {
            it.next();
            continue;
        }
        if a.starts_with("--part=") {
            continue;
        }
        args.push(if a.contains(' ') || a.is_empty() { format!("{a:?}") } else { a });
    }
    format!("okf {} --part {k}", args.join(" "))
}

fn bundle_root(opt: &Option<PathBuf>) -> Result<PathBuf> {
    match opt {
        Some(p) => {
            if p.join(".okf").is_dir() {
                Ok(p.join(".okf"))
            } else if p.is_dir() {
                Ok(p.clone())
            } else {
                bail!("{} is not a folder", p.display())
            }
        }
        None => discover(&std::env::current_dir()?),
    }
}

fn status_suffix(m: &bundle::Meta) -> String {
    if !m.superseded_by.is_empty() {
        format!("  [superseded -> {}]", m.superseded_by)
    } else if m.status.eq_ignore_ascii_case("superseded") {
        "  [superseded]".to_string()
    } else if m.status.eq_ignore_ascii_case("deprecated") {
        "  [deprecated]".to_string()
    } else {
        String::new()
    }
}

fn hit_line_cached(loaded: &cache::LoadedCache, docs: &mut std::collections::HashMap<usize, bundle::Doc>, h: &search::Hit, q: &str) -> String {
    let d = docs.entry(h.doc).or_insert_with(|| {
        loaded.hydrate_doc(h.doc).unwrap_or_else(|| {
            let dm = loaded.doc_meta(h.doc);
            bundle::Doc {
                rel: loaded.doc_rel(h.doc).to_string(),
                meta: dm.meta,
                sections: dm.sections.into_iter().map(|s| bundle::Section {
                    headings: s.headings, slug: s.slug, body: String::new(), start: s.start, end: s.end,
                }).collect(),
                lines: dm.lines,
                is_index: false,
                is_log: false,
                links: dm.links,
            }
        })
    });
    let s = d.sections.get(h.sec);
    let target = match s {
        Some(s) if !s.slug.is_empty() => format!("{}#{}", d.rel, s.slug),
        _ => d.rel.clone(),
    };
    let size = s.map(|s| s.end + 1 - s.start).unwrap_or(d.lines);
    let tok = s.map(|s| s.body.len() / 4).unwrap_or(d.meta.description.len() / 4);
    let snip = search::snippet_with_tok(loaded.tokenizer(), d, s, q, 150);
    let suf = status_suffix(&d.meta);
    format!("{target}  [{size} lines, ~{tok} tok]  {}{suf}\n    {snip}", d.meta.title)
}

fn hit_line(ix: &Index, b: &Bundle, h: &search::Hit, q: &str) -> String {
    let d = &b.docs[h.doc];
    let s = d.sections.get(h.sec);
    let target = match s {
        Some(s) if !s.slug.is_empty() => format!("{}#{}", d.rel, s.slug),
        _ => d.rel.clone(),
    };
    let size = s.map(|s| s.end + 1 - s.start).unwrap_or(d.lines);
    let tok = s.map(|s| s.body.len() / 4).unwrap_or(d.meta.description.len() / 4);
    let snip = search::snippet(ix, d, s, q, 150);
    let suf = status_suffix(&d.meta);
    format!("{target}  [{size} lines, ~{tok} tok]  {}{suf}\n    {snip}", d.meta.title)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let part = cli.part.unwrap_or(1).max(1);
    let raw = matches!(cli.cmd, Cmd::Find { json: true, .. } | Cmd::Gate { json: true, .. })
        || (matches!(cli.cmd, Cmd::Spec { .. }) && cli.part.is_none());
    let mut buf: Vec<u8> = Vec::new();
    let r = run(cli, &mut buf);
    let text = String::from_utf8_lossy(&buf).into_owned();
    let mut stdout = std::io::stdout().lock();
    if raw {
        write!(stdout, "{text}")?;
        return r;
    }
    let parts = paginate(&text);
    if parts.len() == 1 {
        write!(stdout, "{}", parts[0])?;
    } else if part > parts.len() {
        writeln!(stdout, "No part {part}: this output has {} parts.", parts.len())?;
    } else {
        write!(stdout, "{}", parts[part - 1])?;
        if part < parts.len() {
            writeln!(stdout, "Part {part} of {}. Next: {}", parts.len(), part_command(part + 1))?;
        } else {
            writeln!(stdout, "Part {part} of {}, the last.", parts.len())?;
        }
    }
    r
}

fn bundle_label(root: &std::path::Path) -> String {
    root.parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("bundle")
        .to_string()
}

fn find_multi_bundle(
    bundles: &[PathBuf],
    queries: &[String],
    limit: usize,
    log: bool,
    json: bool,
    all: bool,
    out: &mut Vec<u8>,
) -> Result<()> {
    use rayon::prelude::*;
    let q = queries.join(" ");
    let q_low = q.to_lowercase();
    let tok0 = search::Tokenizer::new();
    let q_terms = tok0.query_terms(&q);
    let opts = LoadOpts { ignore: !all, count_ignored: false };

    struct MultiHit {
        bundle: PathBuf,
        label: String,
        rel: String,
        slug: String,
        title: String,
        lines: Option<[usize; 2]>,
        score: f32,
        norm_score: f32,
        line_text: String,
    }

    let per_bundle: Vec<Vec<MultiHit>> = bundles
        .par_iter()
        .map(|root| {
            let label = bundle_label(root);
            let label_low = label.to_lowercase();
            let label_clean = label_low.trim_start_matches('.');
            let label_terms = search::Tokenizer::new().tokens_base(label_clean);
            let name_match = (!label_clean.is_empty() && label_clean.len() >= 3 && q_low.contains(label_clean))
                || (!label_terms.is_empty() && label_terms.iter().all(|lt| q_terms.contains(lt)));
            let bundle_mult = if name_match { 2.5 } else { 1.0 };

            let Ok(b) = load_with(root, opts) else {
                return Vec::new();
            };
            let ix = Index::build(&b, log, Some(queries));
            let hits = ix.search_many(&b, queries, limit, 2);
            let size_norm = (ix.n_entries() as f32).ln().max(2.0);
            hits.into_iter()
                .map(|h| {
                    let d = &b.docs[h.doc];
                    let s = d.sections.get(h.sec);
                    let slug = s.map(|x| x.slug.clone()).unwrap_or_default();
                    let lines = s.map(|x| [x.start, x.end]);
                    let line_text = format!("[{label}] {}", hit_line(&ix, &b, &h, &q));
                    MultiHit {
                        bundle: root.clone(),
                        label: label.clone(),
                        rel: d.rel.clone(),
                        slug,
                        title: d.meta.title.clone(),
                        lines,
                        score: h.score,
                        norm_score: (h.score / size_norm) * bundle_mult,
                        line_text,
                    }
                })
                .collect()
        })
        .collect();

    let mut all_hits: Vec<MultiHit> = per_bundle.into_iter().flatten().collect();
    all_hits.sort_by(|a, b| {
        b.norm_score
            .partial_cmp(&a.norm_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.bundle.cmp(&b.bundle))
            .then(a.rel.cmp(&b.rel))
    });
    let mut per_file: std::collections::HashMap<(PathBuf, String), usize> = std::collections::HashMap::new();
    let mut shown: Vec<MultiHit> = Vec::new();
    for h in all_hits {
        let c = per_file.entry((h.bundle.clone(), h.rel.clone())).or_insert(0);
        if *c >= 2 {
            continue;
        }
        *c += 1;
        shown.push(h);
        if shown.len() >= limit {
            break;
        }
    }

    if json {
        let v: Vec<_> = shown
            .iter()
            .map(|h| {
                serde_json::json!({
                    "bundle": h.bundle.to_string_lossy(),
                    "bundle_name": h.label,
                    "path": h.rel,
                    "section": if h.slug.is_empty() { None } else { Some(&h.slug) },
                    "score": h.norm_score,
                    "raw_score": h.score,
                    "lines": h.lines,
                    "title": h.title,
                })
            })
            .collect();
        writeln!(out, "{}", serde_json::to_string(&v)?)?;
    } else if shown.is_empty() {
        writeln!(out, "No match for {q:?} across {} bundles.", bundles.len())?;
    } else {
        for h in &shown {
            writeln!(out, "{}", h.line_text)?;
        }
        let top = &shown[0];
        let target = if !top.slug.is_empty() {
            format!("{}#{}", top.rel, top.slug)
        } else {
            top.rel.clone()
        };
        writeln!(
            out,
            "Read the best: okf --bundle {} show {target}   ({} bundles searched)",
            top.bundle.display(),
            bundles.len()
        )?;
    }
    Ok(())
}

fn run(cli: Cli, out: &mut Vec<u8>) -> Result<()> {
    match cli.cmd {
        Cmd::Validate { dir, strict, max_warnings, migrate, fix_log_order, fix_timelines, json } => {
            let opts = validate::Opts { strict, max_warnings, migrate, fix_log_order, fix_timelines, json };
            std::process::exit(validate::run(&dir, &opts)?);
        }
        Cmd::Init { target, title, force, templates } => {
            std::process::exit(init::init(&target, title.as_deref(), force, templates.as_deref())?);
        }
        Cmd::Template { name, templates } => {
            std::process::exit(init::template(&name, templates.as_deref())?);
        }
        Cmd::Batch => return batch(),
        Cmd::Hook { cmd } => {
            hook::run(cmd)?;
            return Ok(());
        }
        Cmd::Spec { section, license } => return spec::run(section.as_deref(), license, out),
        Cmd::Guide { topic } => return guide::run(topic.as_deref(), out),
        Cmd::Log { none, cmd } => {
            let root = bundle_root(&cli.bundle)?;
            if let Some(reason) = none {
                return log::record_none(&root, &reason);
            }
            let Some(sub) = cmd else {
                bail!("log requires a subcommand (tail, grep, add) or --none \"<reason>\"");
            };
            return log::run(&root, sub);
        }
        Cmd::Index { check, adopt } => {
            let root = bundle_root(&cli.bundle)?;
            if check {
                let missing = index::missing_from_index(&root);
                if missing.is_empty() {
                    return Ok(());
                }
                for m in &missing {
                    println!("{m}");
                }
                std::process::exit(1);
            }
            let updated = index::generate(&root, adopt)?;
            if updated.is_empty() {
                writeln!(out, "All indexes up to date.")?;
            } else {
                for p in &updated {
                    writeln!(out, "Updated {}", p.display())?;
                }
            }
            return Ok(());
        }
        Cmd::Keywords { cmd } => return keywords::run(cmd),
        Cmd::Find { query, limit, context, workspace, all_bundles, log, json, all } => {
            if cli.bundle.is_none() {
                let cwd = std::env::current_dir()?;
                let multi_bundles = if let Some(ws) = &workspace {
                    Some(bundle::discover_below(ws, 4))
                } else if all_bundles {
                    Some(bundle::discover_workspace_bundles(&cwd))
                } else if discover(&cwd).is_err() {
                    let below = bundle::discover_below(&cwd, 4);
                    if !below.is_empty() { Some(below) } else { None }
                } else {
                    None
                };
                if let Some(bundles) = multi_bundles {
                    if bundles.is_empty() {
                        bail!("no .okf/ bundles found under {}", cwd.display());
                    }
                    let queries: Vec<String> = if query.len() > 1 && query.iter().any(|a| a.trim().contains(' ')) {
                        query.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
                    } else {
                        vec![query.join(" ")]
                    };
                    return find_multi_bundle(&bundles, &queries, limit, log, json, all, out);
                }
            }
            let root = bundle_root(&cli.bundle)?;
            let queries: Vec<String> = if query.len() > 1 && query.iter().any(|a| a.trim().contains(' ')) {
                query.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
            } else {
                vec![query.join(" ")]
            };
            let q = queries.join(" ");
            let opts = LoadOpts { ignore: !all, count_ignored: false };
            if cache::cache_enabled() {
                let mut loaded = cache::LoadedCache::open_or_build(&root, opts, log)?;
                let mut hits = if queries.len() == 1 && context.is_some() {
                    loaded.search_with_context(&queries[0], context.as_deref(), limit, 2)
                } else {
                    loaded.search_many(&queries, limit, 2)
                };
                let mut rel = loaded.related(&hits, 3, 3);
                if !loaded.verify_shown(&hits, &rel) {
                    loaded = cache::LoadedCache::open_or_build(&root, opts, log)?;
                    hits = if queries.len() == 1 && context.is_some() {
                        loaded.search_with_context(&queries[0], context.as_deref(), limit, 2)
                    } else {
                        loaded.search_many(&queries, limit, 2)
                    };
                    rel = loaded.related(&hits, 3, 3);
                }
                if json {
                    let v: Vec<_> = hits
                        .iter()
                        .map(|h| {
                            let dm = loaded.doc_meta(h.doc);
                            let s = dm.sections.get(h.sec);
                            serde_json::json!({"path": loaded.doc_rel(h.doc), "section": s.map(|s| s.slug.clone()), "score": h.score,
                                "lines": s.map(|s| [s.start, s.end]), "title": dm.meta.title})
                        })
                        .collect();
                    writeln!(out, "{}", serde_json::to_string(&v)?)?;
                } else if hits.is_empty() {
                    writeln!(out, "No match for {q:?} in {}. Try other words, or: okf wake", root.display())?;
                } else {
                    let mut hydrated: std::collections::HashMap<usize, bundle::Doc> = std::collections::HashMap::new();
                    for h in &hits {
                        writeln!(out, "{}", hit_line_cached(&loaded, &mut hydrated, h, &q))?;
                    }
                    if !rel.is_empty() {
                        writeln!(out, "Check before changing these (linked decisions and architecture):")?;
                        for d in rel {
                            let dm = loaded.doc_meta(d);
                            writeln!(out, "  {}  {}", loaded.doc_rel(d), dm.meta.title)?;
                        }
                    }
                    let top = &hits[0];
                    let d = &hydrated[&top.doc];
                    let target = match d.sections.get(top.sec) {
                        Some(s) if !s.slug.is_empty() => format!("{}#{}", d.rel, s.slug),
                        _ => d.rel.clone(),
                    };
                    writeln!(out, "Read the best: okf show {target}   (bundle: {})", root.display())?;
                }
            } else {
                let b = load_with(&root, opts)?;
                let mut build_qs = queries.clone();
                if let Some(c) = &context {
                    if !c.trim().is_empty() {
                        build_qs.push(c.clone());
                    }
                }
                let ix = Index::build(&b, log, Some(&build_qs));
                let hits = if queries.len() == 1 && context.is_some() {
                    ix.search_with_context(&b, &queries[0], context.as_deref(), limit, 2)
                } else {
                    ix.search_many(&b, &queries, limit, 2)
                };
                if json {
                    let v: Vec<_> = hits
                        .iter()
                        .map(|h| {
                            let d = &b.docs[h.doc];
                            let s = d.sections.get(h.sec);
                            serde_json::json!({"path": d.rel, "section": s.map(|s| s.slug.clone()), "score": h.score,
                                "lines": s.map(|s| [s.start, s.end]), "title": d.meta.title})
                        })
                        .collect();
                    writeln!(out, "{}", serde_json::to_string(&v)?)?;
                } else if hits.is_empty() {
                    writeln!(out, "No match for {q:?} in {}. Try other words, or: okf wake", root.display())?;
                } else {
                    for h in &hits {
                        writeln!(out, "{}", hit_line(&ix, &b, h, &q))?;
                    }
                    let rel = ix.related(&b, &hits, 3, 3);
                    if !rel.is_empty() {
                        writeln!(out, "Check before changing these (linked decisions and architecture):")?;
                        for d in rel {
                            let d = &b.docs[d];
                            writeln!(out, "  {}  {}", d.rel, d.meta.title)?;
                        }
                    }
                    let top = &hits[0];
                    let d = &b.docs[top.doc];
                    let target = match d.sections.get(top.sec) {
                        Some(s) if !s.slug.is_empty() => format!("{}#{}", d.rel, s.slug),
                        _ => d.rel.clone(),
                    };
                    writeln!(out, "Read the best: okf show {target}   (bundle: {})", root.display())?;
                }
            }
            return Ok(());
        }
        _ => {}
    }
    let root = bundle_root(&cli.bundle)?;
    match cli.cmd {
        Cmd::Wake { lines, chars, all } => {
            let opts = LoadOpts { ignore: !all, count_ignored: !all };
            let b = if cache::cache_enabled() {
                cache::LoadedCache::open_or_build(&root, opts, false)?.to_wake_bundle(opts)
            } else {
                load_with(&root, opts)?
            };
            write!(out, "{}", wake::render(&b, lines, chars))?;
        }
        Cmd::Find { .. } => unreachable!(),
        Cmd::Show { target, all } => {
            let (path, frag) = match target.split_once('#') {
                Some((p, f)) => (p.trim_start_matches('/').to_string(), Some(f.to_string())),
                None => (target.trim_start_matches('/').to_string(), None),
            };
            let path = path.strip_prefix(".okf/").unwrap_or(&path).to_string();
            let text = bundle::read_file(&root, &path)?;
            let d = bundle::parse_doc(path.clone(), &text);
            let lines: Vec<&str> = text.lines().collect();
            if let Some(f) = frag {
                let f = bundle::slugify(&f);
                let Some(si) = d.sections.iter().position(|s| s.slug == f).or_else(|| d.sections.iter().position(|s| s.slug.starts_with(&f))) else {
                    bail!("no section #{f} in {path}. Its sections: okf show {path}");
                };
                let s = &d.sections[si];
                // A section ends where the next heading of the same or higher level starts,
                // so its subsections come with it.
                let level = s.headings.len();
                let mut end = lines.len();
                let mut subs: Vec<&bundle::Section> = Vec::new();
                for o in &d.sections[si + 1..] {
                    if !o.headings.is_empty() && o.headings.len() <= level {
                        end = o.start - 1;
                        break;
                    }
                    subs.push(o);
                }
                let from = s.start.saturating_sub(1).max(1);
                let body = &lines[from - 1..end.min(lines.len())];
                let chars: usize = body.iter().map(|l| l.len() + 1).sum();
                writeln!(out, "── {path}#{} (lines {from}-{end} of {}, ~{} tok) ──", s.slug, lines.len(), chars / 4)?;
                if all || (body.len() <= SHOW_MAX_LINES && chars <= SHOW_MAX_CHARS) {
                    for l in body {
                        writeln!(out, "{l}")?;
                    }
                } else {
                    // Too big to print whole: the section's own text (capped), then its
                    // subsections as an outline the reader can pick from.
                    let own_end = subs.first().map(|o| o.start - 1).unwrap_or(end).min(lines.len());
                    let own = &lines[from - 1..own_end.max(from - 1)];
                    let mut used = 0;
                    let mut printed = 0;
                    for l in own {
                        if printed >= SHOW_MAX_LINES || used + l.len() > SHOW_MAX_CHARS {
                            break;
                        }
                        writeln!(out, "{l}")?;
                        used += l.len() + 1;
                        printed += 1;
                    }
                    if printed < own.len() {
                        let next_line = from + printed;
                        let rem_chars: usize = own[printed..].iter().map(|l| l.len() + 1).sum();
                        writeln!(
                            out,
                            "… lines {next_line}-{own_end} of {path}#{} omitted (~{} tok) — okf show {path}#{} --all returns them",
                            s.slug,
                            rem_chars / 4,
                            s.slug
                        )?;
                    }
                    if !subs.is_empty() {
                        writeln!(out, "Subsections:")?;
                        for o in &subs {
                            let n = o.end + 1 - o.start;
                            let c: usize = o.body.len() + o.headings.last().map(|h| h.len()).unwrap_or(0);
                            let indent = "  ".repeat(o.headings.len().saturating_sub(level));
                            writeln!(out, "{indent}#{}  [{n} lines, ~{} tok]", o.slug, c / 4)?;
                        }
                    }
                    writeln!(out, "Read one: okf show {path}#<subsection>   Whole section: okf show {path}#{} --all", s.slug)?;
                }
            } else if all {
                write!(out, "{text}")?;
            } else {
                writeln!(out, "── {path}: {} ({} lines, ~{} tok) ──", d.meta.title, lines.len(), text.len() / 4)?;
                if !d.meta.description.is_empty() {
                    writeln!(out, "{}", d.meta.description)?;
                }
                for s in &d.sections {
                    if s.headings.is_empty() {
                        continue;
                    }
                    let indent = "  ".repeat(s.headings.len().saturating_sub(1));
                    let c = s.body.len() + s.headings.last().map(|h| h.len()).unwrap_or(0);
                    writeln!(out, "{indent}#{}  [{} lines, ~{} tok]", s.slug, s.end + 1 - s.start, c / 4)?;
                }
                writeln!(out, "Read one: okf show {path}#<section>   Whole file: okf show {path} --all")?;
            }
        }
        Cmd::Links { path } => {
            let opts = LoadOpts::default();
            let b = if cache::cache_enabled() {
                cache::LoadedCache::open_or_build(&root, opts, false)?.to_meta_bundle(opts)
            } else {
                load(&root)?
            };
            let path = path.trim_start_matches('/');
            let path = path.strip_prefix(".okf/").unwrap_or(path).to_string();
            let Some(doc) = b.docs.iter().find(|d| d.rel == path) else {
                bail!("no {path} in {}", root.display());
            };
            writeln!(out, "Out of {path}:")?;
            for l in &doc.links {
                writeln!(out, "  {l}")?;
            }
            writeln!(out, "Into {path}:")?;
            for d in &b.docs {
                if d.rel != path && !d.is_log && d.links.iter().any(|l| *l == path) {
                    writeln!(out, "  {}  {}", d.rel, d.meta.title)?;
                }
            }
        }
        Cmd::Gate { paths, repo, diff, no_glob_check, json } => {
            let b = load(&root)?;
            let repo_root = repo.unwrap_or_else(|| gate::default_repo_root(&root));
            let report = gate::evaluate(&b, &repo_root, &paths, diff.as_deref(), !no_glob_check, None)?;
            write!(out, "{}", gate::render(&report, json))?;
        }
        Cmd::Validate { .. } | Cmd::Init { .. } | Cmd::Template { .. } => unreachable!(),
        Cmd::Batch | Cmd::Log { .. } | Cmd::Index { .. } | Cmd::Keywords { .. } => unreachable!(),
        Cmd::Hook { .. } | Cmd::Spec { .. } | Cmd::Guide { .. } => unreachable!(),
    }
    Ok(())
}

/// One process for many queries, so an evaluation does not pay a load per query.
fn batch() -> Result<()> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    let mut full_cache: std::collections::HashMap<(String, bool), (Bundle, Option<Index>)> = std::collections::HashMap::new();
    let mut disk_cache: std::collections::HashMap<(String, bool), cache::LoadedCache> = std::collections::HashMap::new();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(&line)?;
        let root = v["bundle"].as_str().unwrap_or("").to_string();
        let q = v["query"].as_str().unwrap_or("");
        let ctx = v["context"].as_str();
        let limit = v["limit"].as_u64().unwrap_or(10) as usize;
        let with_log = v["log"].as_bool().unwrap_or(false);
        let use_disk_cache = v["cache"].as_bool().unwrap_or(false);
        let key = (root.clone(), with_log);

        if use_disk_cache {
            if !disk_cache.contains_key(&key) {
                let loaded = cache::LoadedCache::open_or_build(
                    std::path::Path::new(&root),
                    LoadOpts::default(),
                    with_log,
                )?;
                disk_cache.insert(key.clone(), loaded);
            }
            let loaded = &disk_cache[&key];
            let t0 = std::time::Instant::now();
            let hits = loaded.search_with_context(q, ctx, limit * 2, 2);
            let us = t0.elapsed().as_micros();
            let mut files: Vec<String> = Vec::new();
            let mut text = String::new();
            for h in &hits {
                let r = loaded.doc_rel(h.doc).to_string();
                if files.len() < limit && !files.contains(&r) {
                    files.push(r);
                }
            }
            let mut hydrated: std::collections::HashMap<usize, bundle::Doc> = std::collections::HashMap::new();
            let mut secs: Vec<serde_json::Value> = Vec::new();
            for h in hits.iter().take(limit) {
                text.push_str(&hit_line_cached(loaded, &mut hydrated, h, q));
                text.push('\n');
                let d = &hydrated[&h.doc];
                let (slug, chars) = match d.sections.get(h.sec) {
                    Some(s) => (s.slug.clone(), s.body.chars().count() + s.headings.last().map(|x| x.len() + 4).unwrap_or(0)),
                    None => (String::new(), d.meta.description.len()),
                };
                secs.push(serde_json::json!({"path": d.rel, "slug": slug, "chars": chars}));
            }
            let shown: Vec<search::Hit> = hits.iter().filter(|h| files.contains(&loaded.doc_rel(h.doc).to_string())).cloned().collect();
            let related: Vec<&str> = loaded.related(&shown, 3, 3).into_iter().map(|d| loaded.doc_rel(d)).collect();
            writeln!(out, "{}", serde_json::json!({"id": v["id"], "files": files, "secs": secs, "related": related, "out_chars": text.chars().count(), "us": us}))?;
            continue;
        }

        if !full_cache.contains_key(&key) {
            let b = load(std::path::Path::new(&root))?;
            full_cache.insert(key.clone(), (b, None));
        }
        let use_prefilter = v["prefilter"].as_bool().unwrap_or(false);
        let entry = full_cache.get_mut(&key).unwrap();
        let own;
        let ix = if use_prefilter {
            let mut qs = vec![q.to_string()];
            if let Some(c) = ctx {
                if !c.trim().is_empty() {
                    qs.push(c.to_string());
                }
            }
            own = Index::build(&entry.0, with_log, Some(&qs));
            &own
        } else {
            if entry.1.is_none() {
                entry.1 = Some(Index::build(&entry.0, with_log, None));
            }
            entry.1.as_ref().unwrap()
        };
        let b = &entry.0;
        let t0 = std::time::Instant::now();
        let hits = ix.search_with_context(b, q, ctx, limit * 2, 2);
        let us = t0.elapsed().as_micros();
        let mut files: Vec<String> = Vec::new();
        let mut text = String::new();
        for h in &hits {
            let r = &b.docs[h.doc].rel;
            if files.len() < limit && !files.contains(r) {
                files.push(r.clone());
            }
        }
        let mut secs: Vec<serde_json::Value> = Vec::new();
        for h in hits.iter().take(limit) {
            text.push_str(&hit_line(ix, b, h, q));
            text.push('\n');
            let d = &b.docs[h.doc];
            let (slug, chars) = match d.sections.get(h.sec) {
                Some(s) => (s.slug.clone(), s.body.chars().count() + s.headings.last().map(|x| x.len() + 4).unwrap_or(0)),
                None => (String::new(), d.meta.description.len()),
            };
            secs.push(serde_json::json!({"path": d.rel, "slug": slug, "chars": chars}));
        }
        let shown: Vec<search::Hit> = hits.iter().filter(|h| files.contains(&b.docs[h.doc].rel)).cloned().collect();
        let related: Vec<&str> = ix.related(b, &shown, 3, 3).into_iter().map(|d| b.docs[d].rel.as_str()).collect();
        writeln!(out, "{}", serde_json::json!({"id": v["id"], "files": files, "secs": secs, "related": related, "out_chars": text.chars().count(), "us": us}))?;
    }
    Ok(())
}
