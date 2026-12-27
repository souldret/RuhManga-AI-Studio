//! Font discovery, bundled OFL Turkish starter font pack management, user-local font import,
//! real TTF/OTF `cmap` Turkish glyph coverage checking, and style-aware Turkish fallback.
//!
//! Creates and reuses a single `cosmic_text::FontSystem` + `SwashCache` across an entire session.
//! Never modifies Windows system fonts and never copies commercial/system fonts elsewhere.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use cosmic_text::{FontSystem, SwashCache, fontdb};
use directories::ProjectDirs;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tracing::warn;

use crate::config::{FontRole, FontSlant, FontWeight};
use crate::error::{TypesettingError, TypesettingResultError};
use crate::turkish::{TURKISH_CORE_CHARS, TURKISH_PUNCTUATION_AND_SYMBOLS};
use crate::types::{
    FontCoverageReport, FontDescriptor, FontSelection, FontSource, bytes_to_lower_hex,
};

/// Bundled font manifest format (`assets/fonts/manifest.json`).
#[derive(Debug, Deserialize)]
struct BundledFontManifest {
    fonts: Vec<BundledFontEntry>,
}

#[derive(Debug, Deserialize)]
struct BundledFontEntry {
    family: String,
    filename: String,
    license: String,
    sha256: String,
}

/// Default verified SIL OFL-1.1 Turkish-complete font family per semantic role.
#[must_use]
pub const fn default_family_for_role(role: FontRole) -> &'static str {
    match role {
        FontRole::Dialogue | FontRole::Shout | FontRole::Thought | FontRole::Whisper => {
            "Balsamiq Sans"
        }
        FontRole::Narration => "Patrick Hand",
        FontRole::System | FontRole::Fallback => "Roboto Condensed",
        FontRole::Effect => "Bangers",
    }
}

/// Centralized reusable font manager holding `cosmic_text::FontSystem`, `SwashCache`, and
/// indexed `FontDescriptor` metadata with real Turkish `cmap` coverage.
pub struct FontManager {
    font_system: FontSystem,
    swash_cache: SwashCache,
    descriptors: Vec<FontDescriptor>,
    /// Maps `fontdb::ID` -> index into `descriptors`.
    id_to_desc: HashMap<fontdb::ID, usize>,
    loaded_file_hashes: HashSet<String>,
    user_fonts_dir: Option<PathBuf>,
}

impl std::fmt::Debug for FontManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontManager")
            .field("registered_faces", &self.descriptors.len())
            .field("user_fonts_dir", &self.user_fonts_dir)
            .finish()
    }
}

