---
type: Benchmark Result
title: Transcript replay - okf find vs grep
description: 2026-11-27 - replayed every OKF search and browse in 2,155 Claude Code transcripts; on held-out bundles okf find ranked better on task lookups and cut retrieval tokens by about 75 percent.
tags: [eval, search, tokens]
status: draft
generated: { by: claude-code/claude-opus-5-5, at: 2026-11-27T06:30:00+07:00 }
---

# Setup

Source: all transcripts in `~/.ccp/profiles/shared/projects` (two ccp profiles share this folder), 2026-07-29 to 2026-11-26. `eval/extract.py` builds two event sets:

- **search**: an agent grepped a bundle. Gold = the concept files it opened in its next 6 tool calls.
- **task**: a human or lead message. Gold = the concept files opened before the next message. The query is the message text.

Gold files must still exist. `index.md` and `log.md` are never gold. Events in worktrees map to the main bundle. Repeated identical greps in one session count once.

Baselines (the old way):

- search: the agent's own pattern, files ranked by matching-line count.
- task: grep for the message's own words, files ranked by the number of distinct words matched.

Token cost (characters ÷ 4):

- Old: what `rg -n` prints plus the whole gold files, for search events. The files actually read in that turn, for task events.
- New: what `okf find -n 8` prints, plus the matched section of each gold file it found, or the whole file when it missed.

Bundles were split by a hash of their path. One half tuned the ranking, the other half (below) was scored once.

# Held-out results

| Set | n | MRR old → new | top 1 | in top 5 | median tokens old → new |
|---|---|---|---|---|---|
| task lookups | 358 | 0.504 → 0.571 | 0.369 → 0.447 | 0.668 → 0.746 | 12664 → 2998 |
| search replays | 169 | 0.616 → 0.61 | 0.497 → 0.491 | 0.746 → 0.763 | 7651 → 1994 |
| frontmatter-key greps | 8 | 0.443 → 0.208 | 0.375 → 0.125 | 0.625 → 0.375 | 13189 → 8979 |

Tuning half, for comparison: task lookups MRR 0.468 → 0.533, search replays 0.63 → 0.675.

# Blind LLM judges

60 held-out task events with messages of 60 characters or more. The top 5 of both rankers were pooled and shuffled, and the rankers' names were hidden. Each candidate was shown as path, title, description and headings, and graded 0/1/2 for the task. Every event was judged twice, in two different orders, by different Sonnet judges. The two grades matched exactly 88% of the time and were never more than 1 apart.

| | grep words | okf find |
|---|---|---|
| nDCG@5 | 0.776 | 0.841 |
| precision@5 (grade ≥ 1) | 0.507 | 0.543 |
| top result needed (grade ≥ 1.5) | 0.533 | 0.683 |
| a needed file in top 5 | 0.833 | 0.883 |

okf find was better on 28 events and grep on 13; 19 were ties (nDCG within 0.05).

# More baselines: word search and plain BM25

Second run, same events and split. `word` ranks files by distinct query words matched. `bm25` is textbook Okapi BM25 on whole files (one field, no stemming, k1 = 1.2, b = 0.75). Test split, lookups, MRR:

| Arm | Search replays (n=169) | Task lookups (n=358) |
|---|---|---|
| grep (agent pattern) | 0.616 | — |
| word search | 0.591 | 0.504 |
| plain BM25 | 0.497 | 0.524 |
| okf find | 0.610 | 0.571 |

Paired MRR difference with a 95% bootstrap interval:

| Comparison | Search replays | Task lookups |
|---|---|---|
| okf vs plain BM25 | +0.113 [0.066, 0.171] | +0.046 [0.023, 0.069] |
| okf vs word search | +0.019 [-0.022, 0.072] | +0.066 [0.035, 0.104] |
| plain BM25 vs word search | -0.094 [-0.147, -0.044] | +0.020 [-0.006, 0.056] |

Plain BM25 is the weakest arm on agent greps: short patterns with code names need the field weights, compound splitting and the file-name boost. On task messages it ties word search. The gain of okf over plain BM25 comes from the OKF-specific parts, not from BM25 itself.

# Graph prior and drift cases

Third run. The PageRank prior (`rank^0.1`, see [ranking](/design/ranking.md#graph)) was tuned on the dev split only. The test split had already been scored twice, so it is no longer a clean holdout; the omp and agy events were never used for tuning. An independent agy session re-ran every number below and got the same values.

| Lookups, okf find MRR | Before | With graph prior | Paired difference, 95% interval |
|---|---|---|---|
| Claude Code search replays, test (n=169) | 0.610 | 0.630 | +0.023 [-0.007, 0.050] |
| Claude Code task lookups, test (n=358) | 0.571 | 0.580 | +0.009 [0.001, 0.018] |
| omp and agy task lookups, all (n=335, never tuned on) | — | — | +0.010 [0.002, 0.017] |

The gain is small but its interval excludes zero on both task sets. Gold is the files agents opened, and agents open well-linked files out of habit, so part of the gain may reward habit rather than the right file.

Drift cases are sessions where an agent broke a rule that a decision or architecture concept already stated, and the owner or a reviewer caught it. Subagents mined them from Claude Code, omp and agy sessions and checked each rule quote against today's file. After removing duplicate reports of one finding, 12 cases remain: 3 Claude Code, 6 omp (5 from reviewer subagents in one repository, whose query is a review brief), 3 agy. The query is the message that started the work. A case counts when a gold file is among the 5 files shown.

| Arm | Cases found (n=12) |
|---|---|
| word search | 5 |
| plain BM25 | 6 |
| okf find with the graph prior | 8 |
| okf find, plus the check-before-changing list | 8 |

The list found no case that the top 5 missed. The 4 misses are tasks whose words do not touch the rule at all (for example a pipeline change that breaks a language-split decision). A lookup by the paths an agent is about to edit, not by its task words, is the likely fix; it is not built. n=12 cannot rank arms; read the per-case lines that `eval/drift.py` prints.

# What this shows, and what it does not

- For lookups, okf find ranks at least as well as grep and is better on task-shaped questions.
- Grep stays better for maintenance greps (frontmatter keys such as `generated:`). Those are not lookups; keep using grep for them.
- The search set favours grep: its gold is the files the agent opened after seeing grep's output.
- The token numbers are a model, not a replay of agent behaviour: they assume one matched section is enough. An agent that then reads the whole file gets about half the saving.
- `okf wake` costs more tokens than today's SessionStart index: median 410 tokens against 177 over 77 bundles, and at most 2.7k. Whether it saves later reads was not measured: that needs live sessions.
- The task baseline is a grep of the message's words, a stand-in for an agent's browsing, not its real path.
