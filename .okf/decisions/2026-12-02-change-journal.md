---
type: Decision
title: okf changed reads okf's own change journal, and git for the time before it
description: 2026-12-02 - okf changed lists added, changed and removed files and sections since a time from a journal okf keeps in the cache folder; no git is needed; a bundle that git tracks also gets the time before its journal began from git; log.md entries of the window print with it.
tags: [changed, journal, cache]
keywords: [okf changed, change journal, changes.jsonl, what changed, since, history]
status: draft
generated: { by: claude-code/claude-fable-5-2, at: 2026-12-02T22:25:00+07:00 }
---

# Decision

`okf changed --since <time>` answers "what changed in my knowledge" from a journal that okf writes itself. The journal works for every bundle, because not every bundle is in a git repository. When git tracks the bundle, git fills the part of the window that is older than the journal.

For each bundle it prints the files added, changed and removed in the window, the sections that changed in each file with their line counts, and the `log.md` entries of the window. The first line is the overview: bundles, files, sections and log entries counted.

# How it works

- **Snapshot.** `changes-state.json` in the bundle's cache folder holds, for each file, its size, change time, content hash, title, and one row per section (slug, heading, lines, hash of heading path and body).
- **Observe.** `changes::observe` (`src/changes.rs`) walks the bundle, reads only files whose size or change time differs from the snapshot, and compares outlines. It appends one event per added, changed or removed file to `changes.jsonl`, then writes the snapshot.
- **When it runs.** At the start of `okf changed`, and when a search cache rebuilds because a file's stamp differs from the cache (`okf find`, the hooks). A warm run, and a rebuild for the racy-mtime window alone, do not run it.
- **Event time.** The file's own change time when it is later than the last observation; else the time okf saw the change (a file that arrived with an old time, a removed file).
- **One writer.** A lock file lets one process observe; a second one skips. The journal is written before the snapshot, so a crash between the two repeats an event, and the reader drops a repeat by its content hash.
- **Merge.** Several events for one file in a window print as one: added then changed is added; added then removed is not listed.
- **Scope.** The same bundle set as `okf find`: `--bundle`, else `config::resolve`, else the own bundle, else the bundles up to 4 levels below.
- **`log.md`.** It is never listed as a changed file. Its entries print by their date and time; an entry with no time counts when its day touches the window.

# Limits

- The journal knows nothing before its first run. For that time a bundle in git gets its commits and uncommitted edits; any other bundle says the changes are unknown.
- It is per machine and per cache folder, like `.okfcache`. Deleting the cache folder deletes the history.
- Changes between two observations of the same file are one event.
- A section is matched by its slug. A renamed heading prints as one removed and one added section.
- Without the old text, a changed section shows its line count before and after, not which lines.
- A change pulled from another machine shows at the time okf first saw it.

# Git for the time before the journal

When the window starts before the journal began (or there is no journal) and git tracks the bundle, `git_events` fills that part of the window:

- **Commits.** One `git log --name-status` lists the files the commits of that time touched. For each file, the text before its first commit of the window is compared with the text after its last, with the same section diff as the journal. One `git cat-file --batch` process reads all the texts. The event time is the last commit's time.
- **Uncommitted edits.** When a journal starts, `git status` lists the files that differ from `HEAD`. Each is compared with `HEAD`, dated by its file change time, and written to the journal once (`"from": "git-worktree"`). So a file that was added and not committed before the journal began stays "added" after later edits.
- **After the journal began**, the journal is the only source. A commit made then was already recorded as the edit it holds.
- git is asked only in this case: 3 to 5 git processes per bundle. A window inside the journal's time starts no git process. A bundle outside git, or one git ignores, keeps the note that earlier changes are unknown.

# Why the journal stays the main source

git knows only bundles in a repository, and it has no time for an uncommitted edit except the file's own. The journal is the same for every bundle and sees an edit when it happens.

# Measured

2026-12-02. Each commit that touched a bundle was exported in order, `okf changed` observed it, and the new journal events were compared with `git diff` between the two commits.

| Bundle | Commit steps | File sets equal to git | Sections git touched | Missed | Extra |
|---|---|---|---|---|---|
| this repo's `.okf` | 6 | 6 | 8 | 0 | 1 |
| the 640-concept bundle | 52 | 52 | 1,687 | 0 | 2 |
| a 90-concept bundle | 59 | 59 | 181 | 0 | 1 |

The extra in this repo was checked by hand and is a real change: a paragraph left one section for a new one above it, which git shows as one insertion. The other 3 extras were not checked by hand.

Limit of this check: the oracle maps git's changed lines to sections with a small parser of its own, so it is a second reading of the same files, not a ground truth for sections.

# Runs

Two files per bundle in the cache folder: `changes.jsonl` and `changes-state.json` · owner: `okf changed` · kill when: the command is removed. Above 2 MiB the journal drops events older than 180 days. No daemon and no schedule: it is written only while an okf command runs.
