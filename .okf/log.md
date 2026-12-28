# Update Log

<!-- Newest first, like git log: add a new date section directly below this comment, and a new entry at the top of its date. -->

## 2026-12-28
* 13:37 **Release**: Release v0.6.1: unified raw/ plane policy, hardened correct/dedup/stale --drift, match_name_boost and filtered non-OR doc-union coverage with 0/12 held-out regressions and 1,720/1,720 cache parity
* 11:36 **Fix**: Recall & raw-plane parity: excluded raw/ and anchor notes from expand seeds (`expand_hits_epistemic_with_opts`) and `check_duplicate`, aligned opt-in epistemic edge weights with `typed_degree` damping, added `match_name_boost` length-aware gating, and added filtered non-OR doc-union coverage with exact cache parity (starter-vault `--expand` R@1 `64.5% -> 90.3%`, MRR `0.798 -> 0.946`, Dep Win `100.0%`, Fact@3 `100.0%`, 0 raw/ leaks, `1,720/1,720` cache-parity, 0/12 held-out regressions)
* 00:21 **Fix**: Slice 1 hardening: unified raw/ policy, fenced okf show, validate raw/ skip, correct span masking/generated.by/plan mode, symmetric dedup, stale --drift epistemic edges, expand filter/JSON parity, camelCase stemmer

## 2026-12-27
* 07:01 **Release**: Release v0.6.0: graph audit, epistemic expansion, verify/correct/dedup/sanitize/merge-driver, portable links, and 10 adapted skills
* 00:05 **Fix**: Fix okf index (--bundle, raw/ skip, %20 links), okf correct explicit backticks, and skill playbook drifts from E2E tests

## 2026-12-26
* 23:54 **Feature**: Adapt all 10 knowledge-compiler skills into skills/okf/reference/workflows/ playbooks and standalone skills/wikiskill/
* 17:12 **Fix**: Bypass output pagination for graph/verify/correct --json so large bundles emit valid JSON
* 16:41 **Feature**: Added Tier-1 knowledge-compiler ports: okf dedup (two-phase SHA-256 CAS merge), okf sanitize (shadow-normalized DLP/air-gap scan), okf merge-driver (log.md/index.md 3-way union), raw/ untrusted-source fencing (--fence-untrusted), cross-agent okf install (agents, gemini) + gemini-extension.json, and okf validate --portable-links
* 12:56 **Feature**: Adopted knowledge-compiler v1.4.6 lessons: RFC 3986 %20 link decoding, OKF v0.3 trust tiers and fail-closed stale_after (plus standalone okf stale and --drift), opt-in okf find --expand and --check-duplicate, okf graph (--mentions, --json, offline --html), okf verify, okf correct dry-run/CAS tri-state sweep, and code-fence-safe log::add_entry; zero new crates, zero daemons, default ranking unchanged

## 2026-12-12
* 20:18 **Creation**: Expose okf as a public Rust library crate (okf::search, okf::cache, okf::bundle, okf::yaml11, okf::validate)

## 2026-12-07
* 16:19 **Release**: Release 0.5.0: OKF v0.3 spec and validator upgrade, okf config init for monorepos/workspaces, session-start child-bundle hint, and project renamed to okf tool
* 12:02 **Update**: Added okf config init, session-start monorepo hint, and updated okf/project-bootstrap skills for monorepo config setup

## 2026-12-05
* 00:11 **Release**: Release 0.4.0: bounded usage-prior and co-access ranking, CJK/Hangul bigrams and OOV fuzzy/subword fallback in okf find, PreToolUse reminder hook, session-level prompt dedupe, conversation-word silence, cross-bundle session-start, and unified HookInput / agy transcript parsing.

