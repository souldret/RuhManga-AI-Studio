//! Thread-safe SQLite database coordinator (`StorageDatabase`) for RuhManga AI Studio.
//!
//! Guarantees:
//! - Enforces `PRAGMA foreign_keys = ON`, `PRAGMA busy_timeout = 5000`, `PRAGMA synchronous = FULL`,
//!   and `PRAGMA journal_mode = WAL` (with safe fallback reporting if WAL cannot be enabled).
//! - Automatically creates a verified Online Backup before applying schema migrations to an
//!   existing non-empty database.
//! - Keeps write locks short and deterministic; AI inference is NEVER executed inside a DB lock.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use directories::ProjectDirs;
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::warn;

use crate::backup::{BackupMetadata, create_online_backup_from_conn, prune_old_backups};
use crate::error::{StorageError, StorageResult};
use crate::integrity::{IntegrityReport, verify_connection_integrity};
use crate::migrations::{
    AppliedMigration, LATEST_SCHEMA_VERSION, MIGRATIONS, MigrationReport, apply_migrations,
    current_schema_version, list_applied_migrations,
};

pub const DEFAULT_BUSY_TIMEOUT_MS: u32 = 5_000;
pub const DEFAULT_BACKUP_RETENTION: usize = 10;

/// Configuration for opening `StorageDatabase`.
#[derive(Debug, Clone)]
pub struct StorageConfig {
    pub db_path: PathBuf,
    pub backups_dir: PathBuf,
    pub busy_timeout_ms: u32,
    pub prefer_wal: bool,
    pub backup_retention: usize,
    pub app_version: String,
}

impl StorageConfig {
    #[must_use]
    pub fn discover_default(app_version: impl Into<String>) -> Self {
        Self {
            db_path: default_database_path(),
            backups_dir: default_backups_dir(),
            busy_timeout_ms: DEFAULT_BUSY_TIMEOUT_MS,
            prefer_wal: true,
            backup_retention: DEFAULT_BACKUP_RETENTION,
            app_version: app_version.into(),
        }
    }

    #[must_use]
    pub fn under_root(root: &Path, app_version: impl Into<String>) -> Self {
        Self {
            db_path: root.join("database").join("studio.sqlite3"),
            backups_dir: root.join("database").join("backups"),
            busy_timeout_ms: DEFAULT_BUSY_TIMEOUT_MS,
            prefer_wal: true,
            backup_retention: DEFAULT_BACKUP_RETENTION,
            app_version: app_version.into(),
        }
    }
}

/// Default persistent database path matching RuhManga's shared Windows AppData directory:
/// `<LocalAppData>/RuhManga AI Studio/database/studio.sqlite3`.
#[must_use]
pub fn default_database_path() -> PathBuf {
    default_app_data_root()
        .join("database")
        .join("studio.sqlite3")
}

/// Default persistent backup directory (`<LocalAppData>/RuhManga AI Studio/database/backups`).
#[must_use]
pub fn default_backups_dir() -> PathBuf {
    default_app_data_root().join("database").join("backups")
}

fn default_app_data_root() -> PathBuf {
    if let Some(proj) = ProjectDirs::from("com", "RuhManga", "RuhManga AI Studio") {
        return proj.data_local_dir().to_path_buf();
    }
    PathBuf::from("database")
}

/// Single step reported by SQLite `EXPLAIN QUERY PLAN`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryPlanStep {
    pub id: i64,
    pub parent: i64,
    pub detail: String,
}

/// Honest live status report returned by `database status` and desktop diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseStatusReport {
    pub db_path: PathBuf,
    pub backups_dir: PathBuf,
    pub sqlite_version: String,
    pub schema_version: u32,
    pub latest_supported_schema_version: u32,
    pub journal_mode: String,
    pub wal_fallback_used: bool,
    pub foreign_keys_enabled: bool,
    pub fts5_available: bool,
    pub encrypted_at_rest: bool,
    pub db_file_size_bytes: u64,
    pub wal_file_size_bytes: u64,
    pub series_count: u64,
    pub chapter_count: u64,
    pub character_count: u64,
    pub glossary_count: u64,
    pub translation_memory_count: u64,
    pub snapshot_count: u64,
    pub backup_count: usize,
    pub applied_migrations: Vec<AppliedMigration>,
}

/// Thread-safe persistent SQLite storage coordinator (single synchronized writer connection).
pub struct StorageDatabase {
    config: StorageConfig,
    conn: Mutex<Connection>,
    journal_mode: String,
    wal_fallback_used: bool,
    fts5_available: bool,
    migration_report: MigrationReport,
}

impl std::fmt::Debug for StorageDatabase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StorageDatabase")
            .field("db_path", &self.config.db_path)
            .field("journal_mode", &self.journal_mode)
            .field("schema_version", &self.migration_report.current_version)
            .finish()
    }
}

