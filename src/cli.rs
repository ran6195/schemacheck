//! Command-line interface definition and validated audit configuration.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};
use regex::Regex;
use url::Url;

use crate::config::{FileConfig, load_file_config};
use crate::error::{AppError, AppResult};
use crate::model::Severity;

/// Threshold controlling when `schemacheck` exits with a non-zero status code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FailOn {
    /// Always exit 0 unless a runtime/I/O error occurs.
    Never,
    /// Exit 1 when at least one `error` finding is reported.
    Error,
    /// Exit 1 when at least one `error` or `warning` finding is reported.
    Warning,
}

impl FailOn {
    fn parse_str(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "never" => Ok(Self::Never),
            "error" => Ok(Self::Error),
            "warning" => Ok(Self::Warning),
            other => Err(AppError::InvalidConfig(format!(
                "invalid fail_on value '{other}' (expected: never, error, warning)"
            ))),
        }
    }
}

/// Terminal stdout output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    /// Human-readable terminal summary.
    Text,
    /// Full JSON report written directly to stdout.
    Json,
}

impl OutputFormat {
    fn parse_str(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" => Ok(Self::Text),
            "json" => Ok(Self::Json),
            other => Err(AppError::InvalidConfig(format!(
                "invalid format value '{other}' (expected: text, json)"
            ))),
        }
    }
}

/// Optional subcommands supported by `schemacheck`.
#[derive(Debug, Clone, Subcommand)]
pub enum Command {
    /// Compare two `schema-report.json` files to track fixed issues and new regressions.
    Diff(DiffArgs),
}

/// CLI arguments for `schemacheck diff <before.json> <after.json>`.
#[derive(Debug, Clone, Args)]
pub struct DiffArgs {
    /// Baseline `schema-report.json` path (before changes).
    pub before: PathBuf,

    /// New `schema-report.json` path (after changes).
    pub after: PathBuf,

    /// Output format (`text` summary or `json` diff on stdout).
    #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
    pub format: OutputFormat,

    /// Exit with status code 1 when **new regressions** reach this severity threshold.
    #[arg(long, value_enum, default_value_t = FailOn::Never)]
    pub fail_on: FailOn,
}

/// Input mode resolved from CLI flags.
#[derive(Debug, Clone)]
pub enum AuditInput {
    /// Audit a single online URL without following links.
    SingleUrl(Url),
    /// Crawl an online site starting from `start_url`, optionally seeded by `sitemap`.
    OnlineCrawl {
        start_url: Url,
        sitemap: Option<Url>,
    },
    /// Audit all URLs listed in a remote XML sitemap.
    SitemapOnly(Url),
    /// Audit HTML files inside a local static directory.
    OfflineDir {
        dir: PathBuf,
        base_url: Option<Url>,
    },
}

/// CLI arguments for `schemacheck`.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "schemacheck",
    version,
    about = "Deterministic JSON-LD and Schema.org adherence auditor for online and offline sites",
    args_conflicts_with_subcommands = true
)]
pub struct CliArgs {
    /// Optional subcommand (e.g. `schemacheck diff before.json after.json`).
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Explicit path to a `.schemacheck.toml` configuration file.
    #[arg(long = "config", value_name = "FILE")]
    pub config_file: Option<PathBuf>,

    /// Disable automatic discovery of `.schemacheck.toml`.
    #[arg(long = "no-config", default_value_t = false)]
    pub no_config: bool,

    /// Online page or site URL to audit (single page by default; add `--crawl` for full site).
    #[arg(short, long, conflicts_with = "dir")]
    pub url: Option<String>,

    /// Follow internal same-site links starting from `--url`.
    #[arg(long, default_value_t = false, requires = "url")]
    pub crawl: bool,

    /// XML sitemap URL to audit directly, or to seed `--crawl` when combined with `--url`.
    #[arg(short, long, conflicts_with = "dir")]
    pub sitemap: Option<String>,

    /// Local directory containing static HTML files to audit offline.
    #[arg(short, long, value_name = "DIR")]
    pub dir: Option<PathBuf>,

    /// Canonical public base URL used to validate absolute JSON-LD URLs in `--dir` mode
    /// (auto-detected from `migration-report.json` or canonical tags when omitted).
    #[arg(long, value_name = "URL", requires = "dir")]
    pub base_url: Option<String>,

    /// Directory where `schema-report.json` and `schema-report.html` will be written.
    #[arg(short = 'o', long = "output-report", value_name = "DIR")]
    pub output_report: Option<PathBuf>,

    /// Do not write JSON/HTML report files even if configured in `.schemacheck.toml`.
    #[arg(long, default_value_t = false)]
    pub no_report: bool,

    /// Verify that `image` and `logo` URLs referenced in JSON-LD exist (local file or HTTP HEAD).
    #[arg(long, default_value_t = false)]
    pub check_assets: bool,

    /// Regex pattern(s) for URLs/paths to exclude from audit. Can be repeated.
    #[arg(short, long = "exclude")]
    pub excludes: Vec<String>,

