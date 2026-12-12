---
type: Decision
title: Expose okf as a public Rust library crate
description: Split okf into a library crate (okf::search, okf::cache, okf::bundle, okf::yaml11, okf::validate) plus an optional cli feature holding clap, mimalloc, and ignore so downstream Rust tools share BM25, .okfcache, RRF, and YAML 1.1 without reimplementing them.
tags: [architecture, library, bm25, cache, api]
status: stable
generated:
  by: human:samhv
  at: '2026-12-12T20:18:00+07:00'
---

# Context

Downstream tools such as `ideabank` needed field-weighted Snowball BM25, `.okfcache` memory-mapped search, OOV fuzzy expansion, RRF fusion, and safe YAML 1.1 frontmatter parsing over OKF bundles. Reimplementing stemming, tokenization, and frontmatter splitting in every consumer duplicates ranking logic and drifts from `okf`'s tuned constants.

# Decision

- Expose `src/lib.rs` exporting `bundle`, `cache`, `changes`, `config`, `graph`, `search`, `timeline`, `usage`, `validate`, and `yaml11` (with `#[doc(hidden)] pyc`).
- Gate CLI-only dependencies (`clap`, `mimalloc`, `ignore`) and CLI-only modules behind `[features] default = ["cli"]` and `[[bin]] name = "okf" required-features = ["cli"]` so callers depending on `okf = { ..., default-features = false }` link only library code without a global allocator override.
- Add non-invasive file-level search & fusion helpers (`FileHit`, `FusedScore`, `dedup_file_hits`, `rrf_fuse`, `Index::search_files[_fuzzy]`, `LoadedCache::search_files[_fuzzy]`, `bundle::strip_generated_blocks`) without modifying any ranking constant, tokenizer rule, or `.okfcache` binary format.

# Consequences

- Consumers get identical `.okfcache` warm-search speed, diacritic/CJK tokenization, and OOV typo/prefix expansion in one dependency line.
- `okf` CLI behavior, binary flags, and held-out ranking metrics stay byte-for-byte unchanged (`tests/lib_api.rs` and `cargo test --release` verify both `cli` and `--no-default-features`).
