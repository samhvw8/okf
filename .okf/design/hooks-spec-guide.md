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
  - `okf hook prompt` (`UserPromptSubmit` / agy `PreInvocation`) uses a tiered gate: HIGH injects top 3–5 section pointers with one-line snippets and applying decisions (~2,500 char cap); MEDIUM injects only concept titles; otherwise silent. Skips `<task-notification>`, `[agent-ops from ...]`, `[task ...]`, and `<system-reminder>` blocks; exits 0 with no output on any error.
  - `okf hook session-start` steers agents to `okf find` and `okf show` before grep or cat on `.okf`.
  - `okf show` outlines include `~tok` per section, and capped sections end with named gap pointers (`lines X-Y of path#section omitted (~N tok) — okf show path#section --all returns them`).
- **Antigravity (`agy`) support (`--format agy`, `plugins/agy-okf/hooks.json`)**: `session-start`, `prompt`, and `stop` accept camelCase agy payloads (`conversationId`, `cwd`, `workspacePaths`, `transcriptPath`, `lastUserInput`, `continuationActive`) and emit agy `injectSteps` (`systemMessage`) or `{"decision":"continue","reason":...}`.

The hook commands print the same bytes as the bash originals. `steps_aside` keeps bash's same-folder check (via `current_exe`) and supports `--no-step-aside` for project-local shims.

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

Nothing new runs. The hooks still point at the bash scripts. Switching `hooks.json` to `okf hook` is a separate change for the owner.
