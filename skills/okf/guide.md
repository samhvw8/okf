# OKF guide

This guide ships inside the `okf` binary. Work from it and from `okf spec`, not from memory of OKF. Topics: rules, timelines, trust, produce, maintain, consume, validate, migrate, repairing log order, repairing timelines, templates, exit codes. Run `okf guide <topic>` for one part.

OKF represents knowledge as a directory of markdown files with YAML frontmatter. It is minimal by design: no schema registry, no runtime, no SDK. Your job is to produce, maintain, and consume OKF bundles **conformant with the spec**, not your memory of it.

**Always read the canonical spec before non-trivial work:** okf spec. It is the verbatim OKF v0.3 specification and the source of truth for every rule below.

## Rules

### The one hard rule

A bundle is conformant (§11) iff: every YAML frontmatter block is valid YAML 1.2 (a mapping with no duplicate keys), and `index.md` below the root and `log.md` carry no frontmatter or non-ISO `## ` date headings. A `.md` file without `type` is simply not a concept (§3.2). Consumers MUST tolerate missing optional fields, unknown types, and broken links — never reject a bundle over them.

### Conventions to apply

- **One concept = one file.** The file path (minus `.md`) is the concept ID.
- **Frontmatter:** `type` is required. Add `title`, `description`, `tags` when they aid consumption; add `resource` (a canonical URI) only for concepts bound to a real asset — omit it for abstract concepts.
- **Keywords and aliases:** add `keywords: [...]` and `aliases: [...]` in frontmatter with the words someone would search before knowing the answer (for example, on a no-clocks decision: `cron, timer, scheduler, delayed job`), in English and Vietnamese when the project uses both. Run `okf keywords suggest <bundle> --events <jsonl>` to propose missing keywords from replay events.
- **Stop-hook precision:** concepts may declare `covers: [globs]` so `okf hook stop` names only matching concepts and stays silent when none match. Root `index.md` `upkeep` may be a mapping (`enforced`, `ignore: [globs]`, `owner: lead|any`). Run `okf log --none "<reason>"` when code changes need no bundle update.
- **Body:** prefer structural markdown (headings, tables, lists, fenced code). Conventional headings: `# Schema`, `# Examples`, `# Computation`.
- **Cross-links and path fields:** standard markdown links and path fields resolve relative to the file's directory, or from the bundle root when prefixed with `/` (§6). A link asserts a relationship; its *kind* lives in the surrounding prose, not the link.
- **Reserved files:** `index.md` (directory listing; only the bundle-root `index.md` may carry frontmatter such as `okf_version`, `title`, `description`, `license`, and `x-*` extensions like `x-okf-skills-upkeep` or `upkeep`) and `log.md` (ISO-dated history, newest first, no frontmatter). Never use these names for concepts. Dot-paths (`.git/`, `.okfcache/`, `.hidden.md`) are not part of the bundle (§3.2).
- A log is append-only, so never rewrite or drop an existing entry.

## Timelines are newest first

Write every timeline in a bundle like `git log`: the latest item on top, so a reader gets the current state from the first lines and stops reading when the items get too old. This applies to:

- **`log.md`** (§9). Put a new date section directly under the `# Update Log` title, above all older dates. Put a new entry at the top of its date section. Never add a date section at the bottom, and never repeat a date heading.
- **Index entries for dated concepts**: decisions, results, benchmarks, incidents, research runs, releases. List them newest first (inside each group, when the index groups by topic). Start the description with the ISO date: `* [Title](file.md) - 2026-11-12: <description>`. Use the date of the event (the decision, the run); if the concept has none, use `generated.at`.
- **Timeline sections inside a concept**: history, changelog, status changes, revisions, results or benchmark runs, measurements over time. Put the newest row or bullet first. A table with a date column sorts by that column, descending.
- **Supersession**: a new decision goes above the one it replaces. The old one stays, marked `status: deprecated`, with a link to the new one.
- **Same date, add the time.** When two items in one timeline share a date, give each its 24-hour local time, so their order is exact: a `log.md` entry starts with it (`* 14:30 **Fix**: ...`), and an index entry or a timeline row uses `2026-11-12T14:30`. The later time goes on top. `okf log add` stamps the time itself, and `okf index` writes it when two dated concepts share a date.

