# /okf commands

What to do when the user types `/okf <word>`. Each row starts with a command of the `okf` binary. If `okf` is not on PATH, do the first step of `setup` first.

| The user types | Do this |
|---|---|
| `/okf` (no word), `/okf help` | Print this table's first column with one line each. Then run `okf wake` if the project has a bundle. |
| `/okf setup` | Follow "Setup" below. |
| `/okf update` | Follow "Update" below. |
| `/okf config` | Run `okf config` and follow [search-scope.md](search-scope.md) (or `okf config init` for a monorepo/workspace). |
| `/okf init [dir]` | `okf init <dir> --title "<project name>"` (default dir: `.okf` at the repo root). Then `okf guide produce`. If the folder is a monorepo or workspace (child `.okf/` folders or markers like `packages/`, `apps/`, `pnpm-workspace.yaml`, Cargo `[workspace]`, `go.work`, `turbo.json`, `nx.json`) and has no `okf.config.toml`, run `okf config init` to preview, confirm with the user, and apply with `okf config init --yes`. |
| `/okf query [question]` | Follow [workflows/query.md](workflows/query.md): ranked lookup, `--expand`, `--fence-untrusted`, and optional `synthesis/` writeback for 3+-note answers. |
| `/okf distill` | Follow [workflows/distill.md](workflows/distill.md): 5-stage session distillation with `--check-duplicate`, dry-run `okf correct`, no agent `verified:`, and read-only validate. |
| `/okf ingest [source]` | Follow [workflows/ingest.md](workflows/ingest.md): two-pass compilation into `raw/`, `sources/`, and concepts with untrusted-data framing. |
| `/okf stale` | Follow "Stale" below. |
| `/okf changed [time]` | `okf changed --since <time>` (default `24h`; `8h`, `2d`, `yesterday`, a date). Report the overview line and what matters to the task. |
| `/okf validate [bundle]` | `okf validate <bundle> --strict`. Fix every error and warning, then run it again. |
| `/okf lint [bundle]` | Follow [workflows/lint.md](workflows/lint.md): read-only validate, graph, stale `--drift`, dedup scan, and 4-signal synthesis gap check before any approved repair. |
| `/okf graph [flags]` | Follow [workflows/graph.md](workflows/graph.md): `okf graph [--mentions] [--json] [--html FILE]` audits PageRank hubs, trust tiers, orphans, wanted pages, broken supersessions, and unlinked prose mentions. |
| `/okf verify <path>` | `okf verify <path> [--by human:<id>]` stamps an OKF v0.3 `verified` entry onto a concept after human review. |
| `/okf correct ...` | Follow [workflows/correct.md](workflows/correct.md): dry-run `okf correct --fact F --old OLD --new NEW --source PATH` preview first; pass `--apply` only after user approval. |
| `/okf dedup` | Follow [workflows/lint.md](workflows/lint.md): `okf dedup --out manifest.json` scans duplicate pairs (`approved: false`); after review, `okf dedup --apply manifest.json [--deprecate]` merges only approved pairs. |
| `/okf sanitize` | `okf sanitize [--strict]` checks for leaked secrets (redacted), local home paths, and escaping/`raw/` links before sharing or pushing. |
| `/okf share`, `/okf pull` | Follow [workflows/share-pull.md](workflows/share-pull.md): zero-mutation share behind `okf sanitize --strict`, and allowlisted pull with untrusted-data framing. |
| `/okf wikiskill [skill]` | Follow [workflows/wikiskill.md](workflows/wikiskill.md) *(or the standalone `wikiskill` skill)*: redacted trace diagnosis, pattern dossier, isolated candidate, Asymmetric Rollback ledger. |
| `/okf produce`, `maintain`, `consume` | `okf guide <that word>`, then do what it says for the path the user gave. |

## Setup

1. Run `okf --version`. If the command is missing, install the binary, then go on:

   ```bash
   mise use -g github:samhvw8/okf    # when mise is installed
   curl -fsSL https://raw.githubusercontent.com/samhvw8/okf/main/install.sh | sh    # else
   ```

2. Run `okf install`. It prints a plan and changes nothing. Show the plan to the user.
3. When the user agrees, run `okf install --yes`. Then run `okf install --check`.
4. A line with `NOT OURS` names a file okf did not write. Leave it. Tell the user; `--force` replaces it and is the user's call.
5. Codex: tell the user to open `/hooks` in Codex once and trust the okf hooks.
6. Tell the user to set `export OKF_CACHE_DIR=~/.cache/okf` in their shell profile, so the index cache, change journal, and `usage.log` stay out of their bundles (`OKF_NO_USAGE=1` disables usage-prior ranking). Do not edit the shell profile unless they ask.
7. If the project has no `.okf/` folder, offer `okf init .okf --title "<project name>"`.
8. If the current folder is a monorepo or workspace (has child `.okf/` folders or monorepo markers like `packages/`, `apps/`, `pnpm-workspace.yaml`, Cargo `[workspace]`, `go.work`, `turbo.json`, `nx.json`) and has no `okf.config.toml`, run `okf config init` to preview a project config, show it to the user, and run `okf config init --yes` if they confirm. Verify with `okf config`.

`okf install --harness <names>` limits the run: `claude`, `ccp`, `codex`, `opencode`, `omp`, `pi`, `agy`. `okf uninstall --yes` removes what `okf install` put in place.

## Update

1. Update the binary the way it was installed: `mise up github:samhvw8/okf`, or run the `curl` line from Setup again.
2. Run `okf install --check`. When it reports a difference, run `okf install --yes`.
3. With hordo: `hordo source update samhvw8/okf` updates the skill and the hooks, then sync mirrored harnesses with `hordo omp sync && hordo opencode sync && hordo agy sync && hordo codex sync && hordo pi sync`.

## Stale

1. Run `okf stale`. It lists each concept that is older than code it names, and the changed files no concept names. Each file is `added`, `changed` or `deleted` since that knowledge. For a `deleted` file, remove or correct what the concept says about it, and its `resource:` or `covers:`.
2. For each concept in the list: read the newer files, update the concept, and keep its `covers:` or `resource:` right.
3. For each file no concept names: find the concept that describes it and update that concept. Add the file to its `covers:` globs, so the next run compares the file with that concept. A file that needs a new concept gets one (`okf guide produce`).
4. Add a log entry: `okf log add --type Update "<what changed>"`.
5. When a change needs no update (a refactor, a test), run `okf log --none "<reason>"`.
6. Run `okf validate <bundle> --strict`, then `okf stale` again.

`okf stale --files` prints the files the check reads. `okf stale --check` exits 1 when a bundle is stale.
