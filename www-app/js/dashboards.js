"use strict";
// Dashboards — the tenant's saved dashboards, reachable from the console (kanban t_03fab3ef).
//
// WHY THIS SCREEN EXISTS: `GET|PUT|DELETE /api/v1/dashboards/{id}` were registered with real handlers
// and no served control called them (endpoint-ui-census: NO CONSOLE CALLER); the collection was
// credited only because the word "dashboards" appears in the MCP page's copy. This screen is the
// caller: Open fetches ONE dashboard by id, Save writes name/description/layout back with PUT, and
// Archive sends DELETE (the server archives — is_active=false — it never destroys the row).
//
// `layout` is a jsonb column with no schema of its own, so the editor shows it as JSON text and
// REFUSES to send text that does not parse — the server would 400 it anyway, and a half-typed
// object must never look saved. The server owns every other rule and its sentence is what prints.

const DB = { items: null, tried: false, sel: null, detail: null, busy: false, loading: false, draft: null, layoutErr: null };

const loadDashboards = async () => {
  // `loading` guards the LIST only — see the same note in clients.js: a shared flag starved the
  // post-save/post-archive reload and left the screen on the empty state.
  if (DB.loading) return;
  DB.loading = true; renderApp();
  try {
    const r = await API.get('/dashboards');
    DB.items = (r && r.dashboards) || [];
    DB.tried = true;
  } catch (e) { toast(e.message, 'err'); DB.items = []; DB.tried = true; }
  DB.loading = false; renderApp();
};

const openDashboard = async (id) => {
  DB.sel = id; DB.detail = null; DB.draft = null; DB.layoutErr = null; renderApp();
  try {
    const r = await API.get('/dashboards/' + id);
    DB.detail = (r && r.dashboard) || null;
    DB.draft = DB.detail ? {
      name: DB.detail.name || '', description: DB.detail.description || '',
      sort_order: DB.detail.sort_order == null ? '' : String(DB.detail.sort_order),
      layout: DB.detail.layout == null ? '' : JSON.stringify(DB.detail.layout, null, 2),
    } : null;
  } catch (e) { toast(e.message, 'err'); }
  renderApp();
};

const closeDashboard = () => { DB.sel = null; DB.detail = null; DB.draft = null; DB.layoutErr = null; renderApp(); };

const saveDashboard = async () => {
  const d = DB.draft || {}; const id = DB.sel;
  if (!id) return;
  const name = String(d.name || '').trim();
  if (!name) return toast('A dashboard name is required', 'err');
  // Layout is optional; when present it must parse before it is sent.
  const raw = String(d.layout || '').trim();
  let layout = null;
  if (raw) {
    try { layout = JSON.parse(raw); }
    catch (e) { DB.layoutErr = 'That layout is not valid JSON: ' + e.message; return renderApp(); }
  }
  DB.layoutErr = null; DB.busy = true; renderApp();
  try {
    const order = String(d.sort_order || '').trim();
    const r = await API.put('/dashboards/' + id, {
      name: name,
      description: String(d.description || '').trim() || null,
      layout: layout,
      sort_order: order === '' ? null : Number(order),
    });
    DB.detail = (r && r.dashboard) || DB.detail;
    toast('Dashboard saved');
    DB.items = null; await loadDashboards();
  } catch (e) { toast(e.message, 'err'); }
  DB.busy = false; renderApp();
};

const archiveDashboard = async () => {
  const id = DB.sel; if (!id) return;
  const name = (DB.detail && DB.detail.name) || 'this dashboard';
  if (!window.confirm('Archive ' + name + '? The record is kept (is_active = false) — nothing is destroyed.')) return;
  DB.busy = true; renderApp();
  try {
    await API.del('/dashboards/' + id);
    toast('Dashboard archived');
    closeDashboard();
    DB.items = null; await loadDashboards();
  } catch (e) { toast(e.message, 'err'); }
  DB.busy = false; renderApp();
};

