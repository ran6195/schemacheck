//! Unified page loading from online sites, sitemaps, or local static directories.

pub mod offline;
pub mod online;

use url::Url;

use crate::cli::{AuditConfig, AuditInput};
use crate::error::AppResult;
use crate::model::PageDocument;

/// Loaded batch of HTML pages plus resolved site metadata.
#[derive(Debug, Clone)]
pub struct LoadedSite {
    pub mode: String,
    pub target: Option<String>,
    pub base_url: Option<Url>,
    pub pages: Vec<PageDocument>,
}

/// Loads HTML pages according to the selected [`AuditInput`] mode.
pub async fn load_pages(config: &AuditConfig) -> AppResult<LoadedSite> {
    match &config.input {
        AuditInput::SingleUrl(url) => online::load_single_url(url, config).await,
        AuditInput::OnlineCrawl { start_url, sitemap } => {
            online::crawl_online_site(start_url, sitemap.as_ref(), config).await
        }
        AuditInput::SitemapOnly(sitemap_url) => {
            online::load_from_sitemap(sitemap_url, config).await
        }
        AuditInput::OfflineDir { dir, base_url } => {
            offline::load_offline_dir(dir, base_url.as_ref(), config).await
        }
    }
}
