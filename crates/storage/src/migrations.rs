//! Deterministic, versioned, transactional SQLite migration runner.
//!
//! Guarantees:
//! - Rejects databases created by newer unsupported versions (`UnsupportedSchemaVersion`).
//! - Never deletes or recreates a database on migration failure.
//! - Applies each pending migration inside an explicit SQLite transaction (`BEGIN IMMEDIATE ... COMMIT`).
//! - Records SHA-256 checksums, timestamps, and application version in `schema_migrations`.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::database::{now_unix_ms, sha256_str_hex};
use crate::error::{StorageError, StorageResult};

/// Highest schema version supported by this build of RuhManga AI Studio.
pub const LATEST_SCHEMA_VERSION: u32 = 7;

#[derive(Debug, Clone, Copy)]
pub struct MigrationDef {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
}

/// Ordered embedded SQL migrations.
pub const MIGRATIONS: &[MigrationDef] = &[
    MigrationDef {
        version: 1,
        name: "0001_initial",
        sql: include_str!("../migrations/0001_initial.sql"),
    },
    MigrationDef {
        version: 2,
        name: "0002_series_management",
        sql: include_str!("../migrations/0002_series_management.sql"),
    },
    MigrationDef {
        version: 3,
        name: "0003_memory_management",
        sql: include_str!("../migrations/0003_memory_management.sql"),
    },
    MigrationDef {
        version: 4,
        name: "0004_search_indexes",
        sql: include_str!("../migrations/0004_search_indexes.sql"),
    },
    MigrationDef {
        version: 5,
        name: "0005_batch_processing",
        sql: include_str!("../migrations/0005_batch_processing.sql"),
    },
    MigrationDef {
        version: 6,
        name: "0006_publication_pipeline",
        sql: include_str!("../migrations/0006_publication_pipeline.sql"),
    },
    MigrationDef {
        version: 7,
        name: "0007_quality_assurance",
        sql: include_str!("../migrations/0007_quality_assurance.sql"),
    },
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedMigration {
    pub version: u32,
    pub name: String,
    pub checksum_sha256: String,
    pub applied_unix_ms: u64,
    pub app_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationReport {
    pub previous_version: u32,
    pub current_version: u32,
    pub newly_applied_versions: Vec<u32>,
    pub pre_migration_backup_path: Option<String>,
}

/// Inspects the highest recorded migration version (0 if fresh empty database).
pub fn current_schema_version(conn: &Connection) -> StorageResult<u32> {
    let table_exists: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
            [],
            |_| Ok(true),
        )
        .optional()
        .map_err(StorageError::from_rusqlite)?
        .unwrap_or(false);

    if !table_exists {
        // Also check SQLite user_version pragma in case a future build stamped user_version before creating table.
        let user_ver: u32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(StorageError::from_rusqlite)?;
        return Ok(user_ver);
    }

    let max_ver: Option<u32> = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .map_err(StorageError::from_rusqlite)?;
    let user_ver: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(StorageError::from_rusqlite)?;
    Ok(max_ver.unwrap_or(0).max(user_ver))
}

/// Lists all applied migrations recorded in `schema_migrations`.
pub fn list_applied_migrations(conn: &Connection) -> StorageResult<Vec<AppliedMigration>> {
    let table_exists: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
            [],
            |_| Ok(true),
        )
        .optional()
        .map_err(StorageError::from_rusqlite)?
        .unwrap_or(false);
    if !table_exists {
        return Ok(Vec::new());
    }

    let mut stmt = conn
        .prepare(
            "SELECT version, name, checksum_sha256, applied_unix_ms, app_version
             FROM schema_migrations ORDER BY version ASC",
        )
        .map_err(StorageError::from_rusqlite)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(AppliedMigration {
                version: row.get(0)?,
                name: row.get(1)?,
                checksum_sha256: row.get(2)?,
                applied_unix_ms: row.get::<_, i64>(3)?.max(0) as u64,
                app_version: row.get(4)?,
            })
        })
        .map_err(StorageError::from_rusqlite)?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item.map_err(StorageError::from_rusqlite)?);
    }
    Ok(out)
}

/// Applies all pending migrations deterministically inside explicit transactions.
pub fn apply_migrations(
    conn: &mut Connection,
    migrations: &[MigrationDef],
    app_version: &str,
    pre_migration_backup_path: Option<String>,
) -> StorageResult<MigrationReport> {
    let max_supported = migrations.iter().map(|m| m.version).max().unwrap_or(0);
    let prev = current_schema_version(conn)?;
    if prev > max_supported {
        return Err(StorageError::UnsupportedSchemaVersion {
            found: prev,
            supported: max_supported,
        });
    }

    let mut newly_applied = Vec::new();
    for m in migrations {
        if m.version <= prev {
            continue;
        }
        let checksum = sha256_str_hex(m.sql);
        let ts = now_unix_ms() as i64;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::MigrationFailed {
                version: m.version,
                name: m.name.to_owned(),
                detail: e.to_string(),
            })?;

        tx.execute_batch(m.sql)
            .map_err(|e| StorageError::MigrationFailed {
                version: m.version,
                name: m.name.to_owned(),
                detail: e.to_string(),
            })?;

        tx.execute(
            "INSERT INTO schema_migrations (version, name, checksum_sha256, applied_unix_ms, app_version)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![m.version, m.name, checksum, ts, app_version],
        )
        .map_err(|e| StorageError::MigrationFailed {
            version: m.version,
            name: m.name.to_owned(),
            detail: e.to_string(),
        })?;

        tx.pragma_update(None, "user_version", m.version)
            .map_err(|e| StorageError::MigrationFailed {
                version: m.version,
                name: m.name.to_owned(),
                detail: e.to_string(),
            })?;

        tx.commit().map_err(|e| StorageError::MigrationFailed {
            version: m.version,
            name: m.name.to_owned(),
            detail: e.to_string(),
        })?;

        info!(
            version = m.version,
            name = m.name,
            "applied SQLite schema migration"
        );
        newly_applied.push(m.version);
    }

    let current = current_schema_version(conn)?;
    Ok(MigrationReport {
        previous_version: prev,
        current_version: current,
        newly_applied_versions: newly_applied,
        pre_migration_backup_path,
    })
}
