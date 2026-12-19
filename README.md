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

## Guida utente interattiva
Apri [docs/guida-utente.html](docs/guida-utente.html) direttamente nel browser (funziona completamente offline) per consultare la guida completa, filtrare il catalogo delle regole e usare il **generatore interattivo di riga di comando**.

## Primo avvio dei binari scaricati (macOS / Windows / Linux)
- **macOS (Gatekeeper):** se macOS blocca il binario scaricato da GitHub Releases, sbloccalo una sola volta da terminale con:
  ```bash
  xattr -d com.apple.quarantine ./schemacheck && chmod +x ./schemacheck
  ```
- **Windows (SmartScreen):** clicca **Ulteriori informazioni → Esegui comunque**, oppure in PowerShell `Unblock-File .\schemacheck.exe`.
- **Linux:** `chmod +x ./schemacheck`.

## Utilizzo

```bash
# Singola pagina online
schemacheck --url https://esempio.it/contatti/

# Crawl online (con o senza sitemap seed), audit /llms.txt e generazione bozza llms.txt
schemacheck --url https://esempio.it --crawl --max-pages 500 --check-llms-txt --suggest-llms-txt --output-report ./reports
schemacheck --sitemap https://esempio.it/sitemap.xml --check-assets --check-llms-txt --output-report ./reports

# Generazione suggerimenti JSON-LD pronti da incollare (online o offline)
# Crea file `.jsonld.html` per pagina in `./reports/jsonld` (o `--suggest-dir`) e li incorpora nel report HTML
schemacheck --url https://esempio.it --crawl --output-report ./reports --suggest-jsonld --fix-author @org
schemacheck --url https://esempio.it/pagina --suggest-jsonld --suggest-dir ./jsonld-snippets

# Audit offline su sito statico (auto-rileva source_url da migration-report.json se presente)
schemacheck --dir ./dist --base-url https://esempio.it --check-assets --output-report ./reports

# Anteprima e applicazione correzioni chirurgiche JSON-LD su disco (--dir)
schemacheck --dir ./dist --fix --dry-run --fix-hidden-faq --fix-author @org
schemacheck --dir ./dist --copy ./dist-fixed --fix --fix-hidden-faq --fix-author @org --check-assets --output-report ./reports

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
check_llms_txt = true
suggest_llms_txt = false
fail_on = "error"
concurrency = 6
excludes = ["/wp-admin", "/feed"]
ignore_rules = ["SCHEMA_RECOMMENDED_FIELD", "JSONLD_CONTEXT_HTTP"]

[severity]
MATCH_HEADLINE = "info"

[llms_txt]
max_bytes = 51200
full_max_bytes = 2097152
check_external_links = false

[fix]
organization_logo = "https://www.esempio.it/images/logo.png"
default_author = "@org"
default_author_type = "Organization"
remove_hidden_faq = false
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

### Gruppo E — Audit `/llms.txt` (`llms-txt`, opt-in con `--check-llms-txt`)
| Codice | Severità | Descrizione |
| --- | --- | --- |
| `LLMS_TXT_MISSING` | warning | `/llms.txt` assente o non raggiungibile |
| `LLMS_TXT_SOFT_404` | error | `/llms.txt` risponde 200 ma con contenuto HTML invece di Markdown/testo |
| `LLMS_TXT_EMPTY` | error | `/llms.txt` presente ma vuoto |
| `LLMS_TXT_MISSING_H1` | error / warning | Titolo `# H1` obbligatorio mancante (error) o duplicato (warning) |
| `LLMS_TXT_MISSING_SUMMARY` | info | Manca la blockquote `> ...` di sintesi subito dopo l'H1 |
| `LLMS_TXT_SYNTAX` | warning | Link Markdown malformati, URL non validi, sezioni `##` vuote o testo prima dell'H1 |
| `LLMS_TXT_TOO_LARGE` | warning | File oltre `max_bytes` (default 50 KB / ~12.5k token) |
| `LLMS_LINK_BROKEN` | error | Link in `llms.txt` inesistente (su disco in `--dir` o HTTP non-2xx online) |
| `LLMS_LINK_FOREIGN_DOMAIN` | error | Link verso domini di staging/sviluppo (`localhost`, `staging.*`, ecc.) |
| `LLMS_LINK_DUPLICATE` | info | Stessa URL normalizzata ripetuta più volte |
| `LLMS_LINK_NOINDEX` | warning | Link verso pagina marcata `noindex` o `meta-refresh` redirect |
| `LLMS_LINK_NON_CANONICAL` | warning | URL in `llms.txt` divergente dal `<link rel="canonical">` della pagina |
| `LLMS_COVERAGE_GAP` | info | *(Crawl/sitemap/`--dir`)* Pagine chiave del sito (homepage, `Service`, `Product`, `FAQPage`, sezioni di 1° livello) assenti da `llms.txt` |
| `LLMS_IDENTITY_MISMATCH` | warning | `# H1` di `llms.txt` incoerente con `WebSite.name`, `Organization.name`, `og:site_name` o titolo homepage |
| `LLMS_LINK_TITLE_MISMATCH` | warning | Testo `[Titolo](url)` incoerente con `<h1>`, `<title>` o `headline`/`name` JSON-LD della pagina |
| `LLMS_LINK_DESC_MISSING` | info | Link privo della breve descrizione `: ...` |
| `LLMS_LINK_DESC_MISMATCH` | info | Descrizione accanto al link con bassa sovrapposizione con meta description, JSON-LD e testo visibile |
| `LLMS_MD_VERSION_BROKEN` | warning | Risorsa `.md` collegata vuota, servita come HTML o con `# H1` divergente dalla pagina HTML gemella |
| `LLMS_FULL_SOFT_404` | error | `/llms-full.txt` risponde 200 ma con contenuto HTML invece di Markdown/testo |
| `LLMS_FULL_EMPTY` | error | `/llms-full.txt` presente ma vuoto |
| `LLMS_FULL_TOO_LARGE` | warning | `/llms-full.txt` oltre `full_max_bytes` (default 2 MB) |
| `LLMS_FULL_INCONSISTENT` | warning | `/llms-full.txt` incoerente con `/llms.txt` (più piccolo, `# H1` divergente o risorse principali assenti) |

## Architettura

```text
src/
├── cli.rs          # Flag CLI, subcommand `diff` e merge configurazione
├── config.rs       # Caricamento `.schemacheck.toml` e override `[severity]`
├── diff.rs         # Confronto report JSON (risolti, regressioni, invariati)
├── fix.rs          # Auto-fixer chirurgico offline (`--fix` / `--dry-run`)
├── suggest.rs      # Generatore suggerimenti JSON-LD (`--suggest-jsonld` / `--suggest-dir`)
├── suggest_llms.rs # Generatore bozza `/llms.txt` (`--suggest-llms-txt` / `--suggest-llms-file`)
├── model.rs        # Tipi di dominio (PageDocument, JsonLdGraph, PageFacts, Finding, Report)
├── source/         # Acquisizione pagine (online single/crawl/sitemap, offline dir + `--copy`)
├── extract/        # Parsing JSON-LD (@graph/@id) ed estrazione fatti HTML
├── rules/          # Motore regole deterministiche (syntax, schema_types, adherence, cross_page, assets)
└── report/         # Riepilogo terminale, valutazione esecutiva, schema-report.json e schema-report.html
```
