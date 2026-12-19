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

    /// Audit `/llms.txt` (and optional `/llms-full.txt`) format, links, coverage, and coherence with site HTML and JSON-LD.
    #[arg(long = "check-llms-txt", default_value_t = false)]
    pub check_llms_txt: bool,

    /// Generate a deterministic `/llms.txt` draft from audited HTML and JSON-LD facts
    /// (embedded in reports and exported to `<output-report>/llms.txt` or `--suggest-llms-file`).
    #[arg(long = "suggest-llms-txt", default_value_t = false)]
    pub suggest_llms_txt: bool,

    /// File path where the generated `/llms.txt` draft will be written (implicitly enables `--suggest-llms-txt`).
    #[arg(long = "suggest-llms-file", value_name = "FILE")]
    pub suggest_llms_file: Option<PathBuf>,

    /// Copy `--dir` into a new directory before auditing/fixing so the source folder is never modified.
    #[arg(long = "copy-to", alias = "copy", value_name = "DIR", requires = "dir")]
    pub copy_to: Option<PathBuf>,

    /// Apply deterministic, surgical JSON-LD fixes directly to HTML files in `--dir` mode.
    #[arg(long, default_value_t = false, requires = "dir")]
    pub fix: bool,

    /// Preview `--fix` changes without modifying any files on disk.
    #[arg(long, default_value_t = false, requires = "fix")]
    pub dry_run: bool,

    /// Generate ready-to-paste `<script type="application/ld+json">` suggestions for pages with
    /// missing or fixable JSON-LD (works online and offline; embedded in reports and exported to
    /// `<output-report>/jsonld` or `--suggest-dir`).
    #[arg(long = "suggest-jsonld", default_value_t = false)]
    pub suggest_jsonld: bool,

    /// Directory where per-page suggested `.jsonld.html` snippet files will be written
    /// (implicitly enables `--suggest-jsonld`).
    #[arg(long = "suggest-dir", value_name = "DIR")]
    pub suggest_dir: Option<PathBuf>,

    /// During `--fix` or `--suggest-jsonld`, remove `FAQPage` questions whose answers are empty or hidden from visible HTML.
    #[arg(long = "fix-hidden-faq", default_value_t = false)]
    pub fix_hidden_faq: bool,

    /// Logo URL to inject on `Organization`/`LocalBusiness` nodes during `--fix` or `--suggest-jsonld` when missing.
    #[arg(long = "fix-logo", value_name = "URL")]
    pub fix_logo: Option<String>,

    /// Default author name (or `@org` to reference the page's Organization `@id`) for `Article` during `--fix` or `--suggest-jsonld`.
    #[arg(long = "fix-author", value_name = "NAME")]
    pub fix_author: Option<String>,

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

    /// Suppress terminal summary output (useful with `--output-report` or in scripts).
    #[arg(short, long, default_value_t = false)]
    pub quiet: bool,

    /// Disable terminal progress bar.
    #[arg(long, default_value_t = false)]
    pub no_progress: bool,

    /// Enable verbose debug logging.
    #[arg(short, long, default_value_t = false)]
    pub verbose: bool,
}

/// Validated options for `--fix` in offline `--dir` mode.
#[derive(Debug, Clone, Default)]
pub struct FixOptions {
    pub enabled: bool,
    pub dry_run: bool,
    pub remove_hidden_faq: bool,
    pub organization_logo: Option<String>,
    pub default_author: Option<String>,
    pub default_author_type: String,
}

/// Validated options for `--check-llms-txt` and `--suggest-llms-txt`.
#[derive(Debug, Clone)]
pub struct LlmsTxtOptions {
    pub enabled: bool,
    pub max_bytes: usize,
    pub full_max_bytes: usize,
    pub check_external_links: bool,
    pub suggest: bool,
    pub suggest_file: Option<PathBuf>,
}

impl Default for LlmsTxtOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            max_bytes: 51_200,
            full_max_bytes: 2 * 1024 * 1024,
            check_external_links: false,
            suggest: false,
            suggest_file: None,
        }
    }
}

/// Validated runtime configuration derived from [`CliArgs`] and optional `.schemacheck.toml`.
#[derive(Debug, Clone)]
pub struct AuditConfig {
    pub input: AuditInput,
    pub copy_to: Option<PathBuf>,
    pub output_report_dir: Option<PathBuf>,
    pub suggest_jsonld: bool,
    pub suggest_dir: Option<PathBuf>,
    pub check_assets: bool,
    pub llms_txt: LlmsTxtOptions,
    pub fix: FixOptions,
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
    pub quiet: bool,
    pub verbose: bool,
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

        let fix_file = file_cfg.fix.unwrap_or_default();
        let organization_logo = args
            .fix_logo
            .clone()
            .or(fix_file.organization_logo);
        if let Some(logo) = &organization_logo {
            Self::parse_http_url(logo)?;
        }
        let default_author = args.fix_author.clone().or(fix_file.default_author);
        let default_author_type = fix_file
            .default_author_type
            .unwrap_or_else(|| "Organization".to_string());
        let fix = FixOptions {
            enabled: args.fix,
            dry_run: args.dry_run,
            remove_hidden_faq: args.fix_hidden_faq || fix_file.remove_hidden_faq.unwrap_or(false),
            organization_logo,
            default_author,
            default_author_type,
        };

        let explicit_suggest_dir = args.suggest_dir.clone().or(file_cfg.suggest_dir);
        let suggest_jsonld = args.suggest_jsonld
            || file_cfg.suggest_jsonld.unwrap_or(false)
            || explicit_suggest_dir.is_some();
        let suggest_dir = if suggest_jsonld {
            explicit_suggest_dir.or_else(|| output_report_dir.as_ref().map(|d| d.join("jsonld")))
        } else {
            None
        };

        let llms_file = file_cfg.llms_txt.unwrap_or_default();
        let explicit_suggest_llms_file = args
            .suggest_llms_file
            .clone()
            .or(file_cfg.suggest_llms_file);
        let suggest_llms = args.suggest_llms_txt
            || file_cfg.suggest_llms_txt.unwrap_or(false)
            || explicit_suggest_llms_file.is_some();
        let suggest_llms_file = if suggest_llms {
            explicit_suggest_llms_file
                .or_else(|| output_report_dir.as_ref().map(|d| d.join("llms.txt")))
        } else {
            None
        };
        let llms_txt = LlmsTxtOptions {
            enabled: args.check_llms_txt || file_cfg.check_llms_txt.unwrap_or(false),
            max_bytes: llms_file.max_bytes.unwrap_or(51_200).max(1),
            full_max_bytes: llms_file.full_max_bytes.unwrap_or(2 * 1024 * 1024).max(1),
            check_external_links: llms_file.check_external_links.unwrap_or(false),
            suggest: suggest_llms,
            suggest_file: suggest_llms_file,
        };

        let quiet = args.quiet || file_cfg.quiet.unwrap_or(false);

        Ok(Self {
            input,
            copy_to: args.copy_to.clone(),
            output_report_dir,
            suggest_jsonld,
            suggest_dir,
            check_assets: args.check_assets || file_cfg.check_assets.unwrap_or(false),
            llms_txt,
            fix,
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
            quiet,
            verbose: args.verbose,
            show_progress: !args.no_progress && !quiet && output_format == OutputFormat::Text,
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
