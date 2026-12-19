//! Offline static directory loader for local HTML exports (e.g. `joomla2static`, Astro, Hugo).

use std::path::{Path, PathBuf};

use scraper::Html;
use serde_json::Value;
use url::Url;
use walkdir::WalkDir;

use crate::cli::AuditConfig;
use crate::error::{AppError, AppResult};
use crate::extract::{jsonld, page_facts};
use crate::model::{PageDocument, PageOrigin};
use crate::source::LoadedSite;
use crate::url_utils;

/// Internal report filenames that should never be audited as site pages.
const IGNORED_HTML_FILES: &[&str] = &["schema-report.html", "migration-report.html"];

/// Recursively copies all files from `src` into `dst` (excluding `.git`),
/// refusing if `dst` is equal to or nested inside `src`.
pub fn copy_site_dir(src: &Path, dst: &Path) -> AppResult<usize> {
    if !src.is_dir() {
        return Err(AppError::InvalidDirectory {
            path: src.to_path_buf(),
        });
    }

    let src_canon = std::fs::canonicalize(src).map_err(|source| AppError::Io {
        path: src.to_path_buf(),
        source,
    })?;

    // Resolve destination path to guard against copying `src` into itself or a subdirectory of `src`.
    let dst_abs = if dst.exists() {
        std::fs::canonicalize(dst).map_err(|source| AppError::Io {
            path: dst.to_path_buf(),
            source,
        })?
    } else if dst.is_absolute() {
        dst.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|source| AppError::Io {
                path: dst.to_path_buf(),
                source,
            })?
            .join(dst)
    };

    if dst_abs == src_canon || dst_abs.starts_with(&src_canon) {
        return Err(AppError::InvalidConfig(format!(
            "`--copy` destination '{}' cannot be inside or equal to source directory '{}'",
            dst.display(),
            src.display()
        )));
    }

    std::fs::create_dir_all(dst).map_err(|source| AppError::Io {
        path: dst.to_path_buf(),
        source,
    })?;

    let mut copied_files = 0usize;
    for entry in WalkDir::new(src)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !(e.depth() > 0 && e.file_type().is_dir() && name == ".git")
        })
    {
        let entry = entry.map_err(|err| AppError::InvalidConfig(err.to_string()))?;
        let rel = entry.path().strip_prefix(src).unwrap_or(entry.path());
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target_path = dst.join(rel);

        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&target_path).map_err(|source| AppError::Io {
                path: target_path,
                source,
            })?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target_path.parent() {
                std::fs::create_dir_all(parent).map_err(|source| AppError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
            std::fs::copy(entry.path(), &target_path).map_err(|source| AppError::Io {
                path: target_path,
                source,
            })?;
            copied_files += 1;
        }
    }

    Ok(copied_files)
}

/// Walks `dir` for `.html` files and builds [`PageDocument`] entries.
///
/// If `base_url` is `None`, attempts to auto-detect `source_url` from a `migration-report.json`
/// in `dir` when present.
pub async fn load_offline_dir(
    dir: &Path,
    base_url: Option<&Url>,
    config: &AuditConfig,
) -> AppResult<LoadedSite> {
    if !dir.is_dir() {
        return Err(AppError::InvalidDirectory {
            path: dir.to_path_buf(),
        });
    }

    let mut resolved_base_url = match base_url {
        Some(url) => Some(normalize_base_url(url)),
        None => detect_base_url_from_migration_report(dir).await,
    };

    let mut html_files: Vec<PathBuf> = WalkDir::new(dir)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            // Skip hidden directories like `.git` or `.next`, but never skip the root `dir` itself.
            !(entry.depth() > 0 && entry.file_type().is_dir() && name.starts_with('.'))
        })
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.into_path())
        .filter(|path| is_auditable_html_file(path))
        .collect();

    html_files.sort();

    let mut pages = Vec::new();
    for file_path in html_files {
        let rel = file_path.strip_prefix(dir).unwrap_or(&file_path);
        let site_path = rel_path_to_site_path(rel);

        if url_utils::is_excluded(&site_path, &config.exclude_patterns) {
            continue;
        }

        if let Some(limit) = config.max_pages
            && pages.len() >= limit {
                break;
            }

        let bytes = tokio::fs::read(&file_path)
            .await
            .map_err(|source| AppError::Io {
                path: file_path.clone(),
                source,
            })?;
        let html = String::from_utf8_lossy(&bytes).into_owned();

        let url = match &resolved_base_url {
            Some(base) => join_base_and_path(base, &site_path),
            None => site_path.clone(),
        };

        pages.push(PageDocument {
            url,
            path: site_path,
            local_file: Some(file_path),
            http_status: None,
            origin: PageOrigin::Offline,
            html,
        });
    }

    if resolved_base_url.is_none()
        && let Some(inferred) = detect_base_url_from_pages(&pages)
    {
        for page in &mut pages {
            page.url = join_base_and_path(&inferred, &page.path);
        }
        resolved_base_url = Some(inferred);
    }

    Ok(LoadedSite {
        mode: "offline-dir".to_string(),
        target: Some(dir.display().to_string()),
        base_url: resolved_base_url,
        pages,
    })
}

