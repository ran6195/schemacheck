//! Deterministic `/llms.txt` draft generator (`--suggest-llms-txt`).
//!
//! Synthesizes a spec-compliant `llmstxt.org` Markdown file exclusively from
//! verified HTML facts and JSON-LD entities extracted during the audit.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use url::Url;

use crate::error::{AppError, AppResult};
use crate::extract::ExtractedPage;
use crate::model::{PageDocument, SuggestedLlmsTxt};
use crate::rules::{is_org_or_local_business_node, node_has_any_type, prop_str};
use crate::url_utils;

const ARTICLE_TYPES: &[&str] = &[
    "Article",
    "BlogPosting",
    "NewsArticle",
    "TechArticle",
    "ScholarlyArticle",
];

const LEGAL_MARKERS: &[&str] = &[
    "privacy",
    "cookie",
    "termini",
    "terms",
    "condizioni",
    "note-legali",
    "legal",
    "gdpr",
    "disclaimer",
    "sitemap",
];

const CORE_PATH_MARKERS: &[&str] = &[
    "chi-siamo",
    "about",
    "contatti",
    "contact",
    "azienda",
    "team",
    "dove-siamo",
    "azienda",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SectionBucket {
    Core,
    Products,
    Services,
    Articles,
    Faq,
    Other,
    Optional,
}

impl SectionBucket {
    fn heading(self) -> &'static str {
        match self {
            Self::Core => "Pagine principali",
            Self::Products => "Prodotti",
            Self::Services => "Servizi",
            Self::Articles => "Articoli e Guide",
            Self::Faq => "FAQ e Supporto",
            Self::Other => "Altre pagine",
            Self::Optional => "Optional",
        }
    }
}

#[derive(Debug, Clone)]
struct DraftEntry {
    url: String,
    path_depth: usize,
    is_home: bool,
    title: String,
    description: Option<String>,
}

/// Generates a deterministic `/llms.txt` draft from the audited pages.
///
/// Returns `None` if no eligible (non-noindex, non-redirect) HTML pages were audited.
pub fn generate_llms_txt_suggestion(
    extracted_pages: &[(PageDocument, ExtractedPage)],
    base_url: Option<&Url>,
) -> Option<SuggestedLlmsTxt> {
    let eligible: Vec<&(PageDocument, ExtractedPage)> = extracted_pages
        .iter()
        .filter(|(_, ex)| !ex.facts.is_noindex && !ex.facts.is_meta_refresh_redirect)
        .collect();

    if eligible.is_empty() {
        return None;
    }

    let mut notes: Vec<String> = Vec::new();
    let site_name = infer_site_name(&eligible, base_url);
    let (summary, summary_is_fallback) = infer_site_summary(&eligible, &site_name, base_url);
    if summary_is_fallback {
        notes.push(
            "La sintesi `> ...` è stata generata come segnaposto: personalizzala con una descrizione editoriale del sito."
                .to_string(),
        );
    }

    let contact_line = infer_contact_summary(&eligible);

    let mut buckets: BTreeMap<SectionBucket, Vec<DraftEntry>> = BTreeMap::new();
    let mut seen_urls: HashSet<String> = HashSet::new();
    let mut missing_desc_count = 0usize;

    for (page, extracted) in &eligible {
        let canonical_url = resolve_canonical_page_url(page, extracted, base_url);
        let dedup_key = normalize_dedup_key(&canonical_url);
        if !seen_urls.insert(dedup_key) {
            continue;
        }

        let is_home = is_homepage(&page.path);
        let title = infer_page_title(page, extracted, &site_name, is_home);
        let description = infer_page_description(extracted, &title);
        if description.is_none() {
            missing_desc_count += 1;
        }

        let bucket = classify_page(page, extracted, &title, is_home);
        buckets.entry(bucket).or_default().push(DraftEntry {
            url: canonical_url,
            path_depth: path_depth(&page.path),
            is_home,
            title,
            description,
        });
    }

    // Sort entries within each section deterministically
    for entries in buckets.values_mut() {
        entries.sort_by(|a, b| {
            b.is_home
                .cmp(&a.is_home)
                .then_with(|| a.path_depth.cmp(&b.path_depth))
                .then_with(|| a.url.cmp(&b.url))
        });
    }

    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", sanitize_inline(&site_name)));
    out.push_str(&format!("> {}\n", sanitize_inline(&summary)));

    if let Some(contact) = contact_line {
        out.push('\n');
        out.push_str(&contact);
        out.push('\n');
    }

    let mut sections_count = 0usize;
    let mut links_count = 0usize;

    for (bucket, entries) in &buckets {
        if entries.is_empty() {
            continue;
        }
        sections_count += 1;
        out.push_str(&format!("\n## {}\n\n", bucket.heading()));
        for entry in entries {
            links_count += 1;
            let safe_title = escape_md_link_text(&entry.title);
            match &entry.description {
                Some(desc) => {
                    out.push_str(&format!(
                        "- [{safe_title}]({}): {}\n",
                        entry.url,
                        sanitize_inline(desc)
                    ));
                }
                None => {
                    out.push_str(&format!("- [{safe_title}]({})\n", entry.url));
                }
            }
        }
    }

    if eligible.len() == 1 {
        notes.push(
            "Audit eseguito su una sola pagina: usa `--crawl`, `--sitemap` o `--dir` per generare un `/llms.txt` completo dell'intero sito."
                .to_string(),
        );
    }
    if missing_desc_count > 0 {
        notes.push(format!(
            "{missing_desc_count} pagine non avevano meta description né testo estraibile: valuta di aggiungere una breve descrizione manuale accanto ai relativi link."
        ));
    }

    let bytes = out.len();
    let chars = out.chars().count();
    let estimated_tokens = if chars == 0 { 0 } else { chars.div_ceil(4) };
    if bytes > 51_200 {
        notes.push(format!(
            "La bozza generata è estesa ({bytes} byte, ~{estimated_tokens} token): valuta di selezionare solo le pagine più rappresentative o di spostare i dettagli in `/llms-full.txt`."
        ));
    }

    Some(SuggestedLlmsTxt {
        content: out,
        bytes,
        estimated_tokens,
        sections_count,
        links_count,
        output_file: None,
        notes,
    })
}

