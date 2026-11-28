# Agent guide: okf

A Rust CLI that reads an OKF bundle cheaply: `wake`, `find`, `show`, `links`, `log`.

Start at `.okf/index.md`. Update the bundle in the same change as the code, and validate it:

```bash
uv run ~/.ccp/hub/skills/validate/scripts/okf_validate.py .okf --strict
```

## Rules

- A ranking change must not lower the held-out scores in `.okf/results/`. Tune on the dev split only (`SPLIT=dev`), then run the full report once.
- Eval outputs hold the owner's messages. Keep them in a scratch folder, never in this repo; commit only summaries.
- `cargo test --release` must pass.
