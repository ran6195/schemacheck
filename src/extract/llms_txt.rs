//! Loader and deterministic Markdown parser for `/llms.txt` according to `llmstxt.org`.

use reqwest::Client;
use tracing::debug;
use url::Url;

use crate::cli::{AuditConfig, AuditInput};

/// Raw `/llms.txt` payload loaded from an online origin or local `--dir` folder.
#[derive(Debug, Clone)]
pub struct LoadedLlmsTxt {
    pub present: bool,
    pub source_url: String,
    pub http_status: Option<u16>,
    pub content_type: Option<String>,
    pub raw: Option<String>,
    pub fetch_error: Option<String>,
}

/// A `## Section` heading parsed from `llms.txt`.
#[derive(Debug, Clone)]
pub struct LlmsTxtSection {
    pub line: usize,
    pub title: String,
    pub is_optional: bool,
    pub link_count: usize,
}

/// A single Markdown link item parsed from `llms.txt`.
#[derive(Debug, Clone)]
pub struct LlmsTxtLink {
    pub line: usize,
    pub section: Option<String>,
    pub is_optional: bool,
    pub title: String,
    pub raw_url: String,
    pub description: Option<String>,
}

/// A deterministic syntax issue detected while parsing `llms.txt`.
#[derive(Debug, Clone)]
pub struct LlmsTxtSyntaxIssue {
    pub line: usize,
    pub message: String,
    pub found: Option<String>,
    pub expected: Option<String>,
    pub hint: Option<String>,
}

/// Structured representation of a parsed `/llms.txt` document.
#[derive(Debug, Clone, Default)]
pub struct ParsedLlmsTxt {
    pub bytes: usize,
    pub estimated_tokens: usize,
    pub h1: Option<String>,
    pub h1_line: Option<usize>,
    pub extra_h1_lines: Vec<usize>,
    pub content_before_h1: bool,
    pub summary: Option<String>,
    pub sections: Vec<LlmsTxtSection>,
    pub links: Vec<LlmsTxtLink>,
    pub syntax_issues: Vec<LlmsTxtSyntaxIssue>,
}

/// Loads `/llms.txt` from disk in `--dir` mode or via HTTP GET in online modes.
pub async fn load_llms_txt(config: &AuditConfig, base_url: Option<&Url>) -> LoadedLlmsTxt {
    load_root_markdown_file(config, base_url, "llms.txt").await
}

/// Loads optional `/llms-full.txt` from disk in `--dir` mode or via HTTP GET in online modes.
pub async fn load_llms_full_txt(config: &AuditConfig, base_url: Option<&Url>) -> LoadedLlmsTxt {
    load_root_markdown_file(config, base_url, "llms-full.txt").await
}

async fn load_root_markdown_file(
    config: &AuditConfig,
    base_url: Option<&Url>,
    filename: &str,
) -> LoadedLlmsTxt {
    let root_path = format!("/{filename}");
    match &config.input {
        AuditInput::OfflineDir { dir, .. } => {
            let source_url = base_url
                .and_then(|u| build_root_file_url(u, &root_path))
                .map(|u| u.to_string())
                .unwrap_or_else(|| root_path.clone());
            let local_path = dir.join(filename);
            match tokio::fs::read_to_string(&local_path).await {
                Ok(raw) => LoadedLlmsTxt {
                    present: true,
                    source_url,
                    http_status: None,
                    content_type: Some("text/markdown".to_string()),
                    raw: Some(raw),
                    fetch_error: None,
                },
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => LoadedLlmsTxt {
                    present: false,
                    source_url,
                    http_status: None,
                    content_type: None,
                    raw: None,
                    fetch_error: None,
                },
                Err(err) => LoadedLlmsTxt {
                    present: false,
                    source_url,
                    http_status: None,
                    content_type: None,
                    raw: None,
                    fetch_error: Some(format!("errore lettura {}: {err}", local_path.display())),
                },
            }
        }
        AuditInput::SingleUrl(url)
        | AuditInput::OnlineCrawl { start_url: url, .. }
        | AuditInput::SitemapOnly(url) => {
            let origin = base_url.unwrap_or(url);
            let Some(target_url) = build_root_file_url(origin, &root_path) else {
                return LoadedLlmsTxt {
                    present: false,
                    source_url: root_path,
                    http_status: None,
                    content_type: None,
                    raw: None,
                    fetch_error: Some(format!("impossibile derivare l'URL di /{filename}")),
                };
            };

            fetch_online_llms_txt(config, &target_url).await
        }
    }
}

/// Builds `<scheme>://<host>[:port]/llms.txt` from any site URL.
pub fn build_llms_txt_url(origin: &Url) -> Option<Url> {
    build_root_file_url(origin, "/llms.txt")
}