/// Writes the generated `/llms.txt` draft to `output_path` and records the file path in `suggestion`.
pub async fn write_llms_txt_suggestion(
    output_path: &Path,
    suggestion: &mut SuggestedLlmsTxt,
) -> AppResult<()> {
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|source| AppError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
    }

    tokio::fs::write(output_path, &suggestion.content)
        .await
        .map_err(|source| AppError::Io {
            path: output_path.to_path_buf(),
            source,
        })?;

    suggestion.output_file = Some(output_path.display().to_string());
    Ok(())
}

fn infer_site_name(
    eligible: &[&(PageDocument, ExtractedPage)],
    base_url: Option<&Url>,
) -> String {
    // 1. Most frequent Organization / LocalBusiness name
    let mut org_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut website_name: Option<String> = None;
    let mut og_site_name: Option<String> = None;
    let mut home_heading: Option<String> = None;

    for (page, extracted) in eligible {
        if og_site_name.is_none()
            && let Some(og) = &extracted.facts.og_site_name
            && !og.trim().is_empty()
        {
            og_site_name = Some(og.trim().to_string());
        }

        for node in &extracted.jsonld.nodes {
            if is_org_or_local_business_node(node)
                && let Some(name) = prop_str(&node.raw, "name")
            {
                *org_counts.entry(name.to_string()).or_insert(0) += 1;
            }
            if website_name.is_none()
                && node_has_any_type(node, &["WebSite"])
                && let Some(name) = prop_str(&node.raw, "name")
            {
                website_name = Some(name.to_string());
            }
        }

        if is_homepage(&page.path) && home_heading.is_none() {
            home_heading = extracted
                .facts
                .h1
                .first()
                .cloned()
                .or_else(|| extracted.facts.title.clone());
        }
    }

    if let Some((best_org, _)) = org_counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
    {
        return best_org;
    }
    if let Some(name) = website_name {
        return name;
    }
    if let Some(name) = og_site_name {
        return name;
    }
    if let Some(h) = home_heading {
        return h;
    }
    if let Some(base) = base_url
        && let Some(host) = base.host_str()
    {
        return url_utils::strip_www(host).to_string();
    }
    "Sito Web".to_string()
}

