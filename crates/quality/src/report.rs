//! Quality report export (`JSON`, formula-injection-safe `CSV`, and escaped local `HTML`, Phase AQ).
//!
//! Security & privacy rules:
//! - Neutralizes spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`) in CSV cells.
//! - Escapes all untrusted text in HTML exports (`&`, `<`, `>`, `"`, `'`).
//! - Scrubs API keys/tokens and Windows user profile paths (`C:\Users\<name>\...`).
//! - Excludes raw source dialogues from diagnostic exports unless `include_dialogue_snippets = true`.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{QualityError, QualityResult};
use crate::types::QualityReport;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportExportFormat {
    Json,
    Csv,
    Html,
}

impl ReportExportFormat {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "json" => Some(Self::Json),
            "csv" => Some(Self::Csv),
            "html" => Some(Self::Html),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportExportOptions {
    pub format: ReportExportFormat,
    /// Defaults to `false`: diagnostic exports omit raw user dialogues unless opted in.
    pub include_dialogue_snippets: bool,
    pub overwrite: bool,
}

impl Default for ReportExportOptions {
    fn default() -> Self {
        Self {
            format: ReportExportFormat::Json,
            include_dialogue_snippets: false,
            overwrite: false,
        }
    }
}

/// Scrubs credentials and local user home paths from exported strings.
#[must_use]
pub fn scrub_sensitive_text(input: &str) -> String {
    let mut out = input.to_owned();
    for needle in ["sk-", "Bearer ", "hf_", "ghp_", "AIza"] {
        while let Some(pos) = out.find(needle) {
            let end = out[pos..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}'))
                .map_or(out.len(), |rel| pos + rel);
            out.replace_range(pos..end, "[REDACTED]");
        }
    }
    // Redact Windows `C:\Users\<name>\` personal paths cleanly.
    let lower = out.to_ascii_lowercase();
    if let Some(pos) = lower.find(":\\users\\") {
        let start = pos.saturating_sub(1);
        let after = pos + ":\\users\\".len();
        if let Some(next_sep) = out[after..].find(['\\', '/']) {
            out.replace_range(start..(after + next_sep), "<USER_HOME>");
        }
    }
    out
}

/// Formula-injection-safe RFC 4180 CSV cell escaping.
#[must_use]
pub fn escape_csv_formula_safe(raw: &str) -> String {
    let scrubbed = scrub_sensitive_text(raw);
    let trimmed_start = scrubbed.trim_start();
    let needs_prefix = trimmed_start
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@'))
        || scrubbed.starts_with('\t')
        || scrubbed.starts_with('\r');
    let safe = if needs_prefix {
        format!("'{scrubbed}")
    } else {
        scrubbed
    };
    if safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

/// Strict HTML entity escaping for untrusted text in local HTML reports.
#[must_use]
pub fn escape_html(raw: &str) -> String {
    let scrubbed = scrub_sensitive_text(raw);
    scrubbed
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn sanitize_report_for_export(
    report: &QualityReport,
    include_dialogue_snippets: bool,
) -> QualityReport {
    let mut sanitized = report.clone();
    for iss in &mut sanitized.issues {
        iss.explanation = scrub_sensitive_text(&iss.explanation);
        iss.suggested_action = scrub_sensitive_text(&iss.suggested_action);
        if !include_dialogue_snippets && let Some(obj) = iss.technical_evidence.as_object_mut() {
            for key in ["source_text", "target_text", "raw_text", "normalized_text"] {
                if obj.contains_key(key) {
                    obj.insert(
                        key.to_owned(),
                        serde_json::Value::String("[OMITTED_IN_DIAGNOSTIC_EXPORT]".to_owned()),
                    );
                }
            }
        }
        for ev in &mut iss.evidence_items {
            if let Some(ref p) = ev.asset_path {
                ev.asset_path = Some(scrub_sensitive_text(p));
            }
        }
    }
    sanitized
}

/// Renders a quality report to a string in JSON, formula-safe CSV, or local escaped HTML.
pub fn render_report_string(
    report: &QualityReport,
    options: &ReportExportOptions,
) -> QualityResult<String> {
    let safe = sanitize_report_for_export(report, options.include_dialogue_snippets);
    match options.format {
        ReportExportFormat::Json => {
            serde_json::to_string_pretty(&safe).map_err(QualityError::serialization)
        }
        ReportExportFormat::Csv => {
            let mut out = String::from(
                "issue_id,rule_id,rule_version,category,severity,evidence_kind,status,chapter_id,page_id,region_id,layer_id,deterministic_blocking,explanation,suggested_action\n",
            );
            for iss in &safe.issues {
                let row = [
                    escape_csv_formula_safe(iss.issue_id.as_str()),
                    escape_csv_formula_safe(&iss.rule_id),
                    escape_csv_formula_safe(&iss.rule_version),
                    escape_csv_formula_safe(iss.category.as_str()),
                    escape_csv_formula_safe(iss.severity.as_str()),
                    escape_csv_formula_safe(iss.evidence_kind.as_str()),
                    escape_csv_formula_safe(iss.status.as_str()),
                    escape_csv_formula_safe(iss.chapter_id.as_deref().unwrap_or("")),
                    escape_csv_formula_safe(iss.page_id.as_deref().unwrap_or("")),
                    escape_csv_formula_safe(iss.region_id.as_deref().unwrap_or("")),
                    escape_csv_formula_safe(iss.layer_id.as_deref().unwrap_or("")),
                    iss.deterministic_blocking.to_string(),
                    escape_csv_formula_safe(&iss.explanation),
                    escape_csv_formula_safe(&iss.suggested_action),
                ]
                .join(",");
                out.push_str(&row);
                out.push('\n');
            }
            Ok(out)
        }
        ReportExportFormat::Html => {
            let mut html = String::new();
            html.push_str("<!DOCTYPE html><html lang=\"tr\"><head><meta charset=\"utf-8\">");
            html.push_str("<title>RuhManga Kalite Raporu</title>");
            html.push_str("<style>body{font-family:system-ui,sans-serif;background:#111318;color:#e8eaf0;padding:24px}table{border-collapse:collapse;width:100%;margin-top:16px}th,td{border:1px solid #2b3040;padding:8px;text-align:left;font-size:13px}th{background:#1b1f2a}.crit{color:#ff6b6b;font-weight:700}.maj{color:#f6ad55}.min{color:#90cdf4}.badge{padding:2px 8px;border-radius:6px;background:#2a243d;color:#d6bcfa}</style></head><body>");
            html.push_str(&format!(
                "<h1>RuhManga AI Studio — Kalite Raporu</h1><p>Rapor: <code>{}</code> · Profil: <span class=\"badge\">{}</span> · Kapı: <strong>{}</strong></p>",
                escape_html(&safe.report_id),
                escape_html(safe.profile.display_name_tr()),
                escape_html(safe.gate.status.as_str())
            ));
            html.push_str(&format!(
                "<p>Sayfa: {} · Bölge: {} · Kritik: <span class=\"crit\">{}</span> · Büyük: <span class=\"maj\">{}</span> · Küçük: <span class=\"min\">{}</span> · Kullanılamayan Kontrol: {}</p>",
                safe.page_count,
                safe.region_count,
                safe.critical_issues,
                safe.major_issues,
                safe.minor_issues,
                safe.checks_unavailable
            ));
            html.push_str("<table><thead><tr><th>ID</th><th>Kural</th><th>Kategori</th><th>Önem</th><th>Kanıt</th><th>Durum</th><th>Bölge</th><th>Açıklama</th></tr></thead><tbody>");
            for iss in &safe.issues {
                html.push_str(&format!(
                    "<tr><td><code>{}</code></td><td><code>{}</code></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                    escape_html(iss.issue_id.as_str()),
                    escape_html(&iss.rule_id),
                    escape_html(iss.category.as_str()),
                    escape_html(iss.severity.as_str()),
                    escape_html(iss.evidence_kind.as_str()),
                    escape_html(iss.status.as_str()),
                    escape_html(iss.region_id.as_deref().unwrap_or("-")),
                    escape_html(&iss.explanation)
                ));
            }
            html.push_str("</tbody></table></body></html>");
            Ok(html)
        }
    }
}

/// Atomically writes a rendered quality report to `destination`.
pub fn export_report_to_file(
    report: &QualityReport,
    destination: &Path,
    options: &ReportExportOptions,
) -> QualityResult<u64> {
    if destination.exists() && !options.overwrite {
        return Err(QualityError::invalid_input(format!(
            "destination `{}` already exists (pass overwrite=true to replace)",
            destination.display()
        )));
    }
    let content = render_report_string(report, options)?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|e| QualityError::io(parent, &e))?;
    }
    let tmp = destination.with_extension("tmp_qreport");
    fs::write(&tmp, content.as_bytes()).map_err(|e| QualityError::io(&tmp, &e))?;
    fs::rename(&tmp, destination).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        QualityError::io(destination, &e)
    })?;
    Ok(content.len() as u64)
}