impl FontManager {
    /// Initializes a reusable `FontManager` from bundled OFL Turkish fonts, user-imported local
    /// storage, optional custom directory, and optional OS system fonts.
    pub fn initialize(
        custom_fonts_dir: Option<&Path>,
        include_system_fonts: bool,
    ) -> TypesettingResultError<Self> {
        let mut db = fontdb::Database::new();
        let mut loaded_file_hashes = HashSet::new();
        let mut path_meta: HashMap<PathBuf, (FontSource, String, Option<String>)> = HashMap::new();

        // 1. Load bundled OFL-1.1 Turkish starter fonts (`assets/fonts/`).
        if let Some(bundled_dir) = discover_bundled_fonts_dir() {
            let manifest_licenses = load_bundled_manifest_licenses(&bundled_dir);
            load_font_directory(
                &mut db,
                &bundled_dir,
                FontSource::Bundled,
                &manifest_licenses,
                &mut loaded_file_hashes,
                &mut path_meta,
            );
        }

        // 2. Load user-imported local fonts from application local data directory.
        let user_fonts_dir = resolve_user_fonts_dir();
        if let Some(ref udir) = user_fonts_dir
            && udir.is_dir()
        {
            load_font_directory(
                &mut db,
                udir,
                FontSource::UserImported,
                &HashMap::new(),
                &mut loaded_file_hashes,
                &mut path_meta,
            );
        }

        // 3. Load explicit custom directory if supplied.
        if let Some(cdir) = custom_fonts_dir {
            if !cdir.is_dir() {
                return Err(TypesettingError::Font {
                    detail: format!("custom fonts directory `{}` does not exist", cdir.display()),
                });
            }
            load_font_directory(
                &mut db,
                cdir,
                FontSource::CustomDirectory,
                &HashMap::new(),
                &mut loaded_file_hashes,
                &mut path_meta,
            );
        }

        // 4. Optionally discover OS system fonts (never copies or mutates system font files!).
        if include_system_fonts {
            db.load_system_fonts();
        }

        // Build rich descriptors + verify real Turkish `cmap` coverage directly from each face!
        let mut descriptors = Vec::new();
        let mut id_to_desc = HashMap::new();
        let face_ids: Vec<fontdb::ID> = db.faces().map(|f| f.id).collect();

        for face_id in face_ids {
            let Some(face_info) = db.face(face_id) else {
                continue;
            };
            let family = face_info
                .families
                .first()
                .map_or_else(|| "Unknown".to_owned(), |(name, _)| name.clone());
            let postscript_name = if face_info.post_script_name.is_empty() {
                None
            } else {
                Some(face_info.post_script_name.clone())
            };
            let weight = face_info.weight.0;
            let slant = match face_info.style {
                fontdb::Style::Italic | fontdb::Style::Oblique => FontSlant::Italic,
                fontdb::Style::Normal => FontSlant::Normal,
            };
            let face_index = face_info.index;

            let (source, file_sha256, license, local_path) = match &face_info.source {
                fontdb::Source::File(p) => {
                    if let Some((src, sha, lic)) = path_meta.get(p) {
                        (
                            *src,
                            Some(sha.clone()),
                            lic.clone(),
                            Some(p.display().to_string()),
                        )
                    } else {
                        (
                            FontSource::WindowsSystem,
                            None,
                            None,
                            Some(p.display().to_string()),
                        )
                    }
                }
                fontdb::Source::Binary(_) | fontdb::Source::SharedFile(_, _) => {
                    (FontSource::Bundled, None, Some("OFL-1.1".to_owned()), None)
                }
            };

            let coverage = compute_face_turkish_coverage(&db, face_id);
            let idx = descriptors.len();
            descriptors.push(FontDescriptor {
                family,
                postscript_name,
                weight,
                slant,
                face_index,
                source,
                file_sha256,
                license,
                local_path,
                coverage,
            });
            id_to_desc.insert(face_id, idx);
        }

        let font_system = FontSystem::new_with_locale_and_db("tr-TR".to_owned(), db);
        let swash_cache = SwashCache::new();

        Ok(Self {
            font_system,
            swash_cache,
            descriptors,
            id_to_desc,
            loaded_file_hashes,
            user_fonts_dir,
        })
    }

    /// Mutable access to the single reused `cosmic_text::FontSystem`.
    pub fn font_system_mut(&mut self) -> &mut FontSystem {
        &mut self.font_system
    }

    /// Mutable access to both `FontSystem` and `SwashCache` for glyph rasterization.
    pub fn font_system_and_cache_mut(&mut self) -> (&mut FontSystem, &mut SwashCache) {
        (&mut self.font_system, &mut self.swash_cache)
    }

    /// Lists all discovered font faces sorted deterministically by family, weight, and slant.
    #[must_use]
    pub fn list_fonts(&self) -> Vec<&FontDescriptor> {
        let mut list: Vec<&FontDescriptor> = self.descriptors.iter().collect();
        list.sort_by(|a, b| {
            a.family
                .to_ascii_lowercase()
                .cmp(&b.family.to_ascii_lowercase())
                .then_with(|| a.weight.cmp(&b.weight))
                .then_with(|| format!("{:?}", a.slant).cmp(&format!("{:?}", b.slant)))
        });
        list
    }

    /// Finds all faces matching `family` (case-insensitive).
    #[must_use]
    pub fn inspect_family(&self, family: &str) -> Vec<&FontDescriptor> {
        let target = family.trim().to_ascii_lowercase();
        self.descriptors
            .iter()
            .filter(|d| d.family.to_ascii_lowercase() == target)
            .collect()
    }

