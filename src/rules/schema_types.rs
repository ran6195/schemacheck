//! Group B rules: Required and recommended Schema.org / Google Rich Results fields
//! for core types (`WebSite`, `WebPage`, `Organization`/`LocalBusiness`, `Article`,
//! `BreadcrumbList`, `FAQPage`, `Product`/`Offer`).

use serde_json::Value;

use crate::model::{Finding, JsonLdNode, RuleCategory, Severity};
use crate::rules::{
    RuleContext, is_local_business_node, is_org_or_local_business_node, node_has_any_type,
    prop_str, resolve_ref,
};

const WEBPAGE_TYPES: &[&str] = &[
    "WebPage",
    "AboutPage",
    "ContactPage",
    "CollectionPage",
    "ItemPage",
    "ProfilePage",
    "SearchResultsPage",
    "CheckoutPage",
    "QAPage",
];

const ARTICLE_TYPES: &[&str] = &[
    "Article",
    "BlogPosting",
    "NewsArticle",
    "TechArticle",
    "ScholarlyArticle",
];

/// Runs Group B (Schema.org type profile completeness) checks on a page.
pub fn check_schema_types(ctx: &RuleContext<'_>, findings: &mut Vec<Finding>) {
    for node in &ctx.extracted.jsonld.nodes {
        if node.types.is_empty() {
            continue;
        }

        if node_has_any_type(node, &["WebSite"]) {
            check_website(ctx, node, findings);
        }
        if node_has_any_type(node, WEBPAGE_TYPES) {
            check_webpage(ctx, node, findings);
        }
        if is_org_or_local_business_node(node) {
            let is_local = is_local_business_node(node);
            check_organization(ctx, node, is_local, findings);
        }
        if node_has_any_type(node, ARTICLE_TYPES) {
            check_article(ctx, node, findings);
        }
        if node_has_any_type(node, &["BreadcrumbList"]) {
            check_breadcrumb_list(ctx, node, findings);
        }
        if node_has_any_type(node, &["FAQPage"]) {
            check_faq_page(ctx, node, findings);
        }
        if node_has_any_type(node, &["Product"]) {
            check_product(ctx, node, findings);
        }
        if node_has_any_type(node, &["Offer"]) {
            check_offer(ctx, node, findings);
        }
        if node_has_any_type(node, &["Event"]) {
            check_event(ctx, node, findings);
        }
        if node_has_any_type(node, &["VideoObject"]) {
            check_video_object(ctx, node, findings);
        }
        if node_has_any_type(node, &["Review"]) {
            check_review(ctx, node, findings);
        }
        if node_has_any_type(node, &["AggregateRating"]) {
            check_aggregate_rating(ctx, node, findings);
        }
        if node_has_any_type(node, &["Person"]) {
            check_person(ctx, node, findings);
        }
        if node_has_any_type(node, &["Service"]) {
            check_service(ctx, node, findings);
        }
    }
}

fn check_website(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    require_field(ctx, node, "name", Severity::Error, findings);
    require_field(ctx, node, "url", Severity::Error, findings);
    recommend_field(ctx, node, "inLanguage", Severity::Info, findings);
}

fn check_webpage(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    if !has_non_empty_field(&node.raw, "name") && !has_non_empty_field(&node.raw, "headline") {
        push_missing_field(ctx, node, "name", Severity::Error, true, findings);
    }
    require_field(ctx, node, "url", Severity::Error, findings);
    recommend_field(ctx, node, "description", Severity::Info, findings);
}

fn check_organization(
    ctx: &RuleContext<'_>,
    node: &JsonLdNode,
    is_local_business: bool,
    findings: &mut Vec<Finding>,
) {
    let is_top_level = node.json_path == "$"
        || node.json_path.starts_with("$[")
        || node.json_path.starts_with("$.@graph[");

    require_field(ctx, node, "name", Severity::Error, findings);

    if is_top_level {
        require_field(ctx, node, "url", Severity::Warning, findings);
        recommend_field(ctx, node, "logo", Severity::Info, findings);
    }

    if is_local_business {
        require_field(ctx, node, "address", Severity::Error, findings);
        recommend_field(ctx, node, "telephone", Severity::Warning, findings);
        if !has_non_empty_field(&node.raw, "openingHoursSpecification")
            && !has_non_empty_field(&node.raw, "openingHours")
        {
            push_missing_field(
                ctx,
                node,
                "openingHoursSpecification",
                Severity::Info,
                false,
                findings,
            );
        }
    }
}

