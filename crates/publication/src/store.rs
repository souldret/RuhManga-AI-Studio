//! Persistent SQLite store for Task 016 publication tables (Migration 0006).
//!
//! Handles profiles, seasonal templates, series settings, branding assets, publication plans,
//! publication records, append-only history events, page checkpoints, asset references, and
//! upload attempt metadata. Never stores credentials or secrets.

use ruhmanga_storage::rusqlite::{OptionalExtension, params};
use ruhmanga_storage::{StorageDatabase, StorageError, now_unix_ms};

use crate::config::{
    PublicationProfileConfig, PublicationProfilePatch, PublicationTemplate,
    SeasonalTemplateCategory, SeasonalTemplateConfig,
};
use crate::error::{PublicationError, PublicationResult};
use crate::profiles::{builtin_profiles, builtin_templates};
use crate::types::{
    AssetType, BrandingAsset, BrandingAssetUsage, PublicationCheckpoint, PublicationEvent,
    PublicationHistoryEntry, PublicationPage, PublicationPlan, PublicationProfile,
    PublicationReadiness, PublicationRecord, PublicationStatus, PublicationWarning, ReviewStatus,
    SeriesPublicationSettings,
};

fn db_err(err: ruhmanga_storage::rusqlite::Error) -> PublicationError {
    PublicationError::Storage(StorageError::from_rusqlite(err))
}

fn parse_readiness(raw: &str) -> PublicationReadiness {
    match raw {
        "ready" => PublicationReadiness::Ready,
        "ready_with_review" => PublicationReadiness::ReadyWithReview,
        "blocked" => PublicationReadiness::Blocked,
        _ => PublicationReadiness::Incomplete,
    }
}

/// Ensures the 5 built-in profiles and 6 built-in seasonal templates exist (idempotent).
pub fn seed_builtins(db: &StorageDatabase) -> PublicationResult<()> {
    let now = now_unix_ms();
    let profiles = builtin_profiles(now);
    let templates = builtin_templates(now);
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        for p in &profiles {
            let cfg_json =
                serde_json::to_string(&p.config).map_err(PublicationError::serialization)?;
            tx.execute(
                "INSERT OR IGNORE INTO publication_profiles
                 (profile_id, name, description, is_builtin, revision, config_json, created_unix_ms, updated_unix_ms)
                 VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7)",
                params![
                    p.profile_id,
                    p.name,
                    p.description,
                    i64::from(p.revision),
                    cfg_json,
                    p.created_unix_ms as i64,
                    p.updated_unix_ms as i64,
                ],
            )
            .map_err(db_err)?;
        }
        for t in &templates {
            let cfg_json =
                serde_json::to_string(&t.config).map_err(PublicationError::serialization)?;
            tx.execute(
                "INSERT OR IGNORE INTO publication_templates
                 (template_id, name, category, description, is_builtin, revision, config_json, created_unix_ms, updated_unix_ms)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8)",
                params![
                    t.template_id,
                    t.name,
                    t.category.as_str(),
                    t.description,
                    i64::from(t.revision),
                    cfg_json,
                    t.created_unix_ms as i64,
                    t.updated_unix_ms as i64,
                ],
            )
            .map_err(db_err)?;
        }
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Profiles & templates
// ---------------------------------------------------------------------------

pub fn list_profiles(db: &StorageDatabase) -> PublicationResult<Vec<PublicationProfile>> {
    seed_builtins(db)?;
    let rows = db.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT profile_id, name, description, is_builtin, revision, config_json, created_unix_ms, updated_unix_ms
                     FROM publication_profiles
                     ORDER BY is_builtin DESC, name ASC",
                )
                .map_err(StorageError::from_rusqlite)?;
            let mapped = stmt
                .query_map([], |row| {
                    let cfg_str: String = row.get(5)?;
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)? != 0,
                        row.get::<_, i64>(4)?.max(1) as u32,
                        cfg_str,
                        row.get::<_, i64>(6)?.max(0) as u64,
                        row.get::<_, i64>(7)?.max(0) as u64,
                    ))
                })
                .map_err(StorageError::from_rusqlite)?;
            let mut raw = Vec::new();
            for item in mapped {
                raw.push(item.map_err(StorageError::from_rusqlite)?);
            }
            Ok(raw)
        })?;
    let mut out = Vec::with_capacity(rows.len());
    for (profile_id, name, description, is_builtin, revision, cfg_str, created, updated) in rows {
        let config: PublicationProfileConfig =
            serde_json::from_str(&cfg_str).map_err(PublicationError::serialization)?;
        out.push(PublicationProfile {
            profile_id,
            name,
            description,
            is_builtin,
            revision,
            config,
            created_unix_ms: created,
            updated_unix_ms: updated,
        });
    }
    Ok(out)
}

pub fn get_profile(
    db: &StorageDatabase,
    profile_id: &str,
) -> PublicationResult<PublicationProfile> {
    seed_builtins(db)?;
    let opt = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT profile_id, name, description, is_builtin, revision, config_json, created_unix_ms, updated_unix_ms
                 FROM publication_profiles WHERE profile_id = ?1",
                params![profile_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)? != 0,
                        row.get::<_, i64>(4)?.max(1) as u32,
                        row.get::<_, String>(5)?,
                        row.get::<_, i64>(6)?.max(0) as u64,
                        row.get::<_, i64>(7)?.max(0) as u64,
                    ))
                },
            )
            .optional()
            .map_err(StorageError::from_rusqlite)
        })
        .map_err(PublicationError::from)?;
    let Some((profile_id, name, description, is_builtin, revision, cfg_str, created, updated)) =
        opt
    else {
        return Err(PublicationError::not_found(
            "publication_profile",
            profile_id,
        ));
    };
    let config: PublicationProfileConfig =
        serde_json::from_str(&cfg_str).map_err(PublicationError::serialization)?;
    Ok(PublicationProfile {
        profile_id,
        name,
        description,
        is_builtin,
        revision,
        config,
        created_unix_ms: created,
        updated_unix_ms: updated,
    })
}

