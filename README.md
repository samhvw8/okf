# okf tool

A fast Rust CLI tool for [OKF](https://github.com/open-knowledge-format/open-knowledge-format) (Open Knowledge Format v0.3) knowledge bundles — not the OKF specification or template pack itself, but a standalone binary for search, validation, scaffolding, agent hooks, and embedding the spec.

```bash
okf wake                      # the bundle map, in a fixed budget
okf find oauth token revoke   # ranked sections
okf find "events_daily_batch" --expand           # 1-hop epistemic expansion: promote active replacements, surface SUPERSEDES/CONTRADICTS alerts
okf find "OAuth Token Rotation" --check-duplicate # check before creating a concept: exists, probable, or unknown
okf show auth/oauth.md#endpoints
okf index                     # add concepts missing from each folder's index.md (never a second copy of a hand list)
okf index --adopt             # take over a hand-written index: generate the list inside <!-- okf:index --> markers
okf index --check             # exit 1 if any concept is missing from its index
okf changed --since 8h        # files and sections that changed, in every bundle searched here
okf stale                     # code added, changed or deleted after the knowledge that describes it (follows .gitignore)
okf stale --drift             # also check OKF v0.3 stale_after expiration and concepts citing newer concepts
okf graph --mentions          # PageRank hubs, trust tiers, orphans, wanted pages, broken supersessions, unlinked mentions
okf graph --html graph.html   # export a zero-CDN single-file 2D graph explorer (no server)
okf verify design/ranking.md --by human:sam      # stamp a current OKF v0.3 verified entry
okf correct --fact "timeout" --old "30s" --new "10s" --source concepts/timeout.md  # preview tri-state fact sweep; --apply writes with SHA-256 CAS
okf dedup --out dup.json      # scan duplicate concept pairs into a reviewable SHA-256 CAS manifest (--apply merges approved pairs)
okf sanitize --strict         # pre-publish DLP, secret, workstation-path, and air-gap link scan (exit 1 on violations)
okf merge-driver --setup-hint # print .gitattributes and git config lines for OKF-aware log.md/index.md merges
okf validate .okf --portable-links --strict   # convert unambiguous [[wikilinks]] to RFC 3986 .md links, then validate
okf log tail                  # newest log entries
okf log add --type Fix "..."  # an entry at the top of today, stamped with the local HH:MM
okf log --none "refactor"     # satisfy stop hook without touching log.md
okf keywords suggest .okf --events events.jsonl
okf validate .okf --strict    # OKF v0.3 conformance (replaces okf_validate.py), plus newest-first timelines
okf validate .okf --fix-timelines   # sort log.md, dated index entries, dated lists and date tables newest first
okf config init               # preview or write okf.config.toml for a monorepo or workspace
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

## Quick start

```bash
curl -fsSL https://raw.githubusercontent.com/samhvw8/okf/main/install.sh | sh   # the binary
okf install          # the plan: the okf skill and hooks for each agent harness it finds
okf install --yes    # apply it
okf init .okf --title "My project"   # in a repo: start a bundle
```

Or give the job to your agent. Paste this:

```text
Install okf (https://github.com/samhvw8/okf) for me.
1. If the okf command is missing, install it: mise use -g github:samhvw8/okf,
   or curl -fsSL https://raw.githubusercontent.com/samhvw8/okf/main/install.sh | sh
2. Run okf install and show me the plan. Change nothing yet.
3. When I agree, run okf install --yes, then okf install --check.
4. Leave every NOT OURS file as it is and tell me about it.
5. If this repo has no .okf/ folder, offer okf init .okf --title "<project name>".
```

After that, the skill gives your agent these commands:

| You type | The agent does |
|---|---|
| `/okf setup` | Installs or repairs the skill and hooks (`okf install`) |
| `/okf update` | Updates the binary, then the installed files |
| `/okf config` | Sets which bundles okf searches (`okf.config.toml`) |
| `/okf init` | Starts a bundle in this repo |
| `/okf query` | Searches with `--expand` and `--fence-untrusted`, and writes reusable 3+-note syntheses into `synthesis/` |
| `/okf distill` | Captures verified session decisions and facts into the bundle with dedup and dry-run correction checks |
| `/okf ingest` | Compiles external sources into `raw/`, `sources/`, and cross-linked concepts in two passes |
| `/okf stale` | Finds code that changed after its knowledge, and updates the concepts |
| `/okf changed 8h` | Reports what changed in the bundles |
| `/okf validate` | Checks the bundle and fixes what it reports |
| `/okf lint` | Runs read-only validate, graph, stale `--drift`, dedup scan, and 4-signal synthesis gap checks before approved repairs |
| `/okf graph` | Audits PageRank hubs, trust tiers, orphans, wanted pages, broken supersessions, and unlinked mentions (or exports offline HTML) |
| `/okf verify <path>` | Stamps an OKF v0.3 `verified` entry onto a concept after review |
| `/okf correct` | Previews and applies a tri-state fact sweep (updates source, links restatements, preserves history) |
| `/okf dedup` | Scans duplicate pairs into a SHA-256 CAS manifest and merges only approved pairs |
| `/okf sanitize` | Checks the bundle for leaked secrets, workstation paths, and escaping/private links before publishing |
| `/okf share`, `/okf pull` | Exports sanitized audience docs without mutating the bundle, or pulls allowlisted external docs as untrusted data |
| `/okf wikiskill` | Runs the wiki-backed skill improvement loop with Asymmetric Rollback (`skills/wikiskill/`) |

## Skill and hooks for your agent

`okf install` puts the okf skill and four hooks into the agent harnesses on your machine. It prints its plan first and changes nothing until you pass `--yes`.

```bash
okf install          # the plan
okf install --yes    # apply it
okf install --check  # do the installed files match this okf? (exit 1 when not)
okf uninstall --yes
```

| Harness | With [ccp](https://github.com/samhvw8/claude-code-profile) | Without ccp |
|---|---|---|
| Claude Code | `ccp install samhvw8/okf skills/okf hooks/okf hooks/okf-stop --link <profile>` | The plugin: `/plugin install okf --marketplace samhvw8/okf` |
| Codex | The same as without ccp | The same plugin: `codex plugin marketplace add samhvw8/okf`, then `codex plugin add okf@okf`. Trust the hooks once with `/hooks`. |
| opencode | `plugins/opencode-okf/okf.ts` | The same file, and the skill |
| omp | `plugins/omp-okf/okf-docs.ts` | The same file, and the skill |
| pi | The same as without ccp | `plugins/pi-okf/okf-docs.ts`, and the skill |
| agy | ccp ports the hooks | `plugins/agy-okf/` as `~/.gemini/config/plugins/okf` |

okf runs the owner's command for anything ccp or Claude Code manages, and writes only files of its own. A target it did not write is left as it is (`--force` replaces it). `--no-stop` leaves the Stop hook out, for a profile with its own stop gate. `--harness codex,pi` limits the run to the harnesses you name (`claude`, `ccp`, `codex`, `opencode`, `omp`, `pi`, `agy`).

What the hooks do:

- `okf hook session-start` tells a new session where the project's bundle is and records a dirty-file/HEAD baseline.
- `okf hook prompt` injects high-confidence bundle answers (or medium-confidence concept pointers) before a prompt is processed, deduping concepts within a session and staying silent on chatter-only prompts.
- `okf hook pre-tool` emits an ultra-short reminder when bypassing `okf` on `.okf/` files or piping `okf` to `head`/`tail`.
- `okf hook stop` blocks the end of a turn that changed code in a repo with a bundle without updating it (respecting the session baseline, `upkeep`, `covers`, `okf log --none`, and `owner: lead` for agent-ops workers).

The hooks run the `okf` command, so it must be on `PATH`. To keep the search cache, change journal, and `usage.log` out of your bundles, set this in your shell profile (`OKF_NO_USAGE=1` disables usage-prior tracking):

```bash
export OKF_CACHE_DIR=~/.cache/okf   # otherwise okf writes <bundle>/.okfcache/
```

The skill (`skills/okf/`, under 2 KB of `SKILL.md`) points agents at `okf guide`, `okf spec`, `okf validate`, on-demand playbooks under `skills/okf/reference/workflows/`, and the `templates/` that `okf init` reads (`OKF_TEMPLATES=<the skill folder>/templates`). A standalone `skills/wikiskill/` skill provides the wiki-backed skill improvement loop (`SKILL.md` plus `references/rollback-protocol.md`). To wire a harness by hand, copy the commands from `hooks/hooks.json`.

## Search scope

By default `okf find` and the prompt hook search the nearest `.okf/` (or, in a folder with none, every bundle up to 4 levels down). Two optional files named `okf.config.toml` change that. Run `okf config init` in a monorepo or workspace to preview `okf.config.toml` (`--yes` writes it; `--user` targets the global user file).

```toml
# ~/.config/okf.config.toml (or $XDG_CONFIG_HOME/okf.config.toml)
always = ["~/notes/knowledge", "~/infra/.okf"]  # bundles searched from every folder
children = 0                                     # levels of child bundles to search, 0 to 4
symlink_guard = true                             # default: a symlink inside a bundle that leads out of it is not read
```

```toml
# <project>/okf.config.toml: governs this folder and the ones below it
children = 1                 # also search bundles one level down
also = ["libs/shared/.okf"]  # extra bundles inside this project
always = false               # do not add the user's always list here
```

Two files to copy and edit: [`examples/okf.config.user.toml`](examples/okf.config.user.toml) and [`examples/okf.config.project.toml`](examples/okf.config.project.toml). A test checks that both are valid.

A project file can name only paths inside its own folder, so a cloned repo cannot pull your private bundles into a session. `okf config` prints the bundles searched in the current folder, the reason for each, and any error (exit 1); `okf config init` previews and generates a config from detected child bundles or monorepo markers. With a config file, even an empty one, there is no 4-level scan: the set is only what the files give. A broken project file narrows the search to the own bundle until it is fixed. `symlink_guard` is on with no file too, and only the user file can turn it off.

## Graph, trust, and fact sweeps

- **Opt-in epistemic search and duplicate checks:** `okf find --expand` walks 1-hop `superseded_by` and OKF v0.3 `x-kc-*` edges (`SUPERSEDES`, `CONTRADICTS`, `CORROBORATES`, `EXTENDS`, `COMPLEMENTS`), promoting active replacements above deprecated traps and printing `Epistemic alerts:`. Default `okf find`, `okf batch`, and `okf hook prompt` ranking stay unchanged. `okf find --check-duplicate` checks a candidate title before authoring and reports `create_safety` as `exists`, `probable`, or `unknown`.
- **Bundle graph audit and offline HTML:** `okf graph` reports PageRank hubs, trust-tier counts, orphans, wanted pages, and broken supersession chains. Pass `--mentions` to scan prose for unlinked concept names (skipping frontmatter, code fences, headings, inline code, links, and URLs), `--json` for machine output, or `--html <file>` to write a zero-CDN single-file 2D canvas graph explorer with no server.
- **OKF v0.3 staleness, trust tiers, and `%20` links:** `stale_after` uses one shared helper that fails closed on unparseable values across `okf find` (`[stale]`), `okf gate`, and `okf stale` (including standalone bundles with no code folder). `okf stale --drift` adds concepts citing newer concepts in the same bundle. `okf verify` stamps a current `verified` entry (default `human:$USER`), and RFC 3986 `%20`-encoded relative Markdown links resolve across `find`, `links`, `graph`, and `validate`.
- **Safe tri-state fact sweeps:** `okf correct` runs as a dry run with unified diffs by default. With `--apply`, it verifies SHA-256 hashes before writing, replaces the claim in `--source` while bumping `generated.at` (flagging older `verified` entries as stale), turns living restatements into relative links, leaves historical notes (`log.md`, `results/`, `sources/`, deprecated concepts) untouched, and appends one `log.md` entry.
- **Duplicate merge, DLP scan, git merge driver, and wikilinks:** `okf dedup` runs two-phase SHA-256 CAS merges (`--out` manifest with `approved: false`, then `--apply`, optional `--deprecate`). `okf sanitize` scans raw and shadow-normalized text (zero-width, bidi, HTML comments stripped) for redacted secrets, local home paths, and escaping or `raw/` links (`--strict` adds broken `.md` links). `okf merge-driver` unions concurrent `log.md` and `index.md` edits without conflicts. `okf find` and `okf hook prompt` auto-fence `raw/` snippets in escaped `<untrusted-source>` tags (`--fence-untrusted` fences all hits). `okf validate --portable-links` rewrites unambiguous `[[wikilinks]]` to `%20`-encoded relative `.md` links. `okf install` also supports `agents` (`~/.agents/skills/okf`) and `gemini` (`gemini-extension.json`).

## Using as a Rust library

Add `okf` without the CLI binary (`clap`, `mimalloc`, `ignore`) using `default-features = false`:

```toml
[dependencies]
okf = { git = "https://github.com/samhvw8/okf", default-features = false }
```

```rust
use std::path::Path;
use okf::{LoadOpts, LoadedCache};
use okf::search::rrf_fuse;

let cache = LoadedCache::open_or_build(Path::new(".okf"), LoadOpts { ignore: true, count_ignored: false }, false)?;
let (hits, _approx) = cache.search_files_fuzzy("positive feedback trap", 10);
```

The library crate also exports `expand_hits_epistemic`, `check_duplicate`, `graph::audit`, `bundle::is_stale_after`, `TrustTier`, and `EpistemicKind`.

See [`.okf/decisions/2026-12-12-public-rust-library.md`](.okf/decisions/2026-12-12-public-rust-library.md).

## Develop

`cargo build --release`, `cargo test --release`. Design, results and decisions are in `.okf/`. The benchmarks and the judges that hold `okf validate` and the hooks to the tools they replaced live in a separate private repo, because their data holds private agent transcripts.

## License

MIT (`LICENSE`). The OKF v0.3 spec is Apache-2.0 from [open-knowledge-format/open-knowledge-format](https://github.com/open-knowledge-format/open-knowledge-format), and the templates and parts of the skill come from [scaccogatto/okf-skills](https://github.com/scaccogatto/okf-skills) (MIT): see `NOTICE`.