    /// Checks whether a specific text string has 100% glyph coverage in `family` (real `cmap` query).
    #[must_use]
    pub fn missing_chars_for_family(&self, family: &str, text: &str) -> Vec<char> {
        let target = family.trim().to_ascii_lowercase();
        let db = self.font_system.db();
        let matching_ids: Vec<fontdb::ID> = db
            .faces()
            .filter(|f| {
                f.families
                    .iter()
                    .any(|(name, _)| name.to_ascii_lowercase() == target)
            })
            .map(|f| f.id)
            .collect();
        if matching_ids.is_empty() {
            return text.chars().filter(|c| !c.is_whitespace()).collect();
        }
        let mut missing = Vec::new();
        for ch in text.chars() {
            if ch.is_whitespace() || ch.is_control() {
                continue;
            }
            let covered = matching_ids
                .iter()
                .any(|&id| face_supports_char(db, id, ch));
            if !covered && !missing.contains(&ch) {
                missing.push(ch);
            }
        }
        missing
    }

    /// Resolves the best Turkish-capable font for `(requested_family, role, weight, slant, display_text)`.
    ///
    /// Policy:
    /// - If the requested font exists AND covers every character in `display_text` (including Turkish
    ///   diacritics), use it directly.
    /// - If the requested font is missing or lacks Turkish glyphs required by `display_text`, prefer a
    ///   whole-region Turkish-complete fallback (`Balsamiq Sans` / `Roboto Condensed`) so glyphs within
    ///   one bubble never mix mismatched font styles, recording `fallback_used = true` & `fallback_reason`!
    pub fn resolve_font_for_region(
        &self,
        requested_family: Option<&str>,
        role: FontRole,
        weight: FontWeight,
        slant: FontSlant,
        display_text: &str,
    ) -> TypesettingResultError<FontSelection> {
        let preferred_name = requested_family.unwrap_or_else(|| default_family_for_role(role));
        let fallback_reason: Option<String>;

        if let Some(best) = self.find_best_face(preferred_name, weight, slant) {
            let missing = self.missing_chars_for_family(&best.family, display_text);
            if missing.is_empty() {
                return Ok(FontSelection {
                    family: best.family.clone(),
                    weight: best.weight,
                    slant: best.slant,
                    face_index: best.face_index,
                    source: best.source,
                    file_sha256: best.file_sha256.clone(),
                    fallback_used: false,
                    fallback_reason: None,
                    fallback_families: Vec::new(),
                    faux_bold: weight.numeric() >= 700 && best.weight < 600,
                    faux_italic: slant == FontSlant::Italic && best.slant != FontSlant::Italic,
                });
            }
            fallback_reason = Some(format!(
                "requested font `{}` lacks required glyph(s) {:?}; switched whole region to Turkish-complete fallback",
                best.family, missing
            ));
        } else {
            fallback_reason = Some(format!(
                "requested font `{preferred_name}` not found in registry; using Turkish-complete fallback"
            ));
        }

        // Whole-region Turkish-capable fallback chain: role default -> Balsamiq Sans -> Roboto Condensed -> any Turkish-complete font.
        let mut chain = vec![
            default_family_for_role(role),
            "Balsamiq Sans",
            "Roboto Condensed",
            "Patrick Hand",
            "Arial",
            "Segoe UI",
        ];
        chain.dedup();

        for candidate in chain {
            if let Some(face) = self.find_best_face(candidate, weight, slant)
                && self
                    .missing_chars_for_family(&face.family, display_text)
                    .is_empty()
            {
                return Ok(FontSelection {
                    family: face.family.clone(),
                    weight: face.weight,
                    slant: face.slant,
                    face_index: face.face_index,
                    source: face.source,
                    file_sha256: face.file_sha256.clone(),
                    fallback_used: true,
                    fallback_reason,
                    fallback_families: vec![face.family.clone()],
                    faux_bold: weight.numeric() >= 700 && face.weight < 600,
                    faux_italic: slant == FontSlant::Italic && face.slant != FontSlant::Italic,
                });
            }
        }

        // Last resort: any registered Turkish-complete face.
        if let Some(any_tr) = self
            .descriptors
            .iter()
            .find(|d| d.coverage.turkish_core_complete)
        {
            return Ok(FontSelection {
                family: any_tr.family.clone(),
                weight: any_tr.weight,
                slant: any_tr.slant,
                face_index: any_tr.face_index,
                source: any_tr.source,
                file_sha256: any_tr.file_sha256.clone(),
                fallback_used: true,
                fallback_reason,
                fallback_families: vec![any_tr.family.clone()],
                faux_bold: weight.numeric() >= 700 && any_tr.weight < 600,
                faux_italic: slant == FontSlant::Italic && any_tr.slant != FontSlant::Italic,
            });
        }

        Err(TypesettingError::Font {
            detail: format!(
                "no Turkish-capable font available for `{preferred_name}` (loaded {} faces)",
                self.descriptors.len()
            ),
        })
    }

