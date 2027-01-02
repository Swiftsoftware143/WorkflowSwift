"use strict";
// Library — the customer console's top-level Library section (David fleet standard 2026-12-15).
// Two tabs: Legal (the shared fleet tab) and Templates (this app's own library material). The
// Legal tab reads the account's Legal Library (GET /legal-library) and presents each doc the way
// the fleet rule says: a POP-UP at the point of use for a regular account, a plain LINK to the ONE
// shared legal page for a portfolio account. The resolved text is the SAME text the email footer
// carries (one resolver, no copy).

const loadLegalLib = async () => {
  if (S.legalLibTried) return;
  S.legalLibTried = true;
  try {
    const d = await API.get('/legal-library');
    S.legalLib = d && d.items ? d : { items: [], error: 'empty response' };
  } catch (e) {
    S.legalLib = { items: [], error: (e && e.message) || 'request failed' };
  }
  renderApp();
};

const saveLegalDoc = async (docKey, title, body, ackLine) => {
  await API.put('/legal-library/' + encodeURIComponent(docKey), {
    title: (title || '').trim() || 'Legal',
    body: body || '',
    ack_line: (ackLine || '').trim() || null,
  });
  S.legalLibTried = false;
  S.legalLib = null;
  S.legalOpen = null;
  await loadLegalLib();
  toast('Saved — every workflow and email still on the default now carries the new text.');
};

const LegalEdit = ({ doc, onDone }) => {
  let title = doc.title || '';
  let body = doc.body || '';
  let ack = doc.ack_line || '';
  const busy = { v: false };
  return html`
    <div class="modal-bg" onClick=${(e) => { if (e.target === e.currentTarget) onDone(); }}>
      <div class="modal" style="max-width:620px;max-height:85vh;overflow:auto">
        <h3 style="margin:0 0 2px" class="font-bold">Edit ${doc.title}</h3>
        <p class="text-xs text-gray-500" style="margin:0 0 12px">This is the account default — every workflow and email that has not set its own override follows it.</p>
        <label class="block text-xs font-semibold text-gray-600">Title</label>
        <input class="input w-full mb-2" value=${title} onInput=${(e) => { title = e.target.value; }} />
        <label class="block text-xs font-semibold text-gray-600">Body</label>
        <textarea class="input w-full mb-2" rows=8 onInput=${(e) => { body = e.target.value; }}>${body}</textarea>
        <label class="block text-xs font-semibold text-gray-600">Acknowledgement line (optional)</label>
        <input class="input w-full mb-3" value=${ack} placeholder="Shown beside a checkbox / in the email footer" onInput=${(e) => { ack = e.target.value; }} />
        <div class="flex gap-2">
          <button class="btn flex-1" disabled=${busy.v} onClick=${async () => {
            busy.v = true; renderApp();
            try { await saveLegalDoc(doc.doc_key, title, body, ack); onDone(); }
            catch (e) { toast((e && e.message) || 'Could not save', 'err'); busy.v = false; renderApp(); }
          }}>Save</button>
          <button class="btn-ghost" onClick=${onDone}>Cancel</button>
        </div>
      </div>
    </div>`;
};

// The pop-up's read is the ONE resolver (GET /legal-library/{doc_key}/resolved), so a workflow
// override or a freshly edited default is what the customer sees the moment it opens (kanban t_dc2421bc).
const openLegalDoc = async (it) => {
  try {
    const r = await API.get('/legal-library/' + encodeURIComponent(it.doc_key) + '/resolved');
    S.legalOpen = (r && r.body != null) ? Object.assign({}, it, r) : it;
  } catch (e) { S.legalOpen = it; }
  renderApp();
};

