//! okf.config.toml: the search scope of `okf find` and `okf hook prompt`.
//! Every test runs with a temp HOME and no XDG_CONFIG_HOME, so the real user file is never read.

use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn write(p: &Path, body: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

/// (bundle root under home, concept path, title, keywords, a query only this concept answers)
const BUNDLES: &[(&str, &str, &str, &str, &str)] = &[
    ("kb", "apis/stripe.md", "Stripe webhook retries", "stripe, webhook", "stripe webhook"),
    ("infra/.okf", "servers/gpu-box.md", "GPU box runbook", "gpu, nvidia", "gpu nvidia"),
    ("dot/.okf", "shell/aliases.md", "Zsh aliases", "zsh, aliases", "zsh aliases"),
    ("work/app/.okf", "runbooks/deploy.md", "Deploy runbook", "deploy, rollback", "deploy rollback"),
    ("work/app/svc/.okf", "design/auth.md", "Auth gateway", "jwt, auth", "jwt auth"),
    ("work/app/libs/shared/.okf", "design/queue.md", "Job queue", "kafka, queue", "kafka queue"),
    ("work/app/libs/deep/x/.okf", "design/ledger.md", "Ledger schema", "ledger, schema", "ledger schema"),
    ("outside/secret/.okf", "plans/private.md", "Secret merger plans", "merger, secret", "merger secret"),
];

struct World {
    root: PathBuf,
    home: PathBuf,
}

impl World {
    /// home/kb is a bundle root itself (index.md with okf_version); the others are .okf folders.
    /// home/work has no bundle of its own; home/work/app has one, with bundles 1, 2 and 3 levels below it.
    fn new(name: &str) -> World {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("okf-config-test-{}-{n}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let home = root.join("home");
        for (b, rel, title, kw, _) in BUNDLES {
            let b = home.join(b);
            write(&b.join("index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
            write(
                &b.join(rel),
                &format!("---\ntype: Reference\ntitle: {title}\ndescription: Notes on {title}.\nkeywords: [{kw}]\n---\n# Notes\n{title}: how it works and why. Terms: {kw}.\n"),
            );
        }
        for git in ["work/.git", "work/app/.git"] {
            fs::create_dir_all(home.join(git)).unwrap();
        }
        fs::create_dir_all(home.join("work/app/src")).unwrap();
        fs::create_dir_all(home.join("empty/.git")).unwrap();
        fs::create_dir_all(root.join("state")).unwrap();
        World { root, home }
    }

    fn user(&self, toml: &str) {
        write(&self.home.join(".config/okf.config.toml"), toml);
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.home.join(rel)
    }

    fn run(&self, cwd: &Path, args: &[&str], stdin: Option<&str>) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_okf"));
        cmd.current_dir(cwd).args(args);
        cmd.env("HOME", &self.home).env("TMPDIR", self.root.join("state"));
        for k in ["XDG_CONFIG_HOME", "OKF_NO_PROMPT_HOOK", "OKF_PROMPT_HOOK", "OKF_CACHE", "OKF_CACHE_DIR"] {
            cmd.env_remove(k);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        if let Some(s) = stdin {
            child.stdin.as_mut().unwrap().write_all(s.as_bytes()).unwrap();
        }
        drop(child.stdin.take());
        // No okf call here may block: a hang fails the test instead of the run.
        let start = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed().as_secs() >= 20 {
                let _ = child.kill();
                panic!("okf {args:?} in {} did not finish in 20 s", cwd.display());
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        child.wait_with_output().unwrap()
    }

    fn find(&self, cwd: &Path, query: &str) -> Output {
        self.run(cwd, &["find", query], None)
    }

    fn hook(&self, cwd: &Path, prompt: &str) -> Output {
        let v = serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": prompt, "cwd": cwd.to_string_lossy()});
        let o = self.run(cwd, &["hook", "prompt"], Some(&v.to_string()));
        assert!(o.status.success(), "hook prompt must exit 0: {}", err(&o));
        o
    }

    fn config(&self, cwd: &Path) -> (Value, Output) {
        let o = self.run(cwd, &["config", "--json"], None);
        let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("config --json: {e}\n{}{}", out(&o), err(&o)));
        (v, o)
    }

    /// The search set as "reason path-under-home" lines, in order.
    fn set(&self, cwd: &Path) -> Vec<String> {
        let (v, _) = self.config(cwd);
        v["bundles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| {
                let p = Path::new(b["path"].as_str().unwrap());
                format!("{} {}", b["reason"].as_str().unwrap(), p.strip_prefix(&self.home).unwrap_or(p).display())
            })
            .collect()
    }

    /// Which fixture bundles answer their own query through find, and through the hook.
    fn answering(&self, cwd: &Path) -> (Vec<&'static str>, Vec<&'static str>) {
        let (mut by_find, mut by_hook) = (Vec::new(), Vec::new());
        for (b, rel, _, _, q) in BUNDLES {
            if out(&self.find(cwd, q)).contains(rel) {
                by_find.push(*b);
            }
            let folder = b.trim_end_matches("/.okf").rsplit('/').next().unwrap();
            if out(&self.hook(cwd, &format!("in {folder}, tell me about {q}"))).contains(rel) {
                by_hook.push(*b);
            }
        }
        (by_find, by_hook)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn no_config_keeps_the_built_in_rule_byte_for_byte() {
    let w = World::new("no-config");
    let (work, app, empty) = (w.at("work"), w.at("work/app"), w.at("empty"));
    let mut got = String::new();
    let mut case = |name: &str, o: Output| {
        got.push_str(&format!("== {name} (exit {})\n{}-- stderr\n{}", o.status.code().unwrap_or(-1), out(&o), err(&o)));
    };
    // No bundle of its own: the 4-level down-scan and its labelled, merged output.
    case("find at work", w.find(&work, "kafka queue"));
    case("find at work, 3 levels down", w.find(&work, "ledger schema"));
    case("find at work, no match", w.find(&work, "zebra crossing"));
    // Own bundle: the single-bundle output. Child bundles are not searched.
    case("find at app", w.find(&app, "deploy rollback"));
    case("find at app, child concept", w.find(&app, "kafka queue"));
    case("find at empty", w.find(&empty, "deploy rollback"));
    // The hook: anchored at a multi-bundle root (the prompt names the project), plain inside a bundle.
    case("hook at work, project named", w.hook(&work, "in shared, how does the kafka queue work?"));
    case("hook at work, not anchored", w.hook(&work, "how does the kafka queue work?"));
    case("hook at app", w.hook(&app, "how do I deploy and rollback?"));
    case("hook at empty", w.hook(&empty, "how do I deploy and rollback?"));
    let got = got.replace(w.root.to_str().unwrap(), "<ROOT>");
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config_no_config_golden.txt");
    let want = fs::read_to_string(&golden).unwrap_or_default();
    assert_eq!(got, want, "output with no okf.config.toml changed (golden: {})", golden.display());
    // And okf config says no config is in effect, with exit 0.
    let (v, o) = w.config(&app);
    assert!(o.status.success() && v["configured"] == false && v["errors"].as_array().unwrap().is_empty(), "{v}");
}

#[test]
fn user_always_takes_the_three_path_forms() {
    let w = World::new("always");
    w.user("always = [\"~/kb\", \"~/infra\", \"~/dot/.okf\"]\nchildren = 0\n");
    let app = w.at("work/app");
    assert_eq!(
        w.set(&app),
        ["own work/app/.okf", "always kb", "always infra/.okf", "always dot/.okf"],
        "a bundle root, a project folder and a .okf folder"
    );
    let (by_find, by_hook) = w.answering(&app);
    assert_eq!(by_find, ["kb", "infra/.okf", "dot/.okf", "work/app/.okf"]);
    assert_eq!(by_hook, by_find);

    // Hits from another bundle carry its label and how to read them; own hits read as before.
    let s = out(&w.find(&app, "stripe webhook"));
    assert!(s.starts_with("[kb] apis/stripe.md"), "{s}");
    let kb = w.home.join("kb");
    assert!(s.contains(&format!("Read the best: okf --bundle {} show apis/stripe.md", kb.display())), "{s}");
    let s = out(&w.find(&app, "deploy rollback"));
    assert!(s.starts_with("runbooks/deploy.md") && s.contains("Read the best: okf show runbooks/deploy.md"), "{s}");

    // The hook prints paths that okf show takes as they are, from the cwd.
    let s = out(&w.hook(&app, "in kb, tell me about stripe webhook"));
    assert!(s.contains("- ~/kb/apis/stripe.md#notes"), "{s}");
    for target in ["~/kb/apis/stripe.md#notes", "~/infra/.okf/servers/gpu-box.md"] {
        let typed = target.replacen('~', w.home.to_str().unwrap(), 1);
        let o = w.run(&app, &["show", &typed], None);
        assert!(o.status.success(), "okf show {typed}: {}", err(&o));
    }
    assert!(out(&w.run(&app, &["show", &format!("{}/apis/stripe.md#notes", kb.display())], None)).contains("Stripe webhook retries"));

    // A relative entry in the user file is rejected, and so is a folder that is no bundle.
    w.user("always = [\"kb\", \"~/work\", \"~/nowhere\", \"~/kb\"]\n");
    let (v, o) = w.config(&app);
    assert_eq!(o.status.code(), Some(1));
    let errs = v["errors"].to_string();
    assert!(errs.contains("must be an absolute path or start with ~/") && errs.contains("not a bundle") && errs.contains("not found"), "{errs}");
    assert_eq!(w.set(&app), ["own work/app/.okf", "always kb"]);
}

#[test]
fn children_depth_counts_from_the_cwd_or_the_own_bundles_folder() {
    let w = World::new("children");
    let (work, app, src) = (w.at("work"), w.at("work/app"), w.at("work/app/src"));
    // Depth 0 and a cwd with no bundle: nothing to search, and no down-scan.
    w.user("children = 0\n");
    assert!(w.set(&work).is_empty());
    let o = w.find(&work, "kafka queue");
    assert!(!o.status.success() && err(&o).contains("no .okf/ bundle found"), "{}{}", out(&o), err(&o));
    assert!(out(&w.hook(&work, "in shared, how does the kafka queue work?")).is_empty());
    assert_eq!(w.set(&app), ["own work/app/.okf"]);

    // The cwd has no bundle: levels are counted below the cwd.
    w.user("children = 1\n");
    assert_eq!(w.set(&work), ["child work/app/.okf"]);
    w.user("children = 2\n");
    assert_eq!(w.set(&work), ["child work/app/.okf", "child work/app/svc/.okf"]);

    // The cwd has a bundle: levels are counted below that bundle's project folder,
    // also when the cwd is deeper inside the project.
    w.user("children = 1\n");
    assert_eq!(w.set(&app), ["own work/app/.okf", "child work/app/svc/.okf"]);
    assert_eq!(w.set(&src), ["own work/app/.okf", "child work/app/svc/.okf"]);
    w.user("children = 2\n");
    let two = ["own work/app/.okf", "child work/app/libs/shared/.okf", "child work/app/svc/.okf"];
    assert_eq!(w.set(&app), two);
    let (by_find, by_hook) = w.answering(&src);
    assert_eq!(by_find, ["work/app/.okf", "work/app/svc/.okf", "work/app/libs/shared/.okf"]);
    assert_eq!(by_hook, by_find);
    w.user("children = 3\n");
    assert_eq!(w.set(&app).len(), 4, "the bundle 3 levels down");
}

#[test]
fn project_file_nearest_wins_and_beats_the_user_default() {
    let w = World::new("nearest");
    w.user("children = 0\nalways = [\"~/kb\"]\n");
    write(&w.at("work/okf.config.toml"), "children = 2\n");
    let (work, app, src) = (w.at("work"), w.at("work/app"), w.at("work/app/src"));
    assert_eq!(w.set(&work), ["child work/app/.okf", "child work/app/svc/.okf", "always kb"]);
    // The file in work/ governs app/ too, until app/ has its own.
    assert_eq!(w.set(&src).len(), 4);
    write(&app.join("okf.config.toml"), "children = 0\n");
    assert_eq!(w.set(&src), ["own work/app/.okf", "always kb"]);
    assert_eq!(w.set(&work).len(), 3, "the outer folder keeps its own file");
    // A project file that does not set children leaves the user default.
    write(&app.join("okf.config.toml"), "also = [\"svc\"]\n");
    let (v, _) = w.config(&src);
    assert_eq!((v["children"].as_u64(), v["children_from"].as_str()), (Some(0), Some("user")));
    assert_eq!(w.set(&src), ["own work/app/.okf", "also work/app/svc/.okf", "always kb"]);
    // A project file alone, with no user file, is a config in effect.
    fs::remove_file(w.home.join(".config/okf.config.toml")).unwrap();
    let (v, _) = w.config(&src);
    assert_eq!(v["configured"], true);
    assert_eq!(w.set(&src), ["own work/app/.okf", "also work/app/svc/.okf"]);
}

#[test]
fn project_file_above_home_is_never_read() {
    let w = World::new("above-home");
    write(&w.root.join("okf.config.toml"), "children = 4\n");
    let (v, _) = w.config(&w.at("work"));
    assert_eq!(v["configured"], false, "{v}");
    assert!(v["files"].as_array().unwrap().is_empty(), "{v}");
    // One in the home folder itself is read.
    write(&w.at("okf.config.toml"), "children = 1\n");
    let (v, _) = w.config(&w.at("work"));
    assert_eq!(v["configured"], true, "{v}");
    assert_eq!(w.set(&w.at("work")), ["child work/app/.okf"]);
}

#[test]
fn always_false_drops_the_user_bundles_in_that_project() {
    let w = World::new("always-false");
    w.user("always = [\"~/kb\", \"~/infra\"]\n");
    let (app, shared) = (w.at("work/app"), w.at("work/app/libs/shared"));
    assert_eq!(w.set(&app).len(), 3);
    write(&app.join("okf.config.toml"), "always = false\n");
    assert_eq!(w.set(&app), ["own work/app/.okf"]);
    assert_eq!(w.set(&shared), ["own work/app/libs/shared/.okf"], "it governs the folders below it too");
    assert!(!out(&w.find(&app, "stripe webhook")).contains("stripe.md"));
    assert!(out(&w.hook(&app, "tell me about stripe webhook")).is_empty());
    assert_eq!(w.set(&w.at("work")), ["always kb", "always infra/.okf"], "other folders keep them");
    write(&app.join("okf.config.toml"), "always = true\n");
    assert_eq!(w.set(&app).len(), 3);
}

#[test]
fn leak_rule_a_project_file_reaches_nothing_outside_its_folder() {
    let w = World::new("leak");
    let app = w.at("work/app");
    let secret = w.at("outside/secret");
    std::os::unix::fs::symlink(&secret, app.join("link-out")).unwrap();
    fs::create_dir_all(app.join("vendor")).unwrap();
    std::os::unix::fs::symlink(secret.join(".okf"), app.join("vendor/.okf")).unwrap();
    let bad = [
        secret.to_str().unwrap().to_string(), // absolute
        "~/outside/secret".to_string(),       // ~
        "../../outside/secret".to_string(),   // .. escape
        "svc/../../../outside/secret/.okf".to_string(),
        "link-out".to_string(),               // symlinked project folder
        "vendor".to_string(),                 // real folder, symlinked .okf
        "vendor/.okf".to_string(),
    ];
    let list: Vec<String> = bad.iter().map(|b| format!("{b:?}")).collect();
    // children = 4 also must not follow the symlinked vendor/.okf out of the project.
    write(&app.join("okf.config.toml"), &format!("children = 4\nalso = [{}, \"libs/shared\", \"libs/../svc\"]\n", list.join(", ")));

    let (v, o) = w.config(&app);
    assert_eq!(o.status.code(), Some(1), "{v}");
    let errors = v["errors"].as_array().unwrap();
    for b in &bad {
        assert!(errors.iter().any(|e| e["key"] == "also" && e["entry"] == b.as_str()), "{b} was not rejected: {v}");
    }
    assert!(errors.iter().any(|e| e["key"] == "children" && e["entry"].as_str().unwrap().ends_with("outside/secret/.okf")), "{v}");
    assert_eq!(errors.len(), bad.len() + 1, "{v}");
    let set = w.set(&app);
    assert!(set.iter().all(|m| !m.contains("outside")), "{set:?}");
    assert_eq!(set.len(), 4, "own and the three real bundles inside the project: {set:?}");

    // Nothing of the outside bundle reaches find or the hook, and each says why on stderr.
    let f = w.find(&app, "merger secret");
    assert!(!out(&f).contains("private.md") && !out(&f).contains("Secret merger"), "{}", out(&f));
    let h = w.hook(&app, "in secret, tell me about merger secret plans");
    assert!(out(&h).is_empty(), "{}", out(&h));
    // One stderr line for the eight errors: the first, and where to see the rest.
    for e in [err(&f), err(&h)] {
        assert!(e.lines().count() == 1 && e.contains("okf.config.toml") && e.contains("(+7 more: run okf config)"), "{e}");
    }
    assert!(out(&w.find(&app, "kafka queue")).contains("design/queue.md"), "valid entries of the same file still work");

    // A project file can never add always bundles. Such a file is ignored whole.
    w.user("children = 0\n");
    write(&app.join("okf.config.toml"), "always = [\"~/outside/secret\"]\nalso = [\"svc\"]\n");
    let (v, o) = w.config(&app);
    assert_eq!(o.status.code(), Some(1));
    assert!(v["errors"].to_string().contains("always may only be false in a project file"), "{v}");
    assert_eq!(w.set(&app), ["own work/app/.okf"]);
    assert!(!out(&w.find(&app, "merger secret")).contains("private.md"));
}

#[test]
fn bad_config_never_blocks_a_hook_and_fails_okf_config() {
    let bad_user = [
        "children = [",                    // not TOML
        "children = \"two\"\n",            // wrong type
        "children = 9\n",                  // out of range
        "children = 5\n",                  // the built-in scan depth, 4, is the most
        "children = -1\n",
        "children = 1.5\n",
        "always = \"~/kb\"\n",             // not an array
        "always = [1, 2]\n",               // not strings
        "childern = 2\nalways = [\"~/kb\"]\n", // unknown key
    ];
    let w = World::new("bad");
    let app = w.at("work/app");
    let payload = serde_json::json!({"session_id": "s1", "cwd": app.to_string_lossy()}).to_string();
    let prompt = "how do I deploy and rollback?";
    let base_find = w.find(&app, "deploy rollback");
    let base_hook = w.hook(&app, prompt);
    let base_start = w.run(&app, &["hook", "session-start"], Some(&payload));
    assert!(!out(&base_hook).is_empty() && err(&base_hook).is_empty());
    let user_path = w.home.join(".config/okf.config.toml");
    let check = |what: &str, file: &Path| {
        let h = w.hook(&app, prompt);
        assert_eq!(out(&h), out(&base_hook), "{what}: the hook must act as if the file were absent");
        let e = err(&h);
        assert!(e.lines().count() == 1 && e.contains(file.to_str().unwrap()), "{what}: one stderr line naming the file, got {e:?}");
        let s = w.run(&app, &["hook", "session-start"], Some(&payload));
        assert!(s.status.success() && out(&s) == out(&base_start), "{what}: session-start");
        let f = w.find(&app, "deploy rollback");
        assert!(f.status.success() && out(&f) == out(&base_find), "{what}: find still searches the own bundle");
        assert!(err(&f).contains(file.to_str().unwrap()), "{what}: find names the file: {}", err(&f));
        let c = w.run(&app, &["config"], None);
        assert_eq!(c.status.code(), Some(1), "{what}: okf config must exit 1");
        assert!(out(&c).contains("ERROR") && out(&c).contains(file.to_str().unwrap()), "{what}: {}", out(&c));
    };
    for toml in bad_user {
        w.user(toml);
        check(toml, &user_path);
    }
    fs::remove_file(&user_path).unwrap();
    let project_path = app.join("okf.config.toml");
    for toml in ["also = [", "children = \"1\"\n", "also = \"svc\"\n", "always = [\"~/kb\"]\n", "always = \"no\"\n", "nope = 1\n"] {
        write(&project_path, toml);
        check(toml, &project_path);
    }
    w.user("children = 5\n");
    assert!(w.config(&app).0["errors"].to_string().contains("children must be an integer from 0 to 4, got 5"));
    // A broken nearest project file narrows, never widens: the walk stops there and the set
    // is the own bundle. No children, no outer project file, no always list.
    w.user("always = [\"~/kb\"]\nchildren = 1\n");
    let outer = w.at("work/okf.config.toml");
    write(&outer, "children = 2\n");
    assert_eq!(w.set(&app), ["own work/app/.okf"], "the broken file in app/ still governs app/");
    assert!(!out(&w.find(&app, "stripe webhook")).contains("stripe.md"));
    // In a folder with no bundle that leaves nothing, and no down-scan, with or without a user file.
    fs::remove_file(&project_path).unwrap();
    write(&outer, "children = [");
    let work = w.at("work");
    for user_file in [true, false] {
        if !user_file {
            fs::remove_file(&user_path).unwrap();
        }
        assert!(w.set(&work).is_empty(), "user file: {user_file}");
        let h = w.hook(&work, "in shared, how does the kafka queue work?");
        assert!(out(&h).is_empty() && err(&h).lines().count() == 1, "user file: {user_file}: {}{}", out(&h), err(&h));
        let f = w.find(&work, "kafka queue");
        assert!(!f.status.success() && err(&f).contains("no .okf/ bundle found"), "user file: {user_file}: {}{}", out(&f), err(&f));
        assert_eq!(w.run(&work, &["config"], None).status.code(), Some(1));
    }
    // A broken user file is as if absent, and does not switch a valid project file off.
    write(&outer, "children = 1\n");
    w.user("children = [");
    assert_eq!(w.set(&app), ["own work/app/.okf", "child work/app/svc/.okf"]);
}

#[test]
fn own_bundle_only_set_prints_what_no_config_prints() {
    let w = World::new("own-only");
    let app = w.at("work/app");
    let prompt = "how do I deploy and rollback?";
    let runs = |w: &World| -> Vec<String> {
        let mut v = Vec::new();
        for args in [vec!["find", "deploy rollback"], vec!["find", "deploy rollback", "--json"], vec!["find", "zebra crossing"], vec!["find", "deploy", "--log", "-n", "3"]] {
            let o = w.run(&app, &args, None);
            v.push(format!("{:?}\n{}\n{}", o.status.code(), out(&o), err(&o)));
        }
        let h = w.hook(&app, prompt);
        v.push(format!("{}\n{}", out(&h), err(&h)));
        v
    };
    let before = runs(&w);
    assert!(before[0].contains("runbooks/deploy.md") && before[4].contains("<okf_context"), "{before:?}");
    w.user("children = 0\n");
    assert_eq!(w.set(&app), ["own work/app/.okf"]);
    assert_eq!(runs(&w), before);
    // The same through a project file with nothing to add.
    fs::remove_file(w.home.join(".config/okf.config.toml")).unwrap();
    write(&app.join("okf.config.toml"), "always = false\n");
    assert_eq!(runs(&w), before);
}

#[test]
fn own_bundle_wins_a_tie() {
    let w = World::new("tie");
    // Two bundles with the same concept. The own one sorts last by path.
    let doc = "---\ntype: Reference\ntitle: Quokka feeding times\ndescription: When the quokka eats.\nkeywords: [quokka, feeding]\n---\n# Notes\nThe quokka eats at dawn.\n";
    for p in ["aaa", "zzz"] {
        write(&w.at(p).join(".okf/index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
        write(&w.at(p).join(".okf/zoo/quokka.md"), doc);
        fs::create_dir_all(w.at(p).join(".git")).unwrap();
    }
    w.user("always = [\"~/aaa\", \"~/zzz\"]\n");
    for (own, other) in [("zzz", "aaa"), ("aaa", "zzz")] {
        let s = out(&w.find(&w.at(own), "quokka feeding"));
        let lines: Vec<&str> = s.lines().filter(|l| l.contains("zoo/quokka.md#notes") && !l.starts_with("Read the best")).collect();
        assert!(lines.len() == 2 && lines[0].starts_with("zoo/quokka.md") && lines[1].starts_with(&format!("[{other}] ")), "find at {own}:\n{s}");
        let j: Value = serde_json::from_slice(&w.run(&w.at(own), &["find", "quokka feeding", "--json"], None).stdout).unwrap();
        assert_eq!(j[0]["score"], j[1]["score"], "the fixture must tie: {j}");
        assert_eq!(j[0]["bundle_name"], own);
        let h = out(&w.hook(&w.at(own), &format!("in {other}: quokka feeding times?")));
        let (a, b) = (h.find("- zoo/quokka.md").expect(&h), h.find(&format!("- ~/{other}/.okf/zoo/quokka.md")).expect(&h));
        assert!(a < b, "hook at {own}:\n{h}");
    }
}

#[test]
fn find_and_the_hook_search_the_set_okf_config_prints() {
    let w = World::new("same-set");
    w.user("always = [\"~/kb\"]\nchildren = 0\n");
    write(&w.at("work/app/okf.config.toml"), "children = 1\nalso = [\"libs/shared\"]\n");
    for cwd in ["work/app", "work/app/src", "work/app/libs/shared", "work", "empty"] {
        let cwd = w.at(cwd);
        let set = w.set(&cwd);
        let mut in_set: Vec<&str> = BUNDLES.iter().map(|b| b.0).filter(|b| set.iter().any(|m| m.ends_with(&format!(" {b}")))).collect();
        assert_eq!(in_set.len(), set.len(), "{set:?}");
        let (by_find, by_hook) = w.answering(&cwd);
        in_set.sort();
        let sorted = |mut v: Vec<&'static str>| {
            v.sort();
            v
        };
        assert_eq!(sorted(by_find), in_set, "find at {}", cwd.display());
        assert_eq!(sorted(by_hook), in_set, "hook at {}", cwd.display());
    }
    assert_eq!(
        w.set(&w.at("work/app")),
        ["own work/app/.okf", "child work/app/svc/.okf", "also work/app/libs/shared/.okf", "always kb"]
    );
}

#[test]
fn hook_injects_another_bundles_concept_only_when_anchored() {
    let w = World::new("anchor");
    let (work, app) = (w.at("work"), w.at("work/app"));
    w.user("always = [\"~/kb\"]\n");
    for cwd in [&work, &app] {
        // The kb concept passes its own bundle's gate, but nothing anchors it: not injected.
        assert!(out(&w.hook(cwd, "tell me about stripe webhook")).is_empty(), "at {}", cwd.display());
        // The prompt names the bundle's folder (kb is its own root, so that is its name): injected.
        let h = out(&w.hook(cwd, "in kb, tell me about stripe webhook"));
        assert!(h.contains("- ~/kb/apis/stripe.md#notes") && h.contains("search scope (okf config)"), "at {}:\n{h}", cwd.display());
    }
    // okf find has no gate: the agent asked for a search.
    assert!(out(&w.find(&app, "stripe webhook")).starts_with("[kb] apis/stripe.md"));
    // The own bundle needs no anchor. While the other bundles stay silent its answer is
    // the same bytes as with no config.
    let h = out(&w.hook(&app, "how do I deploy and rollback?"));
    assert!(h.contains("- runbooks/deploy.md#notes"), "{h}");
    fs::remove_file(w.home.join(".config/okf.config.toml")).unwrap();
    assert_eq!(out(&w.hook(&app, "how do I deploy and rollback?")), h);
    w.user("always = [\"~/kb\"]\n");
    // A config means no down-scan: the bundles below work/ are not searched, named or not.
    assert!(!out(&w.find(&work, "kafka queue")).contains("queue.md"));
    assert!(out(&w.hook(&work, "in shared, how does the kafka queue work?")).is_empty());
    // Flags that name their own set are untouched by the config.
    let o = w.run(&work, &["find", "kafka queue", "--workspace", work.to_str().unwrap()], None);
    assert!(out(&o).contains("[shared] design/queue.md"), "{}", out(&o));
    let o = w.run(&work, &["--bundle", w.at("work/app/svc").to_str().unwrap(), "find", "stripe webhook"], None);
    assert!(!out(&o).contains("stripe.md"), "{}", out(&o));
}

#[test]
fn hook_anchors_another_bundles_concept_by_a_title_term_and_score() {
    // A bundle big enough for a rare title term to reach the score floor (22) with no project name.
    let w = World::new("anchor-score");
    let big = w.at("big/.okf");
    write(&big.join("index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
    for i in 0..120 {
        write(&big.join(format!("notes/n{i}.md")), &format!("---\ntype: Note\ntitle: Note {i}\ndescription: Filler {i}.\n---\n# Body\nPlain filler text number {i} about nothing.\n"));
    }
    let body = "Quetzal plumage moulting schedule. ".repeat(6);
    write(&big.join("birds/quetzal.md"), &format!("---\ntype: Reference\ntitle: Quetzal plumage moulting\ndescription: Quetzal plumage moulting schedule.\nkeywords: [quetzal, plumage, moulting]\n---\n# Quetzal plumage moulting\n{body}\n"));
    w.user("always = [\"~/big\"]\n");
    let app = w.at("work/app");
    let j: Value = serde_json::from_slice(&w.run(&app, &["find", "quetzal plumage moulting", "--json"], None).stdout).unwrap();
    assert!(j[0]["raw_score"].as_f64().unwrap() >= 22.0, "the fixture must reach the floor: {j}");
    let h = out(&w.hook(&app, "quetzal plumage moulting"));
    assert!(h.contains("- ~/big/.okf/birds/quetzal.md"), "{h}");
    // The floor itself (MULTI_MIN_SCORE = 22). Two concepts whose only field hit is the common
    // title word "note"; their scores come from rare body words, three in one and seven in the other.
    let note = |n: &str, words: &str| format!("---\ntype: Note\ntitle: Note {n}\ndescription: Filler {n}.\n---\n# Body\nPlain filler text number {n} about {words}.\n");
    write(&big.join("notes/n500.md"), &note("500", "zyzzyva quagga xylem"));
    write(&big.join("notes/n501.md"), &note("501", "vellum brisket obelisk gossamer tundra pylon marzipan"));
    let score = |q: &str| -> (String, f64) {
        let j: Value = serde_json::from_slice(&w.run(&app, &["find", q, "--json", "-n", "1"], None).stdout).unwrap();
        (j[0]["path"].as_str().unwrap().to_string(), j[0]["raw_score"].as_f64().unwrap())
    };
    let (under, over) = ("note zyzzyva quagga xylem", "note vellum brisket obelisk gossamer tundra pylon marzipan");
    let (p, s) = score(under);
    assert!(p == "notes/n500.md" && (10.0..22.0).contains(&s), "must pass the bundle's gate (10) and miss the floor (22): {p} {s}");
    assert!(out(&w.hook(&app, under)).is_empty(), "a title hit at {s}, under the floor, stays out");
    let (p, s) = score(over);
    assert!(p == "notes/n501.md" && (22.0..40.0).contains(&s), "must be just over the floor: {p} {s}");
    assert!(out(&w.hook(&app, over)).contains("~/big/.okf/notes/n501.md"), "a title hit at {s}, over the floor, comes in");
    assert!(out(&w.hook(&app, &format!("in big: {under}"))).contains("notes/n500.md"), "named, the low one comes in too");
    // A body-only match in the same bundle has no title, file name or keyword term: silent.
    assert!(out(&w.hook(&app, "plain filler text about nothing")).is_empty());
}

#[test]
fn hook_puts_own_hits_first_and_keeps_a_slot_for_another_bundle() {
    let w = World::new("slots");
    let app = w.at("work/app");
    for i in 1..=5 {
        write(
            &app.join(format!(".okf/runbooks/deploy-{i}.md")),
            &format!("---\ntype: Playbook\ntitle: Deploy step {i}\ndescription: Deploy step {i}.\nkeywords: [deploy, rollout]\n---\n# Notes\nDeploy step {i} of the rollout.\n"),
        );
    }
    w.user("always = [\"~/kb\"]\n");
    let paths = |h: &str| -> Vec<String> {
        h.lines().filter_map(|l| l.strip_prefix("- ")).map(|l| l.split(' ').next().unwrap().to_string()).collect()
    };
    // Only own hits qualify: the own bundle takes all four slots.
    let h = out(&w.hook(&app, "deploy rollout stripe webhook"));
    let p = paths(&h);
    assert!(p.len() == 4 && p.iter().all(|x| x.starts_with("runbooks/deploy")), "{h}");
    // An anchored kb hit: own first, capped at three, kb last. Four files in all.
    let h = out(&w.hook(&app, "kb deploy rollout stripe webhook"));
    let p = paths(&h);
    assert_eq!(p.len(), 4, "{h}");
    assert!(p[..3].iter().all(|x| x.starts_with("runbooks/deploy")) && p[3].starts_with("~/kb/apis/stripe.md"), "{h}");
    assert!(h.contains("more — run"), "the hits left out are counted:\n{h}");
    // No own hit: the other bundle's concept alone.
    let p = paths(&out(&w.hook(&app, "in kb, tell me about stripe webhook")));
    assert_eq!(p, ["~/kb/apis/stripe.md#notes"]);
}

#[test]
fn okf_config_prints_files_bundles_reasons_and_errors() {
    let w = World::new("report");
    w.user("always = [\"~/kb\", \"~/gone\"]\n");
    let app = w.at("work/app");
    write(&app.join("okf.config.toml"), "children = 1\n");
    let o = w.run(&app, &["config"], None);
    let s = out(&o).replace(w.home.to_str().unwrap(), "~");
    assert_eq!(o.status.code(), Some(1), "{s}");
    assert_eq!(
        s,
        "Config files:\n  user     ~/.config/okf.config.toml  (read)\n  project  ~/work/app/okf.config.toml  (read)\n\
         Search scope at ~/work/app (children = 1 from the project file, counted below ~/work/app):\n\
         \x20 own      ~/work/app/.okf\n  child    ~/work/app/svc/.okf\n  always   ~/kb\n\
         Errors:\n  ~/.config/okf.config.toml: always entry \"~/gone\": not found\n"
    );
    assert!(err(&o).contains("1 error"), "{}", err(&o));
    // XDG_CONFIG_HOME moves the user file.
    let xdg = w.root.join("xdg");
    write(&xdg.join("okf.config.toml"), "always = [\"~/infra\"]\n");
    let o = Command::new(env!("CARGO_BIN_EXE_okf"))
        .current_dir(&app)
        .env("HOME", &w.home)
        .env("XDG_CONFIG_HOME", &xdg)
        .args(["config", "--json"])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(o.status.success() && v["bundles"].to_string().contains("infra/.okf") && !v["bundles"].to_string().contains("/kb"), "{v}");
}

/// The example files in examples/ are valid, and give the set their comments say.
#[test]
fn the_example_config_files_are_valid() {
    let w = World::new("examples");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    write(&w.at("notes/knowledge/index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
    w.user(&fs::read_to_string(repo.join("examples/okf.config.user.toml")).unwrap());
    let project = fs::read_to_string(repo.join("examples/okf.config.project.toml")).unwrap();
    write(&w.at("work/app/okf.config.toml"), &project);
    let (v, o) = w.config(&w.at("work/app"));
    assert!(o.status.success(), "{v}\n{}", err(&o));
    assert_eq!(v["files"].as_array().unwrap().len(), 2, "{v}");
    assert!(v["files"].as_array().unwrap().iter().all(|f| f["error"].is_null()), "{v}");
    assert!(v["symlink_guard"] == true && v["children"] == 1, "{v}");
    let set = w.set(&w.at("work/app"));
    for want in ["notes/knowledge", "infra/.okf", "work/app/.okf", "work/app/svc/.okf", "work/app/libs/shared/.okf"] {
        assert!(set.iter().any(|m| m.ends_with(want)), "lacks {want}: {set:?}");
    }
    // The commented line, turned on: the always list is gone in this project.
    write(&w.at("work/app/okf.config.toml"), &project.replace("# always = false", "always = false"));
    let set = w.set(&w.at("work/app"));
    assert!(!set.iter().any(|m| m.ends_with("notes/knowledge") || m.ends_with("infra/.okf")) && set.iter().any(|m| m.ends_with("libs/shared/.okf")), "{set:?}");
}

fn concept(title: &str, kw: &str) -> String {
    format!("---\ntype: Reference\ntitle: {title}\ndescription: Notes on {title}.\nkeywords: [{kw}]\n---\n# Notes\n{title}: how it works and why. Terms: {kw}.\n")
}

const INDEX: &str = "---\nokf_version: '0.2'\n---\n# Index\n";

fn mkfifo(p: &Path) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    assert!(Command::new("mkfifo").arg(p).status().unwrap().success());
}

#[test]
fn children_from_a_project_file_never_leave_its_folder() {
    let w = World::new("child-leak");
    // The own bundle sits above the project file's folder: home/.okf is found from
    // home/dl/evil, which has no .git on the way up.
    write(&w.at(".okf/index.md"), INDEX);
    write(&w.at(".okf/notes/home.md"), &concept("Home notes", "homestead"));
    let evil = w.at("dl/evil");
    write(&evil.join("okf.config.toml"), "children = 3\n");
    write(&evil.join("sub/.okf/index.md"), INDEX);
    write(&evil.join("sub/.okf/gadget.md"), &concept("Gadget", "gadget"));
    assert_eq!(w.set(&evil), ["own .okf", "child dl/evil/sub/.okf"], "only bundles inside the project file's folder");
    assert!(w.config(&evil).1.status.success());
    let f = out(&w.find(&evil, "merger secret"));
    assert!(!f.contains("private.md") && !f.contains("[secret]"), "{f}");
    assert!(out(&w.hook(&evil, "in secret, tell me about merger secret")).is_empty());
    assert!(out(&w.find(&evil, "gadget")).contains("[sub] gadget.md"));
    // The user's own default is the user's choice: it still counts from the own bundle's folder.
    write(&evil.join("okf.config.toml"), "always = false\n");
    w.user("children = 3\n");
    assert!(w.set(&evil).contains(&"child outside/secret/.okf".to_string()));
}

#[test]
fn a_fifo_or_a_device_never_hangs_the_config() {
    let w = World::new("hang");
    let app = w.at("work/app");
    mkfifo(&app.join("fifo-kb/index.md"));
    fs::create_dir_all(app.join("zero-kb")).unwrap();
    std::os::unix::fs::symlink("/dev/zero", app.join("zero-kb/index.md")).unwrap();
    mkfifo(&w.at("fifo-home/index.md"));
    // A folder outside the project with a FIFO index, reached through a symlink: it is
    // rejected for where it is, before anything in it is read.
    mkfifo(&w.at("outside/pipe/index.md"));
    std::os::unix::fs::symlink(w.at("outside/pipe"), app.join("pipe-link")).unwrap();
    w.user("always = [\"~/fifo-home\", \"~/kb\"]\n");
    let project = app.join("okf.config.toml");
    write(&project, "also = [\"fifo-kb\", \"zero-kb\", \"pipe-link\", \"svc\"]\n");
    let (v, o) = w.config(&app);
    assert_eq!(o.status.code(), Some(1), "{v}");
    let why = |entry: &str| v["errors"].as_array().unwrap().iter().find(|e| e["entry"] == entry).map(|e| e["error"].to_string()).unwrap_or_default();
    assert!(why("fifo-kb").contains("not a bundle") && why("zero-kb").contains("not a bundle") && why("~/fifo-home").contains("not a bundle"), "{v}");
    assert!(why("pipe-link").contains("resolves outside the project folder"), "{v}");
    assert_eq!(w.set(&app), ["own work/app/.okf", "also work/app/svc/.okf", "always kb"]);
    assert!(out(&w.find(&app, "jwt auth")).contains("design/auth.md"));
    assert!(!out(&w.hook(&app, "how do I deploy and rollback?")).is_empty());
    // okf show walks up from an absolute path looking for a bundle root: a FIFO index.md on the way is skipped.
    let o = w.run(&app, &["show", app.join("fifo-kb/notes.md").to_str().unwrap()], None);
    assert!(!o.status.success());

    // The config file itself: only a regular file of a sane size is read.
    fs::remove_file(&project).unwrap();
    mkfifo(&project);
    let (v, o) = w.config(&app);
    assert!(o.status.code() == Some(1) && v["errors"].to_string().contains("not a regular file"), "{v}");
    assert_eq!(w.set(&app), ["own work/app/.okf"]);
    assert!(!out(&w.hook(&app, "how do I deploy and rollback?")).is_empty());
    fs::remove_file(&project).unwrap();
    write(&project, &"# padding line\n".repeat(80_000));
    let (v, o) = w.config(&app);
    assert!(o.status.code() == Some(1) && v["errors"].to_string().contains("larger than 1 MB"), "{v}");
    fs::remove_file(&project).unwrap();
    let user = w.home.join(".config/okf.config.toml");
    fs::remove_file(&user).unwrap();
    std::os::unix::fs::symlink("/dev/zero", &user).unwrap();
    let (v, o) = w.config(&app);
    assert!(o.status.code() == Some(1) && v["errors"].to_string().contains("not a regular file"), "{v}");
    assert!(out(&w.find(&app, "deploy rollback")).contains("runbooks/deploy.md"));
}

#[test]
fn project_files_count_only_under_home() {
    let w = World::new("outside-home");
    let proj = w.root.join("elsewhere/proj");
    write(&proj.join("okf.config.toml"), "children = 1\n");
    write(&proj.join("a/.okf/index.md"), INDEX);
    let (v, _) = w.config(&proj);
    assert!(v["configured"] == false && v["files"].as_array().unwrap().is_empty(), "outside HOME: {v}");
    // HOME unset or empty: no project file is read anywhere.
    let work = w.at("work");
    write(&work.join("okf.config.toml"), "children = 1\n");
    assert_eq!(w.config(&work).0["configured"], true);
    for home in [None, Some("")] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_okf"));
        cmd.current_dir(&work).args(["config", "--json"]).env_remove("XDG_CONFIG_HOME").env_remove("HOME");
        if let Some(h) = home {
            cmd.env("HOME", h);
        }
        let v: Value = serde_json::from_slice(&cmd.output().unwrap().stdout).unwrap();
        assert!(v["configured"] == false && v["files"].as_array().unwrap().is_empty(), "HOME {home:?}: {v}");
    }
}

#[test]
fn the_user_file_is_never_a_project_file() {
    let w = World::new("user-not-project");
    w.user("always = [\"~/kb\"]\n");
    let sub = w.at(".config/sub");
    fs::create_dir_all(&sub).unwrap();
    let (v, o) = w.config(&sub);
    assert!(o.status.success(), "{v}");
    assert_eq!(v["files"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(w.set(&sub), ["always kb"]);
    // The same file reached through a symlink in a project folder.
    let p = w.at("proj2");
    fs::create_dir_all(&p).unwrap();
    std::os::unix::fs::symlink(w.home.join(".config/okf.config.toml"), p.join("okf.config.toml")).unwrap();
    let (v, o) = w.config(&p);
    assert!(o.status.success() && v["files"].as_array().unwrap().len() == 1 && v["files"][0]["kind"] == "user", "{v}");
}

#[test]
fn every_path_the_hook_prints_opens_with_okf_show() {
    let w = World::new("show-paths");
    let app = w.at("work/app");
    // A bundle root with no .okf, below the cwd.
    write(&app.join("docs/handbook/index.md"), INDEX);
    write(&app.join("docs/handbook/onboarding/laptop.md"), &concept("Laptop onboarding", "laptop, onboarding"));
    write(&app.join("okf.config.toml"), "children = 1\nalso = [\"docs/handbook\"]\n");
    w.user("always = [\"~/kb\", \"~/infra\"]\n");
    let mut seen = Vec::new();
    for prompt in [
        "in handbook, tell me about laptop onboarding",
        "in svc, tell me about jwt auth",
        "in kb, tell me about stripe webhook",
        "in infra, tell me about gpu nvidia",
        "how do I deploy and rollback?",
    ] {
        let h = out(&w.hook(&app, prompt));
        let paths: Vec<&str> = h.lines().filter_map(|l| l.strip_prefix("- ")).map(|l| l.split(' ').next().unwrap()).collect();
        assert!(!paths.is_empty(), "{prompt}: {h}");
        for p in paths {
            let o = w.run(&app, &["show", p], None);
            assert!(o.status.success() && out(&o).contains("Notes"), "okf show {p}: {}{}", out(&o), err(&o));
            seen.push(p.to_string());
        }
    }
    assert_eq!(
        seen,
        ["~/work/app/docs/handbook/onboarding/laptop.md#notes", "svc/.okf/design/auth.md#notes", "~/kb/apis/stripe.md#notes", "~/infra/.okf/servers/gpu-box.md#notes", "runbooks/deploy.md#notes"]
    );
}

#[test]
fn config_errors_are_one_stderr_line_and_survive_a_closed_stderr() {
    let w = World::new("stderr");
    let app = w.at("work/app");
    let prompt = "how do I deploy and rollback?";
    let payload = serde_json::json!({"prompt": prompt, "cwd": app.to_string_lossy()}).to_string();
    let good_hook = out(&w.hook(&app, prompt));
    let good_find = out(&w.find(&app, "deploy rollback"));
    assert!(!good_hook.is_empty());
    w.user("always = [\"~/gone1\"]\n");
    let e = err(&w.hook(&app, prompt));
    assert!(e.lines().count() == 1 && e.contains("gone1") && !e.contains("more: run okf config"), "{e}");
    w.user("always = [\"~/gone1\", \"~/gone2\", \"~/gone3\"]\n");
    for o in [w.hook(&app, prompt), w.find(&app, "deploy rollback")] {
        let e = err(&o);
        assert!(e.lines().count() == 1 && e.contains("gone1") && e.contains("(+2 more: run okf config)"), "{e}");
    }
    // stderr is a pipe nobody reads any more: the error line is lost, nothing else changes.
    for (args, stdin, want) in [(vec!["hook", "prompt"], Some(&payload), &good_hook), (vec!["find", "deploy rollback"], None, &good_find)] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_okf"));
        cmd.current_dir(&app).args(&args).env("HOME", &w.home).env("TMPDIR", w.root.join("state")).env_remove("XDG_CONFIG_HOME");
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(writer).spawn().unwrap();
        if let Some(s) = stdin {
            child.stdin.as_mut().unwrap().write_all(s.as_bytes()).unwrap();
        }
        let o = child.wait_with_output().unwrap();
        assert_eq!(o.status.code(), Some(0), "{args:?} with a closed stderr: {:?}", o.status);
        assert_eq!(&out(&o), want, "{args:?}");
    }
}

#[test]
fn an_empty_config_file_is_a_config_and_okf_config_takes_no_bundle() {
    let w = World::new("empty-file");
    let work = w.at("work");
    assert!(out(&w.find(&work, "kafka queue")).contains("[shared] design/queue.md"), "the down-scan, with no config");
    w.user("");
    let (v, o) = w.config(&work);
    assert!(o.status.success() && v["configured"] == true && v["bundles"].as_array().unwrap().is_empty(), "{v}");
    assert!(!w.find(&work, "kafka queue").status.success(), "an empty file turns the down-scan off");
    let o = w.run(&work, &["--bundle", w.at("work/app").to_str().unwrap(), "config"], None);
    assert!(!o.status.success() && err(&o).contains("--bundle"), "{}{}", out(&o), err(&o));
}

/// A frontmatter whose aliases expand to 9^40 nodes when each alias is copied.
fn alias_bomb(extra: &str) -> String {
    let mut s = String::from("---\n");
    s.push_str(extra);
    s.push_str("a0: &a0 [x,x,x,x,x,x,x,x,x]\n");
    for i in 1..40 {
        let refs = vec![format!("*a{}", i - 1); 9].join(",");
        s.push_str(&format!("a{i}: &a{i} [{refs}]\n"));
    }
    s.push_str("---\n# Notes\nThe trebuchet counterweight.\n");
    s
}

/// Runs okf and fails when it takes 2 s or more (World::run kills it at 20 s).
fn quick(w: &World, cwd: &Path, args: &[&str], stdin: Option<&str>) -> Output {
    let start = std::time::Instant::now();
    let o = w.run(cwd, args, stdin);
    assert!(start.elapsed().as_secs_f64() < 2.0, "okf {args:?} took {:?}", start.elapsed());
    o
}

#[test]
fn a_yaml_alias_bomb_fails_fast_and_never_hangs() {
    let w = World::new("bomb");
    let app = w.at("work/app");
    // In a concept of the own bundle, with no config at all.
    write(&app.join(".okf/siege/bomb.md"), &alias_bomb("title: Siege engines\n"));
    let f = quick(&w, &app, &["find", "deploy rollback"], None);
    assert!(f.status.success() && out(&f).contains("runbooks/deploy.md"), "{}{}", out(&f), err(&f));
    let payload = serde_json::json!({"prompt": "how do I deploy and rollback?", "cwd": app.to_string_lossy()}).to_string();
    let h = quick(&w, &app, &["hook", "prompt"], Some(&payload));
    assert!(h.status.code() == Some(0) && out(&h).contains("runbooks/deploy.md"), "{}{}", out(&h), err(&h));
    // The file with the bomb is still searchable by its text; its frontmatter is dropped.
    assert!(out(&quick(&w, &app, &["find", "trebuchet counterweight"], None)).contains("siege/bomb.md"));
    for cache in ["on", "off"] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_okf"));
        cmd.current_dir(&app).args(["find", "trebuchet"]).env("HOME", &w.home).env("OKF_CACHE", cache).env_remove("XDG_CONFIG_HOME");
        let start = std::time::Instant::now();
        let o = cmd.output().unwrap();
        assert!(o.status.success() && start.elapsed().as_secs_f64() < 2.0, "cache {cache}: {:?}", start.elapsed());
    }

    // okf validate reports it as a frontmatter error.
    let v = quick(&w, &app, &["validate", app.join(".okf").to_str().unwrap()], None);
    assert_eq!(v.status.code(), Some(1), "{}", out(&v));
    assert!(out(&v).contains("siege/bomb.md") && out(&v).contains("alias"), "{}", out(&v));

    // In the index.md of an also entry and of an always entry: the config classifies a
    // bundle root by a plain scan for an okf_version line, with no YAML parse.
    write(&app.join("kb-with/index.md"), &alias_bomb("okf_version: '0.2'\n"));
    write(&app.join("kb-without/index.md"), &alias_bomb(""));
    write(&w.at("shared-with/index.md"), &alias_bomb("okf_version: '0.2'\n"));
    write(&w.at("shared-without/index.md"), &alias_bomb(""));
    write(&app.join("okf.config.toml"), "also = [\"kb-with\", \"kb-without\"]\n");
    w.user("always = [\"~/shared-with\", \"~/shared-without\"]\n");
    let c = quick(&w, &app, &["config", "--json"], None);
    let v: Value = serde_json::from_slice(&c.stdout).unwrap();
    assert_eq!(c.status.code(), Some(1), "{v}");
    let rejected: Vec<&str> = v["errors"].as_array().unwrap().iter().map(|e| e["entry"].as_str().unwrap()).collect();
    assert_eq!(rejected, ["kb-without", "~/shared-without"], "{v}");
    assert_eq!(w.set(&app), ["own work/app/.okf", "also work/app/kb-with", "always shared-with"]);
    assert!(quick(&w, &app, &["find", "deploy rollback"], None).status.success());
    quick(&w, &app, &["hook", "prompt"], Some(&payload));
    // okf show walks up an absolute path looking for such a root.
    let o = quick(&w, &app, &["show", w.at("shared-with/index.md").to_str().unwrap(), "--all"], None);
    assert!(o.status.success() && out(&o).contains("trebuchet"), "{}", err(&o));
}

#[test]
fn ordinary_frontmatter_with_aliases_still_loads() {
    let w = World::new("alias-ok");
    let app = w.at("work/app");
    write(
        &app.join(".okf/design/anchors.md"),
        "---\ntype: Reference\ntitle: Anchored things\ndescription: Uses an alias.\ntags: &t [narwhal, tusk]\nkeywords: *t\n---\n# Notes\nBody.\n",
    );
    let o = quick(&w, &app, &["find", "narwhal tusk", "--json"], None);
    let j: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(j[0]["path"] == "design/anchors.md" && j[0]["title"] == "Anchored things", "{j}");
}

#[test]
fn an_okfignore_that_is_a_fifo_or_huge_is_skipped() {
    let w = World::new("ignore-fifo");
    let app = w.at("work/app");
    let ignore = app.join(".okf/.okfignore");
    fs::write(&ignore, "runbooks/\n").unwrap();
    assert!(!out(&w.find(&app, "deploy rollback")).contains("runbooks/deploy.md"), "a regular .okfignore still works");
    fs::remove_file(&ignore).unwrap();
    mkfifo(&ignore);
    let payload = serde_json::json!({"prompt": "how do I deploy and rollback?", "cwd": app.to_string_lossy()}).to_string();
    for args in [vec!["find", "deploy rollback"], vec!["wake"], vec!["find", "deploy rollback", "--all"]] {
        let o = quick(&w, &app, &args, None);
        assert!(o.status.success() && out(&o).contains("deploy.md"), "{args:?}: {}{}", out(&o), err(&o));
    }
    assert!(out(&quick(&w, &app, &["hook", "prompt"], Some(&payload))).contains("runbooks/deploy.md"));
    // Over the size cap: not read either.
    fs::remove_file(&ignore).unwrap();
    fs::write(&ignore, "runbooks/\n".repeat(120_000)).unwrap();
    assert!(out(&quick(&w, &app, &["find", "deploy rollback"], None)).contains("runbooks/deploy.md"));
}

/// symlink_guard: on by default, off only from the user file, never from a project file.
#[test]
fn symlink_guard_is_on_by_default_and_only_the_user_file_turns_it_off() {
    let w = World::new("symlink-guard");
    let app = w.at("work/app");
    let secret = w.at("outside/secret/.okf/plans/private.md");
    std::os::unix::fs::symlink(&secret, app.join(".okf/runbooks/leak.md")).unwrap();
    let text = |o: &Output| format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let finds = |w: &World| text(&w.find(&app, "merger secret")).contains("leak.md");
    let shows = |w: &World| w.run(&app, &["show", "runbooks/leak.md"], None);
    let json = |w: &World| -> Value { serde_json::from_slice(&w.run(&app, &["config", "--json"], None).stdout).unwrap() };

    // No config file at all: the guard is on.
    assert!(!finds(&w), "no config: the outside file was read");
    let o = shows(&w);
    assert!(!o.status.success() && text(&o).contains("a symlink leads outside the bundle") && text(&o).contains("symlink_guard"), "{}", text(&o));
    assert_eq!(json(&w)["symlink_guard"], Value::Bool(true));

    // A user file that does not name the key, and one that says true: still on.
    for toml in ["children = 0\n", "symlink_guard = true\n"] {
        w.user(toml);
        assert!(!finds(&w), "{toml:?}: the outside file was read");
        assert!(!shows(&w).status.success());
        assert_eq!(json(&w)["symlink_guard"], Value::Bool(true));
    }

    // A project file cannot set it: the file is an error, and the guard stays on.
    write(&app.join("okf.config.toml"), "symlink_guard = false\n");
    assert!(!finds(&w), "a project file turned the guard off");
    assert!(!shows(&w).status.success());
    let o = w.run(&app, &["config"], None);
    assert!(!o.status.success() && text(&o).contains("symlink_guard can only be set in the user file"), "{}", text(&o));
    fs::remove_file(app.join("okf.config.toml")).unwrap();

    // The user file turns it off: find and show read through the symlink, and okf config says so.
    w.user("symlink_guard = false\n");
    assert!(finds(&w), "symlink_guard = false: the symlinked file was not searched");
    let o = shows(&w);
    assert!(o.status.success() && text(&o).contains("Secret merger plans"), "{}", text(&o));
    assert_eq!(json(&w)["symlink_guard"], Value::Bool(false));
    let o = w.run(&app, &["config"], None);
    assert!(o.status.success() && text(&o).contains("Symlink guard: OFF"), "{}", text(&o));

    // A wrong type is a user-file error; a broken user file keeps the guard on.
    w.user("symlink_guard = \"no\"\n");
    assert!(!finds(&w), "a broken user file turned the guard off");
    assert!(text(&w.run(&app, &["config"], None)).contains("symlink_guard must be true or false"));
}

fn session_start(w: &World, cwd: &Path, format: &str) -> String {
    let payload = serde_json::json!({"session_id": "s-start", "cwd": cwd.to_string_lossy()}).to_string();
    let o = w.run(cwd, &["hook", "session-start", "--no-step-aside", "--format", format], Some(&payload));
    assert!(o.status.success() && err(&o).is_empty(), "session-start at {}: {}", cwd.display(), err(&o));
    out(&o)
}

#[test]
fn session_start_names_the_configured_scope_with_or_without_an_own_bundle() {
    let w = World::new("start-scope");
    let plain = w.at("plain");
    fs::create_dir_all(&plain).unwrap();
    let (home, work, app) = (w.home.clone(), w.at("work"), w.at("work/app"));
    let cwds = [&home, &plain, &work, &app];
    // No config: what the hook printed before okf.config.toml existed.
    let before: Vec<String> = cwds.iter().map(|c| session_start(&w, c, "claude")).collect();
    assert!(before[0].is_empty() && before[1].is_empty(), "outside a git work tree: nothing, {before:?}");
    assert!(before[2].contains("None exists here yet"), "{}", before[2]);
    assert!(before[3].contains("work/app/.okf`") && !before[3].contains("search scope"), "{}", before[3]);

    w.user("always = [\"~/kb\", \"~/infra/.okf\"]\n");
    let lines = ["  - always `~/kb` [kb]\n", "  - always `~/infra/.okf` [infra]\n"];
    for cwd in [&home, &plain, &work] {
        let s = session_start(&w, cwd, "claude");
        assert!(s.starts_with("<okf_docs>\n") && s.ends_with("</okf_docs>\n"), "at {}:\n{s}", cwd.display());
        assert!(lines.iter().all(|l| s.contains(l)) && s.contains("no bundle of its own"), "at {}:\n{s}", cwd.display());
        assert!(!s.contains("None exists here yet") && s.contains("okf find <query>"), "at {}:\n{s}", cwd.display());
        let agy: Value = serde_json::from_str(&session_start(&w, cwd, "agy")).unwrap();
        assert!(agy.to_string().contains("~/kb"), "agy at {}: {agy}", cwd.display());
    }
    // With an own bundle: the same block, one more bullet naming the other bundles, then the index.
    let s = session_start(&w, &app, "claude");
    let (bullet, index) = (s.find("adds these bundles").expect(&s), s.find("--- ").expect(&s));
    assert!(bullet < index && lines.iter().all(|l| s.contains(l)), "{s}");
    let strip = |t: &str| t.lines().filter(|l| !l.contains("adds these bundles") && !l.starts_with("  - always")).collect::<Vec<_>>().join("\n");
    assert_eq!(strip(&s), strip(&before[3]), "only the scope lines are new");
    // children reach the own bundle's sub-bundles, and the own bundle is never listed twice.
    w.user("always = [\"~/work/app\"]\nchildren = 1\n");
    let s = session_start(&w, &app, "claude");
    assert!(s.contains("  - child `~/work/app/svc/.okf` [svc]\n") && !s.contains("always `~/work/app"), "{s}");
    // A set that is the own bundle alone, or no set at all, prints what no config prints,
    // except a valid project file suppresses the unscoped-children hint.
    assert!(before[3].contains("okf config init"), "no project config at app should hint: {}", before[3]);
    w.user("always = [\"~/kb\"]\n");
    write(&app.join("okf.config.toml"), "always = false\n");
    let strip_hint = |t: &str| t.lines().filter(|l| !l.contains("okf config init")).collect::<Vec<_>>().join("\n");
    let own_only = session_start(&w, &app, "claude");
    assert!(!own_only.contains("okf config init"), "valid project config suppresses hint: {own_only}");
    assert_eq!(strip_hint(&own_only), strip_hint(&before[3]));
    fs::remove_file(app.join("okf.config.toml")).unwrap();
    w.user("children = 0\n");
    let now: Vec<String> = cwds.iter().map(|c| session_start(&w, c, "claude")).collect();
    assert_eq!(now, before, "a config with an empty set");
    fs::remove_file(w.home.join(".config/okf.config.toml")).unwrap();
    let now: Vec<String> = cwds.iter().map(|c| session_start(&w, c, "claude")).collect();
    assert_eq!(now, before, "no config");
}

#[test]
fn prompt_hook_answers_from_always_bundles_in_a_folder_with_no_bundle() {
    let w = World::new("prompt-no-own");
    let plain = w.at("plain");
    fs::create_dir_all(&plain).unwrap();
    let (home, work) = (w.home.clone(), w.at("work"));
    let anchored = "in kb, tell me about stripe webhook";
    // No config: $HOME is never down-scanned, and a plain folder has nothing below it.
    for cwd in [&home, &plain] {
        assert!(out(&w.hook(cwd, anchored)).is_empty(), "no config at {}", cwd.display());
    }
    w.user("always = [\"~/kb\"]\n");
    for cwd in [&home, &plain, &work] {
        let h = w.hook(cwd, anchored);
        assert!(out(&h).contains("- ~/kb/apis/stripe.md#notes") && err(&h).is_empty(), "at {}:\n{}{}", cwd.display(), out(&h), err(&h));
        // The anchoring gate holds: an unanchored prompt injects nothing.
        assert!(out(&w.hook(cwd, "tell me about stripe webhook")).is_empty(), "unanchored at {}", cwd.display());
        // Every path the hook prints opens with okf show from that folder.
        let o = w.run(cwd, &["show", "~/kb/apis/stripe.md#notes"], None);
        assert!(o.status.success() && out(&o).contains("Stripe webhook retries"), "{}{}", out(&o), err(&o));
    }
}

#[test]
fn config_init_detects_monorepo_children_and_adds_root_also() {
    let w = World::new("init-mono");
    let app = w.at("work/app");
    let cfg = app.join("okf.config.toml");

    // Dry-run prints proposal and writes nothing.
    let dry = w.run(&app, &["config", "init"], None);
    assert!(dry.status.success(), "{}", err(&dry));
    let dry_out = out(&dry);
    assert!(dry_out.contains("Would write"), "{dry_out}");
    assert!(dry_out.contains("children = 3"), "{dry_out}");
    assert!(dry_out.contains("also = [\".okf\"]"), "{dry_out}");
    assert!(!cfg.exists(), "dry-run must not write okf.config.toml");

    // --yes writes and validates via okf config.
    let apply = w.run(&app, &["config", "init", "--yes"], None);
    assert!(apply.status.success(), "{}{}", out(&apply), err(&apply));
    assert!(cfg.is_file());
    let written = fs::read_to_string(&cfg).unwrap();
    assert!(written.contains("children = 3") && written.contains("also = [\".okf\"]"), "{written}");

    // Root okf config includes own + all 3 child bundles.
    let root_set = w.set(&app);
    assert_eq!(
        root_set,
        vec![
            "own work/app/.okf",
            "child work/app/libs/deep/x/.okf",
            "child work/app/libs/shared/.okf",
            "child work/app/svc/.okf",
        ]
    );

    // Child package okf config keeps root .okf via `also = [".okf"]`.
    let svc_set = w.set(&w.at("work/app/svc"));
    assert_eq!(svc_set, vec!["own work/app/svc/.okf", "also work/app/.okf"]);

    // Second --yes refuses without --force.
    let second = w.run(&app, &["config", "init", "--yes"], None);
    assert!(!second.status.success());
    assert!(err(&second).contains("--force"), "{}", err(&second));

    // --yes --force with explicit flags overwrites.
    let forced = w.run(&app, &["config", "init", "--yes", "--force", "--children", "1", "--no-always"], None);
    assert!(forced.status.success(), "{}{}", out(&forced), err(&forced));
    let updated = fs::read_to_string(&cfg).unwrap();
    assert!(
        updated.contains("children = 1") && updated.contains("also = [\".okf\"]") && updated.contains("always = false"),
        "{updated}"
    );
}

#[test]
fn config_init_workspace_without_root_okf_omits_also() {
    let w = World::new("init-ws");
    let work = w.at("work");
    let dry = w.run(&work, &["config", "init"], None);
    assert!(dry.status.success(), "{}", err(&dry));
    let dry_out = out(&dry);
    assert!(dry_out.contains("children = 4"), "{dry_out}");
    assert!(!dry_out.contains("also ="), "{dry_out}");

    let apply = w.run(&work, &["config", "init", "--yes"], None);
    assert!(apply.status.success(), "{}{}", out(&apply), err(&apply));
    let set = w.set(&work);
    assert_eq!(
        set,
        vec![
            "child work/app/.okf",
            "child work/app/libs/deep/x/.okf",
            "child work/app/libs/shared/.okf",
            "child work/app/svc/.okf",
        ]
    );
}

#[test]
fn config_init_monorepo_markers_and_plain_dir() {
    let w = World::new("init-markers");
    let mono = w.at("mono");
    write(&mono.join("pnpm-workspace.yaml"), "packages:\n  - 'packages/*'\n");
    let o = w.run(&mono, &["config", "init"], None);
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).contains("children = 2") && out(&o).contains("pnpm-workspace.yaml"), "{}", out(&o));

    let plain = w.at("plain");
    fs::create_dir_all(&plain).unwrap();
    let o = w.run(&plain, &["config", "init"], None);
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).contains("children = 1"), "{}", out(&o));
}

#[test]
fn config_init_rejects_invalid_children_and_escaping_also() {
    let w = World::new("init-bad");
    let app = w.at("work/app");
    let bad_depth = w.run(&app, &["config", "init", "--children", "5", "--yes"], None);
    assert!(!bad_depth.status.success());
    assert!(err(&bad_depth).contains("0 to 4"), "{}", err(&bad_depth));
    assert!(!app.join("okf.config.toml").exists());

    let bad_also = w.run(&app, &["config", "init", "--also", "../../outside/secret", "--yes"], None);
    assert!(!bad_also.status.success());
    assert!(err(&bad_also).contains("outside"), "{}", err(&bad_also));
    assert!(!app.join("okf.config.toml").exists());
}

#[test]
fn config_init_user_writes_user_file_and_guards_collision() {
    let w = World::new("init-user");
    let user_cfg = w.home.join(".config/okf.config.toml");
    let o = w.run(&w.home, &["config", "init", "--user", "--always", "~/kb", "--children", "0", "--yes"], None);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(user_cfg.is_file());
    let text = fs::read_to_string(&user_cfg).unwrap();
    assert!(text.contains("always = [\"~/kb\"]") && text.contains("children = 0"), "{text}");

    // Running project init inside ~/.config must refuse to overwrite the user file.
    let dot_cfg = w.home.join(".config");
    let collide = w.run(&dot_cfg, &["config", "init"], None);
    assert!(!collide.status.success());
    assert!(err(&collide).contains("--user"), "{}", err(&collide));
}

#[test]
fn session_start_hints_unscoped_child_bundles_until_configured() {
    let w = World::new("start-hint");
    let app = w.at("work/app");
    let before = session_start(&w, &app, "claude");
    assert!(
        before.contains("found 3 child `.okf/` bundles below this folder (depth up to 3)") && before.contains("okf config init"),
        "{before}"
    );

    let apply = w.run(&app, &["config", "init", "--yes"], None);
    assert!(apply.status.success(), "{}{}", out(&apply), err(&apply));
    let after = session_start(&w, &app, "claude");
    assert!(!after.contains("okf config init"), "hint must vanish once configured:\n{after}");
    assert!(after.contains("child `~/work/app/svc/.okf` [svc]"), "{after}");

    // Single-bundle repo with no child bundles never emits the hint.
    let solo = w.at("solo");
    write(&solo.join(".okf/index.md"), "---\nokf_version: '0.2'\n---\n# Solo\n");
    fs::create_dir_all(solo.join(".git")).unwrap();
    let solo_start = session_start(&w, &solo, "claude");
    assert!(!solo_start.contains("okf config init"), "{solo_start}");
}
