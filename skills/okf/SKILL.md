---
name: okf
description: >-
  Author, maintain, validate, migrate, and query Open Knowledge Format (OKF v0.3) bundles with the
  `okf` CLI: portable markdown with YAML frontmatter. Use when capturing project knowledge,
  updating a bundle after changes, validating or linting a bundle, or working in a repo with `.okf/`.
  Triggers on: "document this in OKF", "update the knowledge bundle", "capture this as a concept",
  "validate the OKF bundle", "lint the bundle".
user-invocable: true
argument-hint: "[setup|update|config|init|query|distill|ingest|stale|changed|validate|lint|graph|dedup|sanitize|verify|correct|share|pull|wikiskill|produce|maintain|consume]"
allowed-tools: Read Write Edit Grep Glob Bash
---

# OKF

Work from the `okf` binary, not from memory of OKF.

1. Run `okf guide` first (or `okf guide <topic>`: `rules`, `timelines`, `trust`, `produce`, `maintain`, `consume`, `validate`, `migrate`, `repairing log order`, `repairing timelines`, `templates`, `exit codes`).
2. For the spec, run `okf spec --section <n>` (for example `4.1` or `Frontmatter`).
3. Start a bundle with `okf init <dir>` (`OKF_TEMPLATES` or `--templates <this skill's folder>/templates`).
4. Keep every timeline newest first; `okf log add` stamps local time (`HH:MM`).
5. Before finishing doc work, run `okf validate <bundle> --strict` and fix every issue.
6. For `/okf config` or search scope, follow [reference/search-scope.md](reference/search-scope.md).
7. For `/okf <word>` or `/okf` alone, follow [reference/commands.md](reference/commands.md). Load playbooks under `reference/workflows/` only when invoked.
