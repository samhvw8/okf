use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("okf-usage-test-{}-{}-{tag}", std::process::id(), id));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self { path: p }
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.path.join(rel);
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).unwrap();
        }
        fs::write(p, content).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Restore writable perms if a read-only test tightened them.
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o755));
        let cache = self.path.join(".okfcache");
        if cache.exists() {
            let _ = fs::set_permissions(&cache, fs::Permissions::from_mode(0o755));
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn okf_cmd(bundle: &Path, args: &[&str], envs: &[(&str, &str)]) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_okf"));
    cmd.env_remove("OKF_CACHE_DIR")
        .env_remove("OKF_CACHE")
        .env_remove("OKF_NO_USAGE")
        .arg("--bundle")
        .arg(bundle)
        .args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn make_topic_bundle(tag: &str) -> TempDir {
    let d = TempDir::new(tag);
    d.write(
        "index.md",
        "# App\n\n* [Auth](auth.md) - Auth.\n* [Sessions](sessions.md) - Sessions.\n* [Billing](billing.md) - Billing.\n* [Invoices](invoices.md) - Invoices.\n* [Cache](cache.md) - Cache.\n* [Queue](queue.md) - Queue.\n",
    );
    d.write(
        "auth.md",
        "---\ntitle: Authentication tokens\ndescription: OAuth login flow and shared service config flags.\ntags: [auth, oauth]\n---\n\n# Overview\n\nValidates bearer tokens and reads the shared service config file.\n",
    );
    d.write(
        "sessions.md",
        "---\ntitle: Session store\ndescription: Redis session cookies and refresh rotation.\ntags: [sessions, cookies]\n---\n\n# Storage\n\nStores opaque session identifiers and rotates refresh tokens.\n",
    );
    d.write(
        "billing.md",
        "---\ntitle: Billing engine\ndescription: Subscription billing plans, pricing tiers, and billing config.\ntags: [billing, pricing]\n---\n\n# Plans\n\nComputes monthly subscription charges and billing config thresholds.\n",
    );
    d.write(
        "invoices.md",
        "---\ntitle: Invoice PDFs\ndescription: Line-item rounding and tax totals on customer statements.\ntags: [invoices, tax]\n---\n\n# Rounding\n\nRounds line items half-up before summing invoice tax totals.\n",
    );
    d.write(
        "cache.md",
        "---\ntitle: Edge cache\ndescription: LRU eviction and stale-while-revalidate headers.\ntags: [cache, edge]\n---\n\n# Eviction\n\nRevalidates hot responses asynchronously with bounded memory.\n",
    );
    d.write(
        "queue.md",
        "---\ntitle: Background queue\ndescription: Job retries, dead-letter queues, and backoff config.\ntags: [queue, jobs]\n---\n\n# Retries\n\nApplies exponential backoff and shared service config limits.\n",
    );
    d
}

fn top_find_path(bundle: &Path, query: &[&str], envs: &[(&str, &str)]) -> Vec<String> {
    let mut args = vec!["find", "--json"];
    args.extend_from_slice(query);
    let o = okf_cmd(bundle, &args, envs);
    assert!(o.status.success(), "find failed: {}", String::from_utf8_lossy(&o.stderr));
    let v: Vec<serde_json::Value> = serde_json::from_slice(&o.stdout).unwrap();
    let mut files = Vec::new();
    for item in v {
        let p = item["path"].as_str().unwrap().to_string();
        if !files.contains(&p) {
            files.push(p);
        }
    }
    files
}

#[test]
fn ring_compaction_keeps_usage_log_strictly_under_16kb_and_gitignored() {
    let d = make_topic_bundle("ring-compact");
    for i in 0..350 {
        let target = match i % 4 {
            0 => "auth.md",
            1 => "billing.md",
            2 => "cache.md",
            _ => "queue.md",
        };
        let o = okf_cmd(&d.path, &["show", target], &[]);
        assert!(o.status.success(), "show {i} failed: {}", String::from_utf8_lossy(&o.stderr));
    }
    let log_path = d.path.join(".okfcache/usage.log");
    let gi_path = d.path.join(".okfcache/.gitignore");
    assert!(log_path.is_file(), "usage.log should exist");
    assert_eq!(fs::read_to_string(&gi_path).unwrap().trim(), "*", ".okfcache/.gitignore must ignore all files");

    let meta = fs::metadata(&log_path).unwrap();
    assert!(
        meta.len() < 16 * 1024,
        "usage.log must stay strictly < 16 KB, got {} bytes",
        meta.len()
    );
    assert!(meta.len() > 1000, "usage.log should retain recent history, got {} bytes", meta.len());
    // Every retained line must be complete and parseable: `<unix_secs>\t<rel>`.
    let text = fs::read_to_string(&log_path).unwrap();
    for line in text.lines() {
        let mut parts = line.split('\t');
        assert!(parts.next().unwrap().parse::<u64>().is_ok(), "bad ts in line: {line:?}");
        assert!(parts.next().is_some(), "missing rel in line: {line:?}");
    }
    // Newest entry (i=349 -> 349 % 4 == 1 -> billing.md) must be on the final line.
    assert!(text.lines().last().unwrap().ends_with("\tbilling.md"));
}

#[test]
fn okf_no_usage_bypasses_read_and_write_completely() {
    let d = make_topic_bundle("opt-out");
    // 1. Write bypass: OKF_NO_USAGE=1 must not create usage.log.
    let o = okf_cmd(&d.path, &["show", "queue.md"], &[("OKF_NO_USAGE", "1")]);
    assert!(o.status.success());
    assert!(
        !d.path.join(".okfcache/usage.log").exists(),
        "OKF_NO_USAGE=1 must not create usage.log"
    );

    // 2. Read bypass: record heavy usage on queue.md, verify OKF_NO_USAGE=1 ignores it.
    let base_order = top_find_path(&d.path, &["shared", "service", "config"], &[]);
    for _ in 0..8 {
        let o = okf_cmd(&d.path, &["show", "queue.md"], &[]);
        assert!(o.status.success());
    }
    assert!(d.path.join(".okfcache/usage.log").is_file());
    let opt_out_order = top_find_path(
        &d.path,
        &["shared", "service", "config"],
        &[("OKF_NO_USAGE", "1")],
    );
    assert_eq!(base_order, opt_out_order, "OKF_NO_USAGE=1 must match no-usage ranking exactly");

    let with_usage_order = top_find_path(&d.path, &["shared", "service", "config"], &[]);
    assert_eq!(with_usage_order[0], "queue.md", "usage prior should lift recently shown queue.md on tied query");
}

#[test]
fn read_only_cache_folder_falls_back_silently_on_show_and_find() {
    let d = make_topic_bundle("readonly");
    let cache_dir = d.path.join(".okfcache");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::set_permissions(&cache_dir, fs::Permissions::from_mode(0o555)).unwrap();

    let show = okf_cmd(&d.path, &["show", "auth.md"], &[]);
    assert!(
        show.status.success(),
        "okf show must succeed silently when .okfcache is read-only: {}",
        String::from_utf8_lossy(&show.stderr)
    );
    assert!(String::from_utf8_lossy(&show.stdout).contains("Validates bearer tokens"));

    let find = okf_cmd(&d.path, &["find", "billing"], &[]);
    assert!(
        find.status.success(),
        "okf find must succeed when .okfcache is read-only: {}",
        String::from_utf8_lossy(&find.stderr)
    );
    assert!(String::from_utf8_lossy(&find.stdout).contains("billing.md"));

    // Restore permissions explicitly before drop.
    fs::set_permissions(&cache_dir, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn cold_topic_switch_guard_holds_across_repeated_access_counts_and_both_paths() {
    let d = make_topic_bundle("cold-topic");
    // Property-style sweep: repeatedly hammer auth.md (1, 5, 20, 50, 100 total opens)
    // and verify exact/topic queries on billing.md ALWAYS rank billing.md #1 in both
    // LoadedCache (OKF_CACHE=on) and Index (OKF_CACHE=off).
    let mut opens = 0usize;
    for target_opens in [1usize, 5, 20, 50, 100] {
        while opens < target_opens {
            let o = okf_cmd(&d.path, &["show", "auth.md"], &[]);
            assert!(o.status.success());
            opens += 1;
        }
        for cache_mode in ["on", "off"] {
            let envs = [("OKF_CACHE", cache_mode)];
            let r_exact = top_find_path(&d.path, &["billing"], &envs);
            assert_eq!(
                r_exact.first().map(String::as_str),
                Some("billing.md"),
                "cold-topic failure on 'billing' after {opens} auth opens (cache={cache_mode}): {r_exact:?}"
            );
            let r_shared = top_find_path(&d.path, &["billing", "config"], &envs);
            assert_eq!(
                r_shared.first().map(String::as_str),
                Some("billing.md"),
                "cold-topic failure on 'billing config' after {opens} auth opens (cache={cache_mode}): {r_shared:?}"
            );
            let r_phrase = top_find_path(&d.path, &["subscription charges"], &envs);
            assert_eq!(
                r_phrase.first().map(String::as_str),
                Some("billing.md"),
                "cold-topic failure on phrase after {opens} auth opens (cache={cache_mode}): {r_phrase:?}"
            );
        }
    }
}

#[test]
fn loaded_cache_and_index_have_exact_parity_across_queries_with_active_usage_log() {
    let d = make_topic_bundle("parity");
    // Populate multi-target co-access + sequential usage history.
    assert!(okf_cmd(&d.path, &["show", "billing.md", "invoices.md"], &[]).status.success());
    assert!(okf_cmd(&d.path, &["show", "auth.md", "sessions.md"], &[]).status.success());
    assert!(okf_cmd(&d.path, &["show", "queue.md"], &[]).status.success());
    assert!(okf_cmd(&d.path, &["show", "cache.md", "queue.md"], &[]).status.success());

    let queries: &[&[&str]] = &[
        &["billing"],
        &["shared", "service", "config"],
        &["bearer tokens"],
        &["check the config limits and retries we talked about"],
        &["can you verify the thing from earlier please"],
        &["--query", "+config -auth"],
        &["--query", "\"bearer tokens\""],
        &["--query", "billing^3 config"],
        &["nonexistent_xyzzy_token"],
    ];

    for q in queries {
        let cached = top_find_path(&d.path, q, &[("OKF_CACHE", "on")]);
        let uncached = top_find_path(&d.path, q, &[("OKF_CACHE", "off")]);
        assert_eq!(
            cached, uncached,
            "LoadedCache vs Index parity mismatch for query {q:?}:\n  cached={cached:?}\n  uncached={uncached:?}"
        );
    }
}

#[test]
fn prompt_hook_silence_stays_above_95pct_with_active_usage_log() {
    let ws = TempDir::new("hook-silence");
    let bdir = ws.path.join(".okf");
    fs::create_dir_all(&bdir).unwrap();
    fs::create_dir_all(ws.path.join(".git")).unwrap();
    let src = make_topic_bundle("hook-src");
    for name in ["index.md", "auth.md", "sessions.md", "billing.md", "invoices.md", "cache.md", "queue.md"] {
        fs::copy(src.path.join(name), bdir.join(name)).unwrap();
    }
    // Heavily populate usage.log in this bundle.
    for target in ["auth.md", "sessions.md", "billing.md", "queue.md", "auth.md"] {
        assert!(okf_cmd(&bdir, &["show", target], &[]).status.success());
    }

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/non_okf_prompts.txt");
    let prompts: Vec<String> = fs::read_to_string(fixture)
        .unwrap()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    assert!(prompts.len() >= 100);

    let state = TempDir::new("hook-silence-state");
    let mut fired = Vec::new();
    for (i, p) in prompts.iter().enumerate() {
        let payload = serde_json::json!({
            "cwd": ws.path.to_string_lossy(),
            "prompt": p,
            "session_id": format!("usage-silence-{i}"),
        })
        .to_string();
        let mut child = Command::new(env!("CARGO_BIN_EXE_okf"))
            .env_remove("OKF_CACHE_DIR")
            .env_remove("OKF_NO_USAGE")
            .env("OKF_HOOK_STATE_DIR", &state.path)
            .args(["hook", "prompt"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child.stdin.as_mut().unwrap().write_all(payload.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        if !String::from_utf8_lossy(&out.stdout).trim().is_empty() {
            fired.push(p.clone());
        }
    }
    let silence = 1.0 - (fired.len() as f64 / prompts.len() as f64);
    assert!(
        silence >= 0.95,
        "prompt hook silence with active usage.log dropped to {silence:.3} (< 0.95); fired on: {fired:?}"
    );
}
