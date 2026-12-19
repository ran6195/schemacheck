//! Deterministic extraction of visible and metadata facts from an HTML document.

use std::sync::OnceLock;

use scraper::node::Node;
use scraper::{ElementRef, Html, Selector};

use crate::model::{PageFacts, PageImage, PageLink};

struct Selectors {
    html: Selector,
    title: Selector,
    meta: Selector,
    link: Selector,
    h1: Selector,
    headings: Selector,
    body: Selector,
    img: Selector,
    a: Selector,
    time: Selector,
    breadcrumb: Selector,
    li: Selector,
}

fn selectors() -> &'static Selectors {
    static SEL: OnceLock<Selectors> = OnceLock::new();
    SEL.get_or_init(|| Selectors {
        html: Selector::parse("html").expect("valid selector"),
        title: Selector::parse("title").expect("valid selector"),
        meta: Selector::parse("meta").expect("valid selector"),
        link: Selector::parse("link[rel]").expect("valid selector"),
        h1: Selector::parse("h1").expect("valid selector"),
        headings: Selector::parse("h1, h2, h3, h4").expect("valid selector"),
        body: Selector::parse("body").expect("valid selector"),
        img: Selector::parse("img").expect("valid selector"),
        a: Selector::parse("a[href]").expect("valid selector"),
        time: Selector::parse("time[datetime]").expect("valid selector"),
        breadcrumb: Selector::parse(
            "nav[aria-label*='breadcrumb' i], nav[aria-label*='percorso' i], \
             [itemtype*='BreadcrumbList'], ol.breadcrumb, ul.breadcrumb, \
             nav.breadcrumb, .breadcrumbs, #breadcrumbs, [class*='breadcrumb' i]",
        )
        .expect("valid selector"),
        li: Selector::parse("li").expect("valid selector"),
    })
}

