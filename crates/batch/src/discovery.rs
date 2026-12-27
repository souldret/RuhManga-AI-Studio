//! Safe recursive folder/archive discovery with symlink/junction cycle protection, ignored
//! system/output folders, bounded traversal depth/file counts, and cancellation.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::DiscoveryLimits;
use crate::error::{BatchError, BatchResult};
use crate::types::{ImportIssue, ImportIssueKind, ImportIssueSeverity};

/// A discovered chapter source before archive extraction/content validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveredUnitSource {
    /// Images residing directly in one folder (folder or selected image list).
    Folder { images: Vec<PathBuf> },
    /// A `.zip` or `.cbz` archive.
    Archive { archive_path: PathBuf, is_cbz: bool },
}

/// One proposed chapter unit discovered from inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredUnit {
    pub unit_key: String,
    pub label: String,
    pub grouping_source: crate::state::GroupingSource,
    pub grouping_ambiguous: bool,
    pub source_hint: String,
    pub source: DiscoveredUnitSource,
}

/// Raw discovery result before archive inspection and image validation.
#[derive(Debug, Clone)]
pub struct DiscoveryOutput {
    pub units: Vec<DiscoveredUnit>,
    pub unsupported_files: Vec<(String, String, String)>,
    pub issues: Vec<ImportIssue>,
    pub source_kind: crate::types::ImportSourceKind,
    pub source_root: String,
    pub discovered_files_scanned: usize,
}

fn push_issue(
    issues: &mut Vec<ImportIssue>,
    kind: ImportIssueKind,
    severity: ImportIssueSeverity,
    message: impl Into<String>,
    source: Option<String>,
) {
    issues.push(ImportIssue {
        kind,
        severity,
        message: message.into(),
        source,
        page_candidate_id: None,
        chapter_key: None,
    });
}

fn is_ignored_dir_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if name.starts_with('.') || lower == "__macosx" || lower == "node_modules" {
        return true;
    }
    matches!(
        lower.as_str(),
        "thumbs"
            | "thumbnails"
            | "thumbs.db"
            | "preview"
            | "previews"
            | "assets"
            | "translated"
            | "output"
            | "outputs"
            | "export"
            | "exports"
            | "batch_export"
    )
}

fn is_ignored_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with('.')
        || lower == "thumbs.db"
        || lower == "desktop.ini"
        || name.starts_with("._")
        || name.ends_with('~')
        || lower.ends_with(".tmp")
        || lower.ends_with(".bak")
}