fn is_auditable_html_file(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if IGNORED_HTML_FILES
        .iter()
        .any(|ignored| file_name.eq_ignore_ascii_case(ignored))
    {
        return false;
    }
    matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("html" | "htm")
    )
}

/// Converts a relative file path (e.g. `contatti/index.html` or `about.html`)
/// into a canonical site-relative URL path (`/contatti/`, `/about.html`, `/`).
fn rel_path_to_site_path(rel: &Path) -> String {
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str().map(ToString::to_string))
        .collect();

    if parts.is_empty() {
        return "/".to_string();
    }

    if let Some(last) = parts.last()
        && (last.eq_ignore_ascii_case("index.html") || last.eq_ignore_ascii_case("index.htm")) {
            if parts.len() == 1 {
                return "/".to_string();
            }
            return format!("/{}/", parts[..parts.len() - 1].join("/"));
        }

    format!("/{}", parts.join("/"))
}

fn normalize_base_url(url: &Url) -> Url {
    let mut base = url_utils::normalize_url(url);
    base.set_query(None);
    if !base.path().ends_with('/') {
        let p = format!("{}/", base.path());
        base.set_path(&p);
    }
    base
}

fn join_base_and_path(base: &Url, site_path: &str) -> String {
    let base_str = base.as_str().trim_end_matches('/');
    let rel = site_path.trim_start_matches('/');
    if rel.is_empty() {
        format!("{base_str}/")
    } else {
        format!("{base_str}/{rel}")
    }
}

async fn detect_base_url_from_migration_report(dir: &Path) -> Option<Url> {
    let report_path = dir.join("migration-report.json");
    let raw = tokio::fs::read_to_string(&report_path).await.ok()?;
    let json: Value = serde_json::from_str(&raw).ok()?;

    let candidate = json
        .get("source_url")
        .or_else(|| json.get("base_url"))
        .or_else(|| json.get("site_url"))
        .and_then(Value::as_str)?;

    AuditConfig::parse_http_url(candidate)
        .ok()
        .map(|u| normalize_base_url(&u))
}

/// Fallback auto-detection for `--dir` when neither `--base-url` nor `migration-report.json`
/// is present: inspects `<link rel="canonical">`, `og:url`, or JSON-LD `WebSite.url`
/// from the homepage (or first non-redirect pages) and returns its origin.
fn detect_base_url_from_pages(pages: &[PageDocument]) -> Option<Url> {
    let mut ordered: Vec<&PageDocument> = Vec::new();
    if let Some(home) = pages.iter().find(|p| p.path == "/") {
        ordered.push(home);
    }
    for page in pages.iter().take(15) {
        if page.path != "/" {
            ordered.push(page);
        }
    }

    // 1. Prefer `<link rel="canonical">` or `og:url`
    for page in &ordered {
        let doc = Html::parse_document(&page.html);
        let facts = page_facts::extract_page_facts(&doc);
        if facts.is_meta_refresh_redirect {
            continue;
        }
        for candidate in [facts.canonical.as_deref(), facts.og_url.as_deref()]
            .into_iter()
            .flatten()
        {
            if let Ok(parsed) = AuditConfig::parse_http_url(candidate) {
                return Some(extract_origin(&parsed));
            }
        }
    }

    // 2. Fallback to JSON-LD `WebSite.url`
    for page in &ordered {
        let doc = Html::parse_document(&page.html);
        let extracted = jsonld::extract_jsonld(&doc);
        for node in &extracted.nodes {
            let is_website = node
                .types
                .iter()
                .any(|t| jsonld::normalize_schema_type(t).eq_ignore_ascii_case("WebSite"));
            if is_website
                && let Some(raw_url) = node.raw.get("url").and_then(Value::as_str)
                && let Ok(parsed) = AuditConfig::parse_http_url(raw_url)
            {
                return Some(extract_origin(&parsed));
            }
        }
    }

    None
}

fn extract_origin(url: &Url) -> Url {
    let mut origin = url.clone();
    origin.set_path("/");
    origin.set_query(None);
    origin.set_fragment(None);
    origin
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_relative_html_paths_to_site_paths() {
        assert_eq!(rel_path_to_site_path(Path::new("index.html")), "/");
        assert_eq!(
            rel_path_to_site_path(Path::new("contatti/index.html")),
            "/contatti/"
        );
        assert_eq!(
            rel_path_to_site_path(Path::new("blog/post-1.html")),
            "/blog/post-1.html"
        );
    }
}
