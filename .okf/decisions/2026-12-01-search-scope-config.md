---
type: Decision
title: Search scope comes from okf.config.toml
description: 2026-12-01 - okf find and okf hook prompt search the cwd's own bundle plus the bundles a user file and a project file name; a project file reaches nothing outside its folder; with no file the old behaviour stays.
tags: [search, hooks, config, security]
keywords: [okf.config.toml, search scope, always, children, also, leak rule]
status: stable
generated: { by: claude-code/claude-fable-5-2, at: 2026-12-02T00:10:00+07:00 }
---

# Decision

`okf find` (without `--bundle`, `--workspace` or `--all-bundles`) and `okf hook prompt` take their search set from two files named `okf.config.toml`. One function, `config::resolve` in `src/config.rs`, builds the set for both. `okf config` prints it. Amended 2026-12-07: `okf config init` previews and (with `--yes`) writes `okf.config.toml` from detected child bundles or monorepo markers; `okf hook session-start` prints a one-line hint when a folder has an own bundle, unscoped child `.okf/` bundles, and no valid project `okf.config.toml`.

1. **User file**: `$XDG_CONFIG_HOME/okf.config.toml` (an absolute `XDG_CONFIG_HOME`), else `~/.config/okf.config.toml`.

   ```toml
   always = ["~/notes/knowledge", "~/infra/.okf"]  # searched from everywhere
   children = 0                                     # default depth, 0 to 4
   symlink_guard = true                             # default; false lets a bundle's symlinks reach outside it
   ```

2. **Project file**: the nearest `okf.config.toml` from the cwd up to `$HOME`. Project files count only under `$HOME`: a file in `$HOME` itself is read, a file above it never is, and when the cwd is outside `$HOME`, or `HOME` is unset or empty, no project file is read at all. The user file is never taken for a project file, also when a symlink leads to it.

   ```toml
   children = 1                 # wins over the user file's default
   also = ["libs/shared/.okf"]  # extra bundles inside this folder
   always = false               # do not add the user file's always list here
   ```

# The search set

At a cwd the set is, in this order, with duplicates removed by canonical path:

1. **own**: the nearest `.okf/` from the cwd up to the git root (`bundle::discover`, unchanged).
2. **child**: every `.okf/` at most `children` levels below the anchor folder. The anchor is the project folder of the own bundle (the parent of its `.okf/`) when the cwd has an own bundle, also when the cwd is deeper inside that project. It is the cwd when there is no own bundle. Level 1 is a direct sub-folder. When a project file gives the depth, child bundles also stay inside that file's folder: if the own bundle sits above it, the scan starts at the project file's folder instead. When the user file gives the depth, the anchor is as above. The scan is `bundle::discover_below`: it skips hidden folders, `node_modules`, `target` and the like, and does not enter symlinked folders.
3. **also**: the project file's `also` entries.
4. **always**: the user file's `always` entries, unless the project file says `always = false`.

`children` is an integer from 0 to 4. 4 is the depth of the built-in down-scan; a deeper scan has no cost bound. The project file's value wins, then the user file's, then 0.

A bundle path in `always` or `also` is a `.okf` folder, a project folder that holds `.okf`, or a folder that is a bundle root itself (its `index.md` has `okf_version` frontmatter). `~` expands in the user file only. A user entry must be absolute or start with `~/`. To classify a path okf reads at most the first 8 KB of its `index.md`, only when that is a regular file, and scans that head for an `okf_version:` key line in the frontmatter block. It runs no YAML parse there.

# Leak rule

A cloned repository must not be able to pull the user's private bundles into an agent session. So a project file names only paths inside its own folder:

- `also` entries are relative to the file. An absolute path, a `~` path, or a path that resolves outside the folder after canonicalising (`..` and symlinks included) is rejected. The entry is ignored and reported.
- A project file never adds `always` bundles. `always` takes only a boolean there. Anything else makes the whole file invalid.
- Child bundles reached through a project file's `children` stay inside that file's folder (see "The search set"). A child `.okf` that is a symlink out of the scanned folder is dropped and reported.
- An `also` path is checked to be inside the folder before anything in it is read.
- Nothing a config entry points at can stall okf: a FIFO or a device is never opened, and no YAML in it is parsed. The bundles themselves are guarded elsewhere: the frontmatter loader stops at 100,000 nodes (see [validate](/design/validate.md)) and `.okfignore` is read only as a regular file under 1 MB.

The rule covers the paths a project file names and the bundles it reaches through `children`. A bundle also reads only its own files: a symlinked file or folder inside a bundle whose target resolves outside the bundle root is skipped by `okf find`, `okf wake`, the prompt hook and the cache, `okf show` refuses it (`a symlink leads outside the bundle`), and the session-start hook does not print an `index.md` that leads out. A symlink that stays inside the bundle works as before. This is `symlink_guard`, on by default and with no config file too. Only the user file can set `symlink_guard = false`, for an owner whose bundles link outside files on purpose; it is machine-wide. The key in a project file is an error (the file then counts as broken), so a cloned repo cannot turn the guard off. A broken user file keeps it on. `okf config` prints `Symlink guard: OFF` when it is off, and `--json` always carries `symlink_guard`. `okf show` with a path the caller wrote with `..` is not checked: that is the caller's choice, not the bundle's.

The rule does not cover one thing, which was so before this decision and is not changed here (owner decision pending): the own bundle may be found above the cwd, and `.okf` may itself be a symlink.

# No config, no change

