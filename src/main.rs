//! okf: read an OKF bundle the cheap way.

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use okf::{bundle, cache, changes, config, graph, pyc, search, timeline, usage, validate, yaml11};

mod correct;
mod dedup;
mod gate;
mod guide;
mod hook;
mod index;
mod init;
mod install;
mod keywords;
mod log;
mod merge;
mod sanitize;
mod spec;
mod stale;
mod wake;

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
        /// One query string with weights and filters, in place of the words:
        /// word^3 (counts 3 times; word^ alone is 2.5), +word (a hit must hold it),
        /// -word (a hit must not hold it), "a b" (a hit must hold the phrase), -"a b".
        /// Example: --query 'oauth^3 +pkce -jwt "token rotation"'
        #[arg(long = "query", value_name = "QUERY", allow_hyphen_values = true, conflicts_with_all = ["query", "context"])]
        expr: Option<String>,
        #[arg(short = 'n', long, default_value_t = 8)]
        limit: usize,
        /// Previous message; used only when the query has <= 3 content terms.
        #[arg(long)]
        context: Option<String>,
        /// Search across all `.okf/` bundles under this workspace directory.
        #[arg(long)]
        workspace: Option<PathBuf>,
        /// Search the bundles of the enclosing workspace (and ~/.dotfiles).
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
        /// Expand top BM25 hits across 1-hop typed epistemic edges (superseded_by, x-kc-*), promoting active replacements and surfacing alerts.
        #[arg(long, conflicts_with = "check_duplicate")]
        expand: bool,
        /// Check whether a candidate title/topic already exists in the bundle before creating a concept.
        #[arg(long, conflicts_with_all = ["expr", "context", "expand"])]
        check_duplicate: bool,
        /// Wrap all returned snippets in escaped `<untrusted-source>` tags (`raw/` paths are always fenced).
        #[arg(long)]
        fence_untrusted: bool,
        /// Include uncompiled `raw/` artifacts (demoted 0.7x and fenced as untrusted).
        #[arg(long)]
        include_raw: bool,
    },
    /// Install the okf skill and hooks into the agent harnesses on this machine. With ccp:
    /// through ccp. Without: Claude Code as a plugin, opencode, omp and agy as files of okf's
    /// own. Prints the plan; --yes applies it. Never edits a file another program owns.
    Install {
        /// Apply the plan. Without it, okf prints what it would do and changes nothing.
        #[arg(long)]
        yes: bool,
        /// Compare the installed files with this okf; exit 1 on a difference. Changes nothing.
        #[arg(long, conflicts_with = "yes")]
        check: bool,
        /// Only these harnesses: claude, ccp, codex, opencode, omp, pi, agy, agents, gemini (repeat, or comma-separated).
        #[arg(long, value_delimiter = ',')]
        harness: Vec<String>,
        /// Do not use ccp even when it is installed.
        #[arg(long)]
        no_ccp: bool,
        /// With ccp: leave out the Stop hook item (for a profile with its own stop gate).
        #[arg(long)]
        no_stop: bool,
        /// Replace a target that exists and was not written by okf install.
        #[arg(long)]
        force: bool,
    },
    /// Remove what okf install put in place. Prints the plan; --yes applies it.
    Uninstall {
        #[arg(long)]
        yes: bool,
        #[arg(long, value_delimiter = ',')]
        harness: Vec<String>,
        #[arg(long)]
        no_ccp: bool,
        #[arg(long)]
        no_stop: bool,
        #[arg(long)]
        force: bool,
    },
    /// What changed since a time, in every bundle okf find searches here: files added, changed
    /// and removed, the sections that changed in each, and the log.md entries of the window.
    /// From okf's own journal, so no git is needed; a bundle in git also gets the time before
    /// the journal began from its commits and uncommitted edits.
    Changed {
        /// Start of the window: 90min, 8h, 2d, 1w, today, yesterday, 2026-11-25 or 2026-11-25T09:30.
        #[arg(long, default_value = "24h")]
        since: String,
        /// End of the window, in the same forms (a date means the end of that day). Default: now.
        #[arg(long)]
        until: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Code that changed after the knowledge that describes it, in every bundle okf find
    /// searches here. It reads every file of the folder that holds .okf/ and follows
    /// .gitignore. A file a concept names (covers: or resource:) is compared with that
    /// concept; any other file with the newest change of the bundle.
    Stale {
        #[arg(long)]
        json: bool,
        /// Exit 1 when any bundle is stale (for a git hook or CI).
        #[arg(long)]
        check: bool,
        /// Print the files the check reads (what .gitignore left), and stop.
        #[arg(long, conflicts_with_all = ["json", "check"])]
        files: bool,
        /// Also detect concepts whose linked or cited concepts inside the bundle are newer.
        #[arg(long)]
        drift: bool,
    },
    /// Bundle-wide link graph and health audit: PageRank hubs, trust tiers, orphans, wanted pages, broken supersessions, optional --mentions, and standalone --html export.
    Graph {
        /// Scan living prose for unlinked plain-text mentions of existing concepts.
        #[arg(long)]
        mentions: bool,
        #[arg(long)]
        json: bool,
        /// Write a self-contained zero-CDN 2D force-directed HTML graph explorer to FILE.
        #[arg(long, value_name = "FILE")]
        html: Option<PathBuf>,
        /// Include paths listed in .okfignore.
        #[arg(long)]
        all: bool,
    },
    /// Stamp an OKF v0.3 `verified` entry onto a concept (default actor: `human:$USER`).
    Verify {
        /// Bundle-relative concept path (e.g. design/ranking.md).
        path: String,
        /// Actor string (`human:<id>`, `process:<id>`, `team:<id>`, or `<tool>/<version>`).
        #[arg(long)]
        by: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Safe tri-state fact sweep: update authoritative concept (bumping generated.at and generated.by), refactor living restatements into links, and preserve historical records untouched.
    Correct {
        /// Short name of the fact being updated (for the log entry).
        #[arg(long, required_unless_present = "apply_plan")]
        fact: Option<String>,
        /// Stale literal claim to replace.
        #[arg(long = "old", required_unless_present = "apply_plan")]
        stale_claim: Option<String>,
        /// Replacement claim text.
        #[arg(long = "new", required_unless_present = "apply_plan")]
        replacement: Option<String>,
        /// Bundle-relative path to the authoritative concept.
        #[arg(long, required_unless_present = "apply_plan")]
        source: Option<String>,
        /// Actor string for `generated.by` (default: `okf/<version>`).
        #[arg(long)]
        by: Option<String>,
        /// Apply edits atomically with SHA-256 CAS checks and append a log entry (default: dry run).
        #[arg(long)]
        apply: bool,
        /// Allow `--apply` on short or numeric claims affecting multiple living restatements.
        #[arg(long)]
        all_matches: bool,
        /// Write an immutable JSON correction plan to FILE (for review before `--apply-plan`).
        #[arg(long, value_name = "FILE")]
        plan: Option<PathBuf>,
        /// Apply only the reviewed edits recorded in PLAN JSON (verifying SHA-256 per file).
        #[arg(long, value_name = "FILE", conflicts_with_all = ["apply", "plan"])]
        apply_plan: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Two-phase SHA-256 CAS duplicate concept scanner and merger.
    Dedup {
        /// Write candidate manifest JSON (all entries `approved: false`) to FILE.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        /// Apply ONLY entries marked `approved: true` in MANIFEST with SHA-256 CAS checks.
        #[arg(long, value_name = "FILE", conflicts_with = "out")]
        apply: Option<PathBuf>,
        /// With --apply, mark dropped duplicates `status: deprecated` with `superseded_by` (now the default).
        #[arg(long)]
        deprecate: bool,
        /// With --apply, physically delete dropped duplicates instead of deprecating them (reports dropped unique lines).
        #[arg(long, conflicts_with = "deprecate")]
        delete: bool,
        /// Include non-exact candidate pairs across different concept `type` values.
        #[arg(long)]
        cross_type: bool,
        #[arg(long)]
        json: bool,
    },
    /// Pre-publish DLP, secret, workstation-path, and air-gap link scanner (exit 1 on violations).
    Sanitize {
        /// Also fail on broken internal `.md` links (wanted pages).
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        json: bool,
        /// Include paths listed in .okfignore.
        #[arg(long)]
        all: bool,
    },
    /// OKF-aware Git 3-way merge driver for `log.md` and `index.md` (`%O %A %B`).
    MergeDriver {
        /// Base file (`%O`).
        base: Option<PathBuf>,
        /// Ours file (`%A`, overwritten atomically on clean merge).
        ours: Option<PathBuf>,
        /// Theirs file (`%B`).
        theirs: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = merge::MergeMode::Auto)]
        mode: merge::MergeMode,
        /// Optional repository-relative path hint (`%P`) for mode detection.
        #[arg(long)]
        path: Option<String>,
        /// Print `.gitattributes` and `git config` setup instructions and exit.
        #[arg(long)]
        setup_hint: bool,
    },
    /// One section (path#heading), a line range (path:A-B), a file (path: the whole text when it is
    /// short, else its outline), or the whole file (--all). Several targets print one after another.
    /// The path may be a filesystem path into another bundle (~/other/.okf/runbooks/deploy.md#steps).
    Show {
        #[arg(required = true, num_args = 1..)]
        target: Vec<String>,
        #[arg(long)]
        all: bool,
        /// Wrap output in an `<untrusted-source>` boundary (automatic for `raw/` paths).
        #[arg(long, conflicts_with = "no_fence")]
        fence_untrusted: bool,
        /// Disable automatic `<untrusted-source>` fencing on `raw/` paths.
        #[arg(long)]
        no_fence: bool,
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
        /// Optional bundle path (same as `--bundle`).
        #[arg(value_name = "BUNDLE")]
        bundle_pos: Option<PathBuf>,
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
    /// The OKF v0.3 spec, embedded from SPEC.md. --section prints one part, --license the Apache-2.0 text.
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
    /// Check okf.config.toml (user and project file), or initialize one with `init`.
    Config {
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        cmd: Option<config::ConfigCmd>,
    },
    /// Evaluation: read {"bundle","query","limit"} JSON lines, write ranked files as JSON lines.
    #[command(hide = true)]
    Batch,
    /// Check a bundle against OKF v0.3 conformance (the same checks and output as okf_validate.py).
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
        /// Rewrite v0.1/v0.2 constructs to v0.3 in place, then validate.
        #[arg(long)]
        migrate: bool,
        /// Reorder log.md date sections newest first and merge repeated dates, then validate.
        #[arg(long)]
        fix_log_order: bool,
        /// Sort every timeline newest first (log.md dates and timed entries, dated index entries,
        /// dated lists, tables with a date column), keeping every line, then validate. Implies --fix-log-order.
        #[arg(long)]
        fix_timelines: bool,
        /// Convert unambiguous Obsidian `[[wikilinks]]` in living notes to RFC 3986 `%20`-encoded relative Markdown links, then validate.
        #[arg(long)]
        portable_links: bool,
        /// Print a JSON report.
        #[arg(long)]
        json: bool,
    },
    /// Scaffold a starter OKF v0.3 bundle from the templates folder.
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

fn expand_tilde_path(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(s)
}

fn bundle_root(opt: &Option<PathBuf>) -> Result<PathBuf> {
    match opt {
        Some(raw) => {
            let p = expand_tilde_path(&raw.to_string_lossy());
            if p.join(".okf").is_dir() {
                Ok(p.join(".okf"))
            } else if p.is_dir() {
                Ok(p)
            } else {
                bail!("{} is not a folder", raw.display())
            }
        }
        None => discover(&std::env::current_dir()?),
    }
}

/// What `okf show <target>` reads: the bundle, the file inside it, the name to print for it,
/// and an optional #section or :FROM-TO line range.
struct ShowTarget {
    root: PathBuf,
    path: String,
    /// The path as follow-up commands must type it: bundle-relative in the default bundle,
    /// the typed filesystem path when the bundle was inferred from it.
    disp: String,
    frag: Option<String>,
    range: Option<(usize, usize)>,
}

/// A trailing `:N` or `:N-M` (digits only) split off as a 1-based inclusive line range.
/// Anything else after the last colon belongs to the path: a file name may hold a colon.
fn split_line_range<'a>(rest: &'a str, target: &str) -> Result<(&'a str, Option<(usize, usize)>)> {
    let Some((p, r)) = rest.rsplit_once(':') else {
        return Ok((rest, None));
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let parsed = match r.split_once('-') {
        Some((a, b)) if digits(a) && digits(b) => a.parse::<usize>().ok().zip(b.parse::<usize>().ok()),
        None if digits(r) => r.parse::<usize>().ok().map(|n| (n, n)),
        _ => None,
    };
    match parsed {
        _ if p.is_empty() => Ok((rest, None)),
        Some((_, 0)) => bail!("bad line range in {target:?}: line numbers start at 1. Write path:FROM-TO, such as okf show {p}:1-40"),
        Some((a, b)) if a <= b => Ok((p, Some((a, b)))),
        Some((a, b)) => bail!("bad line range in {target:?}: line {a} is after line {b}. Write path:FROM-TO, such as okf show {p}:{b}-{a}"),
        None => Ok((rest, None)),
    }
}

/// The bundle and the file inside it that a typed path names: (root, path in the bundle, display path).
fn locate(bundle_opt: &Option<PathBuf>, typed: &str) -> Result<(PathBuf, String, String)> {
    let default_root = bundle_root(bundle_opt);
    // A filesystem path through a .okf/ folder names its own bundle. An explicit --bundle wins.
    if let Some((inferred, rel)) = bundle::split_bundle_path(typed, &std::env::current_dir()?) {
        let same = |a: &PathBuf, b: &PathBuf| a.canonicalize().ok().is_some_and(|x| b.canonicalize().ok() == Some(x));
        match &default_root {
            Ok(dr) if same(dr, &inferred) => return Ok((dr.clone(), rel.clone(), rel)),
            _ if bundle_opt.is_none() => return Ok((inferred, rel, typed.to_string())),
            _ => {}
        }
    }
    // An absolute or ~/ path into a bundle root that has no .okf/ in its path (okf.config.toml
    // can name such a bundle, so find and the prompt hook print paths into it).
    if bundle_opt.is_none() {
        if let Some((inferred, rel)) = config::split_bare_bundle_path(typed) {
            return Ok((inferred, rel, typed.to_string()));
        }
    }
    let path = typed.trim_start_matches('/');
    let path = path.strip_prefix(".okf/").unwrap_or(path).to_string();
    Ok((default_root?, path.clone(), path))
}

fn show_target(bundle_opt: &Option<PathBuf>, target: &str) -> Result<ShowTarget> {
    let (rest, frag) = match target.split_once('#') {
        Some((p, f)) => (p, Some(f.to_string())),
        None => (target, None),
    };
    let is_file = |l: &Result<(PathBuf, String, String)>| l.as_ref().is_ok_and(|(root, path, _)| root.join(path).is_file());
    // The whole text before # is tried as a file first, so a colon in a file name is not
    // taken for a line range. Only when no such file exists is a trailing :N or :N-M a range.
    let whole = locate(bundle_opt, rest);
    let (located, range) = if is_file(&whole) {
        (whole, None)
    } else {
        match split_line_range(rest, target)? {
            (typed, Some(range)) => {
                if frag.is_some() {
                    bail!("{target:?} names both a line range and a #section. Use one: okf show {typed}:FROM-TO, or okf show {typed}#section");
                }
                (locate(bundle_opt, typed), Some(range))
            }
            (_, None) => {
                // path:junk where path is a file: a mistyped range, not a missing file.
                if let Some((p, r)) = rest.rsplit_once(':') {
                    if !r.contains('/') && is_file(&locate(bundle_opt, p)) {
                        bail!("bad line range {r:?} in {target:?}. Write path:FROM-TO with 1-based line numbers, such as okf show {p}:10-40");
                    }
                }
                (whole, None)
            }
        }
    };
    let (root, path, disp) = located?;
    Ok(ShowTarget { root, path, disp, frag, range })
}

/// `okf show` with one target or several. With several, each target prints under its own
/// header, in the order given. A target that cannot be shown does not stop the others: its
/// place holds a "not shown" line with the reason, and the command fails at the end.
fn show_many(
    bundle_opt: &Option<PathBuf>,
    targets: &[String],
    all: bool,
    fence_untrusted: bool,
    no_fence: bool,
    out: &mut Vec<u8>,
) -> Result<()> {
    if let [one] = targets {
        let st = show_target(bundle_opt, one)?;
        let rec_root = st.root.clone();
        let rec_path = st.path.clone();
        show_one(st, all, false, fence_untrusted, no_fence, out)?;
        usage::record_shows(&rec_root, &[rec_path.as_str()]);
        return Ok(());
    }
    let mut failed = 0;
    let mut shown_by_bundle: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for t in targets {
        let mut part: Vec<u8> = Vec::new();
        match show_target(bundle_opt, t).and_then(|st| {
            let rec_root = st.root.clone();
            let rec_path = st.path.clone();
            show_one(st, all, true, fence_untrusted, no_fence, &mut part)?;
            Ok((rec_root, rec_path))
        }) {
            Ok((rec_root, rec_path)) => {
                out.extend_from_slice(&part);
                if let Some((_, rels)) = shown_by_bundle.iter_mut().find(|(r, _)| r == &rec_root) {
                    rels.push(rec_path);
                } else {
                    shown_by_bundle.push((rec_root, vec![rec_path]));
                }
            }
            Err(e) => {
                failed += 1;
                writeln!(out, "── {t}: not shown ──")?;
                writeln!(out, "{e:#}")?;
            }
        }
        if out.last().is_some_and(|b| *b != b'\n') {
            out.push(b'\n');
        }
    }
    for (rec_root, rels) in &shown_by_bundle {
        let refs: Vec<&str> = rels.iter().map(String::as_str).collect();
        usage::record_shows(rec_root, &refs);
    }
    if failed > 0 {
        bail!("{failed} of {} targets were not shown (see the lines marked \"not shown\")", targets.len());
    }
    Ok(())
}

/// A file with no #section and no range prints whole when it is this small; else its outline.
const SHOW_FILE_MAX_LINES: usize = 100;
const SHOW_FILE_MAX_CHARS: usize = 6000;

fn show_one(
    t: ShowTarget,
    all: bool,
    multi: bool,
    fence_untrusted: bool,
    no_fence: bool,
    out: &mut Vec<u8>,
) -> Result<()> {
    let should_fence = (bundle::is_raw_rel(&t.path) && !no_fence) || fence_untrusted;
    let rel_for_fence = t.path.clone();
    let mut inner = Vec::new();
    let out_buf: &mut Vec<u8> = if should_fence { &mut inner } else { out };
    let ShowTarget { root, path, disp, frag, range } = t;
    let text = bundle::read_file(&root, &path)?;
    let d = bundle::parse_doc(path.clone(), &text);
    let lines: Vec<&str> = text.lines().collect();
    if let Some((a, b)) = range {
        let n = lines.len();
        let from = a.max(1);
        if from > n {
            bail!("line {from} is past the end of {disp}, which has {n} lines");
        }
        let to = b.min(n);
        let body = &lines[from - 1..to];
        let chars: usize = body.iter().map(|l| l.len() + 1).sum();
        writeln!(out_buf, "── {disp} (lines {from}-{to} of {n}, ~{} tok) ──", chars / 4)?;
        for l in body {
            writeln!(out_buf, "{l}")?;
        }
    } else if let Some(f) = frag {
        let f = bundle::slugify(&f);
        let f_alnum: String = f.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let Some(si) = d
            .sections
            .iter()
            .position(|s| s.slug == f)
            .or_else(|| d.sections.iter().position(|s| s.slug.starts_with(&f)))
            .or_else(|| {
                (!f_alnum.is_empty())
                    .then(|| {
                        d.sections.iter().position(|s| {
                            let sa: String = s.slug.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                            sa == f_alnum || sa.starts_with(&f_alnum)
                        })
                    })
                    .flatten()
            })
        else {
            bail!("no section #{f} in {disp}. Its sections: okf show {disp}");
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
        writeln!(out_buf, "── {disp}#{} (lines {from}-{end} of {}, ~{} tok) ──", s.slug, lines.len(), chars / 4)?;
        if all || (body.len() <= SHOW_MAX_LINES && chars <= SHOW_MAX_CHARS) {
            for l in body {
                writeln!(out_buf, "{l}")?;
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
                writeln!(out_buf, "{l}")?;
                used += l.len() + 1;
                printed += 1;
            }
            if printed < own.len() {
                let next_line = from + printed;
                let rem_chars: usize = own[printed..].iter().map(|l| l.len() + 1).sum();
                writeln!(
                    out_buf,
                    "… lines {next_line}-{own_end} of {disp}#{} omitted (~{} tok) — okf show {disp}#{} --all returns them",
                    s.slug,
                    rem_chars / 4,
                    s.slug
                )?;
            }
            if !subs.is_empty() {
                writeln!(out_buf, "Subsections:")?;
                for o in &subs {
                    let n = o.end + 1 - o.start;
                    let c: usize = o.body.len() + o.headings.last().map(|h| h.len()).unwrap_or(0);
                    let indent = "  ".repeat(o.headings.len().saturating_sub(level));
                    writeln!(out_buf, "{indent}#{}  [{n} lines, ~{} tok]", o.slug, c / 4)?;
                }
            }
            writeln!(out_buf, "Read one: okf show {disp}#<subsection>   Whole section: okf show {disp}#{} --all", s.slug)?;
        }
    } else if all {
        // One target: the raw file, as before. Several: a header says where each file starts.
        if multi {
            writeln!(out_buf, "── {disp} ({} lines, ~{} tok) ──", lines.len(), text.len() / 4)?;
        }
        write!(out_buf, "{text}")?;
    } else if lines.len() <= SHOW_FILE_MAX_LINES && text.len() <= SHOW_FILE_MAX_CHARS {
        // A short file: its outline would cost a second call for almost every reader.
        writeln!(out_buf, "── {disp}: {} ({} lines, ~{} tok, whole file) ──", d.meta.title, lines.len(), text.len() / 4)?;
        write!(out_buf, "{text}")?;
    } else {
        writeln!(out_buf, "── {disp}: {} ({} lines, ~{} tok) ──", d.meta.title, lines.len(), text.len() / 4)?;
        if !d.meta.description.is_empty() {
            writeln!(out_buf, "{}", d.meta.description)?;
        }
        for s in &d.sections {
            if s.headings.is_empty() {
                continue;
            }
            let indent = "  ".repeat(s.headings.len().saturating_sub(1));
            let c = s.body.len() + s.headings.last().map(|h| h.len()).unwrap_or(0);
            writeln!(out_buf, "{indent}#{}  [{} lines, ~{} tok]", s.slug, s.end + 1 - s.start, c / 4)?;
        }
        writeln!(out_buf, "Read one: okf show {disp}#<section>   Whole file: okf show {disp} --all")?;
    }
    if should_fence {
        let rendered = String::from_utf8_lossy(&inner);
        let fenced = bundle::fence_untrusted_block(&rel_for_fence, &rendered);
        out.extend_from_slice(fenced.as_bytes());
    }
    Ok(())
}

/// The hits of one cached bundle: a parsed `--query`, else the query with its context, else
/// the phrasings merged. Uses OOV-only fuzzy/subword fallback (`okf find` only).
fn cached_hits(
    loaded: &cache::LoadedCache,
    queries: &[String],
    context: Option<&str>,
    spec: Option<&search::QuerySpec>,
    limit: usize,
) -> (Vec<search::Hit>, Vec<(String, Vec<String>)>) {
    match (spec, context) {
        (Some(s), _) => loaded.search_spec_fuzzy(s, limit, 2),
        (None, Some(_)) if queries.len() == 1 => loaded.search_with_context_fuzzy(&queries[0], context, limit, 2),
        _ => loaded.search_many_fuzzy(queries, limit, 2),
    }
}

/// `cached_hits` for a bundle indexed in memory.
fn index_hits(
    ix: &Index,
    b: &Bundle,
    queries: &[String],
    context: Option<&str>,
    spec: Option<&search::QuerySpec>,
    limit: usize,
) -> (Vec<search::Hit>, Vec<(String, Vec<String>)>) {
    match (spec, context) {
        (Some(s), _) => ix.search_spec_fuzzy(b, s, limit, 2),
        (None, Some(_)) if queries.len() == 1 => ix.search_with_context_fuzzy(b, &queries[0], context, limit, 2),
        _ => ix.search_many_fuzzy(b, queries, limit, 2),
    }
}

fn filter_unmatched(words: Vec<String>, approx: &[(String, Vec<String>)]) -> Vec<String> {
    if approx.is_empty() {
        return words;
    }
    let tok = search::Tokenizer::new();
    words
        .into_iter()
        .filter(|w| !tok.query_terms(w).iter().any(|t| approx.iter().any(|(qt, _)| qt == t)))
        .collect()
}

fn approx_note(approx: &[(String, Vec<String>)], out: &mut Vec<u8>) -> Result<()> {
    if !approx.is_empty() {
        let parts: Vec<String> = approx
            .iter()
            .map(|(q, ms)| format!("{q:?} -> {}", ms.join(", ")))
            .collect();
        writeln!(out, "Matched approx: {}", parts.join("; "))?;
    }
    Ok(())
}

/// Under a "No match" line of `okf find --query`: the filters, because one of them may be
/// what removed every hit. Prints nothing for a query with no filter.
fn no_match_filters(spec: Option<&search::QuerySpec>, out: &mut Vec<u8>) -> Result<()> {
    if let Some(s) = spec.filter(|s| !s.filters.is_empty()) {
        writeln!(out, "A hit must pass each filter: {}. Remove one to get more hits.", s.filters.join(" "))?;
    }
    Ok(())
}

/// `okf find` matched no concept: search log.md as --log does and print its matches under
/// one line that names where they come from. False when the log has no match either.
/// Human-readable output only; --json and `okf batch` never call it.
fn find_log_fallback(
    root: &std::path::Path,
    opts: LoadOpts,
    queries: &[String],
    spec: Option<&search::QuerySpec>,
    context: Option<&str>,
    limit: usize,
    out: &mut Vec<u8>,
) -> Result<bool> {
    let q = queries.join(" ");
    let b = load_with(root, opts)?;
    let mut build_qs = queries.to_vec();
    if let Some(c) = context {
        if !c.trim().is_empty() {
            build_qs.push(c.to_string());
        }
    }
    let ix = Index::build(&b, true, Some(&build_qs));
    let (hits, _) = index_hits(&ix, &b, queries, context, spec, limit);
    let hits: Vec<search::Hit> = hits.into_iter().filter(|h| b.docs[h.doc].is_log).collect();
    let Some(top) = hits.first() else {
        return Ok(false);
    };
    writeln!(out, "No match for {q:?} in concepts. From log.md (what --log searches):")?;
    for h in &hits {
        writeln!(out, "{}", hit_line(&ix, &b, h, &q, false))?;
    }
    let d = &b.docs[top.doc];
    let target = match d.sections.get(top.sec) {
        Some(s) if !s.slug.is_empty() => format!("{}#{}", d.rel, s.slug),
        _ => d.rel.clone(),
    };
    writeln!(out, "Read the best: okf show {target}   (bundle: {})", root.display())?;
    Ok(true)
}

/// Under the hits of `okf find`: the query words that no searched concept holds, so the
/// reader knows the ranking came from the other words. Prints nothing when every word matched.
fn unmatched_note(words: &[String], out: &mut Vec<u8>) -> Result<()> {
    if !words.is_empty() {
        let list: Vec<String> = words.iter().map(|w| format!("{w:?}")).collect();
        writeln!(out, "No concept contains: {}. The ranking used the other words.", list.join(", "))?;
    }
    Ok(())
}

fn status_suffix(m: &bundle::Meta) -> String {
    let mut s = if !m.superseded_by.is_empty() {
        format!("  [superseded -> {}]", m.superseded_by)
    } else if m.status.eq_ignore_ascii_case("superseded") {
        "  [superseded]".to_string()
    } else if m.status.eq_ignore_ascii_case("deprecated") {
        "  [deprecated]".to_string()
    } else {
        String::new()
    };
    if !m.is_superseded()
        && !m.status.eq_ignore_ascii_case("deprecated")
        && bundle::is_stale_after(&m.stale_after, &m.date, chrono::Utc::now())
    {
        s.push_str("  [stale]");
    }
    s
}

fn hit_line_cached(loaded: &cache::LoadedCache, docs: &mut std::collections::HashMap<usize, bundle::Doc>, h: &search::Hit, q: &str, fence: bool) -> String {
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
    let is_raw = bundle::is_raw_rel(&d.rel);
    let snip = if !snip.is_empty() && (fence || is_raw) {
        bundle::fence_untrusted(&d.rel, &snip)
    } else {
        snip
    };
    let title = if fence || is_raw {
        d.meta.title.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    } else {
        d.meta.title.clone()
    };
    let suf = status_suffix(&d.meta);
    format!("{target}  [{size} lines, ~{tok} tok]  {title}{suf}\n    {snip}")
}

fn hit_line(ix: &Index, b: &Bundle, h: &search::Hit, q: &str, fence: bool) -> String {
    let d = &b.docs[h.doc];
    let s = d.sections.get(h.sec);
    let target = match s {
        Some(s) if !s.slug.is_empty() => format!("{}#{}", d.rel, s.slug),
        _ => d.rel.clone(),
    };
    let size = s.map(|s| s.end + 1 - s.start).unwrap_or(d.lines);
    let tok = s.map(|s| s.body.len() / 4).unwrap_or(d.meta.description.len() / 4);
    let snip = search::snippet(ix, d, s, q, 150);
    let is_raw = bundle::is_raw_rel(&d.rel);
    let snip = if !snip.is_empty() && (fence || is_raw) {
        bundle::fence_untrusted(&d.rel, &snip)
    } else {
        snip
    };
    let title = if fence || is_raw {
        d.meta.title.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    } else {
        d.meta.title.clone()
    };
    let suf = status_suffix(&d.meta);
    format!("{target}  [{size} lines, ~{tok} tok]  {title}{suf}\n    {snip}")
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let part = cli.part.unwrap_or(1).max(1);
    let raw = matches!(cli.cmd, Cmd::Find { json: true, .. } | Cmd::Changed { json: true, .. } | Cmd::Stale { json: true, .. } | Cmd::Stale { files: true, .. } | Cmd::Gate { json: true, .. } | Cmd::Config { json: true, cmd: None } | Cmd::Graph { json: true, .. } | Cmd::Verify { json: true, .. } | Cmd::Correct { json: true, .. } | Cmd::Sanitize { json: true, .. } | Cmd::Dedup { json: true, .. })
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

/// A search set from okf.config.toml, for `find_multi_bundle`.
struct FindScope<'a> {
    /// Canonical root of the cwd's own bundle, when it is in the set.
    own: Option<&'a std::path::Path>,
    context: Option<&'a str>,
}

/// Search several bundles and merge by size-normalised score. `scope` is None for the
/// built-in paths (--workspace, --all-bundles, the down-scan), which stay as they were.
/// With a scope, each bundle is read through its on-disk cache, the own bundle wins a
/// tie, and its hits print as in a single-bundle search (no label, plain `okf show`).
fn find_multi_bundle(
    bundles: &[PathBuf],
    queries: &[String],
    spec: Option<&search::QuerySpec>,
    limit: usize,
    log: bool,
    json: bool,
    all: bool,
    scope: Option<&FindScope>,
    fence_untrusted: bool,
    out: &mut Vec<u8>,
) -> Result<()> {
    use rayon::prelude::*;
    let q = queries.join(" ");
    let q_low = q.to_lowercase();
    let tok0 = search::Tokenizer::new();
    let q_terms = tok0.query_terms(&q);
    let opts = LoadOpts { ignore: !all, count_ignored: false };

    struct MultiHit {
        own: bool,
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

    // Per bundle: its hits, unmatched query words, and approx matches (None when it did not load).
    let per_bundle: Vec<(Vec<MultiHit>, Option<Vec<String>>, Vec<(String, Vec<String>)>)> = bundles
        .par_iter()
        .map(|root| {
            let label = config::label(root);
            let own = scope.is_some_and(|s| s.own == Some(root.as_path()));
            let prefix = if own { String::new() } else { format!("[{label}] ") };
            let label_low = label.to_lowercase();
            let label_clean = label_low.trim_start_matches('.');
            let label_terms = search::Tokenizer::new().tokens_base(label_clean);
            let name_match = (!label_clean.is_empty() && label_clean.len() >= 3 && q_low.contains(label_clean))
                || (!label_terms.is_empty() && label_terms.iter().all(|lt| q_terms.contains(lt)));
            let bundle_mult = if name_match { 2.5 } else { 1.0 };

            if let (Some(sc), true) = (scope, cache::cache_enabled()) {
                let search = |loaded: &cache::LoadedCache| cached_hits(loaded, queries, sc.context, spec, limit);
                let Ok(mut loaded) = cache::LoadedCache::open_or_build(root, opts, log) else {
                    return (Vec::new(), None, Vec::new());
                };
                let (mut hits, mut approx) = search(&loaded);
                if !loaded.verify_shown(&hits, &[]) {
                    let Ok(again) = cache::LoadedCache::open_or_build(root, opts, log) else {
                        return (Vec::new(), None, Vec::new());
                    };
                    loaded = again;
                    (hits, approx) = search(&loaded);
                }
                let size_norm = (loaded.entry_count() as f32).ln().max(2.0);
                let mut hydrated: std::collections::HashMap<usize, bundle::Doc> = std::collections::HashMap::new();
                let unmatched = loaded.unmatched_words(&q);
                let mh: Vec<MultiHit> = hits
                    .into_iter()
                    .map(|h| {
                        let line_text = format!("{prefix}{}", hit_line_cached(&loaded, &mut hydrated, &h, &q, fence_untrusted));
                        let d = &hydrated[&h.doc];
                        let s = d.sections.get(h.sec);
                        MultiHit {
                            own,
                            bundle: root.clone(),
                            label: label.clone(),
                            rel: d.rel.clone(),
                            slug: s.map(|x| x.slug.clone()).unwrap_or_default(),
                            title: d.meta.title.clone(),
                            lines: s.map(|x| [x.start, x.end]),
                            score: h.score,
                            norm_score: (h.score / size_norm) * bundle_mult,
                            line_text,
                        }
                    })
                    .collect();
                return (mh, Some(unmatched), approx);
            }

            let Ok(b) = load_with(root, opts) else {
                return (Vec::new(), None, Vec::new());
            };
            let mut ix = Index::build(&b, log, Some(queries));
            if !ix.unmatched_words(&q).is_empty() {
                ix = Index::build(&b, log, None);
            }
            let (hits, approx) = index_hits(&ix, &b, queries, None, spec, limit);
            let size_norm = (ix.n_entries() as f32).ln().max(2.0);
            let unmatched = ix.unmatched_words(&q);
            let mh: Vec<MultiHit> = hits.into_iter()
                .map(|h| {
                    let d = &b.docs[h.doc];
                    let s = d.sections.get(h.sec);
                    let slug = s.map(|x| x.slug.clone()).unwrap_or_default();
                    let lines = s.map(|x| [x.start, x.end]);
                    let line_text = format!("{prefix}{}", hit_line(&ix, &b, &h, &q, fence_untrusted));
                    MultiHit {
                        own,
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
                .collect();
            (mh, Some(unmatched), approx)
        })
        .collect();

    // A word is unmatched when no loaded bundle holds it.
    let mut unmatched: Option<Vec<String>> = None;
    for u in per_bundle.iter().filter_map(|(_, u, _)| u.as_ref()) {
        unmatched = Some(match unmatched {
            None => u.clone(),
            Some(prev) => prev.into_iter().filter(|w| u.contains(w)).collect(),
        });
    }
    let mut all_approx: Vec<(String, Vec<String>)> = Vec::new();
    for (_, _, ba) in &per_bundle {
        for (qt, ms) in ba {
            if let Some((_, existing)) = all_approx.iter_mut().find(|(x, _)| x == qt) {
                for m in ms {
                    if !existing.contains(m) {
                        existing.push(m.clone());
                    }
                }
            } else {
                all_approx.push((qt.clone(), ms.clone()));
            }
        }
    }
    let mut all_hits: Vec<MultiHit> = per_bundle.into_iter().flat_map(|(h, _, _)| h).collect();
    all_hits.sort_by(|a, b| {
        b.norm_score
            .partial_cmp(&a.norm_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.own.cmp(&a.own))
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
        no_match_filters(spec, out)?;
    } else {
        for h in &shown {
            writeln!(out, "{}", h.line_text)?;
        }
        approx_note(&all_approx, out)?;
        unmatched_note(&filter_unmatched(unmatched.unwrap_or_default(), &all_approx), out)?;
        let top = &shown[0];
        let target = if !top.slug.is_empty() {
            format!("{}#{}", top.rel, top.slug)
        } else {
            top.rel.clone()
        };
        if top.own {
            writeln!(out, "Read the best: okf show {target}   ({} bundles searched)", bundles.len())?;
        } else {
            writeln!(
                out,
                "Read the best: okf --bundle {} show {target}   ({} bundles searched)",
                top.bundle.display(),
                bundles.len()
            )?;
        }
        if scope.is_some() {
            // The other bundles in the list: where each one is, so their hits can be read too.
            let mut named: Vec<&PathBuf> = vec![&top.bundle];
            for h in shown.iter().filter(|h| !h.own) {
                if !named.contains(&&h.bundle) {
                    named.push(&h.bundle);
                    writeln!(out, "[{}] is okf --bundle {} show <path#section>", h.label, h.bundle.display())?;
                }
            }
        }
    }
    Ok(())
}

fn run(cli: Cli, out: &mut Vec<u8>) -> Result<()> {
    bundle::set_symlink_guard(config::symlink_guard());
    match cli.cmd {
        Cmd::Validate { dir, strict, max_warnings, migrate, fix_log_order, fix_timelines, portable_links, json } => {
            let opts = validate::Opts { strict, max_warnings, migrate, fix_log_order, fix_timelines, portable_links, json };
            std::process::exit(validate::run(&dir, &opts)?);
        }
        Cmd::Init { target, title, force, templates } => {
            std::process::exit(init::init(&target, title.as_deref(), force, templates.as_deref())?);
        }
        Cmd::Template { name, templates } => {
            std::process::exit(init::template(&name, templates.as_deref())?);
        }
        Cmd::MergeDriver { base, ours, theirs, mode, path, setup_hint } => {
            if setup_hint {
                return merge::print_setup_hint(out);
            }
            let (Some(b), Some(o), Some(t)) = (base, ours, theirs) else {
                bail!("okf merge-driver requires <BASE> <OURS> <THEIRS> (or --setup-hint)");
            };
            let code = merge::run(&b, &o, &t, mode, path.as_deref())?;
            if code != 0 {
                std::process::exit(code);
            }
            return Ok(());
        }
        Cmd::Batch => return batch(),
        Cmd::Hook { cmd } => {
            hook::run(cmd)?;
            return Ok(());
        }
        Cmd::Spec { section, license } => return spec::run(section.as_deref(), license, out),
        Cmd::Guide { topic } => return guide::run(topic.as_deref(), out),
        Cmd::Config { json, cmd } => {
            if cli.bundle.is_some() {
                bail!("okf config takes no --bundle: it reports what okf find and the prompt hook search from the working directory");
            }
            let cwd = std::env::current_dir()?;
            if let Some(sub) = cmd {
                if json {
                    bail!("--json is only for `okf config`, not `okf config init`");
                }
                return config::init(&sub, &cwd, out);
            }
            let scope = config::resolve(&cwd);
            let errors = config::report(&scope, json, out)?;
            if errors > 0 {
                bail!("{}: {errors} error{} (listed above)", config::FILE_NAME, if errors == 1 { "" } else { "s" });
            }
            return Ok(());
        }
        Cmd::Log { none, cmd } => {
            if let Some(reason) = none {
                let root = bundle_root(&cli.bundle)?;
                return log::record_none(&root, &reason);
            }
            let Some(sub) = cmd else {
                bail!("log requires a subcommand (tail, grep, add) or --none \"<reason>\"");
            };
            let pos_bundle = match &sub {
                log::LogCmd::Add { args, .. } if args.len() == 2 && cli.bundle.is_none() => {
                    Some(PathBuf::from(&args[0]))
                }
                _ => None,
            };
            let root = bundle_root(&pos_bundle.or(cli.bundle))?;
            return log::run(&root, sub);
        }
        Cmd::Index { check, adopt, bundle_pos } => {
            let root = bundle_root(&cli.bundle.or(bundle_pos))?;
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
        Cmd::Find { query, expr, limit, context, workspace, all_bundles, log, json, all, expand, check_duplicate, fence_untrusted, include_raw } => {
            if check_duplicate {
                let root = bundle_root(&cli.bundle)?;
                let q = query.join(" ");
                let opts = LoadOpts { ignore: !all, count_ignored: false };
                let b = load_with(&root, opts)?;
                let ix = Index::build(&b, false, None);
                let rep = search::check_duplicate(&b, &ix, &q, limit);
                if json {
                    let v = serde_json::json!({
                        "query": rep.query,
                        "create_safety": rep.create_safety,
                        "matches": rep.matches.iter().map(|m| serde_json::json!({
                            "path": m.path,
                            "title": m.title,
                            "similarity": m.similarity,
                            "bm25_score": m.bm25_score,
                            "reason": m.reason,
                        })).collect::<Vec<_>>(),
                    });
                    writeln!(out, "{}", serde_json::to_string_pretty(&v)?)?;
                } else {
                    writeln!(out, "create_safety: {}  (query: {:?})", rep.create_safety, rep.query)?;
                    for m in &rep.matches {
                        writeln!(out, "  {}  [sim={:.2}, bm25={:.2}]  {} — {}", m.path, m.similarity, m.bm25_score, m.title, m.reason)?;
                    }
                    if rep.matches.is_empty() {
                        writeln!(out, "  no similar concepts found")?;
                    }
                }
                return Ok(());
            }
            if expand {
                let spec = match &expr {
                    Some(e) => Some(
                        search::QuerySpec::parse(&search::Tokenizer::new(), e)
                            .map_err(|msg| anyhow::anyhow!("bad --query {e:?}: {msg}. See: okf find --help"))?,
                    ),
                    None => None,
                };
                let spec = spec.as_ref();
                let queries: Vec<String> = if let Some(s) = spec {
                    vec![s.text.clone()]
                } else if query.len() > 1 && query.iter().any(|a| a.trim().contains(' ')) {
                    query.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
                } else {
                    vec![query.join(" ")]
                };
                let root = bundle_root(&cli.bundle)?;
                let q = queries.join(" ");
                let opts = LoadOpts { ignore: !all, count_ignored: false };
                let b = load_with(&root, opts)?;
                let ix = Index::build(&b, log, None);
                let (base_hits, approx) = index_hits(&ix, &b, &queries, context.as_deref(), spec, limit.max(20));
                let raw_in_base = if include_raw {
                    0
                } else {
                    base_hits.iter().filter(|h| bundle::is_raw_rel(&b.docs[h.doc].rel)).count()
                };
                let (raw_expanded, alerts) =
                    search::expand_hits_epistemic_with_opts(&b, &base_hits, limit.max(20), 2, include_raw);
                let (expanded, skipped_raw) =
                    search::filter_expanded_hits(&b, raw_expanded, &q, spec, include_raw, limit);
                let skipped_raw = skipped_raw.max(raw_in_base);
                let now_utc = chrono::Utc::now();
                if json {
                    let hits_json: Vec<_> = expanded
                        .iter()
                        .map(|eh| {
                            let d = &b.docs[eh.hit.doc];
                            let s = d.sections.get(eh.hit.sec);
                            let stale = !d.meta.is_superseded()
                                && !d.meta.status.eq_ignore_ascii_case("deprecated")
                                && bundle::is_stale_after(&d.meta.stale_after, &d.meta.date, now_utc);
                            serde_json::json!({
                                "path": d.rel,
                                "section": s.map(|s| s.slug.clone()),
                                "score": eh.hit.score,
                                "base_score": eh.base_score,
                                "graph_boost": eh.graph_boost,
                                "graph_expanded": eh.graph_expanded,
                                "via_edges": eh.via_edges.iter().map(|e| serde_json::json!({
                                    "from": e.from, "type": e.kind, "direction": e.direction
                                })).collect::<Vec<_>>(),
                                "lines": s.map(|s| [s.start, s.end]),
                                "title": d.meta.title,
                                "trust_tier": d.meta.trust_tier.as_str(),
                                "stale": stale,
                                "status": d.meta.status,
                                "superseded_by": d.meta.superseded_by,
                            })
                        })
                        .collect();
                    let alerts_json: Vec<_> = alerts
                        .iter()
                        .map(|a| serde_json::json!({"type": a.kind, "source": a.source, "target": a.target}))
                        .collect();
                    writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({
                        "hits": hits_json,
                        "epistemic_alerts": alerts_json,
                    }))?)?;
                } else if expanded.is_empty() {
                    if skipped_raw > 0 {
                        writeln!(out, "No compiled concept matched; found {skipped_raw} match(es) in raw/ (pass --include-raw to inspect).")?;
                    } else {
                        writeln!(out, "No match for {q:?} in {}. Try other words, or: okf wake", root.display())?;
                        no_match_filters(spec, out)?;
                    }
                } else {
                    for eh in &expanded {
                        let line = hit_line(&ix, &b, &eh.hit, &q, fence_untrusted);
                        if eh.graph_expanded || eh.graph_boost > 0.0 {
                            let via = eh
                                .via_edges
                                .first()
                                .map(|e| format!("  [+graph via {} from {}]", e.kind, e.from))
                                .unwrap_or_default();
                            if let Some((head, tail)) = line.split_once('\n') {
                                writeln!(out, "{head}{via}\n{tail}")?;
                            } else {
                                writeln!(out, "{line}{via}")?;
                            }
                        } else {
                            writeln!(out, "{line}")?;
                        }
                    }
                    if !alerts.is_empty() {
                        writeln!(out, "Epistemic alerts:")?;
                        for a in &alerts {
                            writeln!(out, "  [{}] {} -> {}", a.kind, a.source, a.target)?;
                        }
                    }
                    approx_note(&approx, out)?;
                    unmatched_note(&filter_unmatched(ix.unmatched_words(&q), &approx), out)?;
                    let top = &expanded[0].hit;
                    let d = &b.docs[top.doc];
                    let target = match d.sections.get(top.sec) {
                        Some(s) if !s.slug.is_empty() => format!("{}#{}", d.rel, s.slug),
                        _ => d.rel.clone(),
                    };
                    writeln!(out, "Read the best: okf show {target}   (bundle: {})", root.display())?;
                }
                return Ok(());
            }
            let spec = match &expr {
                Some(e) => Some(
                    search::QuerySpec::parse(&search::Tokenizer::new(), e)
                        .map_err(|msg| anyhow::anyhow!("bad --query {e:?}: {msg}. See: okf find --help"))?,
                ),
                None => None,
            };
            let spec = spec.as_ref();
            let queries: Vec<String> = if let Some(s) = spec {
                vec![s.text.clone()]
            } else if query.len() > 1 && query.iter().any(|a| a.trim().contains(' ')) {
                query.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
            } else {
                vec![query.join(" ")]
            };
            if cli.bundle.is_none() {
                let cwd = std::env::current_dir()?;
                let multi_bundles = if let Some(ws) = &workspace {
                    Some(bundle::discover_below(ws, 4))
                } else if all_bundles {
                    Some(bundle::discover_workspace_bundles(&cwd))
                } else {
                    // okf.config.toml decides the search set. A broken file is reported and
                    // counts as absent; with no config the built-in rule below is unchanged.
                    let scope = config::resolve(&cwd);
                    scope.warn();
                    if scope.has_extra() {
                        let fs = FindScope { own: scope.own_root(), context: context.as_deref() };
                        return find_multi_bundle(&scope.roots(), &queries, spec, limit, log, json, all, Some(&fs), fence_untrusted, out);
                    }
                    if scope.configured || scope.own.is_some() {
                        // The own bundle alone, or no bundle at all: the single-bundle path.
                        None
                    } else {
                        let below = bundle::discover_below(&cwd, config::LEGACY_SCAN_DEPTH);
                        if !below.is_empty() { Some(below) } else { None }
                    }
                };
                if let Some(bundles) = multi_bundles {
                    if bundles.is_empty() {
                        bail!("no .okf/ bundles found under {}", cwd.display());
                    }
                    return find_multi_bundle(&bundles, &queries, spec, limit, log, json, all, None, fence_untrusted, out);
                }
            }
            let root = bundle_root(&cli.bundle)?;
            let q = queries.join(" ");
            let opts = LoadOpts { ignore: !all, count_ignored: false };
            let now_utc = chrono::Utc::now();
            if cache::cache_enabled() {
                let mut loaded = cache::LoadedCache::open_or_build(&root, opts, log)?;
                let fetch_n = limit.max(20);
                let (mut raw_hits, mut approx) = cached_hits(&loaded, &queries, context.as_deref(), spec, fetch_n);
                let filter_hits = |lc: &cache::LoadedCache, list: Vec<search::Hit>| -> (Vec<search::Hit>, usize) {
                    let mut out_h = Vec::new();
                    let mut skipped = 0usize;
                    for mut h in list {
                        let is_raw = bundle::is_raw_rel(lc.doc_rel(h.doc));
                        if is_raw && !include_raw {
                            skipped += 1;
                            continue;
                        }
                        if is_raw && include_raw {
                            h.score *= search::RAW_PENALTY;
                        }
                        out_h.push(h);
                    }
                    if include_raw {
                        out_h.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
                    }
                    out_h.truncate(limit);
                    (out_h, skipped)
                };
                let (mut hits, mut skipped_raw) = filter_hits(&loaded, raw_hits);
                let mut rel = loaded.related(&hits, 3, 3);
                if !loaded.verify_shown(&hits, &rel) {
                    loaded = cache::LoadedCache::open_or_build(&root, opts, log)?;
                    (raw_hits, approx) = cached_hits(&loaded, &queries, context.as_deref(), spec, fetch_n);
                    (hits, skipped_raw) = filter_hits(&loaded, raw_hits);
                    rel = loaded.related(&hits, 3, 3);
                }
                if json {
                    let v: Vec<_> = hits
                        .iter()
                        .map(|h| {
                            let dm = loaded.doc_meta(h.doc);
                            let s = dm.sections.get(h.sec);
                            let stale = !dm.meta.is_superseded()
                                && !dm.meta.status.eq_ignore_ascii_case("deprecated")
                                && bundle::is_stale_after(&dm.meta.stale_after, &dm.meta.date, now_utc);
                            serde_json::json!({
                                "path": loaded.doc_rel(h.doc),
                                "section": s.map(|s| s.slug.clone()),
                                "score": h.score,
                                "lines": s.map(|s| [s.start, s.end]),
                                "title": dm.meta.title,
                                "trust_tier": dm.meta.trust_tier.as_str(),
                                "stale": stale,
                                "status": dm.meta.status,
                                "superseded_by": dm.meta.superseded_by,
                            })
                        })
                        .collect();
                    writeln!(out, "{}", serde_json::to_string(&v)?)?;
                } else if hits.is_empty() {
                    if skipped_raw > 0 {
                        writeln!(out, "No compiled concept matched; found {skipped_raw} match(es) in raw/ (pass --include-raw to inspect).")?;
                    } else if log || !find_log_fallback(&root, opts, &queries, spec, context.as_deref(), limit, out)? {
                        writeln!(out, "No match for {q:?} in {}. Try other words, or: okf wake", root.display())?;
                        no_match_filters(spec, out)?;
                    }
                } else {
                    let mut hydrated: std::collections::HashMap<usize, bundle::Doc> = std::collections::HashMap::new();
                    for h in &hits {
                        writeln!(out, "{}", hit_line_cached(&loaded, &mut hydrated, h, &q, fence_untrusted))?;
                    }
                    if !rel.is_empty() {
                        writeln!(out, "Check before changing these (linked decisions and architecture):")?;
                        for d in rel {
                            let dm = loaded.doc_meta(d);
                            writeln!(out, "  {}  {}", loaded.doc_rel(d), dm.meta.title)?;
                        }
                    }
                    approx_note(&approx, out)?;
                    unmatched_note(&filter_unmatched(loaded.unmatched_words(&q), &approx), out)?;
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
                let mut ix = Index::build(&b, log, Some(&build_qs));
                if !ix.unmatched_words(&q).is_empty() {
                    ix = Index::build(&b, log, None);
                }
                let (raw_hits, approx) = index_hits(&ix, &b, &queries, context.as_deref(), spec, limit.max(20));
                let mut hits = Vec::new();
                let mut skipped_raw = 0usize;
                for mut h in raw_hits {
                    let is_raw = bundle::is_raw_rel(&b.docs[h.doc].rel);
                    if is_raw && !include_raw {
                        skipped_raw += 1;
                        continue;
                    }
                    if is_raw && include_raw {
                        h.score *= search::RAW_PENALTY;
                    }
                    hits.push(h);
                }
                if include_raw {
                    hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
                }
                hits.truncate(limit);
                if json {
                    let v: Vec<_> = hits
                        .iter()
                        .map(|h| {
                            let d = &b.docs[h.doc];
                            let s = d.sections.get(h.sec);
                            let stale = !d.meta.is_superseded()
                                && !d.meta.status.eq_ignore_ascii_case("deprecated")
                                && bundle::is_stale_after(&d.meta.stale_after, &d.meta.date, now_utc);
                            serde_json::json!({
                                "path": d.rel,
                                "section": s.map(|s| s.slug.clone()),
                                "score": h.score,
                                "lines": s.map(|s| [s.start, s.end]),
                                "title": d.meta.title,
                                "trust_tier": d.meta.trust_tier.as_str(),
                                "stale": stale,
                                "status": d.meta.status,
                                "superseded_by": d.meta.superseded_by,
                            })
                        })
                        .collect();
                    writeln!(out, "{}", serde_json::to_string(&v)?)?;
                } else if hits.is_empty() {
                    if skipped_raw > 0 {
                        writeln!(out, "No compiled concept matched; found {skipped_raw} match(es) in raw/ (pass --include-raw to inspect).")?;
                    } else if log || !find_log_fallback(&root, opts, &queries, spec, context.as_deref(), limit, out)? {
                        writeln!(out, "No match for {q:?} in {}. Try other words, or: okf wake", root.display())?;
                        no_match_filters(spec, out)?;
                    }
                } else {
                    for h in &hits {
                        writeln!(out, "{}", hit_line(&ix, &b, h, &q, fence_untrusted))?;
                    }
                    let rel = ix.related(&b, &hits, 3, 3);
                    if !rel.is_empty() {
                        writeln!(out, "Check before changing these (linked decisions and architecture):")?;
                        for d in rel {
                            let d = &b.docs[d];
                            writeln!(out, "  {}  {}", d.rel, d.meta.title)?;
                        }
                    }
                    approx_note(&approx, out)?;
                    unmatched_note(&filter_unmatched(ix.unmatched_words(&q), &approx), out)?;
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
    if let Cmd::Show { target, all, fence_untrusted, no_fence } = &cli.cmd {
        return show_many(&cli.bundle, target, *all, *fence_untrusted, *no_fence, out);
    }
    match &cli.cmd {
        Cmd::Install { yes, check, harness, no_ccp, no_stop, force } => {
            return install::run(&install::Opts { yes: *yes, check: *check, uninstall: false, no_ccp: *no_ccp, no_stop: *no_stop, force: *force, harness: harness.clone() }, out);
        }
        Cmd::Uninstall { yes, harness, no_ccp, no_stop, force } => {
            return install::run(&install::Opts { yes: *yes, check: false, uninstall: true, no_ccp: *no_ccp, no_stop: *no_stop, force: *force, harness: harness.clone() }, out);
        }
        _ => {}
    }
    if matches!(cli.cmd, Cmd::Changed { .. } | Cmd::Stale { .. }) {
        // The same set as okf find: --bundle, else the configured set, else the own
        // bundle, else the bundles below the cwd.
        let own: Option<PathBuf>;
        let bundles: Vec<(PathBuf, String, String)> = if cli.bundle.is_some() {
            let root = bundle_root(&cli.bundle)?;
            own = Some(root.clone());
            vec![(root.clone(), config::label(&root), "bundle".to_string())]
        } else {
            let cwd = std::env::current_dir()?;
            let scope = config::resolve(&cwd);
            scope.warn();
            own = scope.own_root().map(|p| p.to_path_buf()).or_else(|| scope.own.clone());
            if scope.configured && !scope.members.is_empty() {
                scope.members.iter().map(|m| (m.root.clone(), config::label(&m.root), m.reason.as_str().to_string())).collect()
            } else if let Some(o) = &own {
                vec![(o.clone(), config::label(o), "own".to_string())]
            } else {
                let below = bundle::discover_below(&cwd, config::LEGACY_SCAN_DEPTH);
                if below.is_empty() {
                    bail!("no .okf/ bundle here or below {}: pass --bundle <dir>", cwd.display());
                }
                below.into_iter().map(|r| { let l = config::label(&r); (r, l, "scan".to_string()) }).collect()
            }
        };
        let Cmd::Changed { since, until, json } = &cli.cmd else {
            let Cmd::Stale { json, check, files, drift } = cli.cmd else { unreachable!() };
            if files {
                return stale::files(&bundles, out);
            }
            return stale::run(&bundles, json, check, drift, out);
        };
        let since = changes::parse_when(since, false)?;
        let until = match until {
            Some(u) => changes::parse_when(u, true)?,
            None => chrono::Local::now().timestamp(),
        };
        return changes::run(&bundles, own.as_deref(), since, until, *json, out);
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
        Cmd::Show { .. } => unreachable!(),
        Cmd::Changed { .. } | Cmd::Stale { .. } => unreachable!(),
        Cmd::Install { .. } | Cmd::Uninstall { .. } => unreachable!(),
        Cmd::Graph { mentions, json, html, all } => {
            let opts = LoadOpts { ignore: !all, count_ignored: false };
            let b = load_with(&root, opts)?;
            let audit = graph::audit(&b, mentions);
            if let Some(html_path) = html {
                let title = config::label(&root);
                let content = graph::render_html(&audit, &title);
                if let Some(parent) = html_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    std::fs::create_dir_all(parent)?;
                }
                let tmp = html_path.with_extension("html.tmp");
                std::fs::write(&tmp, &content)?;
                if let Err(e) = std::fs::rename(&tmp, &html_path) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(e.into());
                }
                let concepts = audit.nodes.iter().filter(|n| !n.is_index).count();
                writeln!(
                    out,
                    "Wrote {} ({concepts} concepts, {} edges, {} bytes)",
                    html_path.display(),
                    audit.edges.len(),
                    content.len()
                )?;
            } else if json {
                graph::render_json(&audit, out)?;
            } else {
                graph::render_text(&audit, out)?;
            }
        }
        Cmd::Verify { path, by, json } => {
            correct::verify_note(&root, &path, by.as_deref(), json, out)?;
        }
        Cmd::Correct { fact, stale_claim, replacement, source, by, apply, all_matches, plan, apply_plan, json } => {
            let opts = correct::CorrectOpts {
                bundle_root: root,
                fact: fact.unwrap_or_default(),
                old_claim: stale_claim.unwrap_or_default(),
                new_claim: replacement.unwrap_or_default(),
                source: source.unwrap_or_default(),
                by,
                apply,
                all_matches,
                plan_out: plan,
                apply_plan,
                as_json: json,
            };
            let code = correct::correct_fact(&opts, out)?;
            if code != 0 {
                write!(std::io::stdout(), "{}", String::from_utf8_lossy(out))?;
                std::process::exit(code);
            }
        }
        Cmd::Dedup { out: out_manifest, apply, deprecate: _, delete, cross_type, json } => {
            let opts = dedup::DedupOpts {
                bundle_root: root,
                out_manifest,
                apply_manifest: apply,
                delete,
                cross_type,
                as_json: json,
            };
            let code = dedup::run(&opts, out)?;
            if code != 0 {
                write!(std::io::stdout(), "{}", String::from_utf8_lossy(out))?;
                std::process::exit(code);
            }
        }
        Cmd::Sanitize { strict, json, all } => {
            let code = sanitize::run(&root, strict, json, all, out)?;
            if code != 0 {
                write!(std::io::stdout(), "{}", String::from_utf8_lossy(out))?;
                std::process::exit(code);
            }
        }
        Cmd::MergeDriver { .. } => unreachable!(),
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
        Cmd::Hook { .. } | Cmd::Spec { .. } | Cmd::Guide { .. } | Cmd::Config { .. } => unreachable!(),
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
                text.push_str(&hit_line_cached(loaded, &mut hydrated, h, q, false));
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
            text.push_str(&hit_line(ix, b, h, q, false));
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
