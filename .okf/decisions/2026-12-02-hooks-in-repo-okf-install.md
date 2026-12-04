---
type: Decision
title: Hooks and adapters live in this repo; okf install puts them in place
description: 2026-12-02 - the hook items, one plugin for Claude Code and Codex, and the opencode, omp, pi and agy adapters ship from this repo and call the okf binary directly; okf install uses ccp when it is there, else each harness's own install route, and never edits a file another program owns.
tags: [hooks, install, plugin, ccp]
keywords: [okf install, okf uninstall, hooks.json, claude plugin, codex plugin, marketplace, ccp, codex, opencode, omp, pi, agy, adapter]
status: draft
generated: { by: claude-code/claude-fable-5-2, at: 2026-12-02T23:35:00+07:00 }
---

# Decision

The files that wire okf into an agent harness live in this repo, not in a user's dotfiles. Each one runs `okf hook <name>` directly. `okf install` puts them in place.

# Layout

| Path | What it is | Who reads it |
|---|---|---|
| `hooks/okf/hooks.json` | SessionStart, UserPromptSubmit, and PreToolUse | ccp (a hub hook item) |
| `hooks/okf-stop/hooks.json` | Stop | ccp. A separate item, so a profile with its own stop gate can leave it out. |
| `hooks/hooks.json` | All four events | Claude Code and Codex (the plugin's hooks) |
| `.claude-plugin/plugin.json`, `marketplace.json` | The repo is a plugin and its own marketplace. Codex reads the same two files. | `claude plugin`, `codex plugin` |
| `skills/okf/` | The skill | ccp, the Claude Code plugin, `okf install` |
| `plugins/agy-okf/` | `plugin.json`, `hooks.json` | agy |
| `plugins/opencode-okf/okf.ts` | Plugin: session-start once, prompt each turn | opencode |
| `plugins/omp-okf/okf-docs.ts` | Extension: the same two hooks | omp |
| `plugins/pi-okf/okf-docs.ts` | Extension: the same two hooks | pi |

No wrapper script. The three bash wrappers this replaces set `OKF_CACHE_DIR` and `OKF_TEMPLATES` and looked for the binary. A hook process inherits the user's environment, so the cache folder is the user's setting, not the hook's; no hook reads the templates; and a missing binary is a failed hook command, which no harness treats as a block.

A test (`every_shipped_hook_command_is_a_real_okf_hook`) checks that every command in these files is an `okf hook` subcommand of the built binary, that `hooks/hooks.json` equals the two items together, and that no adapter names a path under `.ccp`.

# okf install

`okf install` prints a plan and changes nothing. `--yes` applies it. `--check` compares the installed files with the binary and exits 1 on a difference. `okf uninstall` reverses it.

| Harness | With ccp | Without ccp |
|---|---|---|
| Claude Code | `ccp install samhvw8/okf skills/okf hooks/okf hooks/okf-stop --link <profile>` (`--no-stop` leaves the Stop item out) | `claude plugin marketplace add samhvw8/okf`, then `claude plugin install okf@okf` |
| Codex | The same as without ccp: ccp does not port to Codex. | `codex plugin marketplace add samhvw8/okf`, then `codex plugin add okf@okf`. Codex runs a hook only after the user trusts it once with `/hooks`. |
| opencode | The plugin file. ccp mirrors the skill. | The plugin file and `skills/okf/` |
| omp | The extension file. ccp mirrors the skill. | The extension file and `skills/okf/` |
| pi | The same as without ccp: ccp carries only the output style to pi. | The extension file and `skills/okf/` in `~/.pi/agent` (or `$PI_CODING_AGENT_DIR`) |
| agy | Nothing: ccp ports linked hooks and skills. | `~/.gemini/config/plugins/okf/` (hooks and the skill) |

- **Ownership.** okf runs the owner's command for anything the owner manages (ccp items, Claude Code plugins). It writes only files and folders of its own, each from the copy built into the binary, so they match its version.
- **Its own mark.** A file okf writes starts with `// Installed by okf install`; a folder holds `.okf-install`. A target without the mark, or a symlink, is reported as `NOT OURS`, left as it is, and makes the run exit 1. `--force` replaces it.
- **The profile.** With ccp, the profile is the one `ccp which` names, because `--link .` fails in a shell with no active profile.
- **What ccp already has.** `ccp install` refuses an item its hub holds. So okf reads the ccp folder (it never writes there): an item that comes from this repo gets `ccp source update samhvw8/okf`, and `ccp link <profile> <item>` when the profile lacks it; only a missing item goes to `ccp install`. A hub item with the same name from another place is left as it is and reported. `okf uninstall` runs `ccp unlink <profile> <item>` for the linked items. Found on the first real install (2026-12-03): 0.3.0 failed on a machine that had the skill, and its unlink command lacked the profile.
- **Harness names.** `--harness` takes `claude`, `ccp`, `codex`, `opencode`, `omp`, `pi` and `agy`. `ccp` is Claude Code through ccp only: without ccp it is skipped, not replaced by the plugin.
- **The binary.** `okf install` does not install okf itself. `install.sh` and mise do that.

# Checked

2026-12-02, all in sandbox folders; the real machine was not changed.

| Check | Result |
|---|---|
| `claude plugin validate .` | Passed, with one advice (a README install line) |
| Real `claude plugin marketplace add` and `install`, sandbox config folder, scratch copy of the repo | Installed: 1 skill, 3 hooks (SessionStart, UserPromptSubmit, Stop) |
| Real ccp 0.64.0, sandbox home | `ccp install samhvw8/okf skills/okf hooks/okf hooks/okf-stop --link default` linked 3 items; the generated `settings.json` holds `okf hook session-start`, `okf hook prompt`, `okf hook stop` |
| The old wrapper against the direct command, same input | The same bytes for session-start (3,199) and prompt (1,205) |
| `okf install`, `--check`, `uninstall` in a sandbox home | Tests in `tests/cli.rs`; after uninstall the home folder is as before |
| Real codex-cli 0.173.0, sandbox `CODEX_HOME`, scratch copy of the repo (2026-12-03) | `codex plugin marketplace add` read `.claude-plugin/marketplace.json`; `codex plugin add okf@okf` reported `installed, enabled`; both commands are safe to run twice |
| Real pi 1.7.0 with `plugins/pi-okf/okf-docs.ts`, stopped before the model request (2026-12-03) | The system prompt ends with the `<okf_docs>` text; the prompt adds one hidden `okf-context` message |

Not checked: a live session in each harness with the new files; the opencode, omp and agy files load in their harness (they are the dotfiles versions with the script path replaced by the binary); a Codex session that runs the hooks, and `okf hook stop` on a Codex transcript (the stop check reads a Claude Code transcript for the time of each tool call).

# The skill's commands

The skill takes a word after `/okf`: `setup`, `update`, `config`, `init`, `stale`, `changed`, `validate`. `skills/okf/reference/commands.md` holds one row for each, and each row starts with a command of the binary. `SKILL.md` only points at that file, so it stays small. `/okf setup` is `okf install` with the plan shown to the user first.

# What stays outside this repo

A stop gate that also runs other checks (the owner's `stop-gate` runs `verify-stop` too) is the user's. It calls `okf hook stop`.

# Runs

Nothing new. The hooks are the same three commands the wrappers ran.
