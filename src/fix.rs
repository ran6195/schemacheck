//! Deterministic, surgical offline JSON-LD auto-fixer (`--fix` / `--dry-run`).
//!
//! Only modifies the inner text of `<script type="application/ld+json">` tags (or removes
//! empty standalone `FAQPage` blocks when `--fix-hidden-faq` is enabled), preserving all
//! surrounding HTML bytes verbatim.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use url::Url;

use crate::cli::FixOptions;
use crate::error::{AppError, AppResult};
use crate::extract::jsonld::normalize_schema_type;
use crate::extract::{self, ExtractedPage};
use crate::model::{PageDocument, PageFacts};
use crate::rules::{
    is_org_or_local_business_node, prop_str, strip_html_tags, token_overlap_ratio,
};

const URL_FIELDS: &[&str] = &[
    "url",
    "sameAs",
    "logo",
    "image",
    "item",
    "contentUrl",
    "embedUrl",
];

const WEBPAGE_TYPES: &[&str] = &[
    "WebPage",
    "AboutPage",
    "ContactPage",
    "CollectionPage",
    "ItemPage",
    "ProfilePage",
    "SearchResultsPage",
];

const ARTICLE_TYPES: &[&str] = &[
    "Article",
    "BlogPosting",
    "NewsArticle",
    "TechArticle",
    "ScholarlyArticle",
];

/// A single applied (or previewed, in `--dry-run`) JSON-LD fix.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixAction {
    pub file: String,
    pub page_url: String,
    pub code: String,
    pub description: String,
}

/// Summary of an offline `--fix` pass.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FixSummary {
    pub dry_run: bool,
    pub files_modified: usize,
    pub total_fixes: usize,
    pub fixes_by_code: BTreeMap<String, usize>,
    pub actions: Vec<FixAction>,
}

struct ScriptSpan {
    full_start: usize,
    full_end: usize,
    body_start: usize,
    body_end: usize,
}

pub(crate) struct OrgIdentity {
    pub(crate) id: Option<String>,
    pub(crate) name: Option<String>,
}

fn script_tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?is)<script\b([^>]*)>(.*?)</script\s*>").expect("valid script regex")
    })
}

fn jsonld_type_attr_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)\btype\s*=\s*(?:"\s*application/ld\+json(?:\s*;[^"]*)?"|'\s*application/ld\+json(?:\s*;[^']*)?'|application/ld\+json\b)"#)
            .expect("valid type attr regex")
    })
}

/// Runs deterministic offline JSON-LD fixes over all non-skipped pages loaded from `site_root`.
///
/// When `options.dry_run` is `false`, writes updated HTML files in-place and updates
/// `page.html` in memory so the subsequent audit pass reflects the fixed state immediately.
pub async fn apply_fixes(
    site_root: &Path,
    base_url: Option<&Url>,
    options: &FixOptions,
    pages: &mut [PageDocument],
) -> AppResult<FixSummary> {
    let mut summary = FixSummary {
        dry_run: options.dry_run,
        ..Default::default()
    };

    for page in pages.iter_mut() {
        let Some(local_file) = page.local_file.clone() else {
            continue;
        };

        let extracted = extract::extract_page(page);
        if extracted.facts.is_meta_refresh_redirect || extracted.facts.is_noindex {
            continue;
        }

        let spans = find_jsonld_script_spans(&page.html);
        if spans.is_empty() {
            continue;
        }

        let org_identity = find_page_org_identity(&extracted);
        let page_parsed_url = Url::parse(&page.url).ok();

        let mut replacements: Vec<(usize, usize, String)> = Vec::new();
        let mut page_actions: Vec<FixAction> = Vec::new();

        for span in &spans {
            let raw_body = page.html[span.body_start..span.body_end].trim();
            let Ok(mut json_val) = serde_json::from_str::<Value>(raw_body) else {
                continue; // Do not touch syntactically broken JSON blocks
            };

            let mut block_changed = false;
            let mut drop_block = false;

            fix_value_tree(
                &mut json_val,
                true,
                FixTarget {
                    site_root: Some(site_root),
                    local_file: Some(&local_file),
                    base_url,
                    page_url_parsed: page_parsed_url.as_ref(),
                    page_url_str: &page.url,
                    facts: &extracted.facts,
                    org: org_identity.as_ref(),
                    options,
                },
                &mut block_changed,
                &mut drop_block,
                &mut page_actions,
            );

            if drop_block {
                replacements.push((span.full_start, span.full_end, String::new()));
            } else if block_changed {
                let serialized = serde_json::to_string_pretty(&json_val)?
                    .replace("</", "<\\/");
                replacements.push((span.body_start, span.body_end, format!("\n{serialized}\n")));
            }
        }

        if replacements.is_empty() {
            continue;
        }

        // Apply surgical byte-range edits in reverse offset order so earlier indices stay valid.
        let mut updated_html = page.html.clone();
        for (start, end, replacement) in replacements.into_iter().rev() {
            updated_html.replace_range(start..end, &replacement);
        }

        if !options.dry_run {
            tokio::fs::write(&local_file, &updated_html)
                .await
                .map_err(|source| AppError::Io {
                    path: local_file.clone(),
                    source,
                })?;
            page.html = updated_html;
        }

        summary.files_modified += 1;
        for action in page_actions {
            *summary.fixes_by_code.entry(action.code.clone()).or_insert(0) += 1;
            summary.total_fixes += 1;
            summary.actions.push(action);
        }
    }

    Ok(summary)
}

