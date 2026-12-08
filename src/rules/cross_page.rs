//! Group D rules: Cross-page site consistency checks
//! (Organization/LocalBusiness conflicts, foreign/staging domains in JSON-LD).

use std::collections::{BTreeMap, BTreeSet};

use url::Url;

use crate::extract::ExtractedPage;
use crate::model::{Finding, PageDocument, RuleCategory, Severity};
use crate::rules::{extract_urls_from_value, node_has_any_type, normalize_text, prop_str};
use crate::url_utils;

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

const SITE_OWNED_TYPES: &[&str] = &[
    "WebSite",
    "WebPage",
    "AboutPage",
    "ContactPage",
    "CollectionPage",
    "ItemPage",
    "ProfilePage",
    "SearchResultsPage",
    "Article",
    "BlogPosting",
    "NewsArticle",
    "TechArticle",
    "BreadcrumbList",
];

const STAGING_MARKERS: &[&str] = &[
    "localhost",
    "127.0.0.1",
    ".local",
    ".test",
    "staging.",
    "dev.",
    "preview.",
    ".netlify.app",
    ".vercel.app",
    ".pages.dev",
    ".ngrok",
];

/// Runs Group D (site-wide consistency) checks across all extracted pages.
pub fn check_cross_page(
    pages: &[(PageDocument, ExtractedPage)],
    base_url: Option<&Url>,
    findings: &mut Vec<Finding>,
) {
    check_organization_conflicts(pages, findings);
    if let Some(base) = base_url {
        check_foreign_domains(pages, base, findings);
    }
}

/// Rule: `SITE_ORG_CONFLICT`
/// Detects conflicting `telephone`, `email`, `vatID`, `taxID`, or `url` across pages
/// for the same Organization / LocalBusiness identity.
fn check_organization_conflicts(
    pages: &[(PageDocument, ExtractedPage)],
    findings: &mut Vec<Finding>,
) {
    // org_key -> field_name -> normalized_value -> (display_value, set of page URLs)
    type ValueOccurrences = BTreeMap<String, (String, BTreeSet<String>)>;
    type FieldValues = BTreeMap<&'static str, ValueOccurrences>;
    let mut observed: BTreeMap<String, FieldValues> = BTreeMap::new();

    let checked_fields: &[&str] = &["telephone", "email", "vatID", "taxID", "url"];

    for (page, extracted) in pages {
        if extracted.facts.is_noindex || extracted.facts.is_meta_refresh_redirect {
            continue;
        }
        for node in &extracted.jsonld.nodes {
            if !node_has_any_type(node, ORG_TYPES) {
                continue;
            }
            let org_key = node
                .id
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase())
                .or_else(|| prop_str(&node.raw, "name").map(normalize_text))
                .filter(|s| !s.is_empty());
            let Some(org_key) = org_key else {
                continue;
            };

            for &field in checked_fields {
                let Some(raw_val) = prop_str(&node.raw, field) else {
                    continue;
                };
                let norm_val = normalize_org_field(field, raw_val);
                if norm_val.is_empty() {
                    continue;
                }

                let entry = observed
                    .entry(org_key.clone())
                    .or_default()
                    .entry(field)
                    .or_default()
                    .entry(norm_val)
                    .or_insert_with(|| (raw_val.to_string(), BTreeSet::new()));
                entry.1.insert(page.url.clone());
            }
        }
    }

    for (org_key, fields_map) in observed {
        for (field, values_map) in fields_map {
            if values_map.len() <= 1 {
                continue;
            }
            let summary_values: Vec<String> = values_map
                .values()
                .map(|(display, urls)| {
                    let sample = urls.iter().next().cloned().unwrap_or_default();
                    format!("\"{display}\" ({} pag., es. {sample})", urls.len())
                })
                .collect();

            findings.push(Finding {
                code: "SITE_ORG_CONFLICT".to_string(),
                severity: Severity::Warning,
                category: RuleCategory::CrossPage,
                page_url: "<site>".to_string(),
                schema_type: Some("Organization".to_string()),
                json_path: Some(format!("{org_key}.{field}")),
                message: format!(
                    "Valori discordanti per '{field}' sull'entità '{org_key}' tra diverse pagine del sito."
                ),
                expected: Some(format!("Un valore coerente per '{field}' su tutto il sito")),
                found: Some(summary_values.join(" vs ")),
                hint: Some(
                    "Uniforma i dati aziendali nel template JSON-LD condiviso del sito."
                        .to_string(),
                ),
            });
        }
    }
}

