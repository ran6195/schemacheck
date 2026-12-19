//! Group E rules: Deterministic `/llms.txt` validation (format, link reachability,
//! site coverage, and coherence with HTML content and JSON-LD entities).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use reqwest::Client;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tracing::debug;
use url::Url;

use crate::cli::{AuditConfig, AuditInput};
use crate::extract::ExtractedPage;
use crate::extract::llms_txt::{
    LlmsTxtLink, LoadedLlmsTxt, ParsedLlmsTxt, extract_first_markdown_h1, load_llms_full_txt,
    load_llms_txt, looks_like_html, parse_llms_txt,
};
use crate::model::{
    Finding, LlmsFullTxtAudit, LlmsTxtAudit, LlmsTxtLinkAudit, LlmsTxtLinkStatus, PageDocument,
    RuleCategory, Severity,
};
use crate::rules::{
    cross_page, is_org_or_local_business_node, node_has_any_type, normalize_text, prop_str,
    token_overlap_ratio,
};
use crate::url_utils;

const KEY_COVERAGE_TYPES: &[&str] = &[
    "AboutPage",
    "ContactPage",
    "Service",
    "Product",
    "FAQPage",
    "CollectionPage",
];

const TITLE_NODE_TYPES: &[&str] = &[
    "WebPage",
    "AboutPage",
    "ContactPage",
    "CollectionPage",
    "ItemPage",
    "ProfilePage",
    "Article",
    "BlogPosting",
    "NewsArticle",
    "TechArticle",
    "ScholarlyArticle",
    "Product",
    "Service",
    "Event",
    "FAQPage",
];

const HOME_GENERIC_LABELS: &[&str] = &[
    "home",
    "homepage",
    "home page",
    "inizio",
    "pagina iniziale",
    "index",
    "principale",
];

#[derive(Debug, Clone)]
enum ProbeOutcome {
    Ok {
        http_status: Option<u16>,
        md_content: Option<String>,
        md_content_type: Option<String>,
    },
    Broken {
        http_status: Option<u16>,
        reason: String,
    },
}

/// Runs the complete Group E (`/llms.txt` + optional `/llms-full.txt`) audit and returns both
/// the structured [`LlmsTxtAudit`] summary and site-level [`Finding`] entries.
pub async fn audit_llms_txt(
    config: &AuditConfig,
    extracted_pages: &[(PageDocument, ExtractedPage)],
    base_url: Option<&Url>,
) -> (LlmsTxtAudit, Vec<Finding>) {
    let (loaded, loaded_full) = tokio::join!(
        load_llms_txt(config, base_url),
        load_llms_full_txt(config, base_url),
    );
    evaluate_loaded_llms_txt(config, &loaded, Some(&loaded_full), extracted_pages, base_url).await
}

/// Evaluates an already-loaded `/llms.txt` (and optional `/llms-full.txt`) payload against the audited site.
pub(crate) async fn evaluate_loaded_llms_txt(
    config: &AuditConfig,
    loaded: &LoadedLlmsTxt,
    loaded_full: Option<&LoadedLlmsTxt>,
    extracted_pages: &[(PageDocument, ExtractedPage)],
    base_url: Option<&Url>,
) -> (LlmsTxtAudit, Vec<Finding>) {
    let mut findings = Vec::new();
    let audited_pages_total = extracted_pages
        .iter()
        .filter(|(_, ex)| !ex.facts.is_noindex && !ex.facts.is_meta_refresh_redirect)
        .count();

    let mut audit = LlmsTxtAudit {
        present: loaded.present,
        source_url: loaded.source_url.clone(),
        http_status: loaded.http_status,
        content_type: loaded.content_type.clone(),
        audited_pages_total,
        ..Default::default()
    };

    if !loaded.present {
        let detail = loaded
            .fetch_error
            .as_deref()
            .map(|e| format!(" ({e})"))
            .unwrap_or_default();
        findings.push(Finding {
            code: "LLMS_TXT_MISSING".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::LlmsTxt,
            page_url: loaded.source_url.clone(),
            schema_type: None,
            json_path: None,
            message: format!("File /llms.txt assente o non raggiungibile{detail}."),
            expected: Some("File /llms.txt in formato Markdown conforme a llmstxt.org".to_string()),
            found: loaded
                .http_status
                .map(|s| format!("HTTP {s}"))
                .or_else(|| loaded.fetch_error.clone())
                .or_else(|| Some("file mancante".to_string())),
            hint: Some(
                "Pubblica un file /llms.txt alla root del sito con titolo `# H1`, sintesi `> ...` e link curati alle pagine principali."
                    .to_string(),
            ),
        });
        audit.status_label = if loaded.fetch_error.is_some() {
            "Non raggiungibile".to_string()
        } else {
            "Assente".to_string()
        };
        if let Some(full) = loaded_full {
            audit.full_txt = Some(evaluate_llms_full_txt(config, full, None, &mut findings));
        }
        sync_llms_txt_status(&mut audit, &findings);
        return (audit, findings);
    }

    let raw = loaded.raw.as_deref().unwrap_or("");
    audit.bytes = raw.len();

    // Soft-404 / HTML fallback check
    if looks_like_html(loaded.content_type.as_deref(), raw) {
        findings.push(Finding {
            code: "LLMS_TXT_SOFT_404".to_string(),
            severity: Severity::Error,
            category: RuleCategory::LlmsTxt,
            page_url: loaded.source_url.clone(),
            schema_type: None,
            json_path: None,
            message: "La risorsa /llms.txt risponde con contenuto HTML invece di Markdown/testo (probabile soft-404 o fallback SPA).".to_string(),
            expected: Some("Content-Type text/markdown o text/plain con documento Markdown".to_string()),
            found: loaded
                .content_type
                .clone()
                .or_else(|| Some("markup HTML".to_string())),
            hint: Some(
                "Configura il server o il router per servire /llms.txt come testo/Markdown reale (o restituire HTTP 404 se non presente)."
                    .to_string(),
            ),
        });
        audit.status_label = "Errore (risposta HTML)".to_string();
        return (audit, findings);
    }

    // Empty file check
    if raw.trim().is_empty() {
        findings.push(Finding {
            code: "LLMS_TXT_EMPTY".to_string(),
            severity: Severity::Error,
            category: RuleCategory::LlmsTxt,
            page_url: loaded.source_url.clone(),
            schema_type: None,
            json_path: None,
            message: "Il file /llms.txt è presente ma completamente vuoto.".to_string(),
            expected: Some("Documento Markdown con # H1, > sintesi e sezioni ## con link".to_string()),
            found: Some("0 caratteri utili".to_string()),
            hint: Some("Popola /llms.txt con le informazioni essenziali e i link chiave del sito.".to_string()),
        });
        audit.status_label = "Vuoto".to_string();
        return (audit, findings);
    }

    let parsed = parse_llms_txt(raw);
    audit.bytes = parsed.bytes;
    audit.estimated_tokens = parsed.estimated_tokens;
    audit.h1 = parsed.h1.clone();
    audit.summary = parsed.summary.clone();
    audit.sections_count = parsed.sections.len();

    check_format_rules(config, &loaded.source_url, &parsed, &mut findings);

    let origin_url = resolve_origin_url(config, base_url);
    let page_index = PageIndex::build(extracted_pages);

    // Site identity check (# H1 vs site name / homepage)
    check_site_identity(&loaded.source_url, &parsed, extracted_pages, &mut findings);

    // Resolve links, detect syntax/staging/duplicates, match loaded pages, and probe remaining links
    let covered_pages = check_links(
        config,
        &loaded.source_url,
        &parsed,
        extracted_pages,
        &page_index,
        origin_url.as_ref(),
        &mut audit,
        &mut findings,
    )
    .await;

    audit.audited_pages_covered = covered_pages.len();

    // Site coverage gap check (only in multi-page modes)
    if !matches!(config.input, AuditInput::SingleUrl(_)) && audited_pages_total > 1 {
        check_coverage_gaps(
            &loaded.source_url,
            extracted_pages,
            &covered_pages,
            &mut findings,
        );
    }

    if let Some(full) = loaded_full {
        audit.full_txt = Some(evaluate_llms_full_txt(
            config,
            full,
            Some(&parsed),
            &mut findings,
        ));
    }

    sync_llms_txt_status(&mut audit, &findings);
    (audit, findings)
}