/// Prints a concise terminal summary of applied (or previewed) fixes.
pub fn print_fix_summary(summary: &FixSummary) {
    let verb = if summary.dry_run {
        "DRY-RUN (nessun file modificato)"
    } else {
        "APPLICATI"
    };
    println!(
        "\nschemacheck --fix [{verb}]: {} fix su {} file",
        summary.total_fixes, summary.files_modified
    );
    if !summary.fixes_by_code.is_empty() {
        for (code, count) in &summary.fixes_by_code {
            println!("  {count:>4}  {code}");
        }
    }
    if summary.dry_run && !summary.actions.is_empty() {
        let max_show = 20usize;
        println!(
            "\nAnteprima modifiche (prime {} di {}):",
            summary.actions.len().min(max_show),
            summary.actions.len()
        );
        for a in summary.actions.iter().take(max_show) {
            println!("  [{}] {} — {}", a.code, a.file, a.description);
        }
        if summary.actions.len() > max_show {
            println!("  ... e altre {} modifiche", summary.actions.len() - max_show);
        }
    }
}

pub(crate) struct FixTarget<'a> {
    pub(crate) site_root: Option<&'a Path>,
    pub(crate) local_file: Option<&'a Path>,
    pub(crate) base_url: Option<&'a Url>,
    pub(crate) page_url_parsed: Option<&'a Url>,
    pub(crate) page_url_str: &'a str,
    pub(crate) facts: &'a PageFacts,
    pub(crate) org: Option<&'a OrgIdentity>,
    pub(crate) options: &'a FixOptions,
}

impl<'a> FixTarget<'a> {
    fn record(&self, actions: &mut Vec<FixAction>, code: &str, description: impl Into<String>) {
        actions.push(FixAction {
            file: self
                .local_file
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| self.page_url_str.to_string()),
            page_url: self.page_url_str.to_string(),
            code: code.to_string(),
            description: description.into(),
        });
    }
}

fn find_jsonld_script_spans(html: &str) -> Vec<ScriptSpan> {
    let mut spans = Vec::new();
    for cap in script_tag_regex().captures_iter(html) {
        let Some(full) = cap.get(0) else { continue };
        let Some(attrs) = cap.get(1) else { continue };
        let Some(body) = cap.get(2) else { continue };
        if jsonld_type_attr_regex().is_match(attrs.as_str()) {
            spans.push(ScriptSpan {
                full_start: full.start(),
                full_end: full.end(),
                body_start: body.start(),
                body_end: body.end(),
            });
        }
    }
    spans
}

