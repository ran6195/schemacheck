//! Comparison engine (`schemacheck diff <before.json> <after.json>`) for tracking
//! fixed findings and new regressions across audit runs.

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::cli::FailOn;
use crate::error::{AppError, AppResult};
use crate::model::{Finding, Severity, SiteAuditReport};

/// Aggregate delta metrics between two audit reports.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffSummary {
    pub before_pages_audited: usize,
    pub after_pages_audited: usize,
    pub before_errors: usize,
    pub after_errors: usize,
    pub delta_errors: isize,
    pub before_warnings: usize,
    pub after_warnings: usize,
    pub delta_warnings: isize,
    pub before_infos: usize,
    pub after_infos: usize,
    pub delta_infos: isize,
    pub fixed_count: usize,
    pub regressed_count: usize,
    pub unchanged_count: usize,
    pub fixed_by_code: BTreeMap<String, usize>,
    pub regressed_by_code: BTreeMap<String, usize>,
}

/// Complete diff output between a baseline report and a newer report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffReport {
    pub before_target: Option<String>,
    pub after_target: Option<String>,
    pub before_generated_at: DateTime<Utc>,
    pub after_generated_at: DateTime<Utc>,
    pub summary: DiffSummary,
    /// Findings newly introduced in `after` that did not exist in `before`.
    pub regressed: Vec<Finding>,
    /// Findings present in `before` that were resolved in `after`.
    pub fixed: Vec<Finding>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct FindingKey {
    code: String,
    page_key: String,
    schema_type: String,
    json_path: String,
    message: String,
}

/// Loads a [`SiteAuditReport`] from a JSON file on disk.
pub fn load_report_file(path: &Path) -> AppResult<SiteAuditReport> {
    let raw = std::fs::read_to_string(path).map_err(|source| AppError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let report: SiteAuditReport = serde_json::from_str(&raw)?;
    Ok(report)
}

/// Computes a deterministic diff between `before` and `after` reports.
///
/// Page URLs are matched by normalized path so online vs offline (or staging vs prod)
/// reports can be compared cleanly.
pub fn diff_reports(before: &SiteAuditReport, after: &SiteAuditReport) -> DiffReport {
    let mut before_map = collect_findings_map(before);
    let after_map = collect_findings_map(after);

    let mut regressed = Vec::new();
    let mut fixed = Vec::new();
    let mut unchanged_count = 0usize;

    for (key, after_items) in after_map {
        if let Some(before_items) = before_map.remove(&key) {
            let common = before_items.len().min(after_items.len());
            unchanged_count += common;
            if after_items.len() > common {
                regressed.extend(after_items.into_iter().skip(common));
            }
            if before_items.len() > common {
                fixed.extend(before_items.into_iter().skip(common));
            }
        } else {
            regressed.extend(after_items);
        }
    }

    for (_, remaining_before) in before_map {
        fixed.extend(remaining_before);
    }

    regressed.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.code.cmp(&b.code))
            .then_with(|| a.page_url.cmp(&b.page_url))
    });
    fixed.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.code.cmp(&b.code))
            .then_with(|| a.page_url.cmp(&b.page_url))
    });

    let mut fixed_by_code = BTreeMap::new();
    for f in &fixed {
        *fixed_by_code.entry(f.code.clone()).or_insert(0) += 1;
    }

    let mut regressed_by_code = BTreeMap::new();
    for f in &regressed {
        *regressed_by_code.entry(f.code.clone()).or_insert(0) += 1;
    }

    let bs = &before.summary;
    let af = &after.summary;

    let summary = DiffSummary {
        before_pages_audited: bs.pages_audited,
        after_pages_audited: af.pages_audited,
        before_errors: bs.errors,
        after_errors: af.errors,
        delta_errors: af.errors as isize - bs.errors as isize,
        before_warnings: bs.warnings,
        after_warnings: af.warnings,
        delta_warnings: af.warnings as isize - bs.warnings as isize,
        before_infos: bs.infos,
        after_infos: af.infos,
        delta_infos: af.infos as isize - bs.infos as isize,
        fixed_count: fixed.len(),
        regressed_count: regressed.len(),
        unchanged_count,
        fixed_by_code,
        regressed_by_code,
    };

    DiffReport {
        before_target: before.target.clone(),
        after_target: after.target.clone(),
        before_generated_at: before.generated_at,
        after_generated_at: after.generated_at,
        summary,
        regressed,
        fixed,
    }
}