    /// Maximum number of HTML pages to audit.
    #[arg(long)]
    pub max_pages: Option<usize>,

    /// Maximum number of concurrent HTTP requests in online mode (default: 4).
    #[arg(short, long)]
    pub concurrency: Option<usize>,

    /// Per-request HTTP timeout in seconds (default: 20).
    #[arg(long)]
    pub timeout: Option<u64>,

    /// Optional polite delay in milliseconds between HTTP requests (default: 0).
    #[arg(long)]
    pub delay_ms: Option<u64>,

    /// Custom User-Agent header for HTTP requests.
    #[arg(long)]
    pub user_agent: Option<String>,

    /// Exit with status code 1 when findings reach this severity threshold (default: never).
    #[arg(long, value_enum)]
    pub fail_on: Option<FailOn>,

    /// Rule code(s) to ignore (case-insensitive, e.g. `--ignore-rule SCHEMA_RECOMMENDED_FIELD`). Can be repeated.
    #[arg(long = "ignore-rule", value_name = "CODE")]
    pub ignore_rules: Vec<String>,

    /// Terminal output format (`text` summary or raw `json` on stdout).
    #[arg(long, value_enum)]
    pub format: Option<OutputFormat>,

    /// Disable terminal progress bar.
    #[arg(long, default_value_t = false)]
    pub no_progress: bool,

    /// Enable verbose debug logging.
    #[arg(short, long, default_value_t = false)]
    pub verbose: bool,
}

/// Validated runtime configuration derived from [`CliArgs`] and optional `.schemacheck.toml`.
#[derive(Debug, Clone)]
pub struct AuditConfig {
    pub input: AuditInput,
    pub output_report_dir: Option<PathBuf>,
    pub check_assets: bool,
    pub exclude_patterns: Vec<Regex>,
    pub max_pages: Option<usize>,
    pub concurrency: usize,
    pub timeout: Duration,
    pub delay: Duration,
    pub user_agent: String,
    pub fail_on: FailOn,
    pub ignore_rules: HashSet<String>,
    pub severity_overrides: HashMap<String, Severity>,
    pub output_format: OutputFormat,
    pub show_progress: bool,
    pub loaded_config_path: Option<PathBuf>,
}

impl AuditConfig {
    /// Parses and validates an HTTP(S) URL.
    pub fn parse_http_url(raw: &str) -> AppResult<Url> {
        let parsed = Url::parse(raw).map_err(|source| AppError::InvalidUrl {
            input: raw.to_string(),
            source,
        })?;

        match parsed.scheme() {
            "http" | "https" => {}
            scheme => {
                return Err(AppError::UnsupportedScheme {
                    url: raw.to_string(),
                    scheme: scheme.to_string(),
                });
            }
        }

        if parsed.host_str().is_none() {
            return Err(AppError::MissingHost {
                url: raw.to_string(),
            });
        }

        Ok(parsed)
    }

    /// Validates CLI arguments (merging optional `.schemacheck.toml`) and produces an [`AuditConfig`].
    pub fn from_cli(args: &CliArgs) -> AppResult<Self> {
        let loaded = if args.no_config {
            None
        } else {
            load_file_config(args.config_file.as_deref(), args.dir.as_deref())?
        };
        let (loaded_config_path, file_cfg) = match loaded {
            Some((path, cfg)) => (Some(path), cfg),
            None => (None, FileConfig::default()),
        };

        let input = match (&args.dir, &args.url, &args.sitemap) {
            (Some(dir), None, None) => {
                if !dir.is_dir() {
                    return Err(AppError::InvalidDirectory { path: dir.clone() });
                }
                let raw_base = args.base_url.as_deref().or(file_cfg.base_url.as_deref());
                let base_url = raw_base.map(Self::parse_http_url).transpose()?;
                AuditInput::OfflineDir {
                    dir: dir.clone(),
                    base_url,
                }
            }
            (None, Some(raw_url), sitemap_opt) => {
                let start_url = Self::parse_http_url(raw_url)?;
                let sitemap = sitemap_opt
                    .as_deref()
                    .map(Self::parse_http_url)
                    .transpose()?;
                if args.crawl || sitemap.is_some() {
                    AuditInput::OnlineCrawl { start_url, sitemap }
                } else {
                    AuditInput::SingleUrl(start_url)
                }
            }
            (None, None, Some(raw_sitemap)) => {
                AuditInput::SitemapOnly(Self::parse_http_url(raw_sitemap)?)
            }
            (None, None, None) => {
                return Err(AppError::InvalidConfig(
                    "provide one of `--url <URL>`, `--sitemap <URL>`, `--dir <DIR>`, or `diff <BEFORE> <AFTER>`"
                        .to_string(),
                ));
            }
            _ => {
                return Err(AppError::InvalidConfig(
                    "`--dir` cannot be combined with `--url` or `--sitemap`".to_string(),
                ));
            }
        };

        let concurrency = args.concurrency.or(file_cfg.concurrency).unwrap_or(4);
        if concurrency == 0 {
            return Err(AppError::InvalidConfig(
                "`--concurrency` must be at least 1".to_string(),
            ));
        }

        let mut raw_excludes = file_cfg.excludes.unwrap_or_default();
        raw_excludes.extend(args.excludes.iter().cloned());
        let exclude_patterns = raw_excludes
            .iter()
            .map(|pattern| {
                Regex::new(pattern).map_err(|source| AppError::InvalidRegex {
                    pattern: pattern.clone(),
                    source,
                })
            })
            .collect::<AppResult<Vec<_>>>()?;

        let output_report_dir = if args.no_report {
            None
        } else {
            args.output_report.clone().or(file_cfg.output_report)
        };

        let mut ignore_rules: HashSet<String> = file_cfg
            .ignore_rules
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.trim().to_ascii_uppercase())
            .filter(|r| !r.is_empty())
            .collect();
        for r in &args.ignore_rules {
            let norm = r.trim().to_ascii_uppercase();
            if !norm.is_empty() {
                ignore_rules.insert(norm);
            }
        }

