//! Deterministic JSON-LD suggestion generator and per-page snippet exporter (`--suggest-jsonld`).
//!
//! Works in both online (`--url`, `--crawl`, `--sitemap`) and offline (`--dir`) modes:
//! - For pages missing JSON-LD (`JSONLD_MISSING`) or with unparseable JSON-LD, generates a clean
//!   Schema.org `@graph` scaffold built exclusively from verified HTML facts.
//! - For pages with existing JSON-LD and fixable issues, applies deterministic in-memory
//!   corrections and outputs ready-to-paste `<script type="application/ld+json">` snippets.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use url::Url;

use crate::cli::{AuditConfig, AuditInput, FixOptions};
use crate::error::{AppError, AppResult};
use crate::extract::ExtractedPage;
use crate::fix::{
    self, FixAction, FixTarget, OrgIdentity, extract_node_types, find_page_org_identity,
    format_bcp47, has_non_empty, has_type, resolve_relative_url,
};
use crate::model::{
    Finding, PageAudit, PageDocument, PageFacts, SuggestedJsonLd, SuggestionMode,
};
use crate::rules::{is_org_or_local_business_node, prop_str, token_overlap_ratio};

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

/// Site-wide identity inferred from audited pages so generated scaffolds stay cross-page consistent.
#[derive(Debug, Clone, Default)]
struct SiteIdentity {
    org_id: Option<String>,
    org_name: Option<String>,
    org_url: Option<String>,
    org_logo: Option<String>,
    website_id: Option<String>,
    website_name: Option<String>,
}

/// Generates deterministic [`SuggestedJsonLd`] snippets for all eligible audited pages.
///
/// Returns the number of pages for which a suggestion was attached.
pub fn generate_suggestions(
    config: &AuditConfig,
    extracted_pages: &[(PageDocument, ExtractedPage)],
    base_url: Option<&Url>,
    page_audits: &mut [PageAudit],
) -> usize {
    let site_root = match &config.input {
        AuditInput::OfflineDir { dir, .. } => Some(dir.as_path()),
        _ => None,
    };

    let site_identity = infer_site_identity(extracted_pages, base_url, &config.fix);
    let mut generated_count = 0usize;

    for ((page, extracted), audit) in extracted_pages.iter().zip(page_audits.iter_mut()) {
        if audit.skipped {
            continue;
        }

        let suggestion = build_page_suggestion(
            page,
            extracted,
            audit,
            base_url,
            site_root,
            &site_identity,
            &config.fix,
        );

        if suggestion.is_some() {
            audit.suggested_jsonld = suggestion;
            generated_count += 1;
        }
    }

    generated_count
}

/// Exports all attached [`SuggestedJsonLd`] snippets into `output_dir`, one `.jsonld.html` file per page.
///
/// Updates each suggestion's `output_file` field with the relative path written inside `output_dir`.
pub async fn write_suggestions(output_dir: &Path, pages: &mut [PageAudit]) -> AppResult<usize> {
    let has_any = pages.iter().any(|p| p.suggested_jsonld.is_some());
    if !has_any {
        return Ok(0);
    }

    tokio::fs::create_dir_all(output_dir)
        .await
        .map_err(|source| AppError::Io {
            path: output_dir.to_path_buf(),
            source,
        })?;

    let mut used_paths: HashSet<String> = HashSet::new();
    let mut written = 0usize;

    for page in pages.iter_mut() {
        let Some(suggestion) = page.suggested_jsonld.as_mut() else {
            continue;
        };

        let rel_path = unique_rel_path(&page.url, &page.path, &mut used_paths);
        let full_path = output_dir.join(&rel_path);
        if let Some(parent) = full_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|source| AppError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
        }

        let file_content = format_suggestion_file(&page.url, suggestion);
        tokio::fs::write(&full_path, file_content)
            .await
            .map_err(|source| AppError::Io {
                path: full_path.clone(),
                source,
            })?;

        suggestion.output_file = Some(rel_path);
        written += 1;
    }

    Ok(written)
}