/// Extracts title, meta description, canonical, OpenGraph, headings, visible text,
/// images, links, `tel:`/`mailto:`, and breadcrumb links from a parsed HTML document.
pub fn extract_page_facts(document: &Html) -> PageFacts {
    let sel = selectors();
    let mut facts = PageFacts::default();

    // <html lang="...">
    if let Some(html_el) = document.select(&sel.html).next() {
        facts.html_lang = clean_opt(html_el.value().attr("lang"));
    }

    // <title>
    if let Some(title_el) = document.select(&sel.title).next() {
        facts.title = clean_text(&title_el.text().collect::<Vec<_>>().join(" "));
    }

    // <meta ...>
    for meta_el in document.select(&sel.meta) {
        let attrs = meta_el.value();
        let content = attrs.attr("content").map(str::trim).unwrap_or("");
        if content.is_empty() {
            continue;
        }

        if let Some(http_equiv) = attrs.attr("http-equiv")
            && http_equiv.trim().eq_ignore_ascii_case("refresh")
                && content.to_ascii_lowercase().contains("url=")
            {
                facts.is_meta_refresh_redirect = true;
            }

        let name = attrs
            .attr("name")
            .or_else(|| attrs.attr("property"))
            .map(|v| v.trim().to_ascii_lowercase());

        if let Some(name) = name {
            match name.as_str() {
                "description" if facts.meta_description.is_none() => {
                    facts.meta_description = clean_text(content);
                }
                "robots" | "googlebot" => {
                    for token in content.split(',') {
                        let d = token.trim().to_ascii_lowercase();
                        if !d.is_empty() {
                            if d == "noindex" {
                                facts.is_noindex = true;
                            }
                            if !facts.robots_meta.contains(&d) {
                                facts.robots_meta.push(d);
                            }
                        }
                    }
                }
                "og:title" if facts.og_title.is_none() => {
                    facts.og_title = clean_text(content);
                }
                "og:description" if facts.og_description.is_none() => {
                    facts.og_description = clean_text(content);
                }
                "og:image" if facts.og_image.is_none() => {
                    facts.og_image = clean_opt(Some(content));
                }
                "og:url" if facts.og_url.is_none() => {
                    facts.og_url = clean_opt(Some(content));
                }
                "og:site_name" if facts.og_site_name.is_none() => {
                    facts.og_site_name = clean_text(content);
                }
                "article:published_time" if facts.article_published_time.is_none() => {
                    facts.article_published_time = clean_opt(Some(content));
                }
                "article:modified_time" if facts.article_modified_time.is_none() => {
                    facts.article_modified_time = clean_opt(Some(content));
                }
                _ => {}
            }
        }
    }

    // <link rel="canonical" href="...">
    for link_el in document.select(&sel.link) {
        let attrs = link_el.value();
        let is_canonical = attrs
            .attr("rel")
            .map(|r| {
                r.split_whitespace()
                    .any(|tok| tok.eq_ignore_ascii_case("canonical"))
            })
            .unwrap_or(false);
        if is_canonical && facts.canonical.is_none() {
            facts.canonical = clean_opt(attrs.attr("href"));
        }
    }

    // Headings
    for h1_el in document.select(&sel.h1) {
        if let Some(text) = clean_text(&extract_element_visible_text(h1_el)) {
            facts.h1.push(text);
        }
    }
    for h_el in document.select(&sel.headings) {
        if let Some(text) = clean_text(&extract_element_visible_text(h_el)) {
            facts.headings.push(text);
        }
    }

    // Visible body text (excluding script/style/noscript/template/svg)
    if let Some(body_el) = document.select(&sel.body).next() {
        facts.visible_text =
            clean_text(&extract_element_visible_text(body_el)).unwrap_or_default();
    } else {
        let root = document.root_element();
        facts.visible_text = clean_text(&extract_element_visible_text(root)).unwrap_or_default();
    }

    // Images
    for img_el in document.select(&sel.img) {
        let attrs = img_el.value();
        let src = pick_image_src(attrs);
        if let Some(src) = src {
            facts.images.push(PageImage {
                src,
                alt: clean_opt(attrs.attr("alt")),
            });
        }
    }

    // Links, tel:, mailto:
    for a_el in document.select(&sel.a) {
        let Some(href) = clean_opt(a_el.value().attr("href")) else {
            continue;
        };
        let text = clean_text(&extract_element_visible_text(a_el)).unwrap_or_default();
        let lower = href.to_ascii_lowercase();

        if let Some(rest) = lower.strip_prefix("tel:") {
            let raw_tel = href[href.len() - rest.len()..].trim();
            let decoded = raw_tel.replace("%20", " ").replace("%2B", "+");
            if !decoded.is_empty() && !facts.tel_links.contains(&decoded) {
                facts.tel_links.push(decoded);
            }
        } else if let Some(rest) = lower.strip_prefix("mailto:") {
            let raw_mail = href[href.len() - rest.len()..]
                .split('?')
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            if !raw_mail.is_empty() && !facts.mailto_links.contains(&raw_mail) {
                facts.mailto_links.push(raw_mail);
            }
        }

        facts.links.push(PageLink { href, text });
    }

    // Breadcrumbs (pick the first breadcrumb container with items to avoid duplicates from nested wrappers)
    for bc_el in document.select(&sel.breadcrumb) {
        let mut items = Vec::new();
        let lis: Vec<_> = bc_el.select(&sel.li).collect();
        if !lis.is_empty() {
            for li in lis {
                if let Some(a) = li.select(&sel.a).next() {
                    let href = clean_opt(a.value().attr("href")).unwrap_or_default();
                    let text = clean_text(&extract_element_visible_text(a)).unwrap_or_default();
                    if !text.is_empty() || !href.is_empty() {
                        items.push(PageLink { href, text });
                    }
                } else if let Some(text) = clean_text(&extract_element_visible_text(li)) {
                    items.push(PageLink {
                        href: String::new(),
                        text,
                    });
                }
            }
        } else {
            for a in bc_el.select(&sel.a) {
                let href = clean_opt(a.value().attr("href")).unwrap_or_default();
                let text = clean_text(&extract_element_visible_text(a)).unwrap_or_default();
                if !text.is_empty() || !href.is_empty() {
                    items.push(PageLink { href, text });
                }
            }
        }
        if !items.is_empty() {
            facts.breadcrumb_items = items;
            break;
        }
    }

    // <time datetime="...">
    for time_el in document.select(&sel.time) {
        if let Some(dt) = clean_opt(time_el.value().attr("datetime"))
            && !facts.time_datetimes.contains(&dt) {
                facts.time_datetimes.push(dt);
            }
    }

    facts
}

