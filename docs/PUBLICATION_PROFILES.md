# Publication Profiles & Seasonal Templates

## 1. Built-In Profiles

All built-in profiles target `ruhmanga.net`, default text watermark `ruhmanga.net`, and are seeded idempotently into `publication_profiles`:

| Profile ID | Display Name | Format & Mode | Quality | Resize | Slicing | Watermark |
|---|---|---|---|---|---|---|
| `ruhmanga-balanced` | RuhManga — Dengeli | WebP Adaptive | q85 (floor q78) | Max width 1600 px | Encoder-Aware (12,000 px) | Automatic text (`ruhmanga.net`) |
| `ruhmanga-high-quality` | RuhManga — Yüksek Kalite | WebP Lossy (QualityFirst) | q92 (floor q86) | Preserve original | Encoder-Aware (16,000 px) | Automatic text (`ruhmanga.net`) |
| `ruhmanga-compact` | RuhManga — Düşük Dosya Boyutu | WebP Adaptive (Target 380 KiB) | q80 (floor q72) | Max width 1280 px | Smart Boundary (8,000 px) | Automatic text (`ruhmanga.net`) |
| `ruhmanga-archive` | Arşiv | PNG Lossless (Best) | Lossless | Preserve original | Disabled | Disabled |
| `ruhmanga-custom` | Özel | WebP Adaptive | q85 (floor q78) | Preserve original | Encoder-Aware (16,000 px) | Automatic text (`ruhmanga.net`) |

## 2. Seasonal Branding Templates

Built-in templates (`publication_templates`): `Normal`, `Kış Sezonu`, `Yılbaşı`, `Yaz Sezonu`, `Özel Etkinlik`, `Özel Tasarım`. Templates never ship fabricated artwork; operators bind real imported branding assets to a template.

## 3. Precedence Resolution Chain

Effective configuration is computed deterministically in `profiles::resolve_profile`:

```text
Base Profile -> Seasonal Template -> Persisted Series Settings -> Request Series Overrides -> Request Overrides
```

Every resolved plan records its exact `resolution_chain`, `profile_revision`, and SHA-256 `plan_fingerprint`.
