use std::collections::{HashMap, HashSet};
use std::fs;
use std::time::Duration;

use clap::Parser;
use schemacheck::cli::{
    AuditConfig, AuditInput, CliArgs, FailOn, FixOptions, LlmsTxtOptions, OutputFormat,
};
use schemacheck::{diff, run_audit, should_fail};
use tempfile::TempDir;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn make_config(input: AuditInput, report_dir: Option<std::path::PathBuf>) -> AuditConfig {
    AuditConfig {
        input,
        copy_to: None,
        output_report_dir: report_dir,
        suggest_jsonld: false,
        suggest_dir: None,
        check_assets: false,
        llms_txt: LlmsTxtOptions::default(),
        fix: FixOptions::default(),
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
        quiet: false,
        verbose: false,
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
    // Clean site should score 100 / Grade A with strengths populated
    assert_eq!(report.evaluation.score, 100);
    assert_eq!(report.evaluation.grade, "A");
    assert!(report.evaluation.top_priorities.is_empty());
    assert!(!report.evaluation.strengths.is_empty());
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

#[tokio::test]
async fn offline_fix_dry_run_and_apply_with_relative_paths_and_hidden_faq() {
    let site_dir = TempDir::new().unwrap();
    fs::create_dir_all(site_dir.path().join("images")).unwrap();
    fs::create_dir_all(site_dir.path().join("blog/post")).unwrap();
    fs::write(site_dir.path().join("images/hero.jpg"), b"fake-jpg").unwrap();
    fs::write(site_dir.path().join("images/logo.png"), b"fake-png").unwrap();

    let original_html = r#"<!doctype html>
<html lang="it-it">
<head>
  <!-- commento preservato -->
  <title>Guida Arredo Bagno</title>
  <meta name="description" content="Consigli pratici per il bagno moderno.">
  <meta property="article:published_time" content="2026-02-15T10:00:00+01:00">
  <meta property="article:modified_time" content="2026-02-20T12:00:00+01:00">
  <link rel="canonical" href="https://www.esempio.it/blog/post/">
  <script type="application/ld+json">
  {
    "@context": "http://schema.org",
    "@graph": [
      {
        "@type": "Organization",
        "@id": "https://www.esempio.it/#org",
        "name": "Acme Bagno",
        "url": "https://www.esempio.it/"
      },
      {
        "@type": "WebSite",
        "name": "Acme Bagno",
        "url": "https://www.esempio.it/"
      },
      {
        "@type": "WebPage",
        "name": "Guida Arredo Bagno",
        "url": "https://www.esempio.it/blog/post/"
      },
      {
        "@type": "Article",
        "headline": "Guida Arredo Bagno",
        "image": "../../images/hero.jpg",
        "mainEntityOfPage": "https://www.esempio.it/blog/post/"
      }
    ]
  }
  </script>
  <script type="application/ld+json">
  {
    "@context": "https://schema.org",
    "@type": "FAQPage",
    "mainEntity": [
      {
        "@type": "Question",
        "name": "Domanda nascosta mai scritta nella pagina?",
        "acceptedAnswer": { "@type": "Answer", "text": "Risposta invisibile." }
      }
    ]
  }
  </script>
</head>
<body>
  <h1>Guida Arredo Bagno</h1>
  <img src="../../images/hero.jpg" alt="Hero">
  <p>Consigli pratici per il bagno moderno.</p>
</body>
</html>"#;

    let page_path = site_dir.path().join("blog/post/index.html");
    fs::write(&page_path, original_html).unwrap();

    // 1. Dry-run must detect fixes WITHOUT changing a single byte on disk
    let mut dry_cfg = make_config(
        AuditInput::OfflineDir {
            dir: site_dir.path().to_path_buf(),
            base_url: Some(Url::parse("https://www.esempio.it").unwrap()),
        },
        None,
    );
    dry_cfg.check_assets = true;
    dry_cfg.fix = FixOptions {
        enabled: true,
        dry_run: true,
        remove_hidden_faq: true,
        organization_logo: Some("https://www.esempio.it/images/logo.png".to_string()),
        default_author: Some("@org".to_string()),
        default_author_type: "Organization".to_string(),
    };

    let dry_report = run_audit(&dry_cfg).await.unwrap();
    let dry_sum = dry_report.fix_summary.expect("fix summary present");
    assert!(dry_sum.dry_run);
    assert_eq!(dry_sum.files_modified, 1);
    assert!(dry_sum.total_fixes >= 6);
    assert_eq!(fs::read_to_string(&page_path).unwrap(), original_html);

    // 2. Real --fix applies surgical edits and re-audits to 0 errors / 0 warnings!
    let mut apply_cfg = dry_cfg.clone();
    apply_cfg.fix.dry_run = false;

    let fixed_report = run_audit(&apply_cfg).await.unwrap();
    assert_eq!(
        fixed_report.summary.errors, 0,
        "remaining errors after --fix: {:?}",
        fixed_report.pages[0].findings
    );
    assert_eq!(
        fixed_report.summary.warnings, 0,
        "remaining warnings after --fix: {:?}",
        fixed_report.pages[0].findings
    );
    assert_eq!(fixed_report.evaluation.score, 100);
    assert_eq!(fixed_report.evaluation.grade, "A");

    let updated_html = fs::read_to_string(&page_path).unwrap();
    // Surrounding HTML comments and relative <img> attributes are preserved verbatim!
    assert!(updated_html.contains("<!-- commento preservato -->"));
    assert!(updated_html.contains(r#"<img src="../../images/hero.jpg" alt="Hero">"#));
    // Relative `../../images/hero.jpg` in JSON-LD was resolved cleanly to absolute URL!
    assert!(updated_html.contains("https://www.esempio.it/images/hero.jpg"));
    assert!(updated_html.contains("https://www.esempio.it/images/logo.png"));
    assert!(updated_html.contains("https://schema.org"));
    // Hidden standalone FAQPage block was removed!
    assert!(!updated_html.contains("Domanda nascosta"));
}

#[tokio::test]
async fn offline_copy_preserves_source_and_fixes_destination() {
    let src_dir = TempDir::new().unwrap();
    let dst_parent = TempDir::new().unwrap();
    let dst_dir = dst_parent.path().join("fixed-copy");

    fs::create_dir_all(src_dir.path().join("images")).unwrap();
    fs::write(src_dir.path().join("images/pic.jpg"), b"img-bytes").unwrap();

    let original_html = r#"<!doctype html>
<html lang="it">
<head>
  <title>Pagina Test</title>
  <link rel="canonical" href="https://www.esempio.it/">
  <script type="application/ld+json">
  {
    "@context": "http://schema.org",
    "@type": "WebPage",
    "name": "Pagina Test",
    "url": "https://www.esempio.it/",
    "image": "images/pic.jpg"
  }
  </script>
</head>
<body><h1>Pagina Test</h1><img src="/images/pic.jpg" alt="Pic"></body>
</html>"#;

    let src_index = src_dir.path().join("index.html");
    fs::write(&src_index, original_html).unwrap();

    // 1. Copy into destination & apply --fix
    let mut cfg = make_config(
        AuditInput::OfflineDir {
            dir: src_dir.path().to_path_buf(),
            base_url: None,
        },
        None,
    );
    cfg.copy_to = Some(dst_dir.clone());
    cfg.check_assets = true;
    cfg.fix.enabled = true;

    let report = run_audit(&cfg).await.expect("copy + fix succeeds");
    assert_eq!(report.summary.errors, 0);
    assert_eq!(report.evaluation.score, 100);

    // Source file must remain 100% untouched byte-for-byte!
    assert_eq!(fs::read_to_string(&src_index).unwrap(), original_html);

    // Destination copy has both the asset and the fixed HTML!
    assert!(dst_dir.join("images/pic.jpg").is_file());
    let dst_html = fs::read_to_string(dst_dir.join("index.html")).unwrap();
    assert!(dst_html.contains("https://schema.org"));
    assert!(dst_html.contains("https://www.esempio.it/images/pic.jpg"));

    // 2. Copying into a subdirectory of src must be rejected
    cfg.copy_to = Some(src_dir.path().join("nested"));
    assert!(run_audit(&cfg).await.is_err());
}

#[tokio::test]
async fn online_crawl_suggest_jsonld_generates_and_fixes_snippets_and_exports_files() {
    let server = MockServer::start().await;
    let base = server.uri();
    let report_dir = TempDir::new().unwrap();
    let suggest_dir = TempDir::new().unwrap();

    // 1. Homepage: valid JSON-LD with Organization + WebSite + WebPage (should NOT emit a suggestion)
    let home_html = format!(
        r#"<!doctype html>
        <html lang="it">
        <head>
          <title>Acme Studio</title>
          <meta property="og:site_name" content="Acme Studio">
          <meta name="description" content="Studio di consulenza digitale a Milano.">
          <link rel="canonical" href="{base}/">
          <script type="application/ld+json">
          {{
            "@context": "https://schema.org",
            "@graph": [
              {{
                "@type": "Organization",
                "@id": "{base}/#org",
                "name": "Acme Studio",
                "url": "{base}/",
                "logo": "{base}/img/logo.png"
              }},
              {{
                "@type": "WebSite",
                "@id": "{base}/#website",
                "name": "Acme Studio",
                "url": "{base}/",
                "inLanguage": "it"
              }},
              {{
                "@type": "WebPage",
                "@id": "{base}/#webpage",
                "name": "Acme Studio",
                "url": "{base}/",
                "description": "Studio di consulenza digitale a Milano.",
                "inLanguage": "it"
              }}
            ]
          }}
          </script>
        </head>
        <body>
          <h1>Acme Studio</h1>
          <a href="/guida/">Guida</a>
          <a href="/vecchio/">Vecchio</a>
        </body>
        </html>"#
    );

    // 2. /guida/: completely missing JSON-LD -> should generate full @graph (Organization, WebSite, WebPage, BreadcrumbList, Article)
    let missing_html = format!(
        r#"<!doctype html>
        <html lang="it-IT">
        <head>
          <title>Guida JSON-LD</title>
          <meta name="description" content="Come strutturare i dati Schema.org.">
          <meta property="og:image" content="/img/guida.jpg">
          <meta property="article:published_time" content="2026-04-10T09:00:00+02:00">
          <link rel="canonical" href="{base}/guida/">
        </head>
        <body>
          <nav aria-label="Breadcrumb">
            <ol>
              <li><a href="/">Home</a></li>
              <li><a href="/guida/">Guida JSON-LD</a></li>
            </ol>
          </nav>
          <h1>Guida JSON-LD</h1>
          <img src="/img/guida.jpg" alt="Guida">
          <p>Come strutturare i dati Schema.org in modo deterministico.</p>
        </body>
        </html>"#
    );

    // 3. /vecchio/: existing JSON-LD with multiple fixable issues -> should produce Fixed suggestion
    let broken_html = format!(
        r#"<!doctype html>
        <html lang="it">
        <head>
          <title>Servizi Web</title>
          <meta name="description" content="Sviluppo web e SEO tecnico.">
          <link rel="canonical" href="{base}/vecchio/">
          <script type="application/ld+json">
          {{
            "@context": "http://schema.org",
            "@graph": [
              {{
                "@type": "WebPage",
                "name": "Titolo Completamente Errato",
                "url": "https://staging.example.com/vecchio/",
                "inLanguage": "en-US",
                "image": "/img/servizi.jpg"
              }},
              {{
                "@type": "BreadcrumbList",
                "itemListElement": [
                  {{ "@type": "ListItem", "position": 2, "name": "Home", "item": "/" }},
                  {{ "@type": "ListItem", "position": 5, "name": "Servizi Web", "item": "/vecchio/" }}
                ]
              }},
              {{
                "@type": "FAQPage",
                "mainEntity": [
                  {{
                    "@type": "Question",
                    "name": "Domanda invisibile non presente?",
                    "acceptedAnswer": {{ "@type": "Answer", "text": "Risposta nascosta." }}
                  }}
                ]
              }}
            ]
          }}
          </script>
        </head>
        <body>
          <h1>Servizi Web</h1>
          <img src="/img/servizi.jpg" alt="Servizi">
          <p>Sviluppo web e SEO tecnico per aziende.</p>
        </body>
        </html>"#
    );

    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(home_html, "text/html; charset=utf-8"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/guida/"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(missing_html, "text/html; charset=utf-8"),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/vecchio/"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(broken_html, "text/html; charset=utf-8"),
        )
        .mount(&server)
        .await;

    let mut cfg = make_config(
        AuditInput::OnlineCrawl {
            start_url: Url::parse(&format!("{base}/")).unwrap(),
            sitemap: None,
        },
        Some(report_dir.path().to_path_buf()),
    );
    cfg.suggest_jsonld = true;
    cfg.suggest_dir = Some(suggest_dir.path().to_path_buf());
    cfg.fix.default_author = Some("@org".to_string());

    let report = run_audit(&cfg).await.expect("crawl + suggest succeeds");
    assert_eq!(report.summary.pages_audited, 3);
    assert!(report.suggestions_dir.is_some());

    // Homepage was clean -> no suggestion needed
    let home_page = report.pages.iter().find(|p| p.path == "/").unwrap();
    assert!(home_page.suggested_jsonld.is_none());

    // /guida/ had JSONLD_MISSING -> Generated scaffold with Article + BreadcrumbList + WebPage
    let guida_page = report.pages.iter().find(|p| p.path == "/guida/").unwrap();
    let guida_sug = guida_page
        .suggested_jsonld
        .as_ref()
        .expect("generated suggestion for /guida/");
    assert_eq!(guida_sug.mode, schemacheck::model::SuggestionMode::Generated);
    assert!(guida_sug.html_snippet.contains("application/ld+json"));
    assert!(guida_sug.html_snippet.contains(r#""@type": "Article""#));
    assert!(guida_sug.html_snippet.contains(r#""@type": "BreadcrumbList""#));
    assert!(guida_sug.html_snippet.contains(&format!("{base}/img/guida.jpg")));
    assert_eq!(guida_sug.output_file.as_deref(), Some("guida/index.jsonld.html"));
    let guida_file = fs::read_to_string(suggest_dir.path().join("guida/index.jsonld.html")).unwrap();
    assert!(guida_file.contains("<script type=\"application/ld+json\">"));

    // /vecchio/ had fixable JSON-LD -> Fixed suggestion with canonical URL, https context, headline, positions 1..2, hidden FAQ removed
    let vecchio_page = report.pages.iter().find(|p| p.path == "/vecchio/").unwrap();
    let vecchio_sug = vecchio_page
        .suggested_jsonld
        .as_ref()
        .expect("fixed suggestion for /vecchio/");
    assert_eq!(vecchio_sug.mode, schemacheck::model::SuggestionMode::Fixed);
    assert!(vecchio_sug.html_snippet.contains("https://schema.org"));
    assert!(vecchio_sug.html_snippet.contains(&format!("{base}/vecchio/")));
    assert!(vecchio_sug.html_snippet.contains("Servizi Web"));
    assert!(vecchio_sug.html_snippet.contains(&format!("{base}/img/servizi.jpg")));
    assert!(!vecchio_sug.html_snippet.contains("Domanda invisibile"));
    assert_eq!(
        vecchio_sug.output_file.as_deref(),
        Some("vecchio/index.jsonld.html")
    );
    assert!(suggest_dir.path().join("vecchio/index.jsonld.html").is_file());

    // HTML report must contain the suggestion UI & data
    let html_report = fs::read_to_string(report_dir.path().join("schema-report.html")).unwrap();
    assert!(html_report.contains("suggested_jsonld"));
    assert!(html_report.contains("guida/index.jsonld.html"));

    // Verify that pasting the generated /guida/ snippet back into the page passes audit with 0 errors!
    let verify_dir = TempDir::new().unwrap();
    fs::create_dir_all(verify_dir.path().join("guida")).unwrap();
    let patched_guida = format!(
        r#"<!doctype html>
        <html lang="it-IT">
        <head>
          <title>Guida JSON-LD</title>
          <meta name="description" content="Come strutturare i dati Schema.org.">
          <meta property="og:image" content="/img/guida.jpg">
          <meta property="article:published_time" content="2026-04-10T09:00:00+02:00">
          <link rel="canonical" href="{base}/guida/">
          {}
        </head>
        <body>
          <nav aria-label="Breadcrumb">
            <ol>
              <li><a href="/">Home</a></li>
              <li><a href="/guida/">Guida JSON-LD</a></li>
            </ol>
          </nav>
          <h1>Guida JSON-LD</h1>
          <img src="/img/guida.jpg" alt="Guida">
          <p>Come strutturare i dati Schema.org in modo deterministico.</p>
        </body>
        </html>"#,
        guida_sug.html_snippet
    );
    fs::write(verify_dir.path().join("guida/index.html"), patched_guida).unwrap();
    let verify_cfg = make_config(
        AuditInput::OfflineDir {
            dir: verify_dir.path().to_path_buf(),
            base_url: Some(Url::parse(&base).unwrap()),
        },
        None,
    );
    let verify_report = run_audit(&verify_cfg).await.unwrap();
    assert_eq!(
        verify_report.summary.errors, 0,
        "generated JSON-LD still had errors: {:?}",
        verify_report.pages[0].findings
    );
    assert_eq!(
        verify_report.summary.warnings, 0,
        "generated JSON-LD still had warnings: {:?}",
        verify_report.pages[0].findings
    );
}

#[tokio::test]
async fn offline_llms_txt_audit_checks_coherence_md_parity_and_preserves_jsonld_score() {
    let site_dir = TempDir::new().unwrap();
    let report_dir = TempDir::new().unwrap();

    fs::create_dir_all(site_dir.path().join("guida")).unwrap();
    fs::create_dir_all(site_dir.path().join("servizi")).unwrap();

    // Clean homepage (100/100 JSON-LD)
    fs::write(
        site_dir.path().join("index.html"),
        r#"<!doctype html><html lang="it"><head>
            <title>Studio Alfa</title>
            <meta name="description" content="Consulenza tecnica e ingegneria software.">
            <link rel="canonical" href="https://studioalfa.it/">
            <script type="application/ld+json">
            {
              "@context": "https://schema.org",
              "@graph": [
                {"@type": "WebSite", "@id": "https://studioalfa.it/#site", "name": "Studio Alfa", "url": "https://studioalfa.it/", "inLanguage": "it"},
                {"@type": "WebPage", "@id": "https://studioalfa.it/#page", "name": "Studio Alfa", "url": "https://studioalfa.it/", "description": "Consulenza tecnica e ingegneria software.", "inLanguage": "it"}
              ]
            }
            </script>
        </head><body><h1>Studio Alfa</h1><p>Consulenza tecnica e ingegneria software.</p></body></html>"#,
    )
    .unwrap();

    // Clean guide page + matching Markdown version
    fs::write(
        site_dir.path().join("guida/index.html"),
        r#"<!doctype html><html lang="it"><head>
            <title>Guida Tecnica</title>
            <meta name="description" content="Manuale operativo per l'architettura cloud.">
            <link rel="canonical" href="https://studioalfa.it/guida/">
            <script type="application/ld+json">
            {"@context": "https://schema.org", "@type": "WebPage", "name": "Guida Tecnica", "url": "https://studioalfa.it/guida/", "description": "Manuale operativo per l'architettura cloud.", "inLanguage": "it"}
            </script>
        </head><body><h1>Guida Tecnica</h1><p>Manuale operativo per l'architettura cloud.</p></body></html>"#,
    )
    .unwrap();
    fs::write(
        site_dir.path().join("guida/index.html.md"),
        "# Guida Tecnica\n\nManuale operativo per l'architettura cloud.\n",
    )
    .unwrap();

    // Key Service page intentionally omitted from llms.txt -> should trigger LLMS_COVERAGE_GAP
    fs::write(
        site_dir.path().join("servizi/index.html"),
        r#"<!doctype html><html lang="it"><head>
            <title>Servizi di Consulenza</title>
            <meta name="description" content="Servizi professionali di ingegneria.">
            <link rel="canonical" href="https://studioalfa.it/servizi/">
            <script type="application/ld+json">
            {"@context": "https://schema.org", "@type": "Service", "name": "Servizi di Consulenza", "description": "Servizi professionali di ingegneria."}
            </script>
        </head><body><h1>Servizi di Consulenza</h1><p>Servizi professionali di ingegneria.</p></body></html>"#,
    )
    .unwrap();

    fs::write(
        site_dir.path().join("llms.txt"),
        r#"# Studio Alfa

> Consulenza tecnica e ingegneria software.

## Documentazione

- [Studio Alfa](https://studioalfa.it/): Consulenza tecnica e ingegneria software
- [Guida Tecnica](https://studioalfa.it/guida/index.html.md): Manuale operativo per l'architettura cloud
- [Pagina Rimossa](https://studioalfa.it/obsoleta/): Pagina non più esistente
"#,
    )
    .unwrap();

    let mut cfg = make_config(
        AuditInput::OfflineDir {
            dir: site_dir.path().to_path_buf(),
            base_url: Some(Url::parse("https://studioalfa.it/").unwrap()),
        },
        Some(report_dir.path().to_path_buf()),
    );
    cfg.llms_txt.enabled = true;

    let report = run_audit(&cfg).await.expect("audit succeeds");

    // Historical JSON-LD score must stay 100 / Grade A despite llms.txt error!
    assert_eq!(report.evaluation.score, 100);
    assert_eq!(report.evaluation.grade, "A");

    let llms = report.llms_txt.as_ref().expect("llms_txt audit present");
    assert!(llms.present);
    assert_eq!(llms.h1.as_deref(), Some("Studio Alfa"));
    assert_eq!(llms.links_total, 3);
    assert_eq!(llms.links_broken, 1);
    // Home + /guida/ (covered via /guida/index.html.md sibling) = 2 of 3 audited pages
    assert_eq!(llms.audited_pages_covered, 2);
    assert_eq!(llms.audited_pages_total, 3);
    assert_eq!(llms.errors, 1);

    let llms_codes: HashSet<&str> = report
        .site_findings
        .iter()
        .map(|f| f.code.as_str())
        .collect();
    assert!(llms_codes.contains("LLMS_LINK_BROKEN"));
    assert!(llms_codes.contains("LLMS_COVERAGE_GAP"));
    assert!(!llms_codes.contains("LLMS_MD_VERSION_BROKEN"));
    assert!(!llms_codes.contains("LLMS_IDENTITY_MISMATCH"));

    // HTML report includes the dedicated llms.txt card & JSON payload
    let html_report = fs::read_to_string(report_dir.path().join("schema-report.html")).unwrap();
    assert!(html_report.contains("llmsCard"));
    assert!(html_report.contains("\"llms_txt\":"));
}

#[tokio::test]
async fn online_llms_txt_audit_probes_remote_links_and_detects_soft_404() {
    // 1. Online site with valid /llms.txt containing a remote .md link (returning HTML -> LLMS_MD_VERSION_BROKEN),
    //    a valid unlinked HTML page probed via HEAD (200), and a 404 link (LLMS_LINK_BROKEN).
    let server = MockServer::start().await;
    let base = server.uri();

    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!(
                r#"<!doctype html><html lang="it"><head>
                <title>Portale Test</title>
                <link rel="canonical" href="{base}/">
                <script type="application/ld+json">{{"@context":"https://schema.org","@type":"WebSite","name":"Portale Test","url":"{base}/"}}</script>
            </head><body><h1>Portale Test</h1></body></html>"#
            ),
            "text/html; charset=utf-8",
        ))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/llms.txt"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/markdown; charset=utf-8")
                .set_body_string(format!(
                    "# Portale Test\n\n> Portale di test.\n\n## Risorse\n\n- [Portale Test]({base}/): Home del portale di test\n- [Extra]({base}/extra/): Pagina extra raggiungibile\n- [Doc Finta]({base}/doc.md): Markdown finto\n- [Rotta]({base}/missing/): Non esiste\n"
                )),
        )
        .mount(&server)
        .await;

    Mock::given(method("HEAD"))
        .and(path("/extra/"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/doc.md"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html")
                .set_body_string("<!doctype html><html><body>SPA fallback</body></html>"),
        )
        .mount(&server)
        .await;

    Mock::given(method("HEAD"))
        .and(path("/missing/"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let mut cfg = make_config(
        AuditInput::SingleUrl(Url::parse(&format!("{base}/")).unwrap()),
        None,
    );
    cfg.llms_txt.enabled = true;

    let report = run_audit(&cfg).await.expect("online audit succeeds");
    let llms = report.llms_txt.as_ref().expect("llms_txt present");
    assert!(llms.present);
    assert_eq!(llms.http_status, Some(200));
    assert_eq!(llms.links_total, 4);
    assert_eq!(llms.links_broken, 2); // /missing/ + /doc.md returning HTML

    let codes: HashSet<&str> = report
        .site_findings
        .iter()
        .map(|f| f.code.as_str())
        .collect();
    assert!(codes.contains("LLMS_LINK_BROKEN"));
    assert!(codes.contains("LLMS_MD_VERSION_BROKEN"));
    // SingleUrl mode must not emit LLMS_COVERAGE_GAP
    assert!(!codes.contains("LLMS_COVERAGE_GAP"));

    // 2. Online site whose /llms.txt returns HTTP 200 HTML (soft-404)
    let soft404_server = MockServer::start().await;
    let soft_base = soft404_server.uri();

    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            "<!doctype html><html><head><title>Home</title></head><body><h1>Home</h1></body></html>",
            "text/html; charset=utf-8",
        ))
        .mount(&soft404_server)
        .await;

    Mock::given(method("GET"))
        .and(path("/llms.txt"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_string("<!doctype html><html><body>Not found SPA</body></html>"),
        )
        .mount(&soft404_server)
        .await;

    let mut soft_cfg = make_config(
        AuditInput::SingleUrl(Url::parse(&format!("{soft_base}/")).unwrap()),
        None,
    );
    soft_cfg.llms_txt.enabled = true;

    let soft_report = run_audit(&soft_cfg).await.expect("soft404 audit succeeds");
    assert!(
        soft_report
            .site_findings
            .iter()
            .any(|f| f.code == "LLMS_TXT_SOFT_404")
    );
}

#[tokio::test]
async fn llms_txt_toml_config_and_severity_overrides_work() {
    let site_dir = TempDir::new().unwrap();
    fs::write(
        site_dir.path().join("index.html"),
        r#"<!doctype html><html lang="it"><head><title>Sito</title><script type="application/ld+json">{"@context":"https://schema.org","@type":"WebSite","name":"Sito","url":"https://sito.it/"}</script></head><body><h1>Sito</h1></body></html>"#,
    )
    .unwrap();
    fs::write(
        site_dir.path().join("llms.txt"),
        "# Sito\n\n> Descrizione abbastanza lunga da superare il limite configurato in toml.\n\n## Home\n\n- [Sito](https://sito.it/): Pagina iniziale del sito\n",
    )
    .unwrap();
    fs::write(
        site_dir.path().join(".schemacheck.toml"),
        r#"
base_url = "https://sito.it"
check_llms_txt = true

[llms_txt]
max_bytes = 50

[severity]
LLMS_TXT_TOO_LARGE = "info"
"#,
    )
    .unwrap();

    let args = CliArgs::try_parse_from([
        "schemacheck",
        "--dir",
        site_dir.path().to_str().unwrap(),
    ])
    .unwrap();
    let cfg = AuditConfig::from_cli(&args).unwrap();
    assert!(cfg.llms_txt.enabled);
    assert_eq!(cfg.llms_txt.max_bytes, 50);

    let report = run_audit(&cfg).await.unwrap();
    let llms = report.llms_txt.as_ref().expect("llms_txt enabled via toml");
    assert_eq!(llms.errors, 0);
    assert_eq!(llms.warnings, 0);
    assert_eq!(llms.infos, 1);
    assert_eq!(llms.status_label, "OK");
    assert!(
        report
            .site_findings
            .iter()
            .any(|f| f.code == "LLMS_TXT_TOO_LARGE" && f.severity == schemacheck::model::Severity::Info)
    );
}

#[tokio::test]
async fn suggest_llms_txt_roundtrip_passes_audit_cleanly() {
    let site_dir = TempDir::new().unwrap();
    let report_dir = TempDir::new().unwrap();

    fs::create_dir_all(site_dir.path().join("servizi")).unwrap();
    fs::create_dir_all(site_dir.path().join("blog/guida-seo")).unwrap();
    fs::create_dir_all(site_dir.path().join("privacy")).unwrap();
    fs::create_dir_all(site_dir.path().join("privata")).unwrap();

    fs::write(
        site_dir.path().join("index.html"),
        r#"<!doctype html><html lang="it"><head>
            <title>Officina Digitale</title>
            <meta name="description" content="Progettazione web, SEO tecnica e audit dati strutturati.">
            <link rel="canonical" href="https://officinadigitale.it/">
            <script type="application/ld+json">
            {"@context":"https://schema.org","@type":"Organization","name":"Officina Digitale","url":"https://officinadigitale.it/","email":"ciao@officinadigitale.it"}
            </script>
        </head><body><h1>Officina Digitale</h1><p>Progettazione web, SEO tecnica e audit dati strutturati.</p></body></html>"#,
    )
    .unwrap();

    fs::write(
        site_dir.path().join("servizi/index.html"),
        r#"<!doctype html><html lang="it"><head>
            <title>Audit SEO Tecnico — Officina Digitale</title>
            <meta name="description" content="Servizio di verifica tecnica Schema.org e prestazioni web.">
            <link rel="canonical" href="https://officinadigitale.it/servizi/">
            <script type="application/ld+json">
            {"@context":"https://schema.org","@type":"Service","name":"Audit SEO Tecnico"}
            </script>
        </head><body><h1>Audit SEO Tecnico</h1><p>Servizio di verifica tecnica Schema.org e prestazioni web.</p></body></html>"#,
    )
    .unwrap();

    fs::write(
        site_dir.path().join("blog/guida-seo/index.html"),
        r#"<!doctype html><html lang="it"><head>
            <title>Guida JSON-LD — Officina Digitale</title>
            <meta name="description" content="Guida pratica ai dati strutturati Schema.org in JSON-LD.">
            <link rel="canonical" href="https://officinadigitale.it/blog/guida-seo/">
            <script type="application/ld+json">
            {"@context":"https://schema.org","@type":"Article","headline":"Guida JSON-LD"}
            </script>
        </head><body><h1>Guida JSON-LD</h1><p>Guida pratica ai dati strutturati Schema.org in JSON-LD.</p></body></html>"#,
    )
    .unwrap();

    fs::write(
        site_dir.path().join("privacy/index.html"),
        r#"<!doctype html><html lang="it"><head>
            <title>Privacy Policy — Officina Digitale</title>
            <meta name="description" content="Informativa sulla privacy e trattamento dei dati personali.">
            <link rel="canonical" href="https://officinadigitale.it/privacy/">
        </head><body><h1>Privacy Policy</h1><p>Informativa sulla privacy e trattamento dei dati personali.</p></body></html>"#,
    )
    .unwrap();

    fs::write(
        site_dir.path().join("privata/index.html"),
        r#"<!doctype html><html lang="it"><head><meta name="robots" content="noindex"><title>Privata</title></head><body><h1>Privata</h1></body></html>"#,
    )
    .unwrap();

    // 1. Generate draft via `--suggest-llms-txt`
    let mut gen_cfg = make_config(
        AuditInput::OfflineDir {
            dir: site_dir.path().to_path_buf(),
            base_url: Some(Url::parse("https://officinadigitale.it/").unwrap()),
        },
        Some(report_dir.path().to_path_buf()),
    );
    gen_cfg.llms_txt.suggest = true;
    gen_cfg.llms_txt.suggest_file = Some(report_dir.path().join("llms.txt"));

    let gen_report = run_audit(&gen_cfg).await.expect("draft generation succeeds");
    let draft = gen_report
        .suggested_llms_txt
        .as_ref()
        .expect("suggested_llms_txt present");
    assert_eq!(draft.links_count, 4);
    assert!(draft.content.contains("## Pagine principali"));
    assert!(draft.content.contains("## Servizi"));
    assert!(draft.content.contains("## Articoli e Guide"));
    assert!(draft.content.contains("## Optional"));
    assert!(!draft.content.contains("privata"));

    let exported_path = report_dir.path().join("llms.txt");
    assert!(exported_path.is_file());
    let html_report = fs::read_to_string(report_dir.path().join("schema-report.html")).unwrap();
    assert!(html_report.contains("llmsSuggestCard"));
    assert!(html_report.contains("\"suggested_llms_txt\":"));

    // 2. Roundtrip: copy the generated llms.txt into site root and validate it with `--check-llms-txt`
    fs::copy(&exported_path, site_dir.path().join("llms.txt")).unwrap();
    let mut check_cfg = make_config(
        AuditInput::OfflineDir {
            dir: site_dir.path().to_path_buf(),
            base_url: Some(Url::parse("https://officinadigitale.it/").unwrap()),
        },
        None,
    );
    check_cfg.llms_txt.enabled = true;

    let check_report = run_audit(&check_cfg).await.expect("roundtrip audit succeeds");
    let llms = check_report.llms_txt.as_ref().expect("llms_txt audited");
    assert!(llms.present);
    assert_eq!(llms.status_label, "OK");
    assert_eq!(llms.links_broken, 0);
    assert_eq!(llms.audited_pages_covered, 4);
    assert_eq!(llms.audited_pages_total, 4);
    let llms_findings: Vec<_> = check_report
        .site_findings
        .iter()
        .filter(|f| f.category == schemacheck::model::RuleCategory::LlmsTxt)
        .collect();
    assert!(
        llms_findings.is_empty(),
        "generated llms.txt should pass audit with zero findings, got: {llms_findings:?}"
    );
}

#[tokio::test]
async fn llms_full_txt_audit_detects_inconsistency_and_soft_404() {
    // 1. Offline inconsistent /llms-full.txt (smaller than llms.txt + different H1)
    let site_dir = TempDir::new().unwrap();
    fs::write(
        site_dir.path().join("index.html"),
        r#"<!doctype html><html lang="it"><head><title>Brand Vera</title><link rel="canonical" href="https://brandvera.it/"><script type="application/ld+json">{"@context":"https://schema.org","@type":"WebSite","name":"Brand Vera","url":"https://brandvera.it/"}</script></head><body><h1>Brand Vera</h1></body></html>"#,
    )
    .unwrap();
    fs::write(
        site_dir.path().join("llms.txt"),
        "# Brand Vera\n\n> Descrizione estesa del sito ufficiale Brand Vera con indice delle risorse.\n\n## Home\n\n- [Brand Vera](https://brandvera.it/): Pagina iniziale ufficiale di Brand Vera\n",
    )
    .unwrap();
    fs::write(
        site_dir.path().join("llms-full.txt"),
        "# Altro Nome\n\nBreve.\n",
    )
    .unwrap();

    let mut cfg = make_config(
        AuditInput::OfflineDir {
            dir: site_dir.path().to_path_buf(),
            base_url: Some(Url::parse("https://brandvera.it/").unwrap()),
        },
        None,
    );
    cfg.llms_txt.enabled = true;

    let report = run_audit(&cfg).await.unwrap();
    let llms = report.llms_txt.as_ref().unwrap();
    let full = llms.full_txt.as_ref().expect("full_txt present");
    assert!(full.present);
    assert!(
        report
            .site_findings
            .iter()
            .any(|f| f.code == "LLMS_FULL_INCONSISTENT")
    );

    // 2. Replace with consistent /llms-full.txt -> OK
    fs::write(
        site_dir.path().join("llms-full.txt"),
        "# Brand Vera\n\n> Descrizione estesa del sito ufficiale Brand Vera.\n\n## Brand Vera\n\nContenuto completo della pagina iniziale https://brandvera.it/ con informazioni dettagliate sull'azienda e sui prodotti disponibili per tutti i clienti.\n",
    )
    .unwrap();
    let ok_report = run_audit(&cfg).await.unwrap();
    let ok_full = ok_report
        .llms_txt
        .as_ref()
        .unwrap()
        .full_txt
        .as_ref()
        .unwrap();
    assert_eq!(ok_full.status_label, "OK");
    assert!(
        !ok_report
            .site_findings
            .iter()
            .any(|f| f.code.starts_with("LLMS_FULL_"))
    );

    // 3. Online /llms-full.txt returning HTML -> LLMS_FULL_SOFT_404
    let server = MockServer::start().await;
    let base = server.uri();
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!(
                r#"<!doctype html><html><head><title>Sito</title><link rel="canonical" href="{base}/"><script type="application/ld+json">{{"@context":"https://schema.org","@type":"WebSite","name":"Sito","url":"{base}/"}}</script></head><body><h1>Sito</h1></body></html>"#
            ),
            "text/html; charset=utf-8",
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/llms.txt"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/markdown")
                .set_body_string(format!("# Sito\n\n> Sintesi.\n\n## Home\n\n- [Sito]({base}/): Home\n")),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/llms-full.txt"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html")
                .set_body_string("<!doctype html><html><body>Fallback SPA</body></html>"),
        )
        .mount(&server)
        .await;

    let mut online_cfg = make_config(
        AuditInput::SingleUrl(Url::parse(&format!("{base}/")).unwrap()),
        None,
    );
    online_cfg.llms_txt.enabled = true;
    let online_report = run_audit(&online_cfg).await.unwrap();
    assert!(
        online_report
            .site_findings
            .iter()
            .any(|f| f.code == "LLMS_FULL_SOFT_404")
    );
}