Not timelines: numbered procedure steps, runbook steps, and a narrative that explains cause and effect. Keep those in the order a reader must follow.

`log.md` order is checked: the validator warns when date headings are out of order or repeated, and `--fix-log-order` repairs it (see Validation).

The other timelines are checked too. `okf validate` warns (`timeline — ...`) when dated index entries, a dated list, a table's date column, or the timed entries under one `log.md` date are not newest first, and `--fix-timelines` sorts them (see Repairing timelines).

## Trust and lifecycle (v0.3 families)

All of these are optional, and all are worth filling. Read them with `okf spec --section 5`.

- **Trust (§5.2–5.3):** `generated: { by, at }` — who produced the current content and when. `verified: [{ by, at }]` — who confirmed it since (a bare mapping is one entry; both `by` and `at` are required, and only events with `at >= generated.at` count as current). Write `by` in the **actor convention** (§7): `<producer>/<version>` for an agent, `human:<id>` for a person, `team:<id>` for a group, `process:<id>` for an automated job. Use `human:` whenever a person authored or signed off — consumers key trust tiers off that prefix.
- **Lifecycle (§5.4–5.5):** `status: draft|stable|deprecated` (absent means stable; `superseded_by: /path/to/replacement.md` with `status: deprecated`) and `stale_after`, an RFC 3339 timestamp with offset or date-only `YYYY-MM-DD`, not a TTL.
- **Provenance (§5.1):** `sources: [{ id, resource, title, author, usage_count, last_modified }]` plus a `usage_window: { from, to }` sibling of `sources` framing every `usage_count` (an entry may carry its own to override it); a `usage_count` without a window warns. `resource` is required per entry and may be a URL, a bundle path, or a scope descriptor. Attribute a specific claim with a markdown footnote whose label is the source's `id`: `…sharded daily.[^ga4-schema]` plus a `[^ga4-schema]: …` definition. The label is the join key, it must match a `sources[].id`.
- **Attestation (§10):** a sanctioned computation is its own concept, `type: Attested Computation`, carrying `runtime` (required), `parameters`, `executor`, `attester`, and the computation itself under `# Computation` (or a `computation:` path). Concepts that need the value link to it. Never inline a number's SQL into the concept that narrates it.

**Reading a v0.1 bundle?** Two constructs were superseded (§13.1): `timestamp` is now `generated.at`, and a body `# Citations` list is now `sources`. Read both, write v0.2 — and when you touch a legacy concept in **maintain** mode, migrate its frontmatter as part of the edit. The validator warns on both.

Templates to copy: okf template concept, okf template index, okf template log.

Use `.okf/` at the repository root unless the project already uses another location. Commit it alongside the code it describes — knowledge as code.

## Produce

Use this mode to create or extend a bundle.

**Starting a brand-new bundle?** Use the init fast-path instead of hand-writing the first files — it scaffolds a conformant `index.md`, `log.md`, and a `getting-started.md` concept with full recommended frontmatter in one shot:

```bash
okf init <target-dir> [--title "..."] [--templates DIR]
```

Pass `--templates DIR` (for example `--templates "${CLAUDE_SKILL_DIR}/templates"`) or set `OKF_TEMPLATES`. It refuses to touch a directory that already has `.md` files unless `--force` is given. Note that `--force` replaces `index.md`, `log.md`, and `getting-started.md`, including any existing `log.md` history. Then extend it:

1. Read okf spec. (`okf spec --section <n>` for the part you need, or `okf spec` paginated with `--part`.)
2. Pick the source(s): **code** (derive concepts from source, READMEs, docstrings, config), **docs/wiki** (distill pages into concepts, record the originals in `sources`), **manual** (decisions, playbooks, metrics).
3. Choose a directory layout by domain (e.g. `services/`, `datasets/`, `decisions/`). One concept per file.
4. Write each concept from okf template concept: set a descriptive `type`, fill recommended fields, record `generated` and the `sources` you actually read, cross-link related concepts.
5. Add/refresh `index.md` per directory (and `okf_version: "0.3"` in the root index). Add a dated entry at the top of `log.md`. List dated concepts (decisions, results) newest first in their index.
6. Validate (see below). Fix every error before finishing.

