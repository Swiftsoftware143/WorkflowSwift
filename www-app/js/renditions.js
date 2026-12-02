"use strict";
const rendQs = (extra) => (S.rendStatus && S.rendStatus !== 'all' ? 'status=' + S.rendStatus + '&' : '') + (extra || 'limit=60');

const loadRenditions = async () => { S.loading = true; renderApp();
  try { S.rendSummary = await API.renditionSummary();
    const r = await API.listRenditions(rendQs()); S.renditions = r.renditions || []; S.rendWf = ''; }
  catch(e){ toast(e.message, 'err'); S.rendSummary = {}; S.renditions = []; }
  S.loading = false; renderApp(); };

const loadWfRenditions = async (wfId) => { S.rendWf = wfId || ''; S.rendSel = []; S.renditions = null;
  S.loading = true; renderApp();
  try { const r = wfId ? await API.workflowRenditions(wfId) : await API.listRenditions(rendQs());
    S.renditions = r.renditions || []; }
  catch(e){ toast(e.message, 'err'); S.renditions = []; }
  S.loading = false; renderApp(); };

const toggleRend = (id) => { const sel = S.rendSel || []; const i = sel.indexOf(id);
  if (i >= 0) sel.splice(i, 1); else sel.push(id); S.rendSel = sel; renderApp(); };

const stitchSelected = async () => { const sel = S.rendSel || [];
  if (sel.length < 2) return toast('Select at least 2 renditions to stitch', 'err');
  S.loading = true; renderApp();
  try { await API.stitchRenditions({ name: S.stitchName || 'Stitched rendition', child_ids: sel });
    toast('Stitch group created'); S.stitchName = ''; S.rendSel = []; await loadRenditions(); }
  catch(e){ toast(e.message, 'err'); } S.loading = false; renderApp(); };

const RenditionsView = () => {
  if (!S.renditions && !S.loading) loadRenditions();
  if (!S.workflows && !S.loading) loadWorkflows();
  const s = S.rendSummary || {};
  const list = S.renditions || [];
  const sel = S.rendSel || [];
  const chip = (label, n) => html`<span class="text-xs" style="border:1px solid var(--line);border-radius:999px;padding:2px 8px;margin-right:6px">${label} ${n}</span>`;
  const card = (r) => { const thumb = r.thumbnail_url || r.preview_url || '';
    const title = r.step_name || r.provider_asset_id || 'Rendition';
    const picked = sel.indexOf(r.id) >= 0;
    return html`<div class="card" key=${r.id} style="padding:12px;margin-bottom:0;border:1px solid ${picked ? '#10b981' : '#e5e7eb'}">
      ${thumb ? html`<img src=${thumb} alt=${title} style="width:100%;height:120px;object-fit:cover;border-radius:6px;margin-bottom:8px" />`
              : html`<div class="empty" style="height:120px;display:flex;align-items:center;justify-content:center;margin-bottom:8px">${(r.asset_type || 'media')}</div>`}
      <div class="font-semibold text-sm" style="word-break:break-all">${title}</div>
      <div class="text-xs text-gray-500 mt-1">${r.provider || 'unknown'} · ${r.asset_type || '—'} · ${r.status || '—'}${r.status && r.status !== 'active' ? html`<span style="color:var(--warn)">(expired — retained until purge)</span>` : null}</div>
      <div class="text-xs text-gray-400 mt-0.5">${r.created_at ? fmtDate(r.created_at) : ''}</div>
      <div class="mt-2 flex gap-2 items-center">
        <input type="checkbox" checked=${picked} onChange=${()=>toggleRend(r.id)} title="Select for stitching" />
        ${r.provider_asset_url ? html`<a class="text-xs" href=${r.provider_asset_url} target="_blank" rel="noopener">Open asset ↗</a>` : null}
      </div>
    </div>`; };
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Renditions</h1>
          <p class="text-sm text-gray-500 mt-1">Media produced by render steps — logged per workflow.</p></div>
        <div class="flex gap-2 items-center flex-wrap" style="min-width:0;max-width:100%">
          <select class="input" aria-label="Filter renditions by workflow" style="width:auto;max-width:100%" value=${S.rendWf || ''} onChange=${e=>loadWfRenditions(e.target.value)}>
            <option value="">All renditions</option>
            ${(S.workflows || []).map(w => html`<option key=${w.id} value=${w.id}>${w.name}</option>`)}
          </select>
          <select class="input" aria-label="Filter renditions by status" style="width:auto;max-width:100%" value=${S.rendStatus} onChange=${e=>{S.rendStatus=e.target.value;S.renditions=null;loadRenditions();}}>
            <option value="active">Active</option><option value="expired">Expired</option><option value="all">All statuses</option>
          </select>
          <button class="btn-outline text-sm" onClick=${()=>{S.renditions=null;S.rendSummary=null;loadRenditions();}} disabled=${S.loading}>${S.loading ? spinner() : 'Refresh'}</button>
        </div>
      </header>
      <div class="grid grid-cols-2 md:grid-cols-4 gap-3 mb-4">
        ${statCard('Active renditions', s.total_active || 0, '🎬')}
        ${statCard('Expiring in 7 days', s.expiring_soon || 0, '⏳')}
        ${statCard('Asset types', (s.by_type || []).length, '🗂️')}
        ${statCard('Providers', (s.by_provider || []).length, '🔌')}
      </div>
      ${(s.by_type || []).length ? html`<div class="mb-4">${(s.by_type || []).map((b, i) => html`${chip(b.asset_type || '—', b.count)}`)}
        ${(s.by_provider || []).map((b, i) => html`${chip(b.provider || '—', b.count)}`)}</div>` : null}
      <div class="card mb-4 flex items-center gap-2 flex-wrap">
        <input class="input" aria-label="Stitch group name" style="width:auto" placeholder="Stitch group name" value=${S.stitchName} onInput=${e=>{S.stitchName=e.target.value;renderApp();}} />
        <button class="btn text-sm" onClick=${stitchSelected} disabled=${sel.length < 2 || S.loading}>Stitch selected (${sel.length})</button>
        <span class="text-xs text-gray-500">Groups 2+ renditions into one parent rendition.</span>
      </div>
      ${list.length === 0
        ? html`<div class="empty">No renditions yet. A Render step (Builder) or the n8n mirror's log node posts one here per generated asset.</div>`
        : html`<div class="grid grid-cols-2 md:grid-cols-4 gap-3">${list.map(card)}</div>`}
    </div>`;
};


// ===== App shell + router =====

/* ── Workspaces (kanban t_473a6895) ─────────────────────────────────────────────────────────────
   The fleet workspace model: one business account can hold several workspaces, exactly one of them
   the default a fresh sign-in opens. Five routes — GET|POST /workspaces, PATCH|DELETE
   /workspaces/{id}, POST /workspaces/{id}/default — and the SERVER owns every rule (a plan ceiling
   answers 402 with its own sentence, a duplicate name 409, "keep at least one" 400). This screen
   shows the server's sentence and never invents one. */