fn infer_site_identity(
    extracted_pages: &[(PageDocument, ExtractedPage)],
    base_url: Option<&Url>,
    fix_opts: &FixOptions,
) -> SiteIdentity {
    let mut org_counts: HashMap<(Option<String>, String), usize> = HashMap::new();
    let mut org_logos: HashMap<String, usize> = HashMap::new();
    let mut org_urls: HashMap<String, usize> = HashMap::new();
    let mut site_names: HashMap<String, usize> = HashMap::new();
    let mut website_id: Option<String> = None;

    for (_, extracted) in extracted_pages {
        if let Some(og_site) = &extracted.facts.og_site_name {
            *site_names.entry(og_site.clone()).or_insert(0) += 1;
        }
        for node in &extracted.jsonld.nodes {
            if is_org_or_local_business_node(node) {
                if let Some(name) = prop_str(&node.raw, "name") {
                    *org_counts
                        .entry((node.id.clone(), name.to_string()))
                        .or_insert(0) += 1;
                }
                if let Some(url) = prop_str(&node.raw, "url") {
                    *org_urls.entry(url.to_string()).or_insert(0) += 1;
                }
                if let Some(logo) = extract_url_field(node.raw.get("logo")) {
                    *org_logos.entry(logo).or_insert(0) += 1;
                }
            }
            if node
                .types
                .iter()
                .any(|t| t.eq_ignore_ascii_case("WebSite") || t.ends_with("/WebSite"))
            {
                if website_id.is_none() && node.id.is_some() {
                    website_id = node.id.clone();
                }
                if let Some(name) = prop_str(&node.raw, "name") {
                    *site_names.entry(name.to_string()).or_insert(0) += 2;
                }
            }
        }
    }

    let best_org = org_counts
        .into_iter()
        .max_by(|(k1, c1), (k2, c2)| {
            c1.cmp(c2)
                .then_with(|| k1.0.is_some().cmp(&k2.0.is_some()))
                .then_with(|| k2.1.cmp(&k1.1))
        })
        .map(|(k, _)| k);

    let best_site_name = site_names
        .into_iter()
        .max_by(|(n1, c1), (n2, c2)| c1.cmp(c2).then_with(|| n2.cmp(n1)))
        .map(|(n, _)| n);

    let best_logo = fix_opts.organization_logo.clone().or_else(|| {
        org_logos
            .into_iter()
            .max_by(|(u1, c1), (u2, c2)| c1.cmp(c2).then_with(|| u2.cmp(u1)))
            .map(|(u, _)| u)
    });

    let best_org_url = org_urls
        .into_iter()
        .max_by(|(u1, c1), (u2, c2)| c1.cmp(c2).then_with(|| u2.cmp(u1)))
        .map(|(u, _)| u)
        .or_else(|| base_url.map(origin_root_url));

    let (org_id, org_name) = match best_org {
        Some((id, name)) => (id, Some(name)),
        None => (None, best_site_name.clone()),
    };

    SiteIdentity {
        org_id,
        org_name,
        org_url: best_org_url,
        org_logo: best_logo,
        website_id,
        website_name: best_site_name,
    }
}

