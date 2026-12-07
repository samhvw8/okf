# Configure search scope

Use this when the user types `/okf config` or asks to set up which bundles okf searches.

`okf find` and the prompt hook search the cwd's own bundle, plus what two files named `okf.config.toml` add. `okf config init` previews and writes `okf.config.toml` (dry-run by default; `--yes` writes; `--user` targets the user file). Never write or overwrite these files without user confirmation.

## The two files

User file, `$XDG_CONFIG_HOME/okf.config.toml`, else `~/.config/okf.config.toml`:

```toml
always = ["~/notes/knowledge", "~/infra/.okf"]  # searched from every folder
children = 0   # how many levels of child bundles to search, by default (0 to 4)
symlink_guard = true   # the default; leave the line out unless the user wants it off
```

Project file, `okf.config.toml` in a project folder. It governs that folder and the folders below it, until a nearer one:

```toml
children = 1                 # wins over the user file's default
also = ["libs/shared/.okf"]  # extra bundles inside this folder
always = false               # optional: do not add the user's always list here
```

Both files, with a comment on each line, are in the okf repo: `examples/okf.config.user.toml` and `examples/okf.config.project.toml` (https://github.com/samhvw8/okf/tree/main/examples). Start from them when you propose a file.

- A bundle path is a `.okf` folder, a project folder that holds `.okf`, or a folder whose `index.md` has `okf_version` (a bundle root with no `.okf`).
- User file: paths are absolute or start with `~/`.
- Project file: `also` paths are relative and must stay inside the project folder. No absolute path, no `~`, no `..` or symlink that leaves it. It cannot list `always` bundles, only `always = false`.
- `children` counts levels below the project folder of the cwd's own bundle, or below the cwd when it has no bundle. A project file's `children` never reaches a bundle outside that file's folder.
- Project files count only under the home folder.
- A valid file counts even when it is empty: it turns the 4-level scan off.
- A broken project file narrows the search to the own bundle until it is fixed. A broken user file is ignored. `okf config` shows both and exits 1.
- The leak rule covers the paths a project file names and the bundles its `children` reach.
- `symlink_guard` is on by default, also with no config file. A symlinked file or folder inside a bundle that leads out of the bundle is not read by `okf find`, `okf wake`, the prompt hook or the cache, and `okf show` refuses it. A symlink that stays inside the bundle works. Only the user file can say `symlink_guard = false`; the key in a project file is an error. When it is off, `okf config` prints `Symlink guard: OFF`.
- With no file at all, okf keeps its built-in rule: the own bundle, else every bundle up to 4 levels down.
- `okf find` searches the whole set. The prompt hook injects a concept from a bundle other than the own one only when the prompt names that bundle's folder, or a prompt word is in the concept's title, file name, keywords or aliases and it scores high. So a shared bundle stays quiet on everyday prompts.

## Steps

### Monorepo or workspace folder (quick setup)

1. Run `okf config` to inspect what is currently loaded.
2. Run `okf config init` (dry-run). It detects child `.okf/` depth and monorepo markers, adds `also = [".okf"]` if the root also has `.okf/`, and prints the proposed `okf.config.toml`.
3. Show the proposed TOML to the user. If an `okf.config.toml` already exists, show a `diff -u` against it too.
4. After the user confirms, run `okf config init --yes` (add `--force` only when overwriting an existing file), then verify with `okf config`.

### Full setup (user file and project files)

1. Run `okf config`. It prints which files were read, each bundle in the search set with its reason (`own`, `child`, `also`, `always`), and every error.
2. List the bundles on the machine, bounded. `okf find --all-bundles` searches, it does not list. Use:

   ```bash
   find ~ -maxdepth 5 -type d -name .okf -not -path '*/node_modules/*' -not -path '*/Library/*' -not -path '*/.Trash/*' 2>/dev/null | head -100
   ```

   A bundle root with no `.okf` does not show in that list. Question 4 covers it.
3. Ask the user these four questions, in one message:
   1. How many levels of child bundles should a folder search by default? (0 is the usual answer.)
   2. Which bundles should be searched from everywhere? (Offer the ones from step 2 that look shared, such as a notes or an infra bundle.)
   3. Which project folders may search their children, and how deep?
   4. Where is the knowledge store, if there is one?

   Do not ask about `symlink_guard`, and do not write the key. Set `symlink_guard = false` only when the user says a bundle of theirs uses symlinks to files outside it on purpose (`okf show` then fails with `a symlink leads outside the bundle`). Warn first: it is machine-wide, so a cloned repo's bundle can then read any file the user can read through a symlink.
4. For the user file, run `okf config init --user ...` (or show the proposed file in full). If a file already exists, show a diff against it (`diff -u` of the existing file and your proposal). Never overwrite an existing file without showing the diff.
5. Write or apply (`--yes` / `--yes --force`) only after the user confirms.
6. Run `okf config` again, in a folder each file governs, and show the result. Exit code 1 means an error is listed: fix it and run again.
