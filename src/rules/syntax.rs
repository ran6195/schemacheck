//! Group A rules: JSON-LD presence, JSON syntax, `@context`, `@type`, `@id` graph integrity,
//! URL and ISO-8601 date validation.

use std::sync::OnceLock;

use chrono::{DateTime, NaiveDate, NaiveDateTime};
use regex::Regex;
use serde_json::Value;
use url::Url;

use crate::model::{Finding, RuleCategory, Severity};
use crate::rules::RuleContext;

/// Fields expected to hold absolute HTTP(S) URLs when represented as plain strings.
const URL_FIELDS: &[&str] = &[
    "url",
    "sameAs",
    "logo",
    "image",
    "item",
    "contentUrl",
    "embedUrl",
];

/// Fields expected to hold ISO-8601 dates or datetimes.
const DATE_FIELDS: &[&str] = &[
    "datePublished",
    "dateModified",
    "dateCreated",
    "uploadDate",
    "startDate",
    "endDate",
    "priceValidUntil",
    "validFrom",
    "foundingDate",
    "birthDate",
];

fn year_only_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{4}(-\d{2})?$").expect("valid year regex"))
}

/// Runs Group A (syntax and graph integrity) checks on a page.
pub fn check_syntax(ctx: &RuleContext<'_>, findings: &mut Vec<Finding>) {
    let jsonld = &ctx.extracted.jsonld;

    // 1. Presence of JSON-LD blocks
    if jsonld.blocks.is_empty() {
        findings.push(Finding {
            code: "JSONLD_MISSING".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::Syntax,
            page_url: ctx.page.url.clone(),
            schema_type: None,
            json_path: None,
            message: "Nessun blocco <script type=\"application/ld+json\"> trovato nella pagina."
                .to_string(),
            expected: Some("Almeno un blocco JSON-LD valido (es. WebPage, Organization)".to_string()),
            found: Some("0 blocchi".to_string()),
            hint: Some(
                "Aggiungi un blocco <script type=\"application/ld+json\"> con @context https://schema.org."
                    .to_string(),
            ),
        });
        return;
    }

    // 2. JSON syntax errors on raw blocks
    for block in &jsonld.blocks {
        if let Some(err_msg) = &block.parse_error {
            let loc = match (block.error_line, block.error_column) {
                (Some(l), Some(c)) => format!("riga {l}, colonna {c}"),
                _ => "posizione sconosciuta".to_string(),
            };
            findings.push(Finding {
                code: "JSONLD_SYNTAX_ERROR".to_string(),
                severity: Severity::Error,
                category: RuleCategory::Syntax,
                page_url: ctx.page.url.clone(),
                schema_type: None,
                json_path: Some(format!("block[{}]", block.block_index)),
                message: format!("JSON-LD non valido nel blocco {} ({loc}): {err_msg}", block.block_index),
                expected: Some("JSON sintatticamente valido".to_string()),
                found: Some(err_msg.clone()),
                hint: Some(
                    "Controlla virgole finali, virgolette non chiuse o caratteri non escapati nello script JSON-LD."
                        .to_string(),
                ),
            });
        }
    }

    // 3. Per-node checks: @context, @type, dangling @id, URLs, dates
    let mut warned_http_context_blocks = std::collections::HashSet::new();
    let mut singleton_type_counts: std::collections::BTreeMap<&'static str, usize> =
        std::collections::BTreeMap::new();

    for node in &jsonld.nodes {
        let primary_type = node.types.first().cloned();
        let is_top_or_graph = node.json_path == "$"
            || node.json_path.starts_with("$[")
            || node.json_path.starts_with("$.@graph[");

        if is_top_or_graph {
            for t in &node.types {
                let norm = crate::extract::jsonld::normalize_schema_type(t);
                for &singleton in &["FAQPage", "WebSite", "WebPage", "BreadcrumbList"] {
                    if norm.eq_ignore_ascii_case(singleton) {
                        *singleton_type_counts.entry(singleton).or_insert(0) += 1;
                    }
                }
            }
        }

        if is_top_or_graph {
            match classify_context(node.context.as_ref()) {
                ContextValidity::ValidHttps => {}
                ContextValidity::ValidHttp => {
                    if warned_http_context_blocks.insert(node.block_index) {
                        findings.push(Finding {
                            code: "JSONLD_CONTEXT_HTTP".to_string(),
                            severity: Severity::Info,
                            category: RuleCategory::Syntax,
                            page_url: ctx.page.url.clone(),
                            schema_type: primary_type.clone(),
                            json_path: Some(format!("block[{}]:{}", node.block_index, node.json_path)),
                            message: "@context usa http://schema.org invece di https://schema.org."
                                .to_string(),
                            expected: Some("https://schema.org".to_string()),
                            found: node.context.as_ref().map(|v| v.to_string()),
                            hint: Some("Aggiorna @context a \"https://schema.org\".".to_string()),
                        });
                    }
                }
                ContextValidity::Invalid => {
                    findings.push(Finding {
                        code: "JSONLD_CONTEXT_INVALID".to_string(),
                        severity: Severity::Error,
                        category: RuleCategory::Syntax,
                        page_url: ctx.page.url.clone(),
                        schema_type: primary_type.clone(),
                        json_path: Some(format!("block[{}]:{}", node.block_index, node.json_path)),
                        message: "@context mancante o non riferito a schema.org.".to_string(),
                        expected: Some("https://schema.org".to_string()),
                        found: node
                            .context
                            .as_ref()
                            .map(|v| v.to_string())
                            .or_else(|| Some("<mancante>".to_string())),
                        hint: Some(
                            "Imposta \"@context\": \"https://schema.org\" sul blocco JSON-LD."
                                .to_string(),
                        ),
                    });
                }
            }
        }

        if node.types.is_empty() {
            findings.push(Finding {
                code: "JSONLD_TYPE_MISSING".to_string(),
                severity: Severity::Error,
                category: RuleCategory::Syntax,
                page_url: ctx.page.url.clone(),
                schema_type: None,
                json_path: Some(format!("block[{}]:{}", node.block_index, node.json_path)),
                message: "Nodo JSON-LD privo di proprietà @type.".to_string(),
                expected: Some("Un tipo Schema.org valido (es. WebPage, Article, Organization)"
                    .to_string()),
                found: Some("<mancante>".to_string()),
                hint: Some("Aggiungi una proprietà \"@type\" esplicita al nodo.".to_string()),
            });
        }

        if let Some(map) = node.raw.as_object() {
            // Check direct properties for dangling @id references, invalid URLs, invalid dates.
            for (key, val) in map {
                if key.starts_with('@') {
                    continue;
                }
                let prop_path = format!("block[{}]:{}.{}", node.block_index, node.json_path, key);

                check_dangling_id_refs(ctx, key, val, primary_type.as_deref(), &prop_path, findings);

                if URL_FIELDS.contains(&key.as_str()) {
                    check_url_field(ctx, key, val, primary_type.as_deref(), &prop_path, findings);
                }

                if DATE_FIELDS.contains(&key.as_str()) {
                    check_date_field(ctx, key, val, primary_type.as_deref(), &prop_path, findings);
                }
            }

            // Check dateModified >= datePublished
            if let (Some(pub_raw), Some(mod_raw)) = (
                map.get("datePublished").and_then(Value::as_str),
                map.get("dateModified").and_then(Value::as_str),
            )
                && let (Some(pub_dt), Some(mod_dt)) =
                    (parse_comparable_date(pub_raw), parse_comparable_date(mod_raw))
                    && mod_dt < pub_dt {
                        findings.push(Finding {
                            code: "FIELD_DATE_ORDER".to_string(),
                            severity: Severity::Warning,
                            category: RuleCategory::Syntax,
                            page_url: ctx.page.url.clone(),
                            schema_type: primary_type.clone(),
                            json_path: Some(format!(
                                "block[{}]:{}.dateModified",
                                node.block_index, node.json_path
                            )),
                            message: "dateModified è precedente a datePublished.".to_string(),
                            expected: Some(format!(">= {pub_raw}")),
                            found: Some(mod_raw.to_string()),
                            hint: Some(
                                "Verifica le date di pubblicazione e ultima modifica."
                                    .to_string(),
                            ),
                        });
                    }
        }
    }

    // 4. Duplicate singleton schema types on the same page (e.g. multiple FAQPage or BreadcrumbList)
    for (schema_type, count) in singleton_type_counts {
        if count > 1 {
            findings.push(Finding {
                code: "DUPLICATE_SCHEMA_TYPE".to_string(),
                severity: Severity::Warning,
                category: RuleCategory::Syntax,
                page_url: ctx.page.url.clone(),
                schema_type: Some(schema_type.to_string()),
                json_path: None,
                message: format!(
                    "Trovate {count} dichiarazioni separate di '{schema_type}' nella stessa pagina."
                ),
                expected: Some(format!("Una sola entità '{schema_type}' per pagina")),
                found: Some(format!("{count} occorrenze")),
                hint: Some(format!(
                    "Unisci le proprietà in un unico nodo {schema_type} (spesso i duplicati derivano da plugin SEO e tema attivi insieme)."
                )),
            });
        }
    }
}

