use std::process::Command;

fn bundle() -> tempdir::Dir {
    let d = tempdir::Dir::new();
    d.write("index.md", "# Demo\n\n* [Deploy](runbooks/deploy.md) - How to ship.\n");
    d.write("runbooks/deploy.md", "---\ntype: Playbook\ntitle: Deploy runbook\ndescription: Manual deploys with mise and the checks after.\ntags: [deploy, release]\n---\n\n# Steps\n\nRun mise run web:deploy then check /api/health.\n\n## Rollback\n\nRedeploy the previous build id.\n\n# Notes\n\nSee [auth](/auth/task-lifecycle.md).\n");
    d.write("auth/task-lifecycle.md", "---\ntitle: Task lifecycle\ndescription: How a task moves from queued to done.\n---\n\n# States\n\nqueued, running, done.\n\n\x60\x60\x60\n# not a heading inside a fence\n\x60\x60\x60\n");
    d.write("log.md", "# Update Log\n\n## 2026-01-02\n* **Update**: [deploy](/runbooks/deploy.md) - added rollback.\n\n## 2026-01-01\n* **Creation**: first concepts.\n");
    d
}

fn okf(d: &tempdir::Dir, args: &[&str]) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_okf"))
        .env_remove("OKF_CACHE_DIR")
        .arg("--bundle")
        .arg(&d.path)
        .args(args)
        .output()
        .unwrap();
    assert!(o.status.success(), "okf {:?} failed: {}", args, String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}

#[test]
fn find_ranks_the_named_file_first() {
    let d = bundle();
    let out = okf(&d, &["find", "task-lifecycle"]);
    assert!(out.lines().next().unwrap().starts_with("auth/task-lifecycle.md"), "{out}");
}

#[test]
fn find_returns_sections_and_skips_log() {
    let d = bundle();
    let out = okf(&d, &["find", "rollback", "previous", "build"]);
    assert!(out.starts_with("runbooks/deploy.md#rollback"), "{out}");
    assert!(!out.contains("log.md"), "{out}");
}

#[test]
fn show_section_includes_subsections_only() {
    let d = bundle();
    let out = okf(&d, &["show", "runbooks/deploy.md#steps"]);
    assert!(out.contains("web:deploy") && out.contains("Redeploy"), "{out}");
    assert!(!out.contains("See [auth]"), "{out}");
}

#[test]
fn fenced_hash_is_not_a_heading() {
    let d = bundle();
    let out = okf(&d, &["show", "auth/task-lifecycle.md"]);
    assert!(out.contains("#states"), "{out}");
    assert!(!out.contains("#not-a-heading"), "{out}");
}

#[test]
fn log_add_goes_on_top_under_today() {
    let d = bundle();
    okf(&d, &["log", "add", "--type", "Fix", "first fix"]);
    okf(&d, &["log", "add", "second fix"]);
    let t = std::fs::read_to_string(d.path.join("log.md")).unwrap();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    // Each entry carries its local time, so two entries on one date sort exactly.
    let want = regex::Regex::new(&format!(
        r"^# Update Log\n\n## {today}\n\* \d{{2}}:\d{{2}} \*\*Update\*\*: second fix\n\* \d{{2}}:\d{{2}} \*\*Fix\*\*: first fix\n\n## 2026-01-02\n"
    ))
    .unwrap();
    assert!(want.is_match(&t), "{t}");
    assert_eq!(t.matches(&format!("## {today}")).count(), 1);
}

#[test]
fn index_shows_the_time_when_two_dated_entries_share_a_date() {
    let d = bundle();
    let c = |at: &str, title: &str| format!("---\ntype: Decision\ntitle: {title}\ndescription: {title} why.\ngenerated: {{ by: human:t, at: '{at}' }}\n---\n\n# Decision\n");
    d.write("decisions/2026-11-29-a.md", &c("2026-11-29T09:10:00+07:00", "Morning"));
    d.write("decisions/2026-11-29-b.md", &c("2026-11-29T14:30:00+07:00", "Afternoon"));
    d.write("decisions/2026-11-28-c.md", &c("2026-11-28T23:00:00+07:00", "Yesterday"));
    okf(&d, &["index", "--adopt"]);
    let t = std::fs::read_to_string(d.path.join("decisions/index.md")).unwrap();
    let a = t.find("[Afternoon](2026-11-29-b.md) - 2026-11-29T14:30: Afternoon why.").expect(&t);
    let m = t.find("[Morning](2026-11-29-a.md) - 2026-11-29T09:10: Morning why.").expect(&t);
    let y = t.find("[Yesterday](2026-11-28-c.md) - 2026-11-28: Yesterday why.").expect(&t);
    assert!(a < m && m < y, "{t}");
}

#[test]
fn validate_flags_oldest_first_timelines_and_fix_timelines_sorts_them() {
    let d = tempdir::Dir::new();
    d.write("index.md", "---\nokf_version: '0.2'\n---\n\n# Demo\n\n* [A](a.md) - 2026-11-13: first\n* [B](b.md) - 2026-11-14: second\n");
    let body = "---\ntype: Server\ntitle: A\ndescription: d\n---\n\n# Changes\n\n| Date | Change |\n|---|---|\n| 2025-05-11 | old |\n| 2026-10-21 | new |\n";
    d.write("a.md", body);
    d.write("b.md", "---\ntype: Note\ntitle: B\ndescription: d\n---\n\n# B\n");
    d.write("log.md", "# Update Log\n\n## 2026-11-29\n* 09:10 **Fix**: a\n* 14:30 **Fix**: b\n");
    let path = d.path.to_str().unwrap();
    let before = run_okf(&["validate", path, "--strict"]);
    let out = String::from_utf8_lossy(&before.stdout);
    assert_eq!(before.status.code(), Some(1), "{out}");
    assert_eq!(out.matches("timeline —").count(), 3, "{out}");
    let fix = run_okf(&["validate", path, "--fix-timelines", "--json"]);
    let j = String::from_utf8_lossy(&fix.stdout);
    assert_eq!(fix.status.code(), Some(0), "{j}");
    assert!(!j.contains("timeline —"), "{j}");
    assert!(j.contains("\"timelines_reordered\": [\n    \"a.md\",\n    \"index.md\",\n    \"log.md\"\n  ]"), "{j}");
    assert!(std::fs::read_to_string(d.path.join("a.md")).unwrap().ends_with("| 2026-10-21 | new |\n| 2025-05-11 | old |\n"));
    assert!(std::fs::read_to_string(d.path.join("log.md")).unwrap().ends_with("* 14:30 **Fix**: b\n* 09:10 **Fix**: a\n"));
    let again = run_okf(&["validate", path, "--fix-timelines", "--json"]);
    assert!(String::from_utf8_lossy(&again.stdout).contains("\"timelines_reordered\": []"));
}

#[test]
fn log_grep_and_tail() {
    let d = bundle();
    let out = okf(&d, &["log", "grep", "rollback"]);
    assert!(out.starts_with("2026-01-02"), "{out}");
    let out = okf(&d, &["log", "tail", "-n", "1"]);
    assert_eq!(out.lines().count(), 1, "{out}");
}

#[test]
fn wake_lists_every_concept_when_it_fits() {
    let d = bundle();
    let out = okf(&d, &["wake"]);
    assert!(out.contains("deploy.md — Manual deploys"), "{out}");
    assert!(out.contains("task-lifecycle.md — How a task"), "{out}");
    assert!(out.contains("2026-01-02 (1)"), "{out}");
}

