# Website Integration Status (`https://ruhmanga.net`)

## 1. Discovery Result: `NOT CONFIGURED / LOCAL EXPORT ONLY`

Audit of the entire repository and documentation confirmed that **no official or verified `ruhmanga.net` upload API specification, CMS/panel schema, authentication contract, or credentials exist in the workspace**.

Per Task 016 security rules:
- No endpoints were guessed or fabricated (no invented `/api/upload-chapter` or admin routes).
- No live requests, probes, scans, or uploads were performed against `https://ruhmanga.net`.
- Production builds default honestly to `LocalExportOnlyAdapter` (`WebsiteIntegrationMode::LocalExportOnly`), and both CLI (`ruhmanga publication website`) and Desktop (`Yayın Merkezi -> Site Bağlantısı`) clearly report `Yapılandırılmadı — Yalnızca Yerel Dışa Aktarma`.

## 2. Adapter Contract (`WebsiteAdapter`)

`crates/publication/src/website.rs` defines the clean, typed adapter interface ready for a future verified integration without a heavy generic plugin framework:

- `check_connection`, `get_capabilities`
- `resolve_series`, `resolve_chapter`
- `validate_upload_requirements`
- `prepare_draft`, `upload_images`, `verify_remote_images`, `finalize_draft`, `get_remote_publication_status`

## 3. Isolated Test-Only Mock Verification

`website::mock_testing::MockWebsiteAdapter` is used exclusively in automated tests (never registered in production or presented as `ruhmanga.net`) to verify:
- Explicit user authorization enforcement
- Authentication failure handling
- Timeout handling
- Cooperative cancellation during upload
- Draft-first default (`remote_status == "draft"`)
- Duplicate upload prevention via `publication_upload_attempts`

## 4. Requirements to Enable Real `ruhmanga.net` Upload

1. Official/verified `ruhmanga.net` API documentation (CMS/panel type and exact endpoint contracts).
2. Verified series/chapter lookup schema and image upload limits/format rules.
3. Scoped API token authentication specification + OS Credential Manager wiring.
4. Draft-first creation, idempotency-key support, and post-upload remote checksum/page-count verification endpoints.