const DashboardsView = () => {
  if (!DB.items && !DB.tried && !DB.loading) loadDashboards();
  const list = DB.items || [];
  const d = DB.detail;
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Dashboards</h1>
          <p class="text-sm text-gray-500 mt-1">Saved dashboards for this account — read, edit and archive each one.</p></div>
        <button class="btn-outline text-sm" onClick=${() => { DB.items = null; DB.tried = false; loadDashboards(); }} disabled=${DB.loading}>${DB.loading ? spinner() : 'Refresh'}</button>
      </header>
      ${list.length === 0
        ? html`<div class="empty">No dashboards yet. They reach this list from the MCP door (workflowswift_create_dashboard) or the API — this screen is where you read and correct them.</div>`
        : html`<div class="card" style="padding:0;overflow:auto"><table class="table">
            <thead><tr><th>Name</th><th>Description</th><th>Order</th><th>Status</th><th></th></tr></thead>
            <tbody>
              ${list.map(x => html`<tr key=${x.id}>
                <td class="font-semibold">${x.name || '—'}</td>
                <td class="text-xs text-gray-600">${x.description || '—'}</td>
                <td>${x.sort_order == null ? '—' : x.sort_order}</td>
                <td>${x.is_active === false ? html`<span class="badge b-red">Archived</span>` : html`<span class="badge b-green">Active</span>`}</td>
                <td class="text-right"><button class="btn-outline text-xs" onClick=${() => openDashboard(x.id)}>Open</button></td>
              </tr>`)}
            </tbody></table></div>`}
      ${DB.sel ? html`<div class="card" style="margin-top:18px" id="dashboard-detail">
        <div class="flex items-start justify-between mb-4 flex-wrap gap-2">
          <div><h2 class="text-lg font-extrabold text-gray-900">${d ? (d.name || 'Dashboard') : 'Loading dashboard…'}</h2>
            <p class="text-xs text-gray-400">${d && d.id ? 'id ' + d.id : ''}</p></div>
          <button class="btn-outline text-xs" onClick=${closeDashboard}>Close</button>
        </div>
        ${!d ? html`<div class="empty">Reading ${DB.sel}…</div>` : html`
          <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
            <div class="mb-3"><label class="label">Dashboard name</label>
              <input class="input" aria-label="Dashboard name" placeholder="Sales overview"
                value=${(DB.draft && DB.draft.name) || ''} onInput=${e => { if (DB.draft) DB.draft.name = e.target.value; }} /></div>
            <div class="mb-3"><label class="label">Sort order</label>
              <input class="input" type="number" aria-label="Dashboard sort order" placeholder="1"
                value=${(DB.draft && DB.draft.sort_order) || ''} onInput=${e => { if (DB.draft) DB.draft.sort_order = e.target.value; }} /></div>
          </div>
          <div class="mb-3"><label class="label">Description</label>
            <input class="input" aria-label="Dashboard description" placeholder="What this dashboard shows"
              value=${(DB.draft && DB.draft.description) || ''} onInput=${e => { if (DB.draft) DB.draft.description = e.target.value; }} /></div>
          <div class="mb-3"><label class="label">Layout (JSON)</label>
            <textarea class="input" aria-label="Dashboard layout JSON" rows="6" style="resize:vertical;font-family:ui-monospace,monospace"
              placeholder='{"widgets": []}'
              value=${(DB.draft && DB.draft.layout) || ''}
              onInput=${e => { if (DB.draft) { DB.draft.layout = e.target.value; DB.layoutErr = null; } }}></textarea>
            ${DB.layoutErr ? html`<p class="text-xs" style="color:var(--danger);margin-top:4px">${DB.layoutErr}</p>`
              : html`<p class="text-xs text-gray-400 mt-1">Leave blank for no layout. Save refuses text that is not valid JSON.</p>`}</div>
          <div class="flex gap-2">
            <button class="btn text-sm" onClick=${saveDashboard} disabled=${DB.busy}>${DB.busy ? 'Saving…' : 'Save dashboard'}</button>
            ${d.is_active === false ? html`<span class="text-xs text-gray-500" style="align-self:center">This dashboard is archived.</span>`
              : html`<button class="btn-red text-sm" onClick=${archiveDashboard} disabled=${DB.busy}>Archive dashboard</button>`}
          </div>`}
      </div>` : null}
    </div>`;
};
