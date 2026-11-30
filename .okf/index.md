---
okf_version: '0.2'
---

# okf CLI

* [Getting started](getting-started.md) - What the okf CLI is, its commands, how to build and test it, and what is not built yet.

# Design

* [Validate, init and template](design/validate.md) - The Rust port of okf_validate.py and okf_init.py, how it is judged against them, and where it differs.
* [Ranking](design/ranking.md) - How okf find scores sections, the link-graph prior, the check-before-changing list, and the tuned constants.
* [Hooks, spec and guide](design/hooks-spec-guide.md) - The okf hook session-start and stop commands that replaced the bash hooks, okf spec, okf guide, and the parity checks.

# Results

* [okf vs the tools it replaced](results/2026-11-30-okf-vs-old-tools.md) - 2026-11-30: okf find vs grep, okf validate vs okf_validate.py, okf hooks vs the bash hooks.
* [Prompt-hook gate threshold sweep (dev split)](results/2026-11-29-prompt-hook-gate-sweep.md) - 2026-11-29: Dev-split sweep of `okf hook prompt` thresholds (`P5` raises dev gold-hit from 0.157 to 0.385 at 0.958 no-gold silence).
* [Transcript replay](results/2026-11-27-transcript-replay.md) - 2026-11-27: okf find vs grep on every OKF search and browse in 2,155 transcripts.

# Decisions

* [Stat-validated per-bundle index cache (.okfcache)](decisions/2026-11-28-stat-validated-okfcache.md) - 2026-11-28: Binary `.okfcache/` index with stat+hash validation, worktree seeding, and 4 safety checks.
* [Lexical search first, no index file](decisions/2026-11-27-lexical-first-no-index.md) - 2026-11-27 (deprecated): BM25 at query time; superseded by `.okfcache`.
