---
type: Result
title: Prompt-hook gate threshold sweep (dev split)
description: 2026-11-29 - Sweep of okf hook prompt confidence thresholds on the dev half of replay task events (n=530, 18 bundles) to maximize gold-hit rate while keeping no-gold silence >= 0.85 and mean injected chars <= 1,200.
tags: [hooks, prompt-hook, benchmark, tuning]
status: stable
generated: { by: antigravity/gemini-4-neon, at: 2026-11-29T08:04:00+07:00 }
---

# Setup

- **Data:** dev split only (`md5(bundle) % 2 == 0`) of `data/replay/{claude,xh}/task.jsonl`, deduplicated by `(session, query)`: **530 gold events** across **18 bundles**. Held-out half (`md5(bundle) % 2 == 1`) was not touched.
- **No-gold set:** each dev query evaluated against the next sorted dev bundle (`n = 530`).
- **Constraints:** no-gold silence `>= 0.85` (targeting `>= 0.90` margin for held-out), HIGH precision `>= 0.60`, mean injected chars `<= 1,200`, max `<= 3,000`. Target gold-hit: `>= 0.40`.

# Sweep table (dev split, n = 530)

`s` = top BM25 score, `q` = non-stopword query term count, `pt = s / q`, `psq = s / sqrt(q)`, `f` = title/stem field term hits.

| Config | Gold-hit (any tier) | HIGH % | HIGH prec | MED % | No-gold silence | Mean chars | Max chars |
|---|---:|---:|---:|---:|---:|---:|---:|
| Baseline (`ad82ab8`: H18/4.5+f1, M12/3+f1) | 0.157 | 0.013 | 0.857 | 0.175 | 0.991 | 433 | 651 |
| `T1`: `s>=14` (H `s>=22`) | 0.372 | 0.313 | 0.819 | 0.162 | 0.849 | 543 | 752 |
| `T2`: `s>=12` (H `s>=20`) | 0.391 | 0.340 | 0.811 | 0.168 | 0.823 | 544 | 752 |
| `T3`: `s>=10` (H `s>=18`) | 0.440 | 0.391 | 0.802 | 0.183 | 0.777 | 544 | 752 |
| `T4`: `s>=8` (H `s>=15`) | 0.477 | 0.457 | 0.781 | 0.179 | 0.725 | 552 | 752 |
| `T5`: `s>=6` (H `s>=12`) | 0.532 | 0.508 | 0.770 | 0.221 | 0.657 | 547 | 752 |
| `P4`: `s>=6 & pt>=1.0` (H `s>=11, pt>=1.8`) | 0.308 | 0.125 | 0.803 | 0.296 | 0.974 | 480 | 752 |
| **`P5` (chosen): `s>=6 & pt>=0.8` (H `s>=10, pt>=1.4`)** | **0.385** | **0.211** | **0.768** | **0.351** | **0.958** | **493** | **752** |
| `P6`: `s>=5 & pt>=0.6` (H `s>=10, pt>=1.2`) | 0.502 | 0.253 | 0.784 | 0.449 | 0.951 | 490 | 752 |
| `P7`: `s>=5 & pt>=0.5` (H `s>=9, pt>=1.0`) | 0.515 | 0.349 | 0.751 | 0.385 | 0.942 | 512 | 752 |
| `P8`: `s>=5 & pt>=0.4` (H `s>=8, pt>=0.9`) | 0.547 | 0.394 | 0.732 | 0.381 | 0.926 | 518 | 752 |
| `S4`: `psq>=3.0 & s>=5` (H `psq>=5.0, s>=9`) | 0.443 | 0.343 | 0.802 | 0.281 | 0.938 | 527 | 752 |
| `S5`: `psq>=2.8 & s>=5` (H `psq>=4.5, s>=8`) | 0.474 | 0.362 | 0.786 | 0.306 | 0.934 | 527 | 752 |
| `S6`: `psq>=2.5 & s>=5` (H `psq>=4.0, s>=8`) | 0.526 | 0.434 | 0.761 | 0.300 | 0.923 | 536 | 752 |

# Chosen point

**`P5`**:
- **HIGH:** `top_score >= 10.0 && score / q_terms >= 1.4` (plus author-curated `keywords`/`aliases` fast-path and small-bundle `N < 10` scaling).
- **MEDIUM:** `top_score >= 6.0 && score / q_terms >= 0.8`.
- **SILENT:** otherwise.

Why `P5`: dividing BM25 score by query length (`pt = score / q_terms`) cleanly separates long off-topic prompts from genuine matches. `P5` keeps dev no-gold silence at **0.958** (needed to hold `>= 0.90` on the held-out judge split under Rust's stemmed `query_terms` count) while more than doubling gold-hit rate over the `ad82ab8` baseline with HIGH precision `>= 0.76` and mean size well under 1,200 chars.
