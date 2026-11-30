---
type: Benchmark Result
title: okf vs the tools it replaced (grep, okf_validate.py, bash hooks)
description: 2026-11-30 - okf find matches or beats grep on held-out replays with about 75 percent fewer tokens; okf validate is 7-8x faster than okf_validate.py; the hooks are 4-14x faster than the bash hooks.
tags: [eval, search, tokens, speed, validate, hooks]
status: draft
generated: { by: claude-code/claude-opus-5-5, at: 2026-11-30T15:45:00+07:00 }
---

# Setup

Machine: Apple Silicon Mac, okf 0.2.2 release binary called directly (not through the mise shim, which adds about 40 ms per call). Timings with `hyperfine -N`, 2 warm-up runs, 10 runs (5 for the stop hook); the 115 MB stop case is one `/usr/bin/time` run each.

- **Search**: `eval/extract.py` on `~/.ccp/profiles/shared/projects` (643 search events, 818 task events), scored by `eval/run.py` in the private okf-evals repo, held-out ("test") split. Method as in [transcript replay](/results/2026-11-27-transcript-replay.md); the baseline for search events is the agent's own grep pattern, for task events a grep for the message's own words. 0.2.1 and 0.2.2 rank identically.
- **Validate**: `uv run --script eval/ref/retired/hub_okf_validate.py <bundle> --strict` vs `okf validate <bundle> --strict`, on the dotfiles (35 files), menhly (81) and knowledge (640) bundles.
- **Hooks**: `eval/ref/retired/okf-docs.sh` and `okf-stop.sh` (frozen originals) vs `okf hook session-start` and `okf hook stop`, fed the same Claude Code hook JSON; stop on a 3 MB and a 115 MB dotfiles transcript. Both stop hooks allowed the 3 MB case; session-start output was 999 vs 1,059 bytes (okf adds the `okf find`/`okf show` pointer).

# Results

| Comparison | Old | okf |
|---|---|---|
| Agent searches, n=171: right file first / top 5 / MRR | grep 51.5% / 73% / 0.617 | 52.0% / 78% / 0.635 |
| Agent searches: median tokens | 7,650 | 2,013 |
| Task messages, n=416: right file first / top 5 / MRR | word grep 39.7% / 68% / 0.523 | 43.8% / 75% / 0.574 |
| Task messages: median tokens | 11,932 | 2,706 |
| Upkeep greps (maint subset, n=9): right file first | grep 33.3% | 11.1% |
| validate, 35 / 81 / 640 files | 79 / 156 / 644 ms | 10 / 23 / 82 ms |
| hook session-start | 46 ms | 3.4 ms |
| hook stop, 3 MB / 115 MB transcript | 275 ms / 11.8 s | 32 ms / 3.3 s |
| `rg -n -i` vs `okf find`, query "stop hook", dotfiles bundle | 7.8 ms, 551 B | 5.9 ms, 1,905 B |

# Charts

The README draws these results as `docs/tokens.svg`, `docs/accuracy.svg` and `docs/speed.svg` (hand-written SVG, light and dark through `prefers-color-scheme`, palette checked with the dataviz validator). Regenerate them when these numbers change.

# What this shows and what it does not

- okf find is at least as good as grep for lookups, better on task-shaped questions, and costs about a quarter of the tokens.
- Grep is better for exact-string upkeep searches (frontmatter keys); the subset is small.
- The search data are one person's transcripts; other users' queries may differ.
- `okf find` prints more bytes than `rg` for one query, but the agent then reads one section instead of whole files, which is where the token saving comes from.
