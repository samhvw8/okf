# okf

Read, write and check an [OKF](https://github.com/scaccogatto/okf-skills) (Open Knowledge Format) bundle the cheap way: one binary for search, validation, scaffolding, agent hooks and the spec.

```bash
okf wake                      # the bundle map, in a fixed budget
okf find oauth token revoke   # ranked sections
okf show auth/oauth.md#endpoints
okf index                     # add concepts missing from each folder's index.md (never a second copy of a hand list)
okf index --adopt             # take over a hand-written index: generate the list inside <!-- okf:index --> markers
okf index --check             # exit 1 if any concept is missing from its index
okf log tail                  # newest log entries
okf log add --type Fix "..."  # an entry at the top of today, stamped with the local HH:MM
okf log --none "refactor"     # satisfy stop hook without touching log.md
okf keywords suggest .okf --events events.jsonl
okf validate .okf --strict    # OKF v0.2 conformance (replaces okf_validate.py), plus newest-first timelines
okf validate .okf --fix-timelines   # sort log.md, dated index entries, dated lists and date tables newest first
okf init docs/.okf --title "Payments"
okf spec --section 4.1        # one section of the spec
okf guide timelines           # the operating guide for agents
```

## What you gain

Measured on 2026-11-30 against the tools okf replaced: plain `grep`/`rg` on a bundle, the Python `okf_validate.py`, and the bash `okf-docs.sh`/`okf-stop.sh` hooks. Details and method: [.okf/results/2026-11-30-okf-vs-old-tools.md](.okf/results/2026-11-30-okf-vs-old-tools.md).

**Finding knowledge: `okf find` vs grep.** Real agent searches and task messages, replayed from Claude Code transcripts, scored on held-out bundles. "Right file first" means the file the agent actually opened came out on top.

<img src="docs/tokens.svg" alt="Median tokens to reach the right file: agent searches 7,650 with grep vs 2,013 with okf find; task messages 11,932 vs 2,706" width="760">

<img src="docs/accuracy.svg" alt="Right file ranked first or in top 5: okf find matches or beats grep in all four cases" width="760">

<details><summary>The numbers</summary>

| Replayed | n | Right file first: grep → okf | In top 5 | Tokens to reach it (median) |
|---|---|---|---|---|
| Agent searches (its own grep pattern) | 171 | 51.5% → 52.0% | 73% → **78%** | 7,650 → **2,013** (−74%) |
| Task messages (the user's words) | 416 | 39.7% → **43.8%** | 68% → **75%** | 11,932 → **2,706** (−77%) |

</details>

okf finds the right file as often as grep or more often, and the agent reads about a quarter of the text to get there: ranked sections, not every matching line plus whole files. Grep still wins on exact-string upkeep searches (for example every file with `generated:`); use it for those.

**Speed: `okf validate` and `okf hook` vs the scripts they replaced.** `okf validate` gives the same verdicts as `okf_validate.py` (held to it by parity judges) and needs no Python, uv or PyYAML. The hooks make the same decisions as the bash hooks and need no jq.

<img src="docs/speed.svg" alt="okf validate is 7-8x faster than okf_validate.py; okf hooks are 3.6-14x faster than the bash hooks" width="760">

<details><summary>The numbers</summary>

| Run | Old | okf |
|---|---|---|
| validate, 35 files | 79 ms | **10 ms** (8x) |
| validate, 81 files | 156 ms | **23 ms** (7x) |
| validate, 640 files | 644 ms | **82 ms** (8x) |
| hook session-start | 46 ms | **3.4 ms** (14x) |
| hook stop, 3 MB session | 275 ms | **32 ms** (8x) |
| hook stop, 115 MB session | 11.8 s | **3.3 s** (3.6x) |

</details>

The bash stop hook came close to Claude Code's hook time limit on long sessions. okf also adds what the old tools never had: `okf hook prompt` points the agent at the matching section before it searches, and `okf validate` checks that logs and other timelines stay newest first.

## Install

The binary has no runtime dependency (no Python, uv or jq). Releases ship macOS and Linux builds for arm64 and amd64.

**mise** (recommended):

```bash
mise use -g github:samhvw8/okf
```

**curl** (checks each archive against the release's `SHA256SUMS`, installs to `~/.local/bin`):

```bash
curl -fsSL https://raw.githubusercontent.com/samhvw8/okf/main/install.sh | sh
```

**cargo**, from source:

```bash
cargo install --git https://github.com/samhvw8/okf --locked
```

## The agent skill

`skills/okf/` is a small skill (`SKILL.md`, about 1 KB) that points agents at `okf guide`, `okf spec` and `okf validate`, plus the `templates/` that `okf init` reads. Install it one of these ways:

```bash
# ccp (Claude Code profile manager): adds this repo as a source and links the skill
ccp install samhvw8/okf skills/okf --link .

# curl: binary and skill together (refuses to replace an existing folder unless --force)
curl -fsSL https://raw.githubusercontent.com/samhvw8/okf/main/install.sh | sh -s -- --skill ~/.claude/skills
```

Then point `okf init` at the templates, and keep the search cache out of your bundles:

```bash
export OKF_TEMPLATES=~/.claude/skills/okf/templates
export OKF_CACHE_DIR=~/.cache/okf   # otherwise okf writes <bundle>/.okfcache/
```

## Claude Code hooks

`okf hook session-start` tells a new session where the project's bundle is and records a dirty-file/HEAD baseline. `okf hook prompt` injects high-confidence bundle answers (or medium-confidence concept pointers) on `UserPromptSubmit`. `okf hook stop` blocks the end of a turn that changed code in a repo with a bundle without updating it (respecting the session baseline, `upkeep`, `covers`, `okf log --none`, and `owner: lead` for agent-ops workers). Add them to `~/.claude/settings.json`:

```json
{
  "hooks": {
    "SessionStart": [{ "hooks": [{ "type": "command", "command": "okf hook session-start", "timeout": 5 }] }],
    "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": "okf hook prompt", "timeout": 5 }] }],
    "Stop": [{ "hooks": [{ "type": "command", "command": "okf hook stop", "timeout": 10 }] }]
  }
}
```

## Antigravity (agy) plugin

`plugins/agy-okf/` ships a ready-to-use `hooks.json` calling `okf hook session-start --format agy`, `okf hook prompt --format agy`, and `okf hook stop --format agy` (`SessionStart`, `PreInvocation`, and `Stop`). To install:

```bash
# Link or copy plugins/agy-okf into agy's global plugins folder:
ln -s "$(pwd)/plugins/agy-okf" ~/.gemini/config/plugins/okf
```

## Develop

`cargo build --release`, `cargo test --release`. Design, results and decisions are in `.okf/`. The benchmarks and the judges that hold `okf validate` and the hooks to the tools they replaced live in a separate private repo, because their data holds private agent transcripts.

## License

MIT (`LICENSE`). The OKF spec is Apache-2.0, and parts of the skill come from okf-skills (MIT): see `NOTICE`.