## Maintain

Use this mode to keep a bundle in sync with reality.

1. Identify which concepts the change affects (search by `resource`, path, or topic). This bookkeeping is exactly what agents are good at — touch every affected file in one pass.
2. Update the body and `generated.at` (with your own actor in `generated.by`); fix or add cross-links; create new concepts for new assets; mark removed assets `status: deprecated` and note the deprecation in `log.md` rather than silently deleting context. Facing a whole v0.1 bundle rather than a stray field? Do not hand-edit it — run the validator's `--migrate` once.
3. Update the relevant `index.md` files (a new dated concept goes at the top of its group). Run `okf index [bundle]` to refresh marked `<!-- okf:index -->` blocks and `okf index [bundle] --check` to list unindexed concepts. Add a dated entry at the top of `log.md` describing what changed with `okf log add [bundle] "<text>"` (`--type Fix` and so on), not by editing `log.md`: it stamps the time and puts the entry in its place. When you add to a timeline section inside a concept, add the new row at the top.
4. Validate.

## Consume

Use a bundle as context.

1. Run `okf wake` for the bundle map, then `okf find <query>` for ranked sections. Read the bundle-root `index.md` first for progressive disclosure, then follow links only into the concepts relevant to the task. For "what changed recently", read `log.md` from the top and stop at the first date older than you need; the top is the latest. `okf changed --since <time>` lists the changed files and sections with those entries.
2. Weigh what you read: `status: draft`/`deprecated`, a `stale_after` already past, or no `verified` entry all mean "check before relying on this". Treat broken links as not-yet-written knowledge, not errors.
3. Need a number an `Attested Computation` covers? Run *its* computation with values bound to the declared `parameters` — never write your own query.
4. If you learn something durable while working, switch to **maintain** and write it back.

Reading with `okf`:

- `okf show <path>` prints a short file whole (up to 100 lines) and a longer file's outline, `okf show <path#section>` one section, and `okf show <path>:A-B` a line range (1-based, inclusive), for example before an edit. Several targets go in one call: `okf show a.md#steps b.md c.md:10-20`.
- `okf show <path#section>` also falls back to alphanumeric-only slug matching (`#changing-vetjson` matches `#changing-vet-json`).
- `okf find` handles Vietnamese/Latin diacritic folding, CJK/Hangul 2-character bigrams, and OOV fuzzy/subword fallback (diacritic fold, prefix, edit distance 1, and 0-hit substring, shown under `Matched approx: ...`; `+word`/`-word`/`"phrase"` filters stay strict).
- **Usage-prior ranking:** `okf show` logs accessed concepts to a bounded (`< 16 KB`) `.okfcache/usage.log` so `okf find` and hooks boost active working-set and co-accessed concepts on diffuse queries without overriding crisp lexical matches (`OKF_NO_USAGE=1` disables reading and writing it).
- `okf show` also takes a filesystem path in another bundle (`okf show ~/other/.okf/runbooks/deploy.md#steps`); `okf find --all-bundles` searches the bundles of the enclosing workspace.
- `okf config` prints the bundles `okf find` and the prompt hook search in this folder, and why each is there. An `okf.config.toml` in `~/.config` or in a project folder sets them. A symlink inside a bundle that leads out of it is not read, unless the user file says `symlink_guard = false`.
- `okf config init` previews (dry-run by default; `--yes` writes) `okf.config.toml` for a monorepo, workspace, or `--user` config.
- `okf find --query '<query>'` takes one string with weights and filters: `word^3` counts 3 times as much, `+word` must be in a hit, `-word` must not, `"a b"` must be there literally. Example: `okf find --query 'oauth^3 +pkce -jwt "token rotation"'`. Use it when plain words rank the wrong topic first; plain `okf find words` reads none of this syntax.
- When `okf find` matches no concept it searches `log.md` too and says so. When a query word is in no concept, a line under the hits names it (`No concept contains: "x"`): try another word for it. `okf log tail` and `okf log grep <regex>` read the log without opening it.
- `okf changed --since 8h` (or `2d`, `yesterday`, `2026-11-25T09:30`, with `--until`) lists what changed in every bundle searched here: files added, changed and removed, the sections that changed, and the `log.md` entries of that time. Use it before `git log` or `ls -t` on a bundle. For the time before its first run in a bundle it reads git, when git tracks the bundle.
- `okf stale` lists code that changed after the knowledge that describes it: each concept that is older than a file it names (`covers:` or `resource:`), and the changed files no concept names. It reads every file of the folder that holds `.okf/` and follows `.gitignore`, and marks each file `added`, `changed` or `deleted` since that knowledge. Run it at the start of doc work; `okf stale --check` exits 1 for a git hook or CI. When the code needs no update: `okf log --none "<reason>"`.
- okf output is already bounded, and a long one comes in parts (`--part N`). Do not pipe it to `head` or `tail`.

