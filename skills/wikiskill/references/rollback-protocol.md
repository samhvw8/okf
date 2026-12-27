# Wikiskill Rollback & Evaluation Protocol

These rules govern every candidate edit produced by `wikiskill`.

## 1. Asymmetric Rollback Invariant

Executable skills and experiment memory have opposite rollback rules:

- **Executable skill (`SKILL.md` and its references):** rolls back to the recorded SHA-256 baseline whenever an evaluation regresses, breaks a contract gate, or fails user review.
- **Experiment ledger (`patterns/skill-impact.md`):** **never** rolls back. Every kept change, rejected idea, and reverted experiment stays recorded so future runs do **not** retry dead ends.

## 2. `skill-impact.md` schema

Place the ledger at `<bundle>/patterns/skill-impact.md` with OKF v0.3 frontmatter (`type: Reference`, `status: draft` or `status: stable`). Keep rows **newest first**:

```markdown
| Date | Skill | Change | Oracle | Baseline | Candidate | Verdict | SHA-256 (base) | Rationale |
|---|---|---|---|---|---|---|---|---|
| 2026-12-26T15:00 | okf | Require dry-run before apply | contract + cli | 0/2 failed | 2/2 passed | kept | `a1b2c3...` | Stopped premature file edits |
```

Verdict values: `kept`, `rolled-back`, `rejected`.

If two consecutive edits target the same failure mode and both fail the same oracle, stop patching the skill. Write down the shared premise and test the premise directly before proposing another edit.

## 3. Failure-Mode Isolation Invariant

An eval measures whether the skill itself transfers, **not** whether the agent copied answers from the wiki:

- Hide or unmount `.okf/` and wiki folders during candidate eval rollouts.
- **Never** add links, filenames, or literal answers from private bundles or eval sets into `SKILL.md` *(no cheat links)*.
- Compare baseline and candidate on the exact same frozen task set and scoring rubric.

## 4. Contract gates

Every candidate `SKILL.md` **must** pass all five checks before you ask to apply it:

1. **Frontmatter:** valid YAML block with non-empty `name` and `description` *(include negative routing: `Don't use for ...`)*.
2. **Size cap:** `SKILL.md` is `<= 16,384` bytes.
3. **No legacy scripts or broken references:** zero references to unshipped external scripts, obsolete vault env vars, or missing relative files.
4. **No leaked secrets or private paths:** pass `okf sanitize --strict` on any updated pattern dossier, and scan the candidate skill for home paths, tokens, or absolute file URI links.
5. **SHA-256 baseline lock:** verify the live `SKILL.md` still matches the baseline SHA-256 recorded in Stage 1 before writing or reverting. If the live file changed in the meantime, stop and re-baseline.

## 5. Credential isolation checklist

Before diagnosing any trace:

- **Never** open raw unredacted session JSONL files, shell histories, browser cookies, or `.env` files.
- Use user-supplied excerpts or pre-redacted summaries **only**.
- Strip any token, email, local home path, or customer identifier before writing a pattern dossier.
