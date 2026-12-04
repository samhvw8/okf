---
type: Result
title: Prompt-hook chatter silence and session dedupe
description: 2026-12-04 - Session dedupe and conversation-word silence ship; a topic-evidence gate reaches 0.98 silence but lowers held-out gold-hit, so it waits for an owner decision.
tags: [hooks, prompt-hook, benchmark, chatter, session]
status: stable
generated: { by: claude-code/claude-opus-5-5, at: 2026-12-04T16:20:00+07:00 }
---

# Setup

- **Gold events:** `data/replay/{claude,xh}/task.jsonl` from okf-evals, deduplicated by `(session, query)`. Dev split `md5(bundle) % 2 == 0` (530 events, 18 bundles); held-out split odd (546 events, 20 bundles). Each event runs in its own session.
- **No-gold:** each query against the next sorted bundle of its split.
- **Fixture:** `tests/fixtures/non_okf_prompts.txt` against every bundle of the split (dev 3,690 runs, held-out 4,100).
- **Chatter:** user turns of 60 characters or fewer with no gold event, taken from the shared Claude Code transcripts (dev 499, held-out 795). A blind LLM judge labelled each one CHATTER or TOPICAL; "labelled chatter" counts only CHATTER (dev 348, held-out 426).
- **Session:** every turn of a transcript replayed in one session id (dev 1,586 turns in 264 sessions; held-out 2,882 in 967). A repeat is a concept the session already got.
- Tuning used the dev split only. The held-out split ran after the dev work stopped (see Held-out).
- Raw outputs hold owner messages and stay outside this repo.

# Results

Baseline is `89a106c`. "Shipped" is this change: session dedupe plus conversation-word silence. "Gate" is the topic-evidence gate on top of it (not shipped).

| Split | Build | Gold-hit | HIGH prec | No-gold silence | Fixture silence | Chatter silence | Labelled chatter silence | Session repeats |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| dev | baseline | 0.2925 | 0.838 | 0.936 | 0.895 | 0.750 | 0.825 | 1,082 of 1,838 |
| dev | shipped | 0.2925 | 0.838 | 0.936 | 0.913 | 0.764 | 0.845 | 0 of 790 |
| dev | gate | 0.300 | 0.871 | 0.940 | 0.982 | 0.884 | 0.945 | 0 of 810 |
| held-out | baseline | 0.4048 | 0.891 | 0.907 | 0.921 | 0.808 | 0.866 | 1,174 of 2,758 |
| held-out | shipped | 0.4029 | 0.891 | 0.907 | 0.934 | 0.813 | 0.876 | 0 of 1,662 |
| held-out | gate | 0.3828 | 0.920 | 0.921 | 0.984 | 0.916 | 0.974 | 0 of 1,760 |

- The dev baseline today is 0.2925, not the 0.385 in [the threshold sweep](/results/2026-11-29-prompt-hook-gate-sweep.md): that run used another event filter.
- **Shipped, held-out gold-hit:** one event of 546 is lost. Its prompt has five words, all conversation words; the baseline hit came from a generic score, not from the prompt's topic. No event is gained.
- **Gate, held-out gold-hit:** 33 events lost, 21 gained; paired difference -0.022, bootstrap 95% interval -0.050 to +0.004.
- **Latency:** `okf hook prompt` on a 100-concept bundle, 60 runs: baseline 5.7 ms ± 1.0, shipped 5.7 ms ± 0.2.

# The gate (not shipped)

After the score tiers, the gate asks for topic evidence:
- A short prompt (6 or fewer content terms, conversation words left out) needs a content term in the top concept's title, file name, keywords, aliases, headings or description.
- A small bundle (fewer than 10 concepts) needs the same.
- A long prompt that the score tiers left silent can get a MEDIUM answer when its top concept holds 40% of its content terms and the bundle knows 70%.

# The frontier

No gate on prompt-only lexical features reached 0.99 silence and kept gold-hit on dev:
- The strictest point measured (short prompts need a specific term and a name hit) gives fixture silence 0.996 and labelled chatter silence 1.000, but gold-hit 0.236 (dev, offline).
- A logistic model on the same features did not hold across a two-fold bundle split.
- A content-only search query (conversation words removed before BM25) lowered dev gold-hit to 0.289 and HIGH precision to 0.785.
- With today's ranking, a hook that always injects reaches dev gold-hit 0.557. The 0.50 target needs about 90% of that ceiling at 99% silence.

Many short no-gold turns are topical (a question about a library, a file, a host), and many short gold events get their gold from earlier turns, which a prompt-only gate cannot see.

# Owner decisions

1. Ship the strict gate point: about 0.99 silence on chatter and fixture, gold-hit about -20%.
2. Raise the ranking ceiling with embeddings or a usage prior (see [ranking ceiling](/results/2026-12-01-ranking-ceiling.md)), or look up concepts from the paths a session edits, so the gate has a better top concept to judge.
