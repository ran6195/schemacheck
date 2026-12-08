//! Online HTTP page fetcher, sitemap loader, and concurrent HTML crawler.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, OnceLock};

use indicatif::{ProgressBar, ProgressStyle};
use reqwest::Client;
use scraper::{Html, Selector};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tracing::{debug, warn};
use url::Url;

use crate::cli::AuditConfig;
use crate::error::{AppError, AppResult};
use crate::model::{PageDocument, PageOrigin};
use crate::sitemap::parse_sitemap_xml;
use crate::source::LoadedSite;
use crate::url_utils;

/// File extensions that clearly denote non-HTML static assets and should be skipped during crawling.
const NON_HTML_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "avif", "svg", "ico", "bmp", "tiff", "pdf", "zip", "gz",
    "tar", "rar", "7z", "css", "js", "mjs", "map", "json", "xml", "rss", "atom", "txt", "csv",
    "woff", "woff2", "ttf", "otf", "eot", "mp3", "mp4", "webm", "ogg", "wav", "mov", "avi", "doc",
    "docx", "xls", "xlsx", "ppt", "pptx",
];

fn link_selector() -> &'static Selector {
    static SEL: OnceLock<Selector> = OnceLock::new();
    SEL.get_or_init(|| Selector::parse("a[href]").expect("valid a[href] selector"))
}

fn build_client(config: &AuditConfig) -> AppResult<Client> {
    Client::builder()
        .user_agent(&config.user_agent)
        .timeout(config.timeout)
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .map_err(|source| AppError::HttpRequest {
            url: "<client-init>".to_string(),
            source,
        })
}

fn site_origin(url: &Url) -> Url {
    let mut origin = url.clone();
    origin.set_path("/");
    origin.set_query(None);
    origin.set_fragment(None);
    origin
}

fn path_and_query(url: &Url) -> String {
    match url.query() {
        Some(q) if !q.is_empty() => format!("{}?{q}", url.path()),
        _ => url.path().to_string(),
    }
}

fn looks_like_static_asset(url: &Url) -> bool {
    let last_segment = url.path().rsplit('/').next().unwrap_or("");
    if let Some((_, ext)) = last_segment.rsplit_once('.') {
        let lower = ext.to_ascii_lowercase();
        return NON_HTML_EXTENSIONS.contains(&lower.as_str());
    }
    false
}

fn is_html_content_type(content_type: Option<&str>) -> bool {
    match content_type {
        Some(ct) => {
            let mime = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            mime == "text/html" || mime == "application/xhtml+xml" || mime.is_empty()
        }
        None => true,
    }
}

