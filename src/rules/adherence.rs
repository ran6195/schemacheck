//! Group C rules: Deterministic adherence checks comparing JSON-LD properties
//! against visible HTML content and page metadata.

use serde_json::Value;
use url::Url;

use crate::model::{Finding, JsonLdNode, RuleCategory, Severity};
use crate::rules::{
    RuleContext, extract_urls_from_value, node_has_any_type, normalize_text, prop_str, resolve_ref,
    strip_html_tags, token_overlap_ratio,
};
use crate::url_utils;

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

const ORG_TYPES: &[&str] = &[
    "Organization",
    "LocalBusiness",
    "Restaurant",
    "Store",
    "MedicalBusiness",
    "LegalService",
    "ProfessionalService",
    "Hotel",
    "AutoRepair",
    "Dentist",
    "HomeAndConstructionBusiness",
    "FinancialService",
    "RealEstateAgent",
    "FoodEstablishment",
    "HealthAndBeautyBusiness",
    "SportsActivityLocation",
];

/// Runs Group C (JSON-LD <-> HTML content adherence) checks on a page.
pub fn check_adherence(ctx: &RuleContext<'_>, findings: &mut Vec<Finding>) {
    if ctx.extracted.jsonld.nodes.is_empty() {
        return;
    }

    for node in &ctx.extracted.jsonld.nodes {
        if node_has_any_type(node, &["WebSite"]) {
            check_language_match(ctx, node, findings);
        }

        if node_has_any_type(node, WEBPAGE_TYPES) {
            check_url_canonical(ctx, node, "url", findings);
            check_headline_match(ctx, node, "name", findings);
            check_description_match(ctx, node, findings);
            check_image_match(ctx, node, findings);
            check_language_match(ctx, node, findings);
        }

        if node_has_any_type(node, ARTICLE_TYPES) {
            check_url_canonical(ctx, node, "mainEntityOfPage", findings);
            check_headline_match(ctx, node, "headline", findings);
            check_description_match(ctx, node, findings);
            check_image_match(ctx, node, findings);
            check_language_match(ctx, node, findings);
            check_date_visible(ctx, node, findings);
        }

        if node_has_any_type(node, &["Product"]) {
            check_headline_match(ctx, node, "name", findings);
            check_description_match(ctx, node, findings);
            check_image_match(ctx, node, findings);
        }

        if node_has_any_type(node, &["FAQPage"]) {
            check_faq_visible(ctx, node, findings);
        }

        if node_has_any_type(node, &["BreadcrumbList"]) {
            check_breadcrumb_dom(ctx, node, findings);
        }

        if node_has_any_type(node, ORG_TYPES) {
            check_contact_visible(ctx, node, findings);
        }

        if node_has_any_type(node, &["Offer"]) {
            check_price_visible(ctx, node, findings);
        }
    }
}

/// Rule: `MATCH_URL_CANONICAL`
fn check_url_canonical(
    ctx: &RuleContext<'_>,
    node: &JsonLdNode,
    field: &str,
    findings: &mut Vec<Finding>,
) {
    let Some(val) = node.raw.get(field) else {
        return;
    };
    let urls = extract_urls_from_value(val, &ctx.extracted.jsonld);
    let Some(declared_raw) = urls.first() else {
        return;
    };
    let Ok(declared_url) = Url::parse(declared_raw) else {
        return; // Already caught by FIELD_INVALID_URL
    };

    // Expected URL comes from `<link rel="canonical">` if present, otherwise the audited page URL.
    let expected_raw = ctx
        .extracted
        .facts
        .canonical
        .as_deref()
        .unwrap_or(&ctx.page.url);

    let expected_url = match Url::parse(expected_raw) {
        Ok(u) => u,
        Err(_) => {
            if let Some(base) = ctx.base_url {
                match base.join(expected_raw) {
                    Ok(u) => u,
                    Err(_) => return,
                }
            } else {
                return;
            }
        }
    };

    let same_host = url_utils::is_same_site(&expected_url, &declared_url);
    let expected_path = normalize_path_for_compare(expected_url.path());
    let declared_path = normalize_path_for_compare(declared_url.path());

    if !same_host {
        findings.push(Finding {
            code: "MATCH_URL_CANONICAL".to_string(),
            severity: Severity::Error,
            category: RuleCategory::Adherence,
            page_url: ctx.page.url.clone(),
            schema_type: node.types.first().cloned(),
            json_path: Some(format!(
                "block[{}]:{}.{field}",
                node.block_index, node.json_path
            )),
            message: format!(
                "L'URL in '{field}' punta a un dominio diverso rispetto al canonical/URL della pagina."
            ),
            expected: Some(expected_url.to_string()),
            found: Some(declared_url.to_string()),
            hint: Some(
                "Allinea la proprietà URL nel JSON-LD con il <link rel=\"canonical\"> della pagina."
                    .to_string(),
            ),
        });
    } else if expected_path != declared_path {
        findings.push(Finding {
            code: "MATCH_URL_CANONICAL".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::Adherence,
            page_url: ctx.page.url.clone(),
            schema_type: node.types.first().cloned(),
            json_path: Some(format!(
                "block[{}]:{}.{field}",
                node.block_index, node.json_path
            )),
            message: format!(
                "Il percorso in '{field}' non coincide con il canonical/URL della pagina."
            ),
            expected: Some(expected_url.to_string()),
            found: Some(declared_url.to_string()),
            hint: Some(
                "Verifica che l'URL nel JSON-LD rifletta la pagina corrente e non un vecchio slug o la homepage."
                    .to_string(),
            ),
        });
    }
}

