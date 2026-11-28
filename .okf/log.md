# Update Log

<!-- Newest first, like git log: add a new date section directly below this comment, and a new entry at the top of its date. -->

## 2026-11-28
* **Update**: Moved eval/ (benchmarks, judges) and the drift task to the private okf-evals repo with the benchmark data; this repo keeps the code, tests, skill and bundle.
* **Update**: Release setup: GitHub Actions builds macOS and Linux (arm64, amd64) archives plus a skill archive and SHA256SUMS on a v* tag; install via mise (github:samhvw8/okf), curl (install.sh, checksum-verified, --skill DIR) or cargo; the skill moved to skills/okf for ccp; MIT LICENSE and NOTICE added.
* **Fix**: review fixes across validate, init, guide, spec, hooks, and bundle parsing: ported hub `log.md` order/duplicate warnings and safe `--fix-log-order` (`log_reordered`/`log_refused`), fixed YAML 1.1 parity (`!!bool`, bigints, quoted U+2028/2029/0085, unreadable folders, `--max-warnings -1`), symlink escape guards on all in-place writers, `init` control-char YAML escaping, restored local newest-first rules in `guide.md` and `SKILL.md` frontmatter, paginated `okf spec`, cut `okf hook session-start` to 3.7 ms via pure-Rust `.git` walk, hardened `okf hook stop` (`session_id` validation, malformed transcript parity, in-process sort), and unified `bundle.rs` onto `yaml11::safe_load` (0/1,720 prefilter diffs, 0.9832 top-1) — [validate](/design/validate.md), [hooks, spec and guide](/design/hooks-spec-guide.md).
* **Update**: okf hook session-start and stop (byte-equal to okf-docs.sh; stop passes its own tests and matches the bash output), okf spec and okf guide (upstream SPEC.md and skill texts embedded), and a 1.2 KB skills/okf/SKILL.md — [hooks, spec and guide](/design/hooks-spec-guide.md).
* **Creation**: [okf validate, init and template](/design/validate.md) - ported okf_validate.py and okf_init.py to the Rust CLI; templates are read at run time from skills/okf/templates; judged by eval/validate_diff.py.
* **Performance**: [stat-validated .okfcache](/decisions/2026-11-28-stat-validated-okfcache.md) - added memory-mapped inverted .okfcache with macOS getattrlistbulk, adaptive rayon, mimalloc, FxHash, and exact phrase bound (warm 62->7.4ms on a 2,388-file bundle, 48x less CPU; 0 diffs on 1,720 events and 1,000 fuzz rounds).

## 2026-11-27
* **Update**: Opt-in .okfignore: find and wake skip listed folders (wake says what it skipped), --all includes them; nothing reads or parses ignored files — [getting started](/getting-started.md).
* **Update**: [ranking](/design/ranking.md) - proved search prefilter (0/1720 diffs), handled Snowball -ying exceptions, and added CLI tests.
* **Update**: Parallel load and index build (rayon) plus a stem cache: find on the 2,388-file bundle 246 → 87 ms, a 150-file bundle 48 → 21 ms; replay scores unchanged — [getting started](/getting-started.md).
* **Fix**: Link resolution (absolute folders, ../, .okf/ prefix, titled links), *-index.md concepts, case-insensitive deprecated, no related/hit duplicates in batch; removed the no-op index edge weight; drift cases de-duplicated (n=12) — [results](/results/2026-11-27-transcript-replay.md#graph-prior-and-drift-cases).
* **Update**: Link graph with a PageRank prior and a check-before-changing list of linked decisions in find; drift eval (eval/drift.py) and omp/agy replay — [ranking](/design/ranking.md#graph), [results](/results/2026-11-27-transcript-replay.md#graph-prior-and-drift-cases).
* **Update**: Added word-search and plain BM25 arms to eval/run.py; results in /results/2026-11-27-transcript-replay.md. okf find beats plain BM25 on both event sets.
* **Creation**: first version of the okf CLI (wake, find, show, links, log) — [getting started](/getting-started.md), [ranking](/design/ranking.md), [replay results](/results/2026-11-27-transcript-replay.md), [decision](/decisions/2026-11-27-lexical-first-no-index.md).