fn infer_site_summary(
    eligible: &[&(PageDocument, ExtractedPage)],
    site_name: &str,
    base_url: Option<&Url>,
) -> (String, bool) {
    // 1. Homepage meta_description / og_description / WebSite or Organization description
    for (page, extracted) in eligible {
        if !is_homepage(&page.path) {
            continue;
        }
        if let Some(desc) = &extracted.facts.meta_description
            && !desc.trim().is_empty()
        {
            return (truncate_clean(desc, 220), false);
        }
        if let Some(desc) = &extracted.facts.og_description
            && !desc.trim().is_empty()
        {
            return (truncate_clean(desc, 220), false);
        }
        for node in &extracted.jsonld.nodes {
            if (node_has_any_type(node, &["WebSite"]) || is_org_or_local_business_node(node))
                && let Some(desc) = prop_str(&node.raw, "description")
            {
                return (truncate_clean(desc, 220), false);
            }
        }
    }

    // 2. Any page WebSite/Organization description
    for (_, extracted) in eligible {
        for node in &extracted.jsonld.nodes {
            if (node_has_any_type(node, &["WebSite"]) || is_org_or_local_business_node(node))
                && let Some(desc) = prop_str(&node.raw, "description")
            {
                return (truncate_clean(desc, 220), false);
            }
        }
    }

    // 3. Fallback
    let fallback = match base_url {
        Some(base) => format!("Indice delle risorse principali di {site_name} ({base})."),
        None => format!("Indice delle risorse principali di {site_name}."),
    };
    (fallback, true)
}

