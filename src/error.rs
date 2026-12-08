//! Typed error definitions for `schemacheck`.

use std::path::PathBuf;

use thiserror::Error;

/// Convenience result alias used across the crate.
pub type AppResult<T> = Result<T, AppError>;

/// Top-level error enum for CLI validation, page loading, parsing, and reporting.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("invalid URL '{input}': {source}")]
    InvalidUrl {
        input: String,
        #[source]
        source: url::ParseError,
    },

    #[error("unsupported URL scheme '{scheme}' in '{url}' (only http and https are supported)")]
    UnsupportedScheme { url: String, scheme: String },

    #[error("URL '{url}' is missing a host")]
    MissingHost { url: String },

    #[error("invalid exclude regex '{pattern}': {source}")]
    InvalidRegex {
        pattern: String,
        #[source]
        source: regex::Error,
    },

    #[error("invalid CLI configuration: {0}")]
    InvalidConfig(String),

    #[error("input directory '{path}' does not exist or is not a directory")]
    InvalidDirectory { path: PathBuf },

    #[error("HTTP request failed for '{url}': {source}")]
    HttpRequest {
        url: String,
        #[source]
        source: reqwest::Error,
    },

    #[error("failed to parse sitemap XML from '{url}': {message}")]
    SitemapParse { url: String, message: String },

    #[error("I/O error at '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("failed to parse config file '{path}': {message}")]
    ConfigParse { path: PathBuf, message: String },
}
