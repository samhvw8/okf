---
type: Decision
title: Stat-validated per-bundle index cache (.okfcache)
description: 2026-11-28 - Cache the parsed metadata, link graph, and inverted BM25 postings in <bundle>/.okfcache/ with stat + content-hash validation, worktree seeding, build-time schema key, spot audits, and verify-what-you-show.
tags: [search, cache, performance, architecture]
status: stable
generated: { by: human:samhv, at: 2026-11-28T00:35:00+07:00 }
---

# Decision

`okf` writes a binary index cache under `<bundle>/.okfcache/` (inside the `.okf/` folder), with a `.okfcache/.gitignore` whose only line is `*` so git ignores the cache with no change to any repository's `.gitignore`. The loader skips dot folders, so `.okfcache/` is never indexed or shown in `wake`.

Supersedes [Lexical search first, no index file](/decisions/2026-11-27-lexical-first-no-index.md).

# Validation and Safety

No daemon and no file watcher run in the background. On every `find`, `wake`, or `links` call:

- **Stat + content-hash validation**: Every `.md` file is statted (`size`, `mtime_ns`, `ctime_ns`, `inode`), using `getattrlistbulk` on macOS and parallel `stat` elsewhere. Files whose stats match and whose mtime is older than 2 seconds before the cache write are trusted without reading. Changed or racy (< 2 s) files are read and hashed with `xxh64`: same hash reuses cached entries and refreshes stamps (covering copy, clone, checkout, touch); different hash re-parses and re-tokenizes only those files.
- **Worktree seeding**: On cold start in a linked git worktree, `okf` copies the main worktree's `.okf/.okfcache` via `git rev-parse --git-common-dir` and validates it with the same stat/hash rules.
- **Build-time schema key**: `build.rs` hashes `src/search.rs`, `src/bundle.rs`, `src/graph.rs`, and the `rust-stemmers` version from `Cargo.lock`, combined with `FORMAT_VERSION` and cache magic (`OKFCACH4`) at runtime. Stale caches rebuild cleanly.
- **Verify-what-you-show**: Before printing `find` results, `okf` re-stats every shown hit and related file; any mismatch re-indexes and re-ranks before output.
- **Spot audit**: Each warm run re-reads, hashes, parses, and tokenizes 3 random cached files and compares them to the cache. Any mismatch deletes the cache, appends a line to `.okfcache/audit.log`, and rebuilds.
- **Integrity and fallback**: Full `xxh64` payload checksum, atomic temp+rename writes, silent uncached fallback on read-only folders, and silent rebuild on corruption.

# Why

On a 2,388-file bundle , warm `okf find` drops from 62.1–89.8 ms wall (336–431 ms CPU) to 7.4–11.7 ms wall (6.9–11.2 ms CPU) — 7.7–8.4× faster wall and 38–48× less CPU — with 0 ranking differences across all 1,720 replayed transcript events and 1,000/1,000 fuzz rounds.
