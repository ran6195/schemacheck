use std::collections::{HashMap, HashSet};
use std::fs;
use std::time::Duration;

use clap::Parser;
use schemacheck::cli::{AuditConfig, AuditInput, CliArgs, FailOn, OutputFormat};
use schemacheck::{diff, run_audit, should_fail};
use tempfile::TempDir;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn make_config(input: AuditInput, report_dir: Option<std::path::PathBuf>) -> AuditConfig {
    AuditConfig {
        input,
        output_report_dir: report_dir,
        check_assets: false,
        exclude_patterns: Vec::new(),
        max_pages: None,
        concurrency: 4,
        timeout: Duration::from_secs(10),
        delay: Duration::ZERO,
        user_agent: "schemacheck-test/0.1".to_string(),
        fail_on: FailOn::Error,
        ignore_rules: HashSet::new(),
        severity_overrides: HashMap::new(),
        output_format: OutputFormat::Text,
        show_progress: false,
        loaded_config_path: None,
    }
}

#[tokio::test]
async fn offline_dir_audit_detects_syntax_adherence_and_cross_page_issues() {
    let site_dir = TempDir::new().expect("site temp dir");
    let report_dir = TempDir::new().expect("report temp dir");

    // Simulate joomla2static migration-report.json for base_url auto-detection
    fs::write(
        site_dir.path().join("migration-report.json"),
        r#"{"source_url": "https://esempio.it"}"#,
    )
    .unwrap();

    // 1. Clean homepage with valid WebSite + Organization + WebPage (including HTML entities)
    fs::write(
        site_dir.path().join("index.html"),
        r#"<!doctype html>
        <html lang="it">
        <head>
          <title>L'azienda &amp; Soluzioni Industriali</title>
          <meta name="description" content="Produciamo componenti industriali a Milano.">
          <link rel="canonical" href="https://esempio.it/">
          <script type="application/ld+json">
          {
            "@context": "https://schema.org",
            "@graph": [
              {
                "@type": "Organization",
                "@id": "https://esempio.it/#org",
                "name": "Acme Srl",
                "url": "https://esempio.it/",
                "telephone": "+39 02 111111",
                "email": "info@esempio.it",
                "vatID": "IT12345678901"
              },
              {
                "@type": "WebSite",
                "@id": "https://esempio.it/#website",
                "name": "Acme Srl",
                "url": "https://esempio.it/",
                "inLanguage": "it-IT"
              },
              {
                "@type": "WebPage",
                "@id": "https://esempio.it/#webpage",
                "name": "L&#8217;azienda &amp; Soluzioni Industriali",
                "url": "https://esempio.it/",
                "inLanguage": "it-IT",
                "description": "Produciamo componenti industriali a Milano.",
                "publisher": { "@id": "https://esempio.it/#org" }
              }
            ]
          }
          </script>
        </head>
        <body>
          <h1>L'azienda &amp; Soluzioni Industriali</h1>
          <p>Produciamo componenti industriali a Milano. Tel <a href="tel:+3902111111">+39 02 111111</a>,
          <a href="mailto:info@esempio.it">info@esempio.it</a>, P.IVA IT12345678901.</p>
        </body>
        </html>"#,
    )
    .unwrap();

    // 2. Contact / FAQ / Product page with multiple intentional errors
    fs::create_dir_all(site_dir.path().join("contatti")).unwrap();
    fs::write(
        site_dir.path().join("contatti/index.html"),
        r#"<!doctype html>
        <html lang="it">
        <head>
          <title>Contatti e FAQ</title>
          <link rel="canonical" href="https://esempio.it/contatti/">
          <script type="application/ld+json">
          {
            "@context": "https://schema.org",
            "@graph": [
              {
                "@type": "Organization",
                "@id": "https://esempio.it/#org",
                "name": "Acme Srl",
                "url": "https://esempio.it/",
                "telephone": "+39 02 999999"
              },
              {
                "@type": "WebPage",
                "name": "Titolo Completamente Diverso",
                "url": "https://staging.esempio.it/contatti/",
                "inLanguage": "en-US",
                "author": { "@id": "https://esempio.it/#missing-author" }
              },
              {
                "@type": "FAQPage",
                "mainEntity": [
                  {
                    "@type": "Question",
                    "name": "Domanda segreta non presente nella pagina?",
                    "acceptedAnswer": {
                      "@type": "Answer",
                      "text": "Risposta nascosta invisibile."
                    }
                  }
                ]
              },
              {
                "@type": "FAQPage",
                "mainEntity": [
                  {
                    "@type": "Question",
                    "name": "Scrivici per informazioni sui nostri servizi",
                    "acceptedAnswer": {
                      "@type": "Answer",
                      "text": "Prezzo listino: 49,00 EUR."
                    }
                  }
                ]
              },
              {
                "@type": "Product",
                "name": "Contatti e FAQ",
                "offers": {
                  "@type": "Offer",
                  "price": "199.90",
                  "priceCurrency": "EUR"
                }
              }
            ]
          }
          </script>
        </head>
        <body>
          <h1>Contatti e FAQ</h1>
          <p>Scrivici per informazioni sui nostri servizi. Prezzo listino: 49,00 EUR.</p>
        </body>
        </html>"#,
    )
    .unwrap();

    // 3. Noindex page that should be skipped
    fs::write(
        site_dir.path().join("grazie.html"),
        r#"<!doctype html><html><head><meta name="robots" content="noindex, nofollow"><title>Grazie</title></head><body><h1>Grazie</h1></body></html>"#,
    )
    .unwrap();

    // 4. Meta-refresh redirect stub that should be skipped
    fs::write(
        site_dir.path().join("old.html"),
        r#"<!doctype html><html><head><meta http-equiv="refresh" content="0; url=/contatti/"></head><body>Redirecting...</body></html>"#,
    )
    .unwrap();

    let cfg = make_config(
        AuditInput::OfflineDir {
            dir: site_dir.path().to_path_buf(),
            base_url: None,
        },
        Some(report_dir.path().to_path_buf()),
    );

    let report = run_audit(&cfg).await.expect("offline audit succeeds");

    assert_eq!(report.mode, "offline-dir");
    assert_eq!(report.base_url.as_deref(), Some("https://esempio.it/"));
    assert_eq!(report.summary.pages_total, 4);
    assert_eq!(report.summary.pages_audited, 2);
    assert_eq!(report.summary.pages_skipped, 2);
    assert_eq!(report.summary.pages_with_jsonld, 2);
    assert!(should_fail(&report, FailOn::Error));

    // Homepage should be clean (HTML entities decoded cleanly -> no MATCH_HEADLINE false positive)
    let home = report
        .pages
        .iter()
        .find(|p| p.path == "/")
        .expect("home page audited");
    assert!(
        home.findings
            .iter()
            .all(|f| f.severity == schemacheck::model::Severity::Info),
        "unexpected findings on clean home: {:?}",
        home.findings
    );

    let codes = &report.summary.findings_by_code;
    assert!(codes.contains_key("GRAPH_DANGLING_ID"));
    assert!(codes.contains_key("DUPLICATE_SCHEMA_TYPE"));
    assert!(codes.contains_key("MATCH_URL_CANONICAL"));
    assert!(codes.contains_key("MATCH_HEADLINE"));
    assert!(codes.contains_key("MATCH_LANGUAGE"));
    assert!(codes.contains_key("MATCH_FAQ_VISIBLE"));
    assert!(codes.contains_key("MATCH_PRICE_VISIBLE"));
    assert!(codes.contains_key("MATCH_CONTACT_VISIBLE"));
    assert!(codes.contains_key("SITE_ORG_CONFLICT"));
    assert!(codes.contains_key("SITE_FOREIGN_DOMAIN"));

    // Verify both report files were created and non-empty
    let json_report = fs::read_to_string(report_dir.path().join("schema-report.json")).unwrap();
    let html_report = fs::read_to_string(report_dir.path().join("schema-report.html")).unwrap();
    assert!(json_report.contains("SITE_ORG_CONFLICT"));
    assert!(html_report.contains("report-data"));
    assert!(html_report.contains("SITE_FOREIGN_DOMAIN"));
}