## Validate

Never eyeball conformance — run the deterministic checker. Run the deterministic conformance checker against the target bundle. Default to the project's `.okf/` directory when no path is given.

```bash
okf validate <bundle-dir> --strict
```

- **ERROR** → a hard §11 conformance failure (invalid YAML or duplicate keys in frontmatter, a non-mapping frontmatter block, `index.md` below the root or `log.md` carrying frontmatter, a `log.md` date-like `## ` heading that is not valid `YYYY-MM-DD`, or a file the checker cannot read as UTF-8). The bundle is non-conformant. Fix every one.
- Only `index.md` and `log.md` are reserved: non-reserved `.md` files without frontmatter or a string `type` are skipped as non-concepts with a warning (§3.2). Fine for a `README.md` or `AGENTS.md`; if a file is meant to be knowledge, add frontmatter with a `type`. Move the file above the bundle root if it is not knowledge.
- **warn** → soft guidance (missing recommended field `title`/`description`/`tags`/`generated`, non-concept `.md`, non-ISO non-date `log.md` heading, `log.md` or timeline ordering (§9), broken cross-link or path field, a malformed v0.2/v0.3 family, a footnote naming no source, an actor that misses the §7 shapes, an Attested Computation missing `runtime` or parameter `name`/`type`, root `index.md` unknown unprefixed keys or `okf_version` mismatch (§12)). Never blocks; broken links in particular are explicitly tolerated by the spec (§6.1). Fix when cheap.
- One warning is worth more than the others: a §7 near-miss such as `Human:dana` or `human/dana`. §5.3 keys trust tiers off the exact lowercase `human:` prefix, so the concept silently reads as machine-confirmed when a person did review it. Fix that one on sight.
- A warning that a `log.md` is out of order means someone appended at the bottom. Repair it with `--fix-log-order` (it sorts date sections newest first and keeps every line), then validate again.
- Resolve every `ERROR` (hard §11 failures). Under `--strict` warnings also fail the run (exit 1), so clear them too; drop `--strict` (or use `--max-warnings N`) if you only want §11 conformance gated.

### Older bundles (v0.1 / v0.2)

v0.1 and v0.2 bundles validate too: legacy `timestamp` or `# Citations` and `okf_version: "0.1"` / `"0.2"` are reported as warnings naming their v0.3 replacements, never as errors (§12.1, Appendix B). Under `--strict` those warnings do fail the run — that is the migration nudge, and `--migrate` is the door.

## Migrate

`okf validate --migrate` **rewrites the bundle in place** before validating. Along with `--fix-log-order` and `--fix-timelines`, it is one of the validator modes that rewrite files in place (all other modes are read-only). Say what it will touch before running it on a bundle the user has not asked to migrate. Run it on a copy first when in doubt.

```bash
okf validate .okf --migrate --strict
```

