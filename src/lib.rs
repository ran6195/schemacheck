//! Core library for `schemacheck`.

pub mod cli;
pub mod config;
pub mod diff;
pub mod error;
pub mod extract;
pub mod fix;
pub mod model;
pub mod report;
pub mod rules;
pub mod sitemap;
pub mod source;
pub mod suggest;
pub mod suggest_llms;
pub mod url_utils;

use std::time::Instant;

use chrono::Utc;

use crate::cli::{AuditConfig, AuditInput, FailOn};
use crate::error::AppResult;
use crate::model::{AuditSummary, Finding, PageAudit, Severity, SiteAuditReport};
use crate::rules::RuleContext;

/// Executes the end-to-end deterministic audit pipeline:
/// (optional copy) -> load pages -> (optional fix) -> extract JSON-LD & HTML facts -> evaluate rules -> build report.
pub async fn run_audit(config: &AuditConfig) -> AppResult<SiteAuditReport> {
    let started = Instant::now();

    // When `--copy <DST>` is used in `--dir` mode (and not `--dry-run`), clone the source
    // directory into `DST` first and run all fixes/audits exclusively on the copy.
    let effective_config = if let (Some(copy_dst), AuditInput::OfflineDir { dir, base_url }) =
        (&config.copy_to, &config.input)
        && !config.fix.dry_run
    {
        let src = dir.clone();
        let dst = copy_dst.clone();
        tokio::task::spawn_blocking(move || source::offline::copy_site_dir(&src, &dst))
            .await
            .map_err(|err| error::AppError::InvalidConfig(err.to_string()))??;

        let mut cloned = config.clone();
        cloned.input = AuditInput::OfflineDir {
            dir: copy_dst.clone(),
            base_url: base_url.clone(),
        };
        cloned
    } else {
        config.clone()
    };

    let mut loaded = source::load_pages(&effective_config).await?;

    let fix_summary = if effective_config.fix.enabled {
        if let AuditInput::OfflineDir { dir, .. } = &effective_config.input {
            Some(
                fix::apply_fixes(
                    dir,
                    loaded.base_url.as_ref(),
                    &effective_config.fix,
                    &mut loaded.pages,
                )
                .await?,
            )
        } else {
            None
        }
    } else {
        None
    };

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

    if effective_config.check_assets {
        rules::assets::check_assets(
            &effective_config,
            &extracted_pages,
            loaded.base_url.as_ref(),
            &mut page_audits,
        )
        .await;
    }

    let mut site_findings = rules::evaluate_cross_page(&extracted_pages, loaded.base_url.as_ref());

    let mut llms_txt_audit = if effective_config.llms_txt.enabled {
        let (audit, llms_findings) = rules::llms_txt::audit_llms_txt(
            &effective_config,
            &extracted_pages,
            loaded.base_url.as_ref(),
        )
        .await;
        site_findings.extend(llms_findings);
        Some(audit)
    } else {
        None
    };

    if !effective_config.ignore_rules.is_empty() {
        for audit in &mut page_audits {
            audit
                .findings
                .retain(|f| !effective_config.ignore_rules.contains(&f.code.to_ascii_uppercase()));
        }
        site_findings.retain(|f| {
            !effective_config
                .ignore_rules
                .contains(&f.code.to_ascii_uppercase())
        });
    }

    if !effective_config.severity_overrides.is_empty() {
        for audit in &mut page_audits {
            for f in &mut audit.findings {
                if let Some(&sev) = effective_config
                    .severity_overrides
                    .get(&f.code.to_ascii_uppercase())
                {
                    f.severity = sev;
                }
            }
        }
        for f in &mut site_findings {
            if let Some(&sev) = effective_config
                .severity_overrides
                .get(&f.code.to_ascii_uppercase())
            {
                f.severity = sev;
            }
        }
    }

    if let Some(llms_audit) = &mut llms_txt_audit {
        rules::llms_txt::sync_llms_txt_status(llms_audit, &site_findings);
    }

    let summary = build_summary(&page_audits, &site_findings);
    let evaluation = report::evaluation::build_evaluation(&summary, &page_audits, &site_findings);

    let mut suggestions_dir_str = None;
    if effective_config.suggest_jsonld {
        let count = suggest::generate_suggestions(
            &effective_config,
            &extracted_pages,
            loaded.base_url.as_ref(),
            &mut page_audits,
        );
        if count > 0
            && let Some(dir) = &effective_config.suggest_dir
        {
            suggest::write_suggestions(dir, &mut page_audits).await?;
            suggestions_dir_str = Some(dir.display().to_string());
        }
    }

    let mut suggested_llms_txt = if effective_config.llms_txt.suggest {
        suggest_llms::generate_llms_txt_suggestion(&extracted_pages, loaded.base_url.as_ref())
    } else {
        None
    };
    if let (Some(draft), Some(path)) = (
        suggested_llms_txt.as_mut(),
        effective_config.llms_txt.suggest_file.as_deref(),
    ) {
        suggest_llms::write_llms_txt_suggestion(path, draft).await?;
    }

    let report = SiteAuditReport {
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        generated_at: Utc::now(),
        mode: loaded.mode,
        target: loaded.target,
        base_url: loaded.base_url.map(|u| u.to_string()),
        duration_ms: started.elapsed().as_millis() as u64,
        summary,
        evaluation,
        fix_summary,
        suggestions_dir: suggestions_dir_str,
        llms_txt: llms_txt_audit,
        suggested_llms_txt,
        pages: page_audits,
        site_findings,
    };

    if let Some(report_dir) = &effective_config.output_report_dir {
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
