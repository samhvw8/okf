---
type: Design
title: okf hook, spec and guide
description: The okf subcommands that replaced okf-docs.sh and okf-stop.sh, okf spec and okf guide, the 1.2 KB skill that points at them, and what was checked against the bash originals.
tags: [hooks, spec, guide, skill, parity]
status: draft
generated: { by: claude-code/claude-haiku-5-5, at: 2026-11-28T22:00:00+07:00 }
---

# What was added

- `okf hook session-start [--no-step-aside]` (src/hook/session_start.rs): the SessionStart hook, the same job as okf-docs.sh. It points the session at the bundle, or says none exists. Finds the git root with a single pure-Rust walk up for `.git` (falling back to `git` only when `GIT_DIR` or `GIT_WORK_TREE` is set), shared with `steps_aside`, cutting latency to ~3.7 ms. An unreadable `index.md` prints `(index.md unreadable: ...)` and keeps the `<okf_docs>` pointer with exit 0.
- `okf hook stop [--no-step-aside]` (src/hook/stop.rs): the Stop hook, the same job as okf-stop.sh. It blocks a stop once when the session changed a bundle's repo without changing the bundle. Rejects `session_id` values containing `/`, `\`, or `..`, matches `jq`'s abort behavior on malformed transcript items (non-object `message`, non-string `tool_use_id`), and sorts in-process without spawning `sort`.
- `okf spec [--section <n or heading>] [--license]` (src/spec.rs): the OKF v0.2 spec, embedded byte for byte from `skills/okf/reference/SPEC.md`, with the Apache-2.0 text from `APACHE-2.0.txt`. Routed through `--part` pagination so full `okf spec` paginates cleanly while `--section` and `--license` stay single-part. Tracks fence character and length when slicing headings.
- `okf guide [topic]` (src/guide.rs): the operating guide, embedded from `skills/okf/guide.md`. Combines upstream `okf` + `validate` skill texts with all local hub rules ("Timelines are newest first", newest-first `log.md` updates, `--fix-log-order` safety rules, `--templates` / `OKF_TEMPLATES` guidance).
- `skills/okf/SKILL.md`: about 1.3 KB, with `user-invocable`, `argument-hint`, and `allowed-tools` frontmatter. Points agents to `okf guide`, `okf spec --section`, `okf init --templates "${CLAUDE_SKILL_DIR}/templates"`, and `okf validate --strict`.

# Round 3 additions (precision, steering, index, keywords, agy)

- **Precise stop hook (`src/hook/stop.rs`, `src/hook/mod.rs`, `src/log.rs`)**:
  - `okf hook session-start` records a per-session baseline (`started_at`, pure-Rust `HEAD`, dirty files + mtimes) in `$TMPDIR/okf-stop/<session>/baseline-<repo>.json`; `okf hook stop` excludes pre-existing dirty files and pre-session commits, keeping Claude transcript windows as a second filter.
  - Root `index.md` `upkeep` supports a YAML mapping (`enforced`, `ignore: [globs]`, `owner: lead|any`); default ignore skips fonts, `*.log`, lockfiles, and binaries/media/archives.
  - Concepts may declare `covers: [globs]`: when a bundle uses `covers`, `okf hook stop` names matching concepts and stays silent when none match.
  - Claude Code REPL scripts write the tool calls they made as virtual transcript entries (`isVirtual`, ids `repl_...`), all stamped when the script settles. Their window starts where the script started: the matching `<event kind="repl-eval" at=... ms=...>` settle event gives `at - ms`, else the latest real `REPL` call at or before them (0.2.2). Before, each window was about one second wide at the settle time, so a bundle update made early in a long script fell outside every window: the hook named code files the bundle already covered and missed later code changes.
  - `okf log --none "<reason>"` records a per-repo no-update entry in the hook state dir (never touching `log.md`) and satisfies the stop hook for current changes.
  - When `upkeep.owner: lead` and termctl's `registry.json` shows an active lease for the current terminal pane under a lead, the stop hook skips blocking. Block text names the exact commands (`okf log add`, `okf index`, `okf validate`, `okf log --none`).