#[tokio::test]
async fn offline_check_assets_and_ignore_rule_work() {
    let site_dir = TempDir::new().expect("site temp dir");
    fs::create_dir_all(site_dir.path().join("img")).unwrap();
    fs::write(site_dir.path().join("img/ok.png"), b"fake-png").unwrap();

    fs::write(
        site_dir.path().join("index.html"),
        r#"<!doctype html>
        <html lang="it">
        <head>
          <title>Evento &amp; Video</title>
          <meta property="article:published_time" content="2026-01-10T09:00:00+01:00">
          <script type="application/ld+json">
          {
            "@context": "https://schema.org",
            "@graph": [
              {
                "@type": "Organization",
                "name": "Acme",
                "url": "https://esempio.it/",
                "logo": "https://esempio.it/img/ok.png"
              },
              {
                "@type": "Article",
                "headline": "Evento & Video",
                "author": { "@type": "Person", "name": "Mario Rossi" },
                "datePublished": "2026-02-20",
                "image": "https://esempio.it/img/missing.jpg"
              },
              {
                "@type": "Event",
                "name": "Conferenza Rust"
              },
              {
                "@type": "VideoObject",
                "name": "Demo"
              }
            ]
          }
          </script>
        </head>
        <body>
          <h1>Evento &amp; Video</h1>
          <img src="/img/missing.jpg" alt="missing">
          <time datetime="2026-01-10">10 gennaio 2026</time>
        </body>
        </html>"#,
    )
    .unwrap();

    let mut cfg = make_config(
        AuditInput::OfflineDir {
            dir: site_dir.path().to_path_buf(),
            base_url: Some(Url::parse("https://esempio.it").unwrap()),
        },
        None,
    );
    cfg.check_assets = true;

    let report = run_audit(&cfg).await.expect("audit with assets succeeds");
    assert_eq!(report.summary.findings_by_code.get("ASSET_BROKEN"), Some(&1));
    assert!(report.summary.findings_by_code.contains_key("MATCH_DATE_VISIBLE"));
    assert!(report.summary.findings_by_code.contains_key("SCHEMA_REQUIRED_FIELD"));

    // Now ignore ASSET_BROKEN and SCHEMA_REQUIRED_FIELD
    cfg.ignore_rules.insert("ASSET_BROKEN".to_string());
    cfg.ignore_rules.insert("SCHEMA_REQUIRED_FIELD".to_string());
    let filtered = run_audit(&cfg).await.expect("filtered audit succeeds");
    assert!(!filtered.summary.findings_by_code.contains_key("ASSET_BROKEN"));
    assert!(!filtered.summary.findings_by_code.contains_key("SCHEMA_REQUIRED_FIELD"));
    assert_eq!(filtered.summary.errors, 0);
}

