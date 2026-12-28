# Workflow: Fact Correction (`/okf correct`)

Replace an outdated factual claim safely across an OKF v0.3 bundle while linking living restatements and preserving historical records.

## Safety rules

- **Dry-run by default:** **never** pass `--apply` on the first run. Always inspect and show the plan and unified diffs first.
- **Explicit approval gate:** wait for user confirmation before running `okf correct --apply`.
- **Historical preservation:** `okf correct` leaves `log.md` entries, `results/`, `sources/`, and deprecated concepts untouched. Do **not** hand-edit historical records to match a new fact.
- **Inline code spans:** plain prose `--old` skips inline backtick code spans to avoid accidental edits. To intentionally replace an inline code identifier, include backticks in both `--old` and `--new` *(for example `` --old '`old_fn`' --new '`new_fn`' ``)*.

## Steps

1. Locate the authoritative source note for the fact with `okf find --bundle <bundle> "<fact>" --expand` *(omit `--bundle` inside a repo with `.okf/`)* and confirm the exact old and new text with `okf show`.
2. Preview the tri-state sweep (read-only):

   ```bash
   okf correct --bundle <bundle> --fact "<short label>" --old "<exact old text>" --new "<new text>" --source <path/to/source.md>
   ```

   `--apply` enforces a SHA-256 CAS guard per file before writing and aborts if any target changed between preview and apply. Use `--plan <file.json>` and `--apply-plan <file.json>` to lock the exact reviewed edit set *(and `--by <actor>` to override the default `okf/<version>` actor)*. Short/numeric claims affecting multiple restatements require `--all-matches`. Pass `--json` when summarizing many affected files.
3. Review all three buckets in the preview:
   - **Authoritative update:** `--source` updates the claim and bumps `generated.at` *(invalidating older `verified:` stamps so a human knows to re-review)*.
   - **Living restatements:** active notes repeating the old claim are refactored into relative links pointing to `--source`.
   - **Preserved history:** `log.md`, `results/`, `sources/`, and deprecated concepts remain unchanged.
4. Show the preview and diff summary to the user. Wait for explicit approval.
5. Apply the sweep after approval:

   ```bash
   okf correct --fact "<short label>" --old "<exact old text>" --new "<new text>" --source <path/to/source.md> --apply
   ```

6. Verify conformance:

   ```bash
   okf validate <bundle> --strict
   ```

   Remind the user that a human can re-stamp the updated source after review with `okf verify <source> --by human:<id>`.