fn evaluate_llms_full_txt(
    config: &AuditConfig,
    loaded_full: &LoadedLlmsTxt,
    parsed_llms: Option<&ParsedLlmsTxt>,
    findings: &mut Vec<Finding>,
) -> LlmsFullTxtAudit {
    let mut full_audit = LlmsFullTxtAudit {
        present: loaded_full.present,
        source_url: loaded_full.source_url.clone(),
        http_status: loaded_full.http_status,
        content_type: loaded_full.content_type.clone(),
        ..Default::default()
    };

    if !loaded_full.present {
        full_audit.status_label = if loaded_full.fetch_error.is_some() {
            "Non raggiungibile (opzionale)".to_string()
        } else {
            "Assente (opzionale)".to_string()
        };
        return full_audit;
    }

    let raw = loaded_full.raw.as_deref().unwrap_or("");
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    full_audit.bytes = raw.len();
    let chars = cleaned.chars().count();
    full_audit.estimated_tokens = if chars == 0 { 0 } else { chars.div_ceil(4) };

    if looks_like_html(loaded_full.content_type.as_deref(), raw) {
        findings.push(Finding {
            code: "LLMS_FULL_SOFT_404".to_string(),
            severity: Severity::Error,
            category: RuleCategory::LlmsTxt,
            page_url: loaded_full.source_url.clone(),
            schema_type: None,
            json_path: None,
            message: "La risorsa /llms-full.txt risponde con contenuto HTML invece di Markdown/testo (probabile soft-404 o fallback SPA).".to_string(),
            expected: Some("Content-Type text/markdown o text/plain con documento Markdown".to_string()),
            found: loaded_full
                .content_type
                .clone()
                .or_else(|| Some("markup HTML".to_string())),
            hint: Some(
                "Servi /llms-full.txt come testo/Markdown reale oppure restituisci HTTP 404 se non lo pubblichi."
                    .to_string(),
            ),
        });
        full_audit.status_label = "Errore (risposta HTML)".to_string();
        return full_audit;
    }

    if raw.trim().is_empty() {
        findings.push(Finding {
            code: "LLMS_FULL_EMPTY".to_string(),
            severity: Severity::Error,
            category: RuleCategory::LlmsTxt,
            page_url: loaded_full.source_url.clone(),
            schema_type: None,
            json_path: None,
            message: "Il file /llms-full.txt è presente ma completamente vuoto.".to_string(),
            expected: Some("Contenuto completo del sito in formato Markdown".to_string()),
            found: Some("0 caratteri utili".to_string()),
            hint: Some("Popola /llms-full.txt oppure rimuovilo se usi solo /llms.txt.".to_string()),
        });
        full_audit.status_label = "Vuoto".to_string();
        return full_audit;
    }

    full_audit.h1 = extract_first_markdown_h1(cleaned);
    let mut full_warnings = 0usize;

    if full_audit.bytes > config.llms_txt.full_max_bytes {
        full_warnings += 1;
        findings.push(Finding {
            code: "LLMS_FULL_TOO_LARGE".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::LlmsTxt,
            page_url: loaded_full.source_url.clone(),
            schema_type: None,
            json_path: None,
            message: format!(
                "Il file /llms-full.txt supera la dimensione consigliata ({} byte, ~{} token stimati; limite {} byte).",
                full_audit.bytes, full_audit.estimated_tokens, config.llms_txt.full_max_bytes
            ),
            expected: Some(format!("<= {} byte", config.llms_txt.full_max_bytes)),
            found: Some(format!(
                "{} byte (~{} token)",
                full_audit.bytes, full_audit.estimated_tokens
            )),
            hint: Some(
                "Riduci contenuti ripetitivi o boilerplate in /llms-full.txt per restare entro le context window comuni."
                    .to_string(),
            ),
        });
    }

    if let Some(llms) = parsed_llms {
        if full_audit.bytes < llms.bytes {
            full_warnings += 1;
            findings.push(Finding {
                code: "LLMS_FULL_INCONSISTENT".to_string(),
                severity: Severity::Warning,
                category: RuleCategory::LlmsTxt,
                page_url: loaded_full.source_url.clone(),
                schema_type: None,
                json_path: None,
                message: format!(
                    "/llms-full.txt ({} byte) è più piccolo di /llms.txt ({} byte): possibile file troncato o non sincronizzato.",
                    full_audit.bytes, llms.bytes
                ),
                expected: Some(format!(">= {} byte (più esteso dell'indice /llms.txt)", llms.bytes)),
                found: Some(format!("{} byte", full_audit.bytes)),
                hint: Some(
                    "Rigenera /llms-full.txt includendo il contenuto completo delle pagine elencate in /llms.txt."
                        .to_string(),
                ),
            });
        }

        if let (Some(llms_h1), Some(full_h1)) = (llms.h1.as_deref(), full_audit.h1.as_deref()) {
            let overlap =
                token_overlap_ratio(llms_h1, full_h1).max(token_overlap_ratio(full_h1, llms_h1));
            if overlap < 0.4 {
                full_warnings += 1;
                findings.push(Finding {
                    code: "LLMS_FULL_INCONSISTENT".to_string(),
                    severity: Severity::Warning,
                    category: RuleCategory::LlmsTxt,
                    page_url: loaded_full.source_url.clone(),
                    schema_type: None,
                    json_path: Some("llms-full.txt:L1".to_string()),
                    message: format!(
                        "Il titolo `# {full_h1}` di /llms-full.txt diverge dal titolo `# {llms_h1}` di /llms.txt."
                    ),
                    expected: Some(llms_h1.to_string()),
                    found: Some(full_h1.to_string()),
                    hint: Some(
                        "Allinea l'intestazione principale tra /llms.txt e /llms-full.txt."
                            .to_string(),
                    ),
                });
            }
        }

        // Check that non-optional links from /llms.txt are represented in /llms-full.txt
        let core_links: Vec<&LlmsTxtLink> = llms
            .links
            .iter()
            .filter(|l| !l.is_optional)
            .collect();
        if core_links.len() >= 2 {
            let norm_full = normalize_text(cleaned);
            let raw_full_lower = cleaned.to_ascii_lowercase();
            let matched = core_links
                .iter()
                .filter(|l| {
                    let norm_t = normalize_text(&l.title);
                    (!norm_t.is_empty() && norm_full.contains(&norm_t))
                        || raw_full_lower.contains(&l.raw_url.to_ascii_lowercase())
                })
                .count();
            if matched == 0 {
                full_warnings += 1;
                findings.push(Finding {
                    code: "LLMS_FULL_INCONSISTENT".to_string(),
                    severity: Severity::Warning,
                    category: RuleCategory::LlmsTxt,
                    page_url: loaded_full.source_url.clone(),
                    schema_type: None,
                    json_path: None,
                    message: format!(
                        "Nessuna delle {} risorse principali di /llms.txt risulta presente (per titolo o URL) in /llms-full.txt.",
                        core_links.len()
                    ),
                    expected: Some("Contenuti delle pagine principali di /llms.txt inclusi in /llms-full.txt".to_string()),
                    found: Some(format!("0/{} corrispondenze", core_links.len())),
                    hint: Some(
                        "Assicurati che /llms-full.txt venga generato dalle stesse pagine indicizzate in /llms.txt."
                            .to_string(),
                    ),
                });
            }
        }
    }

    full_audit.status_label = if full_warnings > 0 {
        format!("Da migliorare ({full_warnings} warn)")
    } else {
        "OK".to_string()
    };

    full_audit
}

/// Synchronizes `LlmsTxtAudit` counters and `status_label` with the final (filtered/overridden)
/// `site_findings` list.
pub fn sync_llms_txt_status(audit: &mut LlmsTxtAudit, site_findings: &[Finding]) {
    let mut errors = 0usize;
    let mut warnings = 0usize;
    let mut infos = 0usize;

    for f in site_findings {
        if f.category != RuleCategory::LlmsTxt {
            continue;
        }
        match f.severity {
            Severity::Error => errors += 1,
            Severity::Warning => warnings += 1,
            Severity::Info => infos += 1,
        }
    }

    audit.errors = errors;
    audit.warnings = warnings;
    audit.infos = infos;

    if !audit.present {
        if audit.status_label.is_empty() {
            audit.status_label = "Assente".to_string();
        }
        return;
    }

    if audit.status_label == "Errore (risposta HTML)" || audit.status_label == "Vuoto" {
        return;
    }

    audit.status_label = if errors > 0 {
        format!("Con errori ({errors} err, {warnings} warn)")
    } else if warnings > 0 {
        format!("Da migliorare ({warnings} warn)")
    } else {
        "OK".to_string()
    };
}