async fn fetch_html_page(client: &Client, url: &Url) -> AppResult<Option<PageDocument>> {
    let response = client
        .get(url.clone())
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml;q=0.9,*/*;q=0.1",
        )
        .send()
        .await
        .map_err(|source| AppError::HttpRequest {
            url: url.to_string(),
            source,
        })?;

    let status = response.status().as_u16();
    let final_url = url_utils::normalize_url(response.url());
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(ToString::to_string);

    if !is_html_content_type(content_type.as_deref()) {
        debug!(
            url = %final_url,
            content_type = ?content_type,
            "skipping non-HTML response"
        );
        return Ok(None);
    }

    let html = response.text().await.map_err(|source| AppError::HttpRequest {
        url: final_url.to_string(),
        source,
    })?;

    Ok(Some(PageDocument {
        url: final_url.to_string(),
        path: path_and_query(&final_url),
        local_file: None,
        http_status: Some(status),
        origin: PageOrigin::Online,
        html,
    }))
}

/// Fetches a single online HTML page.
pub async fn load_single_url(url: &Url, config: &AuditConfig) -> AppResult<LoadedSite> {
    let client = build_client(config)?;
    let normalized = url_utils::normalize_url(url);
    let page = fetch_html_page(&client, &normalized).await?;

    let mut pages = Vec::new();
    let mut resolved_base = site_origin(&normalized);
    if let Some(doc) = page {
        if let Ok(final_parsed) = Url::parse(&doc.url) {
            resolved_base = site_origin(&final_parsed);
        }
        pages.push(doc);
    }

    Ok(LoadedSite {
        mode: "online-single".to_string(),
        target: Some(normalized.to_string()),
        base_url: Some(resolved_base),
        pages,
    })
}

/// Fetches and parses a remote XML sitemap recursively (handling `<sitemapindex>`).
async fn collect_sitemap_urls(client: &Client, root_sitemap: &Url) -> AppResult<Vec<Url>> {
    const MAX_SITEMAPS: usize = 64;

    let mut queue = VecDeque::new();
    let mut seen_sitemaps = HashSet::new();
    let mut seen_urls = HashSet::new();
    let mut collected = Vec::new();

    let first = url_utils::normalize_url(root_sitemap);
    seen_sitemaps.insert(first.as_str().to_string());
    queue.push_back(first);

    while let Some(sm_url) = queue.pop_front() {
        if seen_sitemaps.len() > MAX_SITEMAPS {
            break;
        }
        debug!(sitemap = %sm_url, "fetching XML sitemap");
        let resp = client
            .get(sm_url.clone())
            .send()
            .await
            .map_err(|source| AppError::HttpRequest {
                url: sm_url.to_string(),
                source,
            })?;

        if !resp.status().is_success() {
            warn!(sitemap = %sm_url, status = resp.status().as_u16(), "sitemap returned non-2xx");
            continue;
        }

        let xml = resp.text().await.map_err(|source| AppError::HttpRequest {
            url: sm_url.to_string(),
            source,
        })?;

        let parsed = parse_sitemap_xml(sm_url.as_str(), &xml)?;
        for nested in parsed.nested_sitemaps {
            let norm = url_utils::normalize_url(&nested);
            if seen_sitemaps.insert(norm.as_str().to_string()) {
                queue.push_back(norm);
            }
        }
        for page_url in parsed.urls {
            if matches!(page_url.scheme(), "http" | "https") {
                let norm = url_utils::normalize_url(&page_url);
                if seen_urls.insert(norm.as_str().to_string()) {
                    collected.push(norm);
                }
            }
        }
    }

    Ok(collected)
}

/// Fetches all HTML pages listed in a remote XML sitemap (supporting nested sitemapindex).
pub async fn load_from_sitemap(sitemap_url: &Url, config: &AuditConfig) -> AppResult<LoadedSite> {
    let client = build_client(config)?;
    let normalized_sm = url_utils::normalize_url(sitemap_url);
    let raw_urls = collect_sitemap_urls(&client, &normalized_sm).await?;

    let mut urls: Vec<Url> = raw_urls
        .into_iter()
        .filter(|u| !looks_like_static_asset(u))
        .filter(|u| !url_utils::is_excluded(&path_and_query(u), &config.exclude_patterns))
        .collect();

    if let Some(limit) = config.max_pages {
        urls.truncate(limit);
    }

    let base_url = urls
        .first()
        .map(site_origin)
        .unwrap_or_else(|| site_origin(&normalized_sm));

    let pb = make_progress_bar(config.show_progress, Some(urls.len() as u64), "Fetching sitemap pages");
    let semaphore = Arc::new(Semaphore::new(config.concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for url in urls {
        let client = client.clone();
        let sem = Arc::clone(&semaphore);
        let delay = config.delay;
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            match fetch_html_page(&client, &url).await {
                Ok(doc) => doc,
                Err(err) => {
                    warn!(url = %url, error = %err, "failed to fetch sitemap page");
                    None
                }
            }
        });
    }

    let mut pages = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Some(pb) = &pb {
            pb.inc(1);
        }
        if let Ok(Some(doc)) = res {
            pages.push(doc);
        }
    }
    if let Some(pb) = pb {
        pb.finish_and_clear();
    }

    pages.sort_by(|a, b| a.url.cmp(&b.url));

    Ok(LoadedSite {
        mode: "online-sitemap".to_string(),
        target: Some(normalized_sm.to_string()),
        base_url: Some(base_url),
        pages,
    })
}

/// Crawls same-site HTML pages starting from `start_url` (and optional `sitemap`).
pub async fn crawl_online_site(
    start_url: &Url,
    sitemap: Option<&Url>,
    config: &AuditConfig,
) -> AppResult<LoadedSite> {
    let client = build_client(config)?;
    let start_norm = url_utils::normalize_url(start_url);
    let origin = site_origin(&start_norm);

    let mut visited: HashSet<String> = HashSet::new();
    let mut frontier: VecDeque<Url> = VecDeque::new();

    enqueue_if_eligible(
        start_norm.clone(),
        &origin,
        config,
        &mut visited,
        &mut frontier,
    );

    if let Some(sm_url) = sitemap {
        match collect_sitemap_urls(&client, sm_url).await {
            Ok(sm_urls) => {
                for u in sm_urls {
                    enqueue_if_eligible(u, &origin, config, &mut visited, &mut frontier);
                }
            }
            Err(err) => {
                warn!(sitemap = %sm_url, error = %err, "failed to seed crawl from sitemap");
            }
        }
    }

    let pb = make_progress_bar(
        config.show_progress,
        config.max_pages.map(|n| n as u64),
        "Crawling site",
    );

    let concurrency = config.concurrency.max(1);
    let mut pages: Vec<PageDocument> = Vec::new();
    let mut seen_final_urls: HashSet<String> = HashSet::new();

    while !frontier.is_empty() {
        if let Some(limit) = config.max_pages
            && pages.len() >= limit {
                break;
            }

        let remaining = config
            .max_pages
            .map(|limit| limit.saturating_sub(pages.len()))
            .unwrap_or(concurrency);
        let batch_size = remaining.min(concurrency).max(1);

        let mut join_set = JoinSet::new();
        for _ in 0..batch_size {
            let Some(next_url) = frontier.pop_front() else {
                break;
            };
            let client = client.clone();
            let delay = config.delay;
            join_set.spawn(async move {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                let res = fetch_html_page(&client, &next_url).await;
                (next_url, res)
            });
        }

        while let Some(joined) = join_set.join_next().await {
            let Ok((requested_url, fetch_res)) = joined else {
                continue;
            };

            let doc = match fetch_res {
                Ok(Some(doc)) => doc,
                Ok(None) => continue,
                Err(err) => {
                    warn!(url = %requested_url, error = %err, "failed to fetch crawled page");
                    continue;
                }
            };

            // Avoid duplicate storage when two URLs redirect to the same final URL.
            if !seen_final_urls.insert(doc.url.clone()) {
                continue;
            }

            if let Some(pb) = &pb {
                pb.inc(1);
            }

            // Only follow links from successful same-site HTML responses.
            let is_ok = doc.http_status.map(|s| (200..400).contains(&s)).unwrap_or(true);
            if is_ok
                && let Ok(base_for_links) = Url::parse(&doc.url)
                    && url_utils::is_same_site(&origin, &base_for_links) {
                        for discovered in extract_internal_links(&doc.html, &base_for_links) {
                            enqueue_if_eligible(
                                discovered,
                                &origin,
                                config,
                                &mut visited,
                                &mut frontier,
                            );
                        }
                    }

            pages.push(doc);
            if let Some(limit) = config.max_pages
                && pages.len() >= limit {
                    break;
                }
        }
    }

    if let Some(pb) = pb {
        pb.finish_and_clear();
    }

    pages.sort_by(|a, b| a.url.cmp(&b.url));

    Ok(LoadedSite {
        mode: "online-crawl".to_string(),
        target: Some(start_norm.to_string()),
        base_url: Some(origin),
        pages,
    })
}

fn enqueue_if_eligible(
    url: Url,
    origin: &Url,
    config: &AuditConfig,
    visited: &mut HashSet<String>,
    frontier: &mut VecDeque<Url>,
) {
    if !matches!(url.scheme(), "http" | "https") {
        return;
    }
    if !url_utils::is_same_site(origin, &url) {
        return;
    }
    if looks_like_static_asset(&url) {
        return;
    }
    let norm = url_utils::normalize_url(&url);
    if url_utils::is_excluded(&path_and_query(&norm), &config.exclude_patterns) {
        return;
    }
    if visited.insert(norm.as_str().to_string()) {
        frontier.push_back(norm);
    }
}

fn extract_internal_links(html: &str, page_url: &Url) -> Vec<Url> {
    let document = Html::parse_document(html);
    let mut links = Vec::new();
    for el in document.select(link_selector()) {
        let Some(raw_href) = el.value().attr("href") else {
            continue;
        };
        let href = raw_href.trim();
        if href.is_empty()
            || href.starts_with('#')
            || href.starts_with("javascript:")
            || href.starts_with("mailto:")
            || href.starts_with("tel:")
        {
            continue;
        }
        if let Ok(resolved) = page_url.join(href) {
            links.push(resolved);
        }
    }
    links
}

fn make_progress_bar(enabled: bool, len: Option<u64>, msg: &str) -> Option<ProgressBar> {
    if !enabled {
        return None;
    }
    let pb = match len {
        Some(total) => ProgressBar::new(total),
        None => ProgressBar::new_spinner(),
    };
    let template = if len.is_some() {
        "{spinner:.cyan} {msg} [{bar:30.cyan/blue}] {pos}/{len}"
    } else {
        "{spinner:.cyan} {msg} ({pos} pages)"
    };
    if let Ok(style) = ProgressStyle::with_template(template) {
        pb.set_style(style);
    }
    pb.set_message(msg.to_string());
    Some(pb)
}