/// Rule: `MATCH_HEADLINE`
fn check_headline_match(
    ctx: &RuleContext<'_>,
    node: &JsonLdNode,
    field: &str,
    findings: &mut Vec<Finding>,
) {
    let Some(headline) = prop_str(&node.raw, field) else {
        return;
    };
    let facts = &ctx.extracted.facts;

    let mut html_candidates: Vec<&str> = Vec::new();
    for h1 in &facts.h1 {
        html_candidates.push(h1.as_str());
    }
    if let Some(title) = &facts.title {
        html_candidates.push(title.as_str());
    }
    if let Some(og_title) = &facts.og_title {
        html_candidates.push(og_title.as_str());
    }

    if html_candidates.is_empty() {
        return;
    }

    let matched = html_candidates
        .iter()
        .any(|cand| token_overlap_ratio(headline, cand) >= 0.6);

    if !matched {
        let primary_expected = facts
            .h1
            .first()
            .or(facts.title.as_ref())
            .cloned()
            .unwrap_or_default();
        findings.push(Finding {
            code: "MATCH_HEADLINE".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::Adherence,
            page_url: ctx.page.url.clone(),
            schema_type: node.types.first().cloned(),
            json_path: Some(format!(
                "block[{}]:{}.{field}",
                node.block_index, node.json_path
            )),
            message: format!(
                "Il titolo JSON-LD ('{field}') non corrisponde a <h1>, <title> o og:title della pagina."
            ),
            expected: Some(primary_expected),
            found: Some(headline.to_string()),
            hint: Some(
                "Allinea headline/name del JSON-LD con il titolo principale visibile (<h1> o <title>)."
                    .to_string(),
            ),
        });
    }
}

/// Rule: `MATCH_DESCRIPTION`
fn check_description_match(
    ctx: &RuleContext<'_>,
    node: &JsonLdNode,
    findings: &mut Vec<Finding>,
) {
    let Some(desc) = prop_str(&node.raw, "description") else {
        return;
    };
    let facts = &ctx.extracted.facts;

    let mut matched = false;
    if let Some(meta_desc) = &facts.meta_description
        && token_overlap_ratio(desc, meta_desc) >= 0.5 {
            matched = true;
        }
    if !matched
        && let Some(og_desc) = &facts.og_description
            && token_overlap_ratio(desc, og_desc) >= 0.5 {
                matched = true;
            }
    if !matched && !facts.visible_text.is_empty()
        && token_overlap_ratio(desc, &facts.visible_text) >= 0.6 {
            matched = true;
        }

    if !matched && (facts.meta_description.is_some() || !facts.visible_text.is_empty()) {
        findings.push(Finding {
            code: "MATCH_DESCRIPTION".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::Adherence,
            page_url: ctx.page.url.clone(),
            schema_type: node.types.first().cloned(),
            json_path: Some(format!(
                "block[{}]:{}.description",
                node.block_index, node.json_path
            )),
            message: "La description nel JSON-LD non corrisponde alla meta description né al contenuto visibile."
                .to_string(),
            expected: facts.meta_description.clone(),
            found: Some(truncate(desc, 160)),
            hint: Some(
                "Usa una description coerente con la meta description o un estratto reale del testo della pagina."
                    .to_string(),
            ),
        });
    }
}

