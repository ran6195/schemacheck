//! Deterministic rule engine for JSON-LD syntax, Schema.org profiles,
//! HTML content adherence, and cross-page consistency.

pub mod adherence;
pub mod assets;
pub mod cross_page;
pub mod llms_txt;
pub mod schema_types;
pub mod syntax;

use std::collections::HashSet;

use serde_json::Value;
use url::Url;

use crate::extract::ExtractedPage;
use crate::model::{ExtractedJsonLd, Finding, JsonLdNode, PageAudit, PageDocument};

/// Shared context passed to per-page rules.
#[derive(Debug, Clone)]
pub struct RuleContext<'a> {
    pub page: &'a PageDocument,
    pub extracted: &'a ExtractedPage,
    pub base_url: Option<&'a Url>,
}

/// Evaluates all per-page deterministic rules on a single extracted page.
pub fn evaluate_page(ctx: &RuleContext<'_>) -> PageAudit {
    let mut findings = Vec::new();

    if ctx.extracted.facts.is_meta_refresh_redirect {
        return PageAudit {
            url: ctx.page.url.clone(),
            path: ctx.page.path.clone(),
            http_status: ctx.page.http_status,
            skipped: true,
            skip_reason: Some("meta-refresh redirect stub".to_string()),
            jsonld_blocks: ctx.extracted.jsonld.blocks.len(),
            schema_types: Vec::new(),
            findings,
            suggested_jsonld: None,
        };
    }

    if ctx.extracted.facts.is_noindex {
        return PageAudit {
            url: ctx.page.url.clone(),
            path: ctx.page.path.clone(),
            http_status: ctx.page.http_status,
            skipped: true,
            skip_reason: Some("noindex page".to_string()),
            jsonld_blocks: ctx.extracted.jsonld.blocks.len(),
            schema_types: Vec::new(),
            findings,
            suggested_jsonld: None,
        };
    }

    syntax::check_syntax(ctx, &mut findings);
    schema_types::check_schema_types(ctx, &mut findings);
    adherence::check_adherence(ctx, &mut findings);

    let mut schema_types: Vec<String> = ctx
        .extracted
        .jsonld
        .nodes
        .iter()
        .flat_map(|n| n.types.iter().cloned())
        .collect();
    schema_types.sort();
    schema_types.dedup();

    PageAudit {
        url: ctx.page.url.clone(),
        path: ctx.page.path.clone(),
        http_status: ctx.page.http_status,
        skipped: false,
        skip_reason: None,
        jsonld_blocks: ctx.extracted.jsonld.blocks.len(),
        schema_types,
        findings,
        suggested_jsonld: None,
    }
}

/// Evaluates site-wide cross-page consistency rules after all pages are extracted.
pub fn evaluate_cross_page(
    pages: &[(PageDocument, ExtractedPage)],
    base_url: Option<&Url>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    cross_page::check_cross_page(pages, base_url, &mut findings);
    findings
}

/// Returns the first non-empty string value for a JSON object property (handling arrays of strings).
pub(crate) fn prop_str<'a>(val: &'a Value, key: &str) -> Option<&'a str> {
    match val.get(key)? {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        }
        Value::Array(items) => items.iter().find_map(|item| {
            item.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        }),
        _ => None,
    }
}

/// Extracts all URL strings from a JSON-LD value that may be a string, array,
/// `ImageObject`/`WebPage` object (`url` or `contentUrl` or `@id`), or `@id` reference.
pub(crate) fn extract_urls_from_value(val: &Value, jsonld: &ExtractedJsonLd) -> Vec<String> {
    let mut out = Vec::new();
    collect_urls_from_value(val, jsonld, &mut out, 0);
    out
}