fn check_article(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    require_field(ctx, node, "headline", Severity::Error, findings);
    require_field(ctx, node, "author", Severity::Error, findings);
    require_field(ctx, node, "datePublished", Severity::Error, findings);

    recommend_field(ctx, node, "image", Severity::Warning, findings);
    recommend_field(ctx, node, "dateModified", Severity::Warning, findings);
    recommend_field(ctx, node, "publisher", Severity::Warning, findings);

    if let Some(headline) = prop_str(&node.raw, "headline") {
        let len = headline.chars().count();
        if len > 110 {
            findings.push(Finding {
                code: "SCHEMA_HEADLINE_TOO_LONG".to_string(),
                severity: Severity::Warning,
                category: RuleCategory::SchemaType,
                page_url: ctx.page.url.clone(),
                schema_type: node.types.first().cloned(),
                json_path: Some(format!(
                    "block[{}]:{}.headline",
                    node.block_index, node.json_path
                )),
                message: format!(
                    "La proprietà headline supera i 110 caratteri raccomandati ({len} caratteri)."
                ),
                expected: Some("<= 110 caratteri".to_string()),
                found: Some(format!("{len} caratteri")),
                hint: Some("Accorcia headline per una resa ottimale nei rich results.".to_string()),
            });
        }
    }
}

fn check_breadcrumb_list(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    let Some(items) = node.raw.get("itemListElement").and_then(Value::as_array) else {
        push_missing_field(ctx, node, "itemListElement", Severity::Error, true, findings);
        return;
    };

    if items.is_empty() {
        findings.push(Finding {
            code: "SCHEMA_REQUIRED_FIELD".to_string(),
            severity: Severity::Error,
            category: RuleCategory::SchemaType,
            page_url: ctx.page.url.clone(),
            schema_type: Some("BreadcrumbList".to_string()),
            json_path: Some(format!(
                "block[{}]:{}.itemListElement",
                node.block_index, node.json_path
            )),
            message: "BreadcrumbList ha itemListElement vuoto.".to_string(),
            expected: Some("Almeno 1 elemento ListItem".to_string()),
            found: Some("0 elementi".to_string()),
            hint: Some("Popola itemListElement con i livelli del percorso di navigazione.".to_string()),
        });
        return;
    }

    let last_idx = items.len().saturating_sub(1);
    for (idx, raw_item) in items.iter().enumerate() {
        let item = resolve_ref(raw_item, &ctx.extracted.jsonld);
        let item_path = format!(
            "block[{}]:{}.itemListElement[{idx}]",
            node.block_index, node.json_path
        );

        let expected_pos = (idx + 1) as u64;
        let actual_pos = item
            .get("position")
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok()));

        match actual_pos {
            None => {
                findings.push(Finding {
                    code: "SCHEMA_REQUIRED_FIELD".to_string(),
                    severity: Severity::Error,
                    category: RuleCategory::SchemaType,
                    page_url: ctx.page.url.clone(),
                    schema_type: Some("BreadcrumbList".to_string()),
                    json_path: Some(format!("{item_path}.position")),
                    message: format!("Elemento breadcrumb [{idx}] privo di 'position'."),
                    expected: Some(expected_pos.to_string()),
                    found: Some("<mancante>".to_string()),
                    hint: Some("Imposta position numerica sequenziale a partire da 1.".to_string()),
                });
            }
            Some(pos) if pos != expected_pos => {
                findings.push(Finding {
                    code: "SCHEMA_BREADCRUMB_POSITION".to_string(),
                    severity: Severity::Warning,
                    category: RuleCategory::SchemaType,
                    page_url: ctx.page.url.clone(),
                    schema_type: Some("BreadcrumbList".to_string()),
                    json_path: Some(format!("{item_path}.position")),
                    message: format!(
                        "Posizione breadcrumb non sequenziale: atteso {expected_pos}, trovato {pos}."
                    ),
                    expected: Some(expected_pos.to_string()),
                    found: Some(pos.to_string()),
                    hint: Some("Numera position in ordine crescente 1, 2, 3...".to_string()),
                });
            }
            _ => {}
        }

        let has_name = prop_str(item, "name").is_some()
            || item
                .get("item")
                .and_then(|v| prop_str(resolve_ref(v, &ctx.extracted.jsonld), "name"))
                .is_some();
        if !has_name {
            findings.push(Finding {
                code: "SCHEMA_REQUIRED_FIELD".to_string(),
                severity: Severity::Error,
                category: RuleCategory::SchemaType,
                page_url: ctx.page.url.clone(),
                schema_type: Some("BreadcrumbList".to_string()),
                json_path: Some(format!("{item_path}.name")),
                message: format!("Elemento breadcrumb [{idx}] privo di 'name'."),
                expected: Some("Etichetta visibile del breadcrumb".to_string()),
                found: Some("<mancante>".to_string()),
                hint: Some("Aggiungi \"name\" su ogni ListItem del BreadcrumbList.".to_string()),
            });
        }

        // Google allows omitting `item` on the final breadcrumb element, but requires it on earlier ones.
        if idx < last_idx && !has_non_empty_field(item, "item") {
            findings.push(Finding {
                code: "SCHEMA_REQUIRED_FIELD".to_string(),
                severity: Severity::Warning,
                category: RuleCategory::SchemaType,
                page_url: ctx.page.url.clone(),
                schema_type: Some("BreadcrumbList".to_string()),
                json_path: Some(format!("{item_path}.item")),
                message: format!("Elemento breadcrumb intermedio [{idx}] privo di URL 'item'."),
                expected: Some("URL assoluto della pagina di livello".to_string()),
                found: Some("<mancante>".to_string()),
                hint: Some("Specifica \"item\" con l'URL assoluto per tutti gli elementi tranne eventualmente l'ultimo.".to_string()),
            });
        }
    }
}

