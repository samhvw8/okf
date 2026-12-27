//! okf install: put the okf skill and hooks into the agent harnesses on this machine.
//!
//! okf never edits a file another program owns. With ccp it hands the work to ccp. Without
//! ccp, Claude Code gets its plugin through the claude command. Codex always gets the same
//! plugin through the codex command (ccp does not port to Codex). The other harnesses get
//! files in folders of their own (a plugin file, an extension file, a plugin folder), each
//! written from the copy built into this binary, so they always match its version.

use anyhow::{Result, bail};
use std::io::Write;
use std::path::{Path, PathBuf};

const REPO: &str = "samhvw8/okf";
/// In every skill or plugin folder okf installs: only a folder that holds it is replaced or removed.
const MARKER: &str = ".okf-install";

const OPENCODE_PLUGIN: &str = include_str!("../plugins/opencode-okf/okf.ts");
const OMP_EXTENSION: &str = include_str!("../plugins/omp-okf/okf-docs.ts");
const PI_EXTENSION: &str = include_str!("../plugins/pi-okf/okf-docs.ts");
const AGY_PLUGIN_JSON: &str = include_str!("../plugins/agy-okf/plugin.json");
const AGY_HOOKS_JSON: &str = include_str!("../plugins/agy-okf/hooks.json");

/// The skill, file by file. tests/cli.rs checks this list against skills/okf on disk.
pub const SKILL_FILES: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("../skills/okf/SKILL.md")),
    ("guide.md", include_str!("../skills/okf/guide.md")),
    ("LICENSE-okf-skills", include_str!("../skills/okf/LICENSE-okf-skills")),
    ("reference/APACHE-2.0.txt", include_str!("../skills/okf/reference/APACHE-2.0.txt")),
    ("reference/SPEC.md", include_str!("../skills/okf/reference/SPEC.md")),
    ("reference/commands.md", include_str!("../skills/okf/reference/commands.md")),
    ("reference/search-scope.md", include_str!("../skills/okf/reference/search-scope.md")),
    ("reference/workflows/correct.md", include_str!("../skills/okf/reference/workflows/correct.md")),
    ("reference/workflows/distill.md", include_str!("../skills/okf/reference/workflows/distill.md")),
    ("reference/workflows/graph.md", include_str!("../skills/okf/reference/workflows/graph.md")),
    ("reference/workflows/ingest.md", include_str!("../skills/okf/reference/workflows/ingest.md")),
    ("reference/workflows/lint.md", include_str!("../skills/okf/reference/workflows/lint.md")),
    ("reference/workflows/query.md", include_str!("../skills/okf/reference/workflows/query.md")),
    ("reference/workflows/share-pull.md", include_str!("../skills/okf/reference/workflows/share-pull.md")),
    ("reference/workflows/wikiskill.md", include_str!("../skills/okf/reference/workflows/wikiskill.md")),
    ("templates/concept.md", include_str!("../skills/okf/templates/concept.md")),
    ("templates/index.md", include_str!("../skills/okf/templates/index.md")),
    ("templates/log.md", include_str!("../skills/okf/templates/log.md")),
    ("templates/init/getting-started.md", include_str!("../skills/okf/templates/init/getting-started.md")),
    ("templates/init/index.md", include_str!("../skills/okf/templates/init/index.md")),
    ("templates/init/log.md", include_str!("../skills/okf/templates/init/log.md")),
];

pub struct Opts {
    pub yes: bool,
    pub check: bool,
    pub uninstall: bool,
    pub no_ccp: bool,
    pub no_stop: bool,
    pub force: bool,
    pub harness: Vec<String>,
}

