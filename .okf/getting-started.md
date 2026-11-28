---
type: Reference
title: Getting started with okf
description: What the okf CLI is, its commands, how to build and test it, and where its knowledge lives.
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
| `okf find <words or a\|b pattern> [-n N] [--log] [--json]` (`--json`: hits only) | Ranked sections, at most 2 per file, each with its size and one matching line, then the linked decisions and architecture to check before changing them. See [ranking](/design/ranking.md). |
| `okf show <path>` | A file's outline: its sections and their sizes. |
| `okf show <path#section>` | One section, with its subsections. |
| `okf show <path> --all` | The whole file. |
| `okf links <path>` | Links out of a concept and into it. |
| `okf log tail\|grep\|add` | `log.md` without reading it whole. `add` puts a one-line entry at the top of today's date section. |
| `okf find\|wake ... --all` | Include paths listed in `.okfignore`. |
| `okf validate <bundle> [--strict] [--json] [--migrate] [--fix-log-order]` | OKF v0.2 conformance check, with the checks and output of `okf_validate.py`. See [validate](design/validate.md). |
| `okf init <dir> [--title T] [--force]`, `okf template <name>` | Starter bundle, and one template file. Templates come from `--templates DIR` or `$OKF_TEMPLATES`. |
| `okf batch` (hidden) | Many queries in one process, for the evaluation. |

The bundle is the nearest `.okf/` from the working directory up to the git root, or `--bundle <dir>`. A bundle may have a `.okfignore` at its root listing folders (e.g. `novels/`) or file paths to skip by default in `find` and `wake` (blank lines and `#` comments are skipped, no globs).

# Build and test

```bash
cargo build --release
cargo test --release
```

The benchmarks and judges (`eval/`: transcript replay, drift, prefilter parity, the validate and hook judges) and their data live in the private `samhvw8/okf-evals` repo, because the data holds private agent transcripts. From a checkout next to this one: `mise run judges`, `mise run drift`, `mise run prefilter`.

# Not built yet

- Hooks: the SessionStart and Stop hooks in `~/.ccp/profiles/default/hooks/` still run their bash scripts. `okf wake` and a `stale` command could replace them.
- Embeddings: no local model is cached, so search is lexical only. See [the decision](/decisions/2026-11-27-lexical-first-no-index.md).
