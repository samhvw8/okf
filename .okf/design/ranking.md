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

Text splits at characters that are not letters, digits, `_` or `-`. A word also splits at `_`, `-`, camelCase humps, and CJK/Hangul script transitions, and keeps its joined form too: `task-lifecycle` gives `tasklifecycle`, `task`, `lifecycl`. ASCII words are stemmed (Snowball English); Vietnamese and Latin diacritics fold at index time; Chinese, Japanese Kana, and Korean Hangul runs emit overlapping 2-character bigrams (or 1-char tokens for single characters). A short stop list drops common English words.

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
- **OOV fuzzy & subword fallback (`okf find` only).** When a query term is absent from the vocabulary (`df == 0`), `okf find` expands it over the sorted vocabulary: non-ASCII diacritic folding (`0.7×`, so `hóa đơn` matches unmarked `hoa don`), ASCII prefixes (`len >= 4`, max 5, weight `0.6`, so `statvalidated` → `statvalid` matches `statvalidated`), Damerau-Levenshtein `d = 1` typos (`len >= 5`, max 3, weight `0.5`), and—when the whole query has 0 hits and no filters—substring matches (`len >= 5`, max 5, weight `0.4`). Per section, only the best-scoring expansion of a query term counts. Expanded terms print under `Matched approx: "q" -> term`, and `+word`/`-word`/`"phrase"` filters stay strict. Disabled in `okf hook prompt` and `okf batch` to preserve the `>= 0.95` prompt-hook silence bar and exact batch eval parity.
- **Unmatched words.** Under its hits, `find` prints one line, `No concept contains: "x". The ranking used the other words.`, for each query word of which no token is in the index (in no searched bundle, for a multi-bundle search). A compound counts as matched through its parts, a stopword is never listed, and `--json` is unchanged. The line is absent when every word matched. It does not change a score.
- **Context (`--context`).** For a query of at most 3 terms, the ranking of the query (weight 1.0, its first `2 x limit` hits) is fused by reciprocal rank with the ranking of the context (weight 0.45). A context hit that the query alone ranks deeper than `2 x limit` also gets its query share, read from the first 200 hits (`CONTEXT_POOL`). Before 2026-12-02 such a section was scored as a context-only hit and fell out of the list although it matched both. The replay in `.okf/results/` passes no context, so its scores do not measure this path.
- **Check before changing.** Under its hits, `find` lists up to 3 decision or architecture concepts that link to the top 3 files, or that those files link to, and that are not among the hits. Deprecated ones are left out. A concept is a decision or architecture by its top folder (`decisions/`, `adr/`, `architecture/`) or its `type`. This list is for drift: an agent sees the rule that governs what it is about to change, even when the task words do not match the rule. On the 12 mined drift cases it found none that the top 5 missed.
- **Tried and dropped.** Giving decision and architecture concepts more teleport weight, and spreading a share of a file's score to its linked files, both lowered dev MRR. See [the replay results](/results/2026-11-27-transcript-replay.md#graph-prior-and-drift-cases).

# Query syntax

`okf find --query '<query>'` parses one string. A plain `okf find words` never reads this syntax: it builds a query with no weight and no filter (`QuerySpec::plain`), every weight is 1.0, and its scores are the same floats as before. So the held-out scores do not measure `--query`, and `--query` cannot move them.

| Item | Effect |
|---|---|
| `word` | Ranks, as in a plain query. |
| `word^3` | The IDF of its tokens is multiplied by 3, in the BM25 sum and in the coverage factor. `word^` alone uses 2.5 (`QUERY_BOOST`). A weight is above 0 and at most 100; below 1 it lowers the word. |
| `+word` | A section is a hit only when it holds the word. The word also ranks. |
| `-word` | A section that holds the word is not a hit. The word does not rank. |
| `"a b"` | A section is a hit only when its text holds the phrase literally (lowercase; an ASCII phrase also matches text with diacritics). Its words also rank. |
| `-"a b"` | A section whose text holds the phrase is not a hit. |

