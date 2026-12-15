"use strict";
const NAV = [
  { id:'dashboard', label:'Dashboard', icon:'📊' },
  { id:'workflows', label:'Workflows', icon:'⚙️' },
  { id:'builder', label:'Builder', icon:'🛠️' },
  { id:'templates', label:'Templates', icon:'🗂️' },
  { id:'library', label:'Library', icon:'📚' },
  { id:'renditions', label:'Renditions', icon:'🎬' },
  { id:'instances', label:'Instances', icon:'▶️' },
  { id:'automations', label:'Automations', icon:'🔁' },
  { id:'assistant', label:'Assistant', icon:'🧠' },
  { id:'leads', label:'Leads', icon:'👤' },
  { id:'clients', label:'Clients', icon:'👥' },
  { id:'dashboards', label:'Dashboards', icon:'📋' },
  { id:'prospecting', label:'Prospecting', icon:'🎯' },
  { id:'brand-monitor', label:'Brand Monitor', icon:'📣' },
  { id:'competitors', label:'Competitors', icon:'👁️' },
  { id:'credits', label:'Credits', icon:'💰' },
  { id:'plan', label:'Plan & Billing', icon:'⭐' },
  { id:'api-keys', label:'API Keys', icon:'🔑' },
  { id:'provider-keys', label:'Provider Keys', icon:'🔌' },
  { id:'payments', label:'Payments', icon:'💳' },
  { id:'team', label:'Team', icon:'🧑🤝🧑' },
  { id:'inbox', label:'Inbox', icon:'📬' },
  { id:'workspaces', label:'Workspaces', icon:'🗂️' },
  { id:'tickets', label:'Tickets', icon:'🎫' },
  { id:'profile', label:'Profile', icon:'👤' },
  { id:'mcp', label:'MCP', icon:'🤖' },
];

const VIEW_MAP = {
  dashboard: DashboardView, workflows: WorkflowsView, builder: BuilderView, templates: TemplatesView,
  library: LibraryView,
  renditions: RenditionsView,
  instances: InstancesView, automations: AutomationsView, assistant: AssistantView, leads: LeadsView,
  clients: ClientsView, dashboards: DashboardsView,
  prospecting: ProspectingView, 'prospecting-results': ProspectingResultsView, 'brand-monitor': BrandMonitorView,
  competitors: CompetitorsView, credits: CreditsView, tickets: TicketsView, profile: ProfileView,
  plan: PlanView,
  'api-keys': ApiKeysView,
  'provider-keys': ProviderKeysView,
  payments: PaymentsView,
  team: TeamView,
  inbox: InboxView,
  workspaces: WorkspacesView,
  mcp: McpView,
  pick: IndustryPickerView,
};

// ── Workspaces: top-bar switcher (kanban t_7f817fa5, ported from FunnelSwift) ─────────────────
// Switch / add / rename / make-default / delete from the console header. A member sees Switch +
// Add; the owner / company_admin / platform admins (admin/super_admin/agency_admin) also see
// Rename / Delete / Make default — the SERVER enforces the same rule
// (workspaces::handlers::may_manage), so this client gate is cosmetic. Every refusal prints the
// server's own sentence via e.message.

const WS = { items: [], current: null, busy: false, open: false, tried: false, loading: false };

const wsCanManage = () => {
  const r = (API.user || {}).role;
  return !r || ['user','company_admin','admin','super_admin','agency_admin'].indexOf(r) !== -1;
};

const wsCurrentName = () => (WS.current && WS.current.name) || 'Workspace';

const wsToggleMenu = () => { WS.open = !WS.open; renderApp(); };

async function loadWsSwitcher() {
  if (WS.loading) return;
  WS.loading = true;
  try { const d = await API.get('/workspaces'); WS.items = (d && d.workspaces) || []; }
  catch (e) { WS.items = []; }
  // Current workspace = the one matching the persisted id, else the default, else the first.
  let cur = null;
  try { cur = JSON.parse(localStorage.getItem('wf_workspace') || 'null'); } catch (e) {}
  let match = null;
  if (cur && cur.id) match = WS.items.find(w => String(w.id) === String(cur.id));
  if (!match) match = WS.items.find(w => w.is_default) || WS.items[0] || null;
  WS.current = match;
  if (match) { try { localStorage.setItem('wf_workspace', JSON.stringify(match)); } catch (e) {} }
  WS.tried = true;
  WS.loading = false;
  renderApp();
}