/// Builds `<scheme>://<host>[:port]<root_path>` from any site URL.
pub fn build_root_file_url(origin: &Url, root_path: &str) -> Option<Url> {
    let mut url = origin.clone();
    url.set_path(root_path);
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

/// Extracts the first Markdown `# H1` heading outside fenced code blocks.
pub fn extract_first_markdown_h1(raw: &str) -> Option<String> {
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut in_fence = false;
    let mut fence_marker: Option<&'static str> = None;
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if let Some(marker) = detect_fence_marker(trimmed) {
            if !in_fence {
                in_fence = true;
                fence_marker = Some(marker);
            } else if fence_marker == Some(marker) {
                in_fence = false;
                fence_marker = None;
            }
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(h1) = parse_heading(trimmed, 1) {
            return Some(h1.to_string());
        }
    }
    None
}

async fn fetch_online_llms_txt(config: &AuditConfig, target_url: &Url) -> LoadedLlmsTxt {
    debug!(url = %target_url, "fetching /llms.txt");

    let client = match Client::builder()
        .user_agent(&config.user_agent)
        .timeout(config.timeout)
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return LoadedLlmsTxt {
                present: false,
                source_url: target_url.to_string(),
                http_status: None,
                content_type: None,
                raw: None,
                fetch_error: Some(err.to_string()),
            };
        }
    };

    let resp = match client.get(target_url.clone()).send().await {
        Ok(r) => r,
        Err(err) => {
            return LoadedLlmsTxt {
                present: false,
                source_url: target_url.to_string(),
                http_status: None,
                content_type: None,
                raw: None,
                fetch_error: Some(err.to_string()),
            };
        }
    };

    let status = resp.status().as_u16();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string());

    if status == 404 || status == 410 {
        return LoadedLlmsTxt {
            present: false,
            source_url: target_url.to_string(),
            http_status: Some(status),
            content_type,
            raw: None,
            fetch_error: None,
        };
    }

    if !resp.status().is_success() {
        return LoadedLlmsTxt {
            present: false,
            source_url: target_url.to_string(),
            http_status: Some(status),
            content_type,
            raw: None,
            fetch_error: Some(format!("HTTP {status}")),
        };
    }

    match resp.text().await {
        Ok(body) => LoadedLlmsTxt {
            present: true,
            source_url: target_url.to_string(),
            http_status: Some(status),
            content_type,
            raw: Some(body),
            fetch_error: None,
        },
        Err(err) => LoadedLlmsTxt {
            present: false,
            source_url: target_url.to_string(),
            http_status: Some(status),
            content_type,
            raw: None,
            fetch_error: Some(err.to_string()),
        },
    }
}

/// Returns `true` if the response headers or body clearly indicate an HTML document
/// (e.g. a soft-404 / SPA fallback page served at `/llms.txt` or a `.md` URL).
pub fn looks_like_html(content_type: Option<&str>, body: &str) -> bool {
    if let Some(ct) = content_type {
        let lower_ct = ct.to_ascii_lowercase();
        if lower_ct.contains("text/html") || lower_ct.contains("application/xhtml") {
            return true;
        }
    }

    let trimmed = body.trim_start_matches('\u{feff}').trim_start();
    let prefix: String = trimmed.chars().take(64).collect();
    let lower = prefix.to_ascii_lowercase();

    lower.starts_with("<!doctype html")
        || lower.starts_with("<html")
        || lower.starts_with("<head")
        || lower.starts_with("<body")
        || lower.starts_with("<!--") && lower.contains("<html")
}