impl StorageDatabase {
    /// Opens (or initializes) the persistent SQLite database, enforces all safety PRAGMAs,
    /// takes a pre-migration online backup if upgrading an existing DB, and runs migrations.
    pub fn open(config: StorageConfig) -> StorageResult<Self> {
        if let Some(parent) = config.db_path.parent() {
            fs::create_dir_all(parent).map_err(|e| StorageError::io(parent, e))?;
        }
        fs::create_dir_all(&config.backups_dir)
            .map_err(|e| StorageError::io(&config.backups_dir, e))?;

        let existed_nonempty = config
            .db_path
            .metadata()
            .map(|m| m.len() > 0)
            .unwrap_or(false);

        let mut conn = open_configured_connection(&config.db_path, config.busy_timeout_ms)?;
        let (journal_mode, wal_fallback_used) = configure_journal_mode(&conn, config.prefer_wal)?;
        let fts5_available = check_fts5_available(&conn);

        // Quick corruption sanity probe on existing DB before touching schema.
        if existed_nonempty {
            let check: String = conn
                .pragma_query_value(None, "quick_check", |r| r.get(0))
                .map_err(StorageError::from_rusqlite)?;
            if check != "ok" {
                return Err(StorageError::CorruptedDatabase {
                    detail: format!("PRAGMA quick_check reported: {check}"),
                });
            }
        }

        let prev_ver = current_schema_version(&conn)?;
        if prev_ver > LATEST_SCHEMA_VERSION {
            return Err(StorageError::UnsupportedSchemaVersion {
                found: prev_ver,
                supported: LATEST_SCHEMA_VERSION,
            });
        }

        let pre_mig_backup = if existed_nonempty && prev_ver < LATEST_SCHEMA_VERSION {
            let meta = create_online_backup_from_conn(
                &conn,
                &config.backups_dir,
                "pre_migration",
                prev_ver,
                &config.app_version,
            )?;
            let _ = prune_old_backups(&config.backups_dir, config.backup_retention);
            Some(meta.backup_path.to_string_lossy().into_owned())
        } else {
            None
        };

        let migration_report =
            apply_migrations(&mut conn, MIGRATIONS, &config.app_version, pre_mig_backup)?;

        Ok(Self {
            config,
            conn: Mutex::new(conn),
            journal_mode,
            wal_fallback_used,
            fts5_available,
            migration_report,
        })
    }

    #[must_use]
    pub fn config(&self) -> &StorageConfig {
        &self.config
    }

    #[must_use]
    pub fn db_path(&self) -> &Path {
        &self.config.db_path
    }

    #[must_use]
    pub fn backups_dir(&self) -> &Path {
        &self.config.backups_dir
    }

    #[must_use]
    pub fn journal_mode(&self) -> &str {
        &self.journal_mode
    }

    #[must_use]
    pub fn wal_fallback_used(&self) -> bool {
        self.wal_fallback_used
    }

    #[must_use]
    pub fn fts5_available(&self) -> bool {
        self.fts5_available
    }

    #[must_use]
    pub fn migration_report(&self) -> &MigrationReport {
        &self.migration_report
    }

    #[must_use]
    pub fn sqlite_version() -> String {
        rusqlite::version().to_owned()
    }

    /// Executes a short synchronous read or write closure against the configured connection.
    pub fn with_conn<T, F>(&self, f: F) -> StorageResult<T>
    where
        F: FnOnce(&Connection) -> StorageResult<T>,
    {
        let guard = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        f(&guard)
    }

    /// Executes an atomic `BEGIN IMMEDIATE ... COMMIT` transaction (rolls back on any error).
    pub fn with_transaction<T, F>(&self, f: F) -> StorageResult<T>
    where
        F: FnOnce(&Transaction<'_>) -> StorageResult<T>,
    {
        let mut guard = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let tx = guard
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StorageError::from_rusqlite)?;
        let out = f(&tx)?;
        tx.commit().map_err(StorageError::from_rusqlite)?;
        Ok(out)
    }