    fn find_best_face(
        &self,
        family: &str,
        weight: FontWeight,
        slant: FontSlant,
    ) -> Option<&FontDescriptor> {
        let target = family.trim().to_ascii_lowercase();
        let wanted_w = i32::from(weight.numeric());
        self.descriptors
            .iter()
            .filter(|d| d.family.to_ascii_lowercase() == target)
            .min_by_key(|d| {
                let slant_pen = if d.slant == slant { 0 } else { 10_000 };
                let weight_pen = (i32::from(d.weight) - wanted_w).abs();
                let bundled_pref = if d.source == FontSource::Bundled {
                    0
                } else {
                    1
                };
                (slant_pen, weight_pen, bundled_pref)
            })
    }

    /// Imports a local `.ttf` or `.otf` font into the application's own local font storage
    /// (NEVER modifies Windows system fonts!), validating format, SHA-256, and Turkish coverage.
    pub fn import_font_file(
        source_path: &Path,
        target_dir_override: Option<&Path>,
    ) -> TypesettingResultError<FontDescriptor> {
        if !source_path.is_file() {
            return Err(TypesettingError::Font {
                detail: format!("font file `{}` does not exist", source_path.display()),
            });
        }
        let ext = source_path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !matches!(ext.as_str(), "ttf" | "otf" | "ttc") {
            return Err(TypesettingError::Font {
                detail: format!(
                    "unsupported font extension `.{ext}` (supported: .ttf, .otf, .ttc)"
                ),
            });
        }

        let bytes =
            std::fs::read(source_path).map_err(|err| TypesettingError::io(source_path, err))?;
        if bytes.len() < 64 {
            return Err(TypesettingError::Font {
                detail: "font file is too small or corrupted".to_owned(),
            });
        }

        // Validate by loading into an isolated fontdb instance before copying!
        let mut probe_db = fontdb::Database::new();
        probe_db.load_font_data(bytes.clone());
        let first_face = probe_db
            .faces()
            .next()
            .ok_or_else(|| TypesettingError::Font {
                detail: format!(
                    "`{}` is not a valid TrueType/OpenType font file",
                    source_path.display()
                ),
            })?;
        let face_id = first_face.id;
        let family = first_face
            .families
            .first()
            .map_or_else(|| "Unknown".to_owned(), |(n, _)| n.clone());
        let postscript_name = if first_face.post_script_name.is_empty() {
            None
        } else {
            Some(first_face.post_script_name.clone())
        };
        let weight = first_face.weight.0;
        let slant = match first_face.style {
            fontdb::Style::Italic | fontdb::Style::Oblique => FontSlant::Italic,
            fontdb::Style::Normal => FontSlant::Normal,
        };
        let face_index = first_face.index;
        let coverage = compute_face_turkish_coverage(&probe_db, face_id);
        let sha = bytes_to_lower_hex(&Sha256::digest(&bytes));

        let dest_dir = match target_dir_override {
            Some(d) => d.to_path_buf(),
            None => resolve_user_fonts_dir().ok_or_else(|| TypesettingError::Font {
                detail: "could not determine local application font storage directory".to_owned(),
            })?,
        };
        std::fs::create_dir_all(&dest_dir).map_err(|err| TypesettingError::io(&dest_dir, err))?;

        let file_name = source_path
            .file_name()
            .ok_or_else(|| TypesettingError::Font {
                detail: "invalid font filename".to_owned(),
            })?;
        let dest_path = dest_dir.join(file_name);
        std::fs::write(&dest_path, &bytes).map_err(|err| TypesettingError::io(&dest_path, err))?;

        Ok(FontDescriptor {
            family,
            postscript_name,
            weight,
            slant,
            face_index,
            source: FontSource::UserImported,
            file_sha256: Some(sha),
            license: None,
            local_path: Some(dest_path.display().to_string()),
            coverage,
        })
    }

    #[must_use]
    pub fn descriptor_for_id(&self, id: fontdb::ID) -> Option<&FontDescriptor> {
        self.id_to_desc
            .get(&id)
            .and_then(|&idx| self.descriptors.get(idx))
    }

