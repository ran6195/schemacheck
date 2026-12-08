//! Core library for `schemacheck`.

pub mod cli;
pub mod config;
pub mod diff;
pub mod error;
pub mod extract;
pub mod model;
pub mod report;
pub mod rules;
pub mod sitemap;
pub mod source;
pub mod url_utils;

use std::time::Instant;

use chrono::Utc;

use crate::cli::{AuditConfig, FailOn};
use crate::error::AppResult;
use crate::model::{AuditSummary, Finding, PageAudit, Severity, SiteAuditReport};
use crate::rules::RuleContext;

/// Executes the end-to-end deterministic audit pipeline:
/// load pages -> extract JSON-LD & HTML facts -> evaluate per-page and cross-page rules -> build report.
pub async fn run_audit(config: &AuditConfig) -> AppResult<SiteAuditReport> {
    let started = Instant::now();
    let loaded = source::load_pages(config).await?;

    let mut extracted_pages = Vec::with_capacity(loaded.pages.len());
    let mut page_audits = Vec::with_capacity(loaded.pages.len());

    for page in loaded.pages {
        let extracted = extract::extract_page(&page);
        let ctx = RuleContext {
            page: &page,
            extracted: &extracted,
            base_url: loaded.base_url.as_ref(),
        };
        let audit = rules::evaluate_page(&ctx);
        page_audits.push(audit);
        extracted_pages.push((page, extracted));
    }

    if config.check_assets {
        rules::assets::check_assets(
            config,
            &extracted_pages,
            loaded.base_url.as_ref(),
            &mut page_audits,
        )
        .await;
    }

    let mut site_findings = rules::evaluate_cross_page(&extracted_pages, loaded.base_url.as_ref());

    if !config.ignore_rules.is_empty() {
        for audit in &mut page_audits {
            audit
                .findings
                .retain(|f| !config.ignore_rules.contains(&f.code.to_ascii_uppercase()));
        }
        site_findings.retain(|f| !config.ignore_rules.contains(&f.code.to_ascii_uppercase()));
    }

    if !config.severity_overrides.is_empty() {
        for audit in &mut page_audits {
            for f in &mut audit.findings {
                if let Some(&sev) = config.severity_overrides.get(&f.code.to_ascii_uppercase()) {
                    f.severity = sev;
                }
            }
        }
        for f in &mut site_findings {
            if let Some(&sev) = config.severity_overrides.get(&f.code.to_ascii_uppercase()) {
                f.severity = sev;
            }
        }
    }

    let summary = build_summary(&page_audits, &site_findings);

    let report = SiteAuditReport {
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        generated_at: Utc::now(),
        mode: loaded.mode,
        target: loaded.target,
        base_url: loaded.base_url.map(|u| u.to_string()),
        duration_ms: started.elapsed().as_millis() as u64,
        summary,
        pages: page_audits,
        site_findings,
    };

    if let Some(report_dir) = &config.output_report_dir {
        report::write_reports(report_dir, &report).await?;
    }

    Ok(report)
}

/// Returns `true` if the report violates the configured `--fail-on` severity threshold.
pub fn should_fail(report: &SiteAuditReport, fail_on: FailOn) -> bool {
    match fail_on {
        FailOn::Never => false,
        FailOn::Error => report.summary.errors > 0,
        FailOn::Warning => report.summary.errors > 0 || report.summary.warnings > 0,
    }
}

fn build_summary(pages: &[PageAudit], site_findings: &[Finding]) -> AuditSummary {
    let mut summary = AuditSummary {
        pages_total: pages.len(),
        ..Default::default()
    };

    for page in pages {
        if page.skipped {
            summary.pages_skipped += 1;
            continue;
        }
        summary.pages_audited += 1;
        if page.jsonld_blocks > 0 {
            summary.pages_with_jsonld += 1;
        } else {
            summary.pages_without_jsonld += 1;
        }
        for schema_type in &page.schema_types {
            *summary
                .schema_type_counts
                .entry(schema_type.clone())
                .or_insert(0) += 1;
        }
        for finding in &page.findings {
            tally_finding(&mut summary, finding);
        }
    }

    for finding in site_findings {
        tally_finding(&mut summary, finding);
    }

    summary
}

fn tally_finding(summary: &mut AuditSummary, finding: &Finding) {
    match finding.severity {
        Severity::Error => summary.errors += 1,
        Severity::Warning => summary.warnings += 1,
        Severity::Info => summary.infos += 1,
    }
    *summary
        .findings_by_code
        .entry(finding.code.clone())
        .or_insert(0) += 1;
}
