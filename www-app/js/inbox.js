"use strict";
const InboxView = () => {
  if (!S.inboxDomains && !S.loading) loadInbox();
  const domains = S.inboxDomains || [];
  const boxes = S.inboxBoxes || [];
  const recent = S.inboxRecent || [];
  const busy = !!S.inboxBusy;
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Inbox</h1>
          <p class="text-sm text-gray-500 mt-1">Your own addresses on your own domain. Open the mail client to read and answer — it is the same account, so there is nothing to sign in to twice.</p></div>
        <div class="flex gap-2">
          <a class="btn text-sm" id="inboxOpen" href="https://inbox.workflowswift.com" target="_blank" rel="noopener" style="text-decoration:none">Open the mail client</a>
          <button class="btn-outline text-sm" onClick=${loadInbox} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button>
        </div>
      </header>
      ${S.inboxMsg ? html`<div class="card" style="margin-bottom:16px;color:${S.inboxMsg.ok ? 'var(--ok)' : 'var(--danger)'}">${S.inboxMsg.text}</div>` : null}

      <div class="card" style="margin-bottom:18px">
        <h3 class="font-semibold text-gray-800 mb-1">Your domains</h3>
        <p class="text-sm text-gray-500 mb-3">Add the domain you already own. We print the exact records to paste at your DNS provider, and until they verify the addresses below cannot receive mail.</p>
        ${domains.length === 0
          ? html`<div class="empty">No domain yet. Add the one you own below, then paste the records we print.</div>`
          : domains.map(d => html`<div class="flex items-center justify-between gap-3" style="padding:10px 0;border-bottom:1px solid #eef2f7" key=${d.id}>
              <div class="min-w-0"><strong>${d.domain}</strong> <span class="text-sm text-gray-500">${d.verified ? 'Receiving' : 'Waiting for your records'}</span></div>
              <div class="flex gap-2 flex-shrink-0">
                <button class="btn-outline text-sm" onClick=${() => showInboxRecords(d)} disabled=${busy}>Show records</button>
                <button class="btn-outline text-sm" onClick=${() => verifyInboxDomain(d)} disabled=${busy}>Check again</button>
                <button class="btn-outline text-sm" onClick=${() => delInboxDomain(d)} disabled=${busy}>Delete</button>
              </div></div>`)}
        <div class="flex gap-3 items-end flex-wrap" style="margin-top:16px">
          <div style="flex:1;min-width:200px">
            <label class="text-sm font-semibold text-gray-700" for="domName">Your domain</label>
            <input class="input" id="domName" type="text" maxlength="255" placeholder="yourbusiness.com"/>
          </div>
          <div style="flex:1;min-width:220px">
            <label class="text-sm font-semibold text-gray-700" for="domKey">Mailgun API key</label>
            <input class="input" id="domKey" type="password" maxlength="200" placeholder="key-… (stored encrypted)"/>
          </div>
          <button class="btn" id="domAdd" onClick=${addInboxDomain} disabled=${busy}>Add domain</button>
        </div>
      </div>

      <div class="card" style="margin-bottom:18px">
        <h3 class="font-semibold text-gray-800 mb-1">Your addresses</h3>
        <p class="text-sm text-gray-500 mb-3">Every address the inbox receives on. A plan limit is enforced by the server, and its refusal is the sentence shown here — never a dead button.</p>
        ${boxes.length === 0
          ? html`<div class="empty">No address yet — create the first one below.</div>`
          : boxes.map(b => html`<div class="flex items-center justify-between gap-3" style="padding:10px 0;border-bottom:1px solid #eef2f7" key=${b.id}>
              <div class="min-w-0"><strong>${b.email_address}</strong> <span class="text-sm text-gray-500">${b.status || ''}</span></div>
              <div class="flex gap-2 flex-shrink-0 items-center"><span class="text-sm text-gray-500">${b.creates_ticket ? 'Also opens a ticket' : ''}</span><button class="btn-outline text-sm" onClick=${() => delInboxBox(b)} disabled=${busy}>Delete</button></div></div>`)}
        <div class="flex gap-3 items-end flex-wrap" style="margin-top:16px">
          <div style="flex:1;min-width:180px">
            <label class="text-sm font-semibold text-gray-700" for="boxDomain">On domain</label>
            <select class="input" id="boxDomain">
              ${(domains.filter(d => d.verified).length ? domains.filter(d => d.verified) : domains).map(d => html`<option value=${d.id} key=${d.id}>${d.domain}</option>`)}
            </select>
          </div>
          <div style="flex:1;min-width:140px">
            <label class="text-sm font-semibold text-gray-700" for="boxLocal">Address</label>
            <input class="input" id="boxLocal" type="text" maxlength="64" placeholder="info"/>
          </div>
          <button class="btn" id="boxAdd" onClick=${addInboxBox} disabled=${busy}>Create address</button>
        </div>
      </div>

      <div class="card">
        <h3 class="font-semibold text-gray-800 mb-1">Recent mail</h3>
        <p class="text-sm text-gray-500 mb-2">The newest messages that arrived at any of your addresses, whichever address they came to. Reading the whole thread happens in the mail client.</p>
        <div class="flex gap-2 items-center flex-wrap" style="margin-bottom:10px">
          <input class="input" id="inboxSearch" type="search" value=${S.inboxQ || ''} placeholder="Search subject, sender or text" aria-label="Search mail" autocomplete="off" style="flex:1;min-width:200px" onInput=${onInboxSearch} onKeyDown=${onInboxSearchKey} />
          ${S.inboxQ ? html`<button class="btn-outline text-sm" id="inboxSearchClear" onClick=${clearInboxSearch}>Clear search</button>` : null}
        </div>
        ${recent.length === 0
          ? (S.inboxQ
              ? html`<div class="empty">No mail matches &ldquo;${S.inboxQ}&rdquo;. The search looks at the subject, the sender and the opening text of every message in this view. <button class="btn-outline text-sm" id="inboxSearchClear2" onClick=${clearInboxSearch}>Clear the search</button></div>`
              : html`<div class="empty">Nothing has arrived yet. Mail to any address above appears here.</div>`)
          : recent.map(m => html`<div style="padding:10px 0;border-bottom:1px solid #eef2f7" key=${m.id}>
              <div class="flex items-center justify-between gap-3"><strong>${m.subject || '(no subject)'}</strong><span class="text-sm text-gray-500">${m.received_at ? fmtDate(m.received_at) : ''}</span></div>
              <div class="text-sm text-gray-500">${m.from_address || ''} → ${m.address || ''}</div>
              <div class="text-sm text-gray-500">${m.snippet || ''}</div></div>`)}
      </div>
    </div>`;
};

const loadInbox = async () => {
  S.loading = true; renderApp();
  try {
    const [dom, box, msg] = await Promise.allSettled([
      API.get('/private-email/domains'),
      API.get('/private-email/boxes'),
      API.get(inboxMessagesUrl()),
    ]);
    S.inboxDomains = dom.status === 'fulfilled' ? (dom.value.domains || []) : [];
    S.inboxBoxes = box.status === 'fulfilled' ? (box.value.boxes || []) : [];
    S.inboxRecent = msg.status === 'fulfilled' ? (msg.value.messages || []) : [];
    const failed = [dom, box, msg].find(r => r.status === 'rejected');
    if (failed) S.inboxMsg = { text: failed.reason.message, ok: false };
  } finally { S.loading = false; renderApp(); }
};

/* SEARCH (kanban t_843293af). The server's list route has always accepted `q` (subject, sender and
   the opening text, case-insensitive) and this list never sent it. Type-and-pause re-queries 350 ms
   after typing stops, or at once on Enter; the clear button lives in BOTH places (header and the
   "no mail matches" card) and each carries this same handler. */

const inboxMessagesUrl = () => '/private-email/messages?limit=20'
  + (String(S.inboxQ || '').trim() ? '&q=' + encodeURIComponent(String(S.inboxQ).trim()) : '');

let inboxSearchTimer = null;

const searchInbox = async () => {
  try {
    const r = await API.get(inboxMessagesUrl());
    S.inboxRecent = (r && r.messages) || [];
  } catch (e) { S.inboxMsg = { text: 'Could not search your mail: ' + e.message, ok: false }; }
  renderApp();
};

const onInboxSearch = (e) => {
  S.inboxQ = e.target.value;
  clearTimeout(inboxSearchTimer);
  inboxSearchTimer = setTimeout(searchInbox, 350);
};

const onInboxSearchKey = (e) => {
  if (e.key !== 'Enter') return;
  e.preventDefault();
  clearTimeout(inboxSearchTimer);
  searchInbox();
};

const clearInboxSearch = () => {
  S.inboxQ = '';
  clearTimeout(inboxSearchTimer);
  searchInbox();
};

const addInboxDomain = async () => {
  const name = ((document.getElementById('domName') || {}).value || '').trim();
  const key = ((document.getElementById('domKey') || {}).value || '').trim();
  if (!name) { S.inboxMsg = { text: 'Type the domain you own first.', ok: false }; renderApp(); return; }
  S.inboxBusy = true; renderApp();
  try {
    await API.post('/private-email/domains', { domain: name, mailgun_api_key: key });
    S.inboxMsg = { text: 'Domain added. Paste the records it prints, then press Check again.', ok: true };
    S.inboxDomains = null;
    await loadInbox();
  } catch (e) { S.inboxMsg = { text: e.message, ok: false }; }
  S.inboxBusy = false; renderApp();
};

const addInboxBox = async () => {
  const domainId = ((document.getElementById('boxDomain') || {}).value || '');
  const local = ((document.getElementById('boxLocal') || {}).value || '').trim();
  if (!domainId) { S.inboxMsg = { text: 'Add a domain first.', ok: false }; renderApp(); return; }
  if (!local) { S.inboxMsg = { text: 'Type the address you want, e.g. info.', ok: false }; renderApp(); return; }
  S.inboxBusy = true; renderApp();
  try {
    await API.post('/private-email/boxes', { domain_id: domainId, local_part: local });
    S.inboxMsg = { text: 'Address created. Mail to it now lands in the inbox.', ok: true };
    S.inboxBoxes = null;
    await loadInbox();
  } catch (e) { S.inboxMsg = { text: e.message, ok: false }; }
  S.inboxBusy = false; renderApp();
};

const delInboxDomain = async (d) => {
  if (!confirm('Remove this domain? Mail to its addresses stops arriving.')) return;
  S.inboxBusy = true; renderApp();
  try {
    await API.del('/private-email/domains/' + d.id);
    S.inboxMsg = { text: 'Domain removed.', ok: true };
    S.inboxDomains = null;
    await loadInbox();
  } catch (e) { S.inboxMsg = { text: e.message, ok: false }; }
  S.inboxBusy = false; renderApp();
};

const delInboxBox = async (b) => {
  if (!confirm('Delete this address? Mail to it stops arriving.')) return;
  S.inboxBusy = true; renderApp();
  try {
    await API.del('/private-email/boxes/' + b.id);
    S.inboxMsg = { text: 'Address removed.', ok: true };
    S.inboxBoxes = null;
    await loadInbox();
  } catch (e) { S.inboxMsg = { text: e.message, ok: false }; }
  S.inboxBusy = false; renderApp();
};

const verifyInboxDomain = async (d) => {
  S.inboxBusy = true; renderApp();
  try {
    const r = await API.post('/private-email/domains/' + d.id + '/verify');
    const ok = !!(r && r.verified);
    S.inboxMsg = { text: ok ? 'Your records are live — this domain receives mail now.' : 'Not verified yet: the records are not visible in DNS.', ok: ok };
    S.inboxDomains = null;
    await loadInbox();
  } catch (e) { S.inboxMsg = { text: e.message, ok: false }; }
  S.inboxBusy = false; renderApp();
};

const showInboxRecords = async (d) => {
  try {
    const r = await API.get('/private-email/domains/' + d.id + '/records');
    const rows = (r && r.records) || [];
    const lines = rows.map(x => [x.type, x.name, x.value].filter(Boolean).join('  '));
    window.alert(rows.length ? ('Paste these at your DNS provider:\n\n' + lines.join('\n')) : 'No records to show yet.');
  } catch (e) { S.inboxMsg = { text: e.message, ok: false }; renderApp(); }
};

document.addEventListener('click', function (ev) {
  const a = ev.target && ev.target.closest ? ev.target.closest('#inboxOpen') : null;
  if (!a) return;
  let t = '';
  try { t = sessionStorage.getItem('wf_token') || localStorage.getItem('ws_fs_token') || ''; } catch (e) {}
  if (t) a.href = 'https://inbox.workflowswift.com/#token=' + encodeURIComponent(t);
}, true);