- **`okf index [--check] [--adopt]` (`src/index.rs`)**: an `index.md` with `<!-- okf:index --> ... <!-- /okf:index -->` markers gets the generated block replaced (dated concepts newest first with ISO date prefix), leaving text outside the markers untouched. A hand-written `index.md` without markers is never given a second copy of its list (0.2.1): only concepts and sub-folders it does not link yet are appended as plain lines; `--adopt` appends the full marked block instead, to take the index over; `--check` exits 1 with missing concepts; `okf hook stop` also reports new concepts missing from their index. Not added to `okf validate` to preserve Python oracle parity.
- **Steering (`src/hook/prompt.rs`, `src/hook/session_start.rs`, `src/main.rs`)**:
  - `okf hook prompt` (`UserPromptSubmit` / agy `PreInvocation`) uses a tiered gate: HIGH injects top 3–5 section pointers with one-line snippets and applying decisions (~2,500 char cap); MEDIUM injects only concept titles; otherwise silent. Skips `<task-notification>`, `[agent-ops from ...]`, `[task ...]` and `<system-reminder>` blocks; exits 0 with no output on any error. The multi-bundle gate is in "Prompt hook at a multi-bundle root" below.
  - `okf hook session-start` steers agents to `okf find` and `okf show` before grep or cat on `.okf`.
  - Its text also says, in three short lines: `okf show` takes a line range (`path:A-B`) and a path in another bundle, and `okf find --all-bundles` searches every bundle; okf output is already bounded, so do not pipe it to head or tail; log entries are added with `okf log add`, not by editing `log.md`. These come from a usage audit of real sessions (agents piped okf to `head`, edited `log.md` by hand, and ran `sed -n A,Bp` on bundle files). The block grew by 254 bytes (631 to 885 on a fixture with a one-line index). `okf guide` carries the same points under Consume and Maintain.
  - `okf show <path>:<from>-<to>` prints a line range (1-based, inclusive; the end is clamped; a bad range is an error) under a `── path (lines A-B of N, ~tok) ──` header. It replaces `sed -n A,Bp` before an edit.
  - `okf show` infers the bundle from a filesystem path that runs through a `.okf/` folder (`bundle::split_bundle_path`: absolute, `~/`, or relative to the working directory; the deepest existing `.okf` wins). Follow-up commands in its output keep the typed path. An explicit `--bundle` wins. `okf log` takes no path, so it still needs the working directory or `--bundle`.
  - `okf find` with no concept match searches `log.md` (as `--log`) and prints the entries under `No match for "q" in concepts. From log.md (what --log searches):`. Only the human-readable path does this: `--json`, `okf batch` and the multi-bundle search are unchanged, so the evaluation sees the same output.
  - `okf show` outlines include `~tok` per section, and capped sections end with named gap pointers (`lines X-Y of path#section omitted (~N tok) — okf show path#section --all returns them`).
