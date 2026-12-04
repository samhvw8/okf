---
type: Result
title: Usage-prior and co-access ranking in okf
description: 2026-12-04 - Time- and step-decayed recency plus query-conditioned co-access in .okfcache/usage.log lifts causal replay MRR across dev (+0.0585), claude test (+0.0455), and fresh test (+0.0210) at +0.08 ms warm read overhead and 0 static regression.
tags: [eval, search, ranking, usage-prior, benchmark]
status: stable
generated: { by: human:samhv, at: 2026-12-04T23:05:00+07:00 }
---

# Setup

- **Oracle & causal replay**: Replayed `data/replay/claude/{search,task}.jsonl` (dev split: 151 search, 357 task; test split: 169 search, 358 task) and the sealed `fresh` holdout from [ranking ceiling](/results/2026-12-01-ranking-ceiling.md) (test split: 17 search, 91 task) through the real `okf` binary (`okf batch` for exact `eval/run.py` parity + real `okf show` calls populating an isolated `OKF_CACHE_DIR` `usage.log`).
- **Strict causality**: Session-snapshot replay guarantees zero same-session cross-stream leakage between `search` and `task` while preserving prior-session bundle history and within-session turn order.
- **Split discipline**: All 10 oracle/data files were SHA-256 locked before editing. Design and constants were tuned exclusively on `SPLIT=dev`, then locked before running the `claude` test and `fresh` test splits once.
- Raw eval outputs hold owner messages and stay outside this repository.

# Dev progression (5 rungs)

| Rung | Change | Dev search MRR | Dev task MRR | Dev mean MRR | Delta | `LoadedCache`/`Index` diffs |
|---|---|---:|---:|---:|---:|---:|
| 0 | Baseline (pure lexical + PageRank) | 0.6865 | 0.5289 | 0.6077 | — | 0 |
| 1 | Bounded multiplicative recency prior (`usage.log` on `okf show`) | 0.6909 | 0.5657 | 0.6283 | +0.0206 | 0 |
| 2 | Two-scale recency + query-anchored co-access + density gate | 0.7131 | 0.5934 | 0.6532 | +0.0455 | 0 |
| 3 | Stem-only cold-topic guard + confidence-gated working-set recall | 0.7129 | 0.6079 | 0.6604 | +0.0527 | 0 |
| 4 | Dimensionless `top_lex / idf_sum` density + 2× margin guard | 0.7212 | 0.6068 | 0.6640 | +0.0563 | 0 |
| 5 | Raw-word lexical density + short-lookup IDF density guard (shipped) | 0.7217 | 0.6106 | 0.6662 | +0.0585 | 0 |

Two aggressive variants on Rung 5 (relaxing the 2× margin guard with hub damping: `0.6486`; raising `W_REC_LOW` to `1.50`: `0.6593`) regressed dev MRR and were reverted.

# One-shot held-out results

Parameters locked from dev before running held-out splits once:

| Split | n (search / task) | Baseline search | New search | Baseline task | New task | Mean delta | `LoadedCache`/`Index` diffs |
|---|---|---:|---:|---:|---:|---:|---:|
| `claude/dev` | 151 / 357 | 0.6865 | 0.7217 (+0.0352) | 0.5289 | 0.6106 (+0.0817) | +0.0585 | 0 |
| `claude/test` (held-out) | 169 / 358 | 0.6366 | 0.6552 (+0.0186) | 0.5752 | 0.6476 (+0.0724) | +0.0455 | 0 |
| `fresh/test` (sealed, cold-start) | 17 / 91 | 0.7549 | 0.7647 (+0.0098) | 0.5813 | 0.6135 (+0.0322) | +0.0210 | 0 |

On `claude/test`, task `any5` rose `0.746 -> 0.849` (+10.3%) and `rec5` rose `0.631 -> 0.737` (+10.6%).

# Engineering gates

- **Warm read overhead**: Alternating A/B across 400 warm queries/arm on `.okf/` with a compacted 9,774-byte `usage.log` measured `502.0 us -> 582.5 us` median (`+0.0805 ms`, well under the `< 0.3 ms` gate).
- **Static baseline parity**: `0` differences on `okf-evals/eval/run.py` (`SPLIT=dev`) when no `usage.log` exists.
- **Storage bound**: Compacts at `12 KB` down to `8 KB` (`max_usage_log_bytes` observed: `9,901 B` on `claude/test`, `8,917 B` on `claude/dev`, strictly `< 16 KB`).
- **Guards & silence**: `tests/usage.rs` verifies `OKF_NO_USAGE=1` read/write bypass, silent read-only fallback, ring compaction, cold-topic switch guard across `1..100` repeated opens of an unrelated doc in both `LoadedCache` and `Index`, exact cached/uncached parity, and `>= 0.95` `okf hook prompt` silence on `tests/fixtures/non_okf_prompts.txt` with an active `usage.log`.
- **Dependencies & runtime**: `0` new crate dependencies, `0` background daemons, `0` new dependency cycles.

# Remaining ceiling

The stretch targets (`dev mean >= 0.680`, `fresh test task >= 0.68`, `fresh test search >= 0.83`) were not met for three measurable reasons:

- **First-time concepts**: On dev, 31.6% of remaining non-rank-1 search misses (18/57) and 23.5% of task misses (43/183) had never been opened in any prior event; no causal access log can predict them.
- **Cold-start fresh split**: `fresh/test` starts with an empty `usage.log` (`max_usage_log_bytes = 1,556 B`), so early events per bundle have no prior history.
- **Live bundle drift**: Between 2026-12-01 and 2026-12-04, real workspace bundle edits shifted the untouched `fresh/test` lexical baseline from `0.794 / 0.606` down to `0.7549 / 0.5813`.

Closing the remaining gap on first-time, terminology-mismatched concepts requires semantic retrieval (opt-in local embeddings), which remains a separate boundary decision.
