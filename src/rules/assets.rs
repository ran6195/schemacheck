//! Optional asset existence verification (`--check-assets`) for `image` and `logo`
//! URLs referenced in JSON-LD (local filesystem in `--dir` mode, HTTP HEAD/GET online).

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
use crate::model::{Finding, PageAudit, PageDocument, RuleCategory, Severity};
use crate::rules::extract_urls_from_value;
use crate::url_utils;

/// A single asset URL reference discovered inside a page's JSON-LD.
#[derive(Debug, Clone)]
struct AssetRef {
    page_idx: usize,
    page_url: String,
    local_file: Option<PathBuf>,
    schema_type: Option<String>,
    json_path: String,
    raw_url: String,
    field: &'static str,
}

#[derive(Debug, Clone)]
enum AssetStatus {
    Ok,
    Broken(String),
}

/// Checks that `image` and `logo` URLs declared in JSON-LD exist, appending
/// `ASSET_BROKEN` findings directly onto the corresponding [`PageAudit`] entries.
pub async fn check_assets(
    config: &AuditConfig,
    extracted_pages: &[(PageDocument, ExtractedPage)],
    base_url: Option<&Url>,
    page_audits: &mut [PageAudit],
) {
    let mut refs: Vec<AssetRef> = Vec::new();
    for (page_idx, (page, extracted)) in extracted_pages.iter().enumerate() {
        if page_audits.get(page_idx).is_none_or(|a| a.skipped) {
            continue;
        }
        for node in &extracted.jsonld.nodes {
            for &field in &["image", "logo"] {
                let Some(val) = node.raw.get(field) else {
                    continue;
                };
                let urls = extract_urls_from_value(val, &extracted.jsonld);
                for raw_url in urls {
                    refs.push(AssetRef {
                        page_idx,
                        page_url: page.url.clone(),
                        local_file: page.local_file.clone(),
                        schema_type: node.types.first().cloned(),
                        json_path: format!(
                            "block[{}]:{}.{field}",
                            node.block_index, node.json_path
                        ),
                        raw_url,
                        field,
                    });
                }
            }
        }
    }

    if refs.is_empty() {
        return;
    }

    let statuses: HashMap<String, AssetStatus> = match &config.input {
        AuditInput::OfflineDir { dir, .. } => check_offline_assets(dir, base_url, &refs),
        _ => check_online_assets(config, &refs).await,
    };

    // Deduplicate findings per (page_idx, json_path, raw_url)
    let mut seen: BTreeSet<(usize, String, String)> = BTreeSet::new();
    for asset_ref in refs {
        if let Some(AssetStatus::Broken(reason)) = statuses.get(&asset_ref.raw_url)
            && seen.insert((
                asset_ref.page_idx,
                asset_ref.json_path.clone(),
                asset_ref.raw_url.clone(),
            ))
            && let Some(audit) = page_audits.get_mut(asset_ref.page_idx)
        {
            audit.findings.push(Finding {
                code: "ASSET_BROKEN".to_string(),
                severity: Severity::Error,
                category: RuleCategory::Adherence,
                page_url: asset_ref.page_url,
                schema_type: asset_ref.schema_type,
                json_path: Some(asset_ref.json_path),
                message: format!(
                    "L'asset '{}' dichiarato nel JSON-LD non è raggiungibile o non esiste ({reason}).",
                    asset_ref.field
                ),
                expected: Some("Risorsa immagine/logo esistente (HTTP 200 o file locale presente)".to_string()),
                found: Some(asset_ref.raw_url),
                hint: Some(
                    "Verifica il percorso dell'immagine o aggiorna l'URL nel JSON-LD."
                        .to_string(),
                ),
            });
        }
    }
}

fn check_offline_assets(
    dir: &Path,
    base_url: Option<&Url>,
    refs: &[AssetRef],
) -> HashMap<String, AssetStatus> {
    let mut results = HashMap::new();
    for r in refs {
        if results.contains_key(&r.raw_url) {
            continue;
        }
        let status = match resolve_local_asset_path(dir, base_url, r.local_file.as_deref(), &r.raw_url) {
            Some(local_path) => {
                if local_path.is_file() {
                    AssetStatus::Ok
                } else {
                    AssetStatus::Broken(format!("file locale mancante: {}", local_path.display()))
                }
            }
            // External CDN/third-party URL in offline mode: don't make unexpected network calls.
            None => AssetStatus::Ok,
        };
        results.insert(r.raw_url.clone(), status);
    }

    results
}