    #[must_use]
    pub fn loaded_file_count(&self) -> usize {
        self.loaded_file_hashes.len()
    }
}

/// Discovers `assets/fonts/` relative to executable or current working directory / workspace root.
#[must_use]
pub fn discover_bundled_fonts_dir() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("assets").join("fonts");
        if sibling.is_dir() {
            return Some(sibling);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let direct = cwd.join("assets").join("fonts");
        if direct.is_dir() {
            return Some(direct);
        }
        for anc in cwd.ancestors().skip(1).take(5) {
            let cand = anc.join("assets").join("fonts");
            if cand.is_dir() {
                return Some(cand);
            }
        }
    }
    None
}

#[must_use]
pub fn resolve_user_fonts_dir() -> Option<PathBuf> {
    ProjectDirs::from("com", "RuhManga", "RuhManga-AI-Studio")
        .map(|d| d.data_local_dir().join("fonts"))
}

fn load_bundled_manifest_licenses(dir: &Path) -> HashMap<String, (String, String)> {
    let mut map = HashMap::new();
    let mpath = dir.join("manifest.json");
    if let Ok(raw) = std::fs::read_to_string(&mpath)
        && let Ok(parsed) = serde_json::from_str::<BundledFontManifest>(&raw)
    {
        for entry in parsed.fonts {
            map.insert(entry.filename, (entry.license, entry.sha256));
            let _ = entry.family;
        }
    }
    map
}

fn load_font_directory(
    db: &mut fontdb::Database,
    dir: &Path,
    source: FontSource,
    manifest_info: &HashMap<String, (String, String)>,
    seen_hashes: &mut HashSet<String>,
    path_meta: &mut HashMap<PathBuf, (FontSource, String, Option<String>)>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
                    matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")
                })
        })
        .collect();
    paths.sort();

    for path in paths {
        let Ok(bytes) = std::fs::read(&path) else {
            warn!(path = %path.display(), "Skipping unreadable font file");
            continue;
        };
        let sha = bytes_to_lower_hex(&Sha256::digest(&bytes));
        if !seen_hashes.insert(sha.clone()) {
            // Skip duplicate font binaries cleanly!
            continue;
        }

        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let license = if let Some((lic, expected_sha)) = manifest_info.get(fname) {
            if !sha.eq_ignore_ascii_case(expected_sha) {
                warn!(
                    file = fname,
                    expected = expected_sha,
                    actual = sha,
                    "Bundled font SHA-256 mismatch; skipping untrusted font file"
                );
                continue;
            }
            Some(lic.clone())
        } else {
            None
        };

        if db.load_font_file(&path).is_ok() {
            path_meta.insert(path, (source, sha, license));
        } else {
            warn!(path = %path.display(), "Skipping invalid/corrupted font file");
        }
    }
}

fn compute_face_turkish_coverage(db: &fontdb::Database, id: fontdb::ID) -> FontCoverageReport {
    use cosmic_text::skrifa::{FontRef, MetadataProvider as _};

    let mut missing_tr = Vec::new();
    let mut missing_sym = Vec::new();
    db.with_face_data(id, |data, face_index| {
        if let Ok(face) = FontRef::from_index(data, face_index) {
            let charmap = face.charmap();
            for &ch in TURKISH_CORE_CHARS {
                if charmap.map(ch).is_none_or(|g| g.to_u32() == 0) {
                    missing_tr.push(ch);
                }
            }
            for &ch in TURKISH_PUNCTUATION_AND_SYMBOLS {
                if charmap.map(ch).is_none_or(|g| g.to_u32() == 0) {
                    missing_sym.push(ch);
                }
            }
        }
    });
    FontCoverageReport {
        turkish_core_complete: missing_tr.is_empty(),
        turkish_punctuation_complete: missing_sym.is_empty(),
        missing_turkish_chars: missing_tr,
        missing_symbol_chars: missing_sym,
    }
}

fn face_supports_char(db: &fontdb::Database, id: fontdb::ID, ch: char) -> bool {
    use cosmic_text::skrifa::{FontRef, MetadataProvider as _};

    let mut supported = false;
    db.with_face_data(id, |data, face_index| {
        if let Ok(face) = FontRef::from_index(data, face_index) {
            supported = face.charmap().map(ch).is_some_and(|g| g.to_u32() != 0);
        }
    });
    supported
}
