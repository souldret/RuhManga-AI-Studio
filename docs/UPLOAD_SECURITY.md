# Publication & Upload Security Architecture

## 1. Local Filesystem & Asset Safety

- **No Source/Master Mutation**: `guard_no_source_or_master_alias` rejects any export destination that equals, contains, or lies inside an Original Source or Translated Master path.
- **Path Traversal Protection**: `assets::resolve_safe_storage_path` rejects absolute paths, `..`, and non-normal components in branding storage references.
- **Magic-Byte Content Validation**: Imported branding assets are validated by real image decoding (capped at 64 MiB), never trusting file extensions.
- **In-Use Deletion Protection**: Assets referenced by profiles, templates, or historical publications cannot be deleted while referenced.

## 2. Credential & Secret Hygiene

- **Zero Plaintext Storage**: API keys, passwords, tokens, and session secrets are NEVER stored in SQLite tables, JSON settings, `PublicationManifest`, frontend Zustand stores, `localStorage`, or logs.
- **No Plaintext Fallback**: `NoPlaintextCredentialStore` refuses `store_token` with `PublicationError::CredentialStoreUnavailable` rather than falling back to plaintext files.
- **Redaction**: `redact_secret` and `redact_url_userinfo` strip tokens and embedded `user:pass@` before any error or log formatting.

## 3. Network & Upload Policy

- **Offline-First Default**: Local publication preparation and export perform zero network activity.
- **HTTPS & Origin Enforcement**: `UploadSecurityPolicy` enforces `https://`, TLS verification enabled, exact origin matching (`https://ruhmanga.net`), no unapproved cross-origin redirects, bounded concurrency (`max_parallel_uploads = 2`), explicit request timeouts, explicit user authorization, and **draft-first** publication (`draft_first_only = true`).
- **Idempotency Tracking**: `publication_upload_attempts` records `publication_id`, `package_checksum`, `request_identity`, `idempotency_key`, `remote_draft_identity`, and `last_confirmed_remote_state` to block accidental duplicate uploads.