fn check_format_rules(
    config: &AuditConfig,
    source_url: &str,
    parsed: &ParsedLlmsTxt,
    findings: &mut Vec<Finding>,
) {
    if parsed.bytes > config.llms_txt.max_bytes {
        findings.push(Finding {
            code: "LLMS_TXT_TOO_LARGE".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::LlmsTxt,
            page_url: source_url.to_string(),
            schema_type: None,
            json_path: None,
            message: format!(
                "Il file /llms.txt supera la dimensione consigliata ({} byte, ~{} token stimati; limite {} byte).",
                parsed.bytes, parsed.estimated_tokens, config.llms_txt.max_bytes
            ),
            expected: Some(format!("<= {} byte", config.llms_txt.max_bytes)),
            found: Some(format!("{} byte (~{} token)", parsed.bytes, parsed.estimated_tokens)),
            hint: Some(
                "Mantieni /llms.txt come indice compatto e curato; sposta contenuti estesi nelle pagine collegate o in /llms-full.txt."
                    .to_string(),
            ),
        });
    }

    if parsed.h1.is_none() {
        findings.push(Finding {
            code: "LLMS_TXT_MISSING_H1".to_string(),
            severity: Severity::Error,
            category: RuleCategory::LlmsTxt,
            page_url: source_url.to_string(),
            schema_type: None,
            json_path: Some("llms.txt:L1".to_string()),
            message: "Manca l'intestazione obbligatoria `# Titolo` (H1) in /llms.txt.".to_string(),
            expected: Some("# Nome del sito o progetto".to_string()),
            found: Some("nessun titolo # H1".to_string()),
            hint: Some(
                "La specifica llmstxt.org richiede un titolo `# Nome` come prima riga del file."
                    .to_string(),
            ),
        });
    } else {
        if parsed.content_before_h1 {
            findings.push(Finding {
                code: "LLMS_TXT_SYNTAX".to_string(),
                severity: Severity::Warning,
                category: RuleCategory::LlmsTxt,
                page_url: source_url.to_string(),
                schema_type: None,
                json_path: parsed.h1_line.map(|l| format!("llms.txt:L{l}")),
                message: "È presente testo prima del titolo `# H1` in /llms.txt.".to_string(),
                expected: Some("# H1 come prima riga non vuota".to_string()),
                found: parsed.h1_line.map(|l| format!("H1 alla riga {l}")),
                hint: Some("Sposta l'intestazione `# H1` all'inizio del file.".to_string()),
            });
        }
        for &extra_line in &parsed.extra_h1_lines {
            findings.push(Finding {
                code: "LLMS_TXT_MISSING_H1".to_string(),
                severity: Severity::Warning,
                category: RuleCategory::LlmsTxt,
                page_url: source_url.to_string(),
                schema_type: None,
                json_path: Some(format!("llms.txt:L{extra_line}")),
                message: format!(
                    "Trovata un'intestazione `# H1` duplicata alla riga {extra_line} di /llms.txt."
                ),
                expected: Some("Un solo titolo `# H1` in apertura; usa `##` per le sezioni".to_string()),
                found: Some(format!("H1 aggiuntivo alla riga {extra_line}")),
                hint: Some("Usa `##` (H2) per suddividere le sezioni di /llms.txt.".to_string()),
            });
        }
    }

    if parsed.summary.is_none() {
        findings.push(Finding {
            code: "LLMS_TXT_MISSING_SUMMARY".to_string(),
            severity: Severity::Info,
            category: RuleCategory::LlmsTxt,
            page_url: source_url.to_string(),
            schema_type: None,
            json_path: parsed.h1_line.map(|l| format!("llms.txt:L{}", l + 1)),
            message: "Manca la sintesi in blockquote (`> ...`) subito dopo il titolo H1 in /llms.txt."
                .to_string(),
            expected: Some("> Breve descrizione del sito/progetto".to_string()),
            found: Some("nessuna blockquote di sintesi".to_string()),
            hint: Some(
                "Aggiungi 1–2 frasi con `> ...` subito sotto `# H1` per dare contesto immediato agli LLM."
                    .to_string(),
            ),
        });
    }

    for issue in &parsed.syntax_issues {
        findings.push(Finding {
            code: "LLMS_TXT_SYNTAX".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::LlmsTxt,
            page_url: source_url.to_string(),
            schema_type: None,
            json_path: Some(format!("llms.txt:L{}", issue.line)),
            message: issue.message.clone(),
            expected: issue.expected.clone(),
            found: issue.found.clone(),
            hint: issue.hint.clone(),
        });
    }

    for section in &parsed.sections {
        if section.link_count == 0 {
            findings.push(Finding {
                code: "LLMS_TXT_SYNTAX".to_string(),
                severity: Severity::Warning,
                category: RuleCategory::LlmsTxt,
                page_url: source_url.to_string(),
                schema_type: None,
                json_path: Some(format!("llms.txt:L{}", section.line)),
                message: format!(
                    "La sezione `## {}` in /llms.txt non contiene alcun link Markdown.",
                    section.title
                ),
                expected: Some("Almeno una voce `- [Titolo](url): descrizione`".to_string()),
                found: Some("0 link nella sezione".to_string()),
                hint: Some(
                    "Aggiungi i link pertinenti alla sezione o rimuovi le intestazioni `##` vuote."
                        .to_string(),
                ),
            });
        }
    }

    if parsed.links.is_empty() && parsed.sections.is_empty() {
        findings.push(Finding {
            code: "LLMS_TXT_SYNTAX".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::LlmsTxt,
            page_url: source_url.to_string(),
            schema_type: None,
            json_path: None,
            message: "Il file /llms.txt non contiene sezioni `##` né link Markdown alle pagine del sito."
                .to_string(),
            expected: Some("Una o più sezioni `##` con voci `- [Titolo](url): descrizione`".to_string()),
            found: Some("0 sezioni, 0 link".to_string()),
            hint: Some(
                "Aggiungi sezioni `##` con i link alle pagine chiave del sito.".to_string(),
            ),
        });
    }
}

fn check_site_identity(
    source_url: &str,
    parsed: &ParsedLlmsTxt,
    extracted_pages: &[(PageDocument, ExtractedPage)],
    findings: &mut Vec<Finding>,
) {
    let Some(h1) = parsed.h1.as_deref() else {
        return;
    };
    if normalize_text(h1).is_empty() {
        return;
    }

    let mut candidates: Vec<String> = Vec::new();
    for (page, extracted) in extracted_pages {
        if extracted.facts.is_noindex || extracted.facts.is_meta_refresh_redirect {
            continue;
        }
        if let Some(site_name) = &extracted.facts.og_site_name {
            push_unique_str(&mut candidates, site_name);
        }
        for node in &extracted.jsonld.nodes {
            if node_has_any_type(node, &["WebSite"]) || is_org_or_local_business_node(node) {
                for key in ["name", "alternateName", "legalName"] {
                    if let Some(val) = prop_str(&node.raw, key) {
                        push_unique_str(&mut candidates, val);
                    }
                }
            }
        }
        if is_homepage_path(&page.path) {
            if let Some(t) = &extracted.facts.title {
                push_unique_str(&mut candidates, t);
            }
            if let Some(t) = &extracted.facts.og_title {
                push_unique_str(&mut candidates, t);
            }
            for heading in &extracted.facts.h1 {
                push_unique_str(&mut candidates, heading);
            }
        }
    }

    if candidates.is_empty() {
        return;
    }

    let best_overlap = candidates
        .iter()
        .map(|cand| {
            token_overlap_ratio(h1, cand).max(token_overlap_ratio(cand, h1))
        })
        .fold(0.0_f64, f64::max);

    if best_overlap < 0.4 {
        let expected_sample = candidates.iter().take(3).cloned().collect::<Vec<_>>().join(" | ");
        findings.push(Finding {
            code: "LLMS_IDENTITY_MISMATCH".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::LlmsTxt,
            page_url: source_url.to_string(),
            schema_type: None,
            json_path: parsed.h1_line.map(|l| format!("llms.txt:L{l}")),
            message: format!(
                "Il titolo `# {h1}` di /llms.txt non corrisponde al nome del sito rilevato in HTML/JSON-LD."
            ),
            expected: Some(expected_sample),
            found: Some(h1.to_string()),
            hint: Some(
                "Allinea `# H1` di /llms.txt con `Organization.name`, `WebSite.name`, `og:site_name` o il titolo della homepage."
                    .to_string(),
            ),
        });
    }
}