        let severity_overrides: HashMap<String, Severity> = file_cfg
            .severity
            .unwrap_or_default()
            .into_iter()
            .map(|(k, v)| (k.trim().to_ascii_uppercase(), v))
            .collect();

        let fail_on = match args.fail_on {
            Some(v) => v,
            None => match file_cfg.fail_on.as_deref() {
                Some(raw) => FailOn::parse_str(raw)?,
                None => FailOn::Never,
            },
        };

        let output_format = match args.format {
            Some(v) => v,
            None => match file_cfg.format.as_deref() {
                Some(raw) => OutputFormat::parse_str(raw)?,
                None => OutputFormat::Text,
            },
        };

        let timeout_secs = args.timeout.or(file_cfg.timeout).unwrap_or(20).max(1);
        let delay_ms = args.delay_ms.or(file_cfg.delay_ms).unwrap_or(0);
        let user_agent = args
            .user_agent
            .clone()
            .or(file_cfg.user_agent)
            .unwrap_or_else(|| format!("schemacheck/{}", env!("CARGO_PKG_VERSION")));

        Ok(Self {
            input,
            output_report_dir,
            check_assets: args.check_assets || file_cfg.check_assets.unwrap_or(false),
            exclude_patterns,
            max_pages: args.max_pages.or(file_cfg.max_pages),
            concurrency,
            timeout: Duration::from_secs(timeout_secs),
            delay: Duration::from_millis(delay_ms),
            user_agent,
            fail_on,
            ignore_rules,
            severity_overrides,
            output_format,
            show_progress: !args.no_progress && output_format == OutputFormat::Text,
            loaded_config_path,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_single_url_and_crawl_modes() {
        let single = CliArgs::try_parse_from([
            "schemacheck",
            "--no-config",
            "--url",
            "https://example.com/about/",
        ])
        .expect("valid single url args");
        let cfg = AuditConfig::from_cli(&single).expect("valid config");
        assert!(matches!(cfg.input, AuditInput::SingleUrl(_)));

        let crawl = CliArgs::try_parse_from([
            "schemacheck",
            "--no-config",
            "--url",
            "https://example.com/",
            "--crawl",
            "--max-pages",
            "50",
            "--fail-on",
            "error",
        ])
        .expect("valid crawl args");
        let cfg = AuditConfig::from_cli(&crawl).expect("valid config");
        assert!(matches!(cfg.input, AuditInput::OnlineCrawl { .. }));
        assert_eq!(cfg.max_pages, Some(50));
        assert_eq!(cfg.fail_on, FailOn::Error);
    }

    #[test]
    fn parses_offline_dir_and_rejects_missing_input() {
        let dir = TempDir::new().expect("temp dir");
        let offline = CliArgs::try_parse_from([
            "schemacheck",
            "--no-config",
            "--dir",
            dir.path().to_str().unwrap(),
            "--base-url",
            "https://example.com",
        ])
        .expect("valid offline args");
        let cfg = AuditConfig::from_cli(&offline).expect("valid config");
        assert!(matches!(
            cfg.input,
            AuditInput::OfflineDir {
                base_url: Some(_),
                ..
            }
        ));

        let empty = CliArgs::try_parse_from(["schemacheck", "--no-config"])
            .expect("parses empty args");
        assert!(AuditConfig::from_cli(&empty).is_err());
    }

    #[test]
    fn parses_diff_subcommand() {
        let parsed = CliArgs::try_parse_from([
            "schemacheck",
            "diff",
            "before.json",
            "after.json",
            "--fail-on",
            "error",
            "--format",
            "json",
        ])
        .expect("valid diff args");

        match parsed.command {
            Some(Command::Diff(d)) => {
                assert_eq!(d.before, PathBuf::from("before.json"));
                assert_eq!(d.after, PathBuf::from("after.json"));
                assert_eq!(d.fail_on, FailOn::Error);
                assert_eq!(d.format, OutputFormat::Json);
            }
            None => panic!("expected diff subcommand"),
        }
    }
}
