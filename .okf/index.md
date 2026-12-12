---
okf_version: '0.3'
---

# okf tool

* [Getting started](getting-started.md) - What the okf tool is, its commands, how to build and test it, and what is not built yet.

# Design

* [Validate, init and template](design/validate.md) - The Rust port of okf_validate.py and okf_init.py, how it is judged against them, and where it differs.
* [Ranking](design/ranking.md) - How okf find scores sections, the link-graph prior, the check-before-changing list, and the tuned constants.
* [Hooks, spec and guide](design/hooks-spec-guide.md) - The okf hook session-start and stop commands that replaced the bash hooks, okf spec, okf guide, and the parity checks.

# Results

* [Usage-prior and co-access ranking in okf](results/2026-12-04-usage-prior.md) - 2026-12-04: bounded `.okfcache/usage.log` recency + query-conditioned co-access lifts causal replay MRR on dev (+0.0585), claude test (+0.0455), and fresh test (+0.0210) at +0.08 ms overhead and 0 static regression.
* [Prompt-hook chatter silence and session dedupe](results/2026-12-04-prompt-hook-chatter-gate.md) - 2026-12-04: session dedupe and conversation-word silence ship (held-out repeats 1,174 -> 0); a topic-evidence gate reaches 0.98 silence but lowers held-out gold-hit and waits for an owner decision.
* [Ranking ceiling](results/2026-12-01-ranking-ceiling.md) - 2026-12-01: lexical ranking changes do not hold on a fresh holdout; a usage prior and embeddings do, and need an owner decision.
* [okf vs the tools it replaced](results/2026-11-30-okf-vs-old-tools.md) - 2026-11-30: okf find vs grep, okf validate vs okf_validate.py, okf hooks vs the bash hooks.
* [Prompt-hook gate threshold sweep (dev split)](results/2026-11-29-prompt-hook-gate-sweep.md) - 2026-11-29: Dev-split sweep of `okf hook prompt` thresholds (`P5` raises dev gold-hit from 0.157 to 0.385 at 0.958 no-gold silence).
* [Transcript replay](results/2026-11-27-transcript-replay.md) - 2026-11-27: okf find vs grep on every OKF search and browse in 2,155 transcripts.

# Decisions

* [Expose okf as a public Rust library crate](decisions/2026-12-12-public-rust-library.md) - 2026-12-12: `src/lib.rs` exports `bundle`, `cache`, `search` (`FileHit`, `rrf_fuse`), `validate`, and `yaml11` with CLI deps (`clap`, `mimalloc`, `ignore`) behind `default = ["cli"]`.
* [okf stale compares every file of the project folder with the knowledge that describes it](decisions/2026-12-03-okf-stale.md) - 2026-12-03: `okf stale` lists code that changed after its concept, or after the bundle when no concept names it; every file of the folder, `.gitignore` followed, times from git.
* [Hooks and adapters live in this repo; okf install puts them in place](decisions/2026-12-02-hooks-in-repo-okf-install.md) - 2026-12-02: hook items, one plugin for Claude Code and Codex, and the opencode, omp, pi and agy adapters call `okf hook` directly; `okf install` uses ccp or each harness's own route.
* [okf changed reads okf's own change journal](decisions/2026-12-02-change-journal.md) - 2026-12-02: `okf changed --since <time>` lists added, changed and removed files and sections from a journal okf keeps in the cache folder; no git needed, and git fills the time before the journal when it tracks the bundle.
* [Search scope comes from okf.config.toml](decisions/2026-12-01-search-scope-config.md) - 2026-12-01: `okf find` and the prompt hook search the own bundle plus what a user file and a project file name; a project file reaches nothing outside its folder; no file, no change.
* [Stat-validated per-bundle index cache (.okfcache)](decisions/2026-11-28-stat-validated-okfcache.md) - 2026-11-28: Binary `.okfcache/` index with stat+hash validation, worktree seeding, and 4 safety checks.
* [Lexical search first, no index file](decisions/2026-11-27-lexical-first-no-index.md) - 2026-11-27 (deprecated): BM25 at query time; superseded by `.okfcache`.