fn build_page_suggestion(
    page: &PageDocument,
    extracted: &ExtractedPage,
    audit: &PageAudit,
    base_url: Option<&Url>,
    site_root: Option<&Path>,
    site_identity: &SiteIdentity,
    fix_opts: &FixOptions,
) -> Option<SuggestedJsonLd> {
    let valid_blocks: Vec<&Value> = extracted
        .jsonld
        .blocks
        .iter()
        .filter_map(|b| b.parsed.as_ref())
        .collect();
    let syntax_error_blocks = extracted
        .jsonld
        .blocks
        .iter()
        .filter(|b| b.parse_error.is_some())
        .count();

    // Case 1: Page has no valid JSON-LD at all (`JSONLD_MISSING` or only syntax-broken blocks)
    if valid_blocks.is_empty() {
        return Some(build_scaffold_for_page(
            page,
            &extracted.facts,
            base_url,
            site_root,
            site_identity,
            fix_opts,
            syntax_error_blocks > 0,
        ));
    }

    // Case 2: Page already has valid JSON-LD -> only suggest if there are findings to address.
    if audit.findings.is_empty() {
        return None;
    }

    let page_org = find_page_org_identity(extracted).or_else(|| {
        site_identity.org_name.as_ref().map(|name| OrgIdentity {
            id: site_identity.org_id.clone(),
            name: Some(name.clone()),
        })
    });

    let page_parsed_url = Url::parse(&page.url).ok();
    let effective_base = base_url
        .cloned()
        .or_else(|| page_parsed_url.as_ref().and_then(url_origin_as_url));
    let canonical_url = resolve_canonical_page_url(page, &extracted.facts, effective_base.as_ref());

    let effective_fix_opts = FixOptions {
        enabled: true,
        dry_run: true,
        remove_hidden_faq: fix_opts.remove_hidden_faq
            || has_finding_code(&audit.findings, "MATCH_FAQ_VISIBLE"),
        organization_logo: fix_opts
            .organization_logo
            .clone()
            .or_else(|| site_identity.org_logo.clone()),
        default_author: fix_opts.default_author.clone(),
        default_author_type: if fix_opts.default_author_type.is_empty() {
            "Organization".to_string()
        } else {
            fix_opts.default_author_type.clone()
        },
    };

    let has_url_mismatch = has_finding_code(&audit.findings, "MATCH_URL_CANONICAL")
        || has_finding_code(&audit.findings, "SITE_FOREIGN_DOMAIN");
    let has_headline_mismatch = has_finding_code(&audit.findings, "MATCH_HEADLINE");
    let has_image_mismatch = has_finding_code(&audit.findings, "MATCH_IMAGE");
    let has_breadcrumb_pos_err = has_finding_code(&audit.findings, "SCHEMA_BREADCRUMB_POSITION");

    let mut fixed_blocks: Vec<Value> = Vec::new();
    let mut actions: Vec<FixAction> = Vec::new();
    let mut any_changed = false;
    let mut any_dropped = false;

    for raw_val in valid_blocks {
        let mut val = raw_val.clone();
        let mut block_changed = false;
        let mut drop_block = false;

        // Ensure top-level `@context` exists when missing (`JSONLD_CONTEXT_INVALID`).
        if let Value::Object(map) = &mut val
            && !map.contains_key("@context")
        {
            map.insert(
                "@context".to_string(),
                Value::String("https://schema.org".to_string()),
            );
            block_changed = true;
            actions.push(FixAction {
                file: page.url.clone(),
                page_url: page.url.clone(),
                code: "JSONLD_CONTEXT_INVALID".to_string(),
                description: "Aggiunto @context='https://schema.org' mancante".to_string(),
            });
        }

        fix::fix_value_tree(
            &mut val,
            true,
            FixTarget {
                site_root,
                local_file: page.local_file.as_deref(),
                base_url: effective_base.as_ref(),
                page_url_parsed: page_parsed_url.as_ref(),
                page_url_str: &page.url,
                facts: &extracted.facts,
                org: page_org.as_ref(),
                options: &effective_fix_opts,
            },
            &mut block_changed,
            &mut drop_block,
            &mut actions,
        );

        if !drop_block {
            apply_extra_suggestion_fixes(
                &mut val,
                ExtraFixContext {
                    canonical_url: canonical_url.as_deref(),
                    base_url: effective_base.as_ref(),
                    page_url_parsed: page_parsed_url.as_ref(),
                    site_root,
                    local_file: page.local_file.as_deref(),
                    facts: &extracted.facts,
                    fix_url_mismatch: has_url_mismatch,
                    fix_headline_mismatch: has_headline_mismatch,
                    fix_image_mismatch: has_image_mismatch,
                    fix_breadcrumb_positions: has_breadcrumb_pos_err,
                },
                &mut block_changed,
                &mut actions,
            );
        }

        if drop_block {
            any_dropped = true;
            any_changed = true;
        } else {
            if block_changed {
                any_changed = true;
            }
            fixed_blocks.push(val);
        }
    }

    // If all existing blocks were dropped (e.g. only an invalid/hidden standalone FAQPage),
    // generate a clean WebPage scaffold so the user still gets valid structured data.
    if fixed_blocks.is_empty() && any_dropped {
        let mut scaffold = build_scaffold_for_page(
            page,
            &extracted.facts,
            effective_base.as_ref(),
            site_root,
            site_identity,
            fix_opts,
            syntax_error_blocks > 0,
        );
        for a in actions {
            scaffold.changes.push(format!("[{}] {}", a.code, a.description));
        }
        return Some(scaffold);
    }

    if !any_changed {
        return None;
    }

    let fixed_codes: HashSet<String> = actions.iter().map(|a| a.code.clone()).collect();
    let changes = dedup_preserve_order(
        actions
            .into_iter()
            .map(|a| format!("[{}] {}", a.code, a.description))
            .collect(),
    );

    let mut manual_notes = collect_manual_notes(&audit.findings, &fixed_codes);
    if syntax_error_blocks > 0 {
        manual_notes.insert(
            0,
            format!(
                "La pagina contiene {syntax_error_blocks} blocco/i JSON-LD con errori di sintassi non parsabili: correggerli o rimuoverli manualmente."
            ),
        );
    }

    let html_snippet = render_script_blocks(&fixed_blocks);

    Some(SuggestedJsonLd {
        mode: SuggestionMode::Fixed,
        html_snippet,
        json_blocks: fixed_blocks,
        changes,
        manual_notes,
        output_file: None,
    })
}

