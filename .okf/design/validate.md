---
type: Design
title: okf validate, init and template
description: The Rust port of okf_validate.py and okf_init.py, how it is judged against the Python tools, and where it differs.
tags: [validate, init, template, parity, yaml]
status: draft
generated: { by: claude-code/claude-haiku-5-5, at: 2026-11-28T15:10:00Z }
---

# What it adds

* `okf validate <bundle> [--strict] [--max-warnings N] [--migrate] [--json]`: ported from `okf_validate.py` (`c6591ec`, MIT) and upgraded to **OKF v0.3** (`open-knowledge-format/open-knowledge-format` commit `527e81a`) with duplicate-key rejection (`yaml11::safe_load_strict`), non-concept `.md` warnings (§3.2), dot-path skipping, root `index.md` metadata (`title`, `description`, `license`) + `x-*` extension keys (§8.1, §4.1), reserved `index.md`/`log.md` frontmatter and invalid `log.md` date-heading errors (§8, §9, §11.1), `verified.at` required + current check (`at >= generated.at`), `superseded_by` + §12.1 relative path-field fallback, Attested Computation `parameters` checks (§10.2), and `--migrate` bumping `0.1`/`0.2` to `"0.3"`. `--max-warnings` accepts negative integers (`-1` always fails).
* `okf validate ... --fix-log-order`: ported verbatim from the local hub `okf_validate.py`. Sorts `log.md` date sections newest first, merges repeated dates by the log's main direction (`rising > falling`), normalizes `\n\n` spacing, verifies no non-blank lines are lost, leaves already-ordered logs byte-identical, and refuses logs containing a fenced code block, a non-ISO `## ` heading, unreadable/non-UTF-8 content, or a symlink escaping the bundle. Emits `log_reordered` and `log_refused` in JSON and `✗ not reordered ... — fix it by hand` in plain output.
* **Timelines (0.2.2, not in the Python validator):** `src/timeline.rs` warns once per timeline that is not newest first (`timeline — ...`): dated index entries, dated lists in a concept, tables with a `Date`/`When`/`Day` column, and the timed entries (`* HH:MM **Type**:`) under one `log.md` date. Items on the same date compare only when both carry a time; untimed same-date entries (72 of 79 real logs) are never flagged. `--fix-timelines` sorts them in place, runs `--fix-log-order` first, keeps every line (asserted), moves an undated concept bullet with the dated bullet above it, keeps undated index entries and table rows in their slots, skips numbered steps, fences and frontmatter, and refuses CRLF files. On copies of 79 real bundles it found 20 oldest-first timelines (12 tables, 6 lists, 2 indexes) and left 0 after the fix, with no other warning changed. `okf log add` stamps `HH:MM`; `okf index` writes `YYYY-MM-DDTHH:MM` (from the dated field) when two dated concepts share a date.
* `okf init <dir> [--title T] [--force] [--templates DIR]`: the starter bundle of `okf_init.py`. `yaml_scalar` double-quotes and escapes control characters (`\n`, `\r`, `\t`, etc.) so titles with newlines or tabs always emit valid YAML. Refuses to write through symlinks escaping the target directory.
* `okf template <name> [--templates DIR]`: prints one template file.

The templates are files, read at run time, never embedded. Lookup: `--templates DIR`, else `$OKF_TEMPLATES`. A missing folder or file exits non-zero and names both `--templates DIR` and `OKF_TEMPLATES` (or the missing path). The folder is `skills/okf/templates/`: `concept.md`, `index.md` and `log.md` are upstream's (MIT, see `skills/okf/LICENSE-okf-skills`); `init/` holds the three starter files that `okf init` renders with `{{name}}` placeholders.

# Decisions

