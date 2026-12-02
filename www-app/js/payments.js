"use strict";
const payDraft = (provider) => { if (!S.payDrafts[provider]) S.payDrafts[provider] = {}; return S.payDrafts[provider]; };

const loadPaymentProcessors = async () => { if (S.loading) return; S.loading = true; renderApp();
  try {
    const r = await API.listPaymentProcessors();
    S.payItems = (r && r.items) || [];
    S.payActive = (r && r.active) || null;
    S.payNotConfiguredSentence = (r && r.not_configured_sentence) || 'Payments are not set up for this workspace yet';
  } catch(e){ toast(e.message, 'err'); }
  S.loading = false; renderApp(); };

const chooseProcessor = async (item) => {
  if (S.paySetBusy) return;
  S.paySetBusy = true; renderApp();
  try { const r = await API.setActiveProcessor(item.provider); toast('Checkout now uses ' + ((r && r.active) || (item.name || item.provider))); await loadPaymentProcessors(); }
  catch(e){ toast(e.message, 'err'); }
  S.paySetBusy = false; renderApp(); };

const testPaymentSlot = async (item) => {
  if (S.payTesting === item.provider) return;
  S.payTesting = item.provider; S.payTest = { provider: item.provider, name: item.name || item.provider, message: null, ok: null, busy: true }; renderApp();
  try {
    const r = await API.testPaymentProcessor(item.provider);
    S.payTest = { provider: item.provider, name: item.name || item.provider, message: r.message, ok: r.ok === true, busy: false };
  } catch(e){ S.payTest = { provider: item.provider, name: item.name || item.provider, message: e.message, ok: false, busy: false }; }
  S.payTesting = null; renderApp(); };

const closePayTest = () => { S.payTest = null; renderApp(); };

const savePaymentSlot = async (item) => {
  const d = payDraft(item.provider);
  const body = { provider: item.provider };
  const apiKeyVal = (d.api_key || '').trim();
  const hasStored = !!(item.api_key_masked && item.api_key_masked.length);
  if (apiKeyVal) {
    // A pasted value goes through as typed. If it is the stored MASK, the server keeps the stored
    // ciphertext; if nothing is stored and it is mask-shaped, the server refuses it in words and
    // that sentence is surfaced in the toast below.
    body.api_key = apiKeyVal;
  } else if (hasStored) {
    // The route REQUIRES `api_key`. For a companion-only save on an already-keyed slot, send the
    // stored mask: the server's documented round-trip keeps the ciphertext untouched.
    body.api_key = item.api_key_masked;
  } else {
    toast('Paste the ' + (item.name || item.provider) + ' API key first', 'err'); return;
  }
  // Companions: only a field the operator actually typed AND that differs from its displayed mask
  // is sent — a mask is never submitted as a credential.
  const secrets = {}; (item.requires_secrets || []).forEach((f) => {
    const v = (d.secrets && d.secrets[f] || '').trim();
    if (v && v !== ((item.secrets_masked && item.secrets_masked[f]) || '')) secrets[f] = v;
  });
  if (Object.keys(secrets).length) body.secrets = secrets;
  // Non-secret companions (NMI username, EPI terminal id) arrive in the clear; sent only when filled.
  const metadata = {}; (item.requires_metadata || []).forEach((f) => {
    const v = (d.metadata && d.metadata[f] || '').trim();
    if (v) metadata[f] = v;
  });
  if (Object.keys(metadata).length) body.metadata = metadata;
  if (item.requires_base_url === true) { const b = (d.base_url || '').trim(); if (b) body.base_url = b; }
  S.paySaving = item.provider; renderApp();
  try { await API.savePaymentSlot(body); toast('Saved ' + (item.name || item.provider)); S.payDrafts[item.provider] = {}; await loadPaymentProcessors(); }
  catch(e){ toast(e.message, 'err'); }
  S.paySaving = null; renderApp(); };

const copyWebhook = async (text) => {
  try { await navigator.clipboard.writeText(text); toast('Webhook URL copied'); }
  catch(e){ toast('Could not copy — select the URL manually', 'err'); } };

