-- Migration 0001: Core schema_migrations tracking and storage metadata.

CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    checksum_sha256 TEXT NOT NULL,
    applied_unix_ms INTEGER NOT NULL,
    app_version TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storage_metadata (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);