pub(crate) fn find_page_org_identity(extracted: &ExtractedPage) -> Option<OrgIdentity> {
    // Prefer an Organization/LocalBusiness that declares an `@id`.
    for node in &extracted.jsonld.nodes {
        if is_org_or_local_business_node(node) && node.id.is_some() {
            return Some(OrgIdentity {
                id: node.id.clone(),
                name: prop_str(&node.raw, "name").map(ToString::to_string),
            });
        }
    }
    for node in &extracted.jsonld.nodes {
        if is_org_or_local_business_node(node) {
            return Some(OrgIdentity {
                id: None,
                name: prop_str(&node.raw, "name").map(ToString::to_string),
            });
        }
    }
    None
}

pub(crate) fn fix_value_tree(
    val: &mut Value,
    is_top_or_graph: bool,
    target: FixTarget<'_>,
    changed: &mut bool,
    drop_self: &mut bool,
    actions: &mut Vec<FixAction>,
) {
    match val {
        Value::Array(items) => {
            let mut idx = 0;
            while idx < items.len() {
                let mut drop_item = false;
                fix_value_tree(
                    &mut items[idx],
                    is_top_or_graph,
                    FixTarget { ..target },
                    changed,
                    &mut drop_item,
                    actions,
                );
                if drop_item {
                    items.remove(idx);
                    *changed = true;
                } else {
                    idx += 1;
                }
            }
            if is_top_or_graph && items.is_empty() {
                *drop_self = true;
            }
        }
        Value::Object(map) => {
            // 1. Upgrade `@context` from http://schema.org -> https://schema.org
            if let Some(ctx_val) = map.get_mut("@context")
                && fix_http_context(ctx_val)
            {
                *changed = true;
                target.record(
                    actions,
                    "JSONLD_CONTEXT_HTTP",
                    "Aggiornato @context da http://schema.org a https://schema.org",
                );
            }

            // 2. If container has `@graph`, recurse into `@graph` entries
            if let Some(graph_val) = map.get_mut("@graph") {
                let mut drop_graph = false;
                fix_value_tree(
                    graph_val,
                    true,
                    FixTarget { ..target },
                    changed,
                    &mut drop_graph,
                    actions,
                );
                if drop_graph && !map.contains_key("@type") {
                    *drop_self = true;
                }
                return;
            }

            let types = extract_node_types(map);

            // 3. Resolve relative URL fields (handles both root-relative and `--link-mode relative` paths)
            if target.base_url.is_some() {
                for &field in URL_FIELDS {
                    if let Some(field_val) = map.get_mut(field)
                        && fix_relative_urls_in_value(field_val, &target)
                    {
                        *changed = true;
                        target.record(
                            actions,
                            "FIELD_INVALID_URL",
                            format!("Convertito URL relativo in assoluto su '{field}'"),
                        );
                    }
                }
            }

            // 4. `inLanguage` on WebSite / WebPage / Article from `<html lang>`
            if let Some(html_lang) = target.facts.html_lang.as_deref()
                && (has_type(&types, &["WebSite"])
                    || has_type(&types, WEBPAGE_TYPES)
                    || has_type(&types, ARTICLE_TYPES))
            {
                let norm_html = format_bcp47(html_lang);
                let html_primary = primary_lang(&norm_html);
                let existing_lang = map
                    .get("inLanguage")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                match existing_lang {
                    None if !norm_html.is_empty() => {
                        map.insert("inLanguage".to_string(), Value::String(norm_html.clone()));
                        *changed = true;
                        target.record(
                            actions,
                            "SCHEMA_RECOMMENDED_FIELD",
                            format!("Impostato inLanguage='{norm_html}' da <html lang>"),
                        );
                    }
                    Some(existing)
                        if !html_primary.is_empty() && primary_lang(&existing) != html_primary =>
                    {
                        map.insert("inLanguage".to_string(), Value::String(norm_html.clone()));
                        *changed = true;
                        target.record(
                            actions,
                            "MATCH_LANGUAGE",
                            format!("Allineato inLanguage da '{existing}' a '{norm_html}'"),
                        );
                    }
                    _ => {}
                }
            }

            // 5. `WebPage.description` from `<meta name="description">`
            if has_type(&types, WEBPAGE_TYPES)
                && !has_non_empty(map, "description")
                && let Some(meta_desc) = target.facts.meta_description.as_deref()
            {
                map.insert(
                    "description".to_string(),
                    Value::String(meta_desc.to_string()),
                );
                *changed = true;
                target.record(
                    actions,
                    "SCHEMA_RECOMMENDED_FIELD",
                    "Compilato WebPage.description da <meta name=\"description\">",
                );
            }

            // 6. `Organization` / `LocalBusiness` logo from `[fix].organization_logo` / `--fix-logo`
            if is_top_or_graph
                && is_org_type_list(&types)
                && !has_non_empty(map, "logo")
                && let Some(logo_url) = target.options.organization_logo.as_deref()
            {
                map.insert("logo".to_string(), Value::String(logo_url.to_string()));
                *changed = true;
                target.record(
                    actions,
                    "SCHEMA_RECOMMENDED_FIELD",
                    format!("Impostato Organization.logo='{logo_url}'"),
                );
            }

            // 7. `Article` fixes: publisher, author, datePublished, dateModified
            if has_type(&types, ARTICLE_TYPES) {
                if !has_non_empty(map, "publisher")
                    && let Some(org) = target.org
                {
                    if let Some(org_id) = &org.id {
                        map.insert("publisher".to_string(), json!({ "@id": org_id }));
                        *changed = true;
                        target.record(
                            actions,
                            "SCHEMA_RECOMMENDED_FIELD",
                            format!("Collegato Article.publisher a @id '{org_id}'"),
                        );
                    } else if let Some(org_name) = &org.name {
                        map.insert(
                            "publisher".to_string(),
                            json!({ "@type": "Organization", "name": org_name }),
                        );
                        *changed = true;
                        target.record(
                            actions,
                            "SCHEMA_RECOMMENDED_FIELD",
                            format!("Impostato Article.publisher='{org_name}'"),
                        );
                    }
                }

                if !has_non_empty(map, "author")
                    && let Some(def_author) = target.options.default_author.as_deref()
                {
                    if def_author.eq_ignore_ascii_case("@org") {
                        if let Some(org) = target.org {
                            if let Some(org_id) = &org.id {
                                map.insert("author".to_string(), json!({ "@id": org_id }));
                                *changed = true;
                                target.record(
                                    actions,
                                    "SCHEMA_REQUIRED_FIELD",
                                    format!("Collegato Article.author a @id '{org_id}'"),
                                );
                            } else if let Some(org_name) = &org.name {
                                map.insert(
                                    "author".to_string(),
                                    json!({ "@type": "Organization", "name": org_name }),
                                );
                                *changed = true;
                                target.record(
                                    actions,
                                    "SCHEMA_REQUIRED_FIELD",
                                    format!("Impostato Article.author='{org_name}'"),
                                );
                            }
                        }
                    } else {
                        map.insert(
                            "author".to_string(),
                            json!({
                                "@type": target.options.default_author_type,
                                "name": def_author
                            }),
                        );
                        *changed = true;
                        target.record(
                            actions,
                            "SCHEMA_REQUIRED_FIELD",
                            format!("Impostato Article.author='{def_author}'"),
                        );
                    }
                }

                if !has_non_empty(map, "datePublished") {
                    let candidate = target
                        .facts
                        .article_published_time
                        .as_deref()
                        .or_else(|| target.facts.time_datetimes.first().map(String::as_str));
                    if let Some(dt) = candidate {
                        map.insert("datePublished".to_string(), Value::String(dt.to_string()));
                        *changed = true;
                        target.record(
                            actions,
                            "SCHEMA_REQUIRED_FIELD",
                            format!("Impostato Article.datePublished='{dt}' da metadati HTML"),
                        );
                    }
                }

                if !has_non_empty(map, "dateModified")
                    && let Some(dt) = target.facts.article_modified_time.as_deref()
                {
                    map.insert("dateModified".to_string(), Value::String(dt.to_string()));
                    *changed = true;
                    target.record(
                        actions,
                        "SCHEMA_RECOMMENDED_FIELD",
                        format!("Impostato Article.dateModified='{dt}' da article:modified_time"),
                    );
                }
            }

            // 8. Opt-in `--fix-hidden-faq`: prune empty or non-visible FAQPage questions
            if target.options.remove_hidden_faq && has_type(&types, &["FAQPage"]) {
                let mut remove_faq_node = false;
                if let Some(main_entity) = map.get_mut("mainEntity") {
                    match main_entity {
                        Value::Array(questions) => {
                            let before_len = questions.len();
                            questions.retain(|q| is_faq_question_valid_and_visible(q, target.facts));
                            let removed = before_len - questions.len();
                            if removed > 0 {
                                *changed = true;
                                target.record(
                                    actions,
                                    "MATCH_FAQ_VISIBLE",
                                    format!("Rimosse {removed} domande FAQ vuote o non visibili nel testo HTML"),
                                );
                            }
                            if questions.is_empty() {
                                remove_faq_node = true;
                            }
                        }
                        Value::Object(_)
                            if !is_faq_question_valid_and_visible(main_entity, target.facts) =>
                        {
                            *changed = true;
                            target.record(
                                actions,
                                "MATCH_FAQ_VISIBLE",
                                "Rimossa FAQPage con domanda/risposta vuota o non visibile",
                            );
                            remove_faq_node = true;
                        }
                        _ => {}
                    }
                }
                if remove_faq_node {
                    *drop_self = true;
                    return;
                }
            }

            // 9. Recurse into nested property objects/arrays (e.g. ImageObject, BreadcrumbList, Offer)
            let keys: Vec<String> = map
                .keys()
                .filter(|k| !k.starts_with('@'))
                .cloned()
                .collect();
            for key in keys {
                if let Some(prop_val) = map.get_mut(&key)
                    && matches!(prop_val, Value::Object(_) | Value::Array(_))
                {
                    let mut dummy_drop = false;
                    fix_value_tree(
                        prop_val,
                        false,
                        FixTarget { ..target },
                        changed,
                        &mut dummy_drop,
                        actions,
                    );
                }
            }
        }
        _ => {}
    }
}

