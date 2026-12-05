"use strict";
const maskProgrammatic = () => 'workflowswift_' + '\u2022'.repeat(16);

const maskKey = (k) => (k.prefix || 'workflowswift') + '_' + '\u2022'.repeat(12);

const USER_KEY_KINDS = { primary: 'Workspace key', webhook_secret: 'Webhook secret', surface_token: 'Surface token' };

const ApiKeysView = () => {
  if (!S.apiKeys && !S.loading) loadApiKeys();
  if (S.extBuild === null) loadExtBuild();
  const list = S.apiKeys || [];
  const ulist = S.userKeys || [];
  const fresh = S.newApiKey;
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">API Keys</h1><p class="text-sm text-gray-500 mt-1">Programmatic access tokens for the Swift Market Intel Chrome extension and the WorkflowSwift API.</p></div>
        <div class="flex gap-2">
          <button class="btn-outline text-sm" onClick=${loadApiKeys} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button>
          <button class="btn text-sm" onClick=${openApiKeyModal}>+ New API Key</button>
        </div>
      </header>
      <div class="card" style="margin-bottom:18px">
        <h3 class="font-semibold text-gray-800 mb-1">Install the Swift Market Intel Chrome extension</h3>
        <p class="text-sm text-gray-500 mb-2">The extension captures listings, prices, reviews and profiles from 12+ marketplaces and sends them into this workspace. It is <b>sideload-only</b> — it is not on the Chrome Web Store, so Chrome will warn that it comes from outside the store, there is no one-click “Add to Chrome”, and updates are manual.</p>
        <ol class="text-sm text-gray-600" style="margin:0 0 12px 18px;line-height:1.7">
          <li>Download the zip and unpack it into a folder you will keep — Chrome loads the extension from that folder, so don't delete it.</li>
          <li>Open <code>chrome://extensions</code>, switch on <b>Developer mode</b> (top right), click <b>Load unpacked</b> and pick that folder.</li>
          <li>Create an API key below, then paste it into the extension's <b>Options</b> page and press <b>Test Connection</b>.</li>
        </ol>
        <div class="flex gap-2 flex-wrap items-center">
          <a class="btn text-sm" href="/api/v1/extension.zip" download>Download the extension (.zip)</a>
          <a class="btn-outline text-sm" href="https://workflowswift.com/swift-market-intel-extension.html" target="_blank" rel="noopener">Install guide</a>
          <span class="text-xs text-gray-500">current build ${S.extBuild || '…'}</span>
        </div>
      </div>
      ${fresh ? html`<div class="card" style="border:2px solid #16a34a">
        <h3 class="font-semibold text-gray-800 mb-2">Your new key</h3>
        <p class="text-sm text-gray-500 mb-3">Copy it into the extension now. You can come back and press <b>View</b> (or copy it again) at any time — the key is stored sealed for exactly that.</p>
        <div class="flex gap-2 flex-wrap items-center">
          <code id="fresh-api-key" style="flex:1;min-width:260px;word-break:break-all;background:#0f172a;color:#7dd3fc;padding:12px 14px;border-radius:10px;font-size:13px">${fresh}</code>
          <button class="btn text-sm" onClick=${copyApiKey}>Copy</button>
          <button class="btn-outline text-sm" onClick=${()=>{S.newApiKey=null;renderApp();}}>Done</button>
        </div>
        <p class="text-xs text-gray-500 mt-3">Paste this into the extension's <b>Options</b> page (Token / API key field) and press <b>Test Connection</b>.</p>
      </div>` : ''}
      <div class="card" style="margin-bottom:18px">
        <h3 class="font-semibold text-gray-800 mb-1">API keys — what the extension and your API calls use</h3>
        <p class="text-sm text-gray-500 mb-3">This is the credential a <code>Authorization: Bearer</code> request is checked against. <b>View</b> shows the same key again in one click (the view is recorded); <b>Copy</b> puts it on your clipboard without showing it; <b>Regenerate</b> replaces it — the old key stops working the moment you do.</p>
        ${list.length === 0 ? html`<div class="empty">No API key yet. Press “+ New API Key” to make one.</div>` : html`
        <div style="overflow:auto"><table class="table"><thead><tr><th>Name</th><th>Key</th><th>Status</th><th>Created</th><th>Last used</th><th></th></tr></thead><tbody>
          ${list.map(k => html`<tr key=${k.id}><td class="font-semibold">${k.name || '—'}<div style="font-family:ui-monospace,monospace;font-size:11px;color:var(--muted);font-weight:400">id ${k.prefix || '—'}</div></td><td style="font-family:ui-monospace,monospace;font-size:12px;color:var(--muted)">${maskProgrammatic()}</td><td>${statusBadge(k.is_active?'active':'paused')}</td><td>${fmtDate(k.created_at)}</td><td>${k.last_used_at ? fmtDate(k.last_used_at) : 'never'}</td><td class="text-right">${k.revealable ? html`<button class="btn-outline text-xs" onClick=${()=>copyKeySecret(k.id)}>Copy</button> <button class="btn-outline text-xs" onClick=${()=>viewApiKey(k.id)}>View</button> ` : ''}<button class="btn-outline text-xs" onClick=${()=>regenApiKey(k.id)}>Regenerate</button> <button class="btn-red text-xs" onClick=${()=>revokeApiKey(k.id)}>Revoke</button></td></tr>`)}
        </tbody></table></div>`}
        <p class="text-xs text-gray-500 mt-2">Only a hash is used to authenticate. A key minted before the sealed copy existed carries no <b>View</b> button — <b>Regenerate</b> replaces it with one you can read back.</p>
      </div>
      <div class="card">
        <div class="flex items-start justify-between gap-3 flex-wrap mb-1"><h3 class="font-semibold text-gray-800">Integration keys — webhook secrets and embeds</h3><button class="btn-outline text-sm" onClick=${openUserKeyModal}>+ New Integration Key</button></div>
        <p class="text-sm text-gray-500 mb-3">The secrets this workspace hands to webhooks and embedded widgets. They are records: nothing accepts them as a sign-in to the API — the keys above are what a call authenticates with.</p>
        ${ulist.length === 0 ? html`<div class="empty">No integration keys yet. Press \u201c+ New Integration Key\u201d to issue one for a webhook or embed; the API keys above are what signs a call in.</div>` : html`
        <div style="overflow:auto"><table class="table"><thead><tr><th>Kind</th><th>Label</th><th>Prefix</th><th>Status</th><th>Created</th><th>Last used</th><th></th></tr></thead><tbody>
          ${ulist.map(k => html`<tr key=${k.id}><td class="font-semibold">${USER_KEY_KINDS[k.key_type] || k.key_type || '—'}</td><td>${k.label || '—'}</td><td style="font-family:ui-monospace,monospace;font-size:12px;color:var(--muted)">${maskKey(k)}</td><td>${statusBadge(k.is_active?'active':'paused')}</td><td>${fmtDate(k.created_at)}</td><td>${k.last_used_at ? fmtDate(k.last_used_at) : 'never'}</td><td class="text-right"><button class="btn-outline text-xs" onClick=${()=>copyKeySecret(k.id,'user')}>Copy</button> <button class="btn-outline text-xs" onClick=${()=>viewUserKey(k.id)}>View</button> <button class="btn-outline text-xs" onClick=${()=>regenUserKey(k.id)}>Regenerate</button> <button class="btn-red text-xs" onClick=${()=>revokeUserKey(k.id)}>Revoke</button></td></tr>`)}
        </tbody></table></div>`}
        <p class="text-xs text-gray-500 mt-2">A sealed copy exists so <b>View</b> and <b>Copy</b> can read a key back; every view is recorded.</p>
      </div>
    </div>`;
};

const loadApiKeys = async () => { if(S.loading)return; S.loading=true; renderApp();
  try { const r = await API.listApiKeys(); S.apiKeys = (r && (r.api_keys || r.keys)) || []; } catch(e){ toast(e.message,'err'); S.apiKeys=[]; }
  try { const u = await API.listUserKeys(); S.userKeys = (u && (u.keys || u.api_keys)) || []; } catch(e){ S.userKeys=[]; }
  S.loading=false; renderApp(); };

// View = ONE CLICK (plan §6.2/§8, David 2026-11-25): a valid console session is the only
// credential needed. The key is private by default (only its prefix is ever listed) and the server
// records every reveal, so there is no password step to gather here.

const viewApiKey = async (id) => {
  try { const r = await API.revealApiKey(id); S.newApiKey = r.key; renderApp(); }
  catch(e) { toast('Could not show the key: ' + e.message, 'err'); }
};
// Copy = the normal path: fetch the sealed value and put it straight on the clipboard WITHOUT
// rendering it on screen. The reveal is audited server-side exactly like View.

const copyKeySecret = async (id, kind) => {
  try {
    const r = kind === 'user' ? await API.revealUserKey(id) : await API.revealApiKey(id);
    const t = (r && r.key) || '';
    if (!t) return toast('Could not copy the key', 'err');
    try { await navigator.clipboard.writeText(t); toast('Copied to clipboard'); }
    catch(e) { toast('Clipboard blocked by the browser — press View to see the key', 'err'); }
  } catch(e) { toast('Could not copy the key: ' + e.message, 'err'); }
};
// Regenerate = revoke the old key and issue a new one in ONE atomic action.

const regenApiKey = async (id) => {
  if (!confirm('Regenerate this API key? The current key stops working immediately, so the extension and any API call already using it stop until you paste the new one in.')) return;
  try { const r = await API.regenerateApiKey(id); S.newApiKey = r.key; S.apiKeys = null; S.userKeys = null; renderApp(); loadApiKeys(); }
  catch(e) { toast('Could not regenerate the key: ' + e.message, 'err'); }
};

const revokeApiKey = async (id) => { if(!confirm('Revoke this API key? Anything using it stops working immediately.'))return; try { await API.revokeApiKey(id); toast('API key revoked'); S.apiKeys=null; loadApiKeys(); } catch(e){ toast(e.message,'err'); } };

// The integration-key actions keep their own endpoints: same shape, different table.

const viewUserKey = async (id) => {
  try { const r = await API.revealUserKey(id); S.newApiKey = r.key; renderApp(); }
  catch(e) { toast('Could not show the key: ' + e.message, 'err'); }
};

const regenUserKey = async (id) => {
  if (!confirm('Regenerate this integration key? The current one stops working immediately.')) return;
  try { const r = await API.regenerateUserKey(id); S.newApiKey = r.key; S.userKeys = null; renderApp(); loadApiKeys(); }
  catch(e) { toast('Could not regenerate the key: ' + e.message, 'err'); }
};

const revokeUserKey = async (id) => { if(!confirm('Revoke this integration key? Anything using it stops working immediately.'))return; try { await API.revokeUserKey(id); toast('Integration key revoked'); S.userKeys=null; loadApiKeys(); } catch(e){ toast(e.message,'err'); } };

// The extension build the API is currently serving. Read from the site's own metadata file
// (/extension-latest.json, rewritten by /opt/swift/scripts/ws-publish-extension.sh on release)
// so this screen can never name a build older than the one /api/v1/extension.zip hands the user.

const loadExtBuild = async () => {
  try { const d = await (await fetch('/extension-latest.json?t=' + Date.now())).json(); S.extBuild = (d && d.version) ? ('v' + d.version) : '—'; }
  catch(e){ S.extBuild = '—'; }
  renderApp();
};

const copyApiKey = async () => { const t = S.newApiKey || ''; try { await navigator.clipboard.writeText(t); toast('Copied to clipboard'); } catch(e){ const el=document.getElementById('fresh-api-key'); if(el){ const r=document.createRange(); r.selectNodeContents(el); const sel=window.getSelection(); sel.removeAllRanges(); sel.addRange(r); try{ document.execCommand('copy'); toast('Copied to clipboard'); }catch(_){ toast('Select the key manually to copy','err'); } } else { toast('Select the key manually to copy','err'); } } };

// ===== MCP (fleet slot directly above the account/settings entry; docs/fleet-mcp-nav-convention.md) =====
// One nav entry, one panel, same slot relative to Settings in every app. The token is THIS
// workspace's own API key — the same row a `Authorization: Bearer` call authenticates with — and
// View / Copy reuse the EXACT reveal endpoint the API Keys screen uses, so the two surfaces can
// never disagree about what a key is or which one is live. Rotation stays on the API Keys screen
// (plan §6.4): the MCP page shows View + Copy only.

const openApiKeyModal = () => { S.formSeeded=false; S.modal='apikey'; S.modalErr=null; renderApp(); };

// POST /user-keys/generate was served with no caller (endpoint-ui-census): the screen listed
// integration keys but had no way to make one. The door is this modal, and the key it returns
// lands in the SAME "Your new key" banner the API-key door uses, so both read back identically.
const openUserKeyModal = () => { S.modal='userkey'; S.modalErr=null; S.formSeeded=false; renderApp(); };

const UserKeyModal = () => {
  const f = viewState('userkey_form', { key_type: 'webhook_secret', label: '' });
  if (!S.formSeeded) { f.key_type='webhook_secret'; f.label=''; S.formSeeded = true; }
  const save = async () => {
    const label = String(f.label || '').trim();
    if (!label) return toast('A label for this key is required.', 'err');
    S.loading=true; S.modalErr=null; renderApp();
    try {
      const r = await API.createUserKey(f.key_type, label);
      S.newApiKey = r.key; S.userKeys = null; toast('Integration key created'); closeModal();
    } catch(e){ S.modalErr = e.message || 'Could not create the integration key'; toast(S.modalErr,'err'); }
    S.loading=false; renderApp();
  };
  return html`<${ModalShell} title="New Integration Key" onClose=${closeModal}>
    <div class="mb-4"><label class="label">Kind</label>
      <select class="input" aria-label="Integration key kind" value=${f.key_type} onChange=${e=>f.key_type=e.target.value}>
        <option value="webhook_secret">Webhook secret — signs calls this workspace sends or receives</option>
        <option value="surface_token">Surface token — identifies one embedded surface</option>
        <option value="primary">Workspace key — one key for this whole workspace</option>
      </select></div>
    <div class="mb-4"><label class="label">Label</label><input class="input" aria-label="Integration key label" value=${f.label} onInput=${e=>f.label=e.target.value} placeholder="e.g. Website contact form" /></div>
    <p class="text-xs text-gray-500 mb-4">The label is how you will recognise this key later. The key is stored sealed, so View and Copy work whenever you need it again.</p>
    ${S.modalErr && html`<div style="background:#fef2f2;border:1px solid #fecaca;color:var(--danger);padding:12px;border-radius:10px;font-size:13px;margin-bottom:16px">${S.modalErr}</div>`}
    <button class="btn w-full" onClick=${save} disabled=${S.loading}>${S.loading?spinner():'Create Integration Key'}</button>
  <//>`; };

MODALS.userkey = UserKeyModal;

const ApiKeyModal = () => {
  // kanban t_8b4aba31 — the draft lives in the SHARED view object (S.views['apikey_form']), never a
  // per-render local: save() itself does `S.loading=true; renderApp()`, so the old single-local
  // declaration was re-initialised MID-SAVE and a resubmit after a failure was a silent no-op. Seeded
  // ON OPEN (the "+ New API Key" button clears S.formSeeded) and value=${f.name} makes it visible.
  const f = viewState('apikey_form', { name: '' });
  if (!S.formSeeded) { f.name=''; S.formSeeded = true; }
  const save = async () => { if(!f.name) return toast('Give the key a name','err'); S.loading=true; S.modalErr=null; renderApp();
    try { const r = await API.createApiKey(f.name); S.newApiKey = r.key; S.apiKeys=null; S.modalErr=null; toast('API key created'); closeModal(); }
    catch(e){ S.modalErr = e.message || 'Could not create API key'; toast(S.modalErr,'err'); }
    S.loading=false; renderApp(); };
  return html`<${ModalShell} title="New API Key" onClose=${closeModal}>
    <div class="mb-4"><label class="label">Name</label><input class="input" value=${f.name} onInput=${e=>f.name=e.target.value} placeholder="e.g. Chrome extension" /></div>
    <p class="text-xs text-gray-500 mb-4">A name is just for your reference — use it to say which tool uses this key. The key is generated for you and stays retrievable: press Copy or View on this screen, in one click, whenever you need it again.</p>
    ${S.modalErr && html`<div style="background:#fef2f2;border:1px solid #fecaca;color:var(--danger);padding:12px;border-radius:10px;font-size:13px;margin-bottom:16px">${S.modalErr}</div>`}
    <button class="btn w-full" onClick=${save} disabled=${S.loading}>${S.loading?spinner():'Create API Key'}</button>
  <//>`; };

// Create AND edit. In edit mode the Surface select is the reassign control: surface_id is only
// sent when a surface is chosen, and the API keeps the stored value when the field is absent
// (`req.surface_id.or(existing.surface_id)`), so an untouched form never clears it.

MODALS.apikey = ApiKeyModal;