/// Discovers chapter units from explicit files/folders/archives.
pub fn discover_sources(
    input_paths: &[PathBuf],
    recursive: bool,
    limits: &DiscoveryLimits,
    cancelled: &dyn Fn() -> bool,
) -> BatchResult<DiscoveryOutput> {
    limits.validate()?;
    if input_paths.is_empty() {
        return Err(BatchError::invalid_input(
            "at least one input image, folder, or archive path is required",
        ));
    }

    let mut units: Vec<DiscoveredUnit> = Vec::new();
    let mut unsupported_files: Vec<(String, String, String)> = Vec::new();
    let mut issues: Vec<ImportIssue> = Vec::new();
    let mut scanned = 0usize;
    let mut single_images: Vec<PathBuf> = Vec::new();
    let mut folders_selected = 0usize;
    let mut archives_selected = 0usize;
    let mut single_images_selected = 0usize;
    let mut unit_counter = 0usize;

    for raw_path in input_paths {
        if cancelled() {
            return Err(BatchError::Cancelled);
        }
        let path = raw_path;
        let meta = fs::symlink_metadata(path).map_err(|e| {
            BatchError::invalid_input(format!(
                "input path `{}` is unreadable: {e}",
                path.display()
            ))
        })?;
        if meta.file_type().is_symlink() {
            push_issue(
                &mut issues,
                ImportIssueKind::SymlinkSkipped,
                ImportIssueSeverity::Warning,
                "Selected input path is a symlink/junction and was skipped.",
                Some(path.display().to_string()),
            );
            continue;
        }
        if meta.is_dir() {
            folders_selected += 1;
            let mut visited = HashSet::new();
            let mut by_parent: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
            walk_folder(
                path,
                0,
                recursive,
                limits,
                &mut visited,
                &mut by_parent,
                &mut units,
                &mut unsupported_files,
                &mut issues,
                &mut scanned,
                cancelled,
            )?;
            // Stable unit ordering: folder path natural ordering (UTF-16 safe via lossy label).
            let mut parents: Vec<PathBuf> = by_parent.keys().cloned().collect();
            parents.sort_by(|a, b| {
                crate::ordering::natural_cmp(&a.display().to_string(), &b.display().to_string())
            });
            for parent in parents {
                if cancelled() {
                    return Err(BatchError::Cancelled);
                }
                let Some(images) = by_parent.remove(&parent) else {
                    continue;
                };
                if images.is_empty() {
                    continue;
                }
                unit_counter += 1;
                let folder_name = parent
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("Chapter {unit_counter}"));
                let ambiguous = crate::ordering::detect_ambiguous_part_name(&folder_name).is_some();
                if ambiguous {
                    push_issue(
                        &mut issues,
                        ImportIssueKind::AmbiguousGrouping,
                        ImportIssueSeverity::Warning,
                        format!(
                            "`{folder_name}` looks like a split part; confirm merge/split grouping before import."
                        ),
                        Some(parent.display().to_string()),
                    );
                }
                units.push(DiscoveredUnit {
                    unit_key: format!("disc-{unit_counter:04}"),
                    label: folder_name,
                    grouping_source: crate::state::GroupingSource::Folder,
                    grouping_ambiguous: ambiguous,
                    source_hint: parent.display().to_string(),
                    source: DiscoveredUnitSource::Folder { images },
                });
            }
        } else if meta.is_file() {
            scanned += 1;
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
                .to_owned();
            if scanned > limits.max_files_scanned {
                return Err(BatchError::invalid_input(format!(
                    "discovery scanned more than {} files (limit max_files_scanned)",
                    limits.max_files_scanned
                )));
            }
            if is_ignored_file_name(&name) {
                push_issue(
                    &mut issues,
                    ImportIssueKind::IgnoredSystemFile,
                    ImportIssueSeverity::Info,
                    format!("System/temporary file `{name}` ignored."),
                    Some(path.display().to_string()),
                );
                continue;
            }
            let ext = crate::archive::lowercase_extension(&name).unwrap_or_default();
            if crate::archive::is_supported_image_extension(&ext) {
                single_images_selected += 1;
                single_images.push(path.clone());
            } else if crate::archive::is_zip_or_cbz_path(path) {
                archives_selected += 1;
                add_archive_unit(path, &name, &mut units, &mut issues, &mut unit_counter);
            } else {
                let reason = if matches!(ext.as_str(), "rar" | "cbr" | "7z" | "tar" | "gz") {
                    format!("Archive format `.{ext}` is not supported (only ZIP/CBZ).")
                } else {
                    format!(
                        "Unsupported file type `.{}`.",
                        if ext.is_empty() { "?" } else { &ext }
                    )
                };
                if matches!(ext.as_str(), "rar" | "cbr" | "7z" | "tar" | "gz") {
                    push_issue(
                        &mut issues,
                        ImportIssueKind::UnsupportedArchive,
                        ImportIssueSeverity::Warning,
                        reason.clone(),
                        Some(path.display().to_string()),
                    );
                }
                unsupported_files.push((path.display().to_string(), name, reason));
            }
        } else {
            return Err(BatchError::invalid_input(format!(
                "input path `{}` is neither a regular file nor a directory",
                path.display()
            )));
        }
    }

    if !single_images.is_empty() {
        let mut sorted = single_images;
        sorted.sort_by(|a, b| {
            let an = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let bn = b.file_name().and_then(|n| n.to_str()).unwrap_or("");
            crate::ordering::natural_cmp(an, bn)
        });
        unit_counter += 1;
        let label = "Chapter 1".to_owned();
        units.insert(
            0,
            DiscoveredUnit {
                unit_key: format!("disc-{unit_counter:04}"),
                label,
                grouping_source: crate::state::GroupingSource::SelectedImages,
                grouping_ambiguous: false,
                source_hint: "selected-images".to_owned(),
                source: DiscoveredUnitSource::Folder { images: sorted },
            },
        );
    }

    let source_kind = match (
        folders_selected,
        archives_selected,
        single_images_selected,
        units.len(),
    ) {
        (0, 0, 1, _) => crate::types::ImportSourceKind::SingleImage,
        (0, 0, n, _) if n > 1 => crate::types::ImportSourceKind::MultipleImages,
        (1, 0, 0, _) => crate::types::ImportSourceKind::Folder,
        (n, 0, 0, _) if n > 1 => crate::types::ImportSourceKind::MultipleFolders,
        (0, _, 0, _) => {
            let all_cbz = units.iter().all(|u| {
                matches!(
                    &u.source,
                    DiscoveredUnitSource::Archive { is_cbz: true, .. }
                )
            });
            if all_cbz && !units.is_empty() {
                crate::types::ImportSourceKind::CbzArchive
            } else {
                crate::types::ImportSourceKind::ZipArchive
            }
        }
        _ => crate::types::ImportSourceKind::Mixed,
    };
    let source_root = input_paths
        .first()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    Ok(DiscoveryOutput {
        units,
        unsupported_files,
        issues,
        source_kind,
        source_root,
        discovered_files_scanned: scanned,
    })
}

