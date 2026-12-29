#![allow(clippy::expect_used)]

//! Regression test for bounded incremental quality check cache retention (Task 018).

use std::fs;
use std::path::PathBuf;

use ruhmanga_memory::MemoryService;
use ruhmanga_quality::store::{
    CachedRulePayload, QUALITY_CHECK_CACHE_MAX_ROWS, QUALITY_CHECK_CACHE_PRUNE_TO_ROWS,
    get_cached_rule, put_cached_rule,
};
use ruhmanga_quality::types::{CheckExecutionStatus, QualityCategory, QualityCheckResult};
use ruhmanga_storage::StorageError;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let d = std::env::temp_dir().join(format!(
        "ruhmanga_quality_cache_{tag}_{}_{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&d).expect("mkdir");
    d
}

fn sample_payload() -> CachedRulePayload {
    CachedRulePayload {
        check: QualityCheckResult {
            rule_id: "R".to_owned(),
            rule_version: "1".to_owned(),
            category: QualityCategory::Detection,
            status: CheckExecutionStatus::Passed,
            mandatory: true,
            deterministic: true,
            cache_hit: false,
            duration_ms: 1.0,
            model_used: None,
            reason: None,
            issue_count: 0,
        },
        issues: Vec::new(),
    }
}

#[test]
fn quality_check_cache_prunes_oldest_rows_beyond_hard_cap() {
    let root = temp_dir("bounded");
    let mem = MemoryService::open_under_root(&root, "0.1.0").expect("open memory");
    let db = mem.database();

    // Bulk-fill the cache up to the hard cap in a single transaction (fast test setup).
    db.with_transaction(|tx| {
        for i in 0..QUALITY_CHECK_CACHE_MAX_ROWS {
            tx.execute(
                "INSERT OR REPLACE INTO quality_check_cache
                 (cache_key, rule_id, rule_version, artifact_fingerprint, document_revision, result_json, created_unix_ms)
                 VALUES (?1, 'R', '1', 'fp', NULL, '{}', ?2)",
                rusqlite::params![format!("k-{i:05}"), i * 10],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        Ok(())
    })
    .expect("bulk fill cache");

    // One more real write crosses the hard cap and triggers pruning.
    put_cached_rule(db, "new-key", "R", "1", "fp", Some(1), &sample_payload())
        .expect("put cached rule");

    let remaining: i64 = db
        .with_conn(|c| {
            c.query_row("SELECT COUNT(*) FROM quality_check_cache", [], |r| r.get(0))
                .map_err(StorageError::from_rusqlite)
        })
        .expect("count rows");
    assert!(
        remaining <= QUALITY_CHECK_CACHE_PRUNE_TO_ROWS,
        "cache rows {remaining} must be <= {QUALITY_CHECK_CACHE_PRUNE_TO_ROWS}"
    );
    assert!(
        get_cached_rule(db, "new-key").expect("get new").is_some(),
        "the just-written cache entry must be kept"
    );
    assert!(
        get_cached_rule(db, "k-00000")
            .expect("get oldest")
            .is_none(),
        "oldest cache entry must be pruned"
    );
    let _ = fs::remove_dir_all(&root);
}