enum Step {
    /// A command of the program that owns the target. Shown, and run with --yes.
    Run { harness: &'static str, what: String, program: String, args: Vec<String> },
    /// One file of okf's own in a harness folder.
    File { harness: &'static str, what: &'static str, path: PathBuf, content: String },
    /// A folder of okf's own: these files and the marker, nothing else.
    Folder { harness: &'static str, what: &'static str, path: PathBuf, files: Vec<(String, String)> },
}

fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

/// The profile ccp links to: the one `ccp which` names. `.` (ccp's word for the active
/// profile) fails in a shell with no active profile, so the name is passed.
fn ccp_profile() -> String {
    let name = std::process::Command::new("ccp")
        .arg("which")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        // "default (account default, from CLAUDE_CONFIG_DIR)": the first word is the name.
        .and_then(|o| String::from_utf8_lossy(&o.stdout).lines().rev().find(|l| !l.trim().is_empty()).and_then(|l| l.split_whitespace().next().map(str::to_string)));
    name.unwrap_or_else(|| ".".to_string())
}

fn home() -> Result<PathBuf> {
    match std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        Some(h) => Ok(PathBuf::from(h)),
        None => bail!("HOME is not set: okf install cannot find the harness folders"),
    }
}

fn skill_files(prefix: &str) -> Vec<(String, String)> {
    SKILL_FILES.iter().map(|(p, c)| (format!("{prefix}{p}"), c.to_string())).collect()
}

/// The first line of a file okf writes, so a later run knows the file is its own.
fn stamped(content: &str) -> String {
    format!("// Installed by okf install ({}). okf uninstall removes this file.\n{content}", env!("CARGO_PKG_VERSION"))
}

/// The harness names --harness takes. `ccp` is Claude Code through ccp.
pub const HARNESSES: &[&str] = &["claude", "ccp", "codex", "opencode", "omp", "pi", "agy", "agents", "gemini"];