#[allow(clippy::too_many_arguments)]
async fn check_links(
    config: &AuditConfig,
    source_url: &str,
    parsed: &ParsedLlmsTxt,
    extracted_pages: &[(PageDocument, ExtractedPage)],
    page_index: &PageIndex,
    origin_url: Option<&Url>,
    audit: &mut LlmsTxtAudit,
    findings: &mut Vec<Finding>,
) -> BTreeSet<usize> {
    let base_is_staging = origin_url
        .and_then(|u| u.host_str())
        .map(cross_page::is_staging_host)
        .unwrap_or(false);

    struct ResolvedEntry<'a> {
        link: &'a LlmsTxtLink,
        resolved_url: Option<Url>,
        resolved_display: Option<String>,
        dedup_key: Option<String>,
        is_external: bool,
        is_markdown: bool,
        is_invalid: bool,
        is_duplicate: bool,
        matched_page_idx: Option<usize>,
        sibling_html_idx: Option<usize>,
    }

    let mut seen_keys: BTreeSet<String> = BTreeSet::new();
    let mut entries: Vec<ResolvedEntry<'_>> = Vec::with_capacity(parsed.links.len());

    for link in &parsed.links {
        let (resolved_url, resolved_display, is_invalid) = resolve_link_url(&link.raw_url, origin_url);
        if is_invalid {
            findings.push(Finding {
                code: "LLMS_TXT_SYNTAX".to_string(),
                severity: Severity::Warning,
                category: RuleCategory::LlmsTxt,
                page_url: source_url.to_string(),
                schema_type: None,
                json_path: Some(format!("llms.txt:L{}", link.line)),
                message: format!(
                    "URL non valido o schema non supportato nel link `[{}]({})`.",
                    link.title, link.raw_url
                ),
                expected: Some("URL assoluto http(s):// o percorso relativo valido".to_string()),
                found: Some(link.raw_url.clone()),
                hint: Some("Usa un URL HTTP/HTTPS valido oppure un percorso relativo del sito.".to_string()),
            });
            entries.push(ResolvedEntry {
                link,
                resolved_url: None,
                resolved_display: None,
                dedup_key: None,
                is_external: false,
                is_markdown: false,
                is_invalid: true,
                is_duplicate: false,
                matched_page_idx: None,
                sibling_html_idx: None,
            });
            continue;
        }

        let is_external = match (&resolved_url, origin_url) {
            (Some(u), Some(origin)) => !url_utils::is_same_site(origin, u),
            _ => false,
        };

        // Staging/foreign dev domain check
        if let Some(u) = &resolved_url
            && let Some(host) = u.host_str()
            && !base_is_staging
            && cross_page::is_staging_host(host)
        {
            findings.push(Finding {
                code: "LLMS_LINK_FOREIGN_DOMAIN".to_string(),
                severity: Severity::Error,
                category: RuleCategory::LlmsTxt,
                page_url: source_url.to_string(),
                schema_type: None,
                json_path: Some(format!("llms.txt:L{}", link.line)),
                message: format!(
                    "Il link `[{}]` in /llms.txt punta a un dominio di staging/sviluppo ('{host}').",
                    link.title
                ),
                expected: origin_url.and_then(|o| o.host_str()).map(str::to_string),
                found: Some(u.to_string()),
                hint: Some(
                    "Sostituisci gli URL di staging o localhost con il dominio pubblico canonico del sito."
                        .to_string(),
                ),
            });
        }

        let path_for_check = resolved_url
            .as_ref()
            .map(|u| u.path().to_string())
            .or_else(|| resolved_display.clone())
            .unwrap_or_default();
        let is_markdown = is_markdown_path(&path_for_check);

        let dedup_key = resolved_url
            .as_ref()
            .map(|u| url_utils::normalize_url(u).to_string())
            .or_else(|| {
                resolved_display
                    .as_deref()
                    .map(canonical_path_key)
            });

        let is_duplicate = dedup_key
            .as_ref()
            .is_some_and(|k| !seen_keys.insert(k.clone()));

        if is_duplicate {
            findings.push(Finding {
                code: "LLMS_LINK_DUPLICATE".to_string(),
                severity: Severity::Info,
                category: RuleCategory::LlmsTxt,
                page_url: source_url.to_string(),
                schema_type: None,
                json_path: Some(format!("llms.txt:L{}", link.line)),
                message: format!(
                    "URL duplicato in /llms.txt alla riga {}: `{}`.",
                    link.line,
                    resolved_display.as_deref().unwrap_or(&link.raw_url)
                ),
                expected: Some("Ogni risorsa elencata una sola volta".to_string()),
                found: Some(link.raw_url.clone()),
                hint: Some("Rimuovi le voci duplicate per risparmiare token di contesto.".to_string()),
            });
        }

        let matched_page_idx = if !is_external && !is_markdown {
            page_index.lookup(&path_for_check)
        } else {
            None
        };

        let sibling_html_idx = if !is_external && is_markdown {
            sibling_html_path_from_md(&path_for_check)
                .and_then(|p| page_index.lookup(&p))
        } else {
            None
        };

        entries.push(ResolvedEntry {
            link,
            resolved_url,
            resolved_display,
            dedup_key,
            is_external,
            is_markdown,
            is_invalid: false,
            is_duplicate,
            matched_page_idx,
            sibling_html_idx,
        });
    }

    // Collect URLs requiring offline disk or online HTTP verification
    let mut to_probe: BTreeMap<String, (Option<Url>, String, bool)> = BTreeMap::new();
    for e in &entries {
        if e.is_invalid || e.is_duplicate || e.matched_page_idx.is_some() {
            continue;
        }
        if e.is_external && !config.llms_txt.check_external_links {
            continue;
        }
        if let Some(key) = &e.dedup_key {
            let display = e
                .resolved_display
                .clone()
                .unwrap_or_else(|| e.link.raw_url.clone());
            to_probe
                .entry(key.clone())
                .or_insert((e.resolved_url.clone(), display, e.is_markdown));
        }
    }

    let probe_results: HashMap<String, ProbeOutcome> = match &config.input {
        AuditInput::OfflineDir { dir, .. } => probe_offline_links(dir, &to_probe).await,
        _ => probe_online_links(config, &to_probe).await,
    };

    let mut covered_pages: BTreeSet<usize> = BTreeSet::new();

    for e in entries {
        audit.links_total += 1;
        if e.is_external {
            audit.links_external += 1;
        } else {
            audit.links_internal += 1;
        }

        if e.is_invalid {
            audit.links_broken += 1;
            audit.links.push(LlmsTxtLinkAudit {
                line: e.link.line,
                section: e.link.section.clone(),
                is_optional: e.link.is_optional,
                title: e.link.title.clone(),
                raw_url: e.link.raw_url.clone(),
                resolved_url: None,
                description: e.link.description.clone(),
                is_external: false,
                is_markdown: false,
                http_status: None,
                status: LlmsTxtLinkStatus::Invalid,
                note: Some("URL malformato".to_string()),
            });
            continue;
        }

        if e.is_duplicate {
            audit.links.push(LlmsTxtLinkAudit {
                line: e.link.line,
                section: e.link.section.clone(),
                is_optional: e.link.is_optional,
                title: e.link.title.clone(),
                raw_url: e.link.raw_url.clone(),
                resolved_url: e.resolved_display,
                description: e.link.description.clone(),
                is_external: e.is_external,
                is_markdown: e.is_markdown,
                http_status: None,
                status: LlmsTxtLinkStatus::Duplicate,
                note: Some("URL duplicato".to_string()),
            });
            continue;
        }

        // Description presence check (for valid, non-duplicate links)
        if e.link.description.is_none() {
            findings.push(Finding {
                code: "LLMS_LINK_DESC_MISSING".to_string(),
                severity: Severity::Info,
                category: RuleCategory::LlmsTxt,
                page_url: source_url.to_string(),
                schema_type: None,
                json_path: Some(format!("llms.txt:L{}", e.link.line)),
                message: format!(
                    "Il link `[{}]` in /llms.txt non include una breve descrizione dopo l'URL.",
                    e.link.title
                ),
                expected: Some("- [Titolo](url): breve descrizione del contenuto".to_string()),
                found: Some(format!("[{}]({})", e.link.title, e.link.raw_url)),
                hint: Some(
                    "Aggiungi `: breve descrizione` dopo il link per aiutare gli LLM a scegliere quali pagine leggere."
                        .to_string(),
                ),
            });
        }

        // Case 1: External link not probed
        if e.is_external && !config.llms_txt.check_external_links {
            audit.links.push(LlmsTxtLinkAudit {
                line: e.link.line,
                section: e.link.section.clone(),
                is_optional: e.link.is_optional,
                title: e.link.title.clone(),
                raw_url: e.link.raw_url.clone(),
                resolved_url: e.resolved_display,
                description: e.link.description.clone(),
                is_external: true,
                is_markdown: e.is_markdown,
                http_status: None,
                status: LlmsTxtLinkStatus::External,
                note: Some("Link esterno (non sondato)".to_string()),
            });
            continue;
        }

        // Case 2: Matched directly to an audited HTML page
        if let Some(page_idx) = e.matched_page_idx {
            let (page, extracted) = &extracted_pages[page_idx];
            if !extracted.facts.is_noindex && !extracted.facts.is_meta_refresh_redirect {
                covered_pages.insert(page_idx);
            }

            let mut link_status = LlmsTxtLinkStatus::Ok;
            let mut note: Option<String> = None;

            if extracted.facts.is_noindex || extracted.facts.is_meta_refresh_redirect {
                link_status = LlmsTxtLinkStatus::Noindex;
                let reason = if extracted.facts.is_meta_refresh_redirect {
                    "meta-refresh redirect"
                } else {
                    "noindex"
                };
                note = Some(format!("Pagina {reason}"));
                findings.push(Finding {
                    code: "LLMS_LINK_NOINDEX".to_string(),
                    severity: Severity::Warning,
                    category: RuleCategory::LlmsTxt,
                    page_url: source_url.to_string(),
                    schema_type: None,
                    json_path: Some(format!("llms.txt:L{}", e.link.line)),
                    message: format!(
                        "Il link `[{}]` in /llms.txt punta a una pagina marcata `{reason}` ({}).",
                        e.link.title, page.url
                    ),
                    expected: Some("Pagina indicizzabile senza redirect meta-refresh".to_string()),
                    found: Some(page.url.clone()),
                    hint: Some(
                        "Rimuovi le pagine noindex/redirect da /llms.txt o sostituiscile con l'URL finale."
                            .to_string(),
                    ),
                });
            } else {
                // Canonical coherence check
                if let Some(canon_issue) = check_link_canonical(
                    e.link,
                    e.resolved_url.as_ref(),
                    e.resolved_display.as_deref(),
                    page,
                    extracted,
                    origin_url,
                ) {
                    link_status = LlmsTxtLinkStatus::NonCanonical;
                    note = Some("URL diverso dal canonical".to_string());
                    findings.push(Finding {
                        code: "LLMS_LINK_NON_CANONICAL".to_string(),
                        severity: Severity::Warning,
                        category: RuleCategory::LlmsTxt,
                        page_url: source_url.to_string(),
                        schema_type: None,
                        json_path: Some(format!("llms.txt:L{}", e.link.line)),
                        message: format!(
                            "Il link `[{}]` in /llms.txt non coincide con il `<link rel=\"canonical\">` della pagina.",
                            e.link.title
                        ),
                        expected: Some(canon_issue.expected),
                        found: Some(canon_issue.found),
                        hint: Some(
                            "Aggiorna l'URL in /llms.txt usando l'URL canonico della pagina."
                                .to_string(),
                        ),
                    });
                }

                // Title & description coherence against HTML + JSON-LD
                check_link_title_coherence(source_url, e.link, page, extracted, findings);
                check_link_desc_coherence(source_url, e.link, extracted, findings);
            }

            audit.links.push(LlmsTxtLinkAudit {
                line: e.link.line,
                section: e.link.section.clone(),
                is_optional: e.link.is_optional,
                title: e.link.title.clone(),
                raw_url: e.link.raw_url.clone(),
                resolved_url: e.resolved_display,
                description: e.link.description.clone(),
                is_external: e.is_external,
                is_markdown: e.is_markdown,
                http_status: page.http_status,
                status: link_status,
                note,
            });
            continue;
        }

        // Case 3: Probed via disk (`--dir`) or HTTP (online)
        let outcome = e
            .dedup_key
            .as_ref()
            .and_then(|k| probe_results.get(k));

        match outcome {
            Some(ProbeOutcome::Broken {
                http_status,
                reason,
            }) => {
                audit.links_broken += 1;
                findings.push(Finding {
                    code: "LLMS_LINK_BROKEN".to_string(),
                    severity: Severity::Error,
                    category: RuleCategory::LlmsTxt,
                    page_url: source_url.to_string(),
                    schema_type: None,
                    json_path: Some(format!("llms.txt:L{}", e.link.line)),
                    message: format!(
                        "Il link `[{}]` in /llms.txt non è raggiungibile o non esiste ({reason}).",
                        e.link.title
                    ),
                    expected: Some("Risorsa esistente (HTTP 2xx o file locale presente)".to_string()),
                    found: Some(
                        e.resolved_display
                            .clone()
                            .unwrap_or_else(|| e.link.raw_url.clone()),
                    ),
                    hint: Some(
                        "Correggi l'URL rotto o rimuovi la voce obsoleta da /llms.txt.".to_string(),
                    ),
                });
                audit.links.push(LlmsTxtLinkAudit {
                    line: e.link.line,
                    section: e.link.section.clone(),
                    is_optional: e.link.is_optional,
                    title: e.link.title.clone(),
                    raw_url: e.link.raw_url.clone(),
                    resolved_url: e.resolved_display,
                    description: e.link.description.clone(),
                    is_external: e.is_external,
                    is_markdown: e.is_markdown,
                    http_status: *http_status,
                    status: LlmsTxtLinkStatus::Broken,
                    note: Some(reason.clone()),
                });
            }
            Some(ProbeOutcome::Ok {
                http_status,
                md_content,
                md_content_type,
            }) => {
                let mut note: Option<String> = None;
                let mut link_status = if e.is_external {
                    LlmsTxtLinkStatus::External
                } else {
                    LlmsTxtLinkStatus::Ok
                };

                if e.is_markdown {
                    if let Some(sibling_idx) = e.sibling_html_idx {
                        let (_, sibling_ex) = &extracted_pages[sibling_idx];
                        if !sibling_ex.facts.is_noindex
                            && !sibling_ex.facts.is_meta_refresh_redirect
                        {
                            covered_pages.insert(sibling_idx);
                        }
                    }

                    if let Some(body) = md_content {
                        let md_problem = check_markdown_version(
                            source_url,
                            e.link,
                            body,
                            md_content_type.as_deref(),
                            e.sibling_html_idx.map(|i| &extracted_pages[i]),
                            findings,
                        );
                        if let Some(problem) = md_problem {
                            note = Some(problem);
                            if link_status == LlmsTxtLinkStatus::Ok {
                                link_status = LlmsTxtLinkStatus::Broken;
                                audit.links_broken += 1;
                            }
                        }
                    }
                }

                audit.links.push(LlmsTxtLinkAudit {
                    line: e.link.line,
                    section: e.link.section.clone(),
                    is_optional: e.link.is_optional,
                    title: e.link.title.clone(),
                    raw_url: e.link.raw_url.clone(),
                    resolved_url: e.resolved_display,
                    description: e.link.description.clone(),
                    is_external: e.is_external,
                    is_markdown: e.is_markdown,
                    http_status: *http_status,
                    status: link_status,
                    note,
                });
            }
            None => {
                audit.links.push(LlmsTxtLinkAudit {
                    line: e.link.line,
                    section: e.link.section.clone(),
                    is_optional: e.link.is_optional,
                    title: e.link.title.clone(),
                    raw_url: e.link.raw_url.clone(),
                    resolved_url: e.resolved_display,
                    description: e.link.description.clone(),
                    is_external: e.is_external,
                    is_markdown: e.is_markdown,
                    http_status: None,
                    status: if e.is_external {
                        LlmsTxtLinkStatus::External
                    } else {
                        LlmsTxtLinkStatus::Ok
                    },
                    note: None,
                });
            }
        }
    }

    covered_pages
}

