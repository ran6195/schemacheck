//! XML sitemap and sitemapindex parser (reused design from `joomla2static`).

use quick_xml::Reader;
use quick_xml::events::Event;
use url::Url;

use crate::error::{AppError, AppResult};

/// Parsed XML sitemap content.
#[derive(Debug, Clone, Default)]
pub struct ParsedSitemap {
    /// Page URLs found in `<urlset><url><loc>`.
    pub urls: Vec<Url>,
    /// Nested sitemap URLs found in `<sitemapindex><sitemap><loc>`.
    pub nested_sitemaps: Vec<Url>,
}

/// Parses an XML sitemap (`<urlset>` or `<sitemapindex>`) into URLs and nested sitemap links.
pub fn parse_sitemap_xml(source_url: &str, xml: &str) -> AppResult<ParsedSitemap> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut result = ParsedSitemap::default();
    let mut in_sitemap_tag = false;
    let mut in_url_tag = false;
    let mut in_loc_tag = false;
    let mut current_loc = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"sitemap" => in_sitemap_tag = true,
                b"url" => in_url_tag = true,
                b"loc" => {
                    in_loc_tag = true;
                    current_loc.clear();
                }
                _ => {}
            },
            Ok(Event::Text(e)) if in_loc_tag => {
                let text = e.unescape().map_err(|err| AppError::SitemapParse {
                    url: source_url.to_string(),
                    message: err.to_string(),
                })?;
                current_loc.push_str(&text);
            }
            Ok(Event::CData(e)) if in_loc_tag => {
                if let Ok(text) = std::str::from_utf8(e.as_ref()) {
                    current_loc.push_str(text);
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"loc" => {
                    in_loc_tag = false;
                    let trimmed = current_loc.trim();
                    if let Ok(parsed) = Url::parse(trimmed) {
                        if in_sitemap_tag {
                            result.nested_sitemaps.push(parsed);
                        } else if in_url_tag {
                            result.urls.push(parsed);
                        }
                    }
                    current_loc.clear();
                }
                b"sitemap" => in_sitemap_tag = false,
                b"url" => in_url_tag = false,
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(AppError::SitemapParse {
                    url: source_url.to_string(),
                    message: err.to_string(),
                });
            }
            _ => {}
        }
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_urlset_and_sitemapindex() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
            <url><loc>https://example.com/</loc></url>
            <url><loc>https://example.com/contatti/</loc></url>
        </urlset>"#;

        let parsed = parse_sitemap_xml("https://example.com/sitemap.xml", xml).unwrap();
        assert_eq!(parsed.urls.len(), 2);
        assert!(parsed.nested_sitemaps.is_empty());

        let idx = r#"<sitemapindex><sitemap><loc>https://example.com/post-sitemap.xml</loc></sitemap></sitemapindex>"#;
        let parsed_idx = parse_sitemap_xml("https://example.com/sitemap_index.xml", idx).unwrap();
        assert_eq!(parsed_idx.nested_sitemaps.len(), 1);
    }
}