/// Returns `true` if `diff` contains **new regressions** meeting the `--fail-on` threshold.
pub fn should_fail_diff(diff: &DiffReport, fail_on: FailOn) -> bool {
    match fail_on {
        FailOn::Never => false,
        FailOn::Error => diff.regressed.iter().any(|f| f.severity == Severity::Error),
        FailOn::Warning => diff
            .regressed
            .iter()
            .any(|f| matches!(f.severity, Severity::Error | Severity::Warning)),
    }
}

/// Prints a human-readable diff summary to stdout.
pub fn print_diff_summary(diff: &DiffReport) {
    let s = &diff.summary;
    println!("schemacheck diff");
    if let (Some(b), Some(a)) = (&diff.before_target, &diff.after_target) {
        println!("Before: {b}");
        println!("After : {a}");
    }
    println!(
        "Pages audited: {} -> {}",
        s.before_pages_audited, s.after_pages_audited
    );
    println!(
        "Errors  : {} -> {} ({:+})",
        s.before_errors, s.after_errors, s.delta_errors
    );
    println!(
        "Warnings: {} -> {} ({:+})",
        s.before_warnings, s.after_warnings, s.delta_warnings
    );
    println!(
        "Info    : {} -> {} ({:+})",
        s.before_infos, s.after_infos, s.delta_infos
    );
    println!(
        "Status  : {} fixed, {} new regressions, {} unchanged",
        s.fixed_count, s.regressed_count, s.unchanged_count
    );

    if !s.fixed_by_code.is_empty() {
        println!("\nFixed by rule:");
        for (code, count) in &s.fixed_by_code {
            println!("  -{count:<4} {code}");
        }
    }

    if !s.regressed_by_code.is_empty() {
        println!("\nNew regressions by rule:");
        for (code, count) in &s.regressed_by_code {
            println!("  +{count:<4} {code}");
        }
    }

    if !diff.regressed.is_empty() {
        let max_show = 25usize;
        println!(
            "\nNew regressions (showing {} of {}):",
            diff.regressed.len().min(max_show),
            diff.regressed.len()
        );
        for f in diff.regressed.iter().take(max_show) {
            let sev = match f.severity {
                Severity::Error => "ERROR",
                Severity::Warning => "WARN ",
                Severity::Info => "INFO ",
            };
            println!("  +[{sev}] {} — {}", f.code, f.page_url);
            println!("           {}", f.message);
        }
    }
}

fn collect_findings_map(report: &SiteAuditReport) -> BTreeMap<FindingKey, Vec<Finding>> {
    let mut map: BTreeMap<FindingKey, Vec<Finding>> = BTreeMap::new();
    for f in &report.site_findings {
        map.entry(fingerprint(f)).or_default().push(f.clone());
    }
    for page in &report.pages {
        for f in &page.findings {
            map.entry(fingerprint(f)).or_default().push(f.clone());
        }
    }
    map
}

fn fingerprint(f: &Finding) -> FindingKey {
    FindingKey {
        code: f.code.clone(),
        page_key: normalize_page_key(&f.page_url),
        schema_type: f.schema_type.clone().unwrap_or_default(),
        json_path: f.json_path.clone().unwrap_or_default(),
        message: f.message.clone(),
    }
}

fn normalize_page_key(page_url: &str) -> String {
    if page_url == "<site>" {
        return "<site>".to_string();
    }
    let path = if let Ok(parsed) = Url::parse(page_url) {
        parsed.path().to_string()
    } else {
        page_url.split('?').next().unwrap_or(page_url).to_string()
    };
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}