With no config file (no user file and no project file from the cwd up) okf behaves as before, byte for byte: the own bundle, or the 4-level scan below the cwd with its anchoring gate (`multi_qualifies`) when there is none. Other users get no new behaviour until they write a file. `tests/config.rs` holds this to `tests/fixtures/config_no_config_golden.txt`, which the build before this change wrote.

A valid file counts as a config in effect even when it is empty. So an empty `okf.config.toml` turns the 4-level down-scan off.

With a config in effect (a valid user file, or a project file that governs the cwd):

- There is no 4-level scan. The set is only what the rules above give. An empty set is "no bundle".
- When the set is the own bundle alone, the single-bundle code runs and the output is the same bytes as with no config.
- Otherwise the multi-bundle merge runs. The own bundle wins a tie. Its hits print as in a single-bundle search. Hits from other bundles carry `[label]` in `okf find` and a path `okf show` takes as printed in the hook: relative to the cwd for a `.okf` folder below it, else `~/...` or absolute. A bundle that is its own root always gets the `~/...` or absolute form. Extra bundles are read through their on-disk cache.
- `okf find` has no gate: the agent asked for a search.
- `okf hook prompt` gates the other bundles harder than the own one. See "Prompt hook gate" below.

# Errors

A file is broken when it is not a regular file, is larger than 1 MB, is not valid TOML, has an unknown key, or has a wrong type or range.

- **Broken user file**: as if absent. A valid project file that governs the cwd still applies. With no project file the built-in rule runs.
- **Broken nearest project file**: it narrows, it never widens. The walk stops at it, and the search set is the own bundle only: no children, no `also`, no `always`, no outer project file, no down-scan. A file that cannot be read must not make okf search more.
- **Rejected entry**: dropped. The rest of its file applies.

How each command reports them:

- `okf hook prompt` exits 0 and prints one line on stderr: the first error, naming its file, then `(+N more: run okf config)` when there are more. A closed stderr does not stop it. `okf hook session-start` reads the config only to name the other bundles in the set, and prints no error (see [hooks, spec and guide](/design/hooks-spec-guide.md)).
- `okf find` prints the same line and searches what is left.
- `okf config` lists every error and exits 1. It takes no `--bundle`.

# Why

The owner works from folders with no bundle (the home folder, a workspace root) and wants a few shared bundles answered from everywhere, without the scan of every bundle below. The scan depth and the bundle list are policy, so they belong in a file the user owns, not in constants.

# Prompt hook gate

- **Own bundle**: the single-bundle gate, as before. Its top hit sets the tier. When that is not silent, its hits are shown in score order.
- **Any other bundle** (child, also, always): a concept must pass the single-bundle gate of its bundle and be anchored, the same rule as the built-in down-scan (`multi_qualifies`): the prompt names the bundle's project folder, or a prompt term is in the concept's title, file name, keywords or aliases and its score is at least 22 (`MULTI_MIN_SCORE`). For a bundle that is its own root (no `.okf`) the project folder name is that folder's own name.
- **No anchored hit in another bundle**: the own bundle answers alone through the single-bundle code, with the same bytes as with no config.
- **Order**: own hits first, then the anchored hits of the other bundles by score. At most 4 files. When another bundle has an anchored hit, the own bundle takes at most 3 of the 4.
- **Wording**: HIGH when the best shown concept is HIGH (the own top hit, or any shown concept of another bundle), else MEDIUM.

The first design had no anchoring gate on a configured set. It was measured and dropped: the single-bundle gate was calibrated on small project bundles and fires on most prompts in a large shared one.

# Measured

On this repo (12 concepts) with three `always` bundles (640, 90 and 35 concepts), 2026-12-02, warm caches. Silence is the share of the 205 lines of `tests/fixtures/non_okf_prompts.txt` with no hook output.

| Set and gate | Silent | Hook, median of 20 |
|---|---:|---:|
| Own bundle only | 0.966 | 5.8 ms |
| Own + the three, others anchored (the rule) | 0.966 | 14.1 ms |
| Own + the three, single-bundle gate only (dropped) | 0.171 | 13.2 ms |

Each shared bundle alone through the single-bundle gate: the 640-concept bundle is silent on 0.268 of the prompts, the 90-concept one on 0.512, the 35-concept one on 0.937. The loss came from those gates, not from merging. (The dropped row and these three were measured one concept earlier, when own-only was 0.971.)

Not measured: how often the anchored rule injects the right concept of a shared bundle. The floor of 22 was tuned at a root with 81 bundles (see [hooks, spec and guide](/design/hooks-spec-guide.md)), not on a configured set.

# What it adds to maintain

- `src/config.rs` and the `toml` crate (parse only, no default features).
- Two more callers of the multi-bundle merge (`find_multi_bundle` in `src/main.rs`, `evaluate_multi_bundle` in `src/hook/prompt.rs`). Each now has a built-in mode and a configured mode.
- The golden file for the no-config path. A ranking change that alters its lines must regenerate it on purpose.
- `okf show` takes an absolute or `~/` path into a bundle root that has no `.okf` in its path, so hook pointers into such a bundle can be read. It also tries the typed path as a file before it reads a trailing `:N` or `:N-M` as a line range, so a file name with a colon opens.
- The "Configure search scope" procedure in `skills/okf/reference/search-scope.md`.
- `config::init` (`okf config init`) and `unscoped_child_bundles` (used by `config::init` and `okf hook session-start` for the monorepo hint, added 2026-12-07).

# Runs

Nothing new runs. okf reads up to one user file and the project files on the way up, on each `okf find` and each prompt; `okf hook session-start` runs a bounded child scan when an own bundle has no project `okf.config.toml` and `children == 0`. Only `okf config init --yes` writes a config file (dry-run by default; refuses to overwrite without `--force`).
