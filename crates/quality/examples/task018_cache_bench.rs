#![allow(clippy::expect_used)]

//! Task 018 release benchmark harness for bounded cache retention, cache latency and repeated
//! cycle memory stability. Uses isolated temporary workspaces only; never touches user data.
//!
//! Run: `cargo run --release -p ruhmanga-quality --example task018_cache_bench -- <out.json>`

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ruhmanga_memory::MemoryService;
use ruhmanga_pipeline::{
    PipelineStage, PipelineStageCache, StageCacheRetentionPolicy, StageStatus,
};
use ruhmanga_quality::store::{
    CachedRulePayload, QUALITY_CHECK_CACHE_MAX_ROWS, get_cached_rule, put_cached_rule,
};
use ruhmanga_quality::types::{CheckExecutionStatus, QualityCategory, QualityCheckResult};
use ruhmanga_resources::query_current_process_memory;
use ruhmanga_storage::StorageError;
use serde::Serialize;

#[derive(Serialize)]
struct ProcMem {
    working_set_bytes: u64,
    private_commit_bytes: u64,
}

fn proc_mem() -> ProcMem {
    let mem = query_current_process_memory().expect("process memory query");
    ProcMem {
        working_set_bytes: mem.working_set_bytes,
        private_commit_bytes: mem.private_commit_bytes,
    }
}

fn median_ms(samples: &mut [f64]) -> f64 {
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = samples.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        samples[n / 2]
    } else {
        (samples[n / 2 - 1] + samples[n / 2]) / 2.0
    }
}

fn p95_ms(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((sorted.len() as f64) * 0.95).ceil() as usize;
    sorted[idx.saturating_sub(1).min(sorted.len() - 1)]
}

#[derive(Serialize)]
struct StageCacheBench {
    iterations: usize,
    store_plus_prune_ms_median: f64,
    store_plus_prune_ms_p95: f64,
    lookup_verified_hit_ms_median: f64,
    lookup_verified_hit_ms_p95: f64,
    final_total_bytes: u64,
    budget_bytes: u64,
    within_budget: bool,
}

fn bench_stage_cache(root: &Path) -> StageCacheBench {
    let cache_root = root.join("stage_cache");
    let budget = 1024 * 1024u64; // 1 MiB for fast eviction exercise
    let cache = PipelineStageCache::with_retention(
        cache_root,
        StageCacheRetentionPolicy {
            max_total_bytes: budget,
            max_age_days: 30,
        },
    );
    let iterations = 40usize;
    let mut store_samples = Vec::with_capacity(iterations);
    let mut lookup_samples = Vec::with_capacity(iterations);
    let src = root.join("gen_src");
    fs::create_dir_all(&src).expect("mk src");
    fs::write(src.join("result.json"), vec![b'z'; 96 * 1024]).expect("payload");

    for i in 0..iterations {
        let key = format!("key-{i:03}");
        let fp = format!("source-fp-{i}");
        let t0 = Instant::now();
        cache
            .store_from_generation(
                PipelineStage::Detect,
                &key,
                &fp,
                StageStatus::Completed,
                0,
                None,
                None,
                None,
                &src,
            )
            .expect("store");
        store_samples.push(t0.elapsed().as_secs_f64() * 1000.0);

        let t1 = Instant::now();
        let hit = cache
            .lookup_verified(PipelineStage::Detect, &key, &fp)
            .expect("lookup")
            .is_some();
        assert!(hit, "just-stored entry must be a verified hit");
        lookup_samples.push(t1.elapsed().as_secs_f64() * 1000.0);
    }
    let final_total = cache.total_size_bytes();
    let mut store_sorted = store_samples.clone();
    let mut lookup_sorted = lookup_samples.clone();
    StageCacheBench {
        iterations,
        store_plus_prune_ms_median: median_ms(&mut store_sorted),
        store_plus_prune_ms_p95: p95_ms(&store_samples),
        lookup_verified_hit_ms_median: median_ms(&mut lookup_sorted),
        lookup_verified_hit_ms_p95: p95_ms(&lookup_samples),
        final_total_bytes: final_total,
        budget_bytes: budget,
        within_budget: final_total <= budget,
    }
}

