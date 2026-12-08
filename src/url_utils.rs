//! URL normalization, same-site comparison, and exclusion helpers.

use regex::Regex;
use url::Url;

/// Normalizes a URL for deduplication (removes fragments, lowercases host, trims default ports).
pub fn normalize_url(url: &Url) -> Url {
    let mut normalized = url.clone();
    normalized.set_fragment(None);
    if normalized.path().is_empty() {
        normalized.set_path("/");
    }
    normalized
}

/// Returns `true` if `candidate` belongs to the same site as `origin`
/// (treating `www.` and apex domains as equivalent).
pub fn is_same_site(origin: &Url, candidate: &Url) -> bool {
    match (origin.host_str(), candidate.host_str()) {
        (Some(a), Some(b)) => strip_www(a).eq_ignore_ascii_case(strip_www(b)),
        _ => false,
    }
}

/// Strips a leading `www.` prefix (case-insensitive) from a host string.
pub fn strip_www(host: &str) -> &str {
    host.strip_prefix("www.")
        .or_else(|| host.strip_prefix("WWW."))
        .unwrap_or(host)
}

/// Returns `true` if the URL's path (and optional query) matches any user exclude pattern.
pub fn is_excluded(path_and_query: &str, patterns: &[Regex]) -> bool {
    patterns.iter().any(|re| re.is_match(path_and_query))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_compares_same_site() {
        let a = Url::parse("https://www.example.com/contatti/#form").unwrap();
        let b = Url::parse("https://example.com/chi-siamo/").unwrap();
        let c = Url::parse("https://other.org/").unwrap();

        assert_eq!(normalize_url(&a).as_str(), "https://www.example.com/contatti/");
        assert!(is_same_site(&a, &b));
        assert!(!is_same_site(&a, &c));
    }
}
