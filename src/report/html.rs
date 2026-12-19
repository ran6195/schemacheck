//! Self-contained interactive HTML report generator (`schema-report.html`).

use std::path::Path;

use crate::error::{AppError, AppResult};
use crate::model::SiteAuditReport;

/// Renders a standalone interactive HTML report for [`SiteAuditReport`] to `path`.
pub async fn write_html_report(path: &Path, report: &SiteAuditReport) -> AppResult<()> {
    let json_data = serde_json::to_string(report)?.replace("</", "<\\/");
    let html = HTML_TEMPLATE.replace("__REPORT_JSON__", &json_data);

    tokio::fs::write(path, html)
        .await
        .map_err(|source| AppError::Io {
            path: path.to_path_buf(),
            source,
        })
}

const HTML_TEMPLATE: &str = r##"<!doctype html>
<html lang="it">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>schemacheck — Audit Report</title>
  <style>
    :root {
      --bg: #f8fafc;
      --card: #ffffff;
      --text: #0f172a;
      --muted: #64748b;
      --border: #e2e8f0;
      --err: #dc2626;
      --err-bg: #fef2f2;
      --warn: #d97706;
      --warn-bg: #fffbeb;
      --info: #2563eb;
      --info-bg: #eff6ff;
      --ok: #16a34a;
      --ok-bg: #f0fdf4;
      --accent: #0f172a;
    }
    * { box-sizing: border-box; }
    body {
      font-family: system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
      background: var(--bg);
      color: var(--text);
      margin: 0;
      padding: 2rem;
      line-height: 1.5;
    }
    .container { max-width: 1240px; margin: 0 auto; }
    header { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: center; gap: 1rem; margin-bottom: 1.25rem; }
    h1 { margin: 0; font-size: 1.6rem; }
    .meta { color: var(--muted); font-size: 0.88rem; margin-top: 0.2rem; }
    .actions { display: flex; flex-wrap: wrap; gap: 0.5rem; }
    button {
      padding: 0.45rem 0.8rem;
      border: 1px solid var(--border);
      border-radius: 6px;
      background: var(--card);
      color: var(--text);
      font-size: 0.85rem;
      font-weight: 500;
      cursor: pointer;
    }
    button:hover { background: #f1f5f9; }
    .kpis { display: grid; grid-template-columns: repeat(auto-fit, minmax(145px, 1fr)); gap: 0.75rem; margin-bottom: 1.25rem; }
    .kpi { background: var(--card); border: 1px solid var(--border); border-radius: 10px; padding: 0.85rem 1rem; }
    .kpi .label { font-size: 0.76rem; color: var(--muted); text-transform: uppercase; letter-spacing: 0.04em; }
    .kpi .value { font-size: 1.55rem; font-weight: 700; margin-top: 0.2rem; }
    .kpi.err .value { color: var(--err); }
    .kpi.warn .value { color: var(--warn); }
    .kpi.info .value { color: var(--info); }
    .kpi.ok .value { color: var(--ok); }
    .eval-card {
      background: var(--card);
      border: 1px solid var(--border);
      border-radius: 12px;
      padding: 1.25rem;
      margin-bottom: 1.25rem;
    }
    .eval-top {
      display: flex;
      flex-wrap: wrap;
      gap: 1.15rem;
      align-items: center;
      padding-bottom: 1rem;
      border-bottom: 1px solid var(--border);
    }
    .grade-box {
      display: flex;
      align-items: center;
      gap: 0.75rem;
      padding: 0.65rem 1rem;
      border-radius: 10px;
      min-width: 145px;
    }
    .grade-box.grade-A { background: var(--ok-bg); color: var(--ok); }
    .grade-box.grade-B { background: var(--info-bg); color: var(--info); }
    .grade-box.grade-C { background: var(--warn-bg); color: var(--warn); }
    .grade-box.grade-D, .grade-box.grade-F { background: var(--err-bg); color: var(--err); }
    .grade-letter { font-size: 2.1rem; font-weight: 800; line-height: 1; }
    .grade-score { font-size: 1.05rem; font-weight: 700; }
    .grade-sub { font-size: 0.74rem; opacity: 0.85; text-transform: uppercase; letter-spacing: 0.04em; }
    .eval-summary { flex: 1 1 320px; }
    .eval-status { font-size: 1.1rem; font-weight: 700; margin-bottom: 0.25rem; }
    .eval-overview { margin: 0; color: #334155; font-size: 0.92rem; }
    .pillars {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
      gap: 0.75rem;
      padding: 1rem 0;
      border-bottom: 1px solid var(--border);
    }
    .pillar-head { display: flex; justify-content: space-between; font-size: 0.82rem; font-weight: 600; margin-bottom: 0.3rem; }
    .bar { height: 8px; background: #e2e8f0; border-radius: 999px; overflow: hidden; }
    .bar-fill { height: 100%; border-radius: 999px; }
    .bar-fill.high { background: var(--ok); }
    .bar-fill.mid { background: var(--warn); }
    .bar-fill.low { background: var(--err); }
    .eval-cols {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
      gap: 1.25rem;
      padding-top: 1rem;
    }
    .eval-col h2 { margin: 0 0 0.6rem 0; font-size: 0.92rem; text-transform: uppercase; letter-spacing: 0.04em; color: var(--muted); }
    .prio-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 0.5rem; }
    .prio-item {
      border: 1px solid var(--border);
      border-radius: 8px;
      padding: 0.6rem 0.8rem;
      background: #fcfcfd;
      cursor: pointer;
      transition: border-color 0.15s;
    }
    .prio-item:hover { border-color: #94a3b8; background: #f8fafc; }
    .prio-top { display: flex; flex-wrap: wrap; gap: 0.4rem; align-items: center; margin-bottom: 0.2rem; }
    .prio-msg { font-size: 0.86rem; color: var(--text); }
    .prio-action { font-size: 0.8rem; color: #0369a1; margin-top: 0.2rem; }
    .strength-list { margin: 0; padding-left: 1.15rem; font-size: 0.88rem; color: #1e293b; display: flex; flex-direction: column; gap: 0.4rem; }
    .strength-list li::marker { color: var(--ok); }
    .chips { display: flex; flex-wrap: wrap; gap: 0.45rem; margin-bottom: 1.25rem; }
    .chip {
      display: inline-flex;
      align-items: center;
      gap: 0.4rem;
      padding: 0.28rem 0.65rem;
      border-radius: 999px;
      border: 1px solid var(--border);
      background: var(--card);
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
      font-size: 0.78rem;
      cursor: pointer;
    }
    .chip:hover { border-color: #94a3b8; }
    .chip.active { background: var(--accent); color: #fff; border-color: var(--accent); }
    .chip .cnt { font-weight: 700; opacity: 0.8; }
    .controls {
      background: var(--card);
      border: 1px solid var(--border);
      border-radius: 10px;
      padding: 0.9rem 1rem;
      display: flex;
      flex-wrap: wrap;
      gap: 0.65rem;
      margin-bottom: 1.25rem;
      align-items: center;
    }
    .controls input[type="search"], .controls select {
      padding: 0.45rem 0.7rem;
      border: 1px solid var(--border);
      border-radius: 6px;
      font-size: 0.88rem;
      background: #fff;
      color: var(--text);
    }
    .controls input[type="search"] { flex: 1 1 220px; }
    .toggle { display: inline-flex; align-items: center; gap: 0.35rem; font-size: 0.86rem; color: var(--text); cursor: pointer; }
    .segmented { display: inline-flex; border: 1px solid var(--border); border-radius: 6px; overflow: hidden; }
    .segmented button { border: 0; border-radius: 0; background: var(--card); padding: 0.42rem 0.75rem; }
    .segmented button + button { border-left: 1px solid var(--border); }
    .segmented button.active { background: var(--accent); color: #fff; }
    .group-meta { padding: 0.7rem 1rem; background: #f8fafc; border-bottom: 1px solid var(--border); font-size: 0.86rem; }
    .occ-table { width: 100%; border-collapse: collapse; font-size: 0.84rem; }
    .occ-table th, .occ-table td { text-align: left; padding: 0.5rem 0.85rem; border-top: 1px solid var(--border); vertical-align: top; }
    .occ-table th { background: #fcfcfd; color: var(--muted); font-weight: 600; font-size: 0.76rem; text-transform: uppercase; letter-spacing: 0.03em; border-top: 0; }
    .occ-table td.mono { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.8rem; word-break: break-all; }
    .badge {
      display: inline-block;
      padding: 0.14rem 0.5rem;
      border-radius: 999px;
      font-size: 0.73rem;
      font-weight: 600;
      text-transform: uppercase;
    }
    .badge.error { background: var(--err-bg); color: var(--err); }
    .badge.warning { background: var(--warn-bg); color: var(--warn); }
    .badge.info { background: var(--info-bg); color: var(--info); }
    .badge.ok { background: var(--ok-bg); color: var(--ok); }
    .badge.type { background: #f1f5f9; color: #334155; text-transform: none; font-weight: 500; }
    .badge.cat { background: #eef2ff; color: #4338ca; text-transform: none; font-weight: 500; }
    details.card {
      background: var(--card);
      border: 1px solid var(--border);
      border-radius: 10px;
      margin-bottom: 0.85rem;
      overflow: hidden;
    }
    summary.card-head {
      padding: 0.8rem 1rem;
      display: flex;
      flex-wrap: wrap;
      justify-content: space-between;
      align-items: center;
      gap: 0.5rem;
      background: #fcfcfd;
      cursor: pointer;
      list-style: none;
    }
    summary.card-head::-webkit-details-marker { display: none; }
    details.card[open] summary.card-head { border-bottom: 1px solid var(--border); }
    .url { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.88rem; word-break: break-all; font-weight: 600; }
    .head-right { display: flex; flex-wrap: wrap; gap: 0.35rem; align-items: center; }
    .finding { padding: 0.8rem 1rem; border-top: 1px solid var(--border); }
    .finding:first-child { border-top: 0; }
    .finding-top { display: flex; flex-wrap: wrap; gap: 0.45rem; align-items: center; margin-bottom: 0.3rem; }
    .code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.84rem; font-weight: 600; }
    .path { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.78rem; color: var(--muted); }
    .msg { margin: 0.2rem 0; }
    .diff { font-size: 0.84rem; color: var(--muted); margin-top: 0.25rem; }
    .diff code { background: #f1f5f9; padding: 0.1rem 0.35rem; border-radius: 4px; color: var(--text); }
    .hint { font-size: 0.84rem; color: #0369a1; margin-top: 0.25rem; }
    .suggestion-box {
      border-top: 1px solid var(--border);
      background: #f8fafc;
      padding: 0.9rem 1rem;
    }
    .suggestion-head {
      display: flex;
      flex-wrap: wrap;
      justify-content: space-between;
      align-items: center;
      gap: 0.5rem;
      margin-bottom: 0.55rem;
    }
    .suggestion-title {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 0.45rem;
      font-size: 0.86rem;
      font-weight: 600;
    }
    .suggestion-actions { display: flex; flex-wrap: wrap; gap: 0.35rem; }
    .suggestion-actions button { padding: 0.28rem 0.6rem; font-size: 0.78rem; }
    .suggestion-list { margin: 0.35rem 0 0.55rem 1.15rem; padding: 0; font-size: 0.82rem; color: #334155; }
    .suggestion-notes {
      margin: 0.35rem 0 0.55rem 0;
      padding: 0.5rem 0.75rem;
      border-radius: 6px;
      background: var(--warn-bg);
      color: #92400e;
      font-size: 0.82rem;
    }
    .suggestion-notes ul { margin: 0.25rem 0 0 1.1rem; padding: 0; }
    pre.suggestion-code {
      margin: 0;
      padding: 0.8rem 0.95rem;
      border-radius: 8px;
      background: #0f172a;
      color: #e2e8f0;
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
      font-size: 0.78rem;
      line-height: 1.45;
      overflow-x: auto;
      max-height: 380px;
    }
    .jump-btn {
      padding: 0.14rem 0.45rem;
      font-size: 0.73rem;
      margin-left: 0.35rem;
    }
    .llms-head {
      display: flex;
      flex-wrap: wrap;
      justify-content: space-between;
      align-items: center;
      gap: 0.75rem;
      padding-bottom: 0.85rem;
      border-bottom: 1px solid var(--border);
    }
    .llms-meta-grid {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
      gap: 0.65rem;
      padding: 0.85rem 0;
    }
    .llms-stat {
      background: #f8fafc;
      border: 1px solid var(--border);
      border-radius: 8px;
      padding: 0.55rem 0.75rem;
    }
    .llms-stat .label { font-size: 0.72rem; color: var(--muted); text-transform: uppercase; letter-spacing: 0.04em; }
    .llms-stat .value { font-size: 1.05rem; font-weight: 700; margin-top: 0.15rem; }
    .llms-quote {
      margin: 0.2rem 0 0.75rem 0;
      padding: 0.5rem 0.8rem;
      border-left: 3px solid var(--info);
      background: #f8fafc;
      color: #334155;
      font-size: 0.88rem;
    }
    .empty { padding: 2rem; text-align: center; color: var(--muted); background: var(--card); border: 1px solid var(--border); border-radius: 10px; }
  </style>
</head>
<body>
  <div class="container">
    <header>
      <div>
        <h1 id="title">schemacheck — Audit Report</h1>
        <div class="meta" id="meta"></div>
      </div>
      <div class="actions">
        <button id="expandAll" type="button">Espandi tutto</button>
        <button id="collapseAll" type="button">Comprimi tutto</button>
        <button id="exportCsv" type="button">Esporta CSV</button>
        <button id="exportJson" type="button">Esporta JSON</button>
      </div>
    </header>

    <section class="eval-card" id="evaluation"></section>
    <section class="eval-card" id="llmsCard" style="display:none"></section>
    <section class="eval-card" id="llmsSuggestCard" style="display:none"></section>
    <section class="kpis" id="kpis"></section>
    <section class="chips" id="ruleChips"></section>

    <section class="controls">
      <div class="segmented" role="group" aria-label="Modalità vista">
        <button id="viewGrouped" type="button">Per regola</button>
        <button id="viewPage" type="button">Per pagina</button>
      </div>
      <input id="search" type="search" placeholder="Cerca URL, codice regola, messaggio...">
      <select id="sevFilter">
        <option value="all">Tutte le severità</option>
        <option value="error">Solo Error</option>
        <option value="warning">Solo Warning</option>
        <option value="info">Solo Info</option>
      </select>
      <select id="catFilter">
        <option value="all">Tutte le categorie</option>
        <option value="syntax">Sintassi &amp; Grafo</option>
        <option value="schema-type">Profili Schema.org</option>
        <option value="adherence">Aderenza HTML</option>
        <option value="cross-page">Coerenza Cross-Page</option>
        <option value="llms-txt">llms.txt</option>
      </select>
      <select id="codeFilter">
        <option value="all">Tutte le regole</option>
      </select>
      <select id="typeFilter">
        <option value="all">Tutti gli @type</option>
      </select>
      <label class="toggle">
        <input id="onlyIssues" type="checkbox"> Solo con problemi
      </label>
      <label class="toggle" id="onlySugWrap" style="display:none">
        <input id="onlySuggestions" type="checkbox"> Solo con JSON-LD suggerito
      </label>
    </section>

    <main id="results"></main>
  </div>

  <script id="report-data" type="application/json">__REPORT_JSON__</script>
  <script>
    const report = JSON.parse(document.getElementById('report-data').textContent);
    let lastFilteredFindings = [];
    let viewMode = (report.summary && report.summary.pages_audited > 10) ? 'grouped' : 'page';

    function esc(s) {
      return String(s ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
    }

    document.getElementById('title').textContent = `schemacheck v${report.tool_version}`;
    const sugDirMeta = report.suggestions_dir ? ` · Snippet JSON-LD: ${report.suggestions_dir}` : '';
    document.getElementById('meta').textContent =
      `Modalità: ${report.mode} · Target: ${report.target || '-'} · Durata: ${report.duration_ms} ms · Generato: ${new Date(report.generated_at).toLocaleString()}${sugDirMeta}`;

    const s = report.summary;
    const ev = report.evaluation;
    const evalEl = document.getElementById('evaluation');
    if (ev && ev.grade) {
      const barCls = v => v >= 80 ? 'high' : (v >= 55 ? 'mid' : 'low');
      const pillarHtml = (label, val) => `
        <div>
          <div class="pillar-head"><span>${label}</span><span>${val}/100</span></div>
          <div class="bar"><div class="bar-fill ${barCls(val)}" style="width:${val}%"></div></div>
        </div>
      `;
      const scopeLabel = sc => sc === 'template' ? 'Template' : (sc === 'site' ? 'Cross-page' : 'Puntuale');
      const priosHtml = (ev.top_priorities || []).length
        ? `<ul class="prio-list">${ev.top_priorities.map(p => `
            <li class="prio-item" data-code="${esc(p.code)}" title="Clicca per filtrare questa regola">
              <div class="prio-top">
                <span class="badge ${esc(p.severity)}">${esc(p.severity)}</span>
                <span class="code">${esc(p.code)}</span>
                <span class="badge cat">${scopeLabel(p.scope)}</span>
                ${p.schema_type ? `<span class="badge type">${esc(p.schema_type)}</span>` : ''}
                <span class="badge type">${p.affected_pages} ${p.affected_pages === 1 ? 'pag.' : 'pag.'}</span>
              </div>
              <div class="prio-msg">${esc(p.summary)}</div>
              ${p.action ? `<div class="prio-action">${esc(p.action)}</div>` : ''}
            </li>`).join('')}</ul>`
        : '<div class="meta">Nessun intervento prioritario: nessun errore o warning rilevato.</div>';

      const strengthsHtml = (ev.strengths || []).length
        ? `<ul class="strength-list">${ev.strengths.map(st => `<li>${esc(st)}</li>`).join('')}</ul>`
        : '<div class="meta">Nessun punto di forza automatico rilevato.</div>';

      evalEl.innerHTML = `
        <div class="eval-top">
          <div class="grade-box grade-${esc(ev.grade)}">
            <div class="grade-letter">${esc(ev.grade)}</div>
            <div>
              <div class="grade-score">${ev.score}/100</div>
              <div class="grade-sub">Salute JSON-LD</div>
            </div>
          </div>
          <div class="eval-summary">
            <div class="eval-status">${esc(ev.status)}</div>
            <p class="eval-overview">${esc(ev.overview)}</p>
          </div>
        </div>
        <div class="pillars">
          ${pillarHtml('Copertura JSON-LD', ev.pillars.coverage)}
          ${pillarHtml('Sintassi & Grafo', ev.pillars.syntax)}
          ${pillarHtml('Completezza Schema.org', ev.pillars.schema_completeness)}
          ${pillarHtml('Aderenza & Coerenza', ev.pillars.adherence)}
        </div>
        <div class="eval-cols">
          <div class="eval-col">
            <h2>Interventi prioritari (clicca per filtrare)</h2>
            ${priosHtml}
          </div>
          <div class="eval-col">
            <h2>Punti di forza</h2>
            ${strengthsHtml}
          </div>
        </div>
      `;
      evalEl.querySelectorAll('.prio-item').forEach(item => {
        item.addEventListener('click', () => {
          const targetCode = item.dataset.code;
          codeFilter.value = codeFilter.value === targetCode ? 'all' : targetCode;
          render();
          document.getElementById('results').scrollIntoView({ behavior: 'smooth', block: 'start' });
        });
      });
    } else {
      evalEl.style.display = 'none';
    }

    const llms = report.llms_txt;
    const llmsEl = document.getElementById('llmsCard');
    if (llms) {
      llmsEl.style.display = 'block';
      const llmsBadgeCls = (!llms.present || llms.errors > 0)
        ? 'error'
        : (llms.warnings > 0 ? 'warning' : 'ok');
      const linkStatusBadge = st => {
        if (st === 'ok') return '<span class="badge ok">OK</span>';
        if (st === 'broken' || st === 'invalid') return `<span class="badge error">${esc(st)}</span>`;
        if (st === 'noindex' || st === 'non-canonical') return `<span class="badge warning">${esc(st)}</span>`;
        return `<span class="badge info">${esc(st)}</span>`;
      };
      const covText = llms.audited_pages_total > 0
        ? `${llms.audited_pages_covered} / ${llms.audited_pages_total}`
        : 'n/d';
      const linksTable = (llms.links || []).length
        ? `<details style="margin-top:0.5rem">
            <summary style="cursor:pointer;font-size:0.86rem;font-weight:600;color:var(--text)">Ispeziona ${llms.links.length} link in /llms.txt</summary>
            <table class="occ-table" style="margin-top:0.5rem">
              <thead><tr><th>Riga</th><th>Sezione</th><th>Titolo</th><th>URL</th><th>Stato</th><th>Note</th></tr></thead>
              <tbody>
                ${llms.links.map(l => `
                  <tr>
                    <td class="mono">L${l.line}</td>
                    <td>${esc(l.section || '-')}${l.is_optional ? ' <span class="badge type">optional</span>' : ''}</td>
                    <td>${esc(l.title)}</td>
                    <td class="mono">${esc(l.resolved_url || l.raw_url)}</td>
                    <td>${linkStatusBadge(l.status)}</td>
                    <td>${esc(l.note || (l.http_status ? `HTTP ${l.http_status}` : '-'))}</td>
                  </tr>
                `).join('')}
              </tbody>
            </table>
          </details>`
        : '';

      const llmsFindingsTotal = (llms.errors || 0) + (llms.warnings || 0) + (llms.infos || 0);
      const fullTxt = llms.full_txt;
      const fullHtml = (fullTxt && fullTxt.present)
        ? `<div class="llms-stat"><div class="label">/llms-full.txt</div><div class="value">${esc(fullTxt.status_label)} (${fullTxt.bytes} B · ~${fullTxt.estimated_tokens} tok)</div></div>`
        : '';
      llmsEl.innerHTML = `
        <div class="llms-head">
          <div style="display:flex;flex-wrap:wrap;align-items:center;gap:0.6rem">
            <span class="badge ${llmsBadgeCls}">${esc(llms.status_label || (llms.present ? 'Presente' : 'Assente'))}</span>
            <strong style="font-size:1.05rem">Audit /llms.txt</strong>
            <span class="meta" style="margin:0">${esc(llms.source_url)}${llms.http_status ? ` · HTTP ${llms.http_status}` : ''}</span>
          </div>
          ${llmsFindingsTotal > 0 ? '<button type="button" id="filterLlmsBtn">Filtra finding llms.txt</button>' : ''}
        </div>
        ${llms.present ? `
          <div class="llms-meta-grid">
            <div class="llms-stat"><div class="label">Titolo (# H1)</div><div class="value">${esc(llms.h1 || 'Mancante')}</div></div>
            <div class="llms-stat"><div class="label">Sezioni / Link</div><div class="value">${llms.sections_count} / ${llms.links_total}</div></div>
            <div class="llms-stat"><div class="label">Link rotti</div><div class="value" style="color:${llms.links_broken > 0 ? 'var(--err)' : 'var(--ok)'}">${llms.links_broken}</div></div>
            <div class="llms-stat"><div class="label">Copertura pagine</div><div class="value">${covText}</div></div>
            <div class="llms-stat"><div class="label">Dimensione</div><div class="value">${llms.bytes} B (~${llms.estimated_tokens} tok)</div></div>
            <div class="llms-stat"><div class="label">Finding llms.txt</div><div class="value">${llms.errors} err · ${llms.warnings} warn · ${llms.infos} info</div></div>
            ${fullHtml}
          </div>
          ${llms.summary ? `<blockquote class="llms-quote">${esc(llms.summary)}</blockquote>` : ''}
          ${linksTable}
        ` : `<p class="meta" style="margin:0.75rem 0 0 0">Nessun file <code>/llms.txt</code> valido rilevato su <code>${esc(llms.source_url)}</code>.</p>${fullTxt && fullTxt.present ? `<div class="llms-meta-grid">${fullHtml}</div>` : ''}`}
      `;
      const filterBtn = document.getElementById('filterLlmsBtn');
      if (filterBtn) {
        filterBtn.addEventListener('click', () => {
          document.getElementById('catFilter').value = 'llms-txt';
          render();
          document.getElementById('results').scrollIntoView({ behavior: 'smooth', block: 'start' });
        });
      }
    }

    const llmsDraft = report.suggested_llms_txt;
    const llmsSugEl = document.getElementById('llmsSuggestCard');
    if (llmsDraft && llmsDraft.content) {
      llmsSugEl.style.display = 'block';
      const notesHtml = (llmsDraft.notes || []).length
        ? `<div class="suggestion-notes" style="margin-top:0.75rem"><strong>Note sulla bozza generata:</strong><ul>${llmsDraft.notes.map(n => `<li>${esc(n)}</li>`).join('')}</ul></div>`
        : '';
      const fileTag = llmsDraft.output_file ? ` · File: ${esc(llmsDraft.output_file)}` : '';
      llmsSugEl.innerHTML = `
        <div class="llms-head">
          <div style="display:flex;flex-wrap:wrap;align-items:center;gap:0.6rem">
            <span class="badge info">Generato</span>
            <strong style="font-size:1.05rem">Bozza /llms.txt suggerita</strong>
            <span class="meta" style="margin:0">${llmsDraft.sections_count} sezioni · ${llmsDraft.links_count} link · ${llmsDraft.bytes} B (~${llmsDraft.estimated_tokens} tok)${fileTag}</span>
          </div>
          <div class="suggestion-actions">
            <button type="button" id="copyLlmsDraftBtn">Copia Markdown</button>
            <button type="button" id="dlLlmsDraftBtn">Scarica llms.txt</button>
          </div>
        </div>
        ${notesHtml}
        <pre class="suggestion-code" style="margin-top:0.75rem"><code>${esc(llmsDraft.content)}</code></pre>
      `;
      document.getElementById('copyLlmsDraftBtn').addEventListener('click', ev => {
        const btn = ev.currentTarget;
        const orig = btn.textContent;
        const done = () => {
          btn.textContent = 'Copiato!';
          setTimeout(() => { btn.textContent = orig; }, 1400);
        };
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(llmsDraft.content).then(done).catch(() => {});
        } else {
          const ta = document.createElement('textarea');
          ta.value = llmsDraft.content;
          document.body.appendChild(ta);
          ta.select();
          document.execCommand('copy');
          document.body.removeChild(ta);
          done();
        }
      });
      document.getElementById('dlLlmsDraftBtn').addEventListener('click', () => {
        downloadFile('llms.txt', llmsDraft.content, 'text/markdown;charset=utf-8');
      });
    }

    const cleanPages = (report.pages || []).filter(p => !p.skipped && (p.findings || []).every(f => f.severity === 'info')).length;
    const suggestedPagesCount = (report.pages || []).filter(p => !!p.suggested_jsonld).length;
    const pagesByUrl = new Map((report.pages || []).map((p, idx) => [p.url, { page: p, idx }]));
    if (suggestedPagesCount > 0) {
      document.getElementById('onlySugWrap').style.display = 'inline-flex';
    }
    document.getElementById('kpis').innerHTML = `
      <div class="kpi"><div class="label">Pagine auditate</div><div class="value">${s.pages_audited} / ${s.pages_total}</div></div>
      <div class="kpi ok"><div class="label">Con JSON-LD</div><div class="value">${s.pages_with_jsonld}</div></div>
      <div class="kpi ok"><div class="label">Pagine pulite</div><div class="value">${cleanPages}</div></div>
      <div class="kpi err"><div class="label">Errori</div><div class="value">${s.errors}</div></div>
      <div class="kpi warn"><div class="label">Warning</div><div class="value">${s.warnings}</div></div>
      <div class="kpi info"><div class="label">Info</div><div class="value">${s.infos}</div></div>
      ${llms ? `<div class="kpi ${(!llms.present || llms.errors > 0) ? 'err' : (llms.warnings > 0 ? 'warn' : 'ok')}" id="kpiLlms" style="cursor:pointer" title="Vai alla sezione Audit /llms.txt"><div class="label">/llms.txt</div><div class="value">${llms.present ? (llms.errors > 0 ? `${llms.errors} err` : (llms.warnings > 0 ? `${llms.warnings} warn` : 'OK')) : 'Assente'}</div></div>` : ''}
      ${suggestedPagesCount > 0 ? `<div class="kpi info" id="kpiSuggestions" style="cursor:pointer" title="Mostra le pagine con JSON-LD suggerito"><div class="label">JSON-LD suggeriti</div><div class="value">${suggestedPagesCount}</div></div>` : ''}
    `;
    const kpiLlms = document.getElementById('kpiLlms');
    if (kpiLlms) {
      kpiLlms.addEventListener('click', () => {
        document.getElementById('llmsCard').scrollIntoView({ behavior: 'smooth', block: 'start' });
      });
    }
    const kpiSug = document.getElementById('kpiSuggestions');
    if (kpiSug) {
      kpiSug.addEventListener('click', () => {
        viewMode = 'page';
        document.getElementById('onlySuggestions').checked = true;
        render();
        document.getElementById('results').scrollIntoView({ behavior: 'smooth', block: 'start' });
      });
    }

    const codeFilter = document.getElementById('codeFilter');
    const ruleChips = document.getElementById('ruleChips');
    const sortedRules = Object.entries(s.findings_by_code || {}).sort((a, b) => b[1] - a[1]);

    sortedRules.forEach(([code, count]) => {
      const opt = document.createElement('option');
      opt.value = code;
      opt.textContent = `${code} (${count})`;
      codeFilter.appendChild(opt);

      const chip = document.createElement('button');
      chip.type = 'button';
      chip.className = 'chip';
      chip.dataset.code = code;
      chip.innerHTML = `<span>${esc(code)}</span><span class="cnt">${count}</span>`;
      chip.addEventListener('click', () => {
        codeFilter.value = codeFilter.value === code ? 'all' : code;
        render();
      });
      ruleChips.appendChild(chip);
    });

    const typeFilter = document.getElementById('typeFilter');
    Object.entries(s.schema_type_counts || {}).sort((a, b) => b[1] - a[1]).forEach(([t, count]) => {
      const opt = document.createElement('option');
      opt.value = t;
      opt.textContent = `${t} (${count})`;
      typeFilter.appendChild(opt);
    });

    function renderFinding(f) {
      const diff = (f.expected || f.found)
        ? `<div class="diff">${f.expected ? `Atteso: <code>${esc(f.expected)}</code> ` : ''}${f.found ? `Trovato: <code>${esc(f.found)}</code>` : ''}</div>`
        : '';
      const hint = f.hint ? `<div class="hint">Suggerimento: ${esc(f.hint)}</div>` : '';
      return `
        <div class="finding">
          <div class="finding-top">
            <span class="badge ${esc(f.severity)}">${esc(f.severity)}</span>
            <span class="code">${esc(f.code)}</span>
            <span class="badge cat">${esc(f.category)}</span>
            ${f.schema_type ? `<span class="badge type">${esc(f.schema_type)}</span>` : ''}
            ${f.json_path ? `<span class="path">${esc(f.json_path)}</span>` : ''}
          </div>
          <div class="msg">${esc(f.message)}</div>
          ${diff}
          ${hint}
        </div>
      `;
    }

    function countBySev(findings) {
      let e = 0, w = 0, i = 0;
      for (const f of findings) {
        if (f.severity === 'error') e++;
        else if (f.severity === 'warning') w++;
        else i++;
      }
      const pills = [];
      if (e) pills.push(`<span class="badge error">${e} err</span>`);
      if (w) pills.push(`<span class="badge warning">${w} warn</span>`);
      if (i) pills.push(`<span class="badge info">${i} info</span>`);
      if (!e && !w && !i) pills.push(`<span class="badge ok">OK</span>`);
      return pills.join(' ');
    }

    function render() {
      const q = document.getElementById('search').value.trim().toLowerCase();
      const sev = document.getElementById('sevFilter').value;
      const cat = document.getElementById('catFilter').value;
      const code = codeFilter.value;
      const schemaType = typeFilter.value;
      const onlyIssues = document.getElementById('onlyIssues').checked;
      const onlySuggestions = document.getElementById('onlySuggestions').checked;

      document.querySelectorAll('.chip').forEach(el => {
        el.classList.toggle('active', el.dataset.code === code);
      });
      document.getElementById('viewGrouped').classList.toggle('active', viewMode === 'grouped');
      document.getElementById('viewPage').classList.toggle('active', viewMode === 'page');

      const matchFinding = f => {
        if (sev !== 'all' && f.severity !== sev) return false;
        if (cat !== 'all' && f.category !== cat) return false;
        if (code !== 'all' && f.code !== code) return false;
        if (schemaType !== 'all' && f.schema_type !== schemaType) return false;
        if (q) {
          const hay = `${f.page_url} ${f.code} ${f.message} ${f.schema_type || ''} ${f.found || ''} ${f.expected || ''}`.toLowerCase();
          if (!hay.includes(q)) return false;
        }
        return true;
      };

      const chunks = [];
      lastFilteredFindings = [];

      if (viewMode === 'grouped') {
        const allFindings = [
          ...(report.site_findings || []),
          ...(report.pages || []).flatMap(p => (p.findings || []))
        ].filter(matchFinding);

        lastFilteredFindings.push(...allFindings);

        const canonicalGroupMsg = f => {
          if (f.code === 'ASSET_BROKEN') return 'Asset image/logo dichiarati nel JSON-LD non raggiungibili o mancanti.';
          if (f.code === 'MATCH_PRICE_VISIBLE') return 'Prezzo dichiarato in Offer.price non presente nel testo visibile della pagina.';
          if (f.code === 'JSONLD_SYNTAX_ERROR') return 'Errore di sintassi JSON in un blocco application/ld+json.';
          if (f.code === 'GRAPH_DANGLING_ID') return 'Riferimento @id senza nodo corrispondente nel grafo JSON-LD della pagina.';
          if (f.code === 'LLMS_LINK_BROKEN') return 'Link in /llms.txt non raggiungibili o inesistenti.';
          if (f.code === 'LLMS_LINK_TITLE_MISMATCH') return 'Titoli dei link in /llms.txt non coerenti con titolo/H1/JSON-LD della pagina.';
          if (f.code === 'LLMS_LINK_DESC_MISSING') return 'Link in /llms.txt privi di breve descrizione dopo l\'URL.';
          if (f.code === 'LLMS_LINK_DESC_MISMATCH') return 'Descrizioni in /llms.txt con bassa sovrapposizione con la pagina puntata.';
          if (f.code === 'LLMS_LINK_DUPLICATE') return 'URL duplicati elencati più volte in /llms.txt.';
          if (f.code === 'LLMS_FULL_INCONSISTENT') return 'Incoerenza rilevata tra /llms-full.txt e /llms.txt.';
          return f.message;
        };

        const groups = new Map();
        for (const f of allFindings) {
          const groupMsg = canonicalGroupMsg(f);
          const key = `${f.severity}||${f.code}||${f.category}||${f.schema_type || ''}||${groupMsg}`;
          if (!groups.has(key)) {
            groups.set(key, { sample: f, groupMsg, items: [], pages: new Set() });
          }
          const g = groups.get(key);
          g.items.push(f);
          g.pages.add(f.page_url);
        }

        const sevOrder = { error: 0, warning: 1, info: 2 };
        const sortedGroups = Array.from(groups.values()).sort((a, b) =>
          (sevOrder[a.sample.severity] - sevOrder[b.sample.severity]) || (b.items.length - a.items.length)
        );

        for (const g of sortedGroups) {
          const f = g.sample;
          const rows = g.items.map(item => {
            const entry = pagesByUrl.get(item.page_url);
            const hasSug = entry && entry.page.suggested_jsonld;
            const jumpBtn = hasSug
              ? `<button type="button" class="jump-btn" data-jump-url="${esc(item.page_url)}">JSON-LD</button>`
              : '';
            return `
            <tr>
              <td class="mono">${esc(item.page_url)}${jumpBtn}</td>
              <td class="mono">${esc(item.json_path || '-')}</td>
              <td>${item.found ? `<code>${esc(item.found)}</code>` : '-'}</td>
              <td>${item.expected ? `<code>${esc(item.expected)}</code>` : '-'}</td>
            </tr>
          `;
          }).join('');
          const countLabel = g.pages.size === g.items.length
            ? `${g.pages.size} ${g.pages.size === 1 ? 'pagina' : 'pagine'}`
            : `${g.items.length} occorrenze (${g.pages.size} pag.)`;
          chunks.push(`
            <details class="card" ${g.items.length <= 8 ? 'open' : ''}>
              <summary class="card-head">
                <div class="finding-top" style="margin:0">
                  <span class="badge ${esc(f.severity)}">${esc(f.severity)}</span>
                  <span class="code">${esc(f.code)}</span>
                  <span class="badge cat">${esc(f.category)}</span>
                  ${f.schema_type ? `<span class="badge type">${esc(f.schema_type)}</span>` : ''}
                  <span>${esc(g.groupMsg)}</span>
                </div>
                <div class="head-right"><span class="badge type">${esc(countLabel)}</span></div>
              </summary>
              ${f.hint ? `<div class="group-meta"><strong>Suggerimento:</strong> ${esc(f.hint)}</div>` : ''}
              <table class="occ-table">
                <thead>
                  <tr><th>Pagina</th><th>Percorso JSON</th><th>Trovato</th><th>Atteso</th></tr>
                </thead>
                <tbody>${rows}</tbody>
              </table>
            </details>
          `);
        }

        document.getElementById('results').innerHTML = chunks.length
          ? chunks.join('')
          : '<div class="empty">Nessun finding corrispondente ai filtri selezionati.</div>';
        document.querySelectorAll('.jump-btn').forEach(btn => {
          btn.addEventListener('click', () => {
            document.getElementById('search').value = btn.dataset.jumpUrl || '';
            viewMode = 'page';
            render();
          });
        });
        return;
      }

      const hasFilterActive = sev !== 'all' || cat !== 'all' || code !== 'all' || onlyIssues || onlySuggestions || q !== '';
      const autoOpen = hasFilterActive || (report.pages || []).length <= 10;

      const siteFindings = onlySuggestions ? [] : (report.site_findings || []).filter(matchFinding);
      const crossPageFindings = siteFindings.filter(f => f.category !== 'llms-txt');
      const llmsFindings = siteFindings.filter(f => f.category === 'llms-txt');
      if (llmsFindings.length) {
        lastFilteredFindings.push(...llmsFindings);
        chunks.push(`
          <details class="card" open>
            <summary class="card-head">
              <div class="url">Audit /llms.txt</div>
              <div class="head-right">${countBySev(llmsFindings)}</div>
            </summary>
            <div>${llmsFindings.map(renderFinding).join('')}</div>
          </details>
        `);
      }
      if (crossPageFindings.length) {
        lastFilteredFindings.push(...crossPageFindings);
        chunks.push(`
          <details class="card" open>
            <summary class="card-head">
              <div class="url">Coerenza Cross-Page (&lt;site&gt;)</div>
              <div class="head-right">${countBySev(crossPageFindings)}</div>
            </summary>
            <div>${crossPageFindings.map(renderFinding).join('')}</div>
          </details>
        `);
      }

      const pagesList = report.pages || [];
      for (let pageIdx = 0; pageIdx < pagesList.length; pageIdx++) {
        const page = pagesList[pageIdx];
        if (onlySuggestions && !page.suggested_jsonld) continue;
        if (schemaType !== 'all' && !(page.schema_types || []).includes(schemaType)) continue;
        const pageFindings = (page.findings || []).filter(matchFinding);
        const pageMatchesQuery = !q || page.url.toLowerCase().includes(q) || pageFindings.length > 0;

        if (!pageMatchesQuery) continue;
        if ((sev !== 'all' || cat !== 'all' || code !== 'all' || onlyIssues) && pageFindings.length === 0) continue;

        lastFilteredFindings.push(...pageFindings);

        const badges = (page.schema_types || []).map(t => `<span class="badge type">${esc(t)}</span>`).join(' ');
        const sugBadge = page.suggested_jsonld
          ? `<span class="badge ${page.suggested_jsonld.mode === 'generated' ? 'info' : 'ok'}">${page.suggested_jsonld.mode === 'generated' ? 'JSON-LD generato' : 'JSON-LD corretto'}</span>`
          : '';
        const sevPills = page.skipped ? '<span class="badge type">skipped</span>' : countBySev(pageFindings);
        const body = page.skipped
          ? `<div class="finding"><span class="meta">Saltata: ${esc(page.skip_reason)}</span></div>`
          : pageFindings.length
            ? pageFindings.map(renderFinding).join('')
            : `<div class="finding"><span class="meta">Nessun problema rilevato (${page.jsonld_blocks} blocchi JSON-LD).</span></div>`;

        let sugHtml = '';
        if (page.suggested_jsonld) {
          const sug = page.suggested_jsonld;
          const modeLabel = sug.mode === 'generated'
            ? 'JSON-LD generato dai metadati HTML (pronto da incollare in &lt;head&gt;)'
            : 'JSON-LD corretto automaticamente (sostituire i blocchi esistenti)';
          const fileTag = sug.output_file ? `<span class="path">File: ${esc(sug.output_file)}</span>` : '';
          const changesList = (sug.changes || []).length
            ? `<ul class="suggestion-list">${sug.changes.map(c => `<li>${esc(c)}</li>`).join('')}</ul>`
            : '';
          const notesBox = (sug.manual_notes || []).length
            ? `<div class="suggestion-notes"><strong>Da verificare manualmente:</strong><ul>${sug.manual_notes.map(n => `<li>${esc(n)}</li>`).join('')}</ul></div>`
            : '';
          sugHtml = `
            <div class="suggestion-box">
              <div class="suggestion-head">
                <div class="suggestion-title">
                  <span class="badge ${sug.mode === 'generated' ? 'info' : 'ok'}">${sug.mode === 'generated' ? 'Generato' : 'Corretto'}</span>
                  <span>${modeLabel}</span>
                  ${fileTag}
                </div>
                <div class="suggestion-actions">
                  <button type="button" class="copy-script-btn" data-page-idx="${pageIdx}">Copia &lt;script&gt;</button>
                  <button type="button" class="copy-json-btn" data-page-idx="${pageIdx}">Copia JSON</button>
                  <button type="button" class="dl-sug-btn" data-page-idx="${pageIdx}">Scarica file</button>
                </div>
              </div>
              ${changesList}
              ${notesBox}
              <pre class="suggestion-code"><code>${esc(sug.html_snippet)}</code></pre>
            </div>
          `;
        }

        chunks.push(`
          <details class="card" ${autoOpen && (pageFindings.length > 0 || page.suggested_jsonld) ? 'open' : ''}>
            <summary class="card-head">
              <div class="url">${esc(page.url)}</div>
              <div class="head-right">${sugBadge} ${badges} ${sevPills}</div>
            </summary>
            <div>${body}${sugHtml}</div>
          </details>
        `);
      }

      document.getElementById('results').innerHTML = chunks.length
        ? chunks.join('')
        : '<div class="empty">Nessun risultato corrispondente ai filtri selezionati.</div>';

      const copyWithFeedback = (btn, text) => {
        const orig = btn.textContent;
        const done = () => {
          btn.textContent = 'Copiato!';
          setTimeout(() => { btn.textContent = orig; }, 1400);
        };
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(text).then(done).catch(() => {});
        } else {
          const ta = document.createElement('textarea');
          ta.value = text;
          document.body.appendChild(ta);
          ta.select();
          document.execCommand('copy');
          document.body.removeChild(ta);
          done();
        }
      };

      document.querySelectorAll('.copy-script-btn').forEach(btn => {
        btn.addEventListener('click', () => {
          const p = pagesList[Number(btn.dataset.pageIdx)];
          if (p && p.suggested_jsonld) copyWithFeedback(btn, p.suggested_jsonld.html_snippet);
        });
      });
      document.querySelectorAll('.copy-json-btn').forEach(btn => {
        btn.addEventListener('click', () => {
          const p = pagesList[Number(btn.dataset.pageIdx)];
          if (p && p.suggested_jsonld) {
            const blocks = p.suggested_jsonld.json_blocks || [];
            const payload = blocks.length === 1 ? blocks[0] : blocks;
            copyWithFeedback(btn, JSON.stringify(payload, null, 2));
          }
        });
      });
      document.querySelectorAll('.dl-sug-btn').forEach(btn => {
        btn.addEventListener('click', () => {
          const p = pagesList[Number(btn.dataset.pageIdx)];
          if (p && p.suggested_jsonld) {
            const fname = (p.suggested_jsonld.output_file || 'jsonld-suggestion.jsonld.html').split('/').pop();
            downloadFile(fname, p.suggested_jsonld.html_snippet + '\n', 'text/html;charset=utf-8');
          }
        });
      });
    }

    function downloadFile(filename, content, mime) {
      const blob = new Blob([content], { type: mime });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = filename;
      a.click();
      URL.revokeObjectURL(url);
    }

    document.getElementById('viewGrouped').addEventListener('click', () => {
      viewMode = 'grouped';
      render();
    });
    document.getElementById('viewPage').addEventListener('click', () => {
      viewMode = 'page';
      render();
    });
    document.getElementById('expandAll').addEventListener('click', () => {
      document.querySelectorAll('details.card').forEach(d => { d.open = true; });
    });
    document.getElementById('collapseAll').addEventListener('click', () => {
      document.querySelectorAll('details.card').forEach(d => { d.open = false; });
    });
    document.getElementById('exportJson').addEventListener('click', () => {
      downloadFile('schemacheck-filtered.json', JSON.stringify(lastFilteredFindings, null, 2), 'application/json');
    });
    document.getElementById('exportCsv').addEventListener('click', () => {
      const cols = ['severity', 'category', 'code', 'page_url', 'schema_type', 'json_path', 'message', 'expected', 'found'];
      const csvEscape = v => `"${String(v ?? '').replace(/"/g, '""')}"`;
      const rows = [cols.join(',')].concat(
        lastFilteredFindings.map(f => cols.map(c => csvEscape(f[c])).join(','))
      );
      downloadFile('schemacheck-filtered.csv', rows.join('\n'), 'text/csv;charset=utf-8');
    });

    ['search', 'sevFilter', 'catFilter', 'codeFilter', 'typeFilter', 'onlyIssues', 'onlySuggestions'].forEach(id => {
      const el = document.getElementById(id);
      el.addEventListener('input', render);
      el.addEventListener('change', render);
    });
    render();
  </script>
</body>
</html>
"##;
