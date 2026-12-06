"use strict";
const PROVIDER_SLOTS = [
  ['openai','OpenAI'], ['anthropic','Anthropic'], ['deepseek','DeepSeek'], ['gemini','Google Gemini'],
  ['mailgun','Mailgun'], ['sendgrid','SendGrid'], ['sendiio','Sendiio'],
  ['n8n','n8n'], ['coreswift','CoreSwift CRM'], ['smtp','SMTP'],
];
// The dropdown offers what the SERVER accepts, and nothing else. `PROVIDER_SLOTS` above is only the
// fallback for the moment before the catalogue answers (or if it cannot be read at all): the list it
// carries had drifted from `available_providers` twice, and every drift is a provider a tenant can
// see in the Integrations page but cannot connect here. `GET /available-providers` is the same
// catalogue `POST /provider-keys` itself validates against, so the two can no longer disagree.
// Providers flagged `coming_soon` stay VISIBLE and are marked, unselectable (label, don't hide).

const PAYMENT_PROVIDER_KEYS = ['stripe','nmi','epi'];

const providerSlots = () => {
  const cat = S.availableProviders;
  if (cat && cat.length) {
    // The three payment processors (stripe/nmi/epi) hold their own card on the Payments screen
    // (kanban t_4bdff519); they must not also appear in this generic dropdown. The catalogue row
    // carries no `category` field on this endpoint, so they are excluded by key — the exact three
    // names the backend's payment slot table pins.
    return cat
      .filter(p => PAYMENT_PROVIDER_KEYS.indexOf(p.key) === -1)
      .map(p => ({ key: p.key, name: p.name || p.key, coming: p.coming_soon === true, base: p.requires_base_url === true }));
  }
  return PROVIDER_SLOTS.map(p => ({ key: p[0], name: p[1], coming: false, base: false }));
};

const loadAvailableProviders = async () => {
  if (S.providersTried) return;
  S.providersTried = true;
  try { const r = await API.availableProviders(); S.availableProviders = (r && r.available_providers) || []; }
  catch (e) { S.availableProviders = null; }
  renderApp();
};
// The providers the AI Action step can run on — the same four the API accepts for `ai-action`
// (src/ai_llm.rs AI_PROVIDERS). Kept as a separate list because PROVIDER_SLOTS above also carries
// the mail/CRM/integration slots that have nothing to do with an LLM call.

const AI_PROVIDER_SLOTS = [['openai','OpenAI'], ['anthropic','Anthropic'], ['deepseek','DeepSeek'], ['gemini','Google Gemini']];

const connectedProviderSet = () => new Set((S.providerKeys || [])
  .filter(k => k && k.is_active !== false && (k.has_key === true || (k.api_key && k.api_key !== '(empty)')))
  .map(k => k.provider));

// ── The provider catalogue, grouped by category (kanban t_03fab3ef) ──────────────────────────────
// `GET /api/v1/provider-categories` (and its `/{category}` arm) list the same `available_providers`
// table `/available-providers` reads, grouped by the category each row carries. They were served
// with no control calling them at all. This panel is the caller: the chips are the categories the
// server reports, opening one asks the server for THAT category's providers, and "Use" puts a
// catalogue row into the key form above — so the catalogue and the form can never disagree.
const PKC = { cats: null, tried: false, open: null, providers: null, busy: false };

const loadProviderCats = async () => {
  if (PKC.busy) return;
  PKC.busy = true; renderApp();
  try { const r = await API.get('/provider-categories'); PKC.cats = (r && r.categories) || {}; }
  catch (e) { toast(e.message, 'err'); PKC.cats = {}; }
  PKC.tried = true; PKC.busy = false; renderApp();
};

const openProviderCat = async (cat) => {
  if (PKC.busy) return;
  if (PKC.open === cat) { PKC.open = null; PKC.providers = null; return renderApp(); }
  PKC.open = cat; PKC.providers = null; PKC.busy = true; renderApp();
  try { const r = await API.get('/provider-categories/' + encodeURIComponent(cat)); PKC.providers = (r && r.providers) || []; }
  catch (e) { toast(e.message, 'err'); PKC.providers = []; }
  PKC.busy = false; renderApp();
};

