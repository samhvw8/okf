# Workflow: Bundle Lint & Synthesis Gaps (`/okf lint`, `/okf dedup`)

Audit an OKF v0.3 bundle read-only first, surface structural and synthesis gaps, and apply repairs only after explicit approval.

## Safety rules

- **Read-only audit first:** run validation, graph, staleness, and dedup scans without mutating flags.
- **Explicit approval gate:** ask the user before running any mutating flag:
  - `okf validate --migrate`
  - `okf validate --fix-log-order`
  - `okf validate --fix-timelines`
  - `okf validate --portable-links`
  - `okf dedup --apply <manifest> [--deprecate]`
  - `okf verify <path> --by human:<id>` *(human-reviewed stamp **only**)*

## Phase 1: Read-only audit

Set `OKF_CACHE_DIR=<scratch>` when running a strictly read-only audit without a shell profile, and pass `--bundle <bundle>` outside the repo root. Run these checks and summarize findings by severity:

```bash
okf validate <bundle> --strict
okf graph --bundle <bundle> --mentions
okf stale --bundle <bundle> --drift
okf dedup --bundle <bundle> --out <scratch>/dup-manifest.json
```

*(Note: `okf stale --drift` exits `0` unless `--check` is passed.)*

Report:
- Validation errors and warnings (broken links, missing frontmatter, timeline order).
- Unlinked prose mentions, orphan concepts, wanted pages, and broken supersessions.
- `stale_after` expirations, code-newer concepts, and citations to newer concepts (`--drift`).
- Duplicate candidate pairs from the manifest *(all entries start with `approved: false`)*.

## Phase 2: 4-signal cross-synthesis gap check

When inspecting the graph for missing `synthesis/` notes, prioritize concept pairs `(A, B)` that are not yet combined in a `synthesis/` note using four signals:

```text
score(A, B) = 3.0 * DirectLink + 4.0 * SourceOverlap + 1.5 * AdamicAdar + 1.0 * TypeAffinity
```

- **DirectLink (`3.0`):** `A` links directly to `B` *(or vice versa)*.
- **SourceOverlap (`4.0`):** `A` and `B` share one or more `sources:` entries.
- **AdamicAdar (`1.5`):** `A` and `B` share rare neighbors (weighted by `1 / log(degree)`).
- **TypeAffinity (`1.0`):** complementary types *(for example `Decision` + `Runbook`, or `Pattern` + `Design`)*.

Propose at most 3 high-signal synthesis topics to the user; do **not** auto-generate notes without asking.

## Phase 3: Approved repairs

1. Show the exact command(s) for each repair the user approves.
2. For duplicates: have the user mark specific entries `approved: true` in the manifest, then run `okf dedup --apply <manifest>` *(deprecates dropped notes by default; pass `--delete` only when deletion is intended, and `--cross-type` during scan only to include different `type` values)*.
3. Re-run `okf validate <bundle> --strict` after any applied fix.