struct CanonicalMismatch {
    expected: String,
    found: String,
}

fn check_link_canonical(
    link: &LlmsTxtLink,
    resolved_url: Option<&Url>,
    resolved_display: Option<&str>,
    page: &PageDocument,
    extracted: &ExtractedPage,
    origin_url: Option<&Url>,
) -> Option<CanonicalMismatch> {
    let canonical_raw = extracted.facts.canonical.as_deref()?;
    let canonical_url = match Url::parse(canonical_raw) {
        Ok(u) => u,
        Err(_) => origin_url?.join(canonical_raw).ok()?,
    };

    let declared_url = match resolved_url {
        Some(u) => u.clone(),
        None => origin_url?.join(resolved_display.unwrap_or(&link.raw_url)).ok()?,
    };

    let same_host = url_utils::is_same_site(&canonical_url, &declared_url);
    let canon_path = canonical_path_key(canonical_url.path());
    let decl_path = canonical_path_key(declared_url.path());

    if !same_host || canon_path != decl_path {
        Some(CanonicalMismatch {
            expected: canonical_url.to_string(),
            found: resolved_display
                .unwrap_or(&page.url)
                .to_string(),
        })
    } else {
        None
    }
}

fn check_link_title_coherence(
    source_url: &str,
    link: &LlmsTxtLink,
    page: &PageDocument,
    extracted: &ExtractedPage,
    findings: &mut Vec<Finding>,
) {
    let norm_link_title = normalize_text(&link.title);
    if norm_link_title.len() < 3 {
        return;
    }

    if is_homepage_path(&page.path)
        && HOME_GENERIC_LABELS.iter().any(|l| *l == norm_link_title)
    {
        return;
    }

    let mut candidates: Vec<String> = Vec::new();
    for h1 in &extracted.facts.h1 {
        push_unique_str(&mut candidates, h1);
    }
    if let Some(title) = &extracted.facts.title {
        push_unique_str(&mut candidates, title);
        // Also strip common trailing brand suffixes (`Page | Brand`, `Page - Brand`, `Page — Brand`)
        for sep in [" | ", " — ", " – ", " - "] {
            if let Some((head, _)) = title.split_once(sep) {
                push_unique_str(&mut candidates, head);
            }
        }
    }
    if let Some(og_title) = &extracted.facts.og_title {
        push_unique_str(&mut candidates, og_title);
    }
    for node in &extracted.jsonld.nodes {
        if node_has_any_type(node, TITLE_NODE_TYPES) {
            for key in ["headline", "name"] {
                if let Some(val) = prop_str(&node.raw, key) {
                    push_unique_str(&mut candidates, val);
                }
            }
        }
    }

    if candidates.is_empty() {
        return;
    }

    let best_overlap = candidates
        .iter()
        .map(|cand| {
            token_overlap_ratio(&link.title, cand).max(token_overlap_ratio(cand, &link.title))
        })
        .fold(0.0_f64, f64::max);

    if best_overlap < 0.4 {
        let primary_expected = candidates[0].clone();
        findings.push(Finding {
            code: "LLMS_LINK_TITLE_MISMATCH".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::LlmsTxt,
            page_url: source_url.to_string(),
            schema_type: None,
            json_path: Some(format!("llms.txt:L{}", link.line)),
            message: format!(
                "Il titolo `[{}]` in /llms.txt non corrisponde al titolo/H1/JSON-LD della pagina {}.",
                link.title, page.url
            ),
            expected: Some(primary_expected),
            found: Some(link.title.clone()),
            hint: Some(
                "Allinea il testo del link in /llms.txt con l'<h1>, il <title> o l'headline JSON-LD della pagina."
                    .to_string(),
            ),
        });
    }
}