/// Parses an `/llms.txt` file deterministically following the `llmstxt.org` specification.
pub fn parse_llms_txt(raw: &str) -> ParsedLlmsTxt {
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let bytes = raw.len();
    let char_count = cleaned.chars().count();
    let estimated_tokens = if char_count == 0 {
        0
    } else {
        char_count.div_ceil(4)
    };

    let mut parsed = ParsedLlmsTxt {
        bytes,
        estimated_tokens,
        ..Default::default()
    };

    let mut in_code_fence = false;
    let mut fence_marker: Option<&'static str> = None;
    let mut saw_non_empty = false;
    let mut collecting_summary = false;
    let mut summary_finished = false;
    let mut summary_lines: Vec<String> = Vec::new();
    let mut current_section_idx: Option<usize> = None;

    for (idx, line) in cleaned.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();

        // Handle fenced code blocks (``` or ~~~)
        if let Some(marker) = detect_fence_marker(trimmed) {
            if !in_code_fence {
                in_code_fence = true;
                fence_marker = Some(marker);
            } else if fence_marker == Some(marker) {
                in_code_fence = false;
                fence_marker = None;
            }
            continue;
        }
        if in_code_fence {
            continue;
        }

        if trimmed.is_empty() {
            if collecting_summary {
                collecting_summary = false;
                summary_finished = true;
            }
            continue;
        }

        // H1 heading: `# Title` (single `#` followed by whitespace)
        if let Some(h1_text) = parse_heading(trimmed, 1) {
            if parsed.h1.is_none() {
                if saw_non_empty {
                    parsed.content_before_h1 = true;
                }
                parsed.h1 = Some(h1_text.to_string());
                parsed.h1_line = Some(line_no);
            } else {
                parsed.extra_h1_lines.push(line_no);
            }
            saw_non_empty = true;
            continue;
        }

        saw_non_empty = true;

        // Blockquote summary directly after H1 and before any `##` section
        if trimmed.starts_with('>') {
            if parsed.h1.is_some() && current_section_idx.is_none() && !summary_finished {
                collecting_summary = true;
                let quote_body = trimmed.trim_start_matches('>').trim();
                if !quote_body.is_empty() {
                    summary_lines.push(quote_body.to_string());
                }
            }
            continue;
        } else if collecting_summary {
            collecting_summary = false;
            summary_finished = true;
        }

        // H2 heading: `## Section`
        if let Some(h2_text) = parse_heading(trimmed, 2) {
            let is_optional = h2_text.eq_ignore_ascii_case("optional");
            parsed.sections.push(LlmsTxtSection {
                line: line_no,
                title: h2_text.to_string(),
                is_optional,
                link_count: 0,
            });
            current_section_idx = Some(parsed.sections.len() - 1);
            continue;
        }

        // List item (`- ...` or `* ...`)
        if let Some(item_body) = strip_list_marker(trimmed) {
            let looks_like_link_attempt = item_body.starts_with('[')
                || item_body.contains("](")
                || (current_section_idx.is_some() && item_body.contains("http"));

            if let Some((title, raw_url, description)) = parse_markdown_link_item(item_body) {
                if title.is_empty() || raw_url.is_empty() {
                    parsed.syntax_issues.push(LlmsTxtSyntaxIssue {
                        line: line_no,
                        message: "Link Markdown con titolo o URL vuoto in llms.txt.".to_string(),
                        found: Some(trimmed.to_string()),
                        expected: Some("- [Titolo](https://esempio.it/pagina): descrizione".to_string()),
                        hint: Some("Compila sia il testo del link sia l'URL di destinazione.".to_string()),
                    });
                    continue;
                }

                let (section, is_optional) = match current_section_idx {
                    Some(s_idx) => {
                        parsed.sections[s_idx].link_count += 1;
                        (
                            Some(parsed.sections[s_idx].title.clone()),
                            parsed.sections[s_idx].is_optional,
                        )
                    }
                    None => (None, false),
                };

                parsed.links.push(LlmsTxtLink {
                    line: line_no,
                    section,
                    is_optional,
                    title,
                    raw_url,
                    description,
                });
            } else if looks_like_link_attempt {
                parsed.syntax_issues.push(LlmsTxtSyntaxIssue {
                    line: line_no,
                    message: "Voce lista con sintassi link Markdown non valida in llms.txt.".to_string(),
                    found: Some(trimmed.to_string()),
                    expected: Some("- [Titolo](https://esempio.it/pagina): descrizione".to_string()),
                    hint: Some(
                        "Usa il formato Markdown standard `- [Titolo](url): descrizione opzionale`."
                            .to_string(),
                    ),
                });
            }
        }
    }

    if !summary_lines.is_empty() {
        parsed.summary = Some(summary_lines.join(" "));
    }

    parsed
}

fn detect_fence_marker(trimmed: &str) -> Option<&'static str> {
    if trimmed.starts_with("```") {
        Some("```")
    } else if trimmed.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}