fn add_archive_unit(
    path: &Path,
    name: &str,
    units: &mut Vec<DiscoveredUnit>,
    issues: &mut Vec<ImportIssue>,
    unit_counter: &mut usize,
) {
    *unit_counter += 1;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name)
        .to_owned();
    let ambiguous = crate::ordering::detect_ambiguous_part_name(name).is_some();
    if ambiguous {
        push_issue(
            issues,
            ImportIssueKind::AmbiguousGrouping,
            ImportIssueSeverity::Warning,
            format!(
                "`{name}` looks like a split part (`chapter_15_part_N`); confirm merge/split grouping before import."
            ),
            Some(path.display().to_string()),
        );
    }
    let is_cbz = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cbz"));
    units.push(DiscoveredUnit {
        unit_key: format!("disc-{:04}", *unit_counter),
        label: stem,
        grouping_source: crate::state::GroupingSource::Archive,
        grouping_ambiguous: ambiguous,
        source_hint: path.display().to_string(),
        source: DiscoveredUnitSource::Archive {
            archive_path: path.to_path_buf(),
            is_cbz,
        },
    });
}

#[allow(clippy::too_many_arguments)]
fn walk_folder(
    dir: &Path,
    depth: usize,
    recursive: bool,
    limits: &DiscoveryLimits,
    visited: &mut HashSet<PathBuf>,
    by_parent: &mut BTreeMap<PathBuf, Vec<PathBuf>>,
    units: &mut Vec<DiscoveredUnit>,
    unsupported_files: &mut Vec<(String, String, String)>,
    issues: &mut Vec<ImportIssue>,
    scanned: &mut usize,
    cancelled: &dyn Fn() -> bool,
) -> BatchResult<()> {
    if cancelled() {
        return Err(BatchError::Cancelled);
    }
    if depth > limits.max_recursion_depth {
        push_issue(
            issues,
            ImportIssueKind::LimitReached,
            ImportIssueSeverity::Warning,
            format!(
                "Folder recursion depth limit ({}) reached; deeper folders skipped.",
                limits.max_recursion_depth
            ),
            Some(dir.display().to_string()),
        );
        return Ok(());
    }
    // Cycle protection: never traverse the same canonical directory twice (covers junctions).
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if !visited.insert(canonical) {
        push_issue(
            issues,
            ImportIssueKind::LimitReached,
            ImportIssueSeverity::Warning,
            "Directory cycle/junction already visited; skipped to prevent infinite recursion.",
            Some(dir.display().to_string()),
        );
        return Ok(());
    }
    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(err) => {
            push_issue(
                issues,
                ImportIssueKind::PermissionDenied,
                ImportIssueSeverity::Warning,
                format!("Folder is unreadable and was skipped: {err}"),
                Some(dir.display().to_string()),
            );
            return Ok(());
        }
    };
    let mut entries: Vec<PathBuf> = Vec::new();
    for entry in read_dir {
        if cancelled() {
            return Err(BatchError::Cancelled);
        }
        match entry {
            Ok(e) => entries.push(e.path()),
            Err(err) => push_issue(
                issues,
                ImportIssueKind::PermissionDenied,
                ImportIssueSeverity::Warning,
                format!("Directory entry unreadable: {err}"),
                Some(dir.display().to_string()),
            ),
        }
    }
    entries.sort_by(|a, b| {
        crate::ordering::natural_cmp(
            &a.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            &b.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )
    });

    for path in entries {
        if cancelled() {
            return Err(BatchError::Cancelled);
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(err) => {
                push_issue(
                    issues,
                    ImportIssueKind::PermissionDenied,
                    ImportIssueSeverity::Warning,
                    format!("Path metadata unreadable: {err}"),
                    Some(path.display().to_string()),
                );
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            push_issue(
                issues,
                ImportIssueKind::SymlinkSkipped,
                ImportIssueSeverity::Warning,
                format!("Symlink/junction `{name}` skipped."),
                Some(path.display().to_string()),
            );
            continue;
        }
        if meta.is_dir() {
            if is_ignored_dir_name(&name) {
                continue;
            }
            if recursive {
                walk_folder(
                    &path,
                    depth + 1,
                    recursive,
                    limits,
                    visited,
                    by_parent,
                    units,
                    unsupported_files,
                    issues,
                    scanned,
                    cancelled,
                )?;
            }
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        *scanned += 1;
        if *scanned > limits.max_files_scanned {
            return Err(BatchError::invalid_input(format!(
                "discovery scanned more than {} files (limit max_files_scanned)",
                limits.max_files_scanned
            )));
        }
        if is_ignored_file_name(&name) {
            push_issue(
                issues,
                ImportIssueKind::IgnoredSystemFile,
                ImportIssueSeverity::Info,
                format!("System/temporary file `{name}` ignored."),
                Some(path.display().to_string()),
            );
            continue;
        }
        let ext = crate::archive::lowercase_extension(&name).unwrap_or_default();
        if crate::archive::is_supported_image_extension(&ext) {
            let parent = path.parent().unwrap_or(dir).to_path_buf();
            by_parent.entry(parent).or_default().push(path);
        } else if crate::archive::is_zip_or_cbz_path(&path) {
            let mut counter = units.len() + 1;
            add_archive_unit(&path, &name, units, issues, &mut counter);
        } else if matches!(ext.as_str(), "rar" | "cbr" | "7z" | "tar" | "gz") {
            let reason = format!("Archive format `.{ext}` is not supported (only ZIP/CBZ).");
            push_issue(
                issues,
                ImportIssueKind::UnsupportedArchive,
                ImportIssueSeverity::Warning,
                reason.clone(),
                Some(path.display().to_string()),
            );
            unsupported_files.push((path.display().to_string(), name, reason));
        } else if unsupported_files.len() < 500 {
            unsupported_files.push((
                path.display().to_string(),
                name,
                format!(
                    "Unsupported file type `.{}`.",
                    if ext.is_empty() { "?" } else { &ext }
                ),
            ));
        }
    }
    Ok(())
}
