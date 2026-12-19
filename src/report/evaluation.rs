//! Deterministic executive evaluation (`AuditEvaluation`) computed from audit findings.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{
    AuditEvaluation, AuditSummary, Finding, PageAudit, PillarScores, PriorityAction, RuleCategory,
    Severity,
};

/// Builds a deterministic executive evaluation (score 0..=100, grade A–F, pillar breakdown,
/// strengths, and prioritized actions) from the audited pages and site-wide findings.
pub fn build_evaluation(
    summary: &AuditSummary,
    pages: &[PageAudit],
    site_findings: &[Finding],
) -> AuditEvaluation {
    let audited = summary.pages_audited;
    if audited == 0 {
        return AuditEvaluation {
            score: 0,
            grade: "N/A".to_string(),
            status: "Nessuna pagina auditata".to_string(),
            overview: "Nessuna pagina HTML idonea è stata analizzata (tutte saltate o nessuna pagina trovata)."
                .to_string(),
            pillars: PillarScores::default(),
            strengths: Vec::new(),
            top_priorities: Vec::new(),
        };
    }

    let audited_f = audited as f64;

    // 1. Coverage score (0..=100)
    let coverage = ((summary.pages_with_jsonld as f64 / audited_f) * 100.0).round() as u8;

    // 2. Per-pillar affected page ratios and distinct issue counts
    let mut syntax_err_pages = BTreeSet::new();
    let mut syntax_warn_pages = BTreeSet::new();
    let mut syntax_err_codes = BTreeSet::new();

    let mut schema_err_pages = BTreeSet::new();
    let mut schema_warn_pages = BTreeSet::new();
    let mut schema_err_codes = BTreeSet::new();

    let mut adh_err_pages = BTreeSet::new();
    let mut adh_warn_pages = BTreeSet::new();
    let mut adh_err_codes = BTreeSet::new();

    for page in pages.iter().filter(|p| !p.skipped) {
        for f in &page.findings {
            match (f.category, f.severity) {
                (RuleCategory::Syntax, Severity::Error) => {
                    syntax_err_pages.insert(&page.url);
                    syntax_err_codes.insert(f.code.as_str());
                }
                (RuleCategory::Syntax, Severity::Warning) => {
                    syntax_warn_pages.insert(&page.url);
                }
                (RuleCategory::SchemaType, Severity::Error) => {
                    schema_err_pages.insert(&page.url);
                    schema_err_codes.insert(f.code.as_str());
                }
                (RuleCategory::SchemaType, Severity::Warning) => {
                    schema_warn_pages.insert(&page.url);
                }
                (RuleCategory::Adherence | RuleCategory::CrossPage, Severity::Error) => {
                    adh_err_pages.insert(&page.url);
                    adh_err_codes.insert(f.code.as_str());
                }
                (RuleCategory::Adherence | RuleCategory::CrossPage, Severity::Warning) => {
                    adh_warn_pages.insert(&page.url);
                }
                _ => {}
            }
        }
    }

    let mut site_err_count = 0usize;
    let mut site_warn_count = 0usize;
    for f in site_findings {
        // Keep `/llms.txt` audit findings separate so historical 0..=100 JSON-LD scores remain unchanged.
        if f.category == RuleCategory::LlmsTxt {
            continue;
        }
        match f.severity {
            Severity::Error => {
                site_err_count += 1;
                adh_err_codes.insert(f.code.as_str());
            }
            Severity::Warning => site_warn_count += 1,
            Severity::Info => {}
        }
    }

    let syntax = compute_pillar_score(
        syntax_err_pages.len(),
        syntax_warn_pages.len(),
        syntax_err_codes.len(),
        0,
        0,
        audited_f,
    );
    let schema_completeness = compute_pillar_score(
        schema_err_pages.len(),
        schema_warn_pages.len(),
        schema_err_codes.len(),
        0,
        0,
        audited_f,
    );
    let adherence = compute_pillar_score(
        adh_err_pages.len(),
        adh_warn_pages.len(),
        adh_err_codes.len(),
        site_err_count,
        site_warn_count,
        audited_f,
    );

    // Weighted overall score: Coverage 20%, Syntax 25%, Schema 25%, Adherence 30%
    let raw_score = (coverage as f64 * 0.20)
        + (syntax as f64 * 0.25)
        + (schema_completeness as f64 * 0.25)
        + (adherence as f64 * 0.30);
    let score = raw_score.round().clamp(0.0, 100.0) as u8;

    let (grade, status) = match score {
        90..=100 => ("A", "Ottimo"),
        75..=89 => ("B", "Buono"),
        55..=74 => ("C", "Discreto — interventi mirati consigliati"),
        35..=54 => ("D", "Da migliorare — errori strutturali diffusi"),
        _ => ("F", "Critico — revisione urgente dei dati strutturati"),
    };

    let top_priorities = build_top_priorities(pages, site_findings, audited);
    let strengths = build_strengths(summary, pages, site_findings);
    let overview = build_overview(summary, pages, site_findings, &top_priorities, audited);

    AuditEvaluation {
        score,
        grade: grade.to_string(),
        status: status.to_string(),
        overview,
        pillars: PillarScores {
            coverage,
            syntax,
            schema_completeness,
            adherence,
        },
        strengths,
        top_priorities,
    }
}