#[test]
fn find_lists_linked_decisions_it_did_not_match() {
    let d = bundle();
    d.write("decisions/2026-01-ship-friday.md", "---\ntype: Decision\ntitle: No Friday ships\n---\n\n# Decision\n\nNever on a Friday. Applies to [the runbook](/runbooks/deploy.md).\n");
    d.write("decisions/2025-old.md", "---\ntype: Decision\nstatus: deprecated\ntitle: Old rule\n---\n\nSee [the runbook](/runbooks/deploy.md).\n");
    let out = okf(&d, &["find", "rollback", "previous", "build"]);
    let tail = out.split("Check before changing").nth(1).unwrap_or_else(|| panic!("no related list: {out}"));
    assert!(tail.contains("decisions/2026-01-ship-friday.md"), "{out}");
    assert!(!out.contains("2025-old"), "{out}");
}

#[test]
fn related_skips_index_named_concepts_and_duplicates_in_batch() {
    let d = bundle();
    d.write("decisions/search-index.md", "---\ntype: Decision\nstatus: Deprecated\ntitle: Old search index\n---\n\nSee [deploy](/runbooks/deploy.md).\n");
    d.write("decisions/keep-index.md", "---\ntype: Decision\ntitle: Keep it\n---\n\nSee [deploy](/runbooks/deploy.md).\n");
    let out = okf(&d, &["find", "rollback", "previous", "build"]);
    assert!(out.contains("decisions/keep-index.md"), "a *-index.md concept is not an index: {out}");
    assert!(!out.contains("search-index"), "status is case-insensitive: {out}");
    let line = format!("{{\"id\":1,\"bundle\":{:?},\"query\":\"deploy rollback keep\",\"limit\":5}}\n", d.path.to_string_lossy());
    let mut c = Command::new(env!("CARGO_BIN_EXE_okf")).arg("batch").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
    use std::io::Write;
    c.stdin.take().unwrap().write_all(line.as_bytes()).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&c.wait_with_output().unwrap().stdout).unwrap();
    let files: Vec<&str> = v["files"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    for r in v["related"].as_array().unwrap() {
        assert!(!files.contains(&r.as_str().unwrap()), "{v}");
    }
}

#[test]
fn show_caps_a_big_section_and_lists_its_subsections() {
    let d = bundle();
    let mut big = String::from("---\ntype: Note\n---\n\n# Big\n\nIntro line.\n\n");
    for i in 0..40 {
        big.push_str(&format!("## Part {i}\n\n{}\n\n", "filler text ".repeat(20)));
    }
    d.write("big.md", &big);
    let out = okf(&d, &["show", "big.md#big"]);
    assert!(out.contains("Intro line.") && out.contains("Subsections:") && out.contains("#part-39"), "{out}");
    assert!(!out.contains("filler text filler"), "subsection bodies stay out: {out}");
    let all = okf(&d, &["show", "big.md#big", "--all"]);
    assert!(all.contains("filler text filler"), "--all prints the whole section");
}

#[test]
fn find_merges_several_phrasings() {
    let d = bundle();
    let out = okf(&d, &["find", "rollback previous build", "task lifecycle states"]);
    assert!(out.contains("runbooks/deploy.md#rollback") && out.contains("auth/task-lifecycle.md"), "{out}");
    assert_eq!(out.matches("runbooks/deploy.md#rollback ").count(), 1, "{out}");
    assert!(out.lines().last().unwrap().starts_with("Read the best: okf show "), "{out}");
}

#[test]
fn long_output_comes_in_parts_with_the_next_command_last() {
    let d = bundle();
    d.write("huge.md", &format!("---\ntype: Note\n---\n\n# Huge\n\n{}", "x".repeat(100).repeat(1).repeat(1) + &"\nline of text that is long enough to add up quickly".repeat(1000)));
    let out = okf(&d, &["show", "huge.md", "--all"]);
    let last = out.lines().last().unwrap();
    assert!(last.starts_with("Part 1 of ") && last.contains("--part 2"), "{last}");
    assert!(out.len() <= 20_200, "{}", out.len());
    let p2 = okf(&d, &["show", "huge.md", "--all", "--part", "2"]);
    assert!(p2.lines().last().unwrap().starts_with("Part 2 of "), "{p2}");
}

#[test]
fn wake_keeps_to_its_character_budget() {
    let d = bundle();
    for i in 0..60 {
        d.write(&format!("many/c{i}.md"), &format!("---\ntype: Note\ndescription: {}\n---\n\n# C{i}\n", "a long description ".repeat(8)));
    }
    let out = okf(&d, &["wake", "--chars", "2000"]);
    assert!(out.len() <= 2000, "{} chars", out.len());
}

#[test]
fn links_both_ways() {
    let d = bundle();
    let out = okf(&d, &["links", "auth/task-lifecycle.md"]);
    assert!(out.contains("Into auth/task-lifecycle.md:\n  runbooks/deploy.md"), "{out}");
}

#[test]
fn okfignore_skips_folder_and_file_in_find_and_wake() {
    let d = bundle();
    d.write("novels/one.md", "---\ntitle: Novel one\ndescription: Dragon sword tale.\n---\n\n# Plot\n\nDragon sword quest.\n");
    d.write("novels/two.md", "---\ntitle: Novel two\ndescription: Another dragon tale.\n---\n\n# Plot\n\nSecond dragon quest.\n");
    d.write("novels/index.md", "# Novels index\n");
    d.write("notes/archive.md", "---\ntitle: Archived note\ndescription: Legacy zymurgy notes.\n---\n\n# Old\n\nZymurgy details.\n");
    d.write(".okfignore", "\n# Bulk archive folders\nnovels/\n\n# Single file\nnotes/archive.md\n");

    let find_out = okf(&d, &["find", "dragon"]);
    assert!(!find_out.contains("novels/"), "ignored folder should not appear in find: {find_out}");
    let find_file = okf(&d, &["find", "zymurgy"]);
    assert!(!find_file.contains("notes/archive.md"), "ignored file should not appear in find: {find_file}");

    let wake_out = okf(&d, &["wake"]);
    assert!(!wake_out.contains("one.md"), "ignored folder concepts should not be listed in wake: {wake_out}");
    assert!(!wake_out.contains("archive.md —"), "ignored file should not be listed as concept in wake: {wake_out}");
    assert!(
        wake_out.contains("novels/  2 concepts, not searched by default (okf find --all ...)"),
        "wake should report ignored folder count: {wake_out}"
    );
    assert!(
        wake_out.contains("notes/archive.md  1 concept, not searched by default (okf find --all ...)"),
        "wake should report ignored file count: {wake_out}"
    );
}

#[test]
fn okfignore_all_flag_includes_ignored_in_find_and_wake() {
    let d = bundle();
    d.write("novels/one.md", "---\ntitle: Novel one\ndescription: Dragon sword tale.\n---\n\n# Plot\n\nDragon sword quest.\n");
    d.write(".okfignore", "novels/\n");

    let find_all = okf(&d, &["find", "--all", "dragon"]);
    assert!(find_all.contains("novels/one.md"), "--all should include ignored folder in find: {find_all}");

    let wake_all = okf(&d, &["wake", "--all"]);
    assert!(wake_all.contains("one.md — Dragon sword tale."), "--all should include ignored folder in wake: {wake_all}");
    assert!(!wake_all.contains("not searched by default"), "--all should not print ignored notice: {wake_all}");
}