    /// Executes an atomic `BEGIN IMMEDIATE ... COMMIT` transaction with a caller-defined error type
    /// (used by higher-level crates such as `ruhmanga-batch` to propagate semantic errors inside SQLite transactions).
    pub fn with_transaction_generic<T, E, F>(&self, f: F) -> Result<T, E>
    where
        E: From<StorageError>,
        F: FnOnce(&Transaction<'_>) -> Result<T, E>,
    {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| E::from(StorageError::LockPoisoned))?;
        let tx = guard
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StorageError::from_rusqlite)
            .map_err(E::from)?;
        let out = f(&tx)?;
        tx.commit()
            .map_err(StorageError::from_rusqlite)
            .map_err(E::from)?;
        Ok(out)
    }

    /// Runs `PRAGMA integrity_check`, `PRAGMA foreign_key_check`, and FTS consistency verification.
    pub fn verify_integrity(&self, jobs_dir: Option<&Path>) -> StorageResult<IntegrityReport> {
        self.with_conn(|conn| verify_connection_integrity(conn, jobs_dir))
    }

    /// Rebuilds all FTS5 virtual tables from authoritative relational tables inside one transaction.
    pub fn rebuild_fts_indexes(&self) -> StorageResult<()> {
        self.with_transaction(|tx| {
            tx.execute_batch(
                "DELETE FROM glossary_fts;
                 INSERT INTO glossary_fts(entry_id, series_id, source_term, approved_turkish_term, notes)
                 SELECT entry_id, COALESCE(series_id, '__global__'), source_term, approved_turkish_term, notes
                 FROM glossary_entries;

                 DELETE FROM tm_fts;
                 INSERT INTO tm_fts(tm_id, series_id, source_language, source_text, approved_translation)
                 SELECT tm_id, series_id, source_language, source_text, approved_translation
                 FROM translation_memory;

                 DELETE FROM character_alias_fts;
                 INSERT INTO character_alias_fts(alias_id, series_id, character_id, alias_text)
                 SELECT alias_id, series_id, character_id, alias_text
                 FROM character_aliases;",
            )
            .map_err(StorageError::from_rusqlite)?;
            Ok(())
        })
    }

    /// Runs `EXPLAIN QUERY PLAN` for a read-only SQL query to verify index usage in benchmarks/tests.
    pub fn explain_query_plan(&self, sql: &str) -> StorageResult<Vec<QueryPlanStep>> {
        self.with_conn(|conn| {
            let plan_sql = format!("EXPLAIN QUERY PLAN {sql}");
            let mut stmt = conn
                .prepare(&plan_sql)
                .map_err(StorageError::from_rusqlite)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(QueryPlanStep {
                        id: row.get(0)?,
                        parent: row.get(1)?,
                        detail: row.get(3)?,
                    })
                })
                .map_err(StorageError::from_rusqlite)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(StorageError::from_rusqlite)?);
            }
            Ok(out)
        })
    }

    /// Creates a consistent online backup using SQLite's Online Backup API (safe while WAL is active).
    pub fn create_backup(&self, label: &str) -> StorageResult<BackupMetadata> {
        let meta = self.with_conn(|conn| {
            let ver = current_schema_version(conn)?;
            create_online_backup_from_conn(
                conn,
                &self.config.backups_dir,
                label,
                ver,
                &self.config.app_version,
            )
        })?;
        let _ = prune_old_backups(&self.config.backups_dir, self.config.backup_retention);
        Ok(meta)
    }

    /// Creates a consistent online backup directly to an explicit user-chosen destination path.
    pub fn create_backup_at(&self, destination: &Path) -> StorageResult<BackupMetadata> {
        self.with_conn(|conn| {
            let ver = current_schema_version(conn)?;
            crate::backup::create_online_backup_to_path(
                conn,
                destination,
                ver,
                &self.config.app_version,
            )
        })
    }

    /// Restores the live database safely from a verified backup file:
    /// 1. Validates backup integrity & schema compatibility BEFORE modifying live DB.
    /// 2. Takes a pre-restore safety backup of the current live DB.
    /// 3. Streams backup pages atomically into the live DB via SQLite Online Backup API.
    /// 4. Re-verifies integrity & foreign keys after restore.
    pub fn restore_backup(
        &self,
        backup_path: &Path,
        jobs_dir: Option<&Path>,
    ) -> StorageResult<crate::backup::RestoreReport> {
        let mut guard = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        crate::backup::restore_into_live_connection(
            &mut guard,
            backup_path,
            &self.config.backups_dir,
            &self.config.app_version,
            jobs_dir,
        )
    }

    /// Collects live database status, sizes, row counts, and migration history.
    pub fn status(&self) -> StorageResult<DatabaseStatusReport> {
        self.with_conn(|conn| {
            let schema_version = current_schema_version(conn)?;
            let fk: i64 = conn
                .pragma_query_value(None, "foreign_keys", |r| r.get(0))
                .map_err(StorageError::from_rusqlite)?;
            let jm: String = conn
                .pragma_query_value(None, "journal_mode", |r| r.get(0))
                .map_err(StorageError::from_rusqlite)?;

            let count_tbl = |table: &str| -> StorageResult<u64> {
                let sql = format!("SELECT COUNT(*) FROM {table}");
                let n: i64 = conn
                    .query_row(&sql, [], |r| r.get(0))
                    .map_err(StorageError::from_rusqlite)?;
                Ok(n.max(0) as u64)
            };

            let db_file_size_bytes = fs::metadata(&self.config.db_path)
                .map(|m| m.len())
                .unwrap_or(0);
            let mut wal_os = self.config.db_path.as_os_str().to_os_string();
            wal_os.push("-wal");
            let wal_file_size_bytes = fs::metadata(PathBuf::from(wal_os))
                .map(|m| m.len())
                .unwrap_or(0);
            let backups = crate::backup::list_backups(&self.config.backups_dir).unwrap_or_default();
            let applied_migrations = list_applied_migrations(conn)?;

            Ok(DatabaseStatusReport {
                db_path: self.config.db_path.clone(),
                backups_dir: self.config.backups_dir.clone(),
                sqlite_version: Self::sqlite_version(),
                schema_version,
                latest_supported_schema_version: LATEST_SCHEMA_VERSION,
                journal_mode: jm,
                wal_fallback_used: self.wal_fallback_used,
                foreign_keys_enabled: fk == 1,
                fts5_available: self.fts5_available,
                encrypted_at_rest: false,
                db_file_size_bytes,
                wal_file_size_bytes,
                series_count: count_tbl("series")?,
                chapter_count: count_tbl("chapters")?,
                character_count: count_tbl("characters")?,
                glossary_count: count_tbl("glossary_entries")?,
                translation_memory_count: count_tbl("translation_memory")?,
                snapshot_count: count_tbl("context_snapshots")?,
                backup_count: backups.len(),
                applied_migrations,
            })
        })
    }
}