pub fn insert_profile(
    db: &StorageDatabase,
    profile_id: &str,
    name: &str,
    description: &str,
    config: &PublicationProfileConfig,
) -> PublicationResult<PublicationProfile> {
    seed_builtins(db)?;
    config.validate()?;
    let now = now_unix_ms();
    let cfg_json = serde_json::to_string(config).map_err(PublicationError::serialization)?;
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        tx.execute(
            "INSERT INTO publication_profiles
             (profile_id, name, description, is_builtin, revision, config_json, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, 0, 1, ?4, ?5, ?6)",
            params![profile_id, name, description, cfg_json, now as i64, now as i64],
        )
        .map_err(db_err)?;
        Ok(())
    })?;
    get_profile(db, profile_id)
}

pub fn update_profile(
    db: &StorageDatabase,
    profile_id: &str,
    name: Option<&str>,
    description: Option<&str>,
    config: &PublicationProfileConfig,
) -> PublicationResult<PublicationProfile> {
    config.validate()?;
    let existing = get_profile(db, profile_id)?;
    let next_rev = existing.revision.saturating_add(1);
    let now = now_unix_ms();
    let final_name = name.unwrap_or(&existing.name);
    let final_desc = description.unwrap_or(&existing.description);
    let cfg_json = serde_json::to_string(config).map_err(PublicationError::serialization)?;
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        tx.execute(
            "UPDATE publication_profiles
             SET name = ?2, description = ?3, revision = ?4, config_json = ?5, updated_unix_ms = ?6
             WHERE profile_id = ?1",
            params![
                profile_id,
                final_name,
                final_desc,
                i64::from(next_rev),
                cfg_json,
                now as i64
            ],
        )
        .map_err(db_err)?;
        Ok(())
    })?;
    get_profile(db, profile_id)
}

pub fn list_templates(db: &StorageDatabase) -> PublicationResult<Vec<PublicationTemplate>> {
    seed_builtins(db)?;
    let raw_rows = db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT template_id, name, category, description, is_builtin, revision, config_json, created_unix_ms, updated_unix_ms
                 FROM publication_templates
                 ORDER BY is_builtin DESC, name ASC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)? != 0,
                    row.get::<_, i64>(5)?.max(1) as u32,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?.max(0) as u64,
                    row.get::<_, i64>(8)?.max(0) as u64,
                ))
            })
            .map_err(StorageError::from_rusqlite)?;
        let mut raw = Vec::new();
        for item in rows {
            raw.push(item.map_err(StorageError::from_rusqlite)?);
        }
        Ok(raw)
    })?;
    let mut out = Vec::with_capacity(raw_rows.len());
    for (id, name, cat, desc, is_builtin, rev, cfg_str, created, updated) in raw_rows {
        let config: SeasonalTemplateConfig =
            serde_json::from_str(&cfg_str).map_err(PublicationError::serialization)?;
        out.push(PublicationTemplate {
            template_id: id,
            name,
            category: SeasonalTemplateCategory::parse(&cat),
            description: desc,
            is_builtin,
            revision: rev,
            config,
            created_unix_ms: created,
            updated_unix_ms: updated,
        });
    }
    Ok(out)
}

pub fn get_template(
    db: &StorageDatabase,
    template_id: &str,
) -> PublicationResult<PublicationTemplate> {
    seed_builtins(db)?;
    let opt = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT template_id, name, category, description, is_builtin, revision, config_json, created_unix_ms, updated_unix_ms
                 FROM publication_templates WHERE template_id = ?1",
                params![template_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)? != 0,
                        row.get::<_, i64>(5)?.max(1) as u32,
                        row.get::<_, String>(6)?,
                        row.get::<_, i64>(7)?.max(0) as u64,
                        row.get::<_, i64>(8)?.max(0) as u64,
                    ))
                },
            )
            .optional()
            .map_err(StorageError::from_rusqlite)
        })
        .map_err(PublicationError::from)?;
    let Some((id, name, cat, desc, is_builtin, rev, cfg_str, created, updated)) = opt else {
        return Err(PublicationError::not_found(
            "publication_template",
            template_id,
        ));
    };
    let config: SeasonalTemplateConfig =
        serde_json::from_str(&cfg_str).map_err(PublicationError::serialization)?;
    Ok(PublicationTemplate {
        template_id: id,
        name,
        category: SeasonalTemplateCategory::parse(&cat),
        description: desc,
        is_builtin,
        revision: rev,
        config,
        created_unix_ms: created,
        updated_unix_ms: updated,
    })
}

pub fn upsert_template(
    db: &StorageDatabase,
    template: &PublicationTemplate,
) -> PublicationResult<PublicationTemplate> {
    seed_builtins(db)?;
    let now = now_unix_ms();
    let cfg_json =
        serde_json::to_string(&template.config).map_err(PublicationError::serialization)?;
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        tx.execute(
            "INSERT INTO publication_templates
             (template_id, name, category, description, is_builtin, revision, config_json, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(template_id) DO UPDATE SET
               name = excluded.name,
               category = excluded.category,
               description = excluded.description,
               revision = publication_templates.revision + 1,
               config_json = excluded.config_json,
               updated_unix_ms = excluded.updated_unix_ms",
            params![
                template.template_id,
                template.name,
                template.category.as_str(),
                template.description,
                if template.is_builtin { 1i64 } else { 0i64 },
                i64::from(template.revision.max(1)),
                cfg_json,
                template.created_unix_ms.max(now) as i64,
                now as i64,
            ],
        )
        .map_err(db_err)?;
        Ok(())
    })?;
    get_template(db, &template.template_id)
}