fn check_link_desc_coherence(
    source_url: &str,
    link: &LlmsTxtLink,
    extracted: &ExtractedPage,
    findings: &mut Vec<Finding>,
) {
    let Some(desc) = link.description.as_deref() else {
        return;
    };
    let norm_desc = normalize_text(desc);
    let sig_tokens = norm_desc
        .split_whitespace()
        .filter(|t| t.chars().count() >= 3)
        .count();
    if sig_tokens < 4 {
        return;
    }

    let mut haystacks: Vec<&str> = Vec::new();
    if let Some(md) = extracted.facts.meta_description.as_deref() {
        haystacks.push(md);
    }
    if let Some(ogd) = extracted.facts.og_description.as_deref() {
        haystacks.push(ogd);
    }
    if !extracted.facts.visible_text.is_empty() {
        haystacks.push(&extracted.facts.visible_text);
    }
    let jsonld_descs: Vec<String> = extracted
        .jsonld
        .nodes
        .iter()
        .filter_map(|n| prop_str(&n.raw, "description").map(str::to_string))
        .collect();
    for d in &jsonld_descs {
        haystacks.push(d.as_str());
    }

    if haystacks.is_empty() {
        return;
    }

    let best_overlap = haystacks
        .iter()
        .map(|h| token_overlap_ratio(desc, h))
        .fold(0.0_f64, f64::max);

    if best_overlap < 0.25 {
        findings.push(Finding {
            code: "LLMS_LINK_DESC_MISMATCH".to_string(),
            severity: Severity::Info,
            category: RuleCategory::LlmsTxt,
            page_url: source_url.to_string(),
            schema_type: None,
            json_path: Some(format!("llms.txt:L{}", link.line)),
            message: format!(
                "La descrizione del link `[{}]` in /llms.txt ha bassa sovrapposizione con meta description, JSON-LD e testo visibile della pagina.",
                link.title
            ),
            expected: extracted
                .facts
                .meta_description
                .clone()
                .or_else(|| jsonld_descs.into_iter().next()),
            found: Some(desc.to_string()),
            hint: Some(
                "Verifica che la descrizione accanto al link in /llms.txt rifletta il contenuto reale e aggiornato della pagina."
                    .to_string(),
            ),
        });
    }
}

/// Validates a linked `.md` resource for non-empty Markdown content and title parity with
/// its sibling HTML page (if audited). Returns `Some(reason)` when the `.md` file itself is broken.
fn check_markdown_version(
    source_url: &str,
    link: &LlmsTxtLink,
    body: &str,
    content_type: Option<&str>,
    sibling_html: Option<&(PageDocument, ExtractedPage)>,
    findings: &mut Vec<Finding>,
) -> Option<String> {
    if looks_like_html(content_type, body) {
        findings.push(Finding {
            code: "LLMS_MD_VERSION_BROKEN".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::LlmsTxt,
            page_url: source_url.to_string(),
            schema_type: None,
            json_path: Some(format!("llms.txt:L{}", link.line)),
            message: format!(
                "La risorsa Markdown `{}` collegata in /llms.txt restituisce HTML invece di Markdown.",
                link.raw_url
            ),
            expected: Some("Contenuto Markdown testuale (text/markdown o text/plain)".to_string()),
            found: content_type
                .map(str::to_string)
                .or_else(|| Some("markup HTML".to_string())),
            hint: Some(
                "Verifica che il server esponga il file `.md` reale senza fallback HTML."
                    .to_string(),
            ),
        });
        return Some("Risorsa .md restituisce HTML".to_string());
    }

    if body.trim().is_empty() {
        findings.push(Finding {
            code: "LLMS_MD_VERSION_BROKEN".to_string(),
            severity: Severity::Warning,
            category: RuleCategory::LlmsTxt,
            page_url: source_url.to_string(),
            schema_type: None,
            json_path: Some(format!("llms.txt:L{}", link.line)),
            message: format!(
                "La risorsa Markdown `{}` collegata in /llms.txt è vuota.",
                link.raw_url
            ),
            expected: Some("Contenuto Markdown non vuoto".to_string()),
            found: Some("0 caratteri".to_string()),
            hint: Some("Rigenera il file `.md` con il contenuto della pagina corrispondente.".to_string()),
        });
        return Some("File .md vuoto".to_string());
    }

    // Optional parity check: compare first `# H1` of `.md` with sibling HTML page title/H1
    if let Some((sibling_page, sibling_ex)) = sibling_html
        && let Some(md_h1) = extract_first_markdown_h1(body)
    {
        let mut html_titles: Vec<String> = Vec::new();
        for h1 in &sibling_ex.facts.h1 {
            push_unique_str(&mut html_titles, h1);
        }
        if let Some(t) = &sibling_ex.facts.title {
            push_unique_str(&mut html_titles, t);
        }
        if !html_titles.is_empty() {
            let best = html_titles
                .iter()
                .map(|ht| token_overlap_ratio(&md_h1, ht).max(token_overlap_ratio(ht, &md_h1)))
                .fold(0.0_f64, f64::max);
            if best < 0.4 {
                findings.push(Finding {
                    code: "LLMS_MD_VERSION_BROKEN".to_string(),
                    severity: Severity::Warning,
                    category: RuleCategory::LlmsTxt,
                    page_url: source_url.to_string(),
                    schema_type: None,
                    json_path: Some(format!("llms.txt:L{}", link.line)),
                    message: format!(
                        "Il titolo `# {md_h1}` del file Markdown `{}` diverge dalla pagina HTML corrispondente ({}).",
                        link.raw_url, sibling_page.url
                    ),
                    expected: Some(html_titles[0].clone()),
                    found: Some(md_h1),
                    hint: Some(
                        "Mantieni sincronizzata la versione `.md` con il contenuto aggiornato della pagina HTML."
                            .to_string(),
                    ),
                });
            }
        }
    }

    None
}

fn check_coverage_gaps(
    source_url: &str,
    extracted_pages: &[(PageDocument, ExtractedPage)],
    covered_pages: &BTreeSet<usize>,
    findings: &mut Vec<Finding>,
) {
    // (priority_tier, url): 0 = homepage, 1 = key Schema.org entity, 2 = top-level section
    let mut missing_key: Vec<(u8, String)> = Vec::new();

    for (idx, (page, extracted)) in extracted_pages.iter().enumerate() {
        if extracted.facts.is_noindex || extracted.facts.is_meta_refresh_redirect {
            continue;
        }
        if covered_pages.contains(&idx) {
            continue;
        }

        let is_home = is_homepage_path(&page.path);
        let has_key_schema = extracted
            .jsonld
            .nodes
            .iter()
            .any(|n| node_has_any_type(n, KEY_COVERAGE_TYPES));
        let is_top_level = path_depth(&page.path) == 1;

        if is_home {
            missing_key.push((0, page.url.clone()));
        } else if has_key_schema {
            missing_key.push((1, page.url.clone()));
        } else if is_top_level {
            missing_key.push((2, page.url.clone()));
        }
    }

    if missing_key.is_empty() {
        return;
    }

    missing_key.sort();
    let total_missing = missing_key.len();
    let sample: Vec<String> = missing_key.into_iter().take(6).map(|(_, u)| u).collect();
    let sample_str = if total_missing > sample.len() {
        format!(
            "{} (+{} altre)",
            sample.join(", "),
            total_missing - sample.len()
        )
    } else {
        sample.join(", ")
    };

    findings.push(Finding {
        code: "LLMS_COVERAGE_GAP".to_string(),
        severity: Severity::Info,
        category: RuleCategory::LlmsTxt,
        page_url: source_url.to_string(),
        schema_type: None,
        json_path: None,
        message: format!(
            "{total_missing} pagine strutturali chiave del sito non sono elencate in /llms.txt."
        ),
        expected: Some("Inclusione della homepage e delle sezioni/entità principali".to_string()),
        found: Some(sample_str),
        hint: Some(
            "Valuta di aggiungere le pagine chiave mancanti (es. servizi, prodotti, contatti, FAQ) nelle sezioni `##` di /llms.txt."
                .to_string(),
        ),
    });
}

