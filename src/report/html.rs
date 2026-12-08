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
    document.getElementById('meta').textContent =
      `Modalità: ${report.mode} · Target: ${report.target || '-'} · Durata: ${report.duration_ms} ms · Generato: ${new Date(report.generated_at).toLocaleString()}`;

    const s = report.summary;
    const cleanPages = (report.pages || []).filter(p => !p.skipped && (p.findings || []).every(f => f.severity === 'info')).length;
    document.getElementById('kpis').innerHTML = `
      <div class="kpi"><div class="label">Pagine auditate</div><div class="value">${s.pages_audited} / ${s.pages_total}</div></div>
      <div class="kpi ok"><div class="label">Con JSON-LD</div><div class="value">${s.pages_with_jsonld}</div></div>
      <div class="kpi ok"><div class="label">Pagine pulite</div><div class="value">${cleanPages}</div></div>
      <div class="kpi err"><div class="label">Errori</div><div class="value">${s.errors}</div></div>
      <div class="kpi warn"><div class="label">Warning</div><div class="value">${s.warnings}</div></div>
      <div class="kpi info"><div class="label">Info</div><div class="value">${s.infos}</div></div>
    `;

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

        const groups = new Map();
        for (const f of allFindings) {
          const key = `${f.severity}||${f.code}||${f.category}||${f.schema_type || ''}||${f.message}`;
          if (!groups.has(key)) {
            groups.set(key, { sample: f, items: [], pages: new Set() });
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
          const rows = g.items.map(item => `
            <tr>
              <td class="mono">${esc(item.page_url)}</td>
              <td class="mono">${esc(item.json_path || '-')}</td>
              <td>${item.found ? `<code>${esc(item.found)}</code>` : '-'}</td>
              <td>${item.expected ? `<code>${esc(item.expected)}</code>` : '-'}</td>
            </tr>
          `).join('');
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
                  <span>${esc(f.message)}</span>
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
        return;
      }

      const hasFilterActive = sev !== 'all' || cat !== 'all' || code !== 'all' || onlyIssues || q !== '';
      const autoOpen = hasFilterActive || (report.pages || []).length <= 10;

      const siteFindings = (report.site_findings || []).filter(matchFinding);
      if (siteFindings.length) {
        lastFilteredFindings.push(...siteFindings);
        chunks.push(`
          <details class="card" open>
            <summary class="card-head">
              <div class="url">Coerenza Cross-Page (&lt;site&gt;)</div>
              <div class="head-right">${countBySev(siteFindings)}</div>
            </summary>
            <div>${siteFindings.map(renderFinding).join('')}</div>
          </details>
        `);
      }

      for (const page of (report.pages || [])) {
        if (schemaType !== 'all' && !(page.schema_types || []).includes(schemaType)) continue;
        const pageFindings = (page.findings || []).filter(matchFinding);
        const pageMatchesQuery = !q || page.url.toLowerCase().includes(q) || pageFindings.length > 0;

        if (!pageMatchesQuery) continue;
        if ((sev !== 'all' || cat !== 'all' || code !== 'all' || onlyIssues) && pageFindings.length === 0) continue;

        lastFilteredFindings.push(...pageFindings);

        const badges = (page.schema_types || []).map(t => `<span class="badge type">${esc(t)}</span>`).join(' ');
        const sevPills = page.skipped ? '<span class="badge type">skipped</span>' : countBySev(pageFindings);
        const body = page.skipped
          ? `<div class="finding"><span class="meta">Saltata: ${esc(page.skip_reason)}</span></div>`
          : pageFindings.length
            ? pageFindings.map(renderFinding).join('')
            : `<div class="finding"><span class="meta">Nessun problema rilevato (${page.jsonld_blocks} blocchi JSON-LD).</span></div>`;

        chunks.push(`
          <details class="card" ${autoOpen && pageFindings.length > 0 ? 'open' : ''}>
            <summary class="card-head">
              <div class="url">${esc(page.url)}</div>
              <div class="head-right">${badges} ${sevPills}</div>
            </summary>
            <div>${body}</div>
          </details>
        `);
      }

      document.getElementById('results').innerHTML = chunks.length
        ? chunks.join('')
        : '<div class="empty">Nessun risultato corrispondente ai filtri selezionati.</div>';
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

    ['search', 'sevFilter', 'catFilter', 'codeFilter', 'typeFilter', 'onlyIssues'].forEach(id => {
      const el = document.getElementById(id);
      el.addEventListener('input', render);
      el.addEventListener('change', render);
    });
    render();
  </script>
</body>
</html>
"##;
