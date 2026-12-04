use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_okf")
}

fn tempdir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("okf-r3-test-{}-{n}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn write(p: &Path, body: &str) {
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, body).unwrap();
}

fn run_okf(cwd: &Path, args: &[&str], envs: &[(&str, &str)], stdin_data: Option<&str>) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.current_dir(cwd).args(args);
    cmd.env_remove("OKF_NO_PROMPT_HOOK").env_remove("OKF_PROMPT_HOOK");
    // The developer's own ~/.config/okf.config.toml must not change what these tests search.
    cmd.env("XDG_CONFIG_HOME", "/nonexistent-okf-test-config");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    if let Some(data) = stdin_data {
        child.stdin.as_mut().unwrap().write_all(data.as_bytes()).unwrap();
    }
    child.wait_with_output().unwrap()
}

fn git_init_commit(repo: &Path) {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    };
    run(&["init", "-q"]);
    run(&["add", "-A"]);
    run(&["commit", "-qm", "init"]);
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn touch_epoch(path: &Path, secs: u64) {
    // Use `touch -d` or python3 os.utime for portable exact mtime setting.
    let status = Command::new("python3")
        .args(["-c", "import os, sys; t=int(sys.argv[2]); os.utime(sys.argv[1], (t, t))"])
        .arg(path)
        .arg(secs.to_string())
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn a1_session_baseline_filters_preexisting_dirty_files() {
    let dir = tempdir("a1-baseline");
    let state = dir.join("state");
    fs::create_dir_all(&state).unwrap();
    let repo = dir.join("repo");
    write(&repo.join(".okf/index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
    write(&repo.join("src/a.rs"), "fn a() {}\n");
    write(&repo.join("src/b.rs"), "fn b() {}\n");
    git_init_commit(&repo);

    // Pre-existing dirty file before session starts.
    write(&repo.join("src/a.rs"), "fn a() { 1 }\n");
    let now = now_secs();
    touch_epoch(&repo.join("src/a.rs"), now - 10);

    let ss_in = serde_json::json!({
        "session_id": "sess-a1",
        "cwd": repo.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "session-start"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&ss_in),
    );
    assert!(out.status.success());
    let ss_out = String::from_utf8_lossy(&out.stdout);
    // C(2): session-start steers to okf find / okf show.
    assert!(ss_out.contains("okf find"), "expected okf find steering, got:\n{ss_out}");
    assert!(ss_out.contains("okf show"), "expected okf show steering, got:\n{ss_out}");

    // Stop now: pre-existing dirty src/a.rs must NOT trigger a block!
    let stop_in = serde_json::json!({
        "session_id": "sess-a1",
        "cwd": repo.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "stop"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&stop_in),
    );
    assert!(out.status.success());
    assert!(
        out.stdout.is_empty(),
        "pre-existing dirty file should not block, got: {}",
        String::from_utf8_lossy(&out.stdout)
    );

    // Now edit src/b.rs after session start -> MUST block!
    write(&repo.join("src/b.rs"), "fn b() { 2 }\n");
    touch_epoch(&repo.join("src/b.rs"), now + 5);
    let out = run_okf(
        &repo,
        &["hook", "stop"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&stop_in),
    );
    assert!(out.status.success());
    let body = String::from_utf8_lossy(&out.stdout);
    assert!(body.contains("\"block\""), "expected block, got: {body}");
    assert!(body.contains("src/b.rs"), "expected src/b.rs in block, got: {body}");
    assert!(!body.contains("src/a.rs"), "pre-existing src/a.rs must not appear: {body}");
    assert!(body.contains("okf log --none"), "expected okf log --none way out: {body}");
    assert!(body.contains("okf log add"), "expected okf log add way out: {body}");
}

#[test]
fn a2_upkeep_config_and_default_ignores() {
    let dir = tempdir("a2-upkeep");
    let state = dir.join("state");
    fs::create_dir_all(&state).unwrap();
    let repo = dir.join("repo");
    write(
        &repo.join(".okf/index.md"),
        "---\nokf_version: '0.2'\nupkeep:\n  enforced: true\n  ignore:\n    - \"assets/**\"\n    - \"*.gen.rs\"\n---\n# Index\n",
    );
    write(&repo.join("src/main.rs"), "fn main() {}\n");
    git_init_commit(&repo);

    // Only default-ignored and custom-ignored files change.
    write(&repo.join("fonts/inter.woff2"), "font");
    write(&repo.join("app.log"), "log");
    write(&repo.join("logo.png"), "png");
    write(&repo.join("assets/icon.svg"), "svg");
    write(&repo.join("src/schema.gen.rs"), "gen");

    let stop_in = serde_json::json!({
        "session_id": "sess-a2",
        "cwd": repo.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "stop"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&stop_in),
    );
    assert!(out.status.success());
    assert!(
        out.stdout.is_empty(),
        "ignored files should not block, got: {}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn a3_covers_globs_target_concepts_and_stay_silent_when_unmatched() {
    let dir = tempdir("a3-covers");
    let state = dir.join("state");
    fs::create_dir_all(&state).unwrap();
    let repo = dir.join("repo");
    write(&repo.join(".okf/index.md"), "---\nokf_version: '0.2'\n---\n# Index\n* [Auth](auth.md)\n");
    write(
        &repo.join(".okf/auth.md"),
        "---\ntype: Service\ntitle: Auth\ncovers: [\"src/auth/**\"]\n---\n# Auth\nHandles login.\n",
    );
    write(&repo.join("src/auth/login.rs"), "fn login() {}\n");
    write(&repo.join("src/other/util.rs"), "fn util() {}\n");
    git_init_commit(&repo);

    // Change uncovered file -> silent!
    write(&repo.join("src/other/util.rs"), "fn util() { 1 }\n");
    let stop_in = serde_json::json!({
        "session_id": "sess-a3-1",
        "cwd": repo.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "stop"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&stop_in),
    );
    assert!(out.stdout.is_empty(), "uncovered change must stay silent, got: {}", String::from_utf8_lossy(&out.stdout));

    // Change covered file -> block names auth.md!
    write(&repo.join("src/auth/login.rs"), "fn login() { 2 }\n");
    let stop_in2 = serde_json::json!({
        "session_id": "sess-a3-2",
        "cwd": repo.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "stop"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&stop_in2),
    );
    let body = String::from_utf8_lossy(&out.stdout);
    assert!(body.contains("\"block\""), "covered change must block, got: {body}");
    assert!(body.contains("auth.md"), "block must name covered concept auth.md, got: {body}");
}

#[test]
fn a4_log_none_satisfies_stop_hook_without_touching_log_md() {
    let dir = tempdir("a4-log-none");
    let state = dir.join("state");
    fs::create_dir_all(&state).unwrap();
    let repo = dir.join("repo");
    write(&repo.join(".okf/index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
    write(&repo.join(".okf/log.md"), "# Update Log\n");
    write(&repo.join("src/a.rs"), "fn a() {}\n");
    git_init_commit(&repo);

    write(&repo.join("src/a.rs"), "fn a() { 1 }\n");
    let out = run_okf(
        &repo,
        &["log", "--none", "internal refactor only"],
        &[("TMPDIR", state.to_str().unwrap())],
        None,
    );
    assert!(out.status.success(), "log --none failed: {}", String::from_utf8_lossy(&out.stderr));
    // log.md must remain untouched!
    assert_eq!(fs::read_to_string(repo.join(".okf/log.md")).unwrap(), "# Update Log\n");

    let stop_in = serde_json::json!({
        "session_id": "sess-a4",
        "cwd": repo.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "stop"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&stop_in),
    );
    assert!(out.stdout.is_empty(), "log --none should satisfy stop hook, got: {}", String::from_utf8_lossy(&out.stdout));
}

#[test]
fn a5_owner_lead_skips_worker_pane() {
    let dir = tempdir("a5-owner-lead");
    let state = dir.join("state");
    let termctl = dir.join("termctl");
    fs::create_dir_all(&state).unwrap();
    fs::create_dir_all(&termctl).unwrap();
    write(
        &termctl.join("registry.json"),
        r#"{"version":3,"leases":{"l111111":{"id":"l111111","owner":"hc:lead1","pane":"hc:w7","state":"active"}}}"#,
    );

    let repo = dir.join("repo");
    write(
        &repo.join(".okf/index.md"),
        "---\nokf_version: '0.2'\nupkeep:\n  enforced: true\n  owner: lead\n---\n# Index\n",
    );
    write(&repo.join("src/a.rs"), "fn a() {}\n");
    git_init_commit(&repo);
    write(&repo.join("src/a.rs"), "fn a() { 1 }\n");

    let stop_in = serde_json::json!({
        "session_id": "sess-a5-worker",
        "cwd": repo.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "stop"],
        &[
            ("TMPDIR", state.to_str().unwrap()),
            ("TERMCTL_STATE_DIR", termctl.to_str().unwrap()),
            ("HC_TERMINAL_ID", "w7"),
            ("TMUX", ""),
            ("TMUX_PANE", ""),
        ],
        Some(&stop_in),
    );
    assert!(
        out.stdout.is_empty(),
        "worker pane under owner: lead should skip block, got: {}",
        String::from_utf8_lossy(&out.stdout)
    );

    // Lead pane itself (not a worker) SHOULD block.
    let stop_in_lead = serde_json::json!({
        "session_id": "sess-a5-lead",
        "cwd": repo.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "stop"],
        &[
            ("TMPDIR", state.to_str().unwrap()),
            ("TERMCTL_STATE_DIR", termctl.to_str().unwrap()),
            ("HC_TERMINAL_ID", "lead1"),
            ("TMUX", ""),
            ("TMUX_PANE", ""),
        ],
        Some(&stop_in_lead),
    );
    let body = String::from_utf8_lossy(&out.stdout);
    assert!(body.contains("\"block\""), "lead pane should still block, got: {body}");
}

#[test]
fn b_okf_index_generates_preserves_handwritten_sorts_dated_and_checks() {
    let dir = tempdir("b-index");
    let bundle = dir.join(".okf");
    write(
        &bundle.join("index.md"),
        "---\nokf_version: '0.2'\n---\n\n# Hand-written intro\n\nKeep this prose.\n",
    );
    write(
        &bundle.join("decisions/2026-01-01-old.md"),
        "---\ntype: Decision\ntitle: Old decision\ndescription: First choice\n---\n# Old\n",
    );
    write(
        &bundle.join("decisions/2026-11-28-new.md"),
        "---\ntype: Decision\ntitle: New decision\ndescription: Better choice\n---\n# New\n",
    );

    // --check fails before indexing.
    let chk = run_okf(&dir, &["index", "--check"], &[], None);
    assert_eq!(chk.status.code(), Some(1));
    let missing = String::from_utf8_lossy(&chk.stdout);
    assert!(missing.contains("decisions/2026-11-28-new.md"));

    // Generate indexes; the root index is hand-written, so take it over with --adopt.
    let gen1 = run_okf(&dir, &["index", "--adopt"], &[], None);
    assert!(gen1.status.success(), "okf index failed: {}", String::from_utf8_lossy(&gen1.stderr));

    let root_idx = fs::read_to_string(bundle.join("index.md")).unwrap();
    assert!(root_idx.contains("Keep this prose."), "hand-written text lost");
    assert!(root_idx.contains("<!-- okf:index -->"));
    assert!(root_idx.contains("decisions/index.md"));

    let dec_idx = fs::read_to_string(bundle.join("decisions/index.md")).unwrap();
    let pos_new = dec_idx.find("2026-11-28-new.md").expect("new decision listed");
    let pos_old = dec_idx.find("2026-01-01-old.md").expect("old decision listed");
    assert!(pos_new < pos_old, "dated concepts must be newest first:\n{dec_idx}");
    assert!(dec_idx.contains("2026-11-28: Better choice"), "ISO date first:\n{dec_idx}");

    // Idempotent second run.
    let gen2 = run_okf(&dir, &["index"], &[], None);
    assert!(gen2.status.success());
    assert_eq!(fs::read_to_string(bundle.join("decisions/index.md")).unwrap(), dec_idx);

    // --check now passes.
    let chk2 = run_okf(&dir, &["index", "--check"], &[], None);
    assert!(chk2.status.success(), "check should pass after okf index");
}

#[test]
fn b_stop_hook_reports_unindexed_new_concept() {
    let dir = tempdir("b-stop-unindexed");
    let state = dir.join("state");
    fs::create_dir_all(&state).unwrap();
    let repo = dir.join("repo");
    write(&repo.join(".okf/index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
    write(&repo.join("src/a.rs"), "fn a() {}\n");
    git_init_commit(&repo);

    // Add a new concept without updating index.md.
    write(
        &repo.join(".okf/services/billing.md"),
        "---\ntype: Service\ntitle: Billing\ndescription: Handles invoices\n---\n# Billing\n",
    );
    let stop_in = serde_json::json!({
        "session_id": "sess-b-unindexed",
        "cwd": repo.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "stop"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&stop_in),
    );
    let body = String::from_utf8_lossy(&out.stdout);
    assert!(body.contains("\"block\""), "expected block for unindexed concept, got: {body}");
    assert!(body.contains("services/billing.md"), "expected unindexed concept path: {body}");
    assert!(body.contains("okf index"), "expected okf index command in block: {body}");
}

#[test]
fn c_prompt_hook_tiers_skip_rules_and_show_tokens_and_pointers() {
    let dir = tempdir("c-steering");
    let bundle = dir.join(".okf");
    write(&bundle.join("index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
    write(
        &bundle.join("decisions/0001-no-clocks.md"),
        "---\ntype: Decision\ntitle: No clocks or polling\ndescription: Ban cron, Cloud Scheduler, and polling loops\nkeywords: [cron, timer, scheduler, delayed job]\n---\n# Decision\nNever use cron or polling loops.\n",
    );
    let mut big_sec = String::from("---\ntype: Guide\ntitle: Long Doc\ndescription: Big doc\n---\n# Overview\n");
    for i in 1..=80 {
        big_sec.push_str(&format!("Line {i} of overview text with enough words to exceed the cap.\n"));
    }
    big_sec.push_str("## Details\nShort details.\n");
    write(&bundle.join("long.md"), &big_sec);

    // C(1): HIGH match via keywords + decision.
    let pin = serde_json::json!({
        "prompt": "Can we add a cron scheduler for delayed job retries?",
        "cwd": dir.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(&dir, &["hook", "prompt"], &[], Some(&pin));
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("treat these as the bundle's answer"), "missing wording:\n{s}");
    assert!(s.contains("decisions/0001-no-clocks.md"), "missing decision hit:\n{s}");
    assert!(s.len() <= 2600, "injection too large: {} chars", s.len());

    // Skip task notifications & agent-ops messages.
    for noise in [
        "<task-notification>cron job finished</task-notification>",
        "[agent-ops from lead] check cron scheduler",
        "<system-reminder>cron scheduler</system-reminder>",
        "/clear",
    ] {
        let pin_noise = serde_json::json!({"prompt": noise, "cwd": dir.to_string_lossy()}).to_string();
        let out = run_okf(&dir, &["hook", "prompt"], &[], Some(&pin_noise));
        assert!(out.status.success());
        assert!(out.stdout.is_empty(), "should skip {noise:?}, got: {}", String::from_utf8_lossy(&out.stdout));
    }

    // Never fail on bad JSON.
    let bad = run_okf(&dir, &["hook", "prompt"], &[], Some("{not valid json"));
    assert!(bad.status.success());
    assert!(bad.stdout.is_empty());

    // C(3): okf show outline carries ~tok; capped section ends with named pointer.
    let outline = run_okf(&dir, &["show", "long.md"], &[], None);
    let outline_s = String::from_utf8_lossy(&outline.stdout);
    assert!(outline_s.contains("~") && outline_s.contains("tok"), "outline missing ~tok:\n{outline_s}");

    let capped = run_okf(&dir, &["show", "long.md#overview"], &[], None);
    let capped_s = String::from_utf8_lossy(&capped.stdout);
    assert!(
        capped_s.contains("omitted") && capped_s.contains("okf show long.md#overview --all"),
        "capped section missing named gap pointer:\n{capped_s}"
    );
}

#[test]
fn d_keywords_aliases_indexed_and_suggest_prints_without_writing() {
    let dir = tempdir("d-keywords");
    let bundle = dir.join(".okf");
    write(&bundle.join("index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
    write(
        &bundle.join("decisions/0001-no-clocks.md"),
        "---\ntype: Decision\ntitle: Event-driven triggers\ndescription: Use queues instead of wall-clock triggers\nkeywords: [cron, scheduler, lịch chạy]\naliases: [no-polling]\n---\n# Decision\nEvery workflow triggers from an event.\n",
    );

    // Search by keyword not in body (both ASCII and Vietnamese without diacritics).
    let out = run_okf(&dir, &["find", "cron", "scheduler"], &[], None);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("decisions/0001-no-clocks.md"));

    let out_vi = run_okf(&dir, &["find", "lich", "chay"], &[], None);
    assert!(out_vi.status.success());
    assert!(String::from_utf8_lossy(&out_vi.stdout).contains("decisions/0001-no-clocks.md"));

    // okf keywords suggest proposes missing words and never modifies files.
    let before = fs::read_to_string(bundle.join("decisions/0001-no-clocks.md")).unwrap();
    let events = dir.join("events.jsonl");
    write(
        &events,
        &format!(
            "{{\"bundle\":{},\"query\":\"delayed webhook retry timer\",\"gold\":[\"decisions/0001-no-clocks.md\"]}}\n",
            serde_json::to_string(&bundle.to_string_lossy()).unwrap()
        ),
    );
    let sug = run_okf(
        &dir,
        &["keywords", "suggest", bundle.to_str().unwrap(), "--events", events.to_str().unwrap()],
        &[],
        None,
    );
    assert!(sug.status.success(), "suggest failed: {}", String::from_utf8_lossy(&sug.stderr));
    let sug_s = String::from_utf8_lossy(&sug.stdout);
    assert!(sug_s.contains("decisions/0001-no-clocks.md"), "missing concept:\n{sug_s}");
    assert!(sug_s.contains("timer") || sug_s.contains("delayed"), "missing proposed word:\n{sug_s}");
    assert_eq!(fs::read_to_string(bundle.join("decisions/0001-no-clocks.md")).unwrap(), before);
}

#[test]
fn e_agy_format_hooks_and_plugin_json() {
    let dir = tempdir("e-agy");
    let state = dir.join("state");
    fs::create_dir_all(&state).unwrap();
    let repo = dir.join("repo");
    write(&repo.join(".okf/index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
    write(
        &repo.join(".okf/decisions/0001-no-clocks.md"),
        "---\ntype: Decision\ntitle: No clocks\ndescription: Ban cron and timers\nkeywords: [cron, timer]\n---\n# Decision\nNo cron.\n",
    );
    write(&repo.join("src/a.rs"), "fn a() {}\n");
    git_init_commit(&repo);

    // session-start --format agy
    let ss_in = serde_json::json!({
        "conversationId": "conv-agy-1",
        "workspacePaths": [repo.to_string_lossy()],
        "cwd": repo.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "session-start", "--format", "agy"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&ss_in),
    );
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).expect("valid agy json");
    let msg = v["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
    assert!(msg.contains("<okf_docs>"));

    // prompt --format agy
    let p_in = serde_json::json!({
        "conversationId": "conv-agy-1",
        "cwd": repo.to_string_lossy(),
        "lastUserInput": "Can we use a cron timer here?",
    })
    .to_string();
    let tmp_env = [("TMPDIR", state.to_str().unwrap())];
    let out = run_okf(&repo, &["hook", "prompt", "--format", "agy"], &tmp_env, Some(&p_in));
    assert!(out.status.success());
    let pv: Value = serde_json::from_slice(&out.stdout).expect("valid agy prompt json");
    let pmsg = pv["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
    assert!(pmsg.contains("decisions/0001-no-clocks.md"));
    // agy calls PreInvocation before every model call of the turn: the same
    // user input in the same conversation must not be injected twice.
    let out = run_okf(&repo, &["hook", "prompt", "--format", "agy"], &tmp_env, Some(&p_in));
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "{}", "second invocation must inject nothing");

    // stop --format agy: edit file -> decision: continue
    write(&repo.join("src/a.rs"), "fn a() { 99 }\n");
    let st_in = serde_json::json!({
        "conversationId": "conv-agy-1",
        "cwd": repo.to_string_lossy(),
        "continuationActive": false,
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "stop", "--format", "agy"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&st_in),
    );
    assert!(out.status.success());
    let sv: Value = serde_json::from_slice(&out.stdout).expect("valid agy stop json");
    assert_eq!(sv["decision"].as_str(), Some("continue"));
    assert!(sv["reason"].as_str().unwrap().contains("src/a.rs"));

    // stop --format agy with continuationActive: true -> must NOT block
    let st_cont = serde_json::json!({
        "conversationId": "conv-agy-2",
        "cwd": repo.to_string_lossy(),
        "continuationActive": true,
    })
    .to_string();
    let out = run_okf(
        &repo,
        &["hook", "stop", "--format", "agy"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&st_cont),
    );
    let cv: Value = serde_json::from_slice(&out.stdout).expect("valid agy json");
    assert!(cv.get("decision").is_none(), "continuationActive must allow stop: {cv}");

    // plugins/agy-okf/hooks.json exists and parses cleanly.
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let plugin_text = fs::read_to_string(manifest_dir.join("plugins/agy-okf/hooks.json")).unwrap();
    let pj: Value = serde_json::from_str(&plugin_text).unwrap();
    assert!(pj["okf"]["SessionStart"].is_array());
    assert!(pj["okf"]["PreInvocation"].is_array());
    assert!(pj["okf"]["Stop"].is_array());
}

#[test]
fn b_index_never_duplicates_a_hand_written_list() {
    let dir = tempdir("b-hand");
    let b = dir.join(".okf");
    let hand = "# Tools\n\n* [Alpha](alpha.md) - The alpha tool.\n* [Beta](beta.md) - The beta tool.\n";
    write(&b.join("index.md"), "---\nokf_version: '0.2'\n---\n# Index\n\n* [Tools](tools/) - Tools.\n");
    write(&b.join("tools/index.md"), hand);
    for (f, t) in [("alpha", "Alpha"), ("beta", "Beta")] {
        write(&b.join(format!("tools/{f}.md")), &format!("---\ntype: Tool\ntitle: {t}\ndescription: d\n---\n# {t}\n"));
    }
    let out = run_okf(&dir, &["index"], &[], None);
    assert!(out.status.success());
    assert_eq!(fs::read_to_string(b.join("tools/index.md")).unwrap(), hand, "a complete hand list must stay byte-identical");
    assert!(!fs::read_to_string(b.join("index.md")).unwrap().contains("okf:index"), "root links tools/ already");

    write(&b.join("tools/gamma.md"), "---\ntype: Tool\ntitle: Gamma\ndescription: New\n---\n# Gamma\n");
    run_okf(&dir, &["index"], &[], None);
    let after = fs::read_to_string(b.join("tools/index.md")).unwrap();
    assert_eq!(after, format!("{hand}* [Gamma](gamma.md) - New\n"), "only the missing concept is added, once");
    run_okf(&dir, &["index"], &[], None);
    assert_eq!(fs::read_to_string(b.join("tools/index.md")).unwrap(), after, "second run is a no-op");

    run_okf(&dir, &["index", "--adopt"], &[], None);
    let adopted = fs::read_to_string(b.join("tools/index.md")).unwrap();
    assert!(adopted.contains("<!-- okf:index -->") && adopted.starts_with(&after.trim_end_matches('\n').to_string()), "--adopt appends the marked block");
}

// ---- prompt hook: multi-bundle gate, per-session dedup, agent-message skip ----

fn hook_prompt(cwd: &Path, state: &Path, prompt: &str, session: Option<&str>) -> String {
    let mut v = serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": prompt, "cwd": cwd.to_string_lossy()});
    if let Some(s) = session {
        v["session_id"] = Value::String(s.to_string());
    }
    let out = run_okf(cwd, &["hook", "prompt"], &[("TMPDIR", state.to_str().unwrap())], Some(&v.to_string()));
    assert!(out.status.success(), "hook prompt must exit 0");
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// A workspace root without a bundle of its own, with five 12-concept bundles
/// below it whose titles and bodies use everyday development words.
fn synthetic_workspace(name: &str) -> PathBuf {
    let ws = tempdir(name);
    let topics = [
        ("commit-and-push", "Commit and push conventions", "How we commit, push a branch and open the PR"),
        ("running-tests", "Running the tests again", "Run the tests, check which test failed and why"),
        ("check-status", "Check status of the build", "Check status, see if the build did pass or fail"),
        ("error-handling", "Where an error comes from", "Why did that fail: read the error message and the output"),
        ("file-layout", "Files and folders", "List the files in this folder, format the file, temp files"),
        ("background-jobs", "Background process and server", "Kill or restart the background process, is the server still running"),
        ("review-notes", "Review and summary notes", "Summarize what we did, next steps, anything left to review"),
        ("naming", "Rename to shorter names", "Use shorter variable names, make it simpler"),
        ("versions", "Previous version and revert", "Go back to the previous version, undo or revert the last change"),
        ("viet-notes", "Ghi chú làm việc", "Chạy lại test, commit rồi push, kiểm tra lại giúp mình, làm tiếp đi, cảm ơn"),
        ("speed", "Why it is slow", "How long will this take, can we do this faster, what is taking so long"),
        ("options", "Options and recommendation", "Which one do you recommend, the first one or the second approach"),
    ];
    for project in ["billing-api", "media-tools", "site-notes", "gateway", "labbook"] {
        let b = ws.join(project).join(".okf");
        write(&b.join("index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
        for (i, (stem, title, text)) in topics.iter().enumerate() {
            let body = format!("{text}. ").repeat(3 + (i % 3));
            write(
                &b.join(format!("guides/{stem}.md")),
                &format!("---\ntype: Guide\ntitle: {title}\ndescription: {text}\n---\n# Notes\n{body}\n\n# More\n{body}\n"),
            );
        }
    }
    write(
        &ws.join("billing-api/.okf/decisions/0001-invoice-rounding.md"),
        "---\ntype: Decision\ntitle: Invoice rounding uses banker's rounding\ndescription: Round invoice totals half to even\nkeywords: [invoice, rounding]\n---\n# Decision\nInvoice totals round half to even. Never round per line item.\n",
    );
    ws
}

fn fixture_prompts() -> Vec<String> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/non_okf_prompts.txt");
    fs::read_to_string(p).unwrap().lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
}

#[test]
fn f_multi_bundle_root_stays_silent_on_non_okf_prompts() {
    let ws = synthetic_workspace("f-multi");
    let state = tempdir("f-multi-state");
    let prompts = fixture_prompts();
    assert!(prompts.len() >= 100, "fixture shrank to {}", prompts.len());
    let fired: Vec<&String> = prompts.iter().filter(|p| !hook_prompt(&ws, &state, p, None).is_empty()).collect();
    let silence = 1.0 - fired.len() as f64 / prompts.len() as f64;
    assert!(silence >= 0.95, "multi-bundle silence {silence:.3} < 0.95; fired on: {fired:?}");

    // A prompt that names the project still gets that bundle's concept.
    let out = hook_prompt(&ws, &state, "in billing-api, how do we do invoice rounding?", None);
    assert!(out.contains("billing-api/.okf/decisions/0001-invoice-rounding.md"), "named project lost its hit:\n{out}");

    // Inside one bundle the single-bundle gate is unchanged: the same words answer there.
    let inside = ws.join("billing-api");
    fs::create_dir_all(inside.join(".git")).unwrap();
    let out = hook_prompt(&inside, &state, "how do we do invoice rounding?", None);
    assert!(out.contains("decisions/0001-invoice-rounding.md"), "single bundle lost its hit:\n{out}");
}

#[test]
fn i_prompt_hook_skips_conversation_only_prompts() {
    let ws = synthetic_workspace("i-gate");
    let state = tempdir("i-gate-state");
    let inside = ws.join("billing-api");
    fs::create_dir_all(inside.join(".git")).unwrap();
    // Conversation words only: silent, even in a bundle whose concepts are written in
    // those everyday words.
    for p in ["ok do it", "continue", "yes go ahead, thanks", "thử lại lần nữa xem", "ok làm tiếp đi"] {
        let out = hook_prompt(&inside, &state, p, None);
        assert!(out.is_empty(), "{p:?} names no topic and must be silent, got:\n{out}");
    }
    // A short prompt that names a concept's topic still answers.
    let out = hook_prompt(&inside, &state, "invoice rounding?", None);
    assert!(out.contains("decisions/0001-invoice-rounding.md"), "a named topic must answer:\n{out}");
}

#[test]
fn g_prompt_hook_dedupes_claude_format_and_skips_home_downscan() {
    let ws = synthetic_workspace("g-dedup-home");
    let state = tempdir("g-dedup-state");
    let inside = ws.join("billing-api");
    fs::create_dir_all(inside.join(".git")).unwrap();

    // Same (session_id, prompt) in Claude format (e.g. via `ccp hook-adapt agy PreInvocation`)
    // must answer once and stay silent on the repeat.
    let first = hook_prompt(&inside, &state, "how do we do invoice rounding?", Some("sess-dedup-1"));
    assert!(first.contains("0001-invoice-rounding.md"), "first call must answer:\n{first}");
    let second = hook_prompt(&inside, &state, "how do we do invoice rounding?", Some("sess-dedup-1"));
    assert!(second.is_empty(), "duplicate (session_id, prompt) must be silent, got:\n{second}");

    // A different prompt in the same session does not repeat a concept the session already got.
    let other = hook_prompt(&inside, &state, "explain banker's rounding on invoice totals", Some("sess-dedup-1"));
    assert!(!other.contains("0001-invoice-rounding.md"), "a concept already shown must not repeat in the session:\n{other}");
    // Another session gets it.
    let fresh = hook_prompt(&inside, &state, "explain banker's rounding on invoice totals", Some("sess-dedup-2"));
    assert!(fresh.contains("0001-invoice-rounding.md"), "another session must get the concept:\n{fresh}");
    // A compaction drops what was injected: the session may get the concept again.
    let compact = serde_json::json!({"session_id": "sess-dedup-1", "source": "compact", "cwd": inside.to_string_lossy()});
    let out = run_okf(&inside, &["hook", "session-start"], &[("TMPDIR", state.to_str().unwrap())], Some(&compact.to_string()));
    assert!(out.status.success());
    let again = hook_prompt(&inside, &state, "what is our invoice rounding rule?", Some("sess-dedup-1"));
    assert!(again.contains("0001-invoice-rounding.md"), "after a compaction the concept must come back:\n{again}");

    // Built-in down-scan is skipped at $HOME when no okf.config.toml is configured.
    let v = serde_json::json!({
        "hook_event_name": "UserPromptSubmit",
        "prompt": "in billing-api, how do we do invoice rounding?",
        "cwd": ws.to_string_lossy(),
    });
    let out = run_okf(
        &ws,
        &["hook", "prompt"],
        &[
            ("TMPDIR", state.to_str().unwrap()),
            ("HOME", ws.to_str().unwrap()),
            ("XDG_CONFIG_HOME", state.to_str().unwrap()),
        ],
        Some(&v.to_string()),
    );
    assert!(out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stdout).is_empty(),
        "must not down-scan $HOME without okf.config.toml, got:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn h_stop_hook_parses_agy_transcript_in_any_format() {
    let repo = tempdir("h-agy-transcript");
    let state = tempdir("h-agy-transcript-state");
    write(&repo.join(".okf/index.md"), "---\nokf_version: '0.2'\n---\n# Index\n");
    write(&repo.join("src/a.rs"), "fn a() {}\n");
    git_init_commit(&repo);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    touch_epoch(&repo.join(".okf/index.md"), now - 60);

    // Edit src/a.rs strictly after the commit timestamp, and give an agy transcript whose
    // tool_calls touched src/a.rs during that window.
    let edit_ts = now + 5;
    write(&repo.join("src/a.rs"), "fn a() { 42 }\n");
    touch_epoch(&repo.join("src/a.rs"), edit_ts);
    let edit_iso = chrono::DateTime::from_timestamp(edit_ts as i64, 0)
        .unwrap()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let transcript = state.join("agy-transcript.jsonl");
    let file_path = repo.join("src/a.rs");
    let t_body = format!(
        "{}\n{}\n",
        serde_json::json!({"step_index": 0, "type": "USER_INPUT", "created_at": edit_iso, "content": "edit a"}),
        serde_json::json!({
            "step_index": 1,
            "type": "PLANNER_RESPONSE",
            "created_at": edit_iso,
            "tool_calls": [{"name": "edit_file", "args": {"Path": serde_json::to_string(&file_path.to_string_lossy()).unwrap()}}]
        })
    );
    write(&transcript, &t_body);

    // Run in Claude format (like `ccp hook-adapt agy Stop`) pointing at the agy transcript.
    let payload = serde_json::json!({
        "session_id": "conv-agy-adapted",
        "cwd": state.to_string_lossy(),
        "transcript_path": transcript.to_string_lossy(),
    })
    .to_string();
    let out = run_okf(
        &state,
        &["hook", "stop"],
        &[("TMPDIR", state.to_str().unwrap())],
        Some(&payload),
    );
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("src/a.rs"), "agy transcript tool_calls must discover repo even when cwd is elsewhere:\n{stdout}");
}

#[test]
fn i_cli_positional_bundle_and_normalized_anchor_fallback() {
    let dir = tempdir("i-cli-ergonomics");
    let b = dir.join(".okf");
    write(&b.join("index.md"), "---\nokf_version: '0.2'\n---\n# Index\n\n* [Vet](vet.md) - Vet.\n");
    write(&b.join("vet.md"), "---\ntype: Architecture\ntitle: Vet\ndescription: Vet\n---\n# Changing vet.json\nDetails about vet.json.\n");

    // Positional bundle on `okf log add .okf "msg"` works from parent dir.
    let out = run_okf(&dir, &["log", "add", ".okf", "Recorded positional log entry"], &[], None);
    assert!(out.status.success(), "log add .okf failed: {}", String::from_utf8_lossy(&out.stderr));
    let log_text = fs::read_to_string(b.join("log.md")).unwrap();
    assert!(log_text.contains("Recorded positional log entry"));

    // Positional bundle on `okf index --check .okf` works.
    let out = run_okf(&dir, &["index", "--check", ".okf"], &[], None);
    assert!(out.status.success(), "index --check .okf failed: {}", String::from_utf8_lossy(&out.stderr));

    // Normalized alphanumeric anchor fallback: `#changing-vetjson` matches `# Changing vet.json`.
    let out = run_okf(&dir, &["show", "vet.md#changing-vetjson"], &[], None);
    assert!(out.status.success(), "normalized anchor fallback failed: {}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Details about vet.json."));
}

#[test]
fn j_pre_tool_hook_reminds_tersely_on_okf_bypass_and_stays_silent_otherwise() {
    let dir = tempdir("j-pre-tool");

    // 1. Claude Edit on .okf/log.md -> short additionalContext <= 75 chars
    let out = run_okf(
        &dir,
        &["hook", "pre-tool"],
        &[],
        Some(r#"{"tool_name":"Edit","tool_input":{"file_path":".okf/log.md"}}"#),
    );
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let msg = v["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(msg.contains("okf log add") && msg.len() <= 75, "unexpected msg ({} chars): {msg}", msg.len());

    // 2. Claude Edit on concept .md -> silent
    let out = run_okf(
        &dir,
        &["hook", "pre-tool"],
        &[],
        Some(r#"{"tool_name":"Edit","tool_input":{"file_path":".okf/design/api.md"}}"#),
    );
    assert!(out.status.success());
    assert!(out.stdout.is_empty());

    // 3. Claude Bash rg on .okf/ -> short reminder
    let out = run_okf(
        &dir,
        &["hook", "pre-tool"],
        &[],
        Some(r#"{"tool_name":"Bash","tool_input":{"command":"rg foo .okf/"}}"#),
    );
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let msg = v["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(msg.contains("okf find") && msg.len() <= 75, "unexpected msg: {msg}");

    // 4. Claude Bash okf find | head -20 -> drop pipe reminder
    let out = run_okf(
        &dir,
        &["hook", "pre-tool"],
        &[],
        Some(r#"{"tool_name":"Bash","tool_input":{"command":"okf find foo | head -20"}}"#),
    );
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let msg = v["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(msg.contains("bounded") && msg.len() <= 75, "unexpected msg: {msg}");

    // 5. Claude Bash git diff .okf/log.md -> silent
    let out = run_okf(
        &dir,
        &["hook", "pre-tool"],
        &[],
        Some(r#"{"tool_name":"Bash","tool_input":{"command":"git diff .okf/log.md"}}"#),
    );
    assert!(out.status.success());
    assert!(out.stdout.is_empty());

    // 6. agy --format agy run_command cat .okf/index.md -> allow + short reason
    let out = run_okf(
        &dir,
        &["hook", "pre-tool", "--format", "agy"],
        &[],
        Some(r#"{"toolCall":{"name":"run_command","args":{"CommandLine":"\"cat .okf/index.md\""}}}"#),
    );
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["decision"].as_str(), Some("allow"));
    let msg = v["reason"].as_str().unwrap();
    assert!(msg.contains("okf find") && msg.len() <= 75, "unexpected agy reason: {msg}");
}

#[test]
fn k_multilingual_cjk_vietnamese_and_oov_fuzzy_find() {
    let dir = tempdir("k-fuzzy-i18n");
    let cache_dir = tempdir("k-fuzzy-cache");
    let state = tempdir("k-fuzzy-state");
    let b = dir.join(".okf");
    write(
        &b.join("index.md"),
        "---\nokf_version: '0.2'\n---\n# Index\n\n* [Cache](cache.md) - okfcache design\n* [Config](config.md) - configuration\n* [I18n](i18n.md) - Vietnamese and CJK\n* [Auth](auth.md) - oauth tokens\n",
    );
    write(
        &b.join("cache.md"),
        "---\ntype: Decision\ntitle: Stat-validated okfcache\ndescription: Binary index cache\n---\n# Layout\nThe stat-validated okfcache stores rankings cleanly.\n",
    );
    write(
        &b.join("config.md"),
        "---\ntype: Design\ntitle: Configuration guide\ndescription: How configuration loads\n---\n# Setup\nConfiguration lives in okf.config.toml.\n",
    );
    write(
        &b.join("auth.md"),
        "---\ntype: Design\ntitle: OAuth tokens\ndescription: OAuth client flow\n---\n# Flow\nOAuth tokens refresh automatically.\n",
    );
    write(
        &b.join("i18n.md"),
        "---\ntype: Guide\ntitle: Multilingual notes\ndescription: Vietnamese and CJK\n---\n# Languages\nUnmarked: hoa don thanh toan. Marked: thời gian xử lý.\nChinese: 全文搜索算法 table (表)。\nJapanese: 日本語テスト手順。\nKorean: 인증을 처리한다.\n",
    );

    let envs_cached = [("OKF_CACHE_DIR", cache_dir.to_str().unwrap())];
    let envs_uncached = [("OKF_CACHE", "off")];

    for envs in [envs_cached.as_slice(), envs_uncached.as_slice()] {
        // 1. Typo DL1 + Matched approx footer
        let out = run_okf(&dir, &["find", "okfcahce"], envs, None);
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(s.contains("cache.md"), "typo okfcahce failed:\n{s}");
        assert!(s.contains("Matched approx:"), "missing approx note:\n{s}");
        assert!(!s.contains("No concept contains:"), "recovered typo listed as unmatched:\n{s}");

        // 2. Prefix expansion: config -> configuration
        let out = run_okf(&dir, &["find", "config"], envs, None);
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(s.contains("config.md"), "prefix config->configuration failed:\n{s}");

        // 3. 0-hit subword fallback: cache -> okfcache / auth -> oauth
        let out = run_okf(&dir, &["find", "auth"], envs, None);
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(s.contains("auth.md"), "subword auth->oauth failed:\n{s}");

        // 4. Joined-compound stem fix: statvalidated -> stat-validated
        let out = run_okf(&dir, &["find", "statvalidated"], envs, None);
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(s.contains("cache.md"), "joined compound stem statvalidated failed:\n{s}");

        // 5. Bidirectional Vietnamese: marked query -> unmarked doc, unmarked query -> marked doc
        for q in ["hóa đơn", "thoi gian"] {
            let out = run_okf(&dir, &["find", q], envs, None);
            let s = String::from_utf8_lossy(&out.stdout);
            assert!(s.contains("i18n.md"), "Vietnamese query {q:?} failed:\n{s}");
        }

        // 6. Chinese, Japanese, Korean, and 1-char CJK
        for q in ["搜索", "表", "テスト", "인증"] {
            let out = run_okf(&dir, &["find", q], envs, None);
            let s = String::from_utf8_lossy(&out.stdout);
            assert!(s.contains("i18n.md"), "CJK/Hangul query {q:?} failed:\n{s}");
        }

        // 7. Strict filter (+word) never fuzzy-expands
        let out = run_okf(&dir, &["find", "--query", "+okfcahce"], envs, None);
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(s.contains("No match"), "+okfcahce must stay strict:\n{s}");
    }

    // 8. Prompt hook keeps fuzzy expansion OFF (silence on typo `okfcahce`)
    let p_out = hook_prompt(&dir, &state, "okfcahce", None);
    assert!(p_out.is_empty(), "prompt hook must NOT fuzzy-fire on typo, got:\n{p_out}");
}