fn check_faq_page(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    let Some(main_entity) = node.raw.get("mainEntity") else {
        push_missing_field(ctx, node, "mainEntity", Severity::Error, true, findings);
        return;
    };

    let questions: Vec<&Value> = match main_entity {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => vec![main_entity],
        _ => Vec::new(),
    };

    if questions.is_empty() {
        push_missing_field(ctx, node, "mainEntity", Severity::Error, true, findings);
        return;
    }

    for (idx, raw_q) in questions.iter().enumerate() {
        let q = resolve_ref(raw_q, &ctx.extracted.jsonld);
        let q_path = format!(
            "block[{}]:{}.mainEntity[{idx}]",
            node.block_index, node.json_path
        );

        if prop_str(q, "name").is_none() {
            findings.push(Finding {
                code: "SCHEMA_REQUIRED_FIELD".to_string(),
                severity: Severity::Error,
                category: RuleCategory::SchemaType,
                page_url: ctx.page.url.clone(),
                schema_type: Some("FAQPage".to_string()),
                json_path: Some(format!("{q_path}.name")),
                message: format!("Domanda FAQ [{idx}] priva di testo ('name')."),
                expected: Some("Testo della domanda".to_string()),
                found: Some("<mancante>".to_string()),
                hint: Some("Compila la proprietà \"name\" sulla Question.".to_string()),
            });
        }

        let answer_text = q
            .get("acceptedAnswer")
            .map(|a| resolve_ref(a, &ctx.extracted.jsonld))
            .and_then(|a| prop_str(a, "text"));
        if answer_text.is_none() {
            findings.push(Finding {
                code: "SCHEMA_REQUIRED_FIELD".to_string(),
                severity: Severity::Error,
                category: RuleCategory::SchemaType,
                page_url: ctx.page.url.clone(),
                schema_type: Some("FAQPage".to_string()),
                json_path: Some(format!("{q_path}.acceptedAnswer.text")),
                message: format!("Domanda FAQ [{idx}] priva di 'acceptedAnswer.text'."),
                expected: Some("Risposta testuale in acceptedAnswer.text".to_string()),
                found: Some("<mancante>".to_string()),
                hint: Some(
                    "Imposta acceptedAnswer come Answer con proprietà \"text\" non vuota."
                        .to_string(),
                ),
            });
        }
    }
}

fn check_product(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    require_field(ctx, node, "name", Severity::Error, findings);
    recommend_field(ctx, node, "image", Severity::Warning, findings);
    recommend_field(ctx, node, "description", Severity::Warning, findings);

    let has_commercial_signal = has_non_empty_field(&node.raw, "offers")
        || has_non_empty_field(&node.raw, "review")
        || has_non_empty_field(&node.raw, "aggregateRating");
    if !has_commercial_signal {
        push_missing_field(ctx, node, "offers", Severity::Warning, false, findings);
    }
}

fn check_offer(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    // Offers listed inside `hasOfferCatalog` or describing a `Service` via `itemOffered`
    // commonly omit fixed pricing and should not be flagged as broken e-commerce offers.
    let is_service_catalog_offer =
        node.json_path.contains("hasOfferCatalog") || node.raw.get("itemOffered").is_some();
    let has_price = has_non_empty_field(&node.raw, "price")
        || has_non_empty_field(&node.raw, "priceSpecification");

    if is_service_catalog_offer && !has_price {
        return;
    }

    if !has_price {
        push_missing_field(ctx, node, "price", Severity::Error, true, findings);
    }
    require_field(ctx, node, "priceCurrency", Severity::Error, findings);
    recommend_field(ctx, node, "availability", Severity::Warning, findings);
}