enum ContextValidity {
    ValidHttps,
    ValidHttp,
    Invalid,
}

fn classify_context(context: Option<&Value>) -> ContextValidity {
    let Some(val) = context else {
        return ContextValidity::Invalid;
    };
    match val {
        Value::String(s) => classify_context_str(s),
        Value::Array(items) => {
            let mut saw_http = false;
            for item in items {
                match classify_context(Some(item)) {
                    ContextValidity::ValidHttps => return ContextValidity::ValidHttps,
                    ContextValidity::ValidHttp => saw_http = true,
                    ContextValidity::Invalid => {}
                }
            }
            if saw_http {
                ContextValidity::ValidHttp
            } else {
                ContextValidity::Invalid
            }
        }
        Value::Object(map) => {
            if let Some(vocab) = map.get("@vocab").and_then(Value::as_str) {
                return classify_context_str(vocab);
            }
            if let Some(schema) = map.get("schema").and_then(Value::as_str) {
                return classify_context_str(schema);
            }
            ContextValidity::Invalid
        }
        _ => ContextValidity::Invalid,
    }
}

fn classify_context_str(raw: &str) -> ContextValidity {
    let norm = raw.trim().trim_end_matches('/').to_ascii_lowercase();
    if norm == "https://schema.org" || norm == "https://www.schema.org" {
        ContextValidity::ValidHttps
    } else if norm == "http://schema.org" || norm == "http://www.schema.org" {
        ContextValidity::ValidHttp
    } else {
        ContextValidity::Invalid
    }
}