fn plan(o: &Opts, home: &Path) -> (Vec<Step>, Vec<String>) {
    let want = |h: &str| o.harness.is_empty() || o.harness.iter().any(|x| x == h);
    let only_ccp = !o.harness.is_empty() && !want("claude") && want("ccp");
    let mut steps = Vec::new();
    let mut skipped = Vec::new();
    let ccp = if o.no_ccp { None } else { on_path("ccp").filter(|_| home.join(".ccp").is_dir()) };

    if want("claude") || only_ccp {
        if only_ccp && ccp.is_none() {
            skipped.push("ccp: the ccp command is not on PATH, or ~/.ccp does not exist".to_string());
        } else if ccp.is_some() {
            let mut items = vec!["skills/okf", "hooks/okf"];
            if !o.no_stop {
                items.push("hooks/okf-stop");
            }
            // What ccp already has is read, never written: ccp install refuses an item its hub
            // holds, so such an item is updated and linked, and only a missing one is installed.
            let profile = ccp_profile();
            let root = home.join(".ccp");
            let there = |p: &Path| std::fs::symlink_metadata(p).is_ok();
            let (mut missing, mut to_link, mut have) = (Vec::new(), Vec::new(), false);
            for it in &items {
                let hub = root.join("hub").join(it);
                let linked = root.join("profiles").join(&profile).join(it);
                if o.uninstall {
                    if there(&linked) {
                        steps.push(Step::Run { harness: "claude (ccp)", what: format!("unlink {it} from profile {profile}"), program: "ccp".into(), args: vec!["unlink".into(), profile.clone(), it.to_string()] });
                    }
                } else if !there(&hub) {
                    missing.push(it.to_string());
                } else if std::fs::read_link(&hub).is_ok_and(|t| t.to_string_lossy().contains(&REPO.replace('/', "--"))) {
                    have = true;
                    if !there(&linked) {
                        to_link.push(it.to_string());
                    }
                } else {
                    skipped.push(format!("ccp: the hub item {it} exists and does not come from {REPO}; it is left as it is"));
                }
            }
            if have {
                steps.push(Step::Run { harness: "claude (ccp)", what: "update the okf items ccp already has".into(), program: "ccp".into(), args: vec!["source".into(), "update".into(), REPO.into()] });
            }
            if !missing.is_empty() {
                let mut args = vec!["install".to_string(), REPO.to_string()];
                args.extend(missing);
                args.extend(["--link".to_string(), profile.clone()]);
                steps.push(Step::Run { harness: "claude (ccp)", what: "the skill and the hooks as ccp items, linked to the profile; ccp mirrors the skill to its other harnesses".into(), program: "ccp".into(), args });
            }
            for it in to_link {
                steps.push(Step::Run { harness: "claude (ccp)", what: format!("link {it} to profile {profile}"), program: "ccp".into(), args: vec!["link".into(), profile.clone(), it] });
            }
        } else if on_path("claude").is_some() {
            if o.uninstall {
                steps.push(Step::Run { harness: "claude", what: "remove the okf plugin".into(), program: "claude".into(), args: vec!["plugin".into(), "uninstall".into(), "okf@okf".into()] });
            } else {
                steps.push(Step::Run { harness: "claude", what: "add the okf marketplace".into(), program: "claude".into(), args: vec!["plugin".into(), "marketplace".into(), "add".into(), REPO.into()] });
                steps.push(Step::Run { harness: "claude", what: "install the okf plugin (skill and hooks)".into(), program: "claude".into(), args: vec!["plugin".into(), "install".into(), "okf@okf".into()] });
            }
        } else {
            skipped.push("claude: neither ccp nor the claude command is on PATH".to_string());
        }
    }
    if want("codex") {
        if on_path("codex").is_some() {
            if o.uninstall {
                steps.push(Step::Run { harness: "codex", what: "remove the okf plugin".into(), program: "codex".into(), args: vec!["plugin".into(), "remove".into(), "okf@okf".into()] });
            } else {
                steps.push(Step::Run { harness: "codex", what: "add the okf marketplace".into(), program: "codex".into(), args: vec!["plugin".into(), "marketplace".into(), "add".into(), REPO.into()] });
                steps.push(Step::Run { harness: "codex", what: "install the okf plugin (skill and hooks); then trust the hooks once with /hooks in Codex".into(), program: "codex".into(), args: vec!["plugin".into(), "add".into(), "okf@okf".into()] });
            }
        } else {
            skipped.push("codex: the codex command is not on PATH".to_string());
        }
    }
    if want("pi") {
        let dir = std::env::var_os("PI_CODING_AGENT_DIR").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".pi/agent"));
        if dir.is_dir() {
            steps.push(Step::File { harness: "pi", what: "the extension that runs okf hook session-start and prompt", path: dir.join("extensions/okf-docs.ts"), content: stamped(PI_EXTENSION) });
            steps.push(Step::Folder { harness: "pi", what: "the okf skill", path: dir.join("skills/okf"), files: skill_files("") });
        } else {
            skipped.push(format!("pi: {} does not exist", dir.display()));
        }
    }
    if want("opencode") {
        let dir = home.join(".config/opencode");
        if dir.is_dir() {
            steps.push(Step::File { harness: "opencode", what: "the plugin that runs okf hook session-start and prompt", path: dir.join("plugins/okf.ts"), content: stamped(OPENCODE_PLUGIN) });
            if ccp.is_none() {
                steps.push(Step::Folder { harness: "opencode", what: "the okf skill", path: dir.join("skills/okf"), files: skill_files("") });
            }
        } else {
            skipped.push(format!("opencode: {} does not exist", dir.display()));
        }
    }
    if want("omp") {
        let dir = home.join(".omp/agent");
        if dir.is_dir() {
            steps.push(Step::File { harness: "omp", what: "the extension that runs okf hook session-start and prompt", path: dir.join("extensions/okf-docs.ts"), content: stamped(OMP_EXTENSION) });
            if ccp.is_none() {
                steps.push(Step::Folder { harness: "omp", what: "the okf skill", path: dir.join("skills/okf"), files: skill_files("") });
            }
        } else {
            skipped.push(format!("omp: {} does not exist", dir.display()));
        }
    }
    if want("agy") {
        let dir = home.join(".gemini/config");
        if ccp.is_some() {
            skipped.push("agy: ccp ports the linked hooks and skills to agy (ccp agy sync)".to_string());
        } else if dir.is_dir() {
            let mut files = vec![("plugin.json".to_string(), AGY_PLUGIN_JSON.to_string()), ("hooks.json".to_string(), AGY_HOOKS_JSON.to_string())];
            files.extend(skill_files("skills/okf/"));
            steps.push(Step::Folder { harness: "agy", what: "the okf plugin: hooks and the skill", path: dir.join("plugins/okf"), files });
        } else {
            skipped.push(format!("agy: {} does not exist", dir.display()));
        }
    }
    if want("agents") {
        let dir = home.join(".agents");
        let explicit = o.harness.iter().any(|x| x == "agents");
        if dir.is_dir() || home.join(".cursor").is_dir() || explicit {
            steps.push(Step::Folder {
                harness: "agents",
                what: "the okf skill in ~/.agents/skills/okf (agentskills.io: Cursor, Copilot, OpenCode, Codex)",
                path: dir.join("skills/okf"),
                files: skill_files(""),
            });
        } else {
            skipped.push(format!("agents: neither {} nor ~/.cursor exists", dir.display()));
        }
    }
    if want("gemini") {
        if on_path("gemini").is_some() {
            if o.uninstall {
                steps.push(Step::Run {
                    harness: "gemini",
                    what: "remove the okf Gemini CLI extension".into(),
                    program: "gemini".into(),
                    args: vec!["extensions".into(), "uninstall".into(), "okf".into()],
                });
            } else {
                steps.push(Step::Run {
                    harness: "gemini",
                    what: "install the okf Gemini CLI extension (gemini-extension.json)".into(),
                    program: "gemini".into(),
                    args: vec![
                        "extensions".into(),
                        "install".into(),
                        format!("https://github.com/{REPO}"),
                    ],
                });
            }
        } else {
            skipped.push("gemini: the gemini command is not on PATH".to_string());
        }
    }
    (steps, skipped)
}

