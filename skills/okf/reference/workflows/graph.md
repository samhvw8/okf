# Workflow: Graph Audit & Explorer (`/okf graph`)

Inspect the link structure, PageRank hubs, trust tiers, and health of an OKF v0.3 bundle with zero daemons and zero external servers.

## Commands

```bash
okf graph                          # concise terminal audit
okf graph --mentions               # also scan prose for unlinked concept names
okf graph --json                   # machine-readable JSON (never paginated)
okf graph --html <out/graph.html>  # zero-CDN single-file 2D canvas explorer
```

Pass `--all` to include paths listed in `.okfignore`.

## How to interpret the output

- **PageRank hubs:** the highest-centrality concepts. Keep these accurate, well-structured, and human-verified first.
- **Trust tiers:** compare counts of `human-reviewed`, `machine-confirmed`, and `unverified` *(plus `stale verification` and `expired stale_after` counts)*. Low `human-reviewed` coverage on top hubs is a high-leverage review queue.
- **Orphans:** concepts with zero inbound links. Either link them from a relevant concept or folder `index.md`, or archive them if obsolete.
- **Wanted pages:** link targets referenced by active concepts that do not exist yet. Create a concept only when multiple notes genuinely depend on it.
- **Broken supersessions:** `superseded_by` edges pointing at missing files or circular chains. Fix these before trusting `okf find --expand`.
- **Epistemic edges:** `SUPERSEDES`, `CONTRADICTS`, `CORROBORATES`, `EXTENDS`, and `COMPLEMENTS` links (`x-kc-*` frontmatter fields).
- **Unlinked mentions (`--mentions`):** prose references skipping frontmatter, code fences, headings, inline code, links, and URLs. Review candidates before turning them into RFC 3986 relative `.md` links.

## HTML explorer notes

- `okf graph --html <file>` writes a standalone HTML file with inline CSS/JS and zero network requests.
- Save exploratory HTML outputs in your scratch directory or `reports/`, **not** inside `.okf/`.
- Drag pans the graph, scroll zooms, and clicking a node opens its details and neighborhood.