fn infer_contact_summary(eligible: &[&(PageDocument, ExtractedPage)]) -> Option<String> {
    let mut email: Option<String> = None;
    let mut phone: Option<String> = None;
    let mut locality: Option<String> = None;

    for (_, extracted) in eligible {
        for node in &extracted.jsonld.nodes {
            if !is_org_or_local_business_node(node) {
                continue;
            }
            if email.is_none()
                && let Some(v) = prop_str(&node.raw, "email")
            {
                email = Some(v.trim_start_matches("mailto:").trim().to_string());
            }
            if phone.is_none()
                && let Some(v) = prop_str(&node.raw, "telephone")
            {
                phone = Some(v.to_string());
            }
            if locality.is_none()
                && let Some(addr) = node.raw.get("address")
                && let Some(city) = prop_str(addr, "addressLocality")
            {
                locality = Some(city.to_string());
            }
        }
        if email.is_some() && phone.is_some() && locality.is_some() {
            break;
        }
    }

    let mut parts: Vec<String> = Vec::new();
    if let Some(loc) = locality {
        parts.push(format!("Sede: {}", sanitize_inline(&loc)));
    }
    if let Some(tel) = phone {
        parts.push(format!("Tel: {}", sanitize_inline(&tel)));
    }
    if let Some(mail) = email {
        parts.push(format!("Email: {}", sanitize_inline(&mail)));
    }

    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

fn resolve_canonical_page_url(
    page: &PageDocument,
    extracted: &ExtractedPage,
    base_url: Option<&Url>,
) -> String {
    if let Some(canon_raw) = extracted.facts.canonical.as_deref() {
        let parsed = Url::parse(canon_raw)
            .ok()
            .or_else(|| base_url.and_then(|b| b.join(canon_raw).ok()));
        if let Some(canon_url) = parsed
            && matches!(canon_url.scheme(), "http" | "https")
        {
            let same_site = match base_url {
                Some(base) => url_utils::is_same_site(base, &canon_url),
                None => Url::parse(&page.url)
                    .ok()
                    .is_none_or(|p| url_utils::is_same_site(&p, &canon_url)),
            };
            if same_site {
                return url_utils::normalize_url(&canon_url).to_string();
            }
        }
    }
    if let Ok(parsed) = Url::parse(&page.url) {
        return url_utils::normalize_url(&parsed).to_string();
    }
    page.url.clone()
}

fn infer_page_title(
    page: &PageDocument,
    extracted: &ExtractedPage,
    site_name: &str,
    is_home: bool,
) -> String {
    if is_home {
        return site_name.to_string();
    }

    if let Some(h1) = extracted.facts.h1.first()
        && !h1.trim().is_empty()
    {
        return truncate_clean(h1, 100);
    }

    for node in &extracted.jsonld.nodes {
        if node_has_any_type(
            node,
            &[
                "Article",
                "BlogPosting",
                "NewsArticle",
                "TechArticle",
                "Product",
                "Service",
                "FAQPage",
                "WebPage",
                "AboutPage",
                "ContactPage",
            ],
        ) {
            for key in ["headline", "name"] {
                if let Some(v) = prop_str(&node.raw, key) {
                    return truncate_clean(v, 100);
                }
            }
        }
    }

    if let Some(title) = &extracted.facts.title
        && !title.trim().is_empty()
    {
        let stripped = strip_brand_suffix(title, site_name);
        return truncate_clean(&stripped, 100);
    }

    if let Some(og_title) = &extracted.facts.og_title
        && !og_title.trim().is_empty()
    {
        return truncate_clean(og_title, 100);
    }

    humanize_path(&page.path)
}

fn infer_page_description(extracted: &ExtractedPage, page_title: &str) -> Option<String> {
    if let Some(md) = &extracted.facts.meta_description
        && !md.trim().is_empty()
    {
        return Some(truncate_clean(md, 160));
    }

    for node in &extracted.jsonld.nodes {
        if !is_org_or_local_business_node(node)
            && !node_has_any_type(node, &["WebSite"])
            && let Some(desc) = prop_str(&node.raw, "description")
        {
            return Some(truncate_clean(desc, 160));
        }
    }

    if let Some(ogd) = &extracted.facts.og_description
        && !ogd.trim().is_empty()
    {
        return Some(truncate_clean(ogd, 160));
    }

    // Fall back to a concise excerpt from visible text
    let clean_text = sanitize_inline(&extracted.facts.visible_text);
    let trimmed = clean_text
        .strip_prefix(page_title)
        .unwrap_or(&clean_text)
        .trim_start_matches([' ', '-', '—', ':', '|', '.'])
        .trim();
    if trimmed.chars().count() >= 25 {
        return Some(truncate_clean(trimmed, 150));
    }

    None
}

fn classify_page(
    page: &PageDocument,
    extracted: &ExtractedPage,
    title: &str,
    is_home: bool,
) -> SectionBucket {
    let lower_path = page.path.to_ascii_lowercase();
    let lower_title = title.to_ascii_lowercase();

    if !is_home
        && LEGAL_MARKERS
            .iter()
            .any(|m| lower_path.contains(m) || lower_title.contains(m))
    {
        return SectionBucket::Optional;
    }

    if is_home {
        return SectionBucket::Core;
    }

    let has_about_or_contact = extracted
        .jsonld
        .nodes
        .iter()
        .any(|n| node_has_any_type(n, &["AboutPage", "ContactPage"]));
    if has_about_or_contact
        || CORE_PATH_MARKERS.iter().any(|m| lower_path.contains(m))
    {
        return SectionBucket::Core;
    }

    if extracted
        .jsonld
        .nodes
        .iter()
        .any(|n| node_has_any_type(n, &["FAQPage"]))
        || lower_path.contains("/faq")
        || lower_path.contains("/domande")
    {
        return SectionBucket::Faq;
    }

    if extracted
        .jsonld
        .nodes
        .iter()
        .any(|n| node_has_any_type(n, &["Product", "OfferCatalog"]))
        || lower_path.contains("/prodott")
        || lower_path.contains("/product")
        || lower_path.contains("/catalogo")
    {
        return SectionBucket::Products;
    }

    if extracted
        .jsonld
        .nodes
        .iter()
        .any(|n| node_has_any_type(n, &["Service"]))
        || lower_path.contains("/serviz")
        || lower_path.contains("/service")
    {
        return SectionBucket::Services;
    }

    if extracted
        .jsonld
        .nodes
        .iter()
        .any(|n| node_has_any_type(n, ARTICLE_TYPES))
        || lower_path.contains("/blog")
        || lower_path.contains("/news")
        || lower_path.contains("/articol")
        || lower_path.contains("/guid")
        || lower_path.contains("/docs")
    {
        return SectionBucket::Articles;
    }

    if path_depth(&page.path) <= 1 {
        SectionBucket::Core
    } else {
        SectionBucket::Other
    }
}

fn strip_brand_suffix(title: &str, site_name: &str) -> String {
    let trimmed = title.trim();
    let lower_site = site_name.to_ascii_lowercase();
    for sep in [" | ", " — ", " – ", " - "] {
        if let Some((head, tail)) = trimmed.rsplit_once(sep)
            && !head.trim().is_empty()
            && tail.trim().to_ascii_lowercase().contains(&lower_site)
        {
            return head.trim().to_string();
        }
    }
    trimmed.to_string()
}

fn sanitize_inline(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn escape_md_link_text(raw: &str) -> String {
    sanitize_inline(raw)
        .replace('[', "\\[")
        .replace(']', "\\]")
}

fn truncate_clean(raw: &str, max_chars: usize) -> String {
    let clean = sanitize_inline(raw);
    if clean.chars().count() <= max_chars {
        return clean;
    }
    let mut end_byte = 0usize;
    let mut last_space_byte = 0usize;
    for (idx, (byte_pos, ch)) in clean.char_indices().enumerate() {
        if idx >= max_chars {
            break;
        }
        end_byte = byte_pos + ch.len_utf8();
        if ch.is_whitespace() {
            last_space_byte = byte_pos;
        }
    }
    let cut = if last_space_byte > end_byte / 2 {
        last_space_byte
    } else {
        end_byte
    };
    let slice = clean[..cut].trim_end_matches([' ', ',', ';', '-', '—', ':']);
    format!("{slice}...")
}

fn humanize_path(path: &str) -> String {
    let seg = path
        .trim_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("Pagina")
        .trim_end_matches(".html")
        .trim_end_matches(".htm");
    let words = seg.replace(['-', '_'], " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => "Home".to_string(),
    }
}

fn normalize_dedup_key(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_ascii_lowercase()
}

fn is_homepage(path: &str) -> bool {
    let clean = path.split(['?', '#']).next().unwrap_or(path).trim();
    clean.is_empty() || clean == "/" || clean == "/index.html" || clean == "/index.htm"
}

fn path_depth(path: &str) -> usize {
    if is_homepage(path) {
        return 0;
    }
    path.split(['?', '#'])
        .next()
        .unwrap_or(path)
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty() && *s != "index.html" && *s != "index.htm")
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::extract_page;
    use crate::extract::llms_txt::parse_llms_txt;
    use crate::model::{PageDocument, PageOrigin};

    fn page(url: &str, path: &str, html: &str) -> (PageDocument, ExtractedPage) {
        let doc = PageDocument {
            url: url.to_string(),
            path: path.to_string(),
            local_file: None,
            http_status: Some(200),
            origin: PageOrigin::Offline,
            html: html.to_string(),
        };
        let ex = extract_page(&doc);
        (doc, ex)
    }

    #[test]
    fn generates_spec_compliant_llms_txt_grouped_by_schema_and_optional() {
        let pages = vec![
            page(
                "https://acme.it/",
                "/",
                r#"<html><head>
                    <title>Acme Srl</title>
                    <meta name="description" content="Soluzioni industriali innovative dal 1995.">
                    <link rel="canonical" href="https://acme.it/">
                    <script type="application/ld+json">
                    {"@context":"https://schema.org","@type":"Organization","name":"Acme Srl","email":"info@acme.it","telephone":"+39 02 123456"}
                    </script>
                </head><body><h1>Acme Srl</h1></body></html>"#,
            ),
            page(
                "https://acme.it/servizi/",
                "/servizi/",
                r#"<html><head>
                    <title>Consulenza — Acme Srl</title>
                    <meta name="description" content="Consulenza tecnica dedicata alle aziende.">
                    <link rel="canonical" href="https://acme.it/servizi/">
                    <script type="application/ld+json">{"@context":"https://schema.org","@type":"Service","name":"Consulenza"}</script>
                </head><body><h1>Consulenza</h1></body></html>"#,
            ),
            page(
                "https://acme.it/privacy-policy/",
                "/privacy-policy/",
                r#"<html><head>
                    <title>Privacy Policy — Acme Srl</title>
                    <meta name="description" content="Informativa sul trattamento dei dati personali.">
                    <link rel="canonical" href="https://acme.it/privacy-policy/">
                </head><body><h1>Privacy Policy</h1></body></html>"#,
            ),
            page(
                "https://acme.it/nascosta/",
                "/nascosta/",
                r#"<html><head><meta name="robots" content="noindex"><title>Privata</title></head><body><h1>Privata</h1></body></html>"#,
            ),
        ];

        let base = Url::parse("https://acme.it/").unwrap();
        let draft = generate_llms_txt_suggestion(&pages, Some(&base)).expect("draft generated");

        assert_eq!(draft.links_count, 3);
        assert_eq!(draft.sections_count, 3);
        assert!(!draft.content.contains("nascosta"));
        assert!(draft.content.contains("# Acme Srl"));
        assert!(draft.content.contains("> Soluzioni industriali innovative dal 1995."));
        assert!(draft.content.contains("## Pagine principali"));
        assert!(draft.content.contains("## Servizi"));
        assert!(draft.content.contains("## Optional"));

        // Verify the generated draft parses cleanly with zero syntax issues
        let parsed = parse_llms_txt(&draft.content);
        assert_eq!(parsed.h1.as_deref(), Some("Acme Srl"));
        assert!(parsed.summary.is_some());
        assert_eq!(parsed.links.len(), 3);
        assert!(parsed.syntax_issues.is_empty());
        assert!(parsed.sections.iter().any(|s| s.is_optional));
    }
}