- **Antigravity (`agy`) and cross-harness support (`src/hook/mod.rs`, `src/hook/transcript.rs`, `plugins/agy-okf/hooks.json`)**:
  - `HookInput` normalizes stdin payloads once across harnesses (`session_id`/`conversationId`, `cwd`/`workspacePaths`, `prompt`/`lastUserInput`, `transcript_path`/`transcriptPath`, `stop_hook_active`/`continuationActive`).
  - `okf hook prompt` dedupes per `(session_id, prompt)` in **all** formats (not only `--format agy`), so `ccp hook-adapt agy PreInvocation` and retries never re-inject identical `<okf_context>`. Built-in down-scan is skipped at `$HOME` when no `okf.config.toml` is configured.
  - `okf hook prompt` names a concept at most once per session (2026-12-04). It keeps the paths it injected in `$TMPDIR/okf-prompt/<session key>.seen` and leaves them out of later answers; when nothing new is left, it is silent. `okf hook session-start` with `source: compact` deletes the file, so the concepts come back after a compaction. Before, 59% of injections in replayed sessions repeated a concept the session already had.
  - A prompt made only of conversation words (`src/hook/chatter.rs`: replies, fillers, pronouns, time words and generic verbs, English and Vietnamese) gets no injection (2026-12-04). The list was written from general language use, not from the evaluation prompts. A stricter topic-evidence gate was measured and not shipped: [chatter-gate result](/results/2026-12-04-prompt-hook-chatter-gate.md).
  - `src/hook/transcript.rs` auto-detects Claude Code (`assistant`/`user`) and `agy` (`PLANNER_RESPONSE`/`GENERIC`) JSONL transcripts regardless of `--format`, giving both native and adapted `okf hook stop` runs tool-call time windows.
  - `okf hook pre-tool` (`src/hook/pre_tool.rs`, wired on `PreToolUse` for Claude Code and agy): emits a terse reminder (`<= 75` chars) only when an agent directly edits `.okf/log.md`, runs `Grep`/`rg`/`grep`/`cat`/`head`/`tail`/`sed`/`awk` on `.okf/`, or pipes `okf ... | head`/`tail`. Silent on concept `.md` edits, `Read`/`read_file`, and `git` commands.
  - CLI consistency: `okf log add [bundle] "<text>"` and `okf index [bundle]` accept an optional positional bundle path (matching `okf validate [bundle]`, with `~` expansion in `bundle_root`), and `okf show file#anchor` falls back to alphanumeric-only slug matching (`#changing-vetjson` → `#changing-vet-json`).

The hook commands print the same bytes as the bash originals. `steps_aside` keeps bash's same-folder check (via `current_exe`) and supports `--no-step-aside` for project-local shims.

# Prompt hook at a multi-bundle root

Added 2026-12-01 in `src/hook/prompt.rs`. The single-bundle thresholds (P5) did not change.

## Multi-bundle gate

When the cwd has no bundle of its own, the hook searches every bundle below it. The single-bundle gate was calibrated on one bundle. The best score of 81 bundles clears it on almost any prompt.

So at a multi-bundle root a concept must pass its own single-bundle gate and be anchored (`multi_qualifies`):

- the prompt names the bundle's project folder (a prompt term is a token of the folder name), or
- a prompt term is in the concept's title, file name, keywords or aliases, and its BM25 score is at least 22 (`MULTI_MIN_SCORE`).

Only anchored concepts are injected. The tier is HIGH when the best anchored concept is HIGH, or an anchored HIGH decision is in the top five.

Measured at `cwd=~` (81 bundles). Silence: the first 143 lines of `tests/fixtures/non_okf_prompts.txt` (written for this, English and Vietnamese, short and long). Hit: 357 dev-split task events of `data/replay/claude/task.jsonl`; a hit is an injected path that is a gold file of the right bundle.

| Gate | Silence (n=143) | Prompts with output (n=357) | Gold hit | Hit per output |
|---|---:|---:|---:|---:|
| 0.2.2: best of all bundles through the single-bundle gate | 0.077 | 0.863 | 0.289 | 0.334 |
| HIGH only | 0.594 | 0.468 | 0.176 | 0.377 |
| Bar grows with bundle count: `s >= 10 + 2 ln K`, `s/q >= 1.4` | 0.951 | 0.266 | 0.112 | 0.421 |
| `s >= 10 + 3 ln K`, `s/q >= 1.4` | 0.979 | 0.230 | 0.109 | 0.476 |
| Project name in the prompt only | 1.000 | 0.232 | 0.129 | 0.554 |
| Best bundle beats the next by 1.5x, HIGH bar | 0.923 | 0.193 | 0.095 | 0.493 |
| `s >= 26` | 0.951 | 0.392 | 0.193 | 0.493 |
| `s >= 30` | 0.965 | 0.356 | 0.190 | 0.535 |
| `s >= 26` or name | 0.951 | 0.417 | 0.199 | 0.477 |
| Field hit and `s >= 14`, or name | 0.944 | 0.384 | 0.199 | 0.518 |
| Field hit and `s >= 18`, or name | 0.972 | 0.319 | 0.176 | 0.553 |
| **Field hit and `s >= 22`, or name (chosen)** | **1.000** | **0.303** | **0.174** | **0.574** |
| Field hit and `s >= 22`, no name rule | 1.000 | 0.269 | 0.160 | 0.594 |

