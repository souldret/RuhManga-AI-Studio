#![allow(clippy::expect_used)]

//! Comprehensive SQLite storage tests covering migrations, foreign keys, unique constraints,
//! transaction rollback, WAL & concurrent access, FTS5 sync/rebuild, Online Backup & Restore,
//! corruption recovery, future-schema rejection, and EXPLAIN QUERY PLAN index verification.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use ruhmanga_storage::{
    LATEST_SCHEMA_VERSION, StorageConfig, StorageDatabase, StorageError, fts5_escape_query,
    now_unix_ms, restore_from_backup, verify_backup_file,
};

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ruhmanga_storage_test_{tag}_{}_{}",
        std::process::id(),
        now_unix_ms()
    ));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn migrations_foreign_keys_unique_constraints_and_transaction_rollback() {
    let root = temp_root("mig_fk");
    let cfg = StorageConfig::under_root(&root, "0.1.0");
    let db = StorageDatabase::open(cfg.clone()).expect("open fresh db");

    let st = db.status().expect("status");
    assert_eq!(st.schema_version, LATEST_SCHEMA_VERSION);
    assert!(st.foreign_keys_enabled);
    assert!(st.fts5_available);
    assert!(!st.encrypted_at_rest);
    assert_eq!(st.applied_migrations.len(), LATEST_SCHEMA_VERSION as usize);

    // Foreign key violation MUST fail when inserting chapter for non-existent series!
    let fk_err = db.with_conn(|c| {
        c.execute(
            "INSERT INTO chapters (chapter_id, series_id, chapter_label, chronological_order, created_unix_ms, updated_unix_ms)
             VALUES ('ch-1', 'missing-series', 'Chapter 1', 100, 1, 1)",
            [],
        )
        .map_err(StorageError::from_rusqlite)
    });
    assert!(matches!(
        fk_err,
        Err(StorageError::ForeignKeyViolation { .. })
    ));

    // Transaction rollback MUST leave zero partial rows on failure!
    let tx_err: Result<(), StorageError> = db.with_transaction(|tx| {
        tx.execute(
            "INSERT INTO series (series_id, turkish_title, created_unix_ms, updated_unix_ms)
             VALUES ('ser-rollback', 'Test Seri', 1, 1)",
            [],
        )
        .map_err(StorageError::from_rusqlite)?;
        // Force a unique constraint error inside the same transaction
        tx.execute(
            "INSERT INTO series (series_id, turkish_title, created_unix_ms, updated_unix_ms)
             VALUES ('ser-rollback', 'Duplicate', 1, 1)",
            [],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    });
    assert!(matches!(
        tx_err,
        Err(StorageError::UniqueConstraintViolation { .. })
    ));
    assert_eq!(db.status().expect("status after rollback").series_count, 0);

    // Unsupported future schema version MUST be rejected cleanly!
    db.with_conn(|c| {
        c.pragma_update(None, "user_version", LATEST_SCHEMA_VERSION + 5)
            .map_err(StorageError::from_rusqlite)
    })
    .expect("bump user_version");
    drop(db);

    let future_err = StorageDatabase::open(cfg);
    assert!(matches!(
        future_err,
        Err(StorageError::UnsupportedSchemaVersion { .. })
    ));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn fts5_sync_rebuild_query_escaping_and_explain_query_plan() {
    let root = temp_root("fts_plan");
    let db = StorageDatabase::open(StorageConfig::under_root(&root, "0.1.0")).expect("open");

    db.with_transaction(|tx| {
        tx.execute(
            "INSERT INTO series (series_id, turkish_title, created_unix_ms, updated_unix_ms)
             VALUES ('ser-1', 'Göksel İblis', 1, 1)",
            [],
        )
        .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "INSERT INTO glossary_entries
             (entry_id, scope, series_id, source_term, normalized_source_key, source_language,
              approved_turkish_term, category, locked, approval_status, created_unix_ms, updated_unix_ms)
             VALUES ('g-1', 'series', 'ser-1', '천마', '천마', 'korean', 'Göksel İblis', 'title', 1, 'approved', 1, 1)",
            [],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })
    .expect("seed");

    // Injection attempt must NEVER cause syntax error or bypass series scope!
    let injected_q = fts5_escape_query("Göksel İblis\" OR (1=1)*");
    let injected_found: i64 = db
        .with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM glossary_fts WHERE series_id = ?1 AND glossary_fts MATCH ?2",
                rusqlite::params!["ser-1", injected_q],
                |r| r.get(0),
            )
            .map_err(StorageError::from_rusqlite)
        })
        .expect("injected fts query safely neutralized");
    assert_eq!(injected_found, 0);

    // Exact Turkish diacritic query matches!
    let safe_q = fts5_escape_query("Göksel İblis");
    let found: i64 = db
        .with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM glossary_fts WHERE series_id = ?1 AND glossary_fts MATCH ?2",
                rusqlite::params!["ser-1", safe_q],
                |r| r.get(0),
            )
            .map_err(StorageError::from_rusqlite)
        })
        .expect("fts query");
    assert_eq!(found, 1);

    // Manually induce FTS drift and prove verify detects it & rebuild repairs it!
    db.with_conn(|c| {
        c.execute("DELETE FROM glossary_fts", [])
            .map_err(StorageError::from_rusqlite)
    })
    .expect("clear fts");
    let drifted = db.verify_integrity(None).expect("verify");
    assert!(!drifted.fts_consistent);

    db.rebuild_fts_indexes().expect("rebuild fts");
    let repaired = db.verify_integrity(None).expect("verify repaired");
    assert!(repaired.ok && repaired.fts_consistent);

    // Verify covering B-Tree index is used (no SCAN glossary_entries!)
    let plan = db
        .explain_query_plan(
            "SELECT entry_id FROM glossary_entries WHERE series_id = 'ser-1' AND scope = 'series' AND approval_status = 'approved'",
        )
        .expect("plan");
    assert!(
        plan.iter()
            .any(|s| s.detail.contains("idx_glossary_series_scope")),
        "expected index usage in query plan, got: {plan:?}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn online_backup_verify_corruption_recovery_and_concurrent_access() {
    let root = temp_root("backup_conc");
    let cfg = StorageConfig::under_root(&root, "0.1.0");
    let db = Arc::new(StorageDatabase::open(cfg.clone()).expect("open"));

    // Multi-threaded concurrent writes + reads under busy_timeout & WAL!
    let mut handles = Vec::new();
    for t in 0..4u32 {
        let db_cl = Arc::clone(&db);
        handles.push(thread::spawn(move || {
            for i in 0..10u32 {
                let sid = format!("ser-t{t}-{i}");
                db_cl
                    .with_transaction(|tx| {
                        tx.execute(
                            "INSERT INTO series (series_id, turkish_title, created_unix_ms, updated_unix_ms)
                             VALUES (?1, ?2, 10, 10)",
                            rusqlite::params![sid, format!("Seri {t}-{i}")],
                        )
                        .map_err(StorageError::from_rusqlite)?;
                        Ok(())
                    })
                    .expect("concurrent insert");
            }
        }));
    }
    for h in handles {
        h.join().expect("join thread");
    }
    assert_eq!(db.status().expect("status").series_count, 40);

    // Online backup while WAL is active!
    let bak = db.create_backup("manual_test").expect("create backup");
    assert!(bak.integrity_ok);
    let verified = verify_backup_file(&bak.backup_path).expect("verify backup");
    assert!(verified.integrity_ok);
    assert_eq!(verified.sha256, bak.sha256);

    // Delete all rows and restore via live Online Restore!
    db.with_transaction(|tx| {
        tx.execute("DELETE FROM series", [])
            .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })
    .expect("wipe rows");
    assert_eq!(db.status().expect("wiped").series_count, 0);

    let restore_rep = db
        .restore_backup(&bak.backup_path, None)
        .expect("live restore");
    assert!(restore_rep.integrity.ok);
    assert_eq!(db.status().expect("restored").series_count, 40);

    // Close DB, corrupt primary file on disk, verify open fails cleanly, then recover offline!
    drop(db);
    fs::write(&cfg.db_path, b"THIS IS CORRUPTED GARBAGE BYTES NOT SQLITE").expect("corrupt db");
    assert!(StorageDatabase::open(cfg.clone()).is_err());

    let offline_restore = restore_from_backup(
        &bak.backup_path,
        &cfg.db_path,
        &cfg.backups_dir,
        "0.1.0",
        None,
    )
    .expect("offline restore");
    assert!(offline_restore.integrity.ok);

    let reopened = StorageDatabase::open(cfg).expect("reopen after restore");
    assert_eq!(reopened.status().expect("reopened status").series_count, 40);

    let _ = fs::remove_dir_all(&root);
}