const useProvider = (key) => {
  S.pkDraft = Object.assign({}, S.pkDraft, { provider: key });
  toast('Provider selected — paste its key above');
  renderApp();
};

const ProviderCatalogue = () => {
  const cats = PKC.cats || {};
  const names = Object.keys(cats);
  const slots = providerSlots();
  const usable = (k) => slots.some(s => s.key === k);
  return html`<div class="card" style="margin-bottom:18px" id="provider-catalogue">
    <div class="flex items-start justify-between mb-3 flex-wrap gap-2">
      <div><h2 class="text-sm font-bold text-gray-900">Provider catalogue</h2>
        <p class="text-xs text-gray-500 mt-1">Every provider this platform accepts, grouped by the category the server reports. Open a category to see its providers, then use one in the key form.</p></div>
      <button class="btn-outline text-xs" onClick=${() => { PKC.tried = false; loadProviderCats(); }} disabled=${PKC.busy}>${PKC.busy ? spinner() : 'Refresh'}</button>
    </div>
    ${!PKC.tried ? html`<div class="empty">Reading the catalogue…</div>`
      : names.length === 0 ? html`<div class="empty">The catalogue answered no categories.</div>`
      : html`<div class="flex gap-2 flex-wrap">
          ${names.map(cat => html`<button key=${cat} class="btn-outline text-xs" aria-pressed=${PKC.open === cat ? 'true' : 'false'}
            style=${PKC.open === cat ? 'border-color:#2563eb;color:#2563eb' : ''}
            onClick=${() => openProviderCat(cat)}>${cat} (${(cats[cat] || []).length})</button>`)}
        </div>`}
    ${PKC.open ? html`<div style="margin-top:12px">
      ${PKC.providers === null ? html`<div class="empty">Reading ${PKC.open}…</div>`
        : PKC.providers.length === 0 ? html`<div class="empty">No providers are listed under ${PKC.open} yet. Pick another category, or come back when your provider appears in the catalogue.</div>`
        : html`<table class="table"><thead><tr><th>Provider</th><th>Name</th><th>Notes</th><th></th></tr></thead><tbody>
            ${PKC.providers.map(p => html`<tr key=${p.key}>
              <td class="font-semibold">${p.key}</td>
              <td>${p.icon ? p.icon + ' ' : ''}${p.name || p.key}</td>
              <td class="text-xs text-gray-600">${p.description || '—'}${p.requires_base_url ? ' · takes a custom endpoint' : ''}</td>
              <td class="text-right">${usable(p.key)
                ? html`<button class="btn-outline text-xs" onClick=${() => useProvider(p.key)}>Use</button>`
                : html`<span class="text-xs text-gray-400">own screen</span>`}</td>
            </tr>`)}
          </tbody></table>`}
    </div>` : null}
  </div>`;
};