/// Rule: `MATCH_IMAGE`
fn check_image_match(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    let Some(img_val) = node.raw.get("image") else {
        return;
    };
    let declared_urls = extract_urls_from_value(img_val, &ctx.extracted.jsonld);
    if declared_urls.is_empty() {
        return;
    }

    let facts = &ctx.extracted.facts;
    let mut page_image_paths: Vec<String> = facts
        .images
        .iter()
        .map(|i| normalized_asset_path(&i.src))
        .collect();
    if let Some(og_img) = &facts.og_image {
        page_image_paths.push(normalized_asset_path(og_img));
    }

    let any_matched = declared_urls.iter().any(|decl| {
        let decl_path = normalized_asset_path(decl);
        let decl_file = decl_path.rsplit('/').next().unwrap_or("");
        page_image_paths.iter().any(|page_path| {
            page_path == &decl_path
                || (!decl_file.is_empty()
                    && decl_file.len() >= 5
                    && page_path.ends_with(&format!("/{decl_file}")))
        })
    });

    if !any_matched {
        findings.push(Finding {
            code: "MATCH_IMAGE".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::Adherence,
            page_url: ctx.page.url.clone(),
            schema_type: node.types.first().cloned(),
            json_path: Some(format!(
                "block[{}]:{}.image",
                node.block_index, node.json_path
            )),
            message: "L'immagine dichiarata nel JSON-LD non compare negli <img> della pagina né in og:image."
                .to_string(),
            expected: facts
                .og_image
                .clone()
                .or_else(|| facts.images.first().map(|i| i.src.clone())),
            found: declared_urls.first().cloned(),
            hint: Some(
                "Verifica che l'immagine nel JSON-LD sia effettivamente presente nella pagina o in og:image."
                    .to_string(),
            ),
        });
    }
}

/// Rule: `MATCH_FAQ_VISIBLE`
fn check_faq_visible(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    let Some(main_entity) = node.raw.get("mainEntity") else {
        return;
    };
    let visible = &ctx.extracted.facts.visible_text;
    if visible.is_empty() {
        return;
    }

    let questions: Vec<&Value> = match main_entity {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => vec![main_entity],
        _ => Vec::new(),
    };

    for (idx, raw_q) in questions.iter().enumerate() {
        let q = resolve_ref(raw_q, &ctx.extracted.jsonld);
        let q_path = format!(
            "block[{}]:{}.mainEntity[{idx}]",
            node.block_index, node.json_path
        );

        if let Some(q_text) = prop_str(q, "name") {
            let ratio = token_overlap_ratio(q_text, visible);
            if ratio < 0.7 {
                findings.push(Finding {
                    code: "MATCH_FAQ_VISIBLE".to_string(),
                    severity: Severity::Error,
                    category: RuleCategory::Adherence,
                    page_url: ctx.page.url.clone(),
                    schema_type: Some("FAQPage".to_string()),
                    json_path: Some(format!("{q_path}.name")),
                    message: format!(
                        "La domanda FAQ [{idx}] nel JSON-LD non risulta visibile nel testo della pagina."
                    ),
                    expected: Some("Domanda presente nel contenuto visibile HTML".to_string()),
                    found: Some(truncate(q_text, 140)),
                    hint: Some(
                        "Le linee guida Google richiedono che tutte le domande e risposte di FAQPage siano visibili all'utente sulla pagina."
                            .to_string(),
                    ),
                });
            }
        }

        if let Some(ans_raw) = q
            .get("acceptedAnswer")
            .map(|a| resolve_ref(a, &ctx.extracted.jsonld))
            .and_then(|a| prop_str(a, "text"))
        {
            let plain_ans = strip_html_tags(ans_raw);
            let ratio = token_overlap_ratio(&plain_ans, visible);
            if ratio < 0.6 {
                findings.push(Finding {
                    code: "MATCH_FAQ_VISIBLE".to_string(),
                    severity: Severity::Error,
                    category: RuleCategory::Adherence,
                    page_url: ctx.page.url.clone(),
                    schema_type: Some("FAQPage".to_string()),
                    json_path: Some(format!("{q_path}.acceptedAnswer.text")),
                    message: format!(
                        "La risposta FAQ [{idx}] nel JSON-LD non risulta visibile nel testo della pagina."
                    ),
                    expected: Some("Risposta presente nel contenuto visibile HTML".to_string()),
                    found: Some(truncate(&plain_ans, 140)),
                    hint: Some(
                        "Assicurati che il testo di acceptedAnswer corrisponda al testo visibile nella pagina."
                            .to_string(),
                    ),
                });
            }
        }
    }
}

