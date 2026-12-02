"use strict";
const WorkspacesView = () => {
  if (!S.wsItems && !S.loading) loadWorkspaces();
  const items = S.wsItems || [];
  const busy = !!S.wsBusy;
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Workspaces</h1>
          <p class="text-sm text-gray-500 mt-1">A workspace is a separate drawer inside this business account. Your plan says how many you may have, and the first one is always the default a new sign-in opens.</p></div>
        <button class="btn-outline text-sm" onClick=${loadWorkspaces} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button>
      </header>
      <div class="card" style="margin-bottom:18px">
        <h3 class="font-semibold text-gray-800 mb-2">Your workspaces</h3>
        ${items.length === 0
          ? html`<div class="empty">No workspaces yet — create the first one below.</div>`
          : items.map(w => html`<div class="flex items-center justify-between gap-3" style="padding:10px 0;border-bottom:1px solid #eef2f7" key=${w.id}>
              <div class="min-w-0"><strong>${w.name}</strong>${w.is_default ? html` <span class="badge b-blue">Default</span>` : null}</div>
              <div class="flex gap-2 flex-shrink-0">
                ${w.is_default ? null : html`<button class="btn-outline text-sm" onClick=${() => setDefaultWorkspace(w)} disabled=${busy}>Make default</button>`}
                <button class="btn-outline text-sm" onClick=${() => renameWorkspace(w)} disabled=${busy}>Rename</button>
                <button class="btn-outline text-sm" onClick=${() => deleteWorkspace(w)} disabled=${busy}>Delete</button>
              </div></div>`)}
        ${S.wsMsg ? html`<div class="text-sm" style="margin-top:10px;color:${S.wsMsg.ok ? 'var(--ok)' : 'var(--danger)'}">${S.wsMsg.text}</div>` : null}
      </div>
      <div class="card">
        <h3 class="font-semibold text-gray-800 mb-1">Add a workspace</h3>
        <p class="text-sm text-gray-500 mb-3">Give it the name your team will recognise — a client, a location, or a brand you run from the same account.</p>
        <div class="flex gap-3 items-end flex-wrap">
          <div style="flex:1;min-width:200px">
            <label class="text-sm font-semibold text-gray-700" for="wsName">Workspace name</label>
            <input class="input" id="wsName" type="text" maxlength="120" placeholder="e.g. Miami office"/>
          </div>
          <button class="btn" id="wsCreate" onClick=${createWorkspace} disabled=${busy}>Create workspace</button>
        </div>
      </div>
    </div>`;
};

const loadWorkspaces = async () => {
  S.loading = true; renderApp();
  try {
    const d = await API.get('/workspaces');
    S.wsItems = (d && d.workspaces) || [];
  } catch (e) { S.wsMsg = { text: e.message, ok: false }; }
  S.loading = false; renderApp();
};

const createWorkspace = async () => {
  const input = document.getElementById('wsName');
  const name = ((input && input.value) || '').trim();
  if (!name) { S.wsMsg = { text: 'Give the workspace a name first.', ok: false }; renderApp(); return; }
  S.wsBusy = true; renderApp();
  try {
    await API.post('/workspaces', { name: name });
    if (input) input.value = '';
    S.wsMsg = { text: 'Workspace created.', ok: true };
    S.wsItems = null;
    await loadWorkspaces();
  } catch (e) { S.wsMsg = { text: e.message, ok: false }; }
  S.wsBusy = false; renderApp();
};

const renameWorkspace = async (w) => {
  const name = window.prompt('New name for this workspace:', w.name);
  if (name === null) return;
  S.wsBusy = true; renderApp();
  try {
    await API.patch('/workspaces/' + w.id, { name: name });
    S.wsMsg = { text: 'Workspace renamed.', ok: true };
    S.wsItems = null;
    await loadWorkspaces();
  } catch (e) { S.wsMsg = { text: e.message, ok: false }; }
  S.wsBusy = false; renderApp();
};

const setDefaultWorkspace = async (w) => {
  S.wsBusy = true; renderApp();
  try {
    await API.post('/workspaces/' + w.id + '/default');
    S.wsMsg = { text: 'This workspace now opens on sign-in.', ok: true };
    S.wsItems = null;
    await loadWorkspaces();
  } catch (e) { S.wsMsg = { text: e.message, ok: false }; }
  S.wsBusy = false; renderApp();
};

const deleteWorkspace = async (w) => {
  if (!window.confirm('Delete "' + w.name + '"? Your account must keep at least one workspace.')) return;
  S.wsBusy = true; renderApp();
  try {
    await API.del('/workspaces/' + w.id);
    S.wsMsg = { text: 'Workspace deleted.', ok: true };
    S.wsItems = null;
    await loadWorkspaces();
  } catch (e) { S.wsMsg = { text: e.message, ok: false }; }
  S.wsBusy = false; renderApp();
};

/* ── Inbox (kanban t_473a6895) ───────────────────────────────────────────────────────────────────
   The multi-address private inbox: the customer's OWN domain, their own mail provider credential,
   and every address they create. Reading and answering happens on the mail client
   (inbox.workflowswift.com), which is this same account and this same data. */