fn fix_http_context(val: &mut Value) -> bool {
    match val {
        Value::String(s) => {
            let norm = s.trim().trim_end_matches('/').to_ascii_lowercase();
            if norm == "http://schema.org" || norm == "http://www.schema.org" {
                *s = "https://schema.org".to_string();
                return true;
            }
            false
        }
        Value::Array(items) => {
            let mut any = false;
            for item in items {
                if fix_http_context(item) {
                    any = true;
                }
            }
            any
        }
        _ => false,
    }
}

fn fix_relative_urls_in_value(val: &mut Value, target: &FixTarget<'_>) -> bool {
    let Some(base_url) = target.base_url else {
        return false;
    };
    match val {
        Value::String(s) => {
            if let Some(resolved) = resolve_relative_url(
                s,
                base_url,
                target.page_url_parsed,
                target.site_root,
                target.local_file,
            ) {
                *s = resolved;
                return true;
            }
            false
        }
        Value::Array(items) => {
            let mut any = false;
            for item in items {
                if item.is_string() && fix_relative_urls_in_value(item, target) {
                    any = true;
                }
            }
            any
        }
        _ => false,
    }
}

/// Resolves a relative URL string into an absolute `http(s)://...` URL, supporting both
/// site-root-relative paths (`images/foo.jpg`, `/images/foo.jpg`) and subdirectory-relative
/// paths (`../images/foo.jpg` produced by `joomla2static --link-mode relative`).
pub(crate) fn resolve_relative_url(
    raw: &str,
    base_url: &Url,
    page_url: Option<&Url>,
    site_root: Option<&Path>,
    local_file: Option<&Path>,
) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('{')
        || trimmed.contains(char::is_whitespace)
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("mailto:")
        || trimmed.starts_with("tel:")
        || trimmed.starts_with("data:")
        || trimmed.starts_with('#')
    {
        return None;
    }

    // Protocol-relative URL: //cdn.example.com/img.jpg
    if trimmed.starts_with("//") {
        let candidate = format!("{}:{trimmed}", base_url.scheme());
        return Url::parse(&candidate).ok().map(|u| u.to_string());
    }

    // Root-relative URL: /images/foo.jpg
    if trimmed.starts_with('/') {
        let joined = join_base_and_rel(base_url, trimmed)?;
        return Some(joined);
    }

    // Relative path without leading slash (e.g. `images/foo.jpg` or `../images/foo.jpg`):
    // Check filesystem (when offline) to disambiguate page-relative vs site-root-relative cleanly.
    let clean_fs_part = trimmed
        .split('?')
        .next()
        .unwrap_or(trimmed)
        .split('#')
        .next()
        .unwrap_or(trimmed);

    let exists_page_relative = local_file
        .and_then(Path::parent)
        .map(|p| normalize_fs_path(&p.join(clean_fs_part)).is_file())
        .unwrap_or(false);
    let exists_root_relative = site_root
        .map(|root| root.join(clean_fs_part).is_file())
        .unwrap_or(false);

    let use_page_base = if exists_page_relative && !exists_root_relative {
        true
    } else if exists_root_relative && !exists_page_relative {
        false
    } else if local_file.is_none() && site_root.is_none() {
        // Online mode: standard RFC 3986 resolution relative to the page URL.
        page_url.is_some()
    } else {
        trimmed.starts_with("../") || trimmed.starts_with("./")
    };

    if use_page_base && let Some(p_url) = page_url {
        return p_url.join(trimmed).ok().map(|u| u.to_string());
    }

    join_base_and_rel(base_url, trimmed)
}