async function wsSwitch(id) {
  const w = WS.items.find(x => String(x.id) === String(id));
  if (!w || WS.busy) return;
  WS.busy = true; renderApp();
  try {
    const d = await API.post('/workspaces/' + w.id + '/switch');
    const tok = d && d.token;
    if (!tok) throw new Error('The server did not return a session token.');
    // Adopt the re-minted session: sessionStorage wf_token via setAuth, plus the legacy
    // localStorage ws_fs_token alias the boot IIFE and /login both read.
    API.setAuth(tok, API.user);
    try { localStorage.setItem('ws_fs_token', tok); } catch (e) {}
    try { localStorage.setItem('wf_workspace', JSON.stringify(d.workspace || w)); } catch (e) {}
    window.location.reload();
  } catch (e) {
    alert((e && e.message) ? e.message : 'Could not switch workspace');
    WS.busy = false; renderApp();
  }
}

async function wsAdd() {
  if (WS.busy) return;
  const name = (window.prompt('Name for the new workspace') || '').trim();
  if (!name) return;
  WS.busy = true; renderApp();
  try { await API.post('/workspaces', { name: name }); await loadWsSwitcher(); }
  catch (e) { alert((e && e.message) ? e.message : 'Could not add workspace'); }
  finally { WS.busy = false; renderApp(); }
}

async function wsRename(id) {
  const w = WS.items.find(x => String(x.id) === String(id));
  if (!w || WS.busy) return;
  const name = (window.prompt('New name for this workspace:', w.name) || '').trim();
  if (!name || name === w.name) return;
  WS.busy = true; renderApp();
  try { await API.patch('/workspaces/' + w.id, { name: name }); await loadWsSwitcher(); }
  catch (e) { alert((e && e.message) ? e.message : 'Could not rename workspace'); }
  finally { WS.busy = false; renderApp(); }
}

async function wsMakeDefault(id) {
  if (WS.busy) return;
  WS.busy = true; renderApp();
  try { await API.post('/workspaces/' + id + '/default'); await loadWsSwitcher(); }
  catch (e) { alert((e && e.message) ? e.message : 'Could not change the default workspace'); }
  finally { WS.busy = false; renderApp(); }
}

async function wsDelete(id) {
  const w = WS.items.find(x => String(x.id) === String(id));
  if (!w || WS.busy) return;
  if (!window.confirm('Delete "' + w.name + '"? Your account must keep at least one workspace.')) return;
  WS.busy = true; renderApp();
  try { await API.del('/workspaces/' + w.id); await loadWsSwitcher(); }
  catch (e) { alert((e && e.message) ? e.message : 'Could not delete workspace'); }
  finally { WS.busy = false; renderApp(); }
}
// Close the dropdown on a click anywhere outside the switcher (the menu is a floating panel).