fn collect_urls_from_value(
    val: &Value,
    jsonld: &ExtractedJsonLd,
    out: &mut Vec<String>,
    depth: usize,
) {
    if depth > 3 {
        return;
    }
    match val {
        Value::String(s) => {
            let t = s.trim();
            if !t.is_empty() {
                out.push(t.to_string());
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_urls_from_value(item, jsonld, out, depth + 1);
            }
        }
        Value::Object(map) => {
            if let Some(u) = map
                .get("url")
                .or_else(|| map.get("contentUrl"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.push(u.to_string());
                return;
            }
            if let Some(id) = map
                .get("@id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Some(indices) = jsonld.nodes_by_id.get(id)
                    && let Some(&idx) = indices.first() {
                        let target = &jsonld.nodes[idx].raw;
                        if target != val {
                            collect_urls_from_value(target, jsonld, out, depth + 1);
                            if !out.is_empty() {
                                return;
                            }
                        }
                    }
                if id.starts_with("http://") || id.starts_with("https://") || id.starts_with('/') {
                    out.push(id.to_string());
                }
            }
        }
        _ => {}
    }
}

/// Resolves a node property that may be an inline object or a `{"@id": "..."}` reference.
pub(crate) fn resolve_ref<'a>(val: &'a Value, jsonld: &'a ExtractedJsonLd) -> &'a Value {
    if let Some(map) = val.as_object()
        && map.len() == 1
            && let Some(id) = map.get("@id").and_then(Value::as_str)
                && let Some(indices) = jsonld.nodes_by_id.get(id.trim())
                    && let Some(&idx) = indices.first() {
                        return &jsonld.nodes[idx].raw;
                    }
    val
}

/// Returns `true` if `node` has at least one `@type` matching any name in `candidates`
/// (ignoring `https://schema.org/` or `schema:` prefixes).
pub(crate) fn node_has_any_type(node: &JsonLdNode, candidates: &[&str]) -> bool {
    node.types.iter().any(|t| {
        let norm = crate::extract::jsonld::normalize_schema_type(t);
        candidates.iter().any(|c| norm.eq_ignore_ascii_case(c))
    })
}

const LOCAL_BUSINESS_EXACT_TYPES: &[&str] = &[
    "LocalBusiness",
    "Store",
    "HomeGoodsStore",
    "FurnitureStore",
    "HardwareStore",
    "ClothingStore",
    "ElectronicsStore",
    "GroceryStore",
    "AutoDealer",
    "AutoRepair",
    "Restaurant",
    "FoodEstablishment",
    "Bakery",
    "CafeOrCoffeeShop",
    "BarOrPub",
    "Hotel",
    "LodgingBusiness",
    "MedicalBusiness",
    "MedicalClinic",
    "Dentist",
    "Pharmacy",
    "Hospital",
    "LegalService",
    "Attorney",
    "Notary",
    "AccountingService",
    "FinancialService",
    "InsuranceAgency",
    "RealEstateAgent",
    "ProfessionalService",
    "HomeAndConstructionBusiness",
    "Plumber",
    "Electrician",
    "HVACBusiness",
    "GeneralContractor",
    "RoofingContractor",
    "Locksmith",
    "MovingCompany",
    "HealthAndBeautyBusiness",
    "BeautySalon",
    "HairSalon",
    "DaySpa",
    "HealthClub",
    "SportsActivityLocation",
    "TravelAgency",
    "EmploymentAgency",
    "ChildCare",
    "DryCleaningOrLaundry",
    "EmergencyService",
    "EntertainmentBusiness",
    "Library",
    "RadioStation",
    "RecyclingCenter",
    "SelfStorage",
    "ShoppingCenter",
    "TelevisionStation",
    "TouristInformationCenter",
];

const LOCAL_BUSINESS_SUFFIXES: &[&str] = &[
    "Store",
    "Business",
    "Shop",
    "Dealer",
    "Salon",
    "Clinic",
    "Contractor",
    "Restaurant",
];

/// Returns `true` if `node` represents a Schema.org `LocalBusiness` or one of its subtypes
/// (including `*Store`, `*Shop`, `*Business`, `*Contractor`, etc.).
pub(crate) fn is_local_business_node(node: &JsonLdNode) -> bool {
    node.types.iter().any(|t| {
        let norm = crate::extract::jsonld::normalize_schema_type(t);
        LOCAL_BUSINESS_EXACT_TYPES
            .iter()
            .any(|c| norm.eq_ignore_ascii_case(c))
            || LOCAL_BUSINESS_SUFFIXES.iter().any(|suffix| {
                norm.len() > suffix.len() && norm.ends_with(suffix)
            })
    })
}

/// Returns `true` if `node` is an `Organization` or `LocalBusiness` (or subtype).
pub(crate) fn is_org_or_local_business_node(node: &JsonLdNode) -> bool {
    node_has_any_type(node, &["Organization"]) || is_local_business_node(node)
}

/// Decodes common named and numeric HTML character references (e.g. `&amp;`, `&#8217;`, `&#x27;`)
/// frequently embedded inside JSON-LD generated by CMS plugins (WordPress, Joomla, etc.).
pub(crate) fn decode_html_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }

    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(rel_semi) = raw[i + 1..].find(';')
            && rel_semi > 0
            && rel_semi <= 12
        {
            let entity = &raw[i + 1..i + 1 + rel_semi];
            if let Some(decoded) = decode_single_entity(entity) {
                out.push_str(&decoded);
                i += rel_semi + 2;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn decode_single_entity(entity: &str) -> Option<String> {
    if let Some(num) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
        let code = u32::from_str_radix(num, 16).ok()?;
        return char::from_u32(code).map(|c| c.to_string());
    }
    if let Some(num) = entity.strip_prefix('#') {
        let code = num.parse::<u32>().ok()?;
        return char::from_u32(code).map(|c| c.to_string());
    }
    let mapped = match entity {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "rsquo" | "lsquo" => "'",
        "rdquo" | "ldquo" | "laquo" | "raquo" => "\"",
        "ndash" | "mdash" => "-",
        "hellip" => "...",
        "agrave" => "à",
        "egrave" => "è",
        "eacute" => "é",
        "igrave" => "ì",
        "ograve" => "ò",
        "ugrave" => "ù",
        "Agrave" => "À",
        "Egrave" => "È",
        "Eacute" => "É",
        "Igrave" => "Ì",
        "Ograve" => "Ò",
        "Ugrave" => "Ù",
        "euro" => "€",
        _ => return None,
    };
    Some(mapped.to_string())
}

/// Normalizes human-readable text for deterministic fuzzy matching:
/// decodes HTML entities, lowercases, folds common accented characters, strips punctuation,
/// collapses whitespace.
pub(crate) fn normalize_text(raw: &str) -> String {
    let decoded = decode_html_entities(raw);
    let mut out = String::with_capacity(decoded.len());
    let mut last_space = true;

    for ch in decoded.chars() {
        let mapped = match ch.to_lowercase().next().unwrap_or(ch) {
            'à' | 'á' | 'â' | 'ã' | 'ä' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        };

        if mapped == ' ' {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(mapped);
            last_space = false;
        }
    }

    out.trim().to_string()
}

/// Strips simple HTML tags (used when FAQ `acceptedAnswer.text` contains inline HTML markup).
pub(crate) fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => {
                in_tag = false;
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Returns the fraction (0.0..=1.0) of significant tokens (len >= 3) from `needle`
/// that appear anywhere in `haystack`.
pub(crate) fn token_overlap_ratio(needle: &str, haystack: &str) -> f64 {
    let norm_needle = normalize_text(needle);
    let norm_haystack = normalize_text(haystack);

    if norm_needle.is_empty() {
        return 1.0;
    }
    if norm_haystack.is_empty() {
        return 0.0;
    }
    if norm_haystack.contains(&norm_needle) || norm_needle.contains(&norm_haystack) {
        return 1.0;
    }

    let haystack_tokens: HashSet<&str> = norm_haystack.split_whitespace().collect();
    let needle_tokens: Vec<&str> = norm_needle
        .split_whitespace()
        .filter(|t| t.chars().count() >= 3)
        .collect();

    if needle_tokens.is_empty() {
        let all_tokens: Vec<&str> = norm_needle.split_whitespace().collect();
        let matched = all_tokens
            .iter()
            .filter(|t| haystack_tokens.contains(*t))
            .count();
        return matched as f64 / all_tokens.len().max(1) as f64;
    }

    let matched = needle_tokens
        .iter()
        .filter(|t| haystack_tokens.contains(*t))
        .count();
    matched as f64 / needle_tokens.len() as f64
}