async fn probe_offline_links(
    dir: &Path,
    to_probe: &BTreeMap<String, (Option<Url>, String, bool)>,
) -> HashMap<String, ProbeOutcome> {
    let mut results = HashMap::new();

    for (key, (parsed_url, display, is_markdown)) in to_probe {
        let raw_path = parsed_url
            .as_ref()
            .map(|u| u.path())
            .unwrap_or(display.as_str());

        if let Some(found_file) = resolve_local_target_file(dir, raw_path) {
            if *is_markdown {
                match tokio::fs::read_to_string(&found_file).await {
                    Ok(content) => {
                        results.insert(
                            key.clone(),
                            ProbeOutcome::Ok {
                                http_status: None,
                                md_content: Some(content),
                                md_content_type: Some("text/markdown".to_string()),
                            },
                        );
                    }
                    Err(err) => {
                        results.insert(
                            key.clone(),
                            ProbeOutcome::Broken {
                                http_status: None,
                                reason: format!("errore lettura {}: {err}", found_file.display()),
                            },
                        );
                    }
                }
            } else {
                results.insert(
                    key.clone(),
                    ProbeOutcome::Ok {
                        http_status: None,
                        md_content: None,
                        md_content_type: None,
                    },
                );
            }
        } else {
            results.insert(
                key.clone(),
                ProbeOutcome::Broken {
                    http_status: None,
                    reason: format!("file locale mancante per percorso '{raw_path}'"),
                },
            );
        }
    }

    results
}

async fn probe_online_links(
    config: &AuditConfig,
    to_probe: &BTreeMap<String, (Option<Url>, String, bool)>,
) -> HashMap<String, ProbeOutcome> {
    let Ok(client) = Client::builder()
        .user_agent(&config.user_agent)
        .timeout(config.timeout)
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
    else {
        return HashMap::new();
    };

    let sem = Arc::new(Semaphore::new(config.concurrency.max(1)));
    let mut join_set = JoinSet::new();
    let mut results = HashMap::new();

    for (key, (parsed_url, _display, is_markdown)) in to_probe {
        let Some(url) = parsed_url.clone() else {
            continue;
        };
        let key = key.clone();
        let client = client.clone();
        let sem = Arc::clone(&sem);
        let delay = config.delay;
        let is_md = *is_markdown;

        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let outcome = probe_single_remote_link(&client, &url, is_md).await;
            (key, outcome)
        });
    }

    while let Some(joined) = join_set.join_next().await {
        if let Ok((key, outcome)) = joined {
            results.insert(key, outcome);
        }
    }

    results
}

async fn probe_single_remote_link(client: &Client, url: &Url, is_markdown: bool) -> ProbeOutcome {
    debug!(url = %url, is_markdown, "probing /llms.txt link");

    if is_markdown {
        match client.get(url.clone()).send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let ct = resp
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.trim().to_string());
                if resp.status().is_success() {
                    match resp.text().await {
                        Ok(body) => ProbeOutcome::Ok {
                            http_status: Some(status),
                            md_content: Some(body),
                            md_content_type: ct,
                        },
                        Err(err) => ProbeOutcome::Broken {
                            http_status: Some(status),
                            reason: err.to_string(),
                        },
                    }
                } else {
                    ProbeOutcome::Broken {
                        http_status: Some(status),
                        reason: format!("HTTP {status}"),
                    }
                }
            }
            Err(err) => ProbeOutcome::Broken {
                http_status: None,
                reason: err.to_string(),
            },
        }
    } else {
        match client.head(url.clone()).send().await {
            Ok(resp) if resp.status().is_success() => ProbeOutcome::Ok {
                http_status: Some(resp.status().as_u16()),
                md_content: None,
                md_content_type: None,
            },
            Ok(resp) if resp.status().as_u16() == 405 || resp.status().as_u16() == 403 => {
                match client
                    .get(url.clone())
                    .header(reqwest::header::RANGE, "bytes=0-0")
                    .send()
                    .await
                {
                    Ok(get_resp)
                        if get_resp.status().is_success()
                            || get_resp.status().as_u16() == 206 =>
                    {
                        ProbeOutcome::Ok {
                            http_status: Some(get_resp.status().as_u16()),
                            md_content: None,
                            md_content_type: None,
                        }
                    }
                    Ok(get_resp) => ProbeOutcome::Broken {
                        http_status: Some(get_resp.status().as_u16()),
                        reason: format!("HTTP {}", get_resp.status().as_u16()),
                    },
                    Err(err) => ProbeOutcome::Broken {
                        http_status: None,
                        reason: err.to_string(),
                    },
                }
            }
            Ok(resp) => ProbeOutcome::Broken {
                http_status: Some(resp.status().as_u16()),
                reason: format!("HTTP {}", resp.status().as_u16()),
            },
            Err(err) => ProbeOutcome::Broken {
                http_status: None,
                reason: err.to_string(),
            },
        }
    }
}

struct PageIndex {
    exact_paths: HashMap<String, usize>,
    canonical_paths: HashMap<String, usize>,
}

impl PageIndex {
    fn build(extracted_pages: &[(PageDocument, ExtractedPage)]) -> Self {
        let mut exact_paths = HashMap::new();
        let mut canonical_paths = HashMap::new();

        for (idx, (page, _)) in extracted_pages.iter().enumerate() {
            exact_paths.entry(page.path.clone()).or_insert(idx);
            let key = canonical_path_key(&page.path);
            canonical_paths.entry(key).or_insert(idx);
        }

        Self {
            exact_paths,
            canonical_paths,
        }
    }

    fn lookup(&self, path: &str) -> Option<usize> {
        let without_q = path.split(['?', '#']).next().unwrap_or(path);
        if let Some(&idx) = self.exact_paths.get(without_q) {
            return Some(idx);
        }
        let key = canonical_path_key(without_q);
        self.canonical_paths.get(&key).copied()
    }
}

fn resolve_origin_url(config: &AuditConfig, base_url: Option<&Url>) -> Option<Url> {
    if let Some(u) = base_url {
        return Some(u.clone());
    }
    match &config.input {
        AuditInput::SingleUrl(u)
        | AuditInput::OnlineCrawl { start_url: u, .. }
        | AuditInput::SitemapOnly(u) => Some(u.clone()),
        AuditInput::OfflineDir { base_url, .. } => base_url.clone(),
    }
}

/// Resolves a raw link URL against `origin_url`. Returns `(parsed_url, display_url, is_invalid)`.
fn resolve_link_url(raw: &str, origin_url: Option<&Url>) -> (Option<Url>, Option<String>, bool) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (None, None, true);
    }

    // Reject javascript:/mailto:/tel:/data: schemes cleanly
    if let Ok(parsed) = Url::parse(trimmed) {
        if matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some() {
            let display = parsed.to_string();
            return (Some(parsed), Some(display), false);
        }
        return (None, None, true);
    }

    // Relative path or URL
    if trimmed.contains("://") || trimmed.starts_with("mailto:") || trimmed.starts_with("javascript:") {
        return (None, None, true);
    }

    if let Some(origin) = origin_url {
        match origin.join(trimmed) {
            Ok(joined) if matches!(joined.scheme(), "http" | "https") => {
                let display = joined.to_string();
                (Some(joined), Some(display), false)
            }
            _ => (None, None, true),
        }
    } else {
        // Offline mode without `--base-url`: normalize root-relative path
        let clean = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
        let rel = if clean.starts_with('/') {
            clean.to_string()
        } else {
            format!("/{clean}")
        };
        (None, Some(rel), false)
    }
}