#[derive(Serialize)]
struct QualityCacheBench {
    prefill_rows: i64,
    trigger_write_ms: f64,
    rows_after_prune: i64,
    lookup_after_prune_ms: f64,
    newest_kept: bool,
    oldest_evicted: bool,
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

fn bench_quality_cache(root: &Path) -> QualityCacheBench {
    let dir = root.join("quality_db");
    fs::create_dir_all(&dir).expect("mk quality db dir");
    let mem = MemoryService::open_under_root(&dir, "0.1.0").expect("memory service");
    let db = mem.database();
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
    .expect("prefill cache");

    let t0 = Instant::now();
    put_cached_rule(db, "new-key", "R", "1", "fp", Some(1), &sample_payload())
        .expect("put cached rule");
    let trigger_write_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let rows_after: i64 = db
        .with_conn(|c| {
            c.query_row("SELECT COUNT(*) FROM quality_check_cache", [], |r| r.get(0))
                .map_err(StorageError::from_rusqlite)
        })
        .expect("count");
    let t1 = Instant::now();
    let newest = get_cached_rule(db, "new-key").expect("get newest");
    let lookup_after_prune_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let oldest = get_cached_rule(db, "k-00000").expect("get oldest");
    QualityCacheBench {
        prefill_rows: QUALITY_CHECK_CACHE_MAX_ROWS,
        trigger_write_ms,
        rows_after_prune: rows_after,
        lookup_after_prune_ms,
        newest_kept: newest.is_some(),
        oldest_evicted: oldest.is_none(),
    }
}

#[derive(Serialize)]
struct MemoryCycleBench {
    cycles: usize,
    working_set_before_bytes: u64,
    working_set_after_bytes: u64,
    working_set_delta_bytes: i64,
    private_commit_before_bytes: u64,
    private_commit_after_bytes: u64,
    private_commit_delta_bytes: i64,
}

fn bench_memory_cycles(root: &Path) -> MemoryCycleBench {
    let cache_root = root.join("cycle_stage_cache");
    let cache = PipelineStageCache::with_retention(
        cache_root,
        StageCacheRetentionPolicy {
            max_total_bytes: 512 * 1024,
            max_age_days: 30,
        },
    );
    let src = root.join("cycle_gen");
    fs::create_dir_all(&src).expect("mk cycle gen");
    fs::write(src.join("result.json"), vec![b'c'; 32 * 1024]).expect("cycle payload");

    let qdir = root.join("cycle_quality_db");
    fs::create_dir_all(&qdir).expect("mk cycle quality dir");
    let qmem = MemoryService::open_under_root(&qdir, "0.1.0").expect("cycle memory");
    let qdb = qmem.database();
    let payload = sample_payload();

    let warmup = 5usize;
    let cycles = 50usize;
    let mut before = proc_mem();
    for i in 0..(warmup + cycles) {
        if i == warmup {
            before = proc_mem();
        }
        let key = format!("cycle-{i:03}");
        let fp = format!("fp-{i}");
        let _ = cache.store_from_generation(
            PipelineStage::Segment,
            &key,
            &fp,
            StageStatus::Completed,
            0,
            None,
            None,
            None,
            &src,
        );
        let _ = cache.lookup_verified(PipelineStage::Segment, &key, &fp);
        let _ = get_cached_rule(qdb, &key);
        put_cached_rule(qdb, &key, "R", "1", &fp, Some(i as u64), &payload)
            .expect("cycle put cached rule");
    }
    let after = proc_mem();
    MemoryCycleBench {
        cycles,
        working_set_before_bytes: before.working_set_bytes,
        working_set_after_bytes: after.working_set_bytes,
        working_set_delta_bytes: after.working_set_bytes as i64 - before.working_set_bytes as i64,
        private_commit_before_bytes: before.private_commit_bytes,
        private_commit_after_bytes: after.private_commit_bytes,
        private_commit_delta_bytes: after.private_commit_bytes as i64
            - before.private_commit_bytes as i64,
    }
}

#[derive(Serialize)]
struct Report {
    schema: &'static str,
    stage_cache: StageCacheBench,
    quality_cache: QualityCacheBench,
    memory_cycles: MemoryCycleBench,
    process_memory_after: ProcMem,
}

fn main() {
    let out_path = env::args().nth(1).map(PathBuf::from);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let root = env::temp_dir().join(format!(
        "ruhmanga_task018_cache_bench_{}_{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("mk bench root");

    let stage_cache = bench_stage_cache(&root);
    let quality_cache = bench_quality_cache(&root);
    let memory_cycles = bench_memory_cycles(&root);
    let report = Report {
        schema: "ruhmanga.task018.cache_bench.v1",
        stage_cache,
        quality_cache,
        memory_cycles,
        process_memory_after: proc_mem(),
    };
    let json = serde_json::to_string_pretty(&report).expect("serialize report");
    if let Some(path) = out_path {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).ok();
        }
        fs::write(&path, &json).expect("write report");
        println!("WROTE {}", path.display());
    } else {
        println!("{json}");
    }
    let _ = fs::remove_dir_all(&root);
}
