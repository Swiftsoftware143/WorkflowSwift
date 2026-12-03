"use strict";
// Clients — the tenant's client book, reachable from the console (kanban t_03fab3ef).
//
// WHY THIS SCREEN EXISTS: `GET|PUT|DELETE /api/v1/clients/{id}` were registered with a real handler
// and no served control called them (endpoint-ui-census: NO CONSOLE CALLER). The collection was
// credited only because the word "clients" appears in copy. A tenant could not read, edit or archive
// a single client from the product, while the MCP door could read the whole book. This screen is the
// caller: the row's Open control fetches THAT client by id, Save writes it back with PUT, Archive
// sends DELETE (the server archives — is_active=false — it never destroys the row).
//
// The server owns every rule: name limits, tenant scoping, 404 for another tenant's id. This module
// prints the server's own sentence and never invents one.

const CL = { items: null, tried: false, sel: null, detail: null, busy: false, loading: false, draft: null };

const loadClients = async () => {
  // `loading` is the LIST's own re-entrancy flag, deliberately not `busy`: save/archive hold `busy`
  // while they re-read the list, and a shared flag made that re-read return early and leave the
  // screen on "No clients yet" until a manual Refresh (measured in Chromium, 2026-12-03).
  if (CL.loading) return;
  CL.loading = true; renderApp();
  try {
    const r = await API.get('/clients');
    CL.items = (r && r.clients) || [];
    CL.tried = true;
  } catch (e) { toast(e.message, 'err'); CL.items = []; CL.tried = true; }
  CL.loading = false; renderApp();
};

// The detail arm: GET /clients/{id}. A row is opened by id, so the console reads the one record the
// server holds rather than trusting the list snapshot (another tab may have edited it).
const openClient = async (id) => {
  CL.sel = id; CL.detail = null; CL.draft = null; renderApp();
  try {
    const r = await API.get('/clients/' + id);
    CL.detail = (r && r.client) || null;
    CL.draft = CL.detail ? {
      name: CL.detail.name || '', email: CL.detail.email || '', phone: CL.detail.phone || '',
      website: CL.detail.website || '', industry: CL.detail.industry || '',
      notes: CL.detail.notes || '', sort_order: CL.detail.sort_order == null ? '' : String(CL.detail.sort_order),
    } : null;
  } catch (e) { toast(e.message, 'err'); }
  renderApp();
};

const closeClient = () => { CL.sel = null; CL.detail = null; CL.draft = null; renderApp(); };

const saveClient = async () => {
  const d = CL.draft || {}; const id = CL.sel;
  if (!id) return;
  const name = String(d.name || '').trim();
  if (!name) return toast('A client name is required', 'err');
  CL.busy = true; renderApp();
  try {
    const order = String(d.sort_order || '').trim();
    const r = await API.put('/clients/' + id, {
      name: name,
      email: String(d.email || '').trim() || null,
      phone: String(d.phone || '').trim() || null,
      website: String(d.website || '').trim() || null,
      industry: String(d.industry || '').trim() || null,
      notes: String(d.notes || '').trim() || null,
      sort_order: order === '' ? null : Number(order),
    });
    CL.detail = (r && r.client) || CL.detail;
    toast('Client saved');
    CL.items = null; await loadClients();
  } catch (e) { toast(e.message, 'err'); }
  CL.busy = false; renderApp();
};

const archiveClient = async () => {
  const id = CL.sel; if (!id) return;
  const name = (CL.detail && CL.detail.name) || 'this client';
  if (!window.confirm('Archive ' + name + '? The record is kept (is_active = false) — nothing is destroyed.')) return;
  CL.busy = true; renderApp();
  try {
    await API.del('/clients/' + id);
    toast('Client archived');
    closeClient();
    CL.items = null; await loadClients();
  } catch (e) { toast(e.message, 'err'); }
  CL.busy = false; renderApp();
};

const clientField = (label, key, placeholder, type) => html`<div class="mb-3">
  <label class="label">${label}</label>
  <input class="input" type=${type || 'text'} aria-label=${label} placeholder=${placeholder || ''}
    value=${(CL.draft && CL.draft[key]) || ''}
    onInput=${e => { if (CL.draft) CL.draft[key] = e.target.value; }} />
</div>`;

const ClientsView = () => {
  if (!CL.items && !CL.tried && !CL.loading) loadClients();
  const list = CL.items || [];
  const d = CL.detail;
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Clients</h1>
          <p class="text-sm text-gray-500 mt-1">The businesses you work for — read, edit and archive each one.</p></div>
        <button class="btn-outline text-sm" onClick=${() => { CL.items = null; CL.tried = false; loadClients(); }} disabled=${CL.loading}>${CL.loading ? spinner() : 'Refresh'}</button>
      </header>
      ${list.length === 0
        ? html`<div class="empty">No clients yet. Clients reach this book from the MCP door (workflowswift_create_client) or the API — this screen is where you read and correct them.</div>`
        : html`<div class="card" style="padding:0;overflow:auto"><table class="table">
            <thead><tr><th>Name</th><th>Email</th><th>Phone</th><th>Industry</th><th>Status</th><th></th></tr></thead>
            <tbody>
              ${list.map(c => html`<tr key=${c.id}>
                <td class="font-semibold">${c.name || '—'}</td>
                <td>${c.email || '—'}</td>
                <td>${c.phone || '—'}</td>
                <td>${c.industry || '—'}</td>
                <td>${c.is_active === false ? html`<span class="badge b-red">Archived</span>` : html`<span class="badge b-green">Active</span>`}</td>
                <td class="text-right"><button class="btn-outline text-xs" onClick=${() => openClient(c.id)}>Open</button></td>
              </tr>`)}
            </tbody></table></div>`}
      ${CL.sel ? html`<div class="card" style="margin-top:18px" id="client-detail">
        <div class="flex items-start justify-between mb-4 flex-wrap gap-2">
          <div><h2 class="text-lg font-extrabold text-gray-900">${d ? (d.name || 'Client') : 'Loading client…'}</h2>
            <p class="text-xs text-gray-400">${d && d.id ? 'id ' + d.id : ''}</p></div>
          <button class="btn-outline text-xs" onClick=${closeClient}>Close</button>
        </div>
        ${!d ? html`<div class="empty">Reading ${CL.sel}…</div>` : html`
          <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
            ${clientField('Client name', 'name', 'Acme Ltd')}
            ${clientField('Industry', 'industry', 'Retail')}
            ${clientField('Email', 'email', 'name@company.com', 'email')}
            ${clientField('Phone', 'phone', '+1 555 0100', 'tel')}
            ${clientField('Website', 'website', 'https://example.com')}
            ${clientField('Sort order', 'sort_order', '1', 'number')}
          </div>
          <div class="mb-3"><label class="label">Notes</label>
            <textarea class="input" aria-label="Client notes" rows="3" style="resize:vertical"
              value=${(CL.draft && CL.draft.notes) || ''}
              onInput=${e => { if (CL.draft) CL.draft.notes = e.target.value; }}></textarea></div>
          <div class="flex gap-2">
            <button class="btn text-sm" onClick=${saveClient} disabled=${CL.busy}>${CL.busy ? 'Saving…' : 'Save client'}</button>
            ${d.is_active === false ? html`<span class="text-xs text-gray-500" style="align-self:center">This client is archived.</span>`
              : html`<button class="btn-red text-sm" onClick=${archiveClient} disabled=${CL.busy}>Archive client</button>`}
          </div>`}
      </div>` : null}
    </div>`;
};
