//! Command-line interface definition and validated audit configuration.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, ValueEnum};
use regex::Regex;
use url::Url;

use crate::error::{AppError, AppResult};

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

/// Terminal stdout output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    /// Human-readable terminal summary.
    Text,
    /// Full `SiteAuditReport` JSON written directly to stdout.
    Json,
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
    about = "Deterministic JSON-LD and Schema.org adherence auditor for online and offline sites"
)]
pub struct CliArgs {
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
    /// (auto-detected from `migration-report.json` when present).
    #[arg(long, value_name = "URL", requires = "dir")]
    pub base_url: Option<String>,

    /// Directory where `schema-report.json` and `schema-report.html` will be written.
    #[arg(short = 'o', long = "output-report", value_name = "DIR")]
    pub output_report: Option<PathBuf>,

    /// Do not write JSON/HTML report files even if `--output-report` is omitted.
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

    /// Maximum number of concurrent HTTP requests in online mode.
    #[arg(short, long, default_value_t = 4)]
    pub concurrency: usize,

    /// Per-request HTTP timeout in seconds.
    #[arg(long, default_value_t = 20)]
    pub timeout: u64,

    /// Optional polite delay in milliseconds between HTTP requests.
    #[arg(long, default_value_t = 0)]
    pub delay_ms: u64,

    /// Custom User-Agent header for HTTP requests.
    #[arg(long, default_value = concat!("schemacheck/", env!("CARGO_PKG_VERSION")))]
    pub user_agent: String,

    /// Exit with status code 1 when findings reach this severity threshold.
    #[arg(long, value_enum, default_value_t = FailOn::Never)]
    pub fail_on: FailOn,

    /// Rule code(s) to ignore (case-insensitive, e.g. `--ignore-rule SCHEMA_RECOMMENDED_FIELD`). Can be repeated.
    #[arg(long = "ignore-rule", value_name = "CODE")]
    pub ignore_rules: Vec<String>,

    /// Terminal output format (`text` summary or raw `json` on stdout).
    #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
    pub format: OutputFormat,

    /// Disable terminal progress bar.
    #[arg(long, default_value_t = false)]
    pub no_progress: bool,

    /// Enable verbose debug logging.
    #[arg(short, long, default_value_t = false)]
    pub verbose: bool,
}

/// Validated runtime configuration derived from [`CliArgs`].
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
    pub output_format: OutputFormat,
    pub show_progress: bool,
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

    /// Validates CLI arguments and produces a runtime [`AuditConfig`].
    pub fn from_cli(args: &CliArgs) -> AppResult<Self> {
        let input = match (&args.dir, &args.url, &args.sitemap) {
            (Some(dir), None, None) => {
                if !dir.is_dir() {
                    return Err(AppError::InvalidDirectory { path: dir.clone() });
                }
                let base_url = args
                    .base_url
                    .as_deref()
                    .map(Self::parse_http_url)
                    .transpose()?;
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
                    "provide one of `--url <URL>`, `--sitemap <URL>`, or `--dir <DIR>`".to_string(),
                ));
            }
            _ => {
                return Err(AppError::InvalidConfig(
                    "`--dir` cannot be combined with `--url` or `--sitemap`".to_string(),
                ));
            }
        };

        if args.concurrency == 0 {
            return Err(AppError::InvalidConfig(
                "`--concurrency` must be at least 1".to_string(),
            ));
        }

        let exclude_patterns = args
            .excludes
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
            args.output_report.clone()
        };

        let ignore_rules: HashSet<String> = args
            .ignore_rules
            .iter()
            .map(|r| r.trim().to_ascii_uppercase())
            .filter(|r| !r.is_empty())
            .collect();

        Ok(Self {
            input,
            output_report_dir,
            check_assets: args.check_assets,
            exclude_patterns,
            max_pages: args.max_pages,
            concurrency: args.concurrency,
            timeout: Duration::from_secs(args.timeout.max(1)),
            delay: Duration::from_millis(args.delay_ms),
            user_agent: args.user_agent.clone(),
            fail_on: args.fail_on,
            ignore_rules,
            output_format: args.format,
            show_progress: !args.no_progress && args.format == OutputFormat::Text,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_single_url_and_crawl_modes() {
        let single = CliArgs::try_parse_from(["schemacheck", "--url", "https://example.com/about/"])
            .expect("valid single url args");
        let cfg = AuditConfig::from_cli(&single).expect("valid config");
        assert!(matches!(cfg.input, AuditInput::SingleUrl(_)));

        let crawl = CliArgs::try_parse_from([
            "schemacheck",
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

        let empty = CliArgs::try_parse_from(["schemacheck"]).expect("parses empty args");
        assert!(AuditConfig::from_cli(&empty).is_err());
    }
}