pub fn get_series_settings(
    db: &StorageDatabase,
    series_id: &str,
) -> PublicationResult<Option<SeriesPublicationSettings>> {
    let opt = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT series_id, profile_id, template_id, overrides_json, updated_unix_ms
                 FROM publication_series_settings WHERE series_id = ?1",
                params![series_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?.max(0) as u64,
                    ))
                },
            )
            .optional()
            .map_err(StorageError::from_rusqlite)
        })
        .map_err(PublicationError::from)?;
    let Some((series_id, profile_id, template_id, overrides_str, updated)) = opt else {
        return Ok(None);
    };
    let overrides: PublicationProfilePatch =
        serde_json::from_str(&overrides_str).map_err(PublicationError::serialization)?;
    Ok(Some(SeriesPublicationSettings {
        series_id,
        profile_id,
        template_id,
        overrides,
        updated_unix_ms: updated,
    }))
}

pub fn save_series_settings(
    db: &StorageDatabase,
    settings: &SeriesPublicationSettings,
) -> PublicationResult<SeriesPublicationSettings> {
    let _ = get_profile(db, &settings.profile_id)?;
    let now = now_unix_ms();
    let overrides_json =
        serde_json::to_string(&settings.overrides).map_err(PublicationError::serialization)?;
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        tx.execute(
            "INSERT INTO publication_series_settings
             (series_id, profile_id, template_id, overrides_json, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(series_id) DO UPDATE SET
               profile_id = excluded.profile_id,
               template_id = excluded.template_id,
               overrides_json = excluded.overrides_json,
               updated_unix_ms = excluded.updated_unix_ms",
            params![
                settings.series_id,
                settings.profile_id,
                settings.template_id,
                overrides_json,
                now as i64,
            ],
        )
        .map_err(db_err)?;
        Ok(())
    })?;
    get_series_settings(db, &settings.series_id)?.ok_or_else(|| {
        PublicationError::not_found("series_publication_settings", &settings.series_id)
    })
}

// ---------------------------------------------------------------------------
// Branding assets
// ---------------------------------------------------------------------------

pub fn insert_branding_asset(db: &StorageDatabase, asset: &BrandingAsset) -> PublicationResult<()> {
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        if asset.is_current {
            tx.execute(
                "UPDATE branding_assets SET is_current = 0 WHERE asset_id = ?1",
                params![asset.asset_id],
            )
            .map_err(db_err)?;
        }
        tx.execute(
            "INSERT INTO branding_assets
             (asset_id, revision, display_name, asset_type, original_format, width, height, has_alpha,
              sha256, storage_ref, license_info, preview_ref, created_unix_ms, is_current)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                asset.asset_id,
                i64::from(asset.revision),
                asset.display_name,
                asset.asset_type.as_str(),
                asset.original_format,
                i64::from(asset.width),
                i64::from(asset.height),
                if asset.has_alpha { 1i64 } else { 0i64 },
                asset.sha256,
                asset.storage_ref,
                asset.license_info,
                asset.preview_ref,
                asset.created_unix_ms as i64,
                if asset.is_current { 1i64 } else { 0i64 },
            ],
        )
        .map_err(db_err)?;
        Ok(())
    })
}

