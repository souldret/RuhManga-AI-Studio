//! Single source of truth for application identity and version metadata.

use serde::Serialize;

/// Human-readable application name.
pub const APP_NAME: &str = "RuhManga AI Studio";

/// Canonical lowercase binary / identifier slug.
pub const APP_SLUG: &str = "ruhmanga";

/// Workspace package version resolved at compile time from `Cargo.toml`.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Short application description.
pub const APP_DESCRIPTION: &str =
    "Local-first, Rust-powered manga, manhwa, and manhua translation studio";

/// Rust edition targeted by the workspace.
pub const RUST_EDITION: &str = "2024";

/// Minimum Supported Rust Version (MSRV) policy for the workspace.
///
/// Bumped from 1.85 to 1.92 in Task 002 to match `ort = "=2.0.0-rc.15"`
/// (`ort-sys = "=2.0.0-rc.15"`), which targets ONNX Runtime 1.31 (`api-31`)
/// with dynamic loading and Windows x64 CUDA 13 support.
pub const MSRV: &str = "1.92";

/// Immutable snapshot of application metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AppMetadata {
    pub name: &'static str,
    pub slug: &'static str,
    pub version: &'static str,
    pub description: &'static str,
    pub rust_edition: &'static str,
    pub msrv: &'static str,
}

/// Returns the canonical application metadata sourced from compile-time constants.
#[must_use]
pub const fn app_metadata() -> AppMetadata {
    AppMetadata {
        name: APP_NAME,
        slug: APP_SLUG,
        version: APP_VERSION,
        description: APP_DESCRIPTION,
        rust_edition: RUST_EDITION,
        msrv: MSRV,
    }
}

/// Formats a single-line version banner for CLI and diagnostic outputs.
#[must_use]
pub fn version_banner() -> String {
    format!("{APP_NAME} v{APP_VERSION}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_uses_non_empty_canonical_values() {
        let meta = app_metadata();
        assert_eq!(meta.name, "RuhManga AI Studio");
        assert_eq!(meta.slug, "ruhmanga");
        assert_eq!(meta.version, env!("CARGO_PKG_VERSION"));
        assert!(!meta.version.is_empty());
        assert_eq!(meta.rust_edition, "2024");
        assert_eq!(meta.msrv, "1.92");
    }

    #[test]
    fn version_banner_contains_name_and_version() {
        let banner = version_banner();
        assert!(banner.contains(APP_NAME));
        assert!(banner.contains(APP_VERSION));
        assert_eq!(banner, format!("RuhManga AI Studio v{APP_VERSION}"));
    }
}
