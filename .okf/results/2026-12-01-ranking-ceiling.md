---
type: Result
title: Ranking ceiling - what can still raise okf find MRR
description: 2026-12-01 - Tried to push okf find toward MRR 0.90 on the replay; lexical changes do not generalise, a usage prior and embeddings do, and both need an owner decision.
tags: [eval, search, ranking, benchmark]
status: draft
generated: { by: claude-code/claude-fable-5-2, at: 2026-12-01T21:05:00+07:00 }
---

# Setup

Same events and split as [the transcript replay](/results/2026-11-27-transcript-replay.md), scored with `eval/run.py` from the private okf-evals repository. The metric is lookup MRR. Tuning used the dev split only. The oracle files (run.py, rank_baselines.py, extract.py, the four event files) were locked by SHA-256 before any change.

A **fresh holdout** was built for this run: `eval/extract.py` on the 685 transcripts written after the replay data was extracted (2026-11-27 06:22 +07), minus every event already in the old sets. It has 103 search and 145 task events, and was sealed before scoring. On test-split bundles it has 17 search and 91 task lookups.

Baseline today (bundles have changed since 2026-11-27): dev search 0.689, dev task 0.529, mean 0.609.

# Where the loss is

Dev split, share of events by where the first gold file ranks:

| | Search (n=151) | Task (n=357) |
|---|---|---|
| Rank 1 | 58.3% | 41.2% |
| Rank 2 to 8 | 31.7% | 37.8% |
| Gold has query words, not in top 8 | 2.6% | 17.1% |
| Gold shares no word with the query | 5.3% | 2.5% |
| okf returned nothing | 2.0% | 1.4% |

Gold is in the okf top 50 for 93% of events, so recall is not the limit. Many task queries carry no topic words at all (a short go-ahead, or a reference to a numbered step from earlier in the session); their gold comes from the session, not from the message.

# Lexical changes do not generalise

| Attempt | Dev mean MRR | Held-out |
|---|---|---|
| Baseline | 0.609 | - |
| Rank fusion of okf, plain BM25, word search and grep line count (weights picked on dev) | 0.635 | not run |
| Learning to rank on those four ranks plus 10 lexical features, leave one bundle out | 0.612 to 0.619 | - |
| Same model scored on its own training events | 0.91 | - |
| File-level term frequency boost, built in Rust in both search paths | 0.624 | see below |

The file-level boost multiplied a file's score by 1 + ln(1 + IDF-weighted frequency of the query terms over all its sections ÷ IDF sum). Paired MRR difference against the baseline binary, 95% bootstrap interval:

| Set (test-split bundles) | n | Difference |
|---|---|---|
| Claude Code search | 169 | +0.020 [-0.003, +0.043] |
| Claude Code task | 358 | +0.012 [-0.003, +0.028] |
| omp and agy task | 173 | -0.001 [-0.022, +0.019] |
| Fresh search | 17 | -0.029 [-0.088, 0.000] |
| Fresh task | 91 | -0.008 [-0.047, +0.031] |

The fresh holdout went down in every cell, so the change was **reverted** ([ranking](/design/ranking.md) is unchanged). No interval excludes zero.

# What does generalise (measured apart, not built)

Both were measured in Python as reciprocal-rank fusion with the okf ranking. Neither is in okf.

| Option | Dev search | Dev task | Fresh test search | Fresh test task |
|---|---|---|---|---|
| okf find today | 0.689 | 0.529 | 0.794 | 0.606 |
| + usage prior: the files that the last 3 events in the same bundle opened | 0.701 | 0.587 to 0.618 | 0.824 | 0.657 to 0.682 |
| + embeddings (multilingual-e5-small, 7,689 chunks over 31 bundles, weight 0.25 to 0.5) | 0.659 to 0.692 | 0.555 to 0.564 | 0.811 | 0.613 to 0.625 |
| + previous human message as context (weight 0.5) | - | 0.542 | - | 0.591 |

- The usage prior alone, with no query, scores 0.527 on dev tasks. okf find scores 0.529.
- The usage prior is causal: it uses only events earlier in time. On the fresh set its history starts empty, so the number there is a low estimate.
- Context helps short messages on dev (under 60 characters, n=136: 0.392 to 0.436) but lowers the fresh task set.

# What this shows, and what it does not

- MRR 0.90 was not reached. The best measured combination is about 0.74 on search and 0.62 on tasks (dev).
- The limit is not proven. The remaining gain sits in two options that need an owner decision: a usage prior needs a per-bundle access log, and embeddings need a model and a vector cache (see [lexical first](/decisions/2026-11-27-lexical-first-no-index.md#open)).
- Gold is the files agents opened, not the files they needed. A usage prior rewards habit by construction; a blind judge run would show whether it also finds needed files.
- The fresh holdout is small, and its gold was collected while okf find already ordered what agents saw.