const PaymentsView = () => {
  if (!S.payItems && !S.loading) loadPaymentProcessors();
  const items = S.payItems || [];
  const active = S.payActive;
  const sentence = S.payNotConfiguredSentence || 'Payments are not set up for this workspace yet';
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Payments</h1>
        <p class="text-sm text-gray-500 mt-1">Choose which payment processor takes card payments at checkout. These are your own keys — saving or testing never moves money.</p></div>
        <button class="btn-outline text-sm" onClick=${loadPaymentProcessors} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button>
      </header>
      ${active === null ? html`<div class="card" style="margin-bottom:18px;border-left:4px solid #f59e0b">
        <p class="text-sm text-gray-800 font-semibold">${sentence}</p>
        <p class="text-sm text-gray-500 mt-1">That is what a buyer sees at checkout: the card step refuses to run until you connect one of the three processors below and choose it for checkout. Connecting, saving and testing never charge anything.</p>
      </div>` : ''}
      ${items.map((item) => paySlotCard(item))}
      ${S.payTest ? html`<${ModalShell} title=${'Test connection — ' + S.payTest.name} onClose=${closePayTest}>
        ${S.payTest.busy ? spinner() : html`<p class="text-sm" style=${S.payTest.ok ? 'color:#16a34a' : 'color:#dc2626'}>${S.payTest.message}</p>`}
      <//>` : ''}
    </div>`;
};

const paySlotCard = (item) => {
  const d = payDraft(item.provider);
  const configured = item.configured === true;
  const isActive = item.active === true;
  const secrets = Array.isArray(item.requires_secrets) ? item.requires_secrets : [];
  const metaFields = Array.isArray(item.requires_metadata) ? item.requires_metadata : [];
  const maskedKey = item.api_key_masked || '';
  const maskedSecrets = item.secrets_masked || {};
  const testing = S.payTesting === item.provider;
  const saving = S.paySaving === item.provider;
  const name = item.name || item.provider;
  return html`<div class="card" style="margin-bottom:18px">
    <div class="flex items-start justify-between flex-wrap gap-3" style="margin-bottom:10px">
      <div>
        <h3 class="font-semibold text-gray-800">${name}</h3>
        <p class="text-sm text-gray-500 mt-1">${item.description || ''}</p>
      </div>
      <div class="flex items-center gap-2">
        ${isActive ? html`<span class="badge b-green" role="status">Active for checkout</span>`
          : configured ? html`<button class="btn text-sm" onClick=${()=>chooseProcessor(item)} disabled=${S.paySetBusy} aria-label=${'Use ' + name + ' for checkout'}>Use for checkout</button>`
          : html`<button class="btn text-sm" disabled title="Connect this processor first, then choose it" aria-label=${'Use ' + name + ' for checkout'}>Use for checkout</button>`}
      </div>
    </div>
    <div class="text-xs text-gray-500" style="margin-bottom:12px;line-height:1.8">
      <div><span class="font-semibold">API key:</span> ${maskedKey ? html`<code style="font-family:ui-monospace,monospace">${maskedKey}</code>` : html`<span class="text-gray-400">not set</span>`}</div>
      ${secrets.map((f) => html`<div><span class="font-semibold">${f.replace(/_/g,' ')}:</span> ${maskedSecrets[f] ? html`<code style="font-family:ui-monospace,monospace">${maskedSecrets[f]}</code>` : html`<span class="text-gray-400">not set</span>`}</div>`)}
    </div>
    <div>
      <label class="label" for=${'pay-'+item.provider+'-key'}>API key — paste a new one to replace it</label>
      <input id=${'pay-'+item.provider+'-key'} type="password" class="input" aria-label=${name+' API key'} autocomplete="new-password" placeholder=${maskedKey ? 'leave blank to keep the stored key' : 'paste the API key'} value=${d.api_key || ''} onInput=${(e)=>{ d.api_key = e.target.value; }} />
    </div>
    ${secrets.map((f) => html`<div style="margin-top:12px">
      <label class="label" for=${'pay-'+item.provider+'-sec-'+f}>${f.replace(/_/g,' ')}</label>
      <input id=${'pay-'+item.provider+'-sec-'+f} type="password" class="input" aria-label=${name+' '+f.replace(/_/g,' ')} autocomplete="new-password" placeholder=${maskedSecrets[f] ? 'leave blank to keep the stored value' : 'paste the value'} value=${(d.secrets && d.secrets[f]) || ''} onInput=${(e)=>{ if(!d.secrets) d.secrets = {}; d.secrets[f] = e.target.value; }} />
    </div>`)}
    ${metaFields.map((f) => html`<div style="margin-top:12px">
      <label class="label" for=${'pay-'+item.provider+'-meta-'+f}>${f.replace(/_/g,' ')}</label>
      <input id=${'pay-'+item.provider+'-meta-'+f} type="text" class="input" aria-label=${name+' '+f.replace(/_/g,' ')} placeholder=${'paste the ' + f.replace(/_/g,' ')} value=${(d.metadata && d.metadata[f]) || ''} onInput=${(e)=>{ if(!d.metadata) d.metadata = {}; d.metadata[f] = e.target.value; }} />
    </div>`)}
    ${item.requires_base_url === true ? html`<div style="margin-top:12px">
      <label class="label" for=${'pay-'+item.provider+'-base'}>Endpoint (only if yours differs)</label>
      <input id=${'pay-'+item.provider+'-base'} type="text" class="input" aria-label=${name+' endpoint'} placeholder="leave blank for the provider's own endpoint" value=${d.base_url || ''} onInput=${(e)=>{ d.base_url = e.target.value; }} />
    </div>` : ''}
    <div class="flex gap-2 mt-3 flex-wrap items-center">
      <button class="btn text-sm" disabled=${saving} onClick=${()=>savePaymentSlot(item)}>${saving?'Saving…':'Save'}</button>
      <button class="btn-outline text-sm" disabled=${testing} onClick=${()=>testPaymentSlot(item)}>${testing?'Testing…':'Test connection'}</button>
    </div>
    ${item.webhook_url ? html`<div class="flex gap-2 mt-3 items-center" style="flex-wrap:wrap">
      <span class="text-xs text-gray-500">Webhook to paste into the provider:</span>
      <code style="flex:1;min-width:260px;word-break:break-all;background:#0f172a;color:#7dd3fc;padding:8px 10px;border-radius:8px;font-size:12px">${item.webhook_url}</code>
      <button class="btn-outline text-xs" onClick=${()=>copyWebhook(item.webhook_url)}>Copy</button>
    </div>` : ''}
  </div>`;
};

// ===== API Keys =====
// TWO credential kinds, shown as two labelled tables (kanban t_6c39f2b6). They are NOT the same
// thing and the labels say so:
//  * PROGRAMMATIC keys — `workflowswift_…` rows in `api_keys`. This is the credential a
//    `Authorization: Bearer` request and the Chrome extension authenticate with.
//  * INTEGRATION keys — `user_api_keys` (webhook secrets, surface tokens). Stored and auditable
//    here; no verifier reads them for authentication.
