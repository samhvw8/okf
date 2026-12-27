---
name: wikiskill
description: >-
  Improve agent skills from redacted failure traces using a wiki-backed experiment loop:
  diagnose recurring mistakes, record pattern dossiers in an OKF v0.3 bundle, test an isolated
  candidate patch, and gate live edits with Asymmetric Rollback and a permanent skill-impact.md
  ledger. Use when a skill repeatedly misfires, misses a constraint, or needs measured revision
  backed by observed traces. Don't use for one-off prompt tweaks (use prompt-architect),
  ordinary bug fixes, or general bundle authoring (use okf).
user-invocable: true
argument-hint: "[skill-name] [trace-excerpt-or-pattern]"
allowed-tools: Read Write Edit Grep Glob Bash
---

# Wikiskill

Improve one skill at a time from observed failure traces while keeping a permanent OKF v0.3 record of what worked and what failed.

Read [references/rollback-protocol.md](references/rollback-protocol.md) before testing a candidate patch or touching any live `SKILL.md`.

## Safety rules

- **Strict credential isolation:** **never** read raw, unredacted session transcripts, auth logs, or secret-bearing files into context. Work **only** from user-provided excerpts, redacted trace summaries, or sanitized test outputs.
- **No silent live edits:** keep candidate patches in an isolated temp copy until the user approves applying the diff to a live `SKILL.md`.
- **Asymmetric Rollback:** revert a regressed `SKILL.md` to its SHA-256 baseline, **never** revert the `skill-impact.md` ledger.
- **Failure-Mode Isolation:** hide `.okf/` and wiki folders during eval rollouts, and **never** embed private cheat links or bundle-specific answers inside `SKILL.md`.
- **No agent `verified:` stamps:** omit `verified:` on agent-authored pattern dossiers; humans run `okf verify <path> --by human:<id>` after review.

## Four-stage loop

### 1. Diagnose from redacted traces

1. Collect 1 to 3 concrete failure cases *(expected behavior, observed behavior, and exact tool error or wrong decision)* from redacted excerpts.
2. Separate **skill gaps** *(missing instruction, unclear trigger, wrong default)* from **tool bugs** *(fix the CLI or code instead)* and **one-off noise** *(stop; do **not** bloat the skill)*.
3. Compute and record the SHA-256 hash of the target `SKILL.md` before proposing any change.

### 2. Record or update a pattern dossier

1. Choose the target bundle: `.okf/` for a project-local skill, or `~/workspace/knowledge` for a shared skill.
2. Check for existing patterns before creating a file:

   ```bash
   okf find --bundle <bundle> "<pattern title>" --check-duplicate
   ```

3. Read existing `patterns/` entries and `skill-impact.md` with `okf show` so you do **not** repeat a previously rejected edit.
4. Create or update `<bundle>/patterns/<slug>.md` with:
   - Frontmatter: `type: Pattern`, `title`, `description`, `tags: [wikiskill, <skill-name>]`, `status: draft`, `generated: { by: ..., at: ... }`.
   - Body: failure signature, root cause, affected skill(s), minimal change hypothesis, and concrete eval oracle.
5. Run `okf index --bundle <bundle>` and `okf log add --bundle <bundle> --type Update "wikiskill: logged pattern <slug> for <skill-name>"`.
6. Run `okf validate <bundle> --strict` and `okf sanitize --bundle <bundle> --strict` on the bundle before moving on.

### 3. Draft and evaluate an isolated candidate

1. Copy the target skill folder to an isolated scratch directory (outside the live skill path and outside `/tmp` if the harness provides a scratch folder).
2. Apply the smallest patch that addresses the root cause in the scratch copy **only**.
3. Run the contract checks from [references/rollback-protocol.md](references/rollback-protocol.md):
   - Valid YAML frontmatter with `name` and `description` *(including `Don't use for ...` negative routing)*.
   - Size cap: `SKILL.md` is `<= 16,384` bytes.
   - Required safety clauses present; zero forbidden legacy script references or private cheat links.
4. Run the skill's eval or replay suite with `.okf/` and wiki directories hidden *(Failure-Mode Isolation)* against both the baseline hash and the candidate copy.

### 4. Gate, log, and ask approval

1. Compare baseline vs candidate on the same eval cases:
   - **Regressed or inconclusive:** discard the candidate copy, keep the live `SKILL.md` untouched, and record the failed attempt in `skill-impact.md`.
   - **Improved with all contract gates passing:** present the diff, the before/after metrics, and the exact target path to the user. Wait for explicit approval before editing the live `SKILL.md`.
2. After approval (or rejection), append **one row** to `<bundle>/patterns/skill-impact.md` *(newest first)* following the schema in [references/rollback-protocol.md](references/rollback-protocol.md).
3. Run `okf validate <bundle> --strict` and `okf log add --type Update "wikiskill: <kept|rolled-back|rejected> <skill-name> (<summary>)"`.