pub fn find_branding_asset_by_sha(
    db: &StorageDatabase,
    sha256: &str,
    asset_type: AssetType,
) -> PublicationResult<Option<BrandingAsset>> {
    db.with_conn(|conn| {
        conn.query_row(
            "SELECT asset_id, revision, display_name, asset_type, original_format, width, height, has_alpha,
                    sha256, storage_ref, license_info, preview_ref, created_unix_ms, is_current
             FROM branding_assets
             WHERE sha256 = ?1 AND asset_type = ?2 AND is_current = 1
             LIMIT 1",
            params![sha256, asset_type.as_str()],
            row_to_asset,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })
    .map_err(PublicationError::from)
}

pub fn list_branding_assets(
    db: &StorageDatabase,
    asset_type: Option<AssetType>,
) -> PublicationResult<Vec<BrandingAsset>> {
    db.with_conn(|conn| {
        let mut out = Vec::new();
        if let Some(ty) = asset_type {
            let mut stmt = conn
                .prepare(
                    "SELECT asset_id, revision, display_name, asset_type, original_format, width, height, has_alpha,
                            sha256, storage_ref, license_info, preview_ref, created_unix_ms, is_current
                     FROM branding_assets
                     WHERE is_current = 1 AND asset_type = ?1
                     ORDER BY created_unix_ms DESC",
                )
                .map_err(StorageError::from_rusqlite)?;
            let rows = stmt
                .query_map(params![ty.as_str()], row_to_asset)
                .map_err(StorageError::from_rusqlite)?;
            for r in rows {
                out.push(r.map_err(StorageError::from_rusqlite)?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT asset_id, revision, display_name, asset_type, original_format, width, height, has_alpha,
                            sha256, storage_ref, license_info, preview_ref, created_unix_ms, is_current
                     FROM branding_assets
                     WHERE is_current = 1
                     ORDER BY created_unix_ms DESC",
                )
                .map_err(StorageError::from_rusqlite)?;
            let rows = stmt
                .query_map([], row_to_asset)
                .map_err(StorageError::from_rusqlite)?;
            for r in rows {
                out.push(r.map_err(StorageError::from_rusqlite)?);
            }
        }
        Ok(out)
    })
    .map_err(PublicationError::from)
}

pub fn get_branding_asset(
    db: &StorageDatabase,
    asset_id: &str,
    revision: Option<u32>,
) -> PublicationResult<BrandingAsset> {
    let opt = db
        .with_conn(|conn| match revision {
            Some(rev) => conn
                .query_row(
                    "SELECT asset_id, revision, display_name, asset_type, original_format, width, height, has_alpha,
                            sha256, storage_ref, license_info, preview_ref, created_unix_ms, is_current
                     FROM branding_assets WHERE asset_id = ?1 AND revision = ?2",
                    params![asset_id, i64::from(rev)],
                    row_to_asset,
                )
                .optional()
                .map_err(StorageError::from_rusqlite),
            None => conn
                .query_row(
                    "SELECT asset_id, revision, display_name, asset_type, original_format, width, height, has_alpha,
                            sha256, storage_ref, license_info, preview_ref, created_unix_ms, is_current
                     FROM branding_assets WHERE asset_id = ?1 AND is_current = 1
                     ORDER BY revision DESC LIMIT 1",
                    params![asset_id],
                    row_to_asset,
                )
                .optional()
                .map_err(StorageError::from_rusqlite),
        })
        .map_err(PublicationError::from)?;
    opt.ok_or_else(|| PublicationError::MissingAsset {
        asset_id: asset_id.to_owned(),
    })
}

pub fn next_branding_asset_revision(
    db: &StorageDatabase,
    asset_id: &str,
) -> PublicationResult<u32> {
    let max_rev: Option<i64> = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT MAX(revision) FROM branding_assets WHERE asset_id = ?1",
                params![asset_id],
                |row| row.get(0),
            )
            .map_err(StorageError::from_rusqlite)
        })
        .map_err(PublicationError::from)?;
    Ok(max_rev.unwrap_or(0).max(0) as u32 + 1)
}

pub fn get_branding_asset_usage(
    db: &StorageDatabase,
    asset_id: &str,
) -> PublicationResult<BrandingAssetUsage> {
    let profiles = list_profiles(db)?;
    let templates = list_templates(db)?;
    let mut ref_profiles = Vec::new();
    for p in profiles {
        if profile_references_asset(&p.config, asset_id) {
            ref_profiles.push(p.profile_id);
        }
    }
    let mut ref_templates = Vec::new();
    for t in templates {
        let mut hit = false;
        if let Some(wm) = &t.config.watermark
            && let crate::config::WatermarkSource::Png {
                asset_id: Some(aid),
                ..
            } = &wm.source
            && aid == asset_id
        {
            hit = true;
        }
        if let Some(ca) = &t.config.chapter_assets
            && chapter_assets_reference_asset(ca, asset_id)
        {
            hit = true;
        }
        if hit {
            ref_templates.push(t.template_id);
        }
    }
    let ref_publications: Vec<String> = db
        .with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT DISTINCT publication_id FROM publication_asset_refs WHERE asset_id = ?1",
                )
                .map_err(StorageError::from_rusqlite)?;
            let rows = stmt
                .query_map(params![asset_id], |row| row.get::<_, String>(0))
                .map_err(StorageError::from_rusqlite)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(StorageError::from_rusqlite)?);
            }
            Ok(out)
        })
        .map_err(PublicationError::from)?;

    let removable =
        ref_profiles.is_empty() && ref_templates.is_empty() && ref_publications.is_empty();
    Ok(BrandingAssetUsage {
        asset_id: asset_id.to_owned(),
        referenced_by_profiles: ref_profiles,
        referenced_by_templates: ref_templates,
        referenced_by_publications: ref_publications,
        removable,
    })
}

fn profile_references_asset(cfg: &PublicationProfileConfig, asset_id: &str) -> bool {
    if let crate::config::WatermarkSource::Png {
        asset_id: Some(aid),
        ..
    } = &cfg.watermark.source
        && aid == asset_id
    {
        return true;
    }
    chapter_assets_reference_asset(&cfg.chapter_assets, asset_id)
}

fn chapter_assets_reference_asset(ca: &crate::config::ChapterAssetsConfig, asset_id: &str) -> bool {
    if let Some(s) = &ca.chapter_start
        && s.asset_id == asset_id
    {
        return true;
    }
    if let Some(e) = &ca.chapter_end
        && e.asset_id.as_deref() == Some(asset_id)
    {
        return true;
    }
    ca.credits.iter().any(|c| c.asset_id == asset_id)
}

pub fn delete_branding_asset_rows(db: &StorageDatabase, asset_id: &str) -> PublicationResult<()> {
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        tx.execute(
            "DELETE FROM branding_assets WHERE asset_id = ?1",
            params![asset_id],
        )
        .map_err(db_err)?;
        Ok(())
    })
}

fn row_to_asset(
    row: &ruhmanga_storage::rusqlite::Row<'_>,
) -> ruhmanga_storage::rusqlite::Result<BrandingAsset> {
    let ty_str: String = row.get(3)?;
    Ok(BrandingAsset {
        asset_id: row.get(0)?,
        revision: row.get::<_, i64>(1)?.max(1) as u32,
        display_name: row.get(2)?,
        asset_type: AssetType::parse(&ty_str).unwrap_or(AssetType::Watermark),
        original_format: row.get(4)?,
        width: row.get::<_, i64>(5)?.max(0) as u32,
        height: row.get::<_, i64>(6)?.max(0) as u32,
        has_alpha: row.get::<_, i64>(7)? != 0,
        sha256: row.get(8)?,
        storage_ref: row.get(9)?,
        license_info: row.get(10)?,
        preview_ref: row.get(11)?,
        created_unix_ms: row.get::<_, i64>(12)?.max(0) as u64,
        is_current: row.get::<_, i64>(13)? != 0,
    })
}

