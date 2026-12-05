"use strict";
const prospectQuery = (s) => s.search_query || [s.industry, s.city, s.state].filter(Boolean).join(', ');

const loadProspectSearches = async () => {
  if (S.prospectListBusy) return;
  S.prospectListBusy = true; S.prospectListErr = '';
  try { const r = await API.listProspectSearches(); S.prospectSearches = (r && r.searches) || []; }
  catch(e){ S.prospectSearches = []; S.prospectListErr = e.message || 'Saved searches could not be loaded'; }
  S.prospectListBusy = false; renderApp();
};

const deleteProspectSearch = async (s) => {
  if (!window.confirm('Delete the saved search "' + prospectQuery(s) + '"?')) return;
  try {
    await API.deleteProspectSearch(s.id);
    S.prospectSearches = (S.prospectSearches || []).filter(x => x.id !== s.id);
    toast('Saved search deleted');
  } catch(e){ toast(e.message || 'Could not delete that saved search', 'err'); }
  renderApp();
};

const ProspectingView = () => {
  if (S.hexKey === null && !S.loading) loadHexomaticKey();
  if (S.prospectSearches === null && !S.prospectListBusy && !S.loading) loadProspectSearches();
  const masked = S.hexKey || '';
  const saved = S.prospectSearches || [];
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Prospecting</h1><p class="text-sm text-gray-500 mt-1">Search and enrich target businesses</p>
          <button class="btn text-sm mt-3" onClick=${openProspectModal} disabled=${S.loading}>Save this search</button></div>
        <div class="card" style="margin-bottom:0;padding:12px;flex:1 1 320px;min-width:0;max-width:100%">
          <h3 class="font-semibold text-gray-800 mb-2 text-sm">🧩 Hexomatic API key</h3>
          <p class="text-xs text-gray-500 mb-2">Third-party enrichment credential. Stored per account; the server only ever returns it masked.</p>
          <div class="flex gap-2 items-center">
            <input class="input" aria-label="Provider key value" style="font-family:ui-monospace,monospace;font-size:12px" placeholder=${masked ? masked : 'not set'} value=${S.hexKeyInput} onInput=${e=>{S.hexKeyInput=e.target.value;}} />
            <button class="btn text-sm" onClick=${saveHexomaticKey} disabled=${S.loading}>Save</button>
          </div>
          <p class="text-xs text-gray-400 mt-1">Saved: ${masked ? masked : 'not set'}</p>
        </div>
      </header>
      <div class="card">
        <h3 class="font-semibold text-gray-800 mb-3">🔍 Search Businesses</h3>
        ${S.prospectErr ? html`<div class="mb-4" style="border:1px solid #f59e0b;background:#fffbeb;border-radius:8px;padding:12px">
          <div class="font-semibold text-sm" style="color:var(--warn)">Prospecting is not returning results</div>
          <p class="text-sm mt-1" style="color:#78350f">${S.prospectErr}</p>
        </div>` : null}
        <div class="grid grid-cols-1 md:grid-cols-3 gap-3 mb-4">
          ${quickSearchField('industryInput','Industry','e.g. Dental')}
          ${quickSearchField('cityInput','City','e.g. Miami')}
          ${quickSearchField('stateInput','State','e.g. FL')}
        </div>
        <button class="btn" onClick=${runSearch} disabled=${S.loading}>${S.loading?spinner():'Search'}</button>
      </div>
      <div class="card">
        <div class="flex items-start justify-between mb-3">
          <h3 class="font-semibold text-gray-800">💾 Saved searches</h3>
          <button class="btn-outline text-sm" onClick=${loadProspectSearches} disabled=${S.prospectListBusy}>${S.prospectListBusy?spinner():'Refresh'}</button>
        </div>
        <p class="text-xs text-gray-500 mb-3">A saved search keeps the industry, city and state you prospect in, so this workspace remembers the searches that matter to it. Results fill in as your connected data sources report them.</p>
        ${S.prospectListErr ? html`<div class="mb-3" style="border:1px solid #f59e0b;background:#fffbeb;border-radius:8px;padding:12px">
          <p class="text-sm" style="color:#78350f">${S.prospectListErr}</p>
        </div>` : null}
        ${saved.length === 0 ? html`<div class="empty">No saved searches yet — press Save this search to keep one.</div>` : html`
        <div class="overflow-x-auto"><table class="w-full text-sm">
          <thead><tr class="text-left text-gray-500">
            <th scope="col" class="py-2">Search</th><th scope="col" class="py-2">Results</th><th scope="col" class="py-2">Saved</th><th scope="col" class="py-2 text-right">Actions</th>
          </tr></thead>
          <tbody>${saved.map(s => html`<tr class="border-t">
            <td class="py-2 pr-3">${prospectQuery(s)}</td>
            <td class="py-2 pr-3">${s.result_count != null ? s.result_count : 0}</td>
            <td class="py-2 pr-3 text-gray-500">${String(s.created_at || '').slice(0,10)}</td>
            <td class="py-2 text-right"><button class="btn-red text-xs" aria-label=${'Delete saved search ' + prospectQuery(s)} onClick=${()=>deleteProspectSearch(s)}>Delete</button></td>
          </tr>`)}</tbody>
        </table></div>`}
      </div>
    </div>`;
};

const quickSearchField = (id, label, ph) => html`<div><label class="label" for=${id}>${label}</label><input class="input" id=${id} aria-label=${'Prospecting ' + label.toLowerCase()} placeholder=${ph} /></div>`;
// Defensive mask: the GET already answers masked, but never trust a client render with a raw key.

const maskKeyStr = (v) => { v = v || ''; if (!v) return ''; if (v.indexOf('...') >= 0) return v;
  return v.length > 8 ? (v.slice(0,3) + '...' + v.slice(-3)) : '\u2022'.repeat(8); };

const loadHexomaticKey = async () => { try { const r = await API.getHexomaticKey(); S.hexKey = maskKeyStr(r && r.key); } catch(e){ S.hexKey = ''; } renderApp(); };

const saveHexomaticKey = async () => {
  const k = (S.hexKeyInput || '').trim();
  if (!k) return toast('Enter the Hexomatic API key first', 'err');
  S.loading = true; renderApp();
  try { const r = await API.setHexomaticKey(k); toast((r && r.message) || 'Hexomatic API key stored');
    S.hexKeyInput = ''; S.hexKey = null; await loadHexomaticKey(); }
  catch(e){ toast(e.message, 'err'); }
  S.loading = false; renderApp();
};

const runSearch = async () => {
  const industry=document.getElementById('industryInput').value; const city=document.getElementById('cityInput').value; const state=document.getElementById('stateInput').value;
  if(!industry || !city || !state){ toast('Industry, city and state are required.','err'); return; }
  S.loading=true; renderApp();
  // POST /prospecting/search requires `query` (a 422 "query is required" otherwise — the three
  // form fields used to be sent as industry/city/state, so the search NEVER returned results and
  // the results view — and therefore the Enrich action — was unreachable).
  const query = [industry, city, state].filter(Boolean).join(' ');
  try { const r = await API.post('/prospecting/search', { query, limit: 20, industry, city, state });
    S.searchResults = r.results || r; S.sampleData = r.sample_data === true; S.prospectErr = ''; toast('Search complete'); setView('prospecting-results'); }
  catch(e){
    // A refusal NAMES its cause and there is nothing to show in a results grid: surface the whole
    // sentence on the screen the customer is already looking at, instead of a toast that fades.
    S.searchResults = []; S.prospectErr = e.message || String(e);
  } S.loading=false; renderApp();
};

// Enrich is a per-result action on POST /prospecting/enrich {business_name, website?}.
// The server owns the price: if it reports a credit cost we show it, otherwise we show
// nothing rather than inventing a number, and its refusal text is surfaced verbatim.

const enrichBusiness = async (b, i) => {
  const name = b.name || b.business_name || '';
  if (!name) return toast('This result has no business name to enrich', 'err');
  S.enriching = i; renderApp();
  try {
    const r = await API.enrichBusiness({ business_name: name, website: b.website || undefined });
    S.enrich = Object.assign({}, S.enrich || {}); S.enrich[i] = (r && r.enriched_business) || {};
    const cost = (r && (r.credits_cost != null ? r.credits_cost : (r.cost != null ? r.cost : (r.credit_cost != null ? r.credit_cost : null))));
    toast('Enriched ' + name + (cost != null ? (' — ' + cost + ' credit' + (cost === 1 ? '' : 's')) : ''));
  } catch(e) { toast(e.message, 'err'); }
  S.enriching = null; renderApp();
};

const openProspectModal = () => { S.formSeeded = false; S.modal='prospect'; renderApp(); };

const ProspectModal = () => {
  // Draft in the SHARED view object (never a per-render local): save() calls renderApp() itself, and
  // a per-render local was reset mid-save by that very render (kanban t_8b4aba31's class).
  const f = viewState('prospect_form', { industry:'', city:'', state:'' });
  if (!S.formSeeded) {
    // Prefill from the search card the customer may already have typed into.
    const typed = (id) => { const el = document.getElementById(id); return el && typeof el.value === 'string' ? el.value : ''; };
    f.industry = typed('industryInput'); f.city = typed('cityInput'); f.state = typed('stateInput');
    S.formSeeded = true;
  }
  const save = async () => {
    const industry = String(f.industry || '').trim(), city = String(f.city || '').trim(), state = String(f.state || '').trim();
    if (!industry || !city || !state) return toast('Industry, city and state are required.', 'err');
    S.loading = true; renderApp();
    try {
      await API.createProspectSearch({ industry, city, state });
      toast('Search saved');
      S.prospectSearches = null;   // the list re-reads on the next Prospecting render
      closeModal();
    } catch(e){ toast(e.message || 'Could not save that search', 'err'); }
    S.loading = false; renderApp();
  };
  return html`<${ModalShell} title="Save this search" onClose=${closeModal}>
    <p class="text-xs text-gray-500 mb-4">Keeps the industry, city and state you prospect in on this workspace, so the Prospecting screen remembers it. Results fill in as your connected data sources report them.</p>
    <div class="mb-4"><label class="label" for="prospect-industry">Industry</label><input class="input" id="prospect-industry" aria-label="Saved search industry" value=${f.industry} onInput=${e=>f.industry=e.target.value} placeholder="e.g. Dental" /></div>
    <div class="mb-4"><label class="label" for="prospect-city">City</label><input class="input" id="prospect-city" aria-label="Saved search city" value=${f.city} onInput=${e=>f.city=e.target.value} placeholder="e.g. Miami" /></div>
    <div class="mb-4"><label class="label" for="prospect-state">State</label><input class="input" id="prospect-state" aria-label="Saved search state" value=${f.state} onInput=${e=>f.state=e.target.value} placeholder="e.g. FL" /></div>
    <button class="btn w-full" onClick=${save} disabled=${S.loading}>${S.loading?spinner():'Save search'}</button>
  <//>`; };

MODALS.prospect = ProspectModal;