/// Rule: `MATCH_BREADCRUMB_DOM`
fn check_breadcrumb_dom(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    let dom_items = &ctx.extracted.facts.breadcrumb_items;
    if dom_items.is_empty() {
        return;
    }

    let Some(json_items) = node.raw.get("itemListElement").and_then(Value::as_array) else {
        return;
    };
    if json_items.is_empty() {
        return;
    }

    let json_names: Vec<String> = json_items
        .iter()
        .filter_map(|raw_item| {
            let item = resolve_ref(raw_item, &ctx.extracted.jsonld);
            prop_str(item, "name")
                .or_else(|| {
                    item.get("item")
                        .and_then(|v| prop_str(resolve_ref(v, &ctx.extracted.jsonld), "name"))
                })
                .map(ToString::to_string)
        })
        .collect();

    if json_names.is_empty() {
        return;
    }

    let dom_names_norm: Vec<String> = dom_items
        .iter()
        .map(|i| normalize_text(&i.text))
        .filter(|s| !s.is_empty())
        .collect();
    if dom_names_norm.is_empty() {
        return;
    }

    let matched_count = json_names
        .iter()
        .filter(|jname| {
            let jn = normalize_text(jname);
            dom_names_norm
                .iter()
                .any(|dn| dn == &jn || token_overlap_ratio(&jn, dn) >= 0.7)
        })
        .count();

    if (matched_count as f64 / json_names.len() as f64) < 0.5 {
        findings.push(Finding {
            code: "MATCH_BREADCRUMB_DOM".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::Adherence,
            page_url: ctx.page.url.clone(),
            schema_type: Some("BreadcrumbList".to_string()),
            json_path: Some(format!(
                "block[{}]:{}.itemListElement",
                node.block_index, node.json_path
            )),
            message: "Il BreadcrumbList JSON-LD diverge dal breadcrumb visibile nel DOM HTML."
                .to_string(),
            expected: Some(
                dom_items
                    .iter()
                    .map(|i| i.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" > "),
            ),
            found: Some(json_names.join(" > ")),
            hint: Some(
                "Allinea le etichette del BreadcrumbList JSON-LD al percorso breadcrumb mostrato nella pagina."
                    .to_string(),
            ),
        });
    }
}

/// Rule: `MATCH_CONTACT_VISIBLE`
fn check_contact_visible(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    let facts = &ctx.extracted.facts;
    let visible_digits = digits_only(&facts.visible_text);
    let tel_digits: Vec<String> = facts.tel_links.iter().map(|t| digits_only(t)).collect();

    if let Some(phone) = prop_str(&node.raw, "telephone") {
        let target_digits = digits_only(phone);
        if target_digits.len() >= 6 {
            // Also check suffix without leading country code (e.g. `39` in Italy) for local formatting.
            let local_suffix = target_digits
                .strip_prefix("0039")
                .or_else(|| target_digits.strip_prefix("39"))
                .filter(|s| s.len() >= 6);

            let in_tel = tel_digits.iter().any(|d| {
                d.contains(&target_digits)
                    || target_digits.contains(d.as_str()) && d.len() >= 6
                    || local_suffix.is_some_and(|s| d.contains(s))
            });
            let in_text = visible_digits.contains(&target_digits)
                || local_suffix.is_some_and(|s| visible_digits.contains(s));

            if !in_tel && !in_text {
                findings.push(Finding {
                    code: "MATCH_CONTACT_VISIBLE".to_string(),
                    severity: Severity::Warning,
                    category: RuleCategory::Adherence,
                    page_url: ctx.page.url.clone(),
                    schema_type: node.types.first().cloned(),
                    json_path: Some(format!(
                        "block[{}]:{}.telephone",
                        node.block_index, node.json_path
                    )),
                    message: "Il numero di telefono nel JSON-LD non compare nella pagina né nei link tel:."
                        .to_string(),
                    expected: Some("Numero presente nel testo visibile o in un link tel:".to_string()),
                    found: Some(phone.to_string()),
                    hint: Some(
                        "Verifica che il numero di telefono nel JSON-LD sia aggiornato e visibile (es. nel footer o pagina contatti)."
                            .to_string(),
                    ),
                });
            }
        }
    }

    if let Some(email) = prop_str(&node.raw, "email") {
        let email_clean = email
            .trim()
            .trim_start_matches("mailto:")
            .to_ascii_lowercase();
        let in_mailto = facts
            .mailto_links
            .iter()
            .any(|m| m.eq_ignore_ascii_case(&email_clean));
        let in_text = facts
            .visible_text
            .to_ascii_lowercase()
            .contains(&email_clean);

        if !email_clean.is_empty() && !in_mailto && !in_text {
            findings.push(Finding {
                code: "MATCH_CONTACT_VISIBLE".to_string(),
                severity: Severity::Warning,
                category: RuleCategory::Adherence,
                page_url: ctx.page.url.clone(),
                schema_type: node.types.first().cloned(),
                json_path: Some(format!(
                    "block[{}]:{}.email",
                    node.block_index, node.json_path
                )),
                message: "L'indirizzo email nel JSON-LD non compare nella pagina né nei link mailto:."
                    .to_string(),
                expected: Some("Email visibile nel testo o in un link mailto:".to_string()),
                found: Some(email.to_string()),
                hint: Some("Verifica la coerenza dell'email tra JSON-LD e pagina HTML.".to_string()),
            });
        }
    }

    for vat_field in ["vatID", "taxID"] {
        if let Some(vat) = prop_str(&node.raw, vat_field) {
            let vat_digits = digits_only(vat);
            if vat_digits.len() >= 8 && !visible_digits.contains(&vat_digits) {
                findings.push(Finding {
                    code: "MATCH_CONTACT_VISIBLE".to_string(),
                    severity: Severity::Warning,
                    category: RuleCategory::Adherence,
                    page_url: ctx.page.url.clone(),
                    schema_type: node.types.first().cloned(),
                    json_path: Some(format!(
                        "block[{}]:{}.{vat_field}",
                        node.block_index, node.json_path
                    )),
                    message: format!(
                        "Il valore '{vat_field}' nel JSON-LD non compare nel contenuto visibile della pagina."
                    ),
                    expected: Some("P.IVA / Codice fiscale visibile nella pagina".to_string()),
                    found: Some(vat.to_string()),
                    hint: Some(
                        "Controlla che la P.IVA nel JSON-LD corrisponda a quella nel footer/pagina."
                            .to_string(),
                    ),
                });
            }
        }
    }
}

