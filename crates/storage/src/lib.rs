//! Persistent SQLite storage engine (`ruhmanga-storage`) for RuhManga AI Studio.
//!
//! Provides bundled SQLite with WAL mode (safe fallback), strict foreign-key enforcement,
//! versioned transactional migrations with pre-migration backups, FTS5 multilingual indexes,
//! SQLite Online Backup API + verified restore, and integrity diagnostics.

pub mod backup;
pub mod database;
pub mod error;
pub mod integrity;
pub mod migrations;

pub use backup::{
    BackupMetadata, RestoreReport, create_online_backup, list_backups, prune_old_backups,
    restore_from_backup, verify_backup_file,
};
pub use database::{
    DEFAULT_BACKUP_RETENTION, DEFAULT_BUSY_TIMEOUT_MS, DatabaseStatusReport, QueryPlanStep,
    StorageConfig, StorageDatabase, default_backups_dir, default_database_path, fts5_escape_query,
    now_unix_ms, sha256_file_hex, sha256_str_hex,
};
pub use error::{StorageError, StorageResult};
pub use integrity::{ArtifactLinkAudit, IntegrityReport, verify_database_integrity};
pub use migrations::{
    AppliedMigration, LATEST_SCHEMA_VERSION, MigrationDef, MigrationReport, apply_migrations,
};

pub use rusqlite;