fn resolve_local_target_file(dir: &Path, raw_path: &str) -> Option<PathBuf> {
    let without_q = raw_path.split(['?', '#']).next().unwrap_or(raw_path);
    let decoded = without_q.replace("%20", " ");
    let trimmed = decoded.trim().trim_start_matches('/');

    // Guard against directory traversal outside `dir`
    if trimmed.split('/').any(|seg| seg == "..") {
        return None;
    }

    if trimmed.is_empty() {
        for index in ["index.html", "index.htm"] {
            let candidate = dir.join(index);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        return None;
    }

    let direct = dir.join(trimmed);
    if direct.is_file() {
        return Some(direct);
    }

    let no_slash = trimmed.trim_end_matches('/');
    let candidates = [
        dir.join(no_slash).join("index.html"),
        dir.join(no_slash).join("index.htm"),
        dir.join(format!("{no_slash}.html")),
        dir.join(format!("{no_slash}.htm")),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

fn canonical_path_key(path: &str) -> String {
    let clean = path.split(['?', '#']).next().unwrap_or(path).trim();
    let mut p = if clean.starts_with('/') {
        clean.to_string()
    } else {
        format!("/{clean}")
    };

    if p.ends_with("/index.html") {
        p.truncate(p.len() - "index.html".len());
    } else if p.ends_with("/index.htm") {
        p.truncate(p.len() - "index.htm".len());
    } else if let Some(stripped) = p.strip_suffix(".html") {
        p = stripped.to_string();
    } else if let Some(stripped) = p.strip_suffix(".htm") {
        p = stripped.to_string();
    }

    if p.len() > 1 {
        while p.ends_with('/') && p.len() > 1 {
            p.pop();
        }
    }

    if p.is_empty() { "/".to_string() } else { p }
}

fn is_homepage_path(path: &str) -> bool {
    canonical_path_key(path) == "/"
}

fn path_depth(path: &str) -> usize {
    let key = canonical_path_key(path);
    if key == "/" {
        0
    } else {
        key.trim_matches('/').split('/').filter(|s| !s.is_empty()).count()
    }
}

fn is_markdown_path(path: &str) -> bool {
    let clean = path.split(['?', '#']).next().unwrap_or(path).to_ascii_lowercase();
    clean.ends_with(".md") || clean.ends_with(".markdown")
}

fn sibling_html_path_from_md(path: &str) -> Option<String> {
    let clean = path.split(['?', '#']).next().unwrap_or(path);
    if let Some(base) = clean.strip_suffix(".html.md") {
        Some(format!("{base}.html"))
    } else if let Some(base) = clean.strip_suffix(".htm.md") {
        Some(format!("{base}.htm"))
    } else if let Some(base) = clean.strip_suffix(".md") {
        if base.ends_with("/index") {
            Some(format!("{}/", base.trim_end_matches("index")))
        } else {
            Some(base.to_string())
        }
    } else {
        None
    }
}

fn push_unique_str(vec: &mut Vec<String>, candidate: &str) {
    let trimmed = candidate.trim();
    if !trimmed.is_empty() && !vec.iter().any(|existing| existing == trimmed) {
        vec.push(trimmed.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{AuditConfig, AuditInput, FailOn, FixOptions, LlmsTxtOptions, OutputFormat};
    use crate::extract::extract_page;
    use crate::model::{PageDocument, PageOrigin};
    use std::collections::{HashMap, HashSet};
    use std::time::Duration;

    fn make_offline_config(dir: &Path, base_url: Option<&str>) -> AuditConfig {
        AuditConfig {
            input: AuditInput::OfflineDir {
                dir: dir.to_path_buf(),
                base_url: base_url.map(|u| Url::parse(u).unwrap()),
            },
            copy_to: None,
            output_report_dir: None,
            suggest_jsonld: false,
            suggest_dir: None,
            check_assets: false,
            llms_txt: LlmsTxtOptions {
                enabled: true,
                ..LlmsTxtOptions::default()
            },
            fix: FixOptions::default(),
            exclude_patterns: Vec::new(),
            max_pages: None,
            concurrency: 2,
            timeout: Duration::from_secs(5),
            delay: Duration::ZERO,
            user_agent: "schemacheck-test".to_string(),
            fail_on: FailOn::Never,
            ignore_rules: HashSet::new(),
            severity_overrides: HashMap::new(),
            output_format: OutputFormat::Text,
            quiet: true,
            verbose: false,
            show_progress: false,
            loaded_config_path: None,
        }
    }

    fn make_page(url: &str, path: &str, html: &str) -> (PageDocument, ExtractedPage) {
        let doc = PageDocument {
            url: url.to_string(),
            path: path.to_string(),
            local_file: None,
            http_status: Some(200),
            origin: PageOrigin::Offline,
            html: html.to_string(),
        };
        let extracted = extract_page(&doc);
        (doc, extracted)
    }

    #[tokio::test]
    async fn validates_clean_llms_txt_against_site_pages() {
        let dir = tempfile::TempDir::new().unwrap();
        let llms = r#"# Azienda Demo

> Soluzioni digitali e consulenza cloud per imprese italiane.

## Pagine principali

- [Home](https://esempio.it/): Pagina iniziale di Azienda Demo con soluzioni digitali
- [Servizi Cloud](https://esempio.it/servizi/): Consulenza cloud e migrazione infrastrutture per imprese
"#;
        std::fs::write(dir.path().join("llms.txt"), llms).unwrap();

        let home = make_page(
            "https://esempio.it/",
            "/",
            r#"<!doctype html><html lang="it"><head>
                <title>Azienda Demo</title>
                <meta name="description" content="Pagina iniziale di Azienda Demo con soluzioni digitali.">
                <link rel="canonical" href="https://esempio.it/">
                <script type="application/ld+json">{"@context":"https://schema.org","@type":"WebSite","name":"Azienda Demo","url":"https://esempio.it/"}</script>
            </head><body><h1>Azienda Demo</h1><p>Soluzioni digitali.</p></body></html>"#,
        );
        let servizi = make_page(
            "https://esempio.it/servizi/",
            "/servizi/",
            r#"<!doctype html><html lang="it"><head>
                <title>Servizi Cloud — Azienda Demo</title>
                <meta name="description" content="Consulenza cloud e migrazione infrastrutture per imprese.">
                <link rel="canonical" href="https://esempio.it/servizi/">
                <script type="application/ld+json">{"@context":"https://schema.org","@type":"Service","name":"Servizi Cloud"}</script>
            </head><body><h1>Servizi Cloud</h1><p>Consulenza cloud e migrazione infrastrutture.</p></body></html>"#,
        );

        let base = Url::parse("https://esempio.it/").unwrap();
        let cfg = make_offline_config(dir.path(), Some("https://esempio.it/"));
        let (audit, findings) = audit_llms_txt(&cfg, &[home, servizi], Some(&base)).await;

        assert!(audit.present);
        assert_eq!(audit.status_label, "OK");
        assert_eq!(audit.links_total, 2);
        assert_eq!(audit.links_broken, 0);
        assert_eq!(audit.audited_pages_covered, 2);
        assert!(findings.is_empty(), "unexpected findings: {findings:?}");
    }

    #[tokio::test]
    async fn detects_identity_title_canonical_noindex_broken_and_coverage_issues() {
        let dir = tempfile::TempDir::new().unwrap();
        let llms = r#"# Nome Completamente Diverso

## Sezione

- [Titolo Inventato](https://esempio.it/servizi/): Descrizione completamente estranea rispetto al contenuto della pagina
- [Vecchio URL](https://esempio.it/alias/): Alias non canonico
- [Area Riservata](https://esempio.it/privata/): Pagina noindex
- [Pagina Inesistente](https://esempio.it/non-esiste/): Link rotto
- [Staging](https://staging.esempio.it/test/): Link staging
"#;
        std::fs::write(dir.path().join("llms.txt"), llms).unwrap();

        let home = make_page(
            "https://esempio.it/",
            "/",
            r#"<html><head><title>Azienda Demo</title><link rel="canonical" href="https://esempio.it/"></head><body><h1>Azienda Demo</h1></body></html>"#,
        );
        let servizi = make_page(
            "https://esempio.it/servizi/",
            "/servizi/",
            r#"<html><head><title>Servizi Idraulici</title><meta name="description" content="Installazione caldaie e impianti termici."><link rel="canonical" href="https://esempio.it/servizi/"></head><body><h1>Servizi Idraulici</h1><p>Installazione caldaie.</p></body></html>"#,
        );
        let alias = make_page(
            "https://esempio.it/alias/",
            "/alias/",
            r#"<html><head><title>Vecchio URL</title><link rel="canonical" href="https://esempio.it/nuovo/"></head><body><h1>Vecchio URL</h1></body></html>"#,
        );
        let privata = make_page(
            "https://esempio.it/privata/",
            "/privata/",
            r#"<html><head><meta name="robots" content="noindex"><title>Area Riservata</title></head><body><h1>Area Riservata</h1></body></html>"#,
        );

        let base = Url::parse("https://esempio.it/").unwrap();
        let cfg = make_offline_config(dir.path(), Some("https://esempio.it/"));
        let (audit, findings) =
            audit_llms_txt(&cfg, &[home, servizi, alias, privata], Some(&base)).await;

        let codes: BTreeSet<&str> = findings.iter().map(|f| f.code.as_str()).collect();
        assert!(codes.contains("LLMS_TXT_MISSING_SUMMARY"));
        assert!(codes.contains("LLMS_IDENTITY_MISMATCH"));
        assert!(codes.contains("LLMS_LINK_TITLE_MISMATCH"));
        assert!(codes.contains("LLMS_LINK_DESC_MISMATCH"));
        assert!(codes.contains("LLMS_LINK_NON_CANONICAL"));
        assert!(codes.contains("LLMS_LINK_NOINDEX"));
        assert!(codes.contains("LLMS_LINK_BROKEN"));
        assert!(codes.contains("LLMS_LINK_FOREIGN_DOMAIN"));
        assert!(codes.contains("LLMS_COVERAGE_GAP"));
        assert!(audit.links_broken >= 1);
    }

    #[tokio::test]
    async fn detects_soft_404_html_llms_txt() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("llms.txt"),
            "<!DOCTYPE html><html><body><h1>404</h1></body></html>",
        )
        .unwrap();

        let cfg = make_offline_config(dir.path(), Some("https://esempio.it/"));
        let (audit, findings) = audit_llms_txt(&cfg, &[], None).await;
        assert!(audit.present);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, "LLMS_TXT_SOFT_404");
        assert_eq!(findings[0].severity, Severity::Error);
    }
}
