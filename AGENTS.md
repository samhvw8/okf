# Agent guide: okf tool

A Rust CLI tool for reading, writing, and validating OKF v0.3 bundles cheaply: `wake`, `find`, `show`, `links`, `log`, `config`, `validate`, `stale`, `changed`, `hook`.

Start at `.okf/index.md`. Update the bundle in the same change as the code, and validate it:

```bash
okf validate .okf --strict
```

## Rules

- A ranking change must not lower the held-out scores in `.okf/results/`. Tune on the dev split only (`SPLIT=dev`), then run the full report once.
- Eval outputs hold the owner's messages. Keep them in a scratch folder, never in this repo; commit only summaries.
- `cargo test --release` must pass.