/// Parses an ATX heading of exact `level` (e.g. `# Title` for level 1, `## Sec` for level 2).
fn parse_heading(trimmed: &str, level: usize) -> Option<&str> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if hashes != level {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn strip_list_marker(trimmed: &str) -> Option<&str> {
    if let Some(rest) = trimmed.strip_prefix("- ") {
        Some(rest.trim())
    } else if let Some(rest) = trimmed.strip_prefix("* ") {
        Some(rest.trim())
    } else if let Some(rest) = trimmed.strip_prefix("-\t") {
        Some(rest.trim())
    } else if let Some(rest) = trimmed.strip_prefix("*\t") {
        Some(rest.trim())
    } else {
        None
    }
}

/// Parses `[Title](url)` plus optional `: description` (or ` - description` / ` — description`).
fn parse_markdown_link_item(item: &str) -> Option<(String, String, Option<String>)> {
    if !item.starts_with('[') {
        return None;
    }

    // Find closing `]` respecting escaped `\]`
    let bytes = item.as_bytes();
    let mut close_bracket = None;
    let mut i = 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b']' {
            close_bracket = Some(i);
            break;
        }
        i += 1;
    }
    let close_bracket = close_bracket?;

    if close_bracket + 1 >= bytes.len() || bytes[close_bracket + 1] != b'(' {
        return None;
    }

    // Find matching `)` supporting balanced parentheses inside URLs (e.g. Wikipedia-style paths)
    let url_start = close_bracket + 2;
    let mut depth = 1usize;
    let mut close_paren = None;
    let mut j = url_start;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' if j + 1 < bytes.len() => {
                j += 2;
                continue;
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    close_paren = Some(j);
                    break;
                }
            }
            _ => {}
        }
        j += 1;
    }
    let close_paren = close_paren?;

    let title = item[1..close_bracket].trim().to_string();
    let mut raw_url = item[url_start..close_paren].trim();
    // Support Markdown angle-bracket URLs like `<https://example.com/a b>`
    if raw_url.starts_with('<') && raw_url.ends_with('>') && raw_url.len() >= 2 {
        raw_url = raw_url[1..raw_url.len() - 1].trim();
    }
    // Strip optional Markdown link title attribute `"..."` after whitespace inside `(...)`
    let raw_url = raw_url
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();

    let trailing = item[close_paren + 1..].trim();
    let description = if trailing.is_empty() {
        None
    } else if let Some(rest) = trailing.strip_prefix(':') {
        let d = rest.trim();
        (!d.is_empty()).then(|| d.to_string())
    } else if let Some(rest) = trailing
        .strip_prefix("—")
        .or_else(|| trailing.strip_prefix("–"))
        .or_else(|| trailing.strip_prefix('-'))
    {
        let d = rest.trim();
        (!d.is_empty()).then(|| d.to_string())
    } else {
        Some(trailing.to_string())
    };

    Some((title, raw_url, description))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_llms_txt() {
        let raw = r#"# Azienda Demo

> Soluzioni digitali e consulenza per PMI italiane.
> Attiva dal 2010.

Note aggiuntive sul sito.

## Pagine principali

- [Chi siamo](https://esempio.it/chi-siamo/): Storia e team dell'azienda
- [Servizi](https://esempio.it/servizi/): Elenco dei servizi offerti

## Optional

- [Privacy](https://esempio.it/privacy/)
"#;
        let parsed = parse_llms_txt(raw);
        assert_eq!(parsed.h1.as_deref(), Some("Azienda Demo"));
        assert_eq!(parsed.h1_line, Some(1));
        assert!(parsed.extra_h1_lines.is_empty());
        assert!(!parsed.content_before_h1);
        assert_eq!(
            parsed.summary.as_deref(),
            Some("Soluzioni digitali e consulenza per PMI italiane. Attiva dal 2010.")
        );
        assert_eq!(parsed.sections.len(), 2);
        assert_eq!(parsed.sections[0].title, "Pagine principali");
        assert!(!parsed.sections[0].is_optional);
        assert_eq!(parsed.sections[0].link_count, 2);
        assert_eq!(parsed.sections[1].title, "Optional");
        assert!(parsed.sections[1].is_optional);
        assert_eq!(parsed.sections[1].link_count, 1);

        assert_eq!(parsed.links.len(), 3);
        assert_eq!(parsed.links[0].title, "Chi siamo");
        assert_eq!(parsed.links[0].raw_url, "https://esempio.it/chi-siamo/");
        assert_eq!(
            parsed.links[0].description.as_deref(),
            Some("Storia e team dell'azienda")
        );
        assert!(parsed.links[2].is_optional);
        assert!(parsed.links[2].description.is_none());
        assert!(parsed.syntax_issues.is_empty());
    }

    #[test]
    fn detects_html_soft_404_and_syntax_issues() {
        assert!(looks_like_html(Some("text/html; charset=utf-8"), "# Not really"));
        assert!(looks_like_html(None, "  <!DOCTYPE html><html><body>404</body></html>"));
        assert!(!looks_like_html(Some("text/markdown"), "# Valid site\n\n> Summary"));

        let bad = "Testo prima\n# Titolo 1\n# Titolo 2\n## Sezione\n- [Rotto(https://a.it)\n- [](https://a.it)\n";
        let parsed = parse_llms_txt(bad);
        assert!(parsed.content_before_h1);
        assert_eq!(parsed.extra_h1_lines, vec![3]);
        assert_eq!(parsed.syntax_issues.len(), 2);
    }

    #[test]
    fn ignores_headings_inside_code_fences() {
        let raw = "# Sito\n\n> Desc\n\n```markdown\n# Fake H1\n- [Fake](https://example.com)\n```\n\n## Docs\n- [Guida](https://example.com/guida): Intro\n";
        let parsed = parse_llms_txt(raw);
        assert_eq!(parsed.h1.as_deref(), Some("Sito"));
        assert!(parsed.extra_h1_lines.is_empty());
        assert_eq!(parsed.links.len(), 1);
    }
}
