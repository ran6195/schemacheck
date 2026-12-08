//! JSON report writer (`schema-report.json`).

use std::path::Path;

use crate::error::{AppError, AppResult};
use crate::model::SiteAuditReport;

/// Serializes [`SiteAuditReport`] as pretty-printed JSON to `path`.
pub async fn write_json_report(path: &Path, report: &SiteAuditReport) -> AppResult<()> {
    let payload = serde_json::to_string_pretty(report)?;
    tokio::fs::write(path, payload)
        .await
        .map_err(|source| AppError::Io {
            path: path.to_path_buf(),
            source,
        })
}