fn build_scaffold_for_page(
    page: &PageDocument,
    facts: &PageFacts,
    base_url: Option<&Url>,
    site_root: Option<&Path>,
    site_identity: &SiteIdentity,
    fix_opts: &FixOptions,
    replacing_broken_json: bool,
) -> SuggestedJsonLd {
    let page_parsed_url = Url::parse(&page.url).ok();
    let effective_base = base_url
        .cloned()
        .or_else(|| page_parsed_url.as_ref().and_then(url_origin_as_url));
    let canonical_url = resolve_canonical_page_url(page, facts, effective_base.as_ref())
        .unwrap_or_else(|| page.url.clone());

    let origin_root = effective_base
        .as_ref()
        .map(origin_root_url)
        .unwrap_or_else(|| {
            Url::parse(&canonical_url)
                .ok()
                .map(|u| origin_root_url(&u))
                .unwrap_or_else(|| "/".to_string())
        });

    let website_id = site_identity
        .website_id
        .clone()
        .unwrap_or_else(|| format!("{origin_root}#website"));
    let org_id = site_identity
        .org_id
        .clone()
        .unwrap_or_else(|| format!("{origin_root}#organization"));

    let site_name = site_identity
        .website_name
        .clone()
        .or_else(|| facts.og_site_name.clone())
        .or_else(|| site_identity.org_name.clone())
        .or_else(|| {
            effective_base
                .as_ref()
                .and_then(|u| u.host_str().map(ToString::to_string))
        })
        .or_else(|| facts.title.clone())
        .unwrap_or_else(|| "Website".to_string());

    let lang = facts
        .html_lang
        .as_deref()
        .map(format_bcp47)
        .filter(|l| !l.is_empty());

    let page_name = best_page_title(facts).unwrap_or_else(|| site_name.clone());
    let page_desc = facts
        .meta_description
        .clone()
        .or_else(|| facts.og_description.clone());
    let page_image = best_page_image(
        facts,
        effective_base.as_ref(),
        page_parsed_url.as_ref(),
        site_root,
        page.local_file.as_deref(),
    );

    let mut graph: Vec<Value> = Vec::new();
    let mut changes: Vec<String> = Vec::new();
    let mut manual_notes: Vec<String> = Vec::new();

    if replacing_broken_json {
        manual_notes.push(
            "Il JSON-LD originale aveva errori di sintassi JSON: sostituire il blocco rotto con questo scaffold generato dai metadati HTML.".to_string(),
        );
    }

    // 1. WebSite node
    let mut website_obj = Map::new();
    website_obj.insert("@type".to_string(), json!("WebSite"));
    website_obj.insert("@id".to_string(), json!(website_id));
    website_obj.insert("url".to_string(), json!(origin_root));
    website_obj.insert("name".to_string(), json!(site_name));
    if let Some(l) = &lang {
        website_obj.insert("inLanguage".to_string(), json!(l));
    }

    // 2. Organization node (always include when homepage, site org known, logo configured, or contacts visible)
    let include_org = page.path == "/"
        || site_identity.org_name.is_some()
        || fix_opts.organization_logo.is_some()
        || !facts.tel_links.is_empty()
        || !facts.mailto_links.is_empty();

    if include_org {
        let org_name = site_identity
            .org_name
            .clone()
            .unwrap_or_else(|| site_name.clone());
        let org_url = site_identity
            .org_url
            .clone()
            .unwrap_or_else(|| origin_root.clone());

        let mut org_obj = Map::new();
        org_obj.insert("@type".to_string(), json!("Organization"));
        org_obj.insert("@id".to_string(), json!(org_id));
        org_obj.insert("name".to_string(), json!(org_name));
        org_obj.insert("url".to_string(), json!(org_url));

        if let Some(logo) = fix_opts
            .organization_logo
            .as_ref()
            .or(site_identity.org_logo.as_ref())
        {
            org_obj.insert("logo".to_string(), json!(logo));
        }
        if let Some(tel) = facts.tel_links.first() {
            org_obj.insert("telephone".to_string(), json!(tel));
        }
        if let Some(email) = facts.mailto_links.first() {
            org_obj.insert("email".to_string(), json!(email));
        }

        website_obj.insert("publisher".to_string(), json!({ "@id": org_id }));
        graph.push(Value::Object(org_obj));
        changes.push("Generato nodo Organization dai metadati/contatti del sito".to_string());
    }

    graph.push(Value::Object(website_obj));
    changes.push("Generato nodo WebSite".to_string());

    // 3. BreadcrumbList node (when DOM has >= 2 breadcrumb items)
    let breadcrumb_id = format!("{canonical_url}#breadcrumb");
    let has_breadcrumb = facts.breadcrumb_items.len() >= 2;
    let breadcrumb_node = if has_breadcrumb {
        let mut items = Vec::new();
        for (idx, item) in facts.breadcrumb_items.iter().enumerate() {
            let mut li = Map::new();
            li.insert("@type".to_string(), json!("ListItem"));
            li.insert("position".to_string(), json!(idx + 1));
            li.insert("name".to_string(), json!(item.text));
            if let Some(resolved_href) = resolve_any_url(
                &item.href,
                effective_base.as_ref(),
                page_parsed_url.as_ref(),
                site_root,
                page.local_file.as_deref(),
            ) {
                li.insert("item".to_string(), json!(resolved_href));
            }
            items.push(Value::Object(li));
        }
        Some(json!({
            "@type": "BreadcrumbList",
            "@id": breadcrumb_id,
            "itemListElement": items
        }))
    } else {
        None
    };

    // 4. WebPage node
    let webpage_id = format!("{canonical_url}#webpage");
    let mut webpage_obj = Map::new();
    webpage_obj.insert("@type".to_string(), json!("WebPage"));
    webpage_obj.insert("@id".to_string(), json!(webpage_id));
    webpage_obj.insert("url".to_string(), json!(canonical_url));
    webpage_obj.insert("name".to_string(), json!(page_name));
    if let Some(desc) = &page_desc {
        webpage_obj.insert("description".to_string(), json!(desc));
    }
    if let Some(l) = &lang {
        webpage_obj.insert("inLanguage".to_string(), json!(l));
    }
    if let Some(img) = &page_image {
        webpage_obj.insert("image".to_string(), json!(img));
    }
    webpage_obj.insert("isPartOf".to_string(), json!({ "@id": website_id }));
    if breadcrumb_node.is_some() {
        webpage_obj.insert("breadcrumb".to_string(), json!({ "@id": breadcrumb_id }));
    }
    graph.push(Value::Object(webpage_obj));
    changes.push("Generato nodo WebPage dai metadati HTML (title/h1/description/canonical)".to_string());

    if let Some(bc) = breadcrumb_node {
        graph.push(bc);
        changes.push("Generato nodo BreadcrumbList dal breadcrumb nel DOM".to_string());
    }

    // 5. Article node when deterministic publication metadata exists on a non-root page
    let article_date = facts
        .article_published_time
        .clone()
        .or_else(|| {
            if page.path != "/" && !facts.h1.is_empty() {
                facts.time_datetimes.first().cloned()
            } else {
                None
            }
        });

    if let Some(date_published) = article_date {
        let mut article_obj = Map::new();
        article_obj.insert("@type".to_string(), json!("Article"));
        article_obj.insert("@id".to_string(), json!(format!("{canonical_url}#article")));
        article_obj.insert("headline".to_string(), json!(page_name));
        if page_name.chars().count() > 110 {
            manual_notes.push(
                "Article.headline supera i 110 caratteri: accorciarlo per rispettare la raccomandazione Google."
                    .to_string(),
            );
        }
        if let Some(desc) = &page_desc {
            article_obj.insert("description".to_string(), json!(desc));
        }
        article_obj.insert("url".to_string(), json!(canonical_url));
        article_obj.insert("mainEntityOfPage".to_string(), json!({ "@id": webpage_id }));
        if let Some(l) = &lang {
            article_obj.insert("inLanguage".to_string(), json!(l));
        }
        if let Some(img) = &page_image {
            article_obj.insert("image".to_string(), json!(img));
        } else {
            manual_notes.push(
                "Aggiungere Article.image (nessuna immagine idonea trovata in og:image o <img>)."
                    .to_string(),
            );
        }
        article_obj.insert("datePublished".to_string(), json!(date_published));
        let date_modified = facts
            .article_modified_time
            .as_deref()
            .unwrap_or(date_published.as_str());
        article_obj.insert("dateModified".to_string(), json!(date_modified));
        if include_org {
            article_obj.insert("publisher".to_string(), json!({ "@id": org_id }));
        }

        if let Some(def_author) = fix_opts.default_author.as_deref() {
            if def_author.eq_ignore_ascii_case("@org") && include_org {
                article_obj.insert("author".to_string(), json!({ "@id": org_id }));
            } else {
                let author_type = if fix_opts.default_author_type.is_empty() {
                    "Organization"
                } else {
                    &fix_opts.default_author_type
                };
                article_obj.insert(
                    "author".to_string(),
                    json!({ "@type": author_type, "name": def_author }),
                );
            }
        } else {
            manual_notes.push(
                "Compilare Article.author (oppure rilanciare con --fix-author \"Nome Autore\" o --fix-author @org)."
                    .to_string(),
            );
        }

        graph.push(Value::Object(article_obj));
        changes.push("Generato nodo Article da metadati data/h1 della pagina".to_string());
    }

    let root = json!({
        "@context": "https://schema.org",
        "@graph": graph
    });
    let json_blocks = vec![root];
    let html_snippet = render_script_blocks(&json_blocks);

    SuggestedJsonLd {
        mode: SuggestionMode::Generated,
        html_snippet,
        json_blocks,
        changes,
        manual_notes,
        output_file: None,
    }
}