## 2026-12-04
* 23:05 **Addition**: Added bounded per-bundle usage-prior and co-access ranking (`src/usage.rs`, `.okfcache/usage.log` < 16 KB, updated silently on `okf show`, opt-out via `OKF_NO_USAGE=1`, two-phase exact parity across `LoadedCache` and `Index`, cold-topic and prompt-hook silence guards): causal replay MRR lifts dev `0.6077 -> 0.6662` (+0.0585), held-out `claude/test` `0.6059 -> 0.6514` (+0.0455, task `0.5752 -> 0.6476`), and cold-start `fresh/test` `0.6681 -> 0.6891` (+0.0210) at +0.08 ms warm overhead and 0 static regression — [ranking](/design/ranking.md#usage-prior), [usage-prior results](/results/2026-12-04-usage-prior.md)
* 18:30 **Update**: Added CJK/Hangul bigram tokenization (`OKFCACH4`) and OOV-only diacritic/prefix/DL1/substring fallback in `okf find` (off in `okf hook prompt` and `okf batch` to preserve held-out scores and prompt-hook silence)
* 16:16 **Update**: okf hook prompt names a concept at most once per session (reset on compaction) and is silent on prompts made only of conversation words; held-out repeats 1,174 -> 0, fixture silence 0.921 -> 0.934, gold-hit 0.4048 -> 0.4029 (one conversation-only event); a stricter topic gate waits for an owner decision — [chatter-gate result](/results/2026-12-04-prompt-hook-chatter-gate.md), [hooks, spec and guide](/design/hooks-spec-guide.md)
* 16:13 **Update**: Added ultra-short PreToolUse hook (okf hook pre-tool) wired into hooks.json and plugins/agy-okf/hooks.json
* 11:39 **Update**: okf hook session-start names the other bundles okf.config.toml puts in the search scope (always, also, children), also in a folder with no .okf/; no config keeps the old bytes. Tests in tests/config.rs cover session-start and the prompt hook at $HOME, a plain folder and a git work tree. See [hooks, spec and guide](/design/hooks-spec-guide.md).
* 11:01 **Update**: Unified HookInput across hooks, extracted auto-detecting src/hook/transcript.rs (Claude + agy), enabled format-independent prompt dedupe, skipped built-in $HOME down-scan, and added positional bundle support for log add/index plus normalized anchor fallback in show

## 2026-12-03
* 18:15 **Update**: Release 0.3.3: `okf stale` reads a file's creation time with `statx` on Linux, so `added` works in the musl release builds. 0.3.2 has a tag and no release: its Linux build failed the test for this.
* 17:24 **Update**: Release 0.3.2: the session-start hook line for `okf stale` says added, changed or deleted; the skill's search-scope reference points at the example config files.
* 17:23 **Addition**: Added `examples/okf.config.user.toml` and `examples/okf.config.project.toml`, linked from the README; a test (`the_example_config_files_are_valid`) runs `okf config` on both.
* 11:14 **Update**: `okf stale` marks each file `added`, `changed` or `deleted` since the knowledge it is compared with, finds deleted files from git, and counts a submodule as one entry. Checked on 85 bundles: same files and times as 0.3.1, and 554 of 554 sampled marks agree with git's trees. Also proven live: `claude plugin install okf@okf` from the public marketplace, and an agy turn with the okf plugin (all three hooks ran).
* 07:48 **Fix**: okf install with ccp: an item ccp already has is updated and linked, not installed again (0.3.0 failed there); okf uninstall names the profile for ccp unlink; version 0.3.1 — [hooks and install decision](/decisions/2026-12-02-hooks-in-repo-okf-install.md)
* 07:30 **Addition**: The skill takes /okf setup, update, init, stale, changed and validate (skills/okf/reference/commands.md); the session-start text names okf changed and okf stale; the README has a quick start and a prompt to give an agent; version 0.3.0 — [hooks and install decision](/decisions/2026-12-02-hooks-in-repo-okf-install.md)
* 06:52 **Addition**: okf install also covers Codex (the same plugin, through codex plugin) and pi (an extension file and the skill); --harness takes ccp as a name — [hooks and install decision](/decisions/2026-12-02-hooks-in-repo-okf-install.md)
* 06:52 **Addition**: okf stale lists code that changed after the knowledge that describes it: every file of the folder that holds .okf/, .gitignore followed, times from git commits; --check exits 1, --files prints the files read — [stale decision](/decisions/2026-12-03-okf-stale.md), [getting started](/getting-started.md)

## 2026-12-02
* 23:33 **Addition**: Hooks and adapters ship from this repo and call okf hook directly (hooks/okf, hooks/okf-stop, a Claude Code plugin, plugins/opencode-okf, plugins/omp-okf); okf install puts the skill and hooks in place through ccp or each harness's own route, okf uninstall removes them — [hooks and install decision](/decisions/2026-12-02-hooks-in-repo-okf-install.md)
* 22:55 **Addition**: okf changed reads git for the part of a window that is older than the bundle's journal: commits, and uncommitted edits by their file time — [change journal decision](/decisions/2026-12-02-change-journal.md)
* 22:21 **Addition**: okf changed --since <time> lists added, changed and removed files and sections, and the log.md entries of the window, for every bundle okf find searches; it reads a journal okf keeps in the cache folder, so no git is needed — [change journal decision](/decisions/2026-12-02-change-journal.md), [getting started](/getting-started.md)
* 15:19 **Addition**: okf find --query '<query>' takes weights and filters in one string: word^3, +word, -word, "a b", -"a b"; a plain okf find reads none of it and scores as before — [ranking](/design/ranking.md#query-syntax), [getting started](/getting-started.md)
* 11:48 **Addition**: okf show takes several targets in one call and prints a short file whole (up to 100 lines); okf find names query words no concept holds; --context no longer drops a section that matches query and context; okf show path:0 is an error — [getting started](/getting-started.md), [ranking](/design/ranking.md)
* 07:04 **Addition**: symlink_guard in the user okf.config.toml (default true): false lets a bundle read symlinks that lead out of it; a project file cannot set it; okf config reports it — [search scope decision](/decisions/2026-12-01-search-scope-config.md).
* 06:16 **Fix**: A symlinked file or folder inside a bundle that leads out of the bundle is no longer read by okf find, wake, show, the prompt hook or the session-start index; symlinks that stay inside still work — [search scope decision](/decisions/2026-12-01-search-scope-config.md).
* 00:04 **Addition**: okf.config.toml sets the search scope of okf find and okf hook prompt: a user file (always, children) and the nearest project file (children, also, always = false); a project file reaches nothing outside its folder; okf config prints the set and the errors; with no file the behaviour is unchanged — [search scope decision](/decisions/2026-12-01-search-scope-config.md), [hooks, spec and guide](/design/hooks-spec-guide.md).

## 2026-12-01
* 22:18 **Addition**: okf show takes a path into another bundle and a line range (path:A-B); okf find searches log.md when concepts have no match; the session-start text and the guide name these and say okf output needs no head — [getting started](/getting-started.md).
* 22:18 **Fix**: okf hook prompt at a folder with many bundles: a concept is injected only when the prompt names its project, or a prompt term is in its title, file name, keywords or aliases and its score is at least 22 (silence on non-OKF prompts 0.05 -> 1.00 on a fresh set, cross-repo gold hit 0.289 -> 0.174) — [hooks, spec and guide](/design/hooks-spec-guide.md).
* 21:02 **Update**: Ranking ceiling run: lexical changes (rank fusion, learning to rank, a file-level tf boost) do not hold on a fresh holdout and were not kept; a usage prior and embeddings do, and wait for an owner decision — [ranking ceiling](/results/2026-12-01-ranking-ceiling.md).

## 2026-11-30
* 15:53 **Update**: README charts (docs/tokens.svg, accuracy.svg, speed.svg) for okf vs grep, okf_validate.py and the bash hooks — [okf vs the tools it replaced](/results/2026-11-30-okf-vs-old-tools.md).
* 15:40 **Update**: README gets a "What you gain" section: okf find vs grep, okf validate vs okf_validate.py, okf hooks vs the bash hooks, with measured numbers — [okf vs the tools it replaced](/results/2026-11-30-okf-vs-old-tools.md).

## 2026-11-29
* 21:23 **Fix**: okf hook stop: tool calls a Claude Code REPL script wrote (virtual transcript entries, stamped at settle) get a window from the script's start (repl-eval settle event, else the latest REPL call), so a bundle update early in a long script counts; replayed on the real transcript, the false block on src/bundle.rs, src/index.rs and src/timeline.rs is gone and the missed src/hook/stop.rs change is caught — [hooks, spec and guide](/design/hooks-spec-guide.md).
* 21:02 **Update**: Timelines are newest first, checked like log.md: okf validate warns on oldest-first dated index entries, dated lists, date tables and timed log entries; --fix-timelines sorts them; okf log add stamps HH:MM and okf index writes YYYY-MM-DDTHH:MM when two dated concepts share a date; the guide says so (same date, add the time). Version 0.2.2 — [validate](/design/validate.md).
* **Fix**: okf index no longer appends a second copy of a hand-written index: without markers it adds only the missing concepts and sub-folders; --adopt takes the index over with the generated block. Version 0.2.1.
* **Fix**: agy prompt hook answers each user input once per conversation (PreInvocation runs before every model call); agy plugin gets its required plugin.json; README names agy's real plugin folder; version 0.2.0.
* **Update**: Calibrated `okf hook prompt` gate on the dev replay split (`P5`: HIGH `score >= 10.0 & score/q >= 1.4`, MEDIUM `score >= 6.0 & score/q >= 0.8`, raising dev gold-hit 0.157 -> 0.385 at 0.958 no-gold silence), attached primary `#section` on grouped HIGH lines, and added `okf guide` pointer to `session-start` — [prompt-hook gate sweep](/results/2026-11-29-prompt-hook-gate-sweep.md).
* **Update**: Round 3 precision, steering, indexing, keywords, and agy support: session-start baseline (`dirty` + `HEAD`) and steering to `okf find`/`okf show`, stop hook `upkeep` mapping + default ignores + `covers` globs + `okf log --none` + `owner: lead` agent-ops worker detection + unindexed concept check + exact-command block text, `okf index [--check]` with `<!-- okf:index -->` blocks, `okf hook prompt` tiered gate (`UserPromptSubmit` / agy `PreInvocation`), `okf show` `~tok` outlines and named gap pointers, `keywords`/`aliases` indexing + `okf keywords suggest`, and `--format agy` + `plugins/agy-okf/hooks.json` — [hooks, spec and guide](/design/hooks-spec-guide.md), [ranking](/design/ranking.md).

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