#[derive(PartialEq)]
enum State {
    Missing,
    Same,
    Differs,
    /// There, and not written by okf install: never replaced or removed without --force.
    Foreign,
}

fn file_state(path: &Path, content: &str) -> State {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return State::Foreign;
    }
    match std::fs::read_to_string(path) {
        Err(_) if path.exists() => State::Foreign,
        Err(_) => State::Missing,
        Ok(t) if t == content => State::Same,
        Ok(t) if t.starts_with("// Installed by okf install") => State::Differs,
        Ok(_) => State::Foreign,
    }
}

fn folder_state(path: &Path, files: &[(String, String)]) -> State {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return State::Foreign;
    }
    if !path.exists() {
        return State::Missing;
    }
    if !path.join(MARKER).is_file() {
        return State::Foreign;
    }
    if files.iter().all(|(rel, c)| std::fs::read_to_string(path.join(rel)).is_ok_and(|t| &t == c)) { State::Same } else { State::Differs }
}

fn write_file(path: &Path, content: &str) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = path.with_extension("okf-install.tmp");
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn run(o: &Opts, out: &mut Vec<u8>) -> Result<()> {
    for h in &o.harness {
        if !HARNESSES.contains(&h.as_str()) {
            bail!("unknown harness {h:?}: use {}", HARNESSES.join(", "));
        }
    }
    let home = home()?;
    let (steps, skipped) = plan(o, &home);
    let verb = if o.uninstall { "uninstall" } else { "install" };
    let apply = o.yes && !o.check;
    let (mut drift, mut foreign, mut failed) = (0usize, 0usize, 0usize);
    if steps.is_empty() {
        writeln!(out, "Nothing to {verb}: no harness was found.")?;
    }
    for s in &steps {
        match s {
            Step::Run { harness, what, program, args } => {
                let line = format!("{program} {}", args.join(" "));
                if o.check {
                    writeln!(out, "{harness:<13} not checked: {program} owns this part ({what})")?;
                } else if apply {
                    let st = std::process::Command::new(program).args(args).stdin(std::process::Stdio::null()).output();
                    match st {
                        Ok(r) if r.status.success() => writeln!(out, "{harness:<13} done     {line}")?,
                        Ok(r) => {
                            failed += 1;
                            let err = String::from_utf8_lossy(&r.stderr);
                            writeln!(out, "{harness:<13} FAILED   {line}\n              {}", err.lines().last().unwrap_or("no error text").trim())?;
                        }
                        Err(e) => {
                            failed += 1;
                            writeln!(out, "{harness:<13} FAILED   {line}\n              {e}")?;
                        }
                    }
                } else {
                    writeln!(out, "{harness:<13} run      {line}\n              {what}")?;
                }
            }
            Step::File { harness, what, path, content } => {
                let st = file_state(path, content);
                report(o, apply, harness, what, path, &st, &mut drift, &mut foreign, out)?;
                if apply && (st != State::Foreign || o.force) {
                    if o.uninstall {
                        if st != State::Missing {
                            std::fs::remove_file(path)?;
                        }
                    } else if st != State::Same {
                        write_file(path, content)?;
                    }
                }
            }
            Step::Folder { harness, what, path, files } => {
                let st = folder_state(path, files);
                report(o, apply, harness, what, path, &st, &mut drift, &mut foreign, out)?;
                if apply && (st != State::Foreign || o.force) {
                    if o.uninstall {
                        if st != State::Missing {
                            std::fs::remove_dir_all(path)?;
                        }
                    } else if st != State::Same {
                        if path.exists() {
                            std::fs::remove_dir_all(path)?;
                        }
                        for (rel, c) in files {
                            write_file(&path.join(rel), c)?;
                        }
                        write_file(&path.join(MARKER), &format!("okf install {}\n", env!("CARGO_PKG_VERSION")))?;
                    }
                }
            }
        }
    }
    for s in &skipped {
        writeln!(out, "skipped       {s}")?;
    }
    if o.check {
        if drift + foreign > 0 {
            bail!("{} part(s) are missing or differ from this okf ({}): run okf install --yes", drift + foreign, env!("CARGO_PKG_VERSION"));
        }
        writeln!(out, "The files okf installs match this okf ({}).", env!("CARGO_PKG_VERSION"))?;
    } else if !apply && !steps.is_empty() {
        writeln!(out, "Nothing was changed. Run it: okf {verb} --yes")?;
    }
    if foreign > 0 && apply && !o.force {
        bail!("{foreign} target(s) exist and were not written by okf install, so they were left as they are. Move them away, or pass --force to replace them");
    }
    if failed > 0 {
        bail!("{failed} command(s) failed (see FAILED above)");
    }
    if apply && !o.uninstall && on_path("okf").is_none() {
        writeln!(out, "Note: okf is not on PATH. The hooks run the okf command, so put this binary on PATH.")?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn report(o: &Opts, apply: bool, harness: &str, what: &str, path: &Path, st: &State, drift: &mut usize, foreign: &mut usize, out: &mut Vec<u8>) -> Result<()> {
    let p = path.display();
    let word = match (o.uninstall, st) {
        (_, State::Foreign) => {
            *foreign += 1;
            if o.force && apply { "replaced" } else { "NOT OURS" }
        }
        (true, State::Missing) => "absent  ",
        (true, _) => if apply { "removed " } else { "remove  " },
        (false, State::Same) => "same    ",
        (false, State::Missing) => {
            *drift += 1;
            if o.check { "MISSING " } else if apply { "written " } else { "write   " }
        }
        (false, State::Differs) => {
            *drift += 1;
            if o.check { "DIFFERS " } else if apply { "updated " } else { "update  " }
        }
    };
    writeln!(out, "{harness:<13} {word} {p}\n              {what}")?;
    Ok(())
}
