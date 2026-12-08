//! Reporting layer: terminal summary, `schema-report.json`, and self-contained `schema-report.html`.

pub mod html;
pub mod json;

use std::path::{Path, PathBuf};

use crate::error::AppResult;
use crate::model::{Finding, Severity, SiteAuditReport};

/// Paths written for an audit report.
#[derive(Debug, Clone)]
pub struct WrittenReports {
    pub json_path: PathBuf,
    pub html_path: PathBuf,
}

/// Prints a concise, actionable terminal summary of the audit run.
pub fn print_terminal_summary(report: &SiteAuditReport) {
    let s = &report.summary;
    println!("schemacheck v{} — mode: {}", report.tool_version, report.mode);
    if let Some(target) = &report.target {
        println!("Target: {target}");
    }
    if let Some(base_url) = &report.base_url {
        println!("Base URL: {base_url}");
    }
    println!(
        "Pages: {} total ({} audited, {} skipped) | JSON-LD: {} with, {} without",
        s.pages_total,
        s.pages_audited,
        s.pages_skipped,
        s.pages_with_jsonld,
        s.pages_without_jsonld
    );
    println!(
        "Findings: {} errors, {} warnings, {} info ({} ms)",
        s.errors, s.warnings, s.infos, report.duration_ms
    );

    if !s.schema_type_counts.is_empty() {
        let types: Vec<String> = s
            .schema_type_counts
            .iter()
            .map(|(k, v)| format!("{k} ({v})"))
            .collect();
        println!("Schema types: {}", types.join(", "));
    }

    if !s.findings_by_code.is_empty() {
        println!("\nFindings by rule:");
        let mut by_code: Vec<(&String, &usize)> = s.findings_by_code.iter().collect();
        by_code.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        for (code, count) in by_code {
            println!("  {count:>4}  {code}");
        }
    }

    // Print detailed findings for site-wide issues and up to 25 per-page findings
    // so single-page and small audits are immediately readable without opening HTML.
    let mut all_findings: Vec<&Finding> = Vec::new();
    all_findings.extend(report.site_findings.iter());
    for page in &report.pages {
        all_findings.extend(page.findings.iter());
    }

    if !all_findings.is_empty() {
        all_findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.page_url.cmp(&b.page_url)));
        let max_show = 25usize;
        println!(
            "\nDetails (showing {} of {}):",
            all_findings.len().min(max_show),
            all_findings.len()
        );
        for f in all_findings.iter().take(max_show) {
            let sev = match f.severity {
                Severity::Error => "ERROR",
                Severity::Warning => "WARN ",
                Severity::Info => "INFO ",
            };
            let loc = f
                .json_path
                .as_deref()
                .map(|p| format!(" [{p}]"))
                .unwrap_or_default();
            println!("  [{sev}] {} — {}{loc}", f.code, f.page_url);
            println!("          {}", f.message);
            if let (Some(exp), Some(got)) = (&f.expected, &f.found) {
                println!("          expected: {exp} | found: {got}");
            }
        }
        if all_findings.len() > max_show {
            println!(
                "  ... and {} more (use --output-report <DIR> to inspect the full HTML/JSON report)",
                all_findings.len() - max_show
            );
        }
    }
}

/// Writes both `schema-report.json` and `schema-report.html` into `output_dir`.
pub async fn write_reports(output_dir: &Path, report: &SiteAuditReport) -> AppResult<WrittenReports> {
    tokio::fs::create_dir_all(output_dir)
        .await
        .map_err(|source| crate::error::AppError::Io {
            path: output_dir.to_path_buf(),
            source,
        })?;

    let json_path = output_dir.join("schema-report.json");
    let html_path = output_dir.join("schema-report.html");

    json::write_json_report(&json_path, report).await?;
    html::write_html_report(&html_path, report).await?;

    Ok(WrittenReports {
        json_path,
        html_path,
    })
}