// ---------------------------------------------------------------------------
// Plans
// ---------------------------------------------------------------------------

pub fn save_plan(db: &StorageDatabase, plan: &PublicationPlan) -> PublicationResult<()> {
    let plan_json = serde_json::to_string(plan).map_err(PublicationError::serialization)?;
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        tx.execute(
            "INSERT INTO publication_plans
             (plan_id, revision, batch_id, batch_chapter_id, series_id, chapter_id, profile_id,
              readiness, review_status, plan_fingerprint, masters_fingerprint, reusable_publication_id,
              created_unix_ms, updated_unix_ms, plan_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(plan_id) DO UPDATE SET
               revision = excluded.revision,
               profile_id = excluded.profile_id,
               readiness = excluded.readiness,
               review_status = excluded.review_status,
               plan_fingerprint = excluded.plan_fingerprint,
               masters_fingerprint = excluded.masters_fingerprint,
               reusable_publication_id = excluded.reusable_publication_id,
               updated_unix_ms = excluded.updated_unix_ms,
               plan_json = excluded.plan_json",
            params![
                plan.plan_id,
                plan.revision as i64,
                plan.chapter.batch_id,
                plan.chapter.batch_chapter_id,
                plan.chapter.series_id,
                plan.chapter.chapter_id,
                plan.resolved_profile.profile_id,
                plan.readiness.as_str(),
                plan.review_status.as_str(),
                plan.plan_fingerprint,
                plan.masters_fingerprint,
                plan.reusable_publication_id,
                plan.created_unix_ms as i64,
                plan.updated_unix_ms as i64,
                plan_json,
            ],
        )
        .map_err(db_err)?;
        Ok(())
    })
}

pub fn get_plan(db: &StorageDatabase, plan_id: &str) -> PublicationResult<PublicationPlan> {
    let opt = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT plan_json FROM publication_plans WHERE plan_id = ?1",
                params![plan_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(StorageError::from_rusqlite)
        })
        .map_err(PublicationError::from)?;
    let Some(json) = opt else {
        return Err(PublicationError::not_found("publication_plan", plan_id));
    };
    serde_json::from_str(&json).map_err(PublicationError::serialization)
}

// ---------------------------------------------------------------------------
// Publication records, checkpoints, events, asset refs, history
// ---------------------------------------------------------------------------

pub fn save_publication_record(
    db: &StorageDatabase,
    record: &PublicationRecord,
) -> PublicationResult<()> {
    let warnings_json =
        serde_json::to_string(&record.warnings).map_err(PublicationError::serialization)?;
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        tx.execute(
            "INSERT INTO publication_records
             (publication_id, plan_id, plan_revision, batch_id, series_id, chapter_id, batch_chapter_id,
              chapter_label, profile_id, profile_revision, plan_fingerprint, masters_fingerprint,
              status, readiness, review_status, format, source_page_count, output_image_count,
              branding_image_count, master_total_bytes, final_total_bytes, duration_ms, generation,
              output_dir, output_zip, output_archive_sha256, output_checksum, manifest_path,
              generation_dir, staging_dir, cancel_requested, plan_json, manifest_json, warnings_json,
              created_unix_ms, updated_unix_ms, completed_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                     ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34,
                     ?35, ?36, ?37)
             ON CONFLICT(publication_id) DO UPDATE SET
               status = excluded.status,
               readiness = excluded.readiness,
               review_status = excluded.review_status,
               output_image_count = excluded.output_image_count,
               branding_image_count = excluded.branding_image_count,
               master_total_bytes = excluded.master_total_bytes,
               final_total_bytes = excluded.final_total_bytes,
               duration_ms = excluded.duration_ms,
               generation = excluded.generation,
               output_dir = excluded.output_dir,
               output_zip = excluded.output_zip,
               output_archive_sha256 = excluded.output_archive_sha256,
               output_checksum = excluded.output_checksum,
               manifest_path = excluded.manifest_path,
               generation_dir = excluded.generation_dir,
               staging_dir = excluded.staging_dir,
               cancel_requested = excluded.cancel_requested,
               manifest_json = excluded.manifest_json,
               warnings_json = excluded.warnings_json,
               updated_unix_ms = excluded.updated_unix_ms,
               completed_unix_ms = excluded.completed_unix_ms",
            params![
                record.publication_id,
                record.plan_id,
                record.plan_revision as i64,
                record.batch_id,
                record.series_id,
                record.chapter_id,
                record.batch_chapter_id,
                record.chapter_label,
                record.profile_id,
                i64::from(record.profile_revision),
                record.plan_fingerprint,
                record.masters_fingerprint,
                record.status.as_str(),
                record.readiness.as_str(),
                record.review_status.as_str(),
                record.format,
                record.source_page_count as i64,
                record.output_image_count as i64,
                record.branding_image_count as i64,
                record.master_total_bytes as i64,
                record.final_total_bytes as i64,
                record.duration_ms as i64,
                i64::from(record.generation),
                record.output_dir,
                record.output_zip,
                record.output_archive_sha256,
                record.output_checksum,
                record.manifest_path,
                record.generation_dir,
                record.staging_dir,
                if record.cancel_requested { 1i64 } else { 0i64 },
                record.plan_json,
                record.manifest_json,
                warnings_json,
                record.created_unix_ms as i64,
                record.updated_unix_ms as i64,
                record.completed_unix_ms.map(|v| v as i64),
            ],
        )
        .map_err(db_err)?;
        Ok(())
    })
}