/// Rule: `MATCH_PRICE_VISIBLE`
fn check_price_visible(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    let price_raw = match node.raw.get("price") {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return,
    };
    if price_raw.is_empty() {
        return;
    }

    let visible = &ctx.extracted.facts.visible_text;
    if visible.is_empty() {
        return;
    }

    let mut variants = vec![price_raw.clone()];
    let comma_variant = price_raw.replace('.', ",");
    if comma_variant != price_raw {
        variants.push(comma_variant);
    }
    if let Ok(parsed) = price_raw.replace(',', ".").parse::<f64>() {
        let two_dec = format!("{parsed:.2}");
        variants.push(two_dec.clone());
        variants.push(two_dec.replace('.', ","));
        if (parsed - parsed.round()).abs() < 0.001 {
            variants.push(format!("{}", parsed.round() as i64));
        }
    }

    let found = variants.iter().any(|v| visible.contains(v));
    if !found {
        findings.push(Finding {
            code: "MATCH_PRICE_VISIBLE".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::Adherence,
            page_url: ctx.page.url.clone(),
            schema_type: Some("Offer".to_string()),
            json_path: Some(format!(
                "block[{}]:{}.price",
                node.block_index, node.json_path
            )),
            message: format!(
                "Il prezzo Offer ({price_raw}) nel JSON-LD non compare nel testo visibile della pagina."
            ),
            expected: Some("Prezzo visibile coerente con Offer.price".to_string()),
            found: Some(price_raw),
            hint: Some(
                "Assicurati che il prezzo dichiarato nei dati strutturati corrisponda al prezzo mostrato all'utente."
                    .to_string(),
            ),
        });
    }
}

/// Rule: `MATCH_LANGUAGE`
/// Compares JSON-LD `inLanguage` against `<html lang="...">` using primary ISO language subtags.
fn check_language_match(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    let Some(html_lang) = ctx.extracted.facts.html_lang.as_deref() else {
        return;
    };
    let Some(json_lang) = prop_str(&node.raw, "inLanguage") else {
        return;
    };

    let html_primary = primary_lang_subtag(html_lang);
    let json_primary = primary_lang_subtag(json_lang);

    if !html_primary.is_empty() && !json_primary.is_empty() && html_primary != json_primary {
        findings.push(Finding {
            code: "MATCH_LANGUAGE".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::Adherence,
            page_url: ctx.page.url.clone(),
            schema_type: node.types.first().cloned(),
            json_path: Some(format!(
                "block[{}]:{}.inLanguage",
                node.block_index, node.json_path
            )),
            message: format!(
                "La lingua inLanguage ('{json_lang}') non corrisponde all'attributo <html lang=\"{html_lang}\">."
            ),
            expected: Some(html_lang.to_string()),
            found: Some(json_lang.to_string()),
            hint: Some(
                "Allinea inLanguage nel JSON-LD con la lingua dichiarata sul tag <html> della pagina."
                    .to_string(),
            ),
        });
    }
}