* **YAML parser: `saphyr-parser` 0.4, shared with `src/bundle.rs`.** `serde_yaml` is archived (2024) and `serde_yml` is a shim. `src/yaml11.rs` applies PyYAML's YAML 1.1 scalar rules on top of `saphyr-parser`: unquoted `yes`/`on` are booleans, `!!bool` explicit tags are supported, arbitrary-precision integers fall back to `Yv::BigInt`, unquoted dates are dates, `0755` is octal, `1:30` is sexagesimal, `<<` merges, and NEL/LS/PS act as line breaks only outside quoted scalars. `safe_load` keeps the last value on duplicate keys for resilient bundle consumption (`src/bundle.rs`), while `safe_load_strict` rejects duplicate keys for OKF v0.3 conformance validation (`src/validate.rs`). The loader copies an anchored value at each alias, so it counts the nodes a document builds and fails with a YAML error (`aliases expand to more than 100000 nodes`) past 100,000: nested aliases cannot hang `okf find`, the hooks or `okf validate`. PyYAML shares the value instead of copying it, so it has no such limit; ordinary frontmatter is far below it.
* **Directory walks and symlinks:** `walk_md` and `init::existing_md` skip `PermissionDenied` directories like Python's `Path.rglob`. In-place writers (`--migrate`, `--fix-log-order`, `okf init`) refuse symlinks whose canonical target escapes the bundle.
* **Regex without lookaround.** The Python patterns for `(?<!\!)` links and the code-span stripper (a backreference) are coded by hand in `src/validate.rs`.
* **Python string semantics.** `splitlines`, `strip`, `str()`, `repr()`, `json.dumps` (ASCII escapes) and the UTF-8 decode message are copied in `src/pyc.rs`.

# How it is judged

The parity judge (`validate_diff`) runs a build with the `python-parity` feature, which leaves the timeline checks out, so it still compares okf with the Python validator alone: 0 of 2,672 comparisons differ (2026-11-29). The timeline checks have their own unit and CLI tests.

`eval/validate_diff.py` runs both tools on the same path string and compares exit code, stdout and stderr. Groups:

* `real`: copies of the 77 bundles in the round list, in four modes (plain, `--strict`, `--json`, `--max-warnings 1`).
* `tests`: every bundle that `tests/test_okf_validate.py` builds, captured by an instrumented copy of that test file (69 distinct), plus the upstream fixture and sample bundle.
* `mutants`: 111 bundles from `eval/validate_mutants.py`: frontmatter shapes, typed values, actors, lifecycle, provenance, links, Unicode names, CRLF, BOM, non-UTF-8 bytes, log layout, and inputs that crash the Python tool.
* `migrate`: `--migrate` on copies. The whole resulting tree must match byte for byte.
* `fixlog`: `--fix-log-order` on copies, against a reference written in the judge (see the note above).
* `init`: `okf init` against `okf_init.py` for ten titles, a refusal and a file target. Dates are masked; the hint line is the one intended difference.

The judge lives in the private `okf-evals` repo (`eval/`); run it there with `mise run drift`, which judges the okf release binary against the upstream checkout.

# Results (release build, 2026-11-28)

| Group | Comparisons | Agree | Differ |
|---|---:|---:|---:|
| real | 308 | 308 | 0 |
| tests | 284 | 280 | 4 |
| mutants | 444 | 416 | 16 |
| migrate | 257 | 252 | 5 |
| fixlog | 257 | 257 | 0 |
| init | 12 | 12 | 0 |

All 25 differences are one class: the text of YAML syntax errors. `saphyr-parser` words its errors differently from PyYAML. The exit code and the error count still match. Five cases carry it: one test bundle (`test_invalid_yaml_is_error`), and four mutants (`yaml_syntax_error`, `yaml_two_documents`, `yaml_tab_indent`, `frontmatter_line_separator`). Those five cases are the residual. Matching PyYAML's messages would need its scanner's wording and marks.

Python crashes (a `ValueError` for an impossible date, a `TypeError` for an unhashable `status`, an `AttributeError` for a list as root index frontmatter) are matched: exit 1 and empty stdout.

* Prefilter: `eval/prefilter_check.py`, 1,720 events, 0 differ.
* Self-test top-1: 0.9832 (top-3 0.9975, n=3,925); the bar is 0.9825.
* `cargo build --release`: 0 warnings. `cargo test --release`: 6 unit tests and 43 CLI tests pass.
* Warm timing on `a 28-concept bundle`, 30 runs: `okf validate` 8.0 ± 0.3 ms; `okf_validate.py` 73.2 ± 2.8 ms.

# Not covered

* Symlinks in a bundle. Paths resolve lexically here; Python resolves them. No symlink mutant exists.
* `str.title()` and `repr()` for characters outside the common range.
* Python's `ISO_DATE` is matched with Unicode digits in both tools; no test uses them.