const LegalPopup = ({ doc, onClose }) => html`
  <div class="modal-bg" onClick=${(e) => { if (e.target === e.currentTarget) onClose(); }}>
    <div class="modal" style="max-width:560px;max-height:80vh;overflow:auto">
      <h3 style="margin:0 0 2px" class="font-bold">${doc.title}</h3>
      <p class="text-xs text-gray-400" style="margin:0 0 14px">${doc.source === 'sample' ? 'Sample text — edit to make it your own.' : 'Your account default.'}</p>
      <div style="white-space:pre-wrap;font-size:14px;line-height:1.6">${doc.body || '(no text set)'}</div>
      ${doc.ack_line ? html`<p style="font-size:13px;color:#2563eb;margin:16px 0 0;padding-top:12px;border-top:1px solid #eef2f7">${doc.ack_line}</p>` : null}
      <button class="btn w-full" style="margin-top:18px" onClick=${onClose}>Close</button>
    </div>
  </div>`;

const LibraryView = () => {
  if (!S.legalLib && !S.legalLibTried) loadLegalLib();
  const lib = S.legalLib || null;
  const items = (lib && lib.items) || [];
  const isPortfolio = lib && lib.is_portfolio;
  const accountId = lib && lib.account_id;
  const editing = S.legalEdit || null;
  const openDoc = S.legalOpen || null;

  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div>
          <h1 class="text-xl font-extrabold text-gray-900">Library</h1>
          <p class="text-sm text-gray-500 mt-1">Your legal text lives here, stored once and read everywhere.</p>
        </div>
        <div class="flex gap-1 rounded-lg border border-gray-200 p-1">
          <button class="px-3 py-1 text-sm font-semibold rounded-md ${S.libraryTab !== 'templates' ? 'bg-blue-600 text-white' : 'text-gray-600'}" onClick=${() => { S.libraryTab = 'legal'; renderApp(); }}>Legal</button>
          <button class="px-3 py-1 text-sm font-semibold rounded-md ${S.libraryTab === 'templates' ? 'bg-blue-600 text-white' : 'text-gray-600'}" onClick=${() => { S.libraryTab = 'templates'; setView('templates'); }}>Templates</button>
        </div>
      </header>

      ${lib && lib.error ? html`<p class="text-sm text-red-600">${lib.error}</p>` : null}
      ${!lib && S.legalLibTried ? spinner() : null}

      <p class="text-sm text-gray-600 mb-4">
        Campaign rules, privacy policy, GDPR and cookie text are stored ONCE here. Every workflow
        and every email footer reads them at send time — edit once and every surface still on the
        default updates at once. A workflow can carry its own override without touching the default.
      </p>

      ${items.map((it) => html`
        <div class="card mb-2" style="padding:14px 16px">
          <div class="flex items-center justify-between gap-2 mb-1">
            <div class="font-semibold text-sm">${it.title}</div>
            <div class="flex items-center gap-2">
              <span class="badge ${it.stored ? 'b-green' : 'b-amber'}">${it.stored ? 'stored' : 'sample'}</span>
              ${it.ack_line ? html`<span class="badge b-blue">ack line set</span>` : null}
            </div>
          </div>
          <div class="text-xs text-gray-500 mb-2">${(it.body || '(empty)').slice(0, 160)}${(it.body && it.body.length > 160) ? '…' : ''}</div>
          <div class="flex items-center gap-2">
            ${isPortfolio
              ? html`<a class="btn-outline text-sm" style="text-decoration:none" href=${'/api/v1/legal/' + encodeURIComponent(it.slug) + '?account_id=' + encodeURIComponent(accountId)} target="_blank" rel="noopener">View shared page ↗</a>`
              : html`<button class="btn-outline text-sm" onClick=${() => openLegalDoc(it)}>View</button>`}
            <button class="btn text-sm" onClick=${() => { S.legalEdit = it; renderApp(); }}>Edit</button>
          </div>
        </div>`)}

      ${editing ? html`<${LegalEdit} doc=${editing} onDone=${() => { S.legalEdit = null; renderApp(); }} />` : null}
      ${openDoc && !editing ? html`<${LegalPopup} doc=${openDoc} onClose=${() => { S.legalOpen = null; renderApp(); }} />` : null}
    </div>`;
};