pub(crate) fn open_configured_connection(
    db_path: &Path,
    busy_timeout_ms: u32,
) -> StorageResult<Connection> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(StorageError::from_rusqlite)?;

    conn.busy_timeout(Duration::from_millis(u64::from(busy_timeout_ms)))
        .map_err(StorageError::from_rusqlite)?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(StorageError::from_rusqlite)?;
    conn.pragma_update(None, "synchronous", "FULL")
        .map_err(StorageError::from_rusqlite)?;
    conn.pragma_update(None, "temp_store", "MEMORY")
        .map_err(StorageError::from_rusqlite)?;
    Ok(conn)
}

fn configure_journal_mode(conn: &Connection, prefer_wal: bool) -> StorageResult<(String, bool)> {
    if prefer_wal {
        match conn.pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0)) {
            Ok(cur) if cur.eq_ignore_ascii_case("wal") => return Ok(("wal".to_owned(), false)),
            _ => {}
        }
        match conn.query_row("PRAGMA journal_mode = WAL;", [], |r| r.get::<_, String>(0)) {
            Ok(mode) if mode.eq_ignore_ascii_case("wal") => return Ok((mode, false)),
            Ok(other) => {
                warn!(
                    mode = %other,
                    "SQLite WAL journal mode unavailable on this filesystem; falling back safely"
                );
                return Ok((other, true));
            }
            Err(err) => {
                warn!(
                    error = %err,
                    "failed to enable WAL mode; falling back to DELETE journal mode"
                );
                let mode: String = conn
                    .query_row("PRAGMA journal_mode = DELETE;", [], |r| r.get(0))
                    .map_err(StorageError::from_rusqlite)?;
                return Ok((mode, true));
            }
        }
    }
    let mode: String = conn
        .query_row("PRAGMA journal_mode = DELETE;", [], |r| r.get(0))
        .map_err(StorageError::from_rusqlite)?;
    Ok((mode, false))
}

fn check_fts5_available(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT 1 FROM pragma_compile_options WHERE compile_options = 'ENABLE_FTS5'",
        [],
        |_| Ok(true),
    )
    .unwrap_or(false)
}

/// Safely quotes a raw user search string into an FTS5 phrase/prefix query without syntax injection.
#[must_use]
pub fn fts5_escape_query(raw: &str) -> String {
    let tokens: Vec<String> = raw
        .split_whitespace()
        .filter_map(|tok| {
            let cleaned: String = tok
                .chars()
                .filter(|c| !matches!(c, '"' | '*' | '(' | ')' | '^' | ':' | '\0'))
                .collect();
            if cleaned.is_empty() {
                None
            } else {
                Some(format!("\"{cleaned}\""))
            }
        })
        .collect();
    tokens.join(" AND ")
}

#[must_use]
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[must_use]
pub fn sha256_str_hex(s: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(s.as_bytes());
    bytes_to_hex(&hasher.finalize())
}

pub fn sha256_file_hex(path: &Path) -> StorageResult<(String, u64)> {
    let mut f = File::open(path).map_err(|e| StorageError::io(path, e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(|e| StorageError::io(path, e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((bytes_to_hex(&hasher.finalize()), total))
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