- **Holds.** A section holds a word when the word's token is in its term frequencies. These include the file's path, tags, keywords, aliases, title and description, so `-jwt` also removes every section of a file tagged `jwt`. A compound (`task-lifecycle`) is held as its joined form or as all of its parts; one part alone is not enough.
- **Phrases.** The words of a required phrase are also `+word` filters, so a phrase matches whole words only. This gate is what keeps the cached path from reading every file: it hydrates only files with a section that holds all the words.
- **One parser, two scorers.** `QuerySpec` (`src/search.rs`) parses the string and owns the filter tests (`passes_terms`, `passes_raw`). `Index::search_spec` and `LoadedCache::search_spec` apply them; `search` is `search_spec` on a plain spec. The cached path reads the postings of the filter tokens and drops entries before it groups them by file. Weights change the base score only, so the 1.6× phrase upper bound stays exact.
- **Limits.** No field filter (`title:x`): the cache folds all fields into one term frequency per section. Not with `--context`, several phrasings or `okf batch`. The prompt hook never uses it.
- **Not measured.** No replay holds queries with this syntax (0 of 81 real finds tried an operator), so there is no number yet for whether weights or filters raise the rank of the right file.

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

# Usage prior

`src/usage.rs` maintains a per-bundle access log at `<bundle>/.okfcache/usage.log` (automatically ignored by `.okfcache/.gitignore`). `okf show` appends one `<unix_secs>\t<rel1>[\t<rel2>...]\n` line per invocation (skipping `index.md` and `log.md`); `okf find`, `okf batch`, and `okf hook prompt` read it in both `LoadedCache` and `Index` paths.

- **Bounded storage & safety**: Appends fast-path until `12 KB` (`MAX_LOG_BYTES`, strictly `< 16 KB`), then atomically compacts to the newest complete lines fitting within `8 KB` (`COMPACT_TARGET_BYTES`). Read-only folders and I/O errors fall back silently (never failing `okf show`). Set `OKF_NO_USAGE=1` to bypass both reads and writes completely. With no `usage.log`, ranking skips the usage path with zero score changes.
- **Two-scale recency + query-conditioned co-access**: Parses up to the last 256 events, combining a sharp working-set decay (`0.38^age`, weight `0.78`) and a slower session/bundle prior (`0.88^age`, weight `0.22`), both scaled by a 72-hour wall-clock half-life. Co-access (`0.94^age`, same-invocation `1.0`, adjacent-event `0.45`) is conditioned on the query's top-3 lexical anchors weighted by normalized lexical score.
- **Lexical-density gating & cold-topic guard**: Combines normalized lexical score (`lex_f / top_lex`) with bounded recency (`0.22..1.35`) and co-access (`0.16..0.35`) bonuses gated by lexical signal density (`top_lex / raw_query_words`, midpoint `1.8`, with a bundle-size-invariant `top_lex / idf_sum` floor on short `<= 3`-word lookups and a soft high-score damper at `80.0`). Direct file-stem/exact-title matches (`0.45×` recency) and `>= 2.0×` rank-1/rank-2 margins (`0.65×` recency) guard against cold-topic overrides: repeated access to one topic never outranks a clear lexical match on another topic.
- **Working-set recall & prompt-hook safety**: On unfiltered queries, recent/co-accessed docs without lexical hits are capped strictly `< 0.55` (below lexical rank 1) on crisp/named/high-margin queries and `<= 1.15` on diffuse prompts; zero-hit fallback requires `>= 4` query terms so short lookups still return empty. Synthetic working-set hits carry `Hit.score = 0.0`, preserving `okf hook prompt` silence thresholds (`>= 0.95`).
- **Exact cached/uncached parity**: On phrase queries, `LoadedCache` uses a two-phase exact upper-bound check (confirming top-3 lexical anchors first, then hydrating only candidates whose upper bound under the usage prior reaches the cutoff), matching `Index` with 0 diffs. See [usage-prior results](/results/2026-12-04-usage-prior.md).

# Opt-in epistemic expansion and duplicate check

Default `okf find`, `okf batch`, and `okf hook prompt` ranking is untouched. Two opt-in modes live in `src/search.rs`:

- **`okf find --expand` (`expand_hits_epistemic`):** expands the top 3 BM25 seed files across 1-hop typed OKF v0.3 edges (`superseded_by` as `SUPERSEDES`, `x-kc-*` / legacy `contradicts`, `corroborates`, `extends`, `complements`, `supersedes`, and untyped links), weighted `0.85 / 0.48 / 0.35 / 0.30 / 0.25 / 0.10` with rank decay and degree damping. When a deprecated seed matches, active `SUPERSEDES` replacements have the seed demotion restored so the canonical replacement outranks the deprecated trap, and `SUPERSEDES` / `CONTRADICTS` edges surface under `Epistemic alerts:`.
- **`okf find --check-duplicate` (`check_duplicate`):** compares a candidate title against non-index, non-log concepts using exact normalization, title/stem/alias token Jaccard, and structural BM25 coverage, returning `create_safety`: `exists`, `probable`, or `unknown`.
