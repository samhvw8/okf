use okf::bundle::{load, strip_generated_blocks};
use okf::search::{Index, rrf_fuse};
use okf::validate::split_frontmatter;
use okf::yaml11::safe_load;
use okf::{LoadOpts, LoadedCache};

#[test]
fn public_library_search_cache_yaml_and_rrf() {
    let dir = std::env::temp_dir().join(format!("okf-lib-api-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bricks")).unwrap();

    std::fs::write(
        dir.join("index.md"),
        "---\nokf_version: '0.3'\n---\n\n# Test\n\n* [bricks/](bricks/index.md)\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("bricks/feedback-delay.md"),
        "---\ntype: Brick\ntitle: Feedback delay destabilises control\ndescription: Delayed feedback causes oscillation.\nfields: [systems-thinking]\n---\n\n# Signature\nInput: control action.\n\n<!-- related:begin (generated) -->\n- Old generated line\n<!-- related:end -->\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("bricks/buffer-stock.md"),
        "---\ntype: Brick\ntitle: Buffer stock absorbs transient spikes\ndescription: Capacity smooths arrival bursts.\nfields: [operations]\n---\n\n# Signature\nInput: variable inflows.\n",
    )
    .unwrap();

    let b = load(&dir).unwrap();
    assert_eq!(b.docs.len(), 3);

    let brick_raw = std::fs::read_to_string(dir.join("bricks/feedback-delay.md")).unwrap();
    let (fm, body) = split_frontmatter(&brick_raw);
    let parsed = safe_load(fm.as_deref().unwrap()).unwrap();
    assert!(parsed.get("title").is_some());
    let cleaned = strip_generated_blocks(&body);
    assert!(cleaned.contains("Input: control action."));
    assert!(!cleaned.contains("Old generated line"));

    let idx = Index::build(&b, false, None);
    let (uncached_hits, _) = idx.search_files_fuzzy(&b, "feedbak delay", 5);
    assert!(!uncached_hits.is_empty());
    assert_eq!(uncached_hits[0].rel, "bricks/feedback-delay.md");

    let cache = LoadedCache::open_or_build(
        &dir,
        LoadOpts {
            ignore: true,
            count_ignored: false,
        },
        false,
    )
    .unwrap();
    let (cached_hits, approx) = cache.search_files_fuzzy("feedbak delay", 5);
    assert!(!cached_hits.is_empty());
    assert_eq!(cached_hits[0].rel, "bricks/feedback-delay.md");
    assert!(!approx.is_empty());

    let fused = rrf_fuse(
        &[("bricks/feedback-delay.md", 0.9f32)],
        &[("bricks/feedback-delay.md", 8.5f32), ("bricks/buffer-stock.md", 2.0)],
        60.0,
        2,
    );
    assert_eq!(fused[0].0, "bricks/feedback-delay.md");

    let _ = std::fs::remove_dir_all(&dir);
}