fn check_dangling_id_refs(
    ctx: &RuleContext<'_>,
    key: &str,
    val: &Value,
    schema_type: Option<&str>,
    prop_path: &str,
    findings: &mut Vec<Finding>,
) {
    match val {
        Value::Object(map) if map.len() == 1 && map.contains_key("@id") => {
            let Some(ref_id) = map.get("@id").and_then(Value::as_str).map(str::trim) else {
                return;
            };
            if ref_id.is_empty() {
                return;
            }
            // Plain URL references on `mainEntityOfPage` or `isPartOf` without a `#fragment`
            // are commonly used as external/canonical page URLs rather than graph node IDs.
            if matches!(key, "mainEntityOfPage" | "isPartOf") && !ref_id.contains('#') {
                return;
            }
            if !ctx.extracted.jsonld.nodes_by_id.contains_key(ref_id) {
                findings.push(Finding {
                    code: "GRAPH_DANGLING_ID".to_string(),
                    severity: Severity::Warning,
                    category: RuleCategory::Syntax,
                    page_url: ctx.page.url.clone(),
                    schema_type: schema_type.map(ToString::to_string),
                    json_path: Some(prop_path.to_string()),
                    message: format!(
                        "Riferimento @id '{ref_id}' su '{key}' non corrisponde ad alcun nodo definito nel JSON-LD della pagina."
                    ),
                    expected: Some(format!("Nodo con \"@id\": \"{ref_id}\" nel @graph")),
                    found: Some(ref_id.to_string()),
                    hint: Some(
                        "Definisci il nodo referenziato nel @graph della pagina oppure verifica che l'@id combaci esattamente."
                            .to_string(),
                    ),
                });
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                let item_path = format!("{prop_path}[{i}]");
                check_dangling_id_refs(ctx, key, item, schema_type, &item_path, findings);
            }
        }
        _ => {}
    }
}