/// Rule: `SITE_FOREIGN_DOMAIN`
/// Detects staging/dev hosts or foreign domains inside site-owned JSON-LD URL properties.
fn check_foreign_domains(
    pages: &[(PageDocument, ExtractedPage)],
    base_url: &Url,
    findings: &mut Vec<Finding>,
) {
    let base_is_staging = base_url
        .host_str()
        .map(is_staging_host)
        .unwrap_or(false);

    // foreign_host -> set of (page_url, sample_bad_url)
    let mut foreign_hits: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();

    for (page, extracted) in pages {
        if extracted.facts.is_noindex || extracted.facts.is_meta_refresh_redirect {
            continue;
        }
        for node in &extracted.jsonld.nodes {
            let mut candidate_urls: Vec<String> = Vec::new();

            // Check `@id` on site-owned entities
            if let Some(id) = &node.id
                && (node_has_any_type(node, SITE_OWNED_TYPES) || node_has_any_type(node, ORG_TYPES)) {
                    candidate_urls.push(id.clone());
                }

            if node_has_any_type(node, SITE_OWNED_TYPES) {
                for field in ["url", "mainEntityOfPage"] {
                    if let Some(val) = node.raw.get(field) {
                        candidate_urls.extend(extract_urls_from_value(val, &extracted.jsonld));
                    }
                }
                if node_has_any_type(node, &["BreadcrumbList"])
                    && let Some(items) = node.raw.get("itemListElement").and_then(|v| v.as_array()) {
                        for item in items {
                            if let Some(item_val) = item.get("item") {
                                candidate_urls
                                    .extend(extract_urls_from_value(item_val, &extracted.jsonld));
                            }
                        }
                    }
            }

            // On any node, flag obvious staging/dev domains in `url`, `image`, `logo`
            for field in ["url", "image", "logo"] {
                if let Some(val) = node.raw.get(field) {
                    for u_str in extract_urls_from_value(val, &extracted.jsonld) {
                        if let Ok(parsed) = Url::parse(&u_str)
                            && let Some(host) = parsed.host_str()
                                && !base_is_staging && is_staging_host(host) {
                                    foreign_hits
                                        .entry(host.to_ascii_lowercase())
                                        .or_default()
                                        .insert((page.url.clone(), u_str));
                                }
                    }
                }
            }

            for u_str in candidate_urls {
                let Ok(parsed) = Url::parse(&u_str) else {
                    continue;
                };
                if !matches!(parsed.scheme(), "http" | "https") {
                    continue;
                }
                if !url_utils::is_same_site(base_url, &parsed)
                    && let Some(host) = parsed.host_str() {
                        foreign_hits
                            .entry(host.to_ascii_lowercase())
                            .or_default()
                            .insert((page.url.clone(), u_str));
                    }
            }
        }
    }

    let expected_host = base_url.host_str().unwrap_or("<base-url>");

    for (foreign_host, occurrences) in foreign_hits {
        let unique_pages: BTreeSet<&str> = occurrences.iter().map(|(p, _)| p.as_str()).collect();
        let sample_url = occurrences
            .iter()
            .next()
            .map(|(_, u)| u.as_str())
            .unwrap_or("");
        let sample_page = occurrences
            .iter()
            .next()
            .map(|(p, _)| p.as_str())
            .unwrap_or("");

        findings.push(Finding {
            code: "SITE_FOREIGN_DOMAIN".to_string(),
            severity: Severity::Error,
            category: RuleCategory::CrossPage,
            page_url: "<site>".to_string(),
            schema_type: None,
            json_path: None,
            message: format!(
                "Dominio estraneo o di staging '{foreign_host}' trovato nel JSON-LD di {} pagina/e (atteso '{expected_host}').",
                unique_pages.len()
            ),
            expected: Some(expected_host.to_string()),
            found: Some(format!("{sample_url} (su {sample_page})")),
            hint: Some(
                "Sostituisci gli URL di staging o di domini errati con il dominio pubblico canonico del sito."
                    .to_string(),
            ),
        });
    }
}

fn normalize_org_field(field: &str, raw: &str) -> String {
    match field {
        "telephone" | "vatID" | "taxID" => raw.chars().filter(|c| c.is_ascii_digit()).collect(),
        "email" => raw
            .trim()
            .trim_start_matches("mailto:")
            .to_ascii_lowercase(),
        "url" => raw
            .trim()
            .trim_end_matches('/')
            .to_ascii_lowercase()
            .replace("https://www.", "https://")
            .replace("http://www.", "http://"),
        _ => normalize_text(raw),
    }
}

fn is_staging_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    STAGING_MARKERS
        .iter()
        .any(|marker| lower == *marker || lower.contains(marker))
}