#[tokio::test]
async fn online_crawl_sitemap_and_asset_check_via_wiremock() {
    let server = MockServer::start().await;
    let base = server.uri();

    let home_html = format!(
        r#"<!doctype html>
        <html lang="it">
        <head>
          <title>Home Blog</title>
          <link rel="canonical" href="{base}/">
          <script type="application/ld+json">
          {{
            "@context": "https://schema.org",
            "@type": "WebPage",
            "name": "Home Blog",
            "url": "{base}/",
            "image": "{base}/img/hero.jpg"
          }}
          </script>
        </head>
        <body>
          <h1>Home Blog</h1>
          <img src="/img/hero.jpg" alt="Hero">
          <a href="/articolo/">Leggi l'articolo</a>
          <a href="/logo.png">Logo</a>
        </body>
        </html>"#
    );

    let article_html = format!(
        r#"<!doctype html>
        <html lang="it">
        <head>
          <title>Guida Rust JSON-LD</title>
          <link rel="canonical" href="{base}/articolo/">
          <script type="application/ld+json">
          {{
            "@context": "https://schema.org",
            "@type": "Article",
            "headline": "Guida Rust JSON-LD",
            "datePublished": "data-non-valida",
            "image": "{base}/img/404.jpg",
            "mainEntityOfPage": "{base}/articolo/"
          }}
          </script>
        </head>
        <body>
          <h1>Guida Rust JSON-LD</h1>
          <img src="/img/404.jpg" alt="Broken">
          <p>Contenuto dell'articolo.</p>
        </body>
        </html>"#
    );

    let sitemap_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
        <urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
          <url><loc>{base}/</loc></url>
          <url><loc>{base}/articolo/</loc></url>
        </urlset>"#
    );

    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(home_html, "text/html; charset=utf-8"))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/articolo/"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(article_html, "text/html; charset=utf-8"),
        )
        .mount(&server)
        .await;

    Mock::given(method("HEAD"))
        .and(path("/img/hero.jpg"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    Mock::given(method("HEAD"))
        .and(path("/img/404.jpg"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/sitemap.xml"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(sitemap_xml, "application/xml"))
        .mount(&server)
        .await;

    // 1. Test online crawl discovering `/articolo/` + checking assets via HTTP HEAD
    let mut crawl_cfg = make_config(
        AuditInput::OnlineCrawl {
            start_url: Url::parse(&format!("{base}/")).unwrap(),
            sitemap: None,
        },
        None,
    );
    crawl_cfg.check_assets = true;

    let crawl_report = run_audit(&crawl_cfg).await.expect("crawl succeeds");
    assert_eq!(crawl_report.mode, "online-crawl");
    assert_eq!(crawl_report.summary.pages_audited, 2);
    assert!(crawl_report.summary.findings_by_code.contains_key("FIELD_INVALID_DATE"));
    assert!(crawl_report.summary.findings_by_code.contains_key("SCHEMA_REQUIRED_FIELD"));
    assert_eq!(crawl_report.summary.findings_by_code.get("ASSET_BROKEN"), Some(&1));

    // 2. Test sitemap-only mode
    let sm_cfg = make_config(
        AuditInput::SitemapOnly(Url::parse(&format!("{base}/sitemap.xml")).unwrap()),
        None,
    );
    let sm_report = run_audit(&sm_cfg).await.expect("sitemap audit succeeds");
    assert_eq!(sm_report.mode, "online-sitemap");
    assert_eq!(sm_report.summary.pages_audited, 2);
}

#[tokio::test]
async fn home_goods_store_offer_catalog_and_canonical_base_url_autodetect() {
    let site_dir = TempDir::new().expect("site temp dir");

    // No migration-report.json and no --base-url: should auto-detect base_url from canonical!
    fs::write(
        site_dir.path().join("index.html"),
        r#"<!doctype html>
        <html lang="it">
        <head>
          <title>Showroom Arredo Bagno</title>
          <link rel="canonical" href="https://arredo.example.it/">
          <script type="application/ld+json">
          {
            "@context": "https://schema.org",
            "@type": "HomeGoodsStore",
            "name": "Showroom Arredo Bagno",
            "url": "https://arredo.example.it/",
            "telephone": "+39 051 123456",
            "address": {
              "@type": "PostalAddress",
              "streetAddress": "Via Roma 1",
              "addressLocality": "Bologna"
            },
            "openingHoursSpecification": [
              { "@type": "OpeningHoursSpecification", "dayOfWeek": "Monday" }
            ],
            "hasOfferCatalog": {
              "@type": "OfferCatalog",
              "name": "Servizi",
              "itemListElement": [
                {
                  "@type": "Offer",
                  "itemOffered": {
                    "@type": "Service",
                    "name": "Ristrutturazione bagno"
                  }
                }
              ]
            }
          }
          </script>
        </head>
        <body>
          <h1>Showroom Arredo Bagno</h1>
          <p>Chiama <a href="tel:+39051123456">+39 051 123456</a>.</p>
        </body>
        </html>"#,
    )
    .unwrap();

    let cfg = make_config(
        AuditInput::OfflineDir {
            dir: site_dir.path().to_path_buf(),
            base_url: None,
        },
        None,
    );

    let report = run_audit(&cfg).await.expect("audit succeeds");
    assert_eq!(report.base_url.as_deref(), Some("https://arredo.example.it/"));
    assert_eq!(report.pages[0].url, "https://arredo.example.it/");
    // Offer inside hasOfferCatalog should NOT trigger missing price/priceCurrency/availability
    assert_eq!(report.summary.errors, 0, "unexpected errors: {:?}", report.pages[0].findings);
    assert_eq!(report.summary.warnings, 0, "unexpected warnings: {:?}", report.pages[0].findings);
}

#[tokio::test]
async fn toml_config_severity_overrides_and_diff_reports_work() {
    let site_before = TempDir::new().unwrap();
    let site_after = TempDir::new().unwrap();

    // Before: Article missing author (error) + datePublished (error) + image (warning)
    fs::write(
        site_before.path().join("post.html"),
        r#"<!doctype html><html lang="it"><head><title>Post</title>
        <script type="application/ld+json">
        {"@context":"https://schema.org","@type":"Article","headline":"Post"}
        </script></head><body><h1>Post</h1></body></html>"#,
    )
    .unwrap();

    // After: fixed author & datePublished, but introduced FIELD_INVALID_URL on image
    fs::write(
        site_after.path().join("post.html"),
        r#"<!doctype html><html lang="it"><head><title>Post</title>
        <script type="application/ld+json">
        {"@context":"https://schema.org","@type":"Article","headline":"Post","author":{"@type":"Person","name":"Anna"},"datePublished":"2026-03-01","image":"relative/img.jpg"}
        </script></head><body><h1>Post</h1><img src="/relative/img.jpg" alt="x"></body></html>"#,
    )
    .unwrap();

    // Test diff between before (domain A) and after (domain B)
    let before_cfg = make_config(
        AuditInput::OfflineDir {
            dir: site_before.path().to_path_buf(),
            base_url: Some(Url::parse("https://www.esempio.it").unwrap()),
        },
        None,
    );
    let after_cfg = make_config(
        AuditInput::OfflineDir {
            dir: site_after.path().to_path_buf(),
            base_url: Some(Url::parse("https://staging.esempio.it").unwrap()),
        },
        None,
    );

    let before_report = run_audit(&before_cfg).await.unwrap();
    let after_report = run_audit(&after_cfg).await.unwrap();

    let diff_res = diff::diff_reports(&before_report, &after_report);
    // Fixed: author + datePublished + missing image warning
    assert!(diff_res.summary.fixed_by_code.contains_key("SCHEMA_REQUIRED_FIELD"));
    // Regressed: FIELD_INVALID_URL
    assert_eq!(diff_res.summary.regressed_by_code.get("FIELD_INVALID_URL"), Some(&1));
    assert!(diff::should_fail_diff(&diff_res, FailOn::Error));
    assert!(!diff::should_fail_diff(&diff_res, FailOn::Never));

    // Test `.schemacheck.toml` auto-discovery & `[severity]` downgrade in `site_after`
    fs::write(
        site_after.path().join(".schemacheck.toml"),
        r#"
base_url = "https://www.esempio.it"
ignore_rules = ["SCHEMA_RECOMMENDED_FIELD"]
fail_on = "error"

[severity]
FIELD_INVALID_URL = "info"
"#,
    )
    .unwrap();

    let args = CliArgs::try_parse_from([
        "schemacheck",
        "--dir",
        site_after.path().to_str().unwrap(),
    ])
    .unwrap();
    let cfg = AuditConfig::from_cli(&args).unwrap();
    assert!(cfg.loaded_config_path.is_some());

    let overridden = run_audit(&cfg).await.unwrap();
    // FIELD_INVALID_URL was downgraded to info -> 0 errors -> should NOT fail
    assert_eq!(overridden.summary.errors, 0);
    assert!(!should_fail(&overridden, cfg.fail_on));
    assert!(overridden.summary.infos >= 1);
}