fn pick_image_src(attrs: &scraper::node::Element) -> Option<String> {
    let candidates = [
        attrs.attr("src"),
        attrs.attr("data-src"),
        attrs.attr("data-lazy-src"),
    ];
    for candidate in candidates.into_iter().flatten() {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() && !trimmed.starts_with("data:") {
            return Some(trimmed.to_string());
        }
    }
    if let Some(srcset) = attrs.attr("srcset").or_else(|| attrs.attr("data-srcset"))
        && let Some(first) = srcset.split(',').next()
            && let Some(url_part) = first.split_whitespace().next() {
                let trimmed = url_part.trim();
                if !trimmed.is_empty() && !trimmed.starts_with("data:") {
                    return Some(trimmed.to_string());
                }
            }
    None
}

fn extract_element_visible_text(el: ElementRef<'_>) -> String {
    let mut buf = String::new();
    collect_visible_text(el, &mut buf);
    buf
}

fn collect_visible_text(el: ElementRef<'_>, out: &mut String) {
    let tag = el.value().name();
    if matches!(
        tag,
        "script" | "style" | "noscript" | "template" | "svg" | "head"
    ) {
        return;
    }
    for child in el.children() {
        match child.value() {
            Node::Text(t) => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                out.push_str(t.text.as_ref());
            }
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    collect_visible_text(child_el, out);
                }
            }
            _ => {}
        }
    }
}

fn clean_opt(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn clean_text(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_metadata_visible_text_contacts_and_breadcrumbs() {
        let html = r#"
        <!doctype html>
        <html lang="it">
        <head>
          <title>  Contatti — Acme Srl  </title>
          <meta name="description" content="Scrivici o chiamaci.">
          <meta property="og:image" content="https://example.com/img/og.jpg">
          <link rel="canonical" href="https://example.com/contatti/">
        </head>
        <body>
          <nav aria-label="Breadcrumb">
            <ol>
              <li><a href="/">Home</a></li>
              <li>Contatti</li>
            </ol>
          </nav>
          <h1>Contatti</h1>
          <p>Chiama <a href="tel:+39%2002%20123456">+39 02 123456</a> o scrivi a
             <a href="mailto:info@example.com?subject=hi">info@example.com</a>.</p>
          <img src="/img/team.webp" alt="Team">
          <time datetime="2025-02-10">10 febbraio 2025</time>
          <script>const hidden = "must not appear";</script>
        </body>
        </html>
        "#;

        let doc = Html::parse_document(html);
        let facts = extract_page_facts(&doc);

        assert_eq!(facts.html_lang.as_deref(), Some("it"));
        assert_eq!(facts.title.as_deref(), Some("Contatti — Acme Srl"));
        assert_eq!(
            facts.meta_description.as_deref(),
            Some("Scrivici o chiamaci.")
        );
        assert_eq!(
            facts.canonical.as_deref(),
            Some("https://example.com/contatti/")
        );
        assert_eq!(facts.h1, vec!["Contatti"]);
        assert_eq!(facts.tel_links, vec!["+39 02 123456"]);
        assert_eq!(facts.mailto_links, vec!["info@example.com"]);
        assert_eq!(facts.images.len(), 1);
        assert_eq!(facts.images[0].src, "/img/team.webp");
        assert_eq!(facts.breadcrumb_items.len(), 2);
        assert_eq!(facts.breadcrumb_items[0].text, "Home");
        assert_eq!(facts.breadcrumb_items[1].text, "Contatti");
        assert_eq!(facts.time_datetimes, vec!["2025-02-10"]);
        assert!(facts.visible_text.contains("Chiama"));
        assert!(!facts.visible_text.contains("must not appear"));
    }
}