/// Rule: `MATCH_DATE_VISIBLE`
/// Compares Article `datePublished` / `dateModified` calendar dates against
/// `article:published_time`, `article:modified_time`, and `<time datetime="...">` when present.
fn check_date_visible(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    let facts = &ctx.extracted.facts;

    let time_dates: Vec<&str> = facts
        .time_datetimes
        .iter()
        .filter_map(|dt| extract_ymd_prefix(dt))
        .collect();

    if let Some(pub_raw) = prop_str(&node.raw, "datePublished")
        && let Some(pub_ymd) = extract_ymd_prefix(pub_raw)
    {
        let mut expected_candidates: Vec<&str> = Vec::new();
        if let Some(og_pub) = facts.article_published_time.as_deref()
            && let Some(ymd) = extract_ymd_prefix(og_pub)
        {
            expected_candidates.push(ymd);
        }
        expected_candidates.extend(time_dates.iter().copied());

        if !expected_candidates.is_empty() && !expected_candidates.contains(&pub_ymd) {
            findings.push(Finding {
                code: "MATCH_DATE_VISIBLE".to_string(),
                severity: Severity::Warning,
                category: RuleCategory::Adherence,
                page_url: ctx.page.url.clone(),
                schema_type: node.types.first().cloned(),
                json_path: Some(format!(
                    "block[{}]:{}.datePublished",
                    node.block_index, node.json_path
                )),
                message: "La data datePublished nel JSON-LD diverge dalle date HTML (article:published_time / <time>)."
                    .to_string(),
                expected: Some(expected_candidates.join(", ")),
                found: Some(pub_raw.to_string()),
                hint: Some(
                    "Allinea datePublished nel JSON-LD con la data di pubblicazione esposta nei meta/HTML."
                        .to_string(),
                ),
            });
        }
    }

    if let Some(mod_raw) = prop_str(&node.raw, "dateModified")
        && let Some(mod_ymd) = extract_ymd_prefix(mod_raw)
        && let Some(og_mod) = facts.article_modified_time.as_deref()
        && let Some(og_mod_ymd) = extract_ymd_prefix(og_mod)
        && mod_ymd != og_mod_ymd
        && !time_dates.contains(&mod_ymd)
    {
        findings.push(Finding {
            code: "MATCH_DATE_VISIBLE".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::Adherence,
            page_url: ctx.page.url.clone(),
            schema_type: node.types.first().cloned(),
            json_path: Some(format!(
                "block[{}]:{}.dateModified",
                node.block_index, node.json_path
            )),
            message: "La data dateModified nel JSON-LD diverge da article:modified_time.".to_string(),
            expected: Some(og_mod.to_string()),
            found: Some(mod_raw.to_string()),
            hint: Some(
                "Allinea dateModified nel JSON-LD con il meta article:modified_time."
                    .to_string(),
            ),
        });
    }
}

fn primary_lang_subtag(lang: &str) -> String {
    lang.trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn extract_ymd_prefix(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.len() >= 10 {
        let candidate = &trimmed[..10];
        let b = candidate.as_bytes();
        if b[4] == b'-'
            && b[7] == b'-'
            && b[0..4].iter().all(u8::is_ascii_digit)
            && b[5..7].iter().all(u8::is_ascii_digit)
            && b[8..10].iter().all(u8::is_ascii_digit)
        {
            return Some(candidate);
        }
    }
    None
}

fn normalize_path_for_compare(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() { "/" } else { trimmed }
}

fn normalized_asset_path(raw: &str) -> String {
    if let Ok(u) = Url::parse(raw) {
        u.path().to_ascii_lowercase()
    } else {
        let without_q = raw.split('?').next().unwrap_or(raw);
        let without_frag = without_q.split('#').next().unwrap_or(without_q);
        without_frag.trim().to_ascii_lowercase()
    }
}

fn digits_only(raw: &str) -> String {
    raw.chars().filter(|c| c.is_ascii_digit()).collect()
}

fn truncate(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
