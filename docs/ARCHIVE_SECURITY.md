# Archive Security Specification (`crates/batch/src/archive.rs`)

All `.zip` and `.cbz` archives are treated as untrusted input.

## Path & Entry Validation

Every central-directory entry is inspected before any byte is written:
- Rejects `ZipFile::enclosed_name().is_none()` **plus** explicit Windows/NTFS checks:
  - Unix & Windows traversal (`../`, `..\`, `.`, `..`, empty path segments).
  - Absolute paths (`/etc/...`), UNC paths (`\\server\share\...`, `//server/share/...`), and drive-qualified or drive-relative paths (`C:\...`, `C:relative.png`).
  - NTFS Alternate Data Streams (`:` in any component).
  - Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM0`–`COM9`, `LPT0`–`LPT9`, with or without extensions).
  - Trailing dots or spaces on path components, invalid Windows filename characters (`< > " | ? *`), embedded NUL bytes, and excessive component/path lengths.
- Rejects symbolic links (`file.is_symlink()`), special Unix file modes, encrypted entries (`file.encrypted()`), empty archives (`0` entries), duplicate entries, and case-insensitive / Unicode NFC filename collisions.
- Ignores OS metadata (`__MACOSX/`, `Thumbs.db`, `desktop.ini`, `.DS_Store`, `._*`) and never auto-extracts nested archives (`.zip`, `.cbz`, `.rar`, `.cbr`, `.7z`, `.tar`).

## Resource & ZIP Bomb Protection

Default configurable `ArchiveLimits`:
- `max_archive_file_size_bytes`: `2 GiB`
- `max_entries`: `5,000`
- `max_single_entry_uncompressed_bytes`: `100 MiB`
- `max_total_extracted_bytes`: `10 GiB`
- `max_compression_ratio`: `200` (enforced on entries ≥ 64 KiB alongside actual byte streaming caps)
- `min_free_disk_reserve_bytes`: `512 MiB`

**Stream-capped extraction**: Extraction never trusts the archive header's declared uncompressed size alone. Every entry is read in bounded chunks (`64 KiB`) counting actual written bytes, stopping immediately if per-entry or total byte limits or cancellation flags are hit.

Extracted images are stored under internal sanitized names (`e00001_<hash>.<ext>`) strictly inside the staging root; original archive filenames are retained as metadata only. Failed or cancelled extractions delete the staging directory and commit zero records.
