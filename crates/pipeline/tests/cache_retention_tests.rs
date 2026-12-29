#![allow(clippy::expect_used)]

//! Composable regression tests for bounded pipeline stage cache retention (Task 018).

use std::fs;
use std::path::PathBuf;

use ruhmanga_pipeline::{
    PipelineStage, PipelineStageCache, StageCacheRetentionPolicy, StageStatus,
};

fn make_temp_root(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "ruhmanga_cache_retention_{tag}_{}_{nanos}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mk temp");
    dir
}

fn write_generation(dir: &PathBuf, payload_len: usize) {
    fs::create_dir_all(dir).expect("mk gen");
    fs::write(dir.join("result.json"), vec![b'x'; payload_len]).expect("write payload");
}

#[test]
fn stage_cache_evicts_oldest_entries_and_never_touches_unrelated_dirs() {
    let root = make_temp_root("budget");
    let cache_root = root.join("cache");
    let unrelated = cache_root.join("unrelated_project_data");
    fs::create_dir_all(&unrelated).expect("mk unrelated");
    fs::write(unrelated.join("keep.txt"), b"user data").expect("write unrelated");

    // Small budget so only a subset of entries can remain.
    let cache = PipelineStageCache::with_retention(
        cache_root.clone(),
        StageCacheRetentionPolicy {
            max_total_bytes: 1400,
            max_age_days: 30,
        },
    );

    let fp = "source-fingerprint-a";
    for idx in 0..6u8 {
        let key = format!("key-{idx:02}");
        let src = root.join(format!("gen-{idx:02}"));
        write_generation(&src, 400);
        cache
            .store_from_generation(
                PipelineStage::Detect,
                &key,
                fp,
                StageStatus::Completed,
                0,
                None,
                None,
                None,
                &src,
            )
            .expect("store gen");
    }

    let total = cache.total_size_bytes();
    assert!(
        total <= 1400,
        "cache total {total} must stay within 1400-byte budget"
    );
    // Newest entry must survive (protected during its own store).
    assert!(
        cache
            .lookup_verified(PipelineStage::Detect, "key-05", fp)
            .expect("lookup")
            .is_some(),
        "newest cache entry must be retained"
    );
    // Oldest entry must have been evicted.
    assert!(
        cache
            .lookup_verified(PipelineStage::Detect, "key-00", fp)
            .expect("lookup")
            .is_none(),
        "oldest cache entry must be evicted first"
    );
    // Unrelated directory/file under the cache root is never removed by retention pruning.
    assert!(unrelated.join("keep.txt").is_file());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn stage_cache_expires_entries_older_than_max_age() {
    let root = make_temp_root("age");
    let cache_root = root.join("cache");
    let cache = PipelineStageCache::with_retention(
        cache_root.clone(),
        StageCacheRetentionPolicy {
            max_total_bytes: 10 * 1024 * 1024,
            max_age_days: 1,
        },
    );
    let src = root.join("gen");
    write_generation(&src, 64);
    cache
        .store_from_generation(
            PipelineStage::Recognize,
            "old-key",
            "fp",
            StageStatus::Completed,
            0,
            None,
            None,
            None,
            &src,
        )
        .expect("store");

    // Backdate the persisted entry timestamp to simulate an expired cache entry.
    let entry_path = cache_root
        .join("recognize")
        .join("old-key")
        .join("entry.json");
    let raw = fs::read_to_string(&entry_path).expect("read entry");
    let mut value: serde_json::Value = serde_json::from_str(&raw).expect("parse entry");
    value["created_unix_ms"] = serde_json::json!(0u64);
    fs::write(&entry_path, serde_json::to_vec(&value).expect("serialize")).expect("write entry");

    let removed = cache.prune_to_retention(None).expect("prune");
    assert_eq!(removed, 1, "expired entry should be removed");
    assert!(!cache_root.join("recognize").join("old-key").exists());
    assert_eq!(cache.total_size_bytes(), 0);
    let _ = fs::remove_dir_all(&root);
}
