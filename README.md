# schemacheck

Strumento CLI in Rust per l'audit **deterministico** di **JSON-LD / Schema.org** e della sua **aderenza al contenuto reale delle pagine HTML**, utilizzabile sia **online** (singolo URL, crawl, sitemap) sia **offline** su cartelle statiche (es. output di `joomla2static`, Astro, Hugo, ecc.).

## Installazione

```bash
cargo install --path .
```

Oppure esecuzione diretta dal repository:

```bash
cargo run -- --help
```

## Utilizzo

```bash
# Singola pagina online
schemacheck --url https://esempio.it/contatti/

# Crawl online (con o senza sitemap seed)
schemacheck --url https://esempio.it --crawl --max-pages 500 --output-report ./reports
schemacheck --sitemap https://esempio.it/sitemap.xml --check-assets --output-report ./reports

# Audit offline su sito statico (auto-rileva source_url da migration-report.json se presente)
schemacheck --dir ./dist --base-url https://esempio.it --check-assets --output-report ./reports

# Modalità CI con exit code non-zero, regole ignorate e output JSON su stdout
schemacheck --dir ./dist \
  --fail-on error \
  --ignore-rule SCHEMA_RECOMMENDED_FIELD \
  --format json

# Confronto tra due report (fallisce in CI solo su NUOVE regressioni)
schemacheck diff ./reports-prima/schema-report.json ./reports-dopo/schema-report.json --fail-on error
```

## Configurazione `.schemacheck.toml`

`schemacheck` carica automaticamente un file `.schemacheck.toml` dalla cartella `--dir` o dalla directory corrente (oppure tramite `--config <FILE>`, disattivabile con `--no-config`). I flag CLI hanno sempre precedenza sul file.

```toml
base_url = "https://www.esempio.it"
check_assets = true
fail_on = "error"
concurrency = 6
excludes = ["/wp-admin", "/feed"]
ignore_rules = ["SCHEMA_RECOMMENDED_FIELD", "JSONLD_CONTEXT_HTTP"]

[severity]
MATCH_HEADLINE = "info"
```

## Catalogo delle regole

### Gruppo A — Sintassi & Grafo (`syntax`)
| Codice | Severità | Descrizione |
| --- | --- | --- |
| `JSONLD_MISSING` | warning | Nessun blocco `<script type="application/ld+json">` nella pagina |
| `JSONLD_SYNTAX_ERROR` | error | Errore di parsing JSON con riga e colonna |
| `JSONLD_CONTEXT_INVALID` | error | `@context` mancante o non riferito a `schema.org` |
| `JSONLD_CONTEXT_HTTP` | info | `@context` usa `http://schema.org` invece di `https://schema.org` |
| `JSONLD_TYPE_MISSING` | error | Nodo JSON-LD privo di `@type` |
| `GRAPH_DANGLING_ID` | warning | Riferimento `{"@id": "..."}` che non punta ad alcun nodo definito nella pagina |
| `FIELD_INVALID_URL` | error | Campo URL relativo o malformato |
| `FIELD_INVALID_DATE` | error | Campo data non conforme a ISO-8601 |
| `FIELD_DATE_ORDER` | warning | `dateModified` precedente a `datePublished` |
| `DUPLICATE_SCHEMA_TYPE` | warning | Dichiarazioni duplicate di tipi singleton (`FAQPage`, `WebSite`, `WebPage`, `BreadcrumbList`) |

### Gruppo B — Profili Schema.org (`schema-type`)
| Codice | Severità | Descrizione |
| --- | --- | --- |
| `SCHEMA_REQUIRED_FIELD` | error / warning | Proprietà obbligatoria mancante per `WebSite`, `WebPage`, `Organization`/`LocalBusiness`, `Article`, `BreadcrumbList`, `FAQPage`, `Product`, `Offer`, `Event`, `VideoObject`, `Review`, `AggregateRating`, `Person`, `Service` |
| `SCHEMA_RECOMMENDED_FIELD` | warning / info | Proprietà raccomandata mancante |
| `SCHEMA_HEADLINE_TOO_LONG` | warning | `headline` oltre i 110 caratteri |
| `SCHEMA_BREADCRUMB_POSITION` | warning | `position` non sequenziale in `BreadcrumbList` |

### Gruppo C — Aderenza JSON-LD ↔ HTML (`adherence`)
| Codice | Severità | Descrizione |
| --- | --- | --- |
| `MATCH_URL_CANONICAL` | error / warning | `WebPage.url` o `mainEntityOfPage` divergente dal `<link rel="canonical">` / URL pagina |
| `MATCH_HEADLINE` | warning | `headline` / `name` non coerente con `<h1>`, `<title>` o `og:title` |
| `MATCH_DESCRIPTION` | warning | `description` non coerente con `meta description`, `og:description` o testo visibile |
| `MATCH_IMAGE` | warning | `image` non presente negli `<img>` della pagina né in `og:image` |
| `MATCH_FAQ_VISIBLE` | error | Domanda o risposta di `FAQPage` non visibile nel testo HTML |
| `MATCH_BREADCRUMB_DOM` | warning | `BreadcrumbList` divergente dal breadcrumb nel DOM |
| `MATCH_CONTACT_VISIBLE` | warning | `telephone`, `email`, `vatID`/`taxID` non presenti nella pagina |
| `MATCH_PRICE_VISIBLE` | warning | `Offer.price` non visibile nel testo della pagina |
| `MATCH_LANGUAGE` | warning | `inLanguage` divergente da `<html lang="...">` |
| `MATCH_DATE_VISIBLE` | warning | `datePublished`/`dateModified` divergente da `article:published_time` / `<time>` |
| `ASSET_BROKEN` | error | (`--check-assets`) `image` o `logo` mancante su disco o HTTP non-2xx |

### Gruppo D — Coerenza Cross-Page (`cross-page`)
| Codice | Severità | Descrizione |
| --- | --- | --- |
| `SITE_ORG_CONFLICT` | warning | Dati `Organization`/`LocalBusiness` discordanti tra pagine dello stesso sito |
| `SITE_FOREIGN_DOMAIN` | error | Domini estranei o di staging (`localhost`, `staging.*`, `.netlify.app`, ecc.) nel JSON-LD |

## Architettura

```text
src/
├── cli.rs          # Flag CLI, subcommand `diff` e merge configurazione
├── config.rs       # Caricamento `.schemacheck.toml` e override `[severity]`
├── diff.rs         # Confronto report JSON (risolti, regressioni, invariati)
├── model.rs        # Tipi di dominio (PageDocument, JsonLdGraph, PageFacts, Finding, Report)
├── source/         # Acquisizione pagine (online single/crawl/sitemap, offline dir)
├── extract/        # Parsing JSON-LD (@graph/@id) ed estrazione fatti HTML
├── rules/          # Motore regole deterministiche (syntax, schema_types, adherence, cross_page, assets)
└── report/         # Riepilogo terminale + schema-report.json + schema-report.html
```