fn check_url_field(
    ctx: &RuleContext<'_>,
    key: &str,
    val: &Value,
    schema_type: Option<&str>,
    prop_path: &str,
    findings: &mut Vec<Finding>,
) {
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || !is_valid_http_url(trimmed) {
                findings.push(Finding {
                    code: "FIELD_INVALID_URL".to_string(),
                    severity: Severity::Error,
                    category: RuleCategory::Syntax,
                    page_url: ctx.page.url.clone(),
                    schema_type: schema_type.map(ToString::to_string),
                    json_path: Some(prop_path.to_string()),
                    message: format!("La proprietà '{key}' contiene un URL non valido o relativo."),
                    expected: Some("URL assoluto http:// o https:// valido".to_string()),
                    found: Some(trimmed.to_string()),
                    hint: Some(
                        "Usa un URL assoluto completo (es. https://esempio.it/percorso/)."
                            .to_string(),
                    ),
                });
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                if item.is_string() {
                    let item_path = format!("{prop_path}[{i}]");
                    check_url_field(ctx, key, item, schema_type, &item_path, findings);
                }
            }
        }
        _ => {}
    }
}

fn is_valid_http_url(raw: &str) -> bool {
    if raw.contains(char::is_whitespace) {
        return false;
    }
    match Url::parse(raw) {
        Ok(u) => matches!(u.scheme(), "http" | "https") && u.host_str().is_some(),
        Err(_) => false,
    }
}

fn check_date_field(
    ctx: &RuleContext<'_>,
    key: &str,
    val: &Value,
    schema_type: Option<&str>,
    prop_path: &str,
    findings: &mut Vec<Finding>,
) {
    let Some(raw) = val.as_str() else {
        return;
    };
    let trimmed = raw.trim();
    let allow_year_only = key == "foundingDate";
    if !is_valid_iso8601_date(trimmed, allow_year_only) {
        findings.push(Finding {
            code: "FIELD_INVALID_DATE".to_string(),
            severity: Severity::Error,
            category: RuleCategory::Syntax,
            page_url: ctx.page.url.clone(),
            schema_type: schema_type.map(ToString::to_string),
            json_path: Some(prop_path.to_string()),
            message: format!("La proprietà '{key}' non è una data ISO-8601 valida."),
            expected: Some("YYYY-MM-DD oppure YYYY-MM-DDTHH:MM:SS+01:00".to_string()),
            found: Some(trimmed.to_string()),
            hint: Some(
                "Formatta la data secondo ISO-8601 (es. 2026-03-15 o 2026-03-15T10:30:00+01:00)."
                    .to_string(),
            ),
        });
    }
}

fn is_valid_iso8601_date(raw: &str, allow_year_only: bool) -> bool {
    if raw.is_empty() {
        return false;
    }
    if DateTime::parse_from_rfc3339(raw).is_ok() {
        return true;
    }
    if NaiveDate::parse_from_str(raw, "%Y-%m-%d").is_ok() {
        return true;
    }
    if NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S").is_ok()
        || NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M").is_ok()
        || NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S").is_ok()
    {
        return true;
    }
    // Support timezone without colon, e.g. +0100
    if DateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%z").is_ok() {
        return true;
    }
    if allow_year_only && year_only_regex().is_match(raw) {
        return true;
    }
    false
}

fn parse_comparable_date(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.timestamp());
    }
    if let Ok(dt) = DateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S%z") {
        return Some(dt.timestamp());
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S") {
        return Some(ndt.and_utc().timestamp());
    }
    if let Ok(nd) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        return Some(nd.and_hms_opt(0, 0, 0)?.and_utc().timestamp());
    }
    None
}