const ProviderKeysView = () => {
  if (!S.providerKeys && !S.loading) loadProviderKeys();
  if (!S.providersTried) loadAvailableProviders();
  if (!PKC.tried) loadProviderCats();
  const list = S.providerKeys || [];
  const slots = providerSlots();
  const sel = (S.pkDraft && S.pkDraft.provider) || (slots[0] && slots[0].key) || PROVIDER_SLOTS[0][0];
  const selSlot = slots.filter(s => s.key === sel)[0] || {};
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Provider Keys</h1>
        <p class="text-sm text-gray-500 mt-1">Your API keys for the providers this platform uses. Stored encrypted — lists show a mask only.</p></div>
        <button class="btn-outline text-sm" onClick=${loadProviderKeys} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button>
      </header>
      <div class="card" style="margin-bottom:18px">
        <div style="margin-bottom:12px">
          <label class="label">Provider</label>
          <select aria-label="Provider" value=${sel} onChange=${e => { S.pkDraft = Object.assign({}, S.pkDraft, { provider: e.target.value }); renderApp(); }}>
            ${slots.map(p => html`<option key=${p.key} value=${p.key} disabled=${p.coming}>${p.name} (${p.key})${p.coming ? ' — Coming Soon' : ''}</option>`)}
          </select>
        </div>
        <div>
          <label class="label">API key</label>
          <input type="password" class="input" aria-label="Provider API key" autocomplete="new-password" placeholder="paste the provider key" value=${(S.pkDraft && S.pkDraft.api_key) || ''}
            onInput=${e => { S.pkDraft = Object.assign({}, S.pkDraft, { api_key: e.target.value }); }} />
        </div>
        ${selSlot.base ? html`<div style="margin-top:12px">
          <label class="label">Endpoint (only if yours differs)</label>
          <input type="text" class="input" aria-label="Provider base URL (optional)" placeholder="https://api.example.com — leave blank for the provider's own endpoint" value=${(S.pkDraft && S.pkDraft.base_url) || ''}
            onInput=${e => { S.pkDraft = Object.assign({}, S.pkDraft, { base_url: e.target.value }); }} />
          <p class="text-xs text-gray-400 mt-1">Most providers do not need this. Fill it in when your account uses an endpoint of its own — a regional Mailgun domain, a self-hosted or proxy AI endpoint, an SMTP host.</p>
        </div>` : ''}
        <div class="flex gap-2 mt-3">
          <button class="btn text-sm" disabled=${S.pkSaving} onClick=${saveProviderKeyNow}>${S.pkSaving?'Saving…':'Save key'}</button>
        </div>
        <p class="text-xs text-gray-400 mt-2">Saving an existing provider replaces its value. An empty slot is fine — it is filled when the key arrives.</p>
      </div>
      <${ProviderCatalogue} />
      ${list.length === 0
        ? html`<div class="empty">No provider keys stored yet. Pick a provider in the form above and press “Save key” to store one.</div>`
        : html`<div class="card" style="padding:0;overflow:auto"><table class="table">
            <thead><tr><th>Provider</th><th>Key</th><th>Endpoint</th><th>Stored</th><th>Active</th><th></th></tr></thead>
            <tbody>
              ${list.map(k => html`<tr key=${k.provider}>
                <td class="font-semibold">${k.provider}</td>
                <td>${k.api_key || '(empty)'}</td>
                <td class="text-xs text-gray-600">${k.base_url || '—'}</td>
                <td class="text-xs text-gray-500">${fmtDate(k.updated_at || k.created_at)}</td>
                <td>${k.is_active ? 'Yes' : 'No'}</td>
                <td class="text-right"><button class="btn-outline text-xs" onClick=${() => removeProviderKey(k.provider)}>Delete</button></td>
              </tr>`)}
            </tbody></table></div>`}
    </div>`;
};

const loadProviderKeys = async () => { if(S.loading)return; S.loading=true; renderApp();
  try { const r = await API.listProviderKeys(); S.providerKeys = r.provider_keys || []; }
  catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };

const saveProviderKeyNow = async () => {
  const d = S.pkDraft || {}; const slots = providerSlots();
  const provider = d.provider || (slots[0] && slots[0].key) || PROVIDER_SLOTS[0][0];
  const val = (d.api_key || '').trim();
  if (!val) { toast('Paste the key value first','err'); return; }
  S.pkSaving = true; renderApp();
  try { await API.saveProviderKey(provider, val, (d.base_url || '').trim() || undefined); toast('Stored key for ' + provider); S.pkDraft = { provider }; await loadProviderKeys(); }
  catch(e){ toast(e.message,'err'); }
  S.pkSaving = false; renderApp();
};

const removeProviderKey = async (provider) => {
  if (!window.confirm('Delete the stored key for ' + provider + '?')) return;
  try { await API.deleteProviderKey(provider); toast('Deleted ' + provider); await loadProviderKeys(); }
  catch(e){ toast(e.message,'err'); }
};

// ===== Payments (kanban t_4bdff519): three processor slots + ONE active per workspace =====
// The tenant half of the payment surface. Each slot is a card carrying the provider's own catalogue
// description, the masked stored credential(s), blank inputs to paste NEW values, a Save button, a
// no-charge Test connection whose `message` is the PROVIDER's own sentence, the webhook address to
// paste into the provider, and a Use for checkout switch (disabled until the slot holds keys).
// A masked value is NEVER typed back as a credential: inputs start blank, and Save omits any field
// left blank or equal to its displayed mask. The only path a mask ever takes is the server's own
// round-trip, which KEEPS the stored ciphertext — a mask is never stored as a key.
Object.assign(S, { payItems: null, payActive: null, payNotConfiguredSentence: null, payDrafts: {}, paySaving: null, paySetBusy: false, payTesting: null, payTest: null });