const App = () => {
  if (S.view === 'login') return S.showRegister ? html`<${RegisterView} />` : html`<${LoginView} />`;
  if (S.view === 'pick') return html`<${IndustryPickerView} />`;
  if (S.view === 'onboarding') return html`<${OnboardingView} />`;

  if (!S.accIndustry && !S.loading) loadAccountIndustry();
  if (API.isLoggedIn && !WS.tried) loadWsSwitcher();
  const Current = VIEW_MAP[S.current] || DashboardView;
  const user = API.user || {};
  const indName = (S.accIndustry && currentIndustryName()) || 'Set industry';

  return html`
    <div class="flex min-h-screen">
      <aside class="sidebar w-60 bg-white border-r border-gray-200 flex flex-col flex-shrink-0 sticky top-0 h-screen">
        <div class="p-4 border-b border-gray-100">
          <div class="flex items-center gap-2">
            <span class="text-2xl">⚡</span><span class="font-extrabold text-gray-900">WorkflowSwift</span>
          </div>
          <button class="ind-switch w-full mt-3 justify-center" onClick=${openIndustryPicker}><span class="ind-ico">🏷</span><span class="ind-name">${indName} ▾</span></button>
          <div id="ws-switcher" style="position:relative;margin-top:8px">
            <button class="ind-switch w-full justify-center" onClick=${wsToggleMenu} title="Workspaces" aria-haspopup="true"><span class="ind-ico">🗂️</span><span class="ind-name">${wsCurrentName()} ▾</span></button>
            ${WS.open ? html`<div style="position:absolute;left:0;top:calc(100% + 6px);min-width:280px;background:var(--surface-2);border:1px solid var(--line);border-radius:12px;box-shadow:0 12px 32px rgba(0,0,0,.18);z-index:1000;padding:6px 0;text-align:left">
              <div style="padding:8px 14px 4px;font-size:11px;color:var(--muted);text-transform:uppercase;letter-spacing:.4px">Workspaces</div>
              ${WS.items.length === 0
                ? html`<div style="padding:6px 14px;font-size:13px;color:var(--muted)">No workspaces yet.</div>`
                : WS.items.map(w => {
                    const cur = WS.current && String(WS.current.id) === String(w.id);
                    const admin = wsCanManage();
                    return html`<div key=${w.id}>
                      <div style="display:flex;align-items:center;gap:6px;padding:6px 14px 2px">
                        <span style="flex:1;font-weight:${cur ? '600' : '400'};overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--ink)">${w.name}</span>
                        ${w.is_default ? html`<span style="font-size:10px;color:var(--muted)">default</span>` : ''}
                        ${cur ? html`<span style="font-size:12px">✓</span>` : ''}
                      </div>
                      <div style="display:flex;gap:4px;padding:2px 14px 8px;border-bottom:1px solid #eef2f7">
                        ${cur ? '' : html`<button onClick=${() => wsSwitch(w.id)} style="background:var(--surface-2);color:#2563eb;border:1px solid #bfdbfe;border-radius:8px;padding:3px 8px;font-size:11px;font-weight:600;cursor:pointer">Switch</button>`}
                        ${admin ? html`<button onClick=${() => wsRename(w.id)} style="background:var(--surface-2);color:#1e1b4b;border:1px solid var(--line);border-radius:8px;padding:3px 8px;font-size:11px;font-weight:600;cursor:pointer">Rename</button>` : ''}
                        ${admin && !w.is_default ? html`<button onClick=${() => wsMakeDefault(w.id)} style="background:var(--surface-2);color:#1e1b4b;border:1px solid var(--line);border-radius:8px;padding:3px 8px;font-size:11px;font-weight:600;cursor:pointer">Make default</button>` : ''}
                        ${admin && !cur ? html`<button onClick=${() => wsDelete(w.id)} style="background:var(--surface-2);color:var(--danger);border:1px solid #fecaca;border-radius:8px;padding:3px 8px;font-size:11px;font-weight:600;cursor:pointer">Delete</button>` : ''}
                      </div>
                    </div>`;
                  })}
              <div style="border-top:1px solid #eef2f7;margin:4px 0 0"></div>
              <button onClick=${wsAdd} style="width:100%;text-align:left;background:none;border:none;padding:8px 14px;font-size:13px;font-weight:600;color:#2563eb;cursor:pointer">➕ Add workspace</button>
            </div>` : ''}
          </div>
        </div>
        <nav class="flex-1 overflow-y-auto p-3 space-y-1">
          ${NAV.map(n => html`<button class="nav-item ${S.current===n.id?'active':''}" onClick=${()=>setView(n.id)}><span>${n.icon}</span> ${n.label}</button>`)}
          <a class="nav-item" href="/integrations.html" style="text-decoration:none"><span>🔌</span> Integrations</a>
          <a class="nav-item" id="guide-link" href="/guide.html" style="text-decoration:none"><span>📖</span> User Guide</a>
          <a class="nav-item" id="extension-guide-link" href="https://workflowswift.com/swift-market-intel-extension.html" target="_blank" rel="noopener" style="text-decoration:none"><span>🧭</span> Market Intel extension</a>
          <a class="nav-item" id="api-docs-link" href="/api-docs.html" target="_blank" rel="noopener" style="text-decoration:none"><span>🧩</span> API Reference</a>
          <a class="nav-item" id="roadmap-link" href="/roadmap.html" style="text-decoration:none"><span>🗺</span> Roadmap</a>
          <a class="nav-item" id="updates-link" href="/updates.html" style="text-decoration:none"><span>✨</span> What's new</a>
        </nav>
        <div class="p-3 border-t border-gray-100">
          <div class="flex items-center gap-2 mb-2 min-w-0">
            <${Avatar} u=${user} size=${34} id="header-avatar" />
            <div class="min-w-0">
              <div class="text-xs font-semibold text-gray-800 truncate" title=${user.email || ''}>${user.name || user.email || 'signed in'}</div>
              ${planLabel(user) ? html`<span class="badge b-blue" id="ws-level">${planLabel(user)}</span>` : null}
            </div>
          </div>
          <button class="nav-item text-red-600" onClick=${()=>{API.logout(); window.location.reload();}}><span>🚪</span> Sign Out</button>
        </div>
      </aside>
      <main class="flex-1 p-6 md:p-8 overflow-x-hidden">
        <${Current} key=${S.current + "|" + S.dataVer} />
      </main>
    </div>
    ${S.modal && MODALS[S.modal] ? (S.modal === 'industry' ? html`<${MODALS.industry} asModal />` : html`<${MODALS[S.modal]} />`) : null}
    ${S.toast && html`<div class="toast ${S.toast.type}">${S.toast.msg}</div>`}
    ${S.loading && html`<div style="position:fixed;top:12px;left:50%;transform:translateX(-50%);z-index:60"><span class="spinner"></span></div>`}
  `;
};