pub fn get_publication_record(
    db: &StorageDatabase,
    publication_id: &str,
) -> PublicationResult<PublicationRecord> {
    let opt = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT publication_id, plan_id, plan_revision, batch_id, series_id, chapter_id, batch_chapter_id,
                        chapter_label, profile_id, profile_revision, plan_fingerprint, masters_fingerprint,
                        status, readiness, review_status, format, source_page_count, output_image_count,
                        branding_image_count, master_total_bytes, final_total_bytes, duration_ms, generation,
                        output_dir, output_zip, output_archive_sha256, output_checksum, manifest_path,
                        generation_dir, staging_dir, cancel_requested, plan_json, manifest_json, warnings_json,
                        created_unix_ms, updated_unix_ms, completed_unix_ms
                 FROM publication_records WHERE publication_id = ?1",
                params![publication_id],
                row_to_record,
            )
            .optional()
            .map_err(StorageError::from_rusqlite)
        })
        .map_err(PublicationError::from)?;
    opt.ok_or_else(|| PublicationError::not_found("publication", publication_id))
}

pub fn find_reusable_publication(
    db: &StorageDatabase,
    plan_fingerprint: &str,
) -> PublicationResult<Option<PublicationRecord>> {
    db.with_conn(|conn| {
        conn.query_row(
            "SELECT publication_id, plan_id, plan_revision, batch_id, series_id, chapter_id, batch_chapter_id,
                    chapter_label, profile_id, profile_revision, plan_fingerprint, masters_fingerprint,
                    status, readiness, review_status, format, source_page_count, output_image_count,
                    branding_image_count, master_total_bytes, final_total_bytes, duration_ms, generation,
                    output_dir, output_zip, output_archive_sha256, output_checksum, manifest_path,
                    generation_dir, staging_dir, cancel_requested, plan_json, manifest_json, warnings_json,
                    created_unix_ms, updated_unix_ms, completed_unix_ms
             FROM publication_records
             WHERE plan_fingerprint = ?1
               AND status IN ('prepared', 'exported_locally', 'uploaded_as_draft', 'published')
             ORDER BY created_unix_ms DESC
             LIMIT 1",
            params![plan_fingerprint],
            row_to_record,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })
    .map_err(PublicationError::from)
}

pub fn mark_stale_publications_for_chapter(
    db: &StorageDatabase,
    batch_chapter_id: &str,
    current_masters_fingerprint: &str,
) -> PublicationResult<usize> {
    let now = now_unix_ms();
    db.with_transaction_generic::<usize, PublicationError, _>(|tx| {
        let updated = tx
            .execute(
                "UPDATE publication_records
                 SET status = 'stale', updated_unix_ms = ?3
                 WHERE batch_chapter_id = ?1
                   AND masters_fingerprint != ?2
                   AND status IN ('prepared', 'exported_locally')",
                params![batch_chapter_id, current_masters_fingerprint, now as i64],
            )
            .map_err(db_err)?;
        Ok(updated)
    })
}

pub fn request_publication_cancel(
    db: &StorageDatabase,
    publication_id: &str,
) -> PublicationResult<()> {
    let now = now_unix_ms();
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        tx.execute(
            "UPDATE publication_records SET cancel_requested = 1, updated_unix_ms = ?2 WHERE publication_id = ?1",
            params![publication_id, now as i64],
        )
        .map_err(db_err)?;
        Ok(())
    })
}

pub fn is_cancel_requested(db: &StorageDatabase, publication_id: &str) -> PublicationResult<bool> {
    let flag: Option<i64> = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT cancel_requested FROM publication_records WHERE publication_id = ?1",
                params![publication_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(StorageError::from_rusqlite)
        })
        .map_err(PublicationError::from)?;
    Ok(flag.unwrap_or(0) != 0)
}