struct ExtraFixContext<'a> {
    canonical_url: Option<&'a str>,
    base_url: Option<&'a Url>,
    page_url_parsed: Option<&'a Url>,
    site_root: Option<&'a Path>,
    local_file: Option<&'a Path>,
    facts: &'a PageFacts,
    fix_url_mismatch: bool,
    fix_headline_mismatch: bool,
    fix_image_mismatch: bool,
    fix_breadcrumb_positions: bool,
}

fn apply_extra_suggestion_fixes(
    val: &mut Value,
    ctx: ExtraFixContext<'_>,
    changed: &mut bool,
    actions: &mut Vec<FixAction>,
) {
    match val {
        Value::Array(items) => {
            for item in items {
                apply_extra_suggestion_fixes(
                    item,
                    ExtraFixContext { ..ctx },
                    changed,
                    actions,
                );
            }
        }
        Value::Object(map) => {
            if let Some(graph_val) = map.get_mut("@graph") {
                apply_extra_suggestion_fixes(
                    graph_val,
                    ExtraFixContext { ..ctx },
                    changed,
                    actions,
                );
                return;
            }

            let types = extract_node_types(map);

            // 1. Align WebPage.url / Article.mainEntityOfPage (string) to canonical page URL
            if ctx.fix_url_mismatch
                && let Some(canonical) = ctx.canonical_url
            {
                if has_type(&types, WEBPAGE_TYPES)
                    && let Some(Value::String(cur_url)) = map.get_mut("url")
                    && cur_url.trim_end_matches('/') != canonical.trim_end_matches('/')
                {
                    let prev = cur_url.clone();
                    *cur_url = canonical.to_string();
                    *changed = true;
                    actions.push(FixAction {
                        file: canonical.to_string(),
                        page_url: canonical.to_string(),
                        code: "MATCH_URL_CANONICAL".to_string(),
                        description: format!(
                            "Allineato WebPage.url da '{prev}' al canonical '{canonical}'"
                        ),
                    });
                }

                if has_type(&types, ARTICLE_TYPES)
                    && let Some(Value::String(cur_main)) = map.get_mut("mainEntityOfPage")
                    && cur_main.trim_end_matches('/') != canonical.trim_end_matches('/')
                {
                    let prev = cur_main.clone();
                    *cur_main = canonical.to_string();
                    *changed = true;
                    actions.push(FixAction {
                        file: canonical.to_string(),
                        page_url: canonical.to_string(),
                        code: "MATCH_URL_CANONICAL".to_string(),
                        description: format!(
                            "Allineato Article.mainEntityOfPage da '{prev}' al canonical '{canonical}'"
                        ),
                    });
                }
            }

            // 2. Align WebPage.name / Article.headline when MATCH_HEADLINE was flagged
            if ctx.fix_headline_mismatch
                && let Some(expected_title) = best_page_title(ctx.facts)
            {
                let field_opt = if has_type(&types, ARTICLE_TYPES) {
                    Some("headline")
                } else if has_type(&types, WEBPAGE_TYPES) {
                    Some("name")
                } else {
                    None
                };

                if let Some(field) = field_opt
                    && let Some(Value::String(cur)) = map.get_mut(field)
                    && !matches_any_html_title(cur, ctx.facts)
                {
                    let prev = cur.clone();
                    *cur = expected_title.clone();
                    *changed = true;
                    actions.push(FixAction {
                        file: ctx.canonical_url.unwrap_or_default().to_string(),
                        page_url: ctx.canonical_url.unwrap_or_default().to_string(),
                        code: "MATCH_HEADLINE".to_string(),
                        description: format!(
                            "Allineato {field} da '{prev}' a '{expected_title}'"
                        ),
                    });
                }
            }

            // 3. Populate missing Article.image or fix mismatched image from og:image / <img>
            if has_type(&types, ARTICLE_TYPES)
                && (!has_non_empty(map, "image") || ctx.fix_image_mismatch)
                && let Some(best_img) = best_page_image(
                    ctx.facts,
                    ctx.base_url,
                    ctx.page_url_parsed,
                    ctx.site_root,
                    ctx.local_file,
                )
            {
                if !has_non_empty(map, "image") {
                    map.insert("image".to_string(), Value::String(best_img.clone()));
                    *changed = true;
                    actions.push(FixAction {
                        file: ctx.canonical_url.unwrap_or_default().to_string(),
                        page_url: ctx.canonical_url.unwrap_or_default().to_string(),
                        code: "SCHEMA_RECOMMENDED_FIELD".to_string(),
                        description: format!(
                            "Impostato Article.image='{best_img}' da og:image/<img>"
                        ),
                    });
                } else if ctx.fix_image_mismatch
                    && let Some(Value::String(cur_img)) = map.get_mut("image")
                    && !image_present_in_facts(cur_img, ctx.facts)
                {
                    let prev = cur_img.clone();
                    *cur_img = best_img.clone();
                    *changed = true;
                    actions.push(FixAction {
                        file: ctx.canonical_url.unwrap_or_default().to_string(),
                        page_url: ctx.canonical_url.unwrap_or_default().to_string(),
                        code: "MATCH_IMAGE".to_string(),
                        description: format!(
                            "Sostituito Article.image '{prev}' con immagine presente nella pagina '{best_img}'"
                        ),
                    });
                }
            }

            // 4. Renumber non-sequential BreadcrumbList positions
            if ctx.fix_breadcrumb_positions
                && has_type(&types, &["BreadcrumbList"])
                && let Some(Value::Array(items)) = map.get_mut("itemListElement")
            {
                let mut renumbered = false;
                for (idx, item) in items.iter_mut().enumerate() {
                    let expected_pos = (idx + 1) as i64;
                    if let Value::Object(li) = item {
                        let cur_pos = li.get("position").and_then(|v| {
                            v.as_i64()
                                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                        });
                        if cur_pos != Some(expected_pos) {
                            li.insert("position".to_string(), json!(expected_pos));
                            renumbered = true;
                        }
                    }
                }
                if renumbered {
                    *changed = true;
                    actions.push(FixAction {
                        file: ctx.canonical_url.unwrap_or_default().to_string(),
                        page_url: ctx.canonical_url.unwrap_or_default().to_string(),
                        code: "SCHEMA_BREADCRUMB_POSITION".to_string(),
                        description: "Rinumerate le posizioni di BreadcrumbList in sequenza 1..N"
                            .to_string(),
                    });
                }
            }

            // Recurse into nested objects/arrays
            let keys: Vec<String> = map
                .keys()
                .filter(|k| !k.starts_with('@'))
                .cloned()
                .collect();
            for key in keys {
                if let Some(prop_val) = map.get_mut(&key)
                    && matches!(prop_val, Value::Object(_) | Value::Array(_))
                {
                    apply_extra_suggestion_fixes(
                        prop_val,
                        ExtraFixContext { ..ctx },
                        changed,
                        actions,
                    );
                }
            }
        }
        _ => {}
    }
}