fn compute_pillar_score(
    err_pages: usize,
    warn_pages: usize,
    distinct_err_codes: usize,
    site_errors: usize,
    site_warnings: usize,
    audited_f: f64,
) -> u8 {
    let err_ratio = err_pages as f64 / audited_f;
    let warn_ratio = warn_pages as f64 / audited_f;

    // Max penalty: up to 55 pts from affected error pages + up to 20 pts from distinct error types
    // + up to 15 pts from warning pages + site-wide penalties.
    let err_penalty = (err_ratio * 55.0) + ((distinct_err_codes as f64 * 8.0).min(20.0));
    let warn_penalty = warn_ratio * 15.0;
    let site_penalty = (site_errors as f64 * 18.0).min(36.0) + (site_warnings as f64 * 8.0).min(16.0);

    (100.0 - err_penalty - warn_penalty - site_penalty)
        .round()
        .clamp(0.0, 100.0) as u8
}

fn build_top_priorities(
    pages: &[PageAudit],
    site_findings: &[Finding],
    audited: usize,
) -> Vec<PriorityAction> {
    type GroupKey = (Severity, String, Option<String>, String);
    struct GroupAgg<'a> {
        sample: &'a Finding,
        summary: String,
        pages: BTreeSet<&'a str>,
        occurrences: usize,
    }

    let mut groups: BTreeMap<GroupKey, GroupAgg<'_>> = BTreeMap::new();

    for f in site_findings {
        if f.severity == Severity::Info || f.category == RuleCategory::LlmsTxt {
            continue;
        }
        let summary = canonical_priority_summary(f);
        let key = (f.severity, f.code.clone(), f.schema_type.clone(), summary.clone());
        let entry = groups.entry(key).or_insert_with(|| GroupAgg {
            sample: f,
            summary,
            pages: BTreeSet::new(),
            occurrences: 0,
        });
        entry.pages.insert(f.page_url.as_str());
        entry.occurrences += 1;
    }

    for page in pages.iter().filter(|p| !p.skipped) {
        for f in &page.findings {
            if f.severity == Severity::Info {
                continue;
            }
            let summary = canonical_priority_summary(f);
            let key = (f.severity, f.code.clone(), f.schema_type.clone(), summary.clone());
            let entry = groups.entry(key).or_insert_with(|| GroupAgg {
                sample: f,
                summary,
                pages: BTreeSet::new(),
                occurrences: 0,
            });
            entry.pages.insert(page.url.as_str());
            entry.occurrences += 1;
        }
    }

    let mut ranked: Vec<PriorityAction> = groups
        .into_values()
        .map(|g| {
            let affected_pages = g.pages.len();
            let scope = if g.sample.category == RuleCategory::CrossPage {
                "site".to_string()
            } else if audited >= 4
                && affected_pages >= 3
                && (affected_pages as f64 / audited as f64) >= 0.25
            {
                "template".to_string()
            } else {
                "puntuale".to_string()
            };

            PriorityAction {
                code: g.sample.code.clone(),
                severity: g.sample.severity,
                schema_type: g.sample.schema_type.clone(),
                scope,
                affected_pages,
                occurrences: g.occurrences,
                summary: g.summary,
                action: g.sample.hint.clone(),
            }
        })
        .collect();

    // Rank: Errors before Warnings, then by affected_pages desc, then occurrences desc.
    ranked.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| b.affected_pages.cmp(&a.affected_pages))
            .then_with(|| b.occurrences.cmp(&a.occurrences))
            .then_with(|| a.code.cmp(&b.code))
    });

    ranked.truncate(6);
    ranked
}