pub fn list_publication_history(
    db: &StorageDatabase,
    series_id: Option<&str>,
    chapter_id: Option<&str>,
    limit: usize,
) -> PublicationResult<Vec<PublicationHistoryEntry>> {
    let cap = limit.clamp(1, 500) as i64;
    let records = db
        .with_conn(|conn| {
            let mut out = Vec::new();
            let (sql, p1, p2) = match (series_id, chapter_id) {
                (Some(s), Some(c)) => (
                    "SELECT publication_id, plan_id, plan_revision, batch_id, series_id, chapter_id, batch_chapter_id,
                            chapter_label, profile_id, profile_revision, plan_fingerprint, masters_fingerprint,
                            status, readiness, review_status, format, source_page_count, output_image_count,
                            branding_image_count, master_total_bytes, final_total_bytes, duration_ms, generation,
                            output_dir, output_zip, output_archive_sha256, output_checksum, manifest_path,
                            generation_dir, staging_dir, cancel_requested, plan_json, manifest_json, warnings_json,
                            created_unix_ms, updated_unix_ms, completed_unix_ms
                     FROM publication_records
                     WHERE series_id = ?1 AND (chapter_id = ?2 OR batch_chapter_id = ?2)
                     ORDER BY created_unix_ms DESC LIMIT ?3",
                    Some(s.to_owned()),
                    Some(c.to_owned()),
                ),
                (Some(s), None) => (
                    "SELECT publication_id, plan_id, plan_revision, batch_id, series_id, chapter_id, batch_chapter_id,
                            chapter_label, profile_id, profile_revision, plan_fingerprint, masters_fingerprint,
                            status, readiness, review_status, format, source_page_count, output_image_count,
                            branding_image_count, master_total_bytes, final_total_bytes, duration_ms, generation,
                            output_dir, output_zip, output_archive_sha256, output_checksum, manifest_path,
                            generation_dir, staging_dir, cancel_requested, plan_json, manifest_json, warnings_json,
                            created_unix_ms, updated_unix_ms, completed_unix_ms
                     FROM publication_records
                     WHERE series_id = ?1
                     ORDER BY created_unix_ms DESC LIMIT ?2",
                    Some(s.to_owned()),
                    None,
                ),
                (None, Some(c)) => (
                    "SELECT publication_id, plan_id, plan_revision, batch_id, series_id, chapter_id, batch_chapter_id,
                            chapter_label, profile_id, profile_revision, plan_fingerprint, masters_fingerprint,
                            status, readiness, review_status, format, source_page_count, output_image_count,
                            branding_image_count, master_total_bytes, final_total_bytes, duration_ms, generation,
                            output_dir, output_zip, output_archive_sha256, output_checksum, manifest_path,
                            generation_dir, staging_dir, cancel_requested, plan_json, manifest_json, warnings_json,
                            created_unix_ms, updated_unix_ms, completed_unix_ms
                     FROM publication_records
                     WHERE chapter_id = ?1 OR batch_chapter_id = ?1
                     ORDER BY created_unix_ms DESC LIMIT ?2",
                    Some(c.to_owned()),
                    None,
                ),
                (None, None) => (
                    "SELECT publication_id, plan_id, plan_revision, batch_id, series_id, chapter_id, batch_chapter_id,
                            chapter_label, profile_id, profile_revision, plan_fingerprint, masters_fingerprint,
                            status, readiness, review_status, format, source_page_count, output_image_count,
                            branding_image_count, master_total_bytes, final_total_bytes, duration_ms, generation,
                            output_dir, output_zip, output_archive_sha256, output_checksum, manifest_path,
                            generation_dir, staging_dir, cancel_requested, plan_json, manifest_json, warnings_json,
                            created_unix_ms, updated_unix_ms, completed_unix_ms
                     FROM publication_records
                     ORDER BY created_unix_ms DESC LIMIT ?1",
                    None,
                    None,
                ),
            };
            let mut stmt = conn.prepare(sql).map_err(StorageError::from_rusqlite)?;
            match (p1, p2) {
                (Some(a), Some(b)) => {
                    let rows = stmt
                        .query_map(params![a, b, cap], row_to_record)
                        .map_err(StorageError::from_rusqlite)?;
                    for r in rows {
                        out.push(r.map_err(StorageError::from_rusqlite)?);
                    }
                }
                (Some(a), None) => {
                    let rows = stmt
                        .query_map(params![a, cap], row_to_record)
                        .map_err(StorageError::from_rusqlite)?;
                    for r in rows {
                        out.push(r.map_err(StorageError::from_rusqlite)?);
                    }
                }
                _ => {
                    let rows = stmt
                        .query_map(params![cap], row_to_record)
                        .map_err(StorageError::from_rusqlite)?;
                    for r in rows {
                        out.push(r.map_err(StorageError::from_rusqlite)?);
                    }
                }
            }
            Ok(out)
        })
        .map_err(PublicationError::from)?;

    Ok(records
        .into_iter()
        .map(|r| PublicationHistoryEntry {
            publication_id: r.publication_id,
            plan_id: r.plan_id,
            series_id: r.series_id,
            chapter_id: r.chapter_id,
            batch_chapter_id: r.batch_chapter_id,
            chapter_label: r.chapter_label,
            profile_id: r.profile_id,
            profile_revision: r.profile_revision,
            format: r.format,
            source_page_count: r.source_page_count,
            output_image_count: r.output_image_count,
            branding_image_count: r.branding_image_count,
            master_size_bytes: r.master_total_bytes,
            final_size_bytes: r.final_total_bytes,
            duration_ms: r.duration_ms,
            export_destination: r.output_zip.clone().or(r.output_dir.clone()),
            output_checksum: r.output_checksum,
            archive_sha256: r.output_archive_sha256,
            stale: r.status == PublicationStatus::Stale,
            local_validation_status: r.readiness.as_str().to_owned(),
            remote_status: match r.status {
                PublicationStatus::UploadedAsDraft | PublicationStatus::Published => {
                    Some(r.status.as_str().to_owned())
                }
                _ => None,
            },
            status: r.status,
            readiness: r.readiness,
            review_status: r.review_status,
            created_unix_ms: r.created_unix_ms,
            completed_unix_ms: r.completed_unix_ms,
        })
        .collect())
}

pub fn save_checkpoint(db: &StorageDatabase, cp: &PublicationCheckpoint) -> PublicationResult<()> {
    let meta_json = serde_json::to_string(&cp.page).map_err(PublicationError::serialization)?;
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        tx.execute(
            "INSERT INTO publication_checkpoints
             (publication_id, output_filename, output_order, sha256, size_bytes, width, height, metadata_json, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(publication_id, output_filename) DO UPDATE SET
               sha256 = excluded.sha256,
               size_bytes = excluded.size_bytes,
               width = excluded.width,
               height = excluded.height,
               metadata_json = excluded.metadata_json",
            params![
                cp.publication_id,
                cp.output_filename,
                cp.output_order as i64,
                cp.sha256,
                cp.size_bytes as i64,
                i64::from(cp.width),
                i64::from(cp.height),
                meta_json,
                cp.created_unix_ms as i64,
            ],
        )
        .map_err(db_err)?;
        Ok(())
    })
}

