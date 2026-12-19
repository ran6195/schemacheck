//! Project configuration file loader (`.schemacheck.toml` or `--config <PATH>`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{AppError, AppResult};
use crate::model::Severity;

/// Default config filename discovered automatically in the working or target directory.
pub const DEFAULT_CONFIG_FILENAME: &str = ".schemacheck.toml";

/// Optional `[fix]` section in `.schemacheck.toml` for deterministic offline JSON-LD fixes.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixFileConfig {
    /// Logo URL to populate on `Organization`/`LocalBusiness` when missing.
    pub organization_logo: Option<String>,
    /// Default author name (or `"@org"` to link the page's Organization `@id`) for `Article`.
    pub default_author: Option<String>,
    /// Schema `@type` for `default_author` (`"Organization"` or `"Person"`, default `"Organization"`).
    pub default_author_type: Option<String>,
    /// Whether `--fix` should also strip hidden/empty `FAQPage` questions.
    pub remove_hidden_faq: Option<bool>,
}

/// Optional `[llms_txt]` section in `.schemacheck.toml` for `/llms.txt` validation.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LlmsTxtFileConfig {
    /// Maximum recommended byte size before raising `LLMS_TXT_TOO_LARGE` (default: 51200).
    pub max_bytes: Option<usize>,
    /// Maximum recommended byte size for `/llms-full.txt` before raising `LLMS_FULL_TOO_LARGE` (default: 2097152).
    pub full_max_bytes: Option<usize>,
    /// Whether to probe external third-party links listed in `llms.txt` online (default: false).
    pub check_external_links: Option<bool>,
}

/// Deserialized representation of `.schemacheck.toml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    pub base_url: Option<String>,
    pub output_report: Option<PathBuf>,
    pub suggest_jsonld: Option<bool>,
    pub suggest_dir: Option<PathBuf>,
    pub check_assets: Option<bool>,
    pub check_llms_txt: Option<bool>,
    pub suggest_llms_txt: Option<bool>,
    pub suggest_llms_file: Option<PathBuf>,
    pub excludes: Option<Vec<String>>,
    pub max_pages: Option<usize>,
    pub concurrency: Option<usize>,
    pub timeout: Option<u64>,
    pub delay_ms: Option<u64>,
    pub user_agent: Option<String>,
    pub fail_on: Option<String>,
    pub ignore_rules: Option<Vec<String>>,
    pub format: Option<String>,
    pub quiet: Option<bool>,
    /// Per-rule severity overrides, e.g. `MATCH_HEADLINE = "info"`.
    pub severity: Option<HashMap<String, Severity>>,
    /// Optional defaults for `--fix` in offline `--dir` mode.
    pub fix: Option<FixFileConfig>,
    /// Optional settings for `--check-llms-txt`.
    pub llms_txt: Option<LlmsTxtFileConfig>,
}

/// Loads a [`FileConfig`] from an explicit path, or auto-discovers `.schemacheck.toml`
/// in `search_dir` (e.g. `--dir`) or the current working directory.
pub fn load_file_config(
    explicit_path: Option<&Path>,
    search_dir: Option<&Path>,
) -> AppResult<Option<(PathBuf, FileConfig)>> {
    let candidate = if let Some(p) = explicit_path {
        if !p.is_file() {
            return Err(AppError::InvalidConfig(format!(
                "config file '{}' does not exist",
                p.display()
            )));
        }
        Some(p.to_path_buf())
    } else {
        let in_target = search_dir
            .map(|d| d.join(DEFAULT_CONFIG_FILENAME))
            .filter(|p| p.is_file());
        in_target.or_else(|| {
            let cwd_file = PathBuf::from(DEFAULT_CONFIG_FILENAME);
            cwd_file.is_file().then_some(cwd_file)
        })
    };

    let Some(path) = candidate else {
        return Ok(None);
    };

    let raw = std::fs::read_to_string(&path).map_err(|source| AppError::Io {
        path: path.clone(),
        source,
    })?;

    let parsed: FileConfig = toml::from_str(&raw).map_err(|err| AppError::ConfigParse {
        path: path.clone(),
        message: err.to_string(),
    })?;

    Ok(Some((path, parsed)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_valid_toml_config_with_severity_overrides() {
        let dir = TempDir::new().unwrap();
        let cfg_path = dir.path().join(".schemacheck.toml");
        std::fs::write(
            &cfg_path,
            r#"
base_url = "https://example.com"
check_assets = true
fail_on = "warning"
ignore_rules = ["SCHEMA_RECOMMENDED_FIELD"]
excludes = ["/admin"]

[severity]
MATCH_HEADLINE = "info"
FIELD_INVALID_URL = "warning"
"#,
        )
        .unwrap();

        let (loaded_path, cfg) = load_file_config(None, Some(dir.path()))
            .unwrap()
            .expect("config found");
        assert_eq!(loaded_path, cfg_path);
        assert_eq!(cfg.base_url.as_deref(), Some("https://example.com"));
        assert_eq!(cfg.check_assets, Some(true));
        let sev = cfg.severity.expect("severity map");
        assert_eq!(sev.get("MATCH_HEADLINE"), Some(&Severity::Info));
        assert_eq!(sev.get("FIELD_INVALID_URL"), Some(&Severity::Warning));
    }
}