fn join_base_and_rel(base_url: &Url, rel: &str) -> Option<String> {
    let base_str = base_url.as_str().trim_end_matches('/');
    let rel_trimmed = rel.trim_start_matches('/');
    let candidate = format!("{base_str}/{rel_trimmed}");
    Url::parse(&candidate).ok().map(|u| u.to_string())
}

fn normalize_fs_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn is_faq_question_valid_and_visible(q: &Value, facts: &PageFacts) -> bool {
    let Some(q_name) = prop_str(q, "name") else {
        return false;
    };
    let Some(ans_raw) = q
        .get("acceptedAnswer")
        .and_then(|a| prop_str(a, "text"))
    else {
        return false;
    };
    let plain_ans = strip_html_tags(ans_raw);
    if plain_ans.trim().is_empty() {
        return false;
    }
    if facts.visible_text.is_empty() {
        return true;
    }
    token_overlap_ratio(q_name, &facts.visible_text) >= 0.7
        && token_overlap_ratio(&plain_ans, &facts.visible_text) >= 0.6
}

pub(crate) fn extract_node_types(map: &Map<String, Value>) -> Vec<String> {
    match map.get("@type") {
        Some(Value::String(s)) => vec![s.trim().to_string()],
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_string())
            .collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn has_type(types: &[String], candidates: &[&str]) -> bool {
    types.iter().any(|t| {
        let norm = normalize_schema_type(t);
        candidates.iter().any(|c| norm.eq_ignore_ascii_case(c))
    })
}

fn is_org_type_list(types: &[String]) -> bool {
    let dummy_node = crate::model::JsonLdNode {
        block_index: 0,
        json_path: "$".to_string(),
        context: None,
        id: None,
        types: types.to_vec(),
        raw: Value::Null,
    };
    is_org_or_local_business_node(&dummy_node)
}

pub(crate) fn has_non_empty(map: &Map<String, Value>, key: &str) -> bool {
    match map.get(key) {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Number(_)) | Some(Value::Bool(_)) => true,
    }
}

pub(crate) fn format_bcp47(raw: &str) -> String {
    let trimmed = raw.trim().replace('_', "-");
    let parts: Vec<&str> = trimmed.split('-').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        [] => String::new(),
        [lang] => lang.to_ascii_lowercase(),
        [lang, region, ..] => format!(
            "{}-{}",
            lang.to_ascii_lowercase(),
            region.to_ascii_uppercase()
        ),
    }
}

fn primary_lang(raw: &str) -> String {
    raw.trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}