pub fn list_checkpoints(
    db: &StorageDatabase,
    publication_id: &str,
) -> PublicationResult<Vec<PublicationCheckpoint>> {
    let rows_raw = db
        .with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT publication_id, output_filename, output_order, sha256, size_bytes, width, height, metadata_json, created_unix_ms
                     FROM publication_checkpoints
                     WHERE publication_id = ?1
                     ORDER BY output_order ASC",
                )
                .map_err(StorageError::from_rusqlite)?;
            let rows = stmt
                .query_map(params![publication_id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?.max(0) as usize,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?.max(0) as u64,
                        row.get::<_, i64>(5)?.max(0) as u32,
                        row.get::<_, i64>(6)?.max(0) as u32,
                        row.get::<_, String>(7)?,
                        row.get::<_, i64>(8)?.max(0) as u64,
                    ))
                })
                .map_err(StorageError::from_rusqlite)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(StorageError::from_rusqlite)?);
            }
            Ok(out)
        })
        .map_err(PublicationError::from)?;

    let mut out = Vec::with_capacity(rows_raw.len());
    for (pub_id, fname, order, sha, size, w, h, meta_str, created) in rows_raw {
        let page: Option<PublicationPage> = serde_json::from_str(&meta_str).ok().flatten();
        out.push(PublicationCheckpoint {
            publication_id: pub_id,
            output_filename: fname,
            output_order: order,
            sha256: sha,
            size_bytes: size,
            width: w,
            height: h,
            page,
            created_unix_ms: created,
        });
    }
    Ok(out)
}

pub fn record_asset_refs(
    db: &StorageDatabase,
    publication_id: &str,
    assets: &[crate::types::BrandingAssetRef],
) -> PublicationResult<()> {
    if assets.is_empty() {
        return Ok(());
    }
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        for a in assets {
            tx.execute(
                "INSERT OR IGNORE INTO publication_asset_refs
                 (publication_id, asset_id, revision, sha256, asset_type)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    publication_id,
                    a.asset_id,
                    i64::from(a.revision),
                    a.sha256,
                    a.asset_type.as_str(),
                ],
            )
            .map_err(db_err)?;
        }
        Ok(())
    })
}

pub fn append_history_event(
    db: &StorageDatabase,
    event: &PublicationEvent,
) -> PublicationResult<()> {
    let Some(pub_id) = event.publication_id.as_deref() else {
        return Ok(());
    };
    let kind_str = serde_json::to_string(&event.kind)
        .unwrap_or_else(|_| "\"unknown\"".to_owned())
        .trim_matches('"')
        .to_owned();
    let payload = serde_json::json!({
        "progress_current": event.progress_current,
        "progress_total": event.progress_total,
        "warning": event.warning,
    })
    .to_string();
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        tx.execute(
            "INSERT INTO publication_history_events
             (publication_id, event_kind, stage, page_id, message, payload_json, timestamp_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                pub_id,
                kind_str,
                event.stage,
                event.page_id,
                event.message,
                payload,
                event.timestamp_unix_ms as i64,
            ],
        )
        .map_err(db_err)?;
        Ok(())
    })
}

fn row_to_record(
    row: &ruhmanga_storage::rusqlite::Row<'_>,
) -> ruhmanga_storage::rusqlite::Result<PublicationRecord> {
    let status_str: String = row.get(12)?;
    let readiness_str: String = row.get(13)?;
    let review_str: String = row.get(14)?;
    let warnings_str: String = row.get(33)?;
    let warnings: Vec<PublicationWarning> = serde_json::from_str(&warnings_str).unwrap_or_default();
    Ok(PublicationRecord {
        publication_id: row.get(0)?,
        plan_id: row.get(1)?,
        plan_revision: row.get::<_, i64>(2)?.max(1) as u64,
        batch_id: row.get(3)?,
        series_id: row.get(4)?,
        chapter_id: row.get(5)?,
        batch_chapter_id: row.get(6)?,
        chapter_label: row.get(7)?,
        profile_id: row.get(8)?,
        profile_revision: row.get::<_, i64>(9)?.max(1) as u32,
        plan_fingerprint: row.get(10)?,
        masters_fingerprint: row.get(11)?,
        status: PublicationStatus::parse(&status_str),
        readiness: parse_readiness(&readiness_str),
        review_status: ReviewStatus::parse(&review_str),
        format: row.get(15)?,
        source_page_count: row.get::<_, i64>(16)?.max(0) as usize,
        output_image_count: row.get::<_, i64>(17)?.max(0) as usize,
        branding_image_count: row.get::<_, i64>(18)?.max(0) as usize,
        master_total_bytes: row.get::<_, i64>(19)?.max(0) as u64,
        final_total_bytes: row.get::<_, i64>(20)?.max(0) as u64,
        duration_ms: row.get::<_, i64>(21)?.max(0) as u64,
        generation: row.get::<_, i64>(22)?.max(0) as u32,
        output_dir: row.get(23)?,
        output_zip: row.get(24)?,
        output_archive_sha256: row.get(25)?,
        output_checksum: row.get(26)?,
        manifest_path: row.get(27)?,
        generation_dir: row.get(28)?,
        staging_dir: row.get(29)?,
        cancel_requested: row.get::<_, i64>(30)? != 0,
        plan_json: row.get(31)?,
        manifest_json: row.get(32)?,
        warnings,
        created_unix_ms: row.get::<_, i64>(34)?.max(0) as u64,
        updated_unix_ms: row.get::<_, i64>(35)?.max(0) as u64,
        completed_unix_ms: row.get::<_, Option<i64>>(36)?.map(|v| v.max(0) as u64),
    })
}