#[test]
fn okfignore_leaves_show_links_and_batch_unaffected() {
    let d = bundle();
    d.write("novels/one.md", "---\ntitle: Novel one\ndescription: Dragon sword tale.\n---\n\n# Plot\n\nSee [deploy](/runbooks/deploy.md).\n");
    d.write(".okfignore", "novels/\n");

    let show_out = okf(&d, &["show", "novels/one.md#plot"]);
    assert!(show_out.contains("See [deploy]"), "show should read ignored files: {show_out}");

    let links_out = okf(&d, &["links", "runbooks/deploy.md"]);
    assert!(links_out.contains("novels/one.md"), "links should include ignored files: {links_out}");

    let line = format!("{{\"id\":1,\"bundle\":{:?},\"query\":\"dragon\",\"limit\":5}}\n", d.path.to_string_lossy());
    let mut c = Command::new(env!("CARGO_BIN_EXE_okf"))
        .arg("batch")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    c.stdin.take().unwrap().write_all(line.as_bytes()).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&c.wait_with_output().unwrap().stdout).unwrap();
    let files: Vec<&str> = v["files"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(files.contains(&"novels/one.md"), "batch should search everything: {v}");
}

#[test]
fn bundle_without_okfignore_behaves_unchanged() {
    let d = bundle();
    let wake_default = okf(&d, &["wake"]);
    let wake_all = okf(&d, &["wake", "--all"]);
    assert_eq!(wake_default, wake_all);
    assert!(!wake_default.contains("not searched by default"), "{wake_default}");

    let find_default = okf(&d, &["find", "rollback", "previous", "build"]);
    let find_all = okf(&d, &["find", "--all", "rollback", "previous", "build"]);
    assert_eq!(find_default, find_all);
}

