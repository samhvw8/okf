# okf

Read, write and check an [OKF](https://github.com/scaccogatto/okf-skills) (Open Knowledge Format) bundle the cheap way: one binary for search, validation, scaffolding, agent hooks and the spec.

```bash
okf wake                      # the bundle map, in a fixed budget
okf find oauth token revoke   # ranked sections
okf show auth/oauth.md#endpoints
okf log tail                  # newest log entries
okf validate .okf --strict    # OKF v0.2 conformance (replaces okf_validate.py)
okf init docs/.okf --title "Payments"
okf spec --section 4.1        # one section of the spec
okf guide timelines           # the operating guide for agents
```

## Install

The binary has no runtime dependency (no Python, uv or jq). Releases ship macOS and Linux builds for arm64 and amd64.

**mise** (recommended):

```bash
mise use -g github:samhvw8/okf
```

**curl** (checks each archive against the release's `SHA256SUMS`, installs to `~/.local/bin`):

```bash
curl -fsSL https://raw.githubusercontent.com/samhvw8/okf/main/install.sh | sh
```

**cargo**, from source:

```bash
cargo install --git https://github.com/samhvw8/okf --locked
```

## The agent skill

`skills/okf/` is a small skill (`SKILL.md`, about 1 KB) that points agents at `okf guide`, `okf spec` and `okf validate`, plus the `templates/` that `okf init` reads. Install it one of these ways:

```bash
# ccp (Claude Code profile manager): adds this repo as a source and links the skill
ccp install samhvw8/okf skills/okf --link .

# curl: binary and skill together (refuses to replace an existing folder unless --force)
curl -fsSL https://raw.githubusercontent.com/samhvw8/okf/main/install.sh | sh -s -- --skill ~/.claude/skills
```

Then point `okf init` at the templates, and keep the search cache out of your bundles:

```bash
export OKF_TEMPLATES=~/.claude/skills/okf/templates
export OKF_CACHE_DIR=~/.cache/okf   # otherwise okf writes <bundle>/.okfcache/
```

## Claude Code hooks

`okf hook session-start` tells a new session where the project's bundle is. `okf hook stop` blocks the end of a turn that changed code in a repo with a bundle but did not update the bundle. Add them to `~/.claude/settings.json`:

```json
{
  "hooks": {
    "SessionStart": [{ "hooks": [{ "type": "command", "command": "okf hook session-start", "timeout": 5 }] }],
    "Stop": [{ "hooks": [{ "type": "command", "command": "okf hook stop", "timeout": 10 }] }]
  }
}
```

## Develop

`cargo build --release`, `cargo test --release`. Design, results and decisions are in `.okf/`. The benchmarks and the judges that hold `okf validate` and the hooks to the tools they replaced live in a separate private repo, because their data holds private agent transcripts.

## License

MIT (`LICENSE`). The OKF spec is Apache-2.0, and parts of the skill come from okf-skills (MIT): see `NOTICE`.
