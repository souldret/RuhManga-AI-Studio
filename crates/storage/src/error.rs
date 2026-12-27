//! Structured error types for `ruhmanga-storage`.

use std::path::PathBuf;

use thiserror::Error;

pub type StorageResult<T> = Result<T, StorageError>;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error(
        "database schema version {found} is newer than supported version {supported}; upgrade RuhManga AI Studio before opening this database"
    )]
    UnsupportedSchemaVersion { found: u32, supported: u32 },

    #[error("database migration v{version} (`{name}`) failed: {detail}")]
    MigrationFailed {
        version: u32,
        name: String,
        detail: String,
    },

    #[error("database integrity check failed: {detail}")]
    CorruptedDatabase { detail: String },

    #[error("foreign key constraint violated: {detail}")]
    ForeignKeyViolation { detail: String },

    #[error("unique constraint violated: {detail}")]
    UniqueConstraintViolation { detail: String },

    #[error("database is currently locked or busy: {detail}")]
    DatabaseBusy { detail: String },

    #[error("database backup failed: {detail}")]
    BackupFailed { detail: String },

    #[error("database restore failed: {detail}")]
    RestoreFailed { detail: String },

    #[error("invalid storage path or security violation: {detail}")]
    InvalidPath { detail: String },

    #[error("database lock poisoned")]
    LockPoisoned,

    #[error("SQLite error: {0}")]
    Sql(#[from] rusqlite::Error),

    #[error("I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl StorageError {
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    /// Maps low-level `rusqlite::Error` into structured semantic variants when applicable.
    #[must_use]
    pub fn from_rusqlite(err: rusqlite::Error) -> Self {
        if let rusqlite::Error::SqliteFailure(ref f, ref msg) = err {
            match f.code {
                rusqlite::ErrorCode::ConstraintViolation => {
                    let text = msg.clone().unwrap_or_else(|| err.to_string());
                    if text.to_ascii_lowercase().contains("foreign key")
                        || f.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
                    {
                        return Self::ForeignKeyViolation { detail: text };
                    }
                    if text.to_ascii_lowercase().contains("unique")
                        || f.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                        || f.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY
                    {
                        return Self::UniqueConstraintViolation { detail: text };
                    }
                }
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked => {
                    return Self::DatabaseBusy {
                        detail: msg.clone().unwrap_or_else(|| err.to_string()),
                    };
                }
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase => {
                    return Self::CorruptedDatabase {
                        detail: msg.clone().unwrap_or_else(|| err.to_string()),
                    };
                }
                _ => {}
            }
        }
        Self::Sql(err)
    }
}