/// Normalizes messages that embed per-instance details (filenames, prices, line numbers)
/// so they aggregate cleanly into a single priority item.
fn canonical_priority_summary(f: &Finding) -> String {
    match f.code.as_str() {
        "ASSET_BROKEN" => {
            "Asset image/logo dichiarati nel JSON-LD non raggiungibili o mancanti.".to_string()
        }
        "MATCH_PRICE_VISIBLE" => {
            "Prezzo dichiarato in Offer.price non presente nel testo visibile della pagina."
                .to_string()
        }
        "JSONLD_SYNTAX_ERROR" => {
            "Errore di sintassi JSON in un blocco <script type=\"application/ld+json\">."
                .to_string()
        }
        "GRAPH_DANGLING_ID" => {
            "Riferimento @id senza nodo corrispondente nel grafo JSON-LD della pagina.".to_string()
        }
        _ => f.message.clone(),
    }
}

fn build_strengths(
    summary: &AuditSummary,
    pages: &[PageAudit],
    site_findings: &[Finding],
) -> Vec<String> {
    let mut strengths = Vec::new();
    let audited = summary.pages_audited;

    if audited > 0 && summary.pages_with_jsonld == audited {
        strengths.push(format!(
            "Copertura JSON-LD al 100% delle pagine auditate ({audited}/{audited})."
        ));
    } else if audited > 0 && (summary.pages_with_jsonld as f64 / audited as f64) >= 0.9 {
        let pct = ((summary.pages_with_jsonld as f64 / audited as f64) * 100.0).round() as u8;
        strengths.push(format!(
            "Elevata copertura JSON-LD ({pct}% delle pagine: {}/{audited}).",
            summary.pages_with_jsonld
        ));
    }

    if !summary.findings_by_code.contains_key("JSONLD_SYNTAX_ERROR")
        && summary.pages_with_jsonld > 0
    {
        strengths.push("Nessun errore di sintassi JSON nei blocchi application/ld+json.".to_string());
    }

    if !summary.findings_by_code.contains_key("GRAPH_DANGLING_ID") && summary.pages_with_jsonld > 0
    {
        strengths.push("Tutti i riferimenti @id nel grafo JSON-LD risultano integri.".to_string());
    }

    if !summary.findings_by_code.contains_key("DUPLICATE_SCHEMA_TYPE")
        && summary.pages_with_jsonld > 0
    {
        strengths.push(
            "Nessuna duplicazione di tipi singleton (FAQPage, WebSite, WebPage, BreadcrumbList)."
                .to_string(),
        );
    }

    let has_cross_page_findings = site_findings
        .iter()
        .any(|f| f.category != RuleCategory::LlmsTxt);
    if !has_cross_page_findings && audited > 1 {
        strengths.push(
            "Nessun conflitto cross-page sull'identità aziendale e nessun dominio di staging residuo."
                .to_string(),
        );
    }

    let clean_pages = pages
        .iter()
        .filter(|p| !p.skipped && p.findings.iter().all(|f| f.severity == Severity::Info))
        .count();
    if clean_pages == audited && audited > 0 {
        strengths.push("Tutte le pagine auditate sono prive di errori e warning.".to_string());
    }

    strengths
}