fn resolve_local_asset_path(
    dir: &Path,
    base_url: Option<&Url>,
    local_file: Option<&Path>,
    raw: &str,
) -> Option<PathBuf> {
    if let Ok(parsed) = Url::parse(raw) {
        if !matches!(parsed.scheme(), "http" | "https") {
            return None;
        }
        // Only check locally if it belongs to the site's base_url (or no external host).
        let base = base_url?;
        if !url_utils::is_same_site(base, &parsed) {
            return None;
        }
        let rel = percent_decode_basic(parsed.path()).trim_start_matches('/').to_string();
        if rel.is_empty() {
            return None;
        }
        return Some(dir.join(rel));
    }

    let without_query = raw.split('?').next().unwrap_or(raw);
    let without_frag = without_query.split('#').next().unwrap_or(without_query);
    let trimmed = percent_decode_basic(without_frag.trim());
    if trimmed.is_empty() {
        return None;
    }

    // For `--link-mode relative` (e.g. `../images/logo.png` inside a subdirectory),
    // check relative to the page's own directory first.
    if !trimmed.starts_with('/')
        && let Some(page_dir) = local_file.and_then(Path::parent)
    {
        let page_rel = normalize_fs_path(&page_dir.join(&trimmed));
        if page_rel.is_file() {
            return Some(page_rel);
        }
    }

    let rel = trimmed.trim_start_matches('/');
    if rel.is_empty() {
        return None;
    }
    Some(dir.join(rel))
}

fn normalize_fs_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

async fn check_online_assets(
    config: &AuditConfig,
    refs: &[AssetRef],
) -> HashMap<String, AssetStatus> {
    let Ok(client) = Client::builder()
        .user_agent(&config.user_agent)
        .timeout(config.timeout)
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
    else {
        return HashMap::new();
    };

    // Deduplicate remote URLs to avoid redundant HEAD requests across pages (e.g. site logo)
    let mut unique_urls: BTreeMap<String, Url> = BTreeMap::new();
    let mut results: HashMap<String, AssetStatus> = HashMap::new();

    for r in refs {
        if unique_urls.contains_key(&r.raw_url) || results.contains_key(&r.raw_url) {
            continue;
        }
        match Url::parse(&r.raw_url) {
            Ok(parsed) if matches!(parsed.scheme(), "http" | "https") => {
                unique_urls.insert(r.raw_url.clone(), parsed);
            }
            _ => {
                // Invalid URL is already flagged by FIELD_INVALID_URL
                results.insert(r.raw_url.clone(), AssetStatus::Ok);
            }
        }
    }

    let sem = Arc::new(Semaphore::new(config.concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for (raw, parsed) in unique_urls {
        let client = client.clone();
        let sem = Arc::clone(&sem);
        let delay = config.delay;
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let status = probe_remote_asset(&client, &parsed).await;
            (raw, status)
        });
    }

    while let Some(joined) = join_set.join_next().await {
        if let Ok((raw, status)) = joined {
            results.insert(raw, status);
        }
    }

    results
}

async fn probe_remote_asset(client: &Client, url: &Url) -> AssetStatus {
    debug!(asset = %url, "probing remote JSON-LD asset");
    match client.head(url.clone()).send().await {
        Ok(resp) if resp.status().is_success() => AssetStatus::Ok,
        Ok(resp) if resp.status().as_u16() == 405 || resp.status().as_u16() == 403 => {
            // Some servers/CDNs reject HEAD with 403/405; fall back to lightweight ranged GET.
            match client
                .get(url.clone())
                .header(reqwest::header::RANGE, "bytes=0-0")
                .send()
                .await
            {
                Ok(get_resp)
                    if get_resp.status().is_success() || get_resp.status().as_u16() == 206 =>
                {
                    AssetStatus::Ok
                }
                Ok(get_resp) => AssetStatus::Broken(format!("HTTP {}", get_resp.status().as_u16())),
                Err(err) => AssetStatus::Broken(err.to_string()),
            }
        }
        Ok(resp) => AssetStatus::Broken(format!("HTTP {}", resp.status().as_u16())),
        Err(err) => AssetStatus::Broken(err.to_string()),
    }
}

fn percent_decode_basic(s: &str) -> String {
    s.replace("%20", " ")
}
