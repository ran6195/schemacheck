//! Core domain types shared across page sources, extractors, rules, and reporters.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Origin of an audited HTML page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PageOrigin {
    Online,
    Offline,
}

/// Raw HTML page loaded from either HTTP or a local static directory.
#[derive(Debug, Clone)]
pub struct PageDocument {
    /// Logical URL of the page (absolute `https://...` when online or `--base-url` is known,
    /// otherwise a root-relative path like `/contatti/`).
    pub url: String,
    /// Normalized site-relative path (e.g. `/`, `/contatti/`).
    pub path: String,
    /// Local file path when loaded from `--dir`.
    pub local_file: Option<PathBuf>,
    /// HTTP status code when loaded online.
    pub http_status: Option<u16>,
    /// Whether the page came from online fetch or local filesystem.
    pub origin: PageOrigin,
    /// Raw HTML payload.
    pub html: String,
}

/// A single raw `<script type="application/ld+json">` block found on a page.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawJsonLdBlock {
    /// Zero-based index of the script tag in document order.
    pub block_index: usize,
    /// Raw text inside the `<script>` tag.
    pub raw_json: String,
    /// Parsed JSON value, if syntactically valid.
    pub parsed: Option<Value>,
    /// Syntax error message, if parsing failed.
    pub parse_error: Option<String>,
    /// 1-based line inside the script block where parsing failed.
    pub error_line: Option<usize>,
    /// 1-based column inside the script block where parsing failed.
    pub error_column: Option<usize>,
}

/// A flattened Schema.org node extracted from top-level objects, arrays, or `@graph`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonLdNode {
    /// Source `<script>` block index.
    pub block_index: usize,
    /// JSON pointer / logical path inside the block (e.g. `$`, `$[0]`, `$.@graph[2]`).
    pub json_path: String,
    /// Effective `@context` inherited from the block or node.
    pub context: Option<Value>,
    /// Optional `@id` identifier.
    pub id: Option<String>,
    /// One or more `@type` values (Schema.org allows string or array of strings).
    pub types: Vec<String>,
    /// Full raw JSON object for property inspection.
    pub raw: Value,
}

/// All JSON-LD data extracted from a single page.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExtractedJsonLd {
    pub blocks: Vec<RawJsonLdBlock>,
    pub nodes: Vec<JsonLdNode>,
    /// Map of `@id` -> indices into `nodes`.
    #[serde(skip)]
    pub nodes_by_id: HashMap<String, Vec<usize>>,
}

/// An HTML link extracted from the document DOM.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageLink {
    pub href: String,
    pub text: String,
}

/// An `<img>` element extracted from the document DOM.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageImage {
    pub src: String,
    pub alt: Option<String>,
}

/// Deterministic facts extracted from a page's HTML (independent of JSON-LD).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PageFacts {
    pub title: Option<String>,
    pub meta_description: Option<String>,
    pub canonical: Option<String>,
    pub robots_meta: Vec<String>,
    pub is_noindex: bool,
    pub is_meta_refresh_redirect: bool,
    pub html_lang: Option<String>,
    pub og_title: Option<String>,
    pub og_description: Option<String>,
    pub og_image: Option<String>,
    pub og_url: Option<String>,
    pub article_published_time: Option<String>,
    pub article_modified_time: Option<String>,
    pub h1: Vec<String>,
    pub headings: Vec<String>,
    pub visible_text: String,
    pub images: Vec<PageImage>,
    pub links: Vec<PageLink>,
    pub tel_links: Vec<String>,
    pub mailto_links: Vec<String>,
    pub breadcrumb_items: Vec<PageLink>,
    pub time_datetimes: Vec<String>,
}

/// Severity level for an audit finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// Logical rule category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleCategory {
    Syntax,
    SchemaType,
    Adherence,
    CrossPage,
}

/// Single deterministic audit finding.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    /// Stable machine-readable rule identifier (e.g. `JSONLD_MISSING`, `MATCH_HEADLINE`).
    pub code: String,
    pub severity: Severity,
    pub category: RuleCategory,
    /// Page URL (or `"<site>"` for cross-page findings).
    pub page_url: String,
    /// Optional JSON-LD `@type` involved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_type: Option<String>,
    /// Optional JSON path inside the block (e.g. `$.@graph[1].headline`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json_path: Option<String>,
    /// Human-readable description of the issue.
    pub message: String,
    /// Expected value or evidence from HTML / Schema.org spec.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    /// Actual value found in JSON-LD or HTML.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found: Option<String>,
    /// Actionable suggestion to fix the issue.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// Audit result for a single HTML page.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageAudit {
    pub url: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    pub skipped: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<String>,
    pub jsonld_blocks: usize,
    pub schema_types: Vec<String>,
    pub findings: Vec<Finding>,
}

/// Aggregate counters for a complete audit run.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AuditSummary {
    pub pages_total: usize,
    pub pages_audited: usize,
    pub pages_skipped: usize,
    pub pages_with_jsonld: usize,
    pub pages_without_jsonld: usize,
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    pub findings_by_code: BTreeMap<String, usize>,
    pub schema_type_counts: BTreeMap<String, usize>,
}

/// Top-level JSON report emitted by `schemacheck`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteAuditReport {
    pub tool_version: String,
    pub generated_at: DateTime<Utc>,
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    pub duration_ms: u64,
    pub summary: AuditSummary,
    pub pages: Vec<PageAudit>,
    pub site_findings: Vec<Finding>,
}
