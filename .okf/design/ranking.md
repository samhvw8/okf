---
type: Design
title: Ranking in okf find
description: How okf find scores sections - BM25 over sections, file fields folded in, a file-name boost, exact-phrase boost and file-level ordering - and the tuned constants.
tags: [search, bm25, ranking]
status: draft
generated: { by: claude-code/claude-opus-5-5, at: 2026-11-27T06:30:00+07:00 }
---

# Units

Each heading starts a section. Text before the first heading is a section too. A heading inside a fenced code block is not a heading. `log.md` is left out unless `--log` is given.

# Tokens

Text splits at characters that are not letters, digits, `_` or `-`. A word also splits at `_`, `-` and camelCase humps, and keeps its joined form too: `task-lifecycle` gives `tasklifecycle`, `task`, `lifecycl`. ASCII words are stemmed (Snowball English); other words, such as Vietnamese, stay as they are. A short stop list drops common English words.

A grep-style query works as-is: `a|b|c` becomes its words, and `\b`, `\s` and `.*` are dropped.

# Score

BM25 (k1 = 1.2, b = 0.3) over a weighted term frequency. Each section counts its own body (weight 1.0) and heading path (2.5), plus its file's path (2.0), tags (2.0), keywords (2.5), aliases (2.5), title (1.5) and description (1.0). `okf keywords suggest <bundle> --events <jsonl>` proposes missing `keywords:` per concept from replay events (prints only, never writes).

Then:

- Coverage: the score is multiplied by 0.5 + 0.5 × (IDF of matched terms ÷ IDF of all terms).
- Exact phrase ×1.6: the query, or one of its alternatives, appears literally and looks like an identifier or a phrase.
- File name ×2.0: a query word equals the file stem or a folder name in its path.
- `index.md` ×0.5, `status: deprecated` ×0.7.

Files are ordered by their best section plus 0.3 × their second-best. Sections stay grouped under their file.

# Graph

`src/graph.rs` builds the link graph when `find` builds its search index: each markdown link to a `.md` file or a folder in the bundle is an edge (absolute, relative and `.okf/`-prefixed links all resolve). `log.md` is not a node. Index files get half the teleport weight of a concept, so a rank comes mostly from links.

- **PageRank prior.** A weighted PageRank (damping 0.85, at most 40 rounds) gives each concept a rank, scaled so the mean concept is 1.0. A file's score is multiplied by `rank^0.1`, with the rank clamped to [0.25, 8]. The effect is small: a tie goes to the concept more of the bundle points to.
- **Check before changing.** Under its hits, `find` lists up to 3 decision or architecture concepts that link to the top 3 files, or that those files link to, and that are not among the hits. Deprecated ones are left out. A concept is a decision or architecture by its top folder (`decisions/`, `adr/`, `architecture/`) or its `type`. This list is for drift: an agent sees the rule that governs what it is about to change, even when the task words do not match the rule. On the 12 mined drift cases it found none that the top 5 missed.
- **Tried and dropped.** Giving decision and architecture concepts more teleport weight, and spreading a share of a file's score to its linked files, both lowered dev MRR. See [the replay results](/results/2026-11-27-transcript-replay.md#graph-prior-and-drift-cases).

# Tuning

The constants were tuned by coordinate descent on the tuning half of [the replay](/results/2026-11-27-transcript-replay.md): bundles split by a hash of their path. The held-out half was scored once for the first report; later runs (baselines, graph prior) scored it again, so the omp and agy events are now the clean holdout. Three changes from the first guess helped: b 0.6 → 0.3, title 3 → 1.5, description 2 → 1.

# Prefilter

Before tokenizing a file, `Index::build` scans its normalized text (lowercased, with `_` and `-` removed) using Aho-Corasick for safe prefixes of the query terms: stemmed ASCII terms drop their last two letters (keeping at least 2, plus Snowball's `-ying` exceptions for `die`/`lie`/`tie`), and non-ASCII or digit-bearing terms stay whole.

Only files that match at least one prefix are tokenized and stemmed. Skipped files still have their section token counts computed with `Tokenizer::count`, so BM25's section count (`N`) and average section length (`avglen`) stay exact. Because a skipped file contains none of the query terms, its omission cannot change any query term's document frequency (`df`), section scores, or file order. Verified with `eval/prefilter_check.py`: 0 differences across 1,720 replayed events.

# Cache

`src/cache.rs` stores a single memory-mapped little-endian binary index per flag combination (`index.bin`, `index-log.bin`, `index-all.bin`, `index-all-log.bin`) under `<bundle>/.okfcache/` (with `.gitignore` containing `*`). See [the cache decision](/decisions/2026-11-28-stat-validated-okfcache.md).

- **In-place inverted index**: Sorted vocabulary offsets and `(entry_id, tf)` postings are read directly from the mapped bytes by binary search; warm `find` touches only the query terms' postings and decodes metadata only for shown hits and related decisions.
- **Exact upper-bound phrase check**: Instead of storing lowercased raw text in the cache or hydrating every matching file, `search` computes base file scores without `PHRASE_BOOST` (1.6×), sorts candidates descending, and hydrates only files whose `1.6001 × base_score >= cutoff`. This is mathematically exact (0 differences across all 1,720 replay events).
- **Incremental rebuilds**: Forward postings per file allow 1-file edits to reuse all unchanged files verbatim, rebuilding the inverted index by counting sort without re-tokenizing unchanged files.
- **Safety**: Build-time schema key (`build.rs`), 2 s racy-mtime window with `xxh64` content-hash fallback, 3-file random spot audit per warm run (logging mismatches to `.okfcache/audit.log`), verify-what-you-show re-stat before output, full payload `xxh64` checksum, atomic temp+rename writes, worktree seeding, and silent read-only fallback. Set `OKF_CACHE=off` to bypass.