fn check_event(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    require_field(ctx, node, "name", Severity::Error, findings);
    require_field(ctx, node, "startDate", Severity::Error, findings);
    require_field(ctx, node, "location", Severity::Error, findings);
    recommend_field(ctx, node, "endDate", Severity::Info, findings);
    recommend_field(ctx, node, "image", Severity::Warning, findings);
    recommend_field(ctx, node, "description", Severity::Info, findings);
}

fn check_video_object(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    require_field(ctx, node, "name", Severity::Error, findings);
    require_field(ctx, node, "description", Severity::Error, findings);
    require_field(ctx, node, "thumbnailUrl", Severity::Error, findings);
    require_field(ctx, node, "uploadDate", Severity::Error, findings);
    if !has_non_empty_field(&node.raw, "contentUrl") && !has_non_empty_field(&node.raw, "embedUrl")
    {
        push_missing_field(ctx, node, "contentUrl", Severity::Warning, false, findings);
    }
    recommend_field(ctx, node, "duration", Severity::Info, findings);
}

fn check_review(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    require_field(ctx, node, "reviewRating", Severity::Error, findings);
    require_field(ctx, node, "author", Severity::Error, findings);
    // `itemReviewed` is required on top-level Review; nested inside Product/LocalBusiness it's implied.
    let is_top_level = node.json_path == "$"
        || node.json_path.starts_with("$[")
        || node.json_path.starts_with("$.@graph[");
    if is_top_level {
        require_field(ctx, node, "itemReviewed", Severity::Error, findings);
    }
}

fn check_aggregate_rating(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    require_field(ctx, node, "ratingValue", Severity::Error, findings);
    if !has_non_empty_field(&node.raw, "ratingCount")
        && !has_non_empty_field(&node.raw, "reviewCount")
    {
        push_missing_field(ctx, node, "ratingCount", Severity::Error, true, findings);
    }
}

fn check_person(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    require_field(ctx, node, "name", Severity::Error, findings);
}

fn check_service(ctx: &RuleContext<'_>, node: &JsonLdNode, findings: &mut Vec<Finding>) {
    require_field(ctx, node, "name", Severity::Error, findings);
    recommend_field(ctx, node, "provider", Severity::Info, findings);
    recommend_field(ctx, node, "description", Severity::Info, findings);
}

fn require_field(
    ctx: &RuleContext<'_>,
    node: &JsonLdNode,
    field: &str,
    severity: Severity,
    findings: &mut Vec<Finding>,
) {
    if !has_non_empty_field(&node.raw, field) {
        push_missing_field(ctx, node, field, severity, true, findings);
    }
}

fn recommend_field(
    ctx: &RuleContext<'_>,
    node: &JsonLdNode,
    field: &str,
    severity: Severity,
    findings: &mut Vec<Finding>,
) {
    if !has_non_empty_field(&node.raw, field) {
        push_missing_field(ctx, node, field, severity, false, findings);
    }
}

fn push_missing_field(
    ctx: &RuleContext<'_>,
    node: &JsonLdNode,
    field: &str,
    severity: Severity,
    required: bool,
    findings: &mut Vec<Finding>,
) {
    let schema_type = node.types.first().cloned().unwrap_or_else(|| "Thing".to_string());
    let code = if required {
        "SCHEMA_REQUIRED_FIELD"
    } else {
        "SCHEMA_RECOMMENDED_FIELD"
    };
    let qualifier = if required {
        "obbligatoria"
    } else {
        "raccomandata"
    };

    findings.push(Finding {
        code: code.to_string(),
        severity,
        category: RuleCategory::SchemaType,
        page_url: ctx.page.url.clone(),
        schema_type: Some(schema_type.clone()),
        json_path: Some(format!(
            "block[{}]:{}.{field}",
            node.block_index, node.json_path
        )),
        message: format!("Proprietà {qualifier} '{field}' mancante su {schema_type}."),
        expected: Some(format!("Proprietà '{field}' valorizzata")),
        found: Some("<mancante>".to_string()),
        hint: Some(format!(
            "Aggiungi la proprietà \"{field}\" al nodo {schema_type}."
        )),
    });
}

fn has_non_empty_field(val: &Value, field: &str) -> bool {
    match val.get(field) {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Array(arr)) => !arr.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        Some(Value::Number(_)) | Some(Value::Bool(_)) => true,
    }
}