document.addEventListener('click', (e) => {
  if (!WS.open) return;
  const host = document.getElementById('ws-switcher');
  if (host && !host.contains(e.target)) { WS.open = false; renderApp(); }
});

renderApp();
// Boot into the app view when a session token exists (avoids landing on login
// even after a successful sign-in at /login).

(function () {
  // Adopt the session handed over by /login. login.html writes BOTH the same-origin
  // localStorage 'ws_fs_token' and sessionStorage 'wf_token' and then navigates to a
  // bare /app - deliberately NOT to /app?token=<jwt>, because the query string is
  // recorded by the nginx/Cloudflare access log, the browser history and every
  // outbound Referer header. The SPA's API client only reads sessionStorage
  // 'wf_token', so adoption still happens here when only localStorage was populated
  // (a second tab, or a reload that dropped sessionStorage):
  const incoming = sessionStorage.getItem('wf_token')
    || localStorage.getItem('ws_fs_token') || localStorage.getItem('token') || localStorage.getItem('access_token');
  if (incoming && !sessionStorage.getItem('wf_token')) API.setAuth(incoming, null);

  // A token supplied in the URL is IGNORED on purpose (session-fixation guard: a link
  // carrying someone else's token must never log you into their account). Strip it from
  // the address bar so a legacy ?token= bookmark cannot linger in history.
  if (new URLSearchParams(window.location.search).get('token')) {
    try { history.replaceState(null, '', window.location.pathname + window.location.hash); } catch (e) { /* non-fatal */ }
  }

  // Deep link support: app.workflowswift.com/#api-keys opens the API Keys panel
  // (the extension's setup guide links straight to it).
  const h = (window.location.hash || '').replace(/^#\/?/, '');
  const deepId = VIEW_MAP[h] ? h : null;
  if (API.isLoggedIn && S.view === 'login') {
    S.view = 'app'; S.current = deepId || S.current || 'dashboard'; renderApp();
  } else if (deepId && API.isLoggedIn) {
    S.current = deepId; renderApp();
  }
  // Learn the signed-in identity from the server (kanban t_39cea779): the token alone carries no
  // name/company/level/picture, so this is what puts the REAL plan name in the level badge — never
  // the role word "User".
  if (API.isLoggedIn) refreshMe();
  // Route a signed-in account that still needs onboarding (no industry, or a required
  // answer missing) into the wizard — the persistent "choose your industry" prompt.
  if (API.isLoggedIn) checkOnboarding();
})();
