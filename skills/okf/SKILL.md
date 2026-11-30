---
name: okf
description: >-
  Author, maintain, validate, migrate and consume Open Knowledge Format (OKF) knowledge bundles:
  portable markdown with YAML frontmatter. Use when capturing project knowledge (services, APIs,
  schemas, metrics, runbooks, decisions) into an OKF bundle, when updating one after code or docs
  change, when validating, linting or checking a bundle, or when a repository has an .okf/ bundle
  that should inform the task. Triggers on: "document this in OKF", "update the knowledge bundle",
  "capture this as a concept", "validate the OKF bundle", "lint the bundle", or any work in a repo
  that has an OKF bundle.
user-invocable: true
argument-hint: "[produce|maintain|consume|validate] [path]"
allowed-tools: Read Write Edit Grep Glob Bash
---

# OKF

Work from the `okf` binary, not from memory of OKF.

1. Run `okf guide` first. For one part, run `okf guide <topic>` (`rules`, `timelines`, `trust`, `produce`, `maintain`, `consume`, `validate`, `migrate`, `repairing log order`, `repairing timelines`, `templates`, `exit codes`).
2. For the spec, run `okf spec --section <n>`, for example `4.1`, or `okf spec --section Frontmatter` (`okf spec` paginates with `--part`).
3. Start a bundle with `okf init <dir>`. It reads the `templates/` folder next to this file: set `OKF_TEMPLATES` to it, or pass `--templates <this skill's folder>/templates`.
4. Every timeline is newest first, like `log.md`. When two items share a date, give each a time (`2026-11-29T14:30`); `okf log add` stamps it.
5. Before you call doc work done, run `okf validate <bundle> --strict`. Fix every error and warning.
