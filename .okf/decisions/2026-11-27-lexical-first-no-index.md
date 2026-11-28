---
type: Decision
title: Lexical search first, no index file
description: 2026-11-27 - okf find ranks with BM25 computed at query time from the bundle files; no index file beside the bundle and no embeddings until a measurement shows lexical search misses what embeddings would find.
tags: [search, architecture]
status: deprecated
generated: { by: claude-code/claude-opus-5-5, at: 2026-11-27T00:30:00+07:00 }
---

> Superseded by [Stat-validated per-bundle index cache (.okfcache)](/decisions/2026-11-28-stat-validated-okfcache.md).

# Decision

`okf` loads the bundle on every command and ranks in memory. It writes nothing beside the bundle.

# Why

- Load and rank take 40 ms on a typical bundle and 240 ms on the largest (2,381 files, 5 MB). That is fast enough for a CLI call and a hook.
- Update 2026-11-27: with parallel read, parse and index build, `find` takes 11 ms (termctl), 21 ms (a 150-file bundle) and 87 ms (2,388 files). The decision holds: an index file would save at most those milliseconds and add a sync step.
- No index means nothing to keep in sync, nothing to gitignore, and no stale results.
- Lexical BM25 already beats grep on the [replay](/results/2026-11-27-transcript-replay.md).

# Open

Embeddings, for questions worded unlike the bundle, need a local model (`libs/candle-embeddings`, EmbeddingGemma 2). None is in the Hugging Face cache on this Mac. Embeddings would need a cache of vectors, so this decision would then need a sidecar folder. The owner has not chosen where it goes: `.okf/.index/` or a sibling `.okf-index/`.