How it was chosen. The 143 prompts were split in two by `md5(prompt) % 2`. `Field hit and s >= 14, or name` was tuned on one half (55 of 55 silent) and scored 80 of 88 (0.909) on the other: a fit at the edge did not hold. The floor was then moved to 22, the middle of a flat stretch (hit 0.176 at 18, 0.174 at 22, 0.171 at 26), using all 143. A fresh set of 62 prompts, written before any score was seen (lines 144 to 205 of the fixture), was scored once: 62 of 62 silent (0.2.2: 3 of 62). The plain score floors that look better in the table fail on that fresh set (`s >= 26`: 0.855, `s >= 30`: 0.871), because a long Vietnamese prompt scores 45 to 55 in a Vietnamese bundle without naming anything in a title.

Cost: gold hit at `cwd=~` falls from 0.289 to 0.174. What is injected is right more often (0.574 against 0.334 per output).

The floor was measured at one bundle count (81). It is not scaled by the number of bundles.

# Search scope from okf.config.toml

Added 2026-12-01 in `src/config.rs`. The rules and their reasons are in [the decision](/decisions/2026-12-01-search-scope-config.md). This section says what the hook and `okf find` do with it.

- `config::resolve(cwd)` returns the search set: the own bundle, child bundles down to `children` levels below the anchor (the own bundle's project folder, or the cwd when it has no bundle), the project file's `also`, and the user file's `always`. A project file's `children` never reach a bundle outside that file's folder. Project files count only under `$HOME`, and the user file is never one. `okf find` (without `--bundle`, `--workspace` or `--all-bundles`) and `okf hook prompt` both call it. `okf hook session-start` calls it too, only to name the bundles (see below). `okf show`, `log`, `validate`, `wake`, `links` and the stop hook do not.
- No valid config file: the code above runs unchanged, with the down-scan and the multi-bundle gate. `tests/fixtures/config_no_config_golden.txt` holds its output.
- Set is the own bundle alone: the single-bundle path runs. Same bytes as with no config.
- Set is empty: no output from the hook; `okf find` fails with the "no .okf/ bundle found" error. No down-scan.
- Set has other bundles: `evaluate_multi_bundle` runs with a `ScopeSet` and hands the hits to `select_scoped`. The own bundle keeps the single-bundle gate (its top hit sets the tier). A concept of any other bundle must pass its bundle's gate and be anchored (`multi_qualifies`, the same rule as the down-scan; a bundle that is its own root is named by its folder). When no other bundle has an anchored hit, `select_scoped` returns nothing and the single-bundle path answers for the own bundle, same bytes as with no config. Otherwise own hits come first, then the others by score, at most 4 files; the own bundle takes at most 3 when another bundle has a hit. The block is HIGH when the best shown concept is HIGH. Own concepts print bundle-relative; the others print a path `okf show` takes from the cwd: relative for a `.okf` folder below the cwd, else `~/...`, else absolute; a bundle that is its own root always gets `~/...` or absolute. The note of a HIGH block names the search scope.
- `okf find` with other bundles in the set: `find_multi_bundle` runs with a `FindScope`. It has no gate. It reads each bundle through its cache, honours `--context`, prints own hits without a label and with a plain `okf show` footer, and adds one line per other bundle shown (`[label] is okf --bundle <path> show <path#section>`).
- `okf hook session-start` finds the own bundle with its own walk (cwd up to the git root), as before, and takes from `config::resolve` only the other bundles in the set. When there are some, it names each one as `reason \`~/path\` [label]`. With an own bundle that is one more bullet in the usual block, before the index. When an own bundle has no valid project `okf.config.toml` and `children == 0`, it also checks for unscoped child `.okf/` bundles inside that project folder and prints a one-line note pointing to `okf config init`. With no own bundle it prints a short block that lists them and steers to `okf find` and `okf show`, inside or outside a git work tree, `$HOME` included. With no config (and no unscoped child bundles under an own bundle), a broken nearest project file with no children, or a set that is the own bundle alone, the output is byte for byte what it was (`NO_BUNDLE` inside a git work tree, nothing outside). It prints no config error: the prompt hook and `okf find` do that. It records the stop-hook baseline only for an own bundle.
- `okf hook prompt` at a folder with no own bundle and other bundles in the set needs no change: `evaluate_multi_bundle` runs with `own: None` and every hit must be anchored. This holds at `$HOME` and outside a git work tree. `tests/config.rs` checks both hooks there.
- `okf show` takes an absolute or `~/` path into a bundle root with no `.okf` in its path (`config::split_bare_bundle_path`), so those hook pointers can be read.
- Errors give one line on stderr: the first error with its file, then `(+N more: run okf config)`. The write ignores a closed stderr, and the hook still exits 0. A broken user file is as if absent. A broken nearest project file narrows the set to the own bundle (no children, `also`, `always`, outer file or down-scan).
- `okf show` tries the typed path as a file before it reads a trailing `:N` or `:N-M` as a line range, so a file name with a colon opens.
- `okf config [--json]` prints the files read, the set with a reason per bundle, and the errors. It exits 1 when there is an error. `okf config init` previews (dry-run by default) and writes (`--yes`) `okf.config.toml`, detecting child `.okf/` depth and monorepo markers and adding `also = [".okf"]` when the root also has `.okf/`.

Measured on this repo with three `always` bundles (640, 90 and 35 concepts): the hook takes 14.1 ms against 5.8 ms (median of 20), and is silent on 0.966 of the non-OKF prompt fixture in both cases. Without the anchor rule on the other bundles it was silent on 0.171. The table is in the decision.

# Checks

| Check | Result |
|---|---|
| eval/hook_diff.sh: session-start stdout and exit code against okf-docs.sh | 17 of 17 cases equal |
| eval/okf-stop.test.sh: upstream stop test, only its hook= line changed to a shim | 14 of 14 checks ok, 0 FAIL |
| eval/okf-stop-diff.test.sh: the same 14 checks, each run through the bash original and okf, bytes compared | 14 of 14 identical |
| eval/stop_transcripts.sh: stop hook on 5 copies of real transcripts (one per project, older than an hour) | 5 of 5 identical, all with empty output |
| eval/spec_identity.sh: okf spec and --license against the upstream files, section slice, error exit | 6 of 6 pass |
| `okf` prefilter parity (eval/prefilter_check.py) | 0 of 1,720 differ |
| Self-test top-1 (eval_usage.py, n=3,925) | 0.9832 (bar 0.9825). Baseline binary: 0.9832 |
| hyperfine, session-start, real bundle repo, 40 runs | bash 49.4 ms ± 3.9; okf 3.7 ms ± 0.3 (target ≤ 5 ms) |

The real-transcript run gives no block in any copy. It shows that the parse and the window logic run without error, but it does not compare a block's bytes. The differential shim does that, on the 14 test scenarios.

# Known differences from the bash originals

- A relative cwd that does not exist: the bash walk loops forever until its 5 s timeout. okf stops at the first repeat.
- Stop, unreadable transcript: okf prints one line to stderr and goes on as if the transcript were empty. bash exits 0 with no output.
- Stop, state folder that cannot be created, or a marker that cannot be written: okf exits 1 with one line on stderr. bash exits 0 with no output.
- Stop, state: bash keeps working files (calls, roots, windows) in its state folder. okf keeps only the marker, under the same name (SHA-1 of the root, first 16 hex characters), so the two hooks share markers.
- Stop, an awk comparison against an unset folder time, reached only when the session's start time is 0 and a deleted file has no existing folder: not replicated. No output difference was found.
- `okf spec` without `--section` paginates through `--part` (same 20,000-char / 500-line transport bound as other long outputs). `--section` and `--license` fit in one part and remain byte-identical.

# Runs

Nothing new runs. The hooks still point at the bash scripts. Switching `hooks.json` to `okf hook` is a separate change for the owner. `okf.config.toml` is read only; no command writes it.
