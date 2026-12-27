# Database Architecture — RuhManga AI Studio

## Overview

RuhManga AI Studio stores persistent series memory, chapter and page hierarchies, character databases, multi-scope glossaries, human-approved translation memory, story summaries, story facts, pending AI suggestions, memory conflicts, and immutable context snapshots in a single embedded **SQLite** database managed by the `ruhmanga-storage` crate (`crates/storage`).

No external database server (PostgreSQL, MySQL, Redis, or vector database) is required. All data lives locally on the user's machine and operates 100% offline.

## Storage Location & Shared Layout

Default Windows storage paths follow RuhManga's standard LocalAppData directory layout shared between the CLI (`ruhmanga`) and desktop application (`ruhmanga-desktop`):

- Primary SQLite database: `<LocalAppData>/RuhManga AI Studio/database/studio.sqlite3`
- Online backups & companion manifests: `<LocalAppData>/RuhManga AI Studio/database/backups/`

Large binary assets are deliberately excluded from SQLite:

- Original manga/manhwa images remain untouched on the user's filesystem (referenced via path + SHA-256 fingerprint).
- Editor PNG masks, cleaning patches, and preview renders remain in the job/editor directory structure (`jobs/<job_id>/`).
- AI model weights (`*.onnx`, `*.gguf`) remain in `<LocalAppData>/RuhManga AI Studio/models/`.
- API keys, tokens, and secrets are never persisted in SQLite.

## Dependency & Runtime Profile

- Rust crate: `rusqlite = "0.44"` (`MIT` license, MSRV `1.89.0` <= workspace MSRV `1.92`).
- Feature flags: `default-features = false, features = ["bundled", "backup", "modern_sqlite"]`.
- `bundled` compiles an audited, self-contained SQLite amalgamation directly into the Rust binaries, eliminating Windows system `sqlite3.dll` version drift and guaranteeing FTS5 availability.

## Connection & Concurrency Policy

Every opened connection enforces mandatory safety pragmas on initialization (`StorageDatabase::open`):

- `PRAGMA foreign_keys = ON` — verified back via query; opening fails if disabled.
- `PRAGMA busy_timeout = 5000` — bounded retry wait under multi-process/multi-thread contention (e.g., CLI + Desktop concurrent reads/writes).
- `PRAGMA synchronous = FULL` — full durability guarantees on crash or power loss.
- `PRAGMA journal_mode = WAL` — preferred for concurrent readers + writer; if the underlying filesystem rejects WAL, `StorageDatabase` falls back cleanly and sets `wal_fallback_used = true` in `DatabaseStatusReport`.
- `PRAGMA temp_store = MEMORY` — keeps transient sort/index buffers off disk.

Write access inside a process is coordinated through `Mutex<Connection>` with `TransactionBehavior::Immediate` for short, deterministic transactions. **AI inference (ONNX Runtime / `llama-server`) is never executed while holding a database lock.**

## Security & Privacy Boundary

- All SQL statements use parameterized bindings (`rusqlite::params!`).
- **No generic SQL execution IPC command** is exposed to the Tauri desktop frontend.
- FTS5 user search queries are sanitized through `fts5_escape_query` to prevent FTS query syntax injection.
- **Encryption at rest**: The local SQLite database is **not** encrypted at rest (`encrypted_at_rest: false`), and this status is transparently surfaced in `database status` and the desktop Database & Backup panel.