fn collect_manual_notes(findings: &[Finding], fixed_codes: &HashSet<String>) -> Vec<String> {
    let mut notes = Vec::new();
    for f in findings {
        if matches!(f.severity, crate::model::Severity::Info) {
            continue;
        }
        let probably_manual = match f.code.as_str() {
            "ASSET_BROKEN"
            | "GRAPH_DANGLING_ID"
            | "DUPLICATE_SCHEMA_TYPE"
            | "FIELD_INVALID_DATE"
            | "FIELD_DATE_ORDER"
            | "MATCH_PRICE_VISIBLE"
            | "MATCH_CONTACT_VISIBLE"
            | "MATCH_BREADCRUMB_DOM"
            | "MATCH_DATE_VISIBLE"
            | "SCHEMA_HEADLINE_TOO_LONG"
            | "JSONLD_TYPE_MISSING" => true,
            "SCHEMA_REQUIRED_FIELD" => !fixed_codes.contains("SCHEMA_REQUIRED_FIELD"),
            _ => false,
        };
        if probably_manual {
            let note = if let Some(hint) = &f.hint {
                format!("[{}] {} — {}", f.code, f.message, hint)
            } else {
                format!("[{}] {}", f.code, f.message)
            };
            notes.push(note);
        }
    }
    dedup_preserve_order(notes)
}

