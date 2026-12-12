---
type: Reference
title: Getting started with okf tool
description: What the okf tool is, its commands, how to build and test it, and where its knowledge lives.
tags: [getting-started, cli]
status: draft
generated: { by: claude-code/claude-opus-5-5, at: 2026-11-27T06:30:00+07:00 }
---

# What it is

`okf` reads an OKF bundle cheaply. Agents used to browse a bundle with `ls`, `cat` and `grep`: they read whole files, read the same file again in the same session, and read all of `log.md` to add one line. `okf` answers the same needs with less output (see [the replay results](/results/2026-11-27-transcript-replay.md)).

It reads only the bundle. It runs no daemon, calls no model, and writes no index: each command loads the bundle from disk, which takes 10 to 20 ms on a normal bundle and about 90 ms for `find` on a bundle with 2,388 files. Reading, parsing and indexing run on all cores (rayon); the ranking is the same as a serial run.

# Commands

| Command | Does |
|---|---|
| `okf wake [--lines N]` | The bundle map in a fixed line budget: one line per concept (`file — description`); big folders show their most recently logged concepts and a count of the rest; the newest log dates. |
| `okf find <words or a\|b pattern> [-n N] [--log] [--json]` (`--json`: hits only) | Ranked sections, at most 2 per file, each with its size and one matching line, then the linked decisions and architecture to check before changing them. When no concept matches, it searches `log.md` as `--log` does and prints those entries under one line that says they come from `log.md` (not with `--json`, not in `okf batch`). When a query word is in no concept, one line under the hits names it. See [ranking](/design/ranking.md). |
| `okf find --query '<query>'` | One query string with weights and filters, in place of the words: `word^3` (counts 3 times; `word^` alone is 2.5), `+word` (a hit must hold it), `-word` (a hit must not hold it), `"a b"` (a hit must hold the phrase), `-"a b"`. A syntax error is an error that says how to write the item. Not with `--context`. See [ranking](/design/ranking.md#query-syntax). |
| `okf find ... --all-bundles` | Search every bundle of the enclosing workspace. |
| `okf config [--json]` / `okf config init [--yes] [--user]` | Check `okf.config.toml` (the user file and the nearest project file) and print, for the working directory, the files read, each bundle `okf find` and the prompt hook search with its reason (`own`, `child`, `also`, `always`), and every rejected entry. Exit 1 on any error. `init` previews (and with `--yes` writes) `okf.config.toml` for a monorepo, workspace, or user config (`--user`). See [the decision](/decisions/2026-12-01-search-scope-config.md). |
| `okf show <path>` | The whole file when it is short (up to 100 lines and 6,000 characters), under a header that says `whole file`. Else its outline: its sections and their sizes. |
| `okf show <path#section>` | One section, with its subsections. |
| `okf show <path> --all` | The whole file. |
| `okf show <target> <target> ...` | Several targets in one call, each under its own header, in the order given. A target that cannot be shown prints a `not shown` line with the reason, the others still print, and the exit code is 1. With `--all` each file gets a header. |
| `okf show <path>:<from>-<to>` | That line range, 1-based and inclusive, under a header with the file and `lines A-B of N`. The end is clamped to the file; a bad range is an error. |
| `okf show <filesystem path>` | A path that runs through a `.okf/` folder (absolute, `~/`, or relative to the working directory) names its own bundle, so a file in another bundle needs no `--bundle`. `#section` and `:from-to` work on it. An explicit `--bundle` wins. |
| `okf links <path>` | Links out of a concept and into it. |
| `okf changed [--since T] [--until T] [--json]` | What changed since a time (default `24h`) in every bundle `okf find` searches here: an overview line, then per bundle the files added, changed and removed, the sections that changed with their line counts, and the `log.md` entries of the window. `T` is `90min`, `8h`, `2d`, `1w`, `today`, `yesterday`, a date or a date with a time. From okf's own journal, so no git is needed; for the time before the journal began, a bundle in git is read from its commits and uncommitted edits. See [the decision](/decisions/2026-12-02-change-journal.md). |
| `okf stale [--check] [--json] [--files]` | Code that changed after the knowledge that describes it, in every bundle `okf find` searches here. It reads every file of the folder that holds `.okf/` and follows `.gitignore`. A file a concept names (`covers:` or `resource:`) is compared with that concept; any other file with the newest change of the bundle. Times come from git commits when git tracks the file, else from the file. Each file is marked `added`, `changed` or `deleted`; a deleted file needs git; a submodule is one entry. `--check` exits 1 when a bundle is stale; `--files` prints the files it reads. See [the decision](/decisions/2026-12-03-okf-stale.md). |
| `okf log tail\|grep\|add` | `log.md` without reading it whole. `add` puts a one-line entry at the top of today's date section. |
| `okf find\|wake ... --all` | Include paths listed in `.okfignore`. |
| `okf validate <bundle> [--strict] [--json] [--migrate] [--fix-log-order]` | OKF v0.3 conformance check, with the checks and output of `okf_validate.py`. See [validate](design/validate.md). |
| `okf init <dir> [--title T] [--force]`, `okf template <name>` | Starter bundle, and one template file. Templates come from `--templates DIR` or `$OKF_TEMPLATES`. |
| `okf install [--yes] [--check] [--harness h,...] [--no-ccp] [--no-stop] [--force]`, `okf uninstall` | Put the okf skill and hooks into the agent harnesses on this machine: Claude Code through ccp when it is installed, else as a plugin; Codex as the same plugin through `codex plugin`; opencode, omp, pi and agy as files of okf's own. `--harness` takes `claude`, `ccp`, `codex`, `opencode`, `omp`, `pi`, `agy`. Prints the plan; `--yes` applies it; `--check` exits 1 when an installed file differs from this binary. It never edits a file another program owns. See [the decision](/decisions/2026-12-02-hooks-in-repo-okf-install.md). |
| `okf batch` (hidden) | Many queries in one process, for the evaluation. |

`okf` is also a Rust library crate ([decision](decisions/2026-12-12-public-rust-library.md)): depend on `okf = { git = "https://github.com/samhvw8/okf", default-features = false }` for `LoadedCache::open_or_build`, `search_files_fuzzy`, `search::rrf_fuse`, `bundle::strip_generated_blocks`, `validate::split_frontmatter`, and `yaml11::safe_load`.

The bundle is the nearest `.okf/` from the working directory up to the git root, or `--bundle <dir>`. `okf show` alone also takes the bundle from a filesystem path. `okf find` and the prompt hook also search the bundles an `okf.config.toml` adds (see `okf config`); with no such file they scan up to 4 levels down when the working directory has no bundle. A bundle may have a `.okfignore` at its root listing folders (e.g. `novels/`) or file paths to skip by default in `find` and `wake` (blank lines and `#` comments are skipped, no globs).

# Build and test

```bash
cargo build --release
cargo test --release
```

The benchmarks and judges (`eval/`: transcript replay, drift, prefilter parity, the validate and hook judges) and their data live in the private `samhvw8/okf-evals` repo, because the data holds private agent transcripts. From a checkout next to this one: `mise run judges`, `mise run drift`, `mise run prefilter`.

# Not built yet

- Embeddings: no local model is cached, so search is lexical only. See [the decision](/decisions/2026-11-27-lexical-first-no-index.md).