fn build_overview(
    summary: &AuditSummary,
    pages: &[PageAudit],
    site_findings: &[Finding],
    priorities: &[PriorityAction],
    audited: usize,
) -> String {
    let cov_pct = ((summary.pages_with_jsonld as f64 / audited as f64) * 100.0).round() as u8;

    let mut jsonld_errors = 0usize;
    let mut jsonld_warnings = 0usize;
    let mut jsonld_infos = 0usize;
    for p in pages.iter().filter(|p| !p.skipped) {
        for f in &p.findings {
            match f.severity {
                Severity::Error => jsonld_errors += 1,
                Severity::Warning => jsonld_warnings += 1,
                Severity::Info => jsonld_infos += 1,
            }
        }
    }
    for f in site_findings.iter().filter(|f| f.category != RuleCategory::LlmsTxt) {
        match f.severity {
            Severity::Error => jsonld_errors += 1,
            Severity::Warning => jsonld_warnings += 1,
            Severity::Info => jsonld_infos += 1,
        }
    }

    if jsonld_errors == 0 && jsonld_warnings == 0 {
        return format!(
            "Audit completato su {audited} pagine con copertura JSON-LD al {cov_pct}%: nessun errore o warning rilevato ({jsonld_infos} note informative)."
        );
    }

    let template_issues: Vec<&PriorityAction> = priorities
        .iter()
        .filter(|p| p.scope == "template")
        .collect();
    let local_issues: Vec<&PriorityAction> = priorities
        .iter()
        .filter(|p| p.scope == "puntuale")
        .collect();
    let site_issues: Vec<&PriorityAction> = priorities
        .iter()
        .filter(|p| p.scope == "site")
        .collect();

    let mut parts = vec![format!(
        "Analizzate {audited} pagine (copertura JSON-LD {cov_pct}%): rilevati {jsonld_errors} errori e {jsonld_warnings} warning."
    )];

    if !template_issues.is_empty() {
        let max_pages = template_issues
            .iter()
            .map(|p| p.affected_pages)
            .max()
            .unwrap_or(0);
        parts.push(format!(
            "La maggior parte dei problemi deriva da {} pattern di template ripetuti fino a {max_pages} pagine (sistemarli risolve il grosso dell'audit in un colpo solo).",
            template_issues.len()
        ));
    }

    if !local_issues.is_empty() {
        parts.push(format!(
            "Sono inoltre presenti {} criticità puntuali su pagine specifiche (es. {}).",
            local_issues.len(),
            local_issues[0].code
        ));
    }

    if !site_issues.is_empty() {
        parts.push(format!(
            "Rilevate {} anomalie di coerenza cross-page a livello di sito.",
            site_issues.len()
        ));
    }

    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_site_scores_100_grade_a() {
        let pages = vec![PageAudit {
            url: "https://example.com/".to_string(),
            path: "/".to_string(),
            http_status: Some(200),
            skipped: false,
            skip_reason: None,
            jsonld_blocks: 1,
            schema_types: vec!["WebPage".to_string()],
            findings: Vec::new(),
            suggested_jsonld: None,
        }];
        let summary = AuditSummary {
            pages_total: 1,
            pages_audited: 1,
            pages_with_jsonld: 1,
            ..Default::default()
        };

        let eval = build_evaluation(&summary, &pages, &[]);
        assert_eq!(eval.score, 100);
        assert_eq!(eval.grade, "A");
        assert!(eval.top_priorities.is_empty());
        assert!(!eval.strengths.is_empty());
    }
}