mod tempdir {
    use std::path::PathBuf;
    pub struct Dir {
        pub path: PathBuf,
    }
    impl Dir {
        pub fn new() -> Self {
            let base = std::env::var("CARGO_TARGET_TMPDIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
            let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let path = base.join(format!("okf-test-{n}-{:?}", std::thread::current().id()).replace(['(', ')'], ""));
            std::fs::create_dir_all(&path).unwrap();
            Dir { path }
        }
        pub fn write(&self, rel: &str, text: &str) {
            let p = self.path.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

fn batch_one(d: &tempdir::Dir, query: &str, prefilter: bool) -> serde_json::Value {
    use std::io::Write;
    let line = format!(
        "{{\"id\":1,\"bundle\":{:?},\"query\":{:?},\"limit\":8,\"prefilter\":{}}}\n",
        d.path.to_string_lossy(),
        query,
        prefilter
    );
    let mut c = Command::new(env!("CARGO_BIN_EXE_okf"))
        .arg("batch")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(line.as_bytes()).unwrap();
    let out = c.wait_with_output().unwrap();
    assert!(out.status.success(), "okf batch failed: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn find_prefilter_matches_compound_variants() {
    let d = bundle();
    d.write("notes/snake.md", "---\ntitle: Worker\n---\n\n# Keys\n\nEach job carries a task_id for tracking.\n");
    d.write("notes/camel.md", "---\ntitle: Client\n---\n\n# Keys\n\nPass TaskId in the request header.\n");
    for q in ["task_id", "taskid", "TaskId"] {
        let out = okf(&d, &["find", q]);
        let first = out.lines().next().unwrap();
        assert!(first.starts_with("notes/snake.md") || first.starts_with("notes/camel.md"), "q={q}: {out}");
        assert!(out.contains("notes/snake.md") && out.contains("notes/camel.md"), "q={q}: {out}");
        let a = batch_one(&d, q, true);
        let b = batch_one(&d, q, false);
        assert_eq!(a["files"], b["files"], "files differed for q={q}");
        assert_eq!(a["secs"], b["secs"], "secs differed for q={q}");
    }
}

#[test]
fn find_prefilter_matches_stem_changes() {
    let d = bundle();
    d.write("notes/stories.md", "---\ntitle: Fiction\n---\n\n# Archive\n\nShort stories from the backlog.\n");
    d.write("notes/story.md", "---\ntitle: Single\n---\n\n# Item\n\nOne story per sprint.\n");
    d.write("notes/policies.md", "---\ntitle: Governance\n---\n\n# Rules\n\nRetention policies apply globally.\n");
    d.write("notes/policy.md", "---\ntitle: Access\n---\n\n# Rule\n\nRead the access policy first.\n");
    for (q, want) in [
        ("story", "notes/stories.md"),
        ("stories", "notes/story.md"),
        ("policy", "notes/policies.md"),
        ("policies", "notes/policy.md"),
    ] {
        let out = okf(&d, &["find", q]);
        assert!(out.contains(want), "q={q} missed {want}: {out}");
        let a = batch_one(&d, q, true);
        let b = batch_one(&d, q, false);
        assert_eq!(a["files"], b["files"], "files differed for q={q}");
        assert_eq!(a["secs"], b["secs"], "secs differed for q={q}");
    }
}

#[test]
fn find_prefilter_matches_non_ascii_word() {
    let d = bundle();
    d.write("notes/vi.md", "---\ntitle: Triển khai\n---\n\n# Hướng dẫn\n\nCấu hình dịch vụ trước khi chạy.\n");
    let out = okf(&d, &["find", "triển", "khai"]);
    assert!(out.lines().next().unwrap().starts_with("notes/vi.md"), "{out}");
    let a = batch_one(&d, "triển khai", true);
    let b = batch_one(&d, "triển khai", false);
    assert_eq!(a["files"], b["files"]);
    assert_eq!(a["secs"], b["secs"]);
}

#[test]
fn find_prefilter_prints_no_match_line() {
    let d = bundle();
    let out = okf(&d, &["find", "zzzznonexistentterm"]);
    assert!(out.starts_with("No match for \"zzzznonexistentterm\" in "), "{out}");
    assert!(out.contains("Try other words, or: okf wake"), "{out}");
}

fn okf_env(d: &tempdir::Dir, args: &[&str], envs: &[(&str, &str)]) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_okf"));
    cmd.env_remove("OKF_CACHE_DIR").arg("--bundle").arg(&d.path).args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let o = cmd.output().unwrap();
    assert!(o.status.success(), "okf {:?} failed: {}", args, String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}

#[test]
fn cache_creates_okfcache_with_star_gitignore() {
    let d = bundle();
    let out = okf(&d, &["find", "rollback", "previous", "build"]);
    assert!(out.starts_with("runbooks/deploy.md#rollback"), "{out}");
    let gi = std::fs::read_to_string(d.path.join(".okfcache/.gitignore")).unwrap();
    assert_eq!(gi.trim(), "*");
    assert!(d.path.join(".okfcache/index.bin").is_file());
    // .okfcache must never show up in wake
    let wake_out = okf(&d, &["wake"]);
    assert!(!wake_out.contains(".okfcache"), "{wake_out}");
}

#[test]
fn cache_warm_matches_uncached_across_edits_adds_deletes() {
    let d = bundle();
    let uncached = okf_env(&d, &["find", "rollback", "previous", "build"], &[("OKF_CACHE", "off")]);
    let cold = okf(&d, &["find", "rollback", "previous", "build"]);
    let warm = okf(&d, &["find", "rollback", "previous", "build"]);
    assert_eq!(cold, uncached);
    assert_eq!(warm, uncached);

    // Add a new file
    d.write("notes/star.md", "---\ntitle: Quasar\n---\n\n# Beam\n\nQuasar beam energy.\n");
    let added_c = okf(&d, &["find", "quasar"]);
    let added_u = okf_env(&d, &["find", "quasar"], &[("OKF_CACHE", "off")]);
    assert_eq!(added_c, added_u);
    assert!(added_c.contains("notes/star.md"), "{added_c}");

    // Edit file in place (same byte length)
    d.write("notes/star.md", "---\ntitle: Pulsar\n---\n\n# Beam\n\nPulsar beam energy.\n");
    let edited_c = okf(&d, &["find", "pulsar"]);
    let edited_u = okf_env(&d, &["find", "pulsar"], &[("OKF_CACHE", "off")]);
    assert_eq!(edited_c, edited_u);
    assert!(edited_c.contains("notes/star.md"), "{edited_c}");
    let old_term = okf(&d, &["find", "quasar"]);
    assert!(old_term.starts_with("No match"), "{old_term}");

    // Delete file
    std::fs::remove_file(d.path.join("notes/star.md")).unwrap();
    let del_c = okf(&d, &["find", "pulsar"]);
    let del_u = okf_env(&d, &["find", "pulsar"], &[("OKF_CACHE", "off")]);
    assert_eq!(del_c, del_u);
    assert!(del_c.starts_with("No match"), "{del_c}");
}

#[test]
fn cache_corrupt_rebuilds_silently() {
    let d = bundle();
    let expected = okf(&d, &["find", "task-lifecycle"]);
    let cpath = d.path.join(".okfcache/index.bin");
    // Overwrite with garbage
    std::fs::write(&cpath, b"CORRUPTED_GARBAGE_BYTES").unwrap();
    let rebuilt = okf(&d, &["find", "task-lifecycle"]);
    assert_eq!(rebuilt, expected);
    // Truncate valid cache
    let bytes = std::fs::read(&cpath).unwrap();
    std::fs::write(&cpath, &bytes[..bytes.len() / 2]).unwrap();
    let rebuilt2 = okf(&d, &["find", "task-lifecycle"]);
    assert_eq!(rebuilt2, expected);
}

#[test]
fn cache_readonly_bundle_runs_uncached_silently() {
    use std::os::unix::fs::PermissionsExt;
    let d = bundle();
    let expected = okf_env(&d, &["find", "rollback", "previous", "build"], &[("OKF_CACHE", "off")]);
    // Make bundle root read-only so .okfcache cannot be created
    std::fs::set_permissions(&d.path, std::fs::Permissions::from_mode(0o555)).unwrap();
    let got = okf(&d, &["find", "rollback", "previous", "build"]);
    let wake_got = okf(&d, &["wake"]);
    // Restore permissions before assertions so tempdir cleanup always works
    std::fs::set_permissions(&d.path, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(got, expected);
    assert!(wake_got.contains("deploy.md"), "{wake_got}");
    assert!(!d.path.join(".okfcache").exists());
}

#[test]
fn cache_worktree_seeding_copies_from_main_worktree() {
    let root = tempdir::Dir::new();
    let main_repo = root.path.join("main");
    let wt_repo = root.path.join("wt");
    std::fs::create_dir_all(main_repo.join(".okf")).unwrap();
    std::fs::write(main_repo.join(".okf/index.md"), "# Main\n").unwrap();
    std::fs::write(
        main_repo.join(".okf/guide.md"),
        "---\ntitle: Worktree Guide\n---\n\n# Seeding\n\nSeeding works across worktrees.\n",
    )
    .unwrap();

    let git = |dir: &std::path::Path, args: &[&str]| {
        let o = Command::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(o.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&o.stderr));
    };
    git(&main_repo, &["init", "-q"]);
    git(&main_repo, &["config", "user.email", "t@t.local"]);
    git(&main_repo, &["config", "user.name", "Test"]);
    git(&main_repo, &["add", "."]);
    git(&main_repo, &["commit", "-q", "-m", "init"]);
    git(&main_repo, &["worktree", "add", "-q", wt_repo.to_str().unwrap(), "-b", "wt-branch"]);

    // Build cache in main worktree
    let o1 = Command::new(env!("CARGO_BIN_EXE_okf"))
        .env_remove("OKF_CACHE_DIR")
        .args(["--bundle", main_repo.join(".okf").to_str().unwrap(), "find", "seeding"])
        .output()
        .unwrap();
    assert!(o1.status.success());
    assert!(main_repo.join(".okf/.okfcache/index.bin").is_file());
    assert!(!wt_repo.join(".okf/.okfcache").exists());

    // Run in linked worktree: should seed from main and validate cleanly
    let o2 = Command::new(env!("CARGO_BIN_EXE_okf"))
        .env_remove("OKF_CACHE_DIR")
        .args(["--bundle", wt_repo.join(".okf").to_str().unwrap(), "find", "seeding"])
        .output()
        .unwrap();
    assert!(o2.status.success(), "{}", String::from_utf8_lossy(&o2.stderr));
    let out = String::from_utf8(o2.stdout).unwrap();
    assert!(out.contains("guide.md#seeding"), "{out}");
    assert!(wt_repo.join(".okf/.okfcache/index.bin").is_file());
}

#[test]
fn cache_spot_audit_detects_tampering_and_logs() {
    let d = bundle();
    let expected = okf(&d, &["find", "rollback", "previous", "build"]);
    let cpath = d.path.join(".okfcache/index.bin");
    let mut buf = std::fs::read(&cpath).unwrap();

    // Advance built_at_ns by +10 seconds so all files are outside the 2s racy window (warm path),
    // and corrupt the first doc's content_hash (stored right after rel + size + mtime + ctime + ino)
    // while updating the header payload checksum so header verification passes and spot_audit catches it!
    let built_at = i128::from_le_bytes(buf[36..52].try_into().unwrap());
    let new_built_at = built_at + 10_000_000_000;
    buf[36..52].copy_from_slice(&new_built_at.to_le_bytes());

    let stamps_off = u64::from_le_bytes(buf[72..80].try_into().unwrap()) as usize;
    let rel_len = u32::from_le_bytes(buf[stamps_off..stamps_off + 4].try_into().unwrap()) as usize;
    // After rel_len(4) + rel(rel_len) + size(8) + mtime(16) + ctime(16) + ino(8) = content_hash(8)
    let ch_off = stamps_off + 4 + rel_len + 8 + 16 + 16 + 8;
    buf[ch_off] ^= 0xFF;

    // Recompute payload xxh64 checksum over buf[20..]
    fn xxh64_local(data: &[u8]) -> u64 {
        const P1: u64 = 0x9E37_79B1_85EB_CA87;
        const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
        const P3: u64 = 0x1656_67B1_9E37_79F9;
        const P4: u64 = 0x85EB_CA77_C2B2_AE63;
        const P5: u64 = 0x27D4_EB2F_1656_67C5;
        let round = |acc: u64, inp: u64| acc.wrapping_add(inp.wrapping_mul(P2)).rotate_left(31).wrapping_mul(P1);
        let merge = |acc: u64, val: u64| (acc ^ round(0, val)).wrapping_mul(P1).wrapping_add(P4);
        let rd64 = |b: &[u8]| u64::from_le_bytes(b[..8].try_into().unwrap());
        let rd32 = |b: &[u8]| u32::from_le_bytes(b[..4].try_into().unwrap());
        let len = data.len();
        let mut i = 0;
        let mut h = if len >= 32 {
            let mut v1 = P1.wrapping_add(P2);
            let mut v2 = P2;
            let mut v3 = 0u64;
            let mut v4 = 0u64.wrapping_sub(P1);
            while i + 32 <= len {
                v1 = round(v1, rd64(&data[i..]));
                v2 = round(v2, rd64(&data[i + 8..]));
                v3 = round(v3, rd64(&data[i + 16..]));
                v4 = round(v4, rd64(&data[i + 24..]));
                i += 32;
            }
            let mut h = v1.rotate_left(1).wrapping_add(v2.rotate_left(7)).wrapping_add(v3.rotate_left(12)).wrapping_add(v4.rotate_left(18));
            h = merge(h, v1);
            h = merge(h, v2);
            h = merge(h, v3);
            merge(h, v4)
        } else {
            P5
        };
        h = h.wrapping_add(len as u64);
        while i + 8 <= len {
            h ^= round(0, rd64(&data[i..]));
            h = h.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
            i += 8;
        }
        if i + 4 <= len {
            h ^= (rd32(&data[i..]) as u64).wrapping_mul(P1);
            h = h.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
            i += 4;
        }
        while i < len {
            h ^= (data[i] as u64).wrapping_mul(P5);
            h = h.rotate_left(11).wrapping_mul(P1);
            i += 1;
        }
        h ^= h >> 33;
        h = h.wrapping_mul(P2);
        h ^= h >> 29;
        h = h.wrapping_mul(P3);
        h ^ (h >> 32)
    }
    let ck = xxh64_local(&buf[20..]);
    buf[12..20].copy_from_slice(&ck.to_le_bytes());
    std::fs::write(&cpath, &buf).unwrap();

    // Run find: 4 files total, 3 audited -> run up to 5 times to guarantee hitting index 0
    for _ in 0..5 {
        let got = okf(&d, &["find", "rollback", "previous", "build"]);
        assert_eq!(got, expected);
        if d.path.join(".okfcache/audit.log").is_file() {
            break;
        }
    }
    let audit = std::fs::read_to_string(d.path.join(".okfcache/audit.log")).unwrap();
    assert!(audit.contains("hash_mismatch"), "audit.log missing hash_mismatch: {audit}");
}

#[test]
fn find_diacritic_folding_matches_unmarked_vietnamese() {
    let d = tempdir::Dir::new();
    d.write("index.md", "# Index\n");
    d.write(
        "guide/cau-hinh.md",
        "---\ntitle: Cấu hình hệ thống\ndescription: Hướng dẫn cấu hình mạng nội bộ.\nstatus: stable\n---\n# Cấu hình\nChạy lệnh kiểm tra trạng thái kết nối.\n",
    );
    d.write(
        "guide/other.md",
        "---\ntitle: Giới thiệu\ndescription: Tổng quan hệ thống.\nstatus: stable\n---\n# Tổng quan\nTài liệu chung.\n",
    );
    let out_unmarked = okf(&d, &["find", "cau hinh he thong"]);
    assert!(out_unmarked.contains("guide/cau-hinh.md"), "unmarked query missed: {out_unmarked}");
    let out_marked = okf(&d, &["find", "cấu hình hệ thống"]);
    assert!(out_marked.contains("guide/cau-hinh.md"), "marked query missed: {out_marked}");
}

#[test]
fn find_exact_title_and_stem_ranks_first() {
    let d = tempdir::Dir::new();
    d.write("index.md", "# Index\n");
    d.write(
        "arch/router.md",
        "---\ntitle: Request Router\ndescription: Routes traffic.\nstatus: stable\n---\n# Overview\nHandles HTTP routing.\n",
    );
    d.write(
        "arch/overview.md",
        "---\ntitle: System Overview\ndescription: Request router overview and request router details.\nstatus: stable\n---\n# Request Router\nRequest router request router request router.\n",
    );
    let out = okf(&d, &["find", "Request Router"]);
    let first = out.lines().next().unwrap_or("");
    assert!(first.starts_with("arch/router.md"), "exact title should be #1, got: {first}");
}

#[test]
fn find_superseded_demoted_with_pointer() {
    let d = tempdir::Dir::new();
    d.write("index.md", "# Index\n");
    d.write(
        "decisions/old-auth.md",
        "---\ntype: Decision\ntitle: Auth tokens\nstatus: superseded\nsuperseded_by: /decisions/new-auth.md\n---\n# Auth\nUse legacy auth tokens.\n",
    );
    d.write(
        "decisions/new-auth.md",
        "---\ntype: Decision\ntitle: Auth tokens\nstatus: stable\n---\n# Auth\nUse signed JWT auth tokens.\n",
    );
    let out = okf(&d, &["find", "auth tokens"]);
    let p_new = out.find("decisions/new-auth.md").expect("new-auth missing");
    let p_old = out.find("decisions/old-auth.md").expect("old-auth missing");
    assert!(p_new < p_old, "new-auth should rank above superseded old-auth:\n{out}");
    assert!(out.contains("[superseded -> decisions/new-auth.md]"), "missing pointer:\n{out}");
}

#[test]
fn gate_catches_all_decision_edges_and_retired_names() {
    let d = tempdir::Dir::new();
    let okf_dir = d.path.join(".okf");
    std::fs::create_dir_all(okf_dir.join("decisions")).unwrap();
    std::fs::create_dir_all(d.path.join("src/auth")).unwrap();
    std::fs::create_dir_all(d.path.join("src/cache")).unwrap();
    std::fs::create_dir_all(d.path.join("src/ui")).unwrap();
    std::fs::create_dir_all(d.path.join("src/db")).unwrap();

    std::fs::write(d.path.join("src/auth/login.rs"), "fn f() { legacy_token_parse(); }\n").unwrap();
    std::fs::write(d.path.join("src/cache/store.rs"), "struct Store;\n").unwrap();
    std::fs::write(d.path.join("src/ui/view.rs"), "struct View;\n").unwrap();
    std::fs::write(d.path.join("src/db/pool.rs"), "struct Pool;\n").unwrap();

    std::fs::write(okf_dir.join("index.md"), "# Gate\n").unwrap();
    std::fs::write(
        okf_dir.join("log.md"),
        "# Update Log\n\n## 2026-11-20\n* **Removed**: retired `legacy_token_parse`\n",
    )
    .unwrap();
    std::fs::write(
        okf_dir.join("decisions/old-auth.md"),
        "---\ntype: Decision\ntitle: Old auth\nstatus: superseded\nsuperseded_by: /decisions/new-auth.md\napplies_to: [\"src/auth/**\"]\n---\n# Old\n",
    )
    .unwrap();
    std::fs::write(
        okf_dir.join("decisions/new-auth.md"),
        "---\ntype: Decision\ntitle: New auth\nstatus: stable\napplies_to: [\"src/auth/**\"]\n---\n# New\n",
    )
    .unwrap();
    std::fs::write(
        okf_dir.join("decisions/cache-a.md"),
        "---\ntype: Decision\ntitle: Cache A\ntags: [cache]\nstatus: stable\napplies_to: [\"src/cache/**\"]\n---\n# A\n",
    )
    .unwrap();
    std::fs::write(
        okf_dir.join("decisions/cache-b.md"),
        "---\ntype: Decision\ntitle: Cache B\ntags: [cache]\nstatus: stable\napplies_to: [\"src/cache/**\"]\n---\n# B\n",
    )
    .unwrap();
    std::fs::write(
        okf_dir.join("decisions/draft-ui.md"),
        "---\ntype: Decision\ntitle: Draft UI\nstatus: draft\napplies_to: [\"src/ui/**\"]\n---\n# Draft\n",
    )
    .unwrap();
    std::fs::write(
        okf_dir.join("decisions/stale-db.md"),
        "---\ntype: Decision\ntitle: Stale DB\nstatus: stable\nstale_after: 2025-01-01\napplies_to: [\"src/db/**\"]\n---\n# Stale\n",
    )
    .unwrap();
    std::fs::write(
        okf_dir.join("decisions/dead-glob.md"),
        "---\ntype: Decision\ntitle: Dead glob\nstatus: stable\napplies_to: [\"missing/**\"]\n---\n# Dead\n",
    )
    .unwrap();

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_okf"))
        .args([
            "--bundle",
            okf_dir.to_str().unwrap(),
            "gate",
            "--repo",
            d.path.to_str().unwrap(),
            "src/auth/login.rs",
            "src/cache/store.rs",
            "src/ui/view.rs",
            "src/db/pool.rs",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("WARNING superseded: decisions/old-auth.md"), "{s}");
    assert!(s.contains("WARNING conflict: 2 active decisions apply to src/cache/store.rs"), "{s}");
    assert!(s.contains("WARNING draft: decisions/draft-ui.md"), "{s}");
    assert!(s.contains("WARNING stale: decisions/stale-db.md"), "{s}");
    assert!(s.contains("WARNING unused-glob: decisions/dead-glob.md"), "{s}");
    assert!(s.contains("WARNING retired-name: `legacy_token_parse`"), "{s}");
}

#[test]
fn find_broadened_supersession_wording_points_to_replacement() {
    let d = tempdir::Dir::new();
    std::fs::create_dir_all(d.path.join("decisions")).unwrap();
    std::fs::write(
        d.path.join("decisions/old-one.md"),
        "---\ntype: Decision\ntitle: Legacy API keys\ndescription: Store API keys per profile.\nstatus: deprecated\n---\n> Superseded on 2026-11-17 by [New Accounts](/decisions/new-one.md).\n# Old\nLegacy API keys per profile.\n",
    )
    .unwrap();
    std::fs::write(
        d.path.join("decisions/old-two.md"),
        "---\ntype: Decision\ntitle: Python client\ndescription: Use Python for iTerm2.\nstatus: deprecated\n---\nReplaced by [Go client](/decisions/new-two.md).\n# Python\nPython for iTerm2.\n",
    )
    .unwrap();
    std::fs::write(
        d.path.join("decisions/new-one.md"),
        "---\ntype: Decision\ntitle: New Accounts\nstatus: stable\n---\n# New\nAccounts option.\n",
    )
    .unwrap();
    std::fs::write(
        d.path.join("decisions/new-two.md"),
        "---\ntype: Decision\ntitle: Go client\nstatus: stable\n---\n# Go\nNative Go client.\n",
    )
    .unwrap();

    let s1 = okf(&d, &["find", "Legacy API keys per profile"]);
    assert!(s1.contains("[superseded -> decisions/new-one.md]"), "{s1}");
    let s2 = okf(&d, &["find", "Python for iTerm2"]);
    assert!(s2.contains("[superseded -> decisions/new-two.md]"), "{s2}");
}

#[test]
fn find_multi_bundle_workspace_root() {
    let ws = tempdir::Dir::new();
    std::fs::create_dir_all(ws.path.join("svc-a/.okf/design")).unwrap();
    std::fs::create_dir_all(ws.path.join("svc-b/.okf/design")).unwrap();
    std::fs::write(
        ws.path.join("svc-a/.okf/design/auth.md"),
        "---\ntype: Design\ntitle: Auth gateway\n---\n# Auth\nJWT rotation in svc-a.\n",
    )
    .unwrap();
    std::fs::write(
        ws.path.join("svc-b/.okf/design/queue.md"),
        "---\ntype: Design\ntitle: Job queue\n---\n# Queue\nKafka consumer in svc-b.\n",
    )
    .unwrap();

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_okf"))
        .current_dir(&ws.path)
        .env("OKF_CACHE", "off")
        .args(["find", "Kafka consumer"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("[svc-b]") && s.contains("design/queue.md"), "{s}");
}

fn run_okf(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_okf")).args(args).output().unwrap()
}

fn templates_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("skills/okf/templates")
}

fn concept_ok() -> &'static str {
    "---\ntype: Reference\ntitle: Alpha\ndescription: First.\ntags: [x]\ngenerated: { by: human:t, at: \"2026-01-01T00:00:00Z\" }\n---\n\n# Alpha\n"
}

#[test]
fn validate_conformant_bundle_passes() {
    let d = tempdir::Dir::new();
    d.write("index.md", "---\nokf_version: '0.2'\n---\n\n# Demo\n\n* [Alpha](alpha.md) - first.\n");
    d.write("alpha.md", concept_ok());
    d.write("log.md", "# Update Log\n\n## 2026-01-01\n* **Creation**: alpha.\n");
    let out = run_okf(&["validate", d.path.to_str().unwrap()]);
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{s}");
    assert!(s.contains("✓ conformant — no issues"), "{s}");
}

#[test]
fn validate_strict_turns_a_warning_into_a_failure() {
    let d = tempdir::Dir::new();
    d.write("alpha.md", "---\ntype: Reference\n---\n\n# Alpha\n");
    let path = d.path.to_str().unwrap();
    assert!(run_okf(&["validate", path]).status.success());
    let strict = run_okf(&["validate", path, "--strict"]);
    assert_eq!(strict.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&strict.stdout).contains("recommended field `title` is absent"));
}

#[test]
fn validate_missing_frontmatter_is_an_error() {
    let d = tempdir::Dir::new();
    d.write("alpha.md", "# no frontmatter\n");
    let out = run_okf(&["validate", d.path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("§11.1"));
}

#[test]
fn validate_json_report_has_the_python_shape() {
    let d = tempdir::Dir::new();
    d.write("alpha.md", concept_ok());
    let out = run_okf(&["validate", d.path.to_str().unwrap(), "--json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["conformant"], true);
    assert_eq!(v["passed"], true);
    assert_eq!(v["counts"]["concepts"], 1);
    assert!(v["migrated"].as_array().unwrap().is_empty());
}

#[test]
fn validate_migrate_rewrites_v01_constructs_in_place() {
    let d = tempdir::Dir::new();
    d.write("c.md", "---\ntype: Reference\ntitle: t\ndescription: d\ntags: [x]\ntimestamp: \"2026-01-01T00:00:00Z\"\n---\n\nBody.\n\n# Citations\n\n[Src](https://example.org/x)\n");
    let out = run_okf(&["validate", d.path.to_str().unwrap(), "--migrate"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    let text = std::fs::read_to_string(d.path.join("c.md")).unwrap();
    assert!(text.contains("generated:\n  by: process:okf-migrate\n  at: \"2026-01-01T00:00:00Z\""), "{text}");
    assert!(text.contains("sources:\n  - resource: \"https://example.org/x\"\n    title: \"Src\"\n"), "{text}");
    assert!(!text.contains("# Citations"), "{text}");
}

#[test]
fn init_renders_the_scaffold_from_the_templates_folder() {
    let d = tempdir::Dir::new();
    let target = d.path.join("my-bundle");
    let out = run_okf(&["init", target.to_str().unwrap(), "--templates", templates_dir().to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let index = std::fs::read_to_string(target.join("index.md")).unwrap();
    assert!(index.contains("\n# My Bundle\n"), "{index}");
    let concept = std::fs::read_to_string(target.join("getting-started.md")).unwrap();
    assert!(concept.contains("title: Getting started — My Bundle\n"), "{concept}");
    let v = run_okf(&["validate", target.to_str().unwrap(), "--strict"]);
    assert!(v.status.success(), "{}", String::from_utf8_lossy(&v.stdout));
}

#[test]
fn init_writes_the_edited_template_text() {
    let d = tempdir::Dir::new();
    let tpl = d.path.join("tpl");
    for name in ["init/index.md", "init/log.md", "init/getting-started.md"] {
        std::fs::create_dir_all(tpl.join("init")).unwrap();
        std::fs::copy(templates_dir().join(name), tpl.join(name)).unwrap();
    }
    let edited = std::fs::read_to_string(tpl.join("init/index.md")).unwrap().replace("starting point for this bundle.", "EDITED LINE.");
    std::fs::write(tpl.join("init/index.md"), edited).unwrap();
    let target = d.path.join("b");
    let out = run_okf(&["init", target.to_str().unwrap(), "--templates", tpl.to_str().unwrap()]);
    assert!(out.status.success());
    assert!(std::fs::read_to_string(target.join("index.md")).unwrap().contains("EDITED LINE."));
}

#[test]
fn init_names_a_missing_templates_folder_and_exits_non_zero() {
    let d = tempdir::Dir::new();
    let missing = d.path.join("nope");
    let out = run_okf(&["init", d.path.join("b").to_str().unwrap(), "--templates", missing.to_str().unwrap()]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains(missing.to_str().unwrap()));
}

#[test]
fn template_prints_one_file_byte_for_byte() {
    let out = run_okf(&["template", "concept", "--templates", templates_dir().to_str().unwrap()]);
    assert!(out.status.success());
    assert_eq!(out.stdout, std::fs::read(templates_dir().join("concept.md")).unwrap());
}

#[test]
fn validate_log_order_warns_and_fixes_like_hub() {
    let d = tempdir::Dir::new();
    d.write("index.md", "---\nokf_version: '0.2'\n---\n\n# Demo\n\n* [Alpha](alpha.md) - first.\n");
    d.write("alpha.md", concept_ok());
    d.write(
        "log.md",
        "# Update Log\n\n## 2026-01-01\n* a\n\n## 2026-01-02\n* b1\n\n## 2026-01-02\n* b2\n",
    );
    let path = d.path.to_str().unwrap();
    let out = run_okf(&["validate", path, "--strict", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let warnings: Vec<&str> = v["warnings"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(warnings.iter().any(|w| w.contains("date `2026-01-02` comes after older date `2026-01-01`")), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.contains("date heading `2026-01-02` appears more than once")), "{warnings:?}");
    assert!(v["log_reordered"].as_array().unwrap().is_empty());
    assert!(v["log_refused"].as_array().unwrap().is_empty());

    let fix = run_okf(&["validate", path, "--fix-log-order", "--strict", "--json"]);
    assert!(fix.status.success(), "{}", String::from_utf8_lossy(&fix.stdout));
    let fv: serde_json::Value = serde_json::from_slice(&fix.stdout).unwrap();
    assert_eq!(fv["log_reordered"], serde_json::json!(["log.md"]));
    assert_eq!(fv["log_refused"], serde_json::json!([]));
    let fixed = std::fs::read_to_string(d.path.join("log.md")).unwrap();
    // Oldest-first log: lower duplicate (* b2) merges on top of earlier (* b1), with \n\n spacing.
    assert_eq!(fixed, "# Update Log\n\n## 2026-01-02\n* b2\n* b1\n\n## 2026-01-01\n* a\n");

    // Re-running on an already-ordered log leaves it untouched.
    let fix2 = run_okf(&["validate", path, "--fix-log-order", "--json"]);
    assert!(fix2.status.success());
    let fv2: serde_json::Value = serde_json::from_slice(&fix2.stdout).unwrap();
    assert_eq!(fv2["log_reordered"], serde_json::json!([]));
}

#[test]
fn validate_fix_log_order_refuses_fenced_code_block_and_non_iso() {
    let d = tempdir::Dir::new();
    let fenced = "# Update Log\n\n## 2026-01-01\n* a\n```md\n## 2026-01-03\ninside fence\n```\n\n## 2026-01-02\n* b\n";
    d.write("log.md", fenced);
    let path = d.path.to_str().unwrap();
    let out = run_okf(&["validate", path, "--fix-log-order", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["log_reordered"], serde_json::json!([]));
    assert_eq!(v["log_refused"], serde_json::json!(["log.md: contains a fenced code block"]));
    assert_eq!(std::fs::read_to_string(d.path.join("log.md")).unwrap(), fenced);

    let plain = run_okf(&["validate", path, "--fix-log-order"]);
    let s = String::from_utf8_lossy(&plain.stdout);
    assert!(s.contains("not reordered") && s.contains("contains a fenced code block — fix it by hand"), "{s}");

    d.write("log.md", "# Update Log\n\n## Yesterday\n* x\n");
    let out2 = run_okf(&["validate", path, "--fix-log-order", "--json"]);
    let v2: serde_json::Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(v2["log_refused"], serde_json::json!(["log.md: heading `Yesterday` is not an ISO date"]));
}

#[test]
fn validate_yaml11_parity_bool_tag_bigint_and_quoted_ls() {
    let d = tempdir::Dir::new();
    d.write(
        "alpha.md",
        "---\ntype: Reference\ntitle: \"A\u{2028}B\u{2029}C\u{0085}D\"\ndescription: desc\ntags: [x]\ngenerated: { by: human:t, at: \"2026-01-01T00:00:00Z\" }\nflag: !!bool true\nbig: 1234567890123456789012345678901234567890\n---\n\n# Alpha\n",
    );
    let out = run_okf(&["validate", d.path.to_str().unwrap(), "--strict", "--json"]);
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{s}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["conformant"], true);
    assert_eq!(v["passed"], true);
}

#[test]
fn validate_skips_unreadable_subdir_and_accepts_negative_max_warnings() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempdir::Dir::new();
    d.write("alpha.md", concept_ok());
    let locked = d.path.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let out = run_okf(&["validate", d.path.to_str().unwrap(), "--strict"]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    // --max-warnings -1 is accepted and fails even with 0 warnings
    let neg = run_okf(&["validate", d.path.to_str().unwrap(), "--max-warnings", "-1"]);
    assert_eq!(neg.status.code(), Some(1), "{}", String::from_utf8_lossy(&neg.stderr));
}

#[test]
fn validate_and_init_refuse_symlinks_escaping_bundle() {
    use std::os::unix::fs::symlink;
    let d = tempdir::Dir::new();
    let outside_dir = d.path.join("outside");
    let bundle_dir = d.path.join("bundle");
    std::fs::create_dir_all(&outside_dir).unwrap();
    std::fs::create_dir_all(&bundle_dir).unwrap();

    let ext_log = outside_dir.join("shared-log.md");
    let orig_log = "# Update Log\n\n## 2026-01-01\n* a\n\n## 2026-01-02\n* b\n";
    std::fs::write(&ext_log, orig_log).unwrap();
    symlink(&ext_log, bundle_dir.join("log.md")).unwrap();

    let ext_v01 = outside_dir.join("v01.md");
    let orig_v01 = "---\ntype: Reference\ntitle: t\ndescription: d\ntags: [x]\ntimestamp: \"2026-01-01T00:00:00Z\"\n---\n\nBody.\n";
    std::fs::write(&ext_v01, orig_v01).unwrap();
    symlink(&ext_v01, bundle_dir.join("v01.md")).unwrap();

    let out = run_okf(&["validate", bundle_dir.to_str().unwrap(), "--migrate", "--fix-log-order", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["log_reordered"], serde_json::json!([]));
    assert_eq!(v["log_refused"], serde_json::json!(["log.md: symlink points outside bundle"]));
    assert_eq!(v["migrated"], serde_json::json!([]));
    assert_eq!(std::fs::read_to_string(&ext_log).unwrap(), orig_log);
    assert_eq!(std::fs::read_to_string(&ext_v01).unwrap(), orig_v01);

    let init_out = run_okf(&[
        "init",
        bundle_dir.to_str().unwrap(),
        "--force",
        "--templates",
        templates_dir().to_str().unwrap(),
    ]);
    assert_eq!(init_out.status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(&ext_log).unwrap(), orig_log);
}

#[test]
fn init_escapes_control_chars_in_title_to_valid_yaml() {
    let d = tempdir::Dir::new();
    let target = d.path.join("ctrl");
    let out = run_okf(&[
        "init",
        target.to_str().unwrap(),
        "--templates",
        templates_dir().to_str().unwrap(),
        "--title",
        "Line1\nLine2\tTab",
    ]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v = run_okf(&["validate", target.to_str().unwrap(), "--strict", "--json"]);
    assert!(v.status.success(), "{}", String::from_utf8_lossy(&v.stdout));
}

#[test]
fn spec_paginates_with_part_and_guide_resolves_all_topics() {
    let spec_full = run_okf(&["spec"]);
    assert!(spec_full.status.success());
    assert!(spec_full.stdout.len() > 30_000);

    let spec1 = run_okf(&["spec", "--part", "1"]);
    assert!(spec1.status.success());
    let s1 = String::from_utf8_lossy(&spec1.stdout);
    assert!(s1.contains("Part 1 of "), "{s1}");

    let sec = run_okf(&["spec", "--section", "4.1"]);
    assert!(sec.status.success());
    let ss = String::from_utf8_lossy(&sec.stdout);
    assert!(ss.starts_with("### 4.1 Frontmatter") && !ss.contains("Part 1 of "));

    for topic in [
        "rules",
        "timelines",
        "trust",
        "produce",
        "maintain",
        "consume",
        "validate",
        "migrate",
        "repairing log order",
        "templates",
        "exit codes",
    ] {
        let g = run_okf(&["guide", topic]);
        assert!(g.status.success(), "topic {topic}: {}", String::from_utf8_lossy(&g.stderr));
    }
}

#[test]
fn hooks_session_start_unreadable_index_and_no_step_aside() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    let d = tempdir::Dir::new();
    std::fs::create_dir_all(d.path.join(".git")).unwrap();
    std::fs::create_dir_all(d.path.join(".okf")).unwrap();
    std::fs::create_dir_all(d.path.join(".claude/hooks")).unwrap();
    std::fs::write(d.path.join(".claude/hooks/okf-docs.sh"), "#!/bin/sh\n").unwrap();
    let idx = d.path.join(".okf/index.md");
    std::fs::write(&idx, "# Index\n").unwrap();
    std::fs::set_permissions(&idx, std::fs::Permissions::from_mode(0o000)).unwrap();

    let payload = format!("{{\"cwd\":\"{}\"}}", d.path.display());
    let run_ss = |extra: &[&str]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_okf"))
            .env_remove("CLAUDE_PROJECT_DIR")
            .arg("hook")
            .arg("session-start")
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.as_mut().unwrap().write_all(payload.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    };

    // Default steps aside because .claude/hooks/okf-docs.sh exists.
    let skipped = run_ss(&[]);
    assert!(skipped.status.success());
    assert!(skipped.stdout.is_empty());

    // --no-step-aside runs and emits pointer despite unreadable index.md.
    let out = run_ss(&["--no-step-aside"]);
    std::fs::set_permissions(&idx, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("<okf_docs>") && s.contains("--- ") && s.contains("index.md ---") && s.contains("</okf_docs>"), "{s}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot read"), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn hooks_stop_sanitizes_path_traversal_and_matches_malformed_transcript() {
    use std::io::Write;
    use std::process::Stdio;
    let d = tempdir::Dir::new();
    let tmp = d.path.join("tmp/sub");
    std::fs::create_dir_all(&tmp).unwrap();

    let run_stop = |payload: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_okf"))
            .env("TMPDIR", &tmp)
            .env_remove("CLAUDE_PROJECT_DIR")
            .args(["hook", "stop"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.as_mut().unwrap().write_all(payload.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    };

    let trav = format!("{{\"session_id\":\"../../escaped\",\"transcript_path\":\"/nope\",\"cwd\":\"{}\"}}", d.path.display());
    let out = run_stop(&trav);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!d.path.join("escaped").exists());

    // Malformed transcript (null tool_use_id / string message) aborts like jq -> empty stdout, exit 0.
    let repo = d.path.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join(".okf")).unwrap();
    let tx = d.path.join("tx.jsonl");
    std::fs::write(
        &tx,
        "{\"type\":\"assistant\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":\"not-an-object\"}\n",
    )
    .unwrap();
    let payload = format!(
        "{{\"session_id\":\"s1\",\"transcript_path\":\"{}\",\"cwd\":\"{}\"}}",
        tx.display(),
        repo.display()
    );
    let out2 = run_stop(&payload);
    assert!(out2.status.success());
    assert!(out2.stdout.is_empty(), "{}", String::from_utf8_lossy(&out2.stdout));
}

#[test]
fn bundle_find_reads_bom_frontmatter() {
    let d = tempdir::Dir::new();
    d.write("index.md", "---\nokf_version: '0.2'\n---\n\n# Demo\n");
    d.write(
        "bom.md",
        "\u{feff}---\ntype: Reference\ntitle: Bom Title\ndescription: Unique zebras description.\ntags: [bom]\n---\n\n# Heading In Body\n\nBody text.\n",
    );
    let out = okf_env(&d, &["find", "zebras"], &[("OKF_CACHE", "off")]);
    assert!(out.contains("Bom Title"), "{out}");
}