fn render_script_blocks(blocks: &[Value]) -> String {
    blocks
        .iter()
        .filter_map(|v| {
            serde_json::to_string_pretty(v).ok().map(|json_str| {
                let safe = json_str.replace("</", "<\\/");
                format!("<script type=\"application/ld+json\">\n{safe}\n</script>")
            })
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn format_suggestion_file(page_url: &str, suggestion: &SuggestedJsonLd) -> String {
    let mode_label = match suggestion.mode {
        SuggestionMode::Generated => "generated (nuovo JSON-LD dai metadati HTML)",
        SuggestionMode::Fixed => "fixed (JSON-LD esistente corretto)",
    };

    let mut out = String::new();
    out.push_str("<!--\n");
    out.push_str("  schemacheck JSON-LD suggestion\n");
    out.push_str(&format!("  Page : {}\n", page_url.replace("-->", "-- >")));
    out.push_str(&format!("  Mode : {mode_label}\n"));
    if !suggestion.changes.is_empty() {
        out.push_str("  Changes:\n");
        for c in &suggestion.changes {
            out.push_str(&format!("    - {}\n", c.replace("-->", "-- >")));
        }
    }
    if !suggestion.manual_notes.is_empty() {
        out.push_str("  Manual review:\n");
        for n in &suggestion.manual_notes {
            out.push_str(&format!("    - {}\n", n.replace("-->", "-- >")));
        }
    }
    out.push_str("-->\n");
    out.push_str(&suggestion.html_snippet);
    out.push('\n');
    out
}

/// Maps a page URL/path into a collision-free, safe relative `.jsonld.html` file path.
fn unique_rel_path(page_url: &str, page_path: &str, used: &mut HashSet<String>) -> String {
    let base_rel = suggestion_rel_path(page_url, page_path);
    if used.insert(base_rel.clone()) {
        return base_rel;
    }

    let stem = base_rel
        .strip_suffix(".jsonld.html")
        .unwrap_or(&base_rel);
    let mut counter = 2usize;
    loop {
        let candidate = format!("{stem}-{counter}.jsonld.html");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        counter += 1;
    }
}

fn suggestion_rel_path(page_url: &str, page_path: &str) -> String {
    let parsed = Url::parse(page_url).ok();
    let raw_path = parsed
        .as_ref()
        .map(|u| u.path())
        .unwrap_or(page_path);
    let query_suffix = parsed
        .as_ref()
        .and_then(|u| u.query())
        .map(sanitize_segment)
        .filter(|s| !s.is_empty());

    let trimmed = raw_path.trim_matches('/');
    if trimmed.is_empty() {
        return match query_suffix {
            Some(q) => format!("index__{q}.jsonld.html"),
            None => "index.jsonld.html".to_string(),
        };
    }

    let mut segments: Vec<String> = trimmed
        .split('/')
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .map(sanitize_segment)
        .filter(|s| !s.is_empty())
        .collect();

    if segments.is_empty() {
        return "index.jsonld.html".to_string();
    }

    let is_dir_style = raw_path.ends_with('/');
    let rel = if is_dir_style {
        let fname = match query_suffix {
            Some(q) => format!("index__{q}.jsonld.html"),
            None => "index.jsonld.html".to_string(),
        };
        segments.push(fname);
        segments.join("/")
    } else {
        let last = segments.pop().unwrap_or_else(|| "index".to_string());
        let stem = last
            .strip_suffix(".html")
            .or_else(|| last.strip_suffix(".htm"))
            .or_else(|| last.strip_suffix(".php"))
            .unwrap_or(&last);
        let stem = if stem.is_empty() { "index" } else { stem };
        let fname = match query_suffix {
            Some(q) => format!("{stem}__{q}.jsonld.html"),
            None => format!("{stem}.jsonld.html"),
        };
        segments.push(fname);
        segments.join("/")
    };

    PathBuf::from(rel).to_string_lossy().replace('\\', "/")
}

fn sanitize_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    let collapsed = out.trim_matches(['-', '.']).to_string();
    if collapsed.len() > 80 {
        collapsed.chars().take(80).collect()
    } else {
        collapsed
    }
}

fn resolve_canonical_page_url(
    page: &PageDocument,
    facts: &PageFacts,
    base_url: Option<&Url>,
) -> Option<String> {
    if let Some(canon) = &facts.canonical
        && let Ok(parsed) = Url::parse(canon)
        && matches!(parsed.scheme(), "http" | "https")
    {
        return Some(parsed.to_string());
    }
    if let Ok(parsed) = Url::parse(&page.url)
        && matches!(parsed.scheme(), "http" | "https")
    {
        return Some(parsed.to_string());
    }
    if let Some(base) = base_url {
        let base_str = base.as_str().trim_end_matches('/');
        let path = if page.path.starts_with('/') {
            page.path.as_str()
        } else {
            "/"
        };
        return Some(format!("{base_str}{path}"));
    }
    None
}

fn origin_root_url(url: &Url) -> String {
    let mut root = format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default());
    if let Some(port) = url.port() {
        root.push_str(&format!(":{port}"));
    }
    root.push('/');
    root
}

fn url_origin_as_url(url: &Url) -> Option<Url> {
    Url::parse(&origin_root_url(url)).ok()
}

fn best_page_title(facts: &PageFacts) -> Option<String> {
    facts
        .h1
        .first()
        .cloned()
        .or_else(|| facts.og_title.clone())
        .or_else(|| facts.title.clone())
}

fn matches_any_html_title(candidate: &str, facts: &PageFacts) -> bool {
    let mut targets: Vec<&str> = Vec::new();
    for h1 in &facts.h1 {
        targets.push(h1.as_str());
    }
    if let Some(t) = &facts.title {
        targets.push(t.as_str());
    }
    if let Some(og) = &facts.og_title {
        targets.push(og.as_str());
    }
    targets
        .into_iter()
        .any(|t| token_overlap_ratio(candidate, t) >= 0.5 || token_overlap_ratio(t, candidate) >= 0.5)
}

fn best_page_image(
    facts: &PageFacts,
    base_url: Option<&Url>,
    page_url: Option<&Url>,
    site_root: Option<&Path>,
    local_file: Option<&Path>,
) -> Option<String> {
    if let Some(og_img) = &facts.og_image
        && let Some(resolved) = resolve_any_url(og_img, base_url, page_url, site_root, local_file)
    {
        return Some(resolved);
    }
    for img in &facts.images {
        let src = img.src.trim();
        if src.is_empty() || src.starts_with("data:") {
            continue;
        }
        if let Some(resolved) = resolve_any_url(src, base_url, page_url, site_root, local_file) {
            return Some(resolved);
        }
    }
    None
}

fn image_present_in_facts(cur_img: &str, facts: &PageFacts) -> bool {
    let cur_norm = cur_img.trim().split('?').next().unwrap_or("").to_ascii_lowercase();
    if let Some(og) = &facts.og_image
        && og.to_ascii_lowercase().contains(&cur_norm)
    {
        return true;
    }
    facts.images.iter().any(|i| {
        let src = i.src.trim().split('?').next().unwrap_or("").to_ascii_lowercase();
        !src.is_empty() && (cur_norm.ends_with(&src) || src.ends_with(&cur_norm))
    })
}

fn resolve_any_url(
    raw: &str,
    base_url: Option<&Url>,
    page_url: Option<&Url>,
    site_root: Option<&Path>,
    local_file: Option<&Path>,
) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("data:") || trimmed.starts_with("javascript:") {
        return None;
    }
    if let Ok(parsed) = Url::parse(trimmed)
        && matches!(parsed.scheme(), "http" | "https")
    {
        return Some(parsed.to_string());
    }
    if let Some(base) = base_url {
        return resolve_relative_url(trimmed, base, page_url, site_root, local_file);
    }
    None
}

fn extract_url_field(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Object(map) => map
            .get("url")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string()),
        _ => None,
    }
}

fn has_finding_code(findings: &[Finding], code: &str) -> bool {
    findings.iter().any(|f| f.code.eq_ignore_ascii_case(code))
}

fn dedup_preserve_order(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_urls_to_safe_unique_suggestion_paths() {
        let mut used = HashSet::new();
        assert_eq!(
            unique_rel_path("https://example.com/", "/", &mut used),
            "index.jsonld.html"
        );
        assert_eq!(
            unique_rel_path("https://example.com/contatti/", "/contatti/", &mut used),
            "contatti/index.jsonld.html"
        );
        assert_eq!(
            unique_rel_path("https://example.com/blog/post.html", "/blog/post.html", &mut used),
            "blog/post.jsonld.html"
        );
        assert_eq!(
            unique_rel_path("https://example.com/blog/post.html", "/blog/post.html", &mut used),
            "blog/post-2.jsonld.html"
        );
        assert_eq!(
            unique_rel_path("https://example.com/search?q=bagno", "/search", &mut used),
            "search__q-bagno.jsonld.html"
        );
    }
}
