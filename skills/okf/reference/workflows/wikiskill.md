# Workflow: Wikiskill (`/okf wikiskill`)

Improve an agent skill from redacted failure traces using the wiki-backed four-stage experiment loop.

If the standalone `wikiskill` skill is installed, invoke it directly (`skills/wikiskill/SKILL.md` and `skills/wikiskill/references/rollback-protocol.md`). Otherwise follow this summary:

## Core invariants

- **Strict credential isolation:** **never** read raw unredacted session transcripts, auth logs, or `.env` files into context. Work **only** from user-provided excerpts or redacted summaries.
- **Asymmetric Rollback:** revert a regressed `SKILL.md` to its recorded SHA-256 baseline, **never** revert the `patterns/skill-impact.md` experiment ledger.
- **Failure-Mode Isolation:** hide `.okf/` and wiki folders during skill eval rollouts, and **never** add cheat links or bundle-specific answers inside `SKILL.md`.
- **Approval gate:** keep candidate edits in an isolated scratch copy until the user explicitly approves editing a live `SKILL.md`.

## Steps

1. **Diagnose:** collect 1 to 3 redacted failure cases *(expected vs observed)*, confirm the root cause is a skill gap *(not a CLI bug)*, and record the target `SKILL.md` SHA-256 hash.
2. **Record pattern dossier:** check `okf find "<pattern title>" --check-duplicate`, read existing `patterns/skill-impact.md` rows with `okf show`, and write `<bundle>/patterns/<slug>.md` *(no `verified:` stamp)*. Run `okf index`, `okf log add`, `okf validate <bundle> --strict`, and `okf sanitize --strict`.
3. **Evaluate isolated candidate:** copy the skill to a scratch folder, apply the minimal patch, run contract checks *(valid YAML frontmatter, `<= 16,384` bytes, negative routing `Don't use for ...`, zero legacy script refs or private cheat links)*, and evaluate with `.okf/` hidden against the same frozen oracle.
4. **Gate and log:** if regressed or inconclusive, discard the candidate and keep the live file unchanged. If improved, show the diff and before/after scores and ask approval before patching live `SKILL.md`. Append one newest-first row to `patterns/skill-impact.md` (`kept`, `rolled-back`, or `rejected`) and run `okf validate <bundle> --strict`.