It is textual (comments, key order and quoting survive) and idempotent. It hoists `timestamp` to `generated: { by: process:okf-migrate, at }`, lifts a `# Citations` list into `sources`, and bumps `okf_version` to `"0.3"`.

Two limits worth repeating to the user: `generated.by` cannot be recovered for pre-v0.2 content (hence the `process:` actor — the concept stays correctly `unverified` under §5.3), and per-claim `[^id]` attribution was never encoded in v0.1, so only the source list moves up.

## Repairing log order

A `log.md` is newest first, like `git log` (§9). An agent that appends at the bottom breaks that, and readers then take an old entry for the current state. `--fix-log-order` **rewrites each out-of-order `log.md` in place**, then validates. Say which logs it will touch before you run it on a bundle the user did not ask to fix.

```bash
okf validate .okf --fix-log-order --strict
```

- It sorts date sections newest first and merges a repeated date into one section. Every entry is kept; a run that would drop one is refused.
- It does not touch a log that is already in order, not even its spacing.
- Entries inside one date keep their order. For a repeated date, the section that is newer by the log's main direction goes first.
- It refuses a log with a non-ISO `## ` heading or a fenced code block. Fix that log by hand.

## Repairing timelines

A `timeline —` warning means a timeline is oldest first. `--fix-timelines` **rewrites each out-of-order timeline in place**, then validates. It runs `--fix-log-order` first. Say which files it will touch before you run it on a bundle the user did not ask to fix.

```bash
okf validate .okf --fix-timelines --strict
```

- It sorts by date, newest first. Two items on one date move only when both carry a time; otherwise they keep their order.
- In a concept list, an undated bullet moves with the dated bullet above it. In an index or a table, an undated item keeps its place.
- It never touches numbered steps, fenced code or frontmatter, and it keeps every line. It refuses a file with CRLF line ends.

## Templates

The starter files are plain files in a templates folder, read at run time. `okf template <name>` prints one of them. Names: `concept`, `index`, `log`, `init/index`, `init/log` and `init/getting-started`. The folder comes from `--templates DIR` or from `$OKF_TEMPLATES`. A missing folder is an error that names the path.

- Concept: `okf template concept`
- Index: `okf template index`
- Log: `okf template log`

## Exit codes

Non-zero if any error is present, or if warnings exceed the gate: `--strict` allows none, `--max-warnings N` allows N, the default allows any. Add `--json` for machine-readable output (useful in CI).

- `okf init`: refuses a directory that has `.md` files, unless `--force` is given.

## Graph, verification, and fact sweeps

- Before creating a new concept, run `okf find "<title>" --check-duplicate` to avoid duplicates (`exists`, `probable`, `unknown`).
- Use `okf find "<query>" --expand` when checking whether a concept is superseded or contradicted (`SUPERSEDES` / `CONTRADICTS` alerts).
- Use `okf graph [--mentions] [--html graph.html]` to inspect orphans, wanted pages, broken supersessions, trust tiers, and unlinked prose mentions.
- Use `okf stale --drift` to catch expired `stale_after` deadlines (including standalone bundles) and concepts citing newer dependencies.
- After human review of a concept, run `okf verify <path> --by human:<id>`.
- When replacing an outdated fact across living notes, preview with `okf correct --fact <name> --old <old> --new <new> --source <authoritative>` and apply only after checking the diff (`--apply`). Historical notes (`log.md`, `results/`, `sources/`, deprecated concepts) stay untouched, and `generated.at` advances on the authoritative note to flag stale verifications.
- To merge existing duplicate concepts, run `okf dedup --out manifest.json`, set `approved: true` only on intended pairs, and run `okf dedup --apply manifest.json [--deprecate]`.
- Before publishing or sharing a bundle, run `okf sanitize --strict` to catch redacted secrets, workstation paths, escaping links, and broken internal links.
- Use `okf merge-driver --setup-hint` to configure conflict-free 3-way merges for `log.md` and `index.md`, and `okf validate <bundle> --portable-links --strict` to migrate unambiguous `[[wikilinks]]` to RFC 3986 relative Markdown links.
