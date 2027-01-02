"use strict";
// ABSOLUTE specifiers resolved through the classic globals published by
// /vendor/preact.global.js and /vendor/htm.global.js (loaded before this file).
// This core owns the shared state, API client, helpers and shared modals.
const { h, render } = window.preact;
const htm = window.htm;
const MODALS = {};

const html = htm.bind(h);

const root = document.getElementById('app');

const API = (() => {
  const base = '/api/v1';
  let token = sessionStorage.getItem('wf_token');
  let user = JSON.parse(sessionStorage.getItem('wf_user') || 'null');
  const headers = () => ({ 'Content-Type': 'application/json', ...(token ? { 'Authorization': 'Bearer ' + token } : {}) });
  const handle = async (r) => {
    const ct = r.headers.get('content-type') || '';
    const d = ct.includes('json') ? await r.json() : await r.text();
    if (!r.ok) {
      // Prefer a STRING error/message. The API returns {"code":402,"error":true,"message":"..."}
      // for plan-gate refusals, so a truthy d.error would otherwise surface as the literal "true".
      const body = typeof d === 'string' ? d : (d || {});
      const msg = (typeof body.error === 'string' && body.error)
        || (typeof body.message === 'string' && body.message)
        || (typeof d === 'string' ? d : '')
        || ('Request failed (HTTP ' + r.status + ')');
      const err = new Error(msg);
      err.status = r.status;
      // The parsed refusal is carried on the error so a caller can read the machine-readable
      // facts the handler sent beside its sentence (e.g. checkout/create's `request_recorded`).
      // Additive: every existing call site reads only `message`/`status`.
      err.body = (typeof body === 'object' && body) ? body : null;
      throw err;
    }
    return d;
  };

  // ── A REFUSED SESSION ENDS THE SESSION (2026-10-16) ───────────────────────────────────────────
  // The server's session is the only source of truth: when a request that CARRIED a token is
  // refused 401, the stored session is dead (the token's 7 days are up, or it was revoked). Before
  // this arm the console kept the signed-in shell and every screen failed — measured in real
  // Chromium on app.workflowswift.com (browser-run/ws-session-expiry-proof.js): /auth/me,
  // /dashboard/stats, /dashboard/timeline and /accounts/industry each answered 401 while the nav,
  // the sidebar and the plan badge stayed painted and NOTHING offered a way back in.
  // send() is the funnel: it reads whether the REQUEST carried an Authorization header, so the
  // sign-in and register calls (no token) still surface the API's own sentence on a 401 — a wrong
  // password must never be read as an expired session.
  const sessionEnded = () => {
    // The erase/close landing owns this moment (window.__dzDone is set BEFORE the destructive
    // fetch and kept on success): stay quiet instead of bouncing the customer to the sign-in
    // screen while the landing is already being drawn.
    if (window.__dzDone) return;
    token = null; user = null;
    try { sessionStorage.removeItem('wf_token'); sessionStorage.removeItem('wf_user'); } catch (e) { /* storage can be blocked; the in-memory clear still signs the console out */ }
    try { localStorage.removeItem('ws_fs_token'); localStorage.removeItem('token'); localStorage.removeItem('access_token'); } catch (e) {}
    S.sessionEnded = true; S.view = 'login'; S.showRegister = false; S.error = null;
    renderApp();
    throw new Error('session ended');
  };
  const send = (url, opts) => {
    const carried = !!(opts && opts.headers && (opts.headers.Authorization || opts.headers.authorization));
    // The RESPONSE is passed through untouched so every existing `.then(handle)` call site still
    // parses the body exactly as before; a 401 on a request that carried a token ends the session
    // instead (sessionEnded throws, so this call rejects and the caller's catch reports nothing
    // surprising — the sign-in screen is already on its way in).
    return fetch(url, opts).then((r) => {
      if (r.status === 401 && carried) sessionEnded();
      return r;
    });
  };
  return {
    register: (name, email, account_name) => send(base + '/auth/register', { method:'POST', headers:{'Content-Type':'application/json'}, body: JSON.stringify({name, email, account_name}) }).then(handle),
    login: (email, password) => send(base + '/auth/login', { method:'POST', headers:{'Content-Type':'application/json'}, body: JSON.stringify({email, password}) }).then(handle),
    me: () => send(base + '/auth/me', { headers: headers() }).then(handle),
    // A WRONG CURRENT PASSWORD IS A 401 BY CONTRACT, NOT A DEAD SESSION (2026-10-17). The route
    // answers 401 "Current password is incorrect" NAMING the field so the box can be fixed
    // (src/auth/handlers.rs), while send() ends the session on ANY 401 that carried a token — so a
    // customer who mistyped their current password was thrown out to the sign-in screen and never
    // read the sentence. This call keeps the two apart: the session ends only when the 401 is not the
    // field's own refusal, and a field refusal is rethrown with `field: true` beside the box.
    changePassword: (current_password, new_password) => fetch(base + '/auth/password', { method:'PUT', headers: headers(), body: JSON.stringify({ current_password, new_password }) }).then(async (r) => {
      const ct = r.headers.get('content-type') || '';
      const d = ct.includes('json') ? await r.json() : await r.text();
      if (r.ok) return d;
      const body = (d && typeof d === 'object') ? d : {};
      const msg = (typeof body.error === 'string' && body.error) || (typeof body.message === 'string' && body.message) || ('Request failed (HTTP ' + r.status + ')');
      const fieldRefusal = r.status === 401 && /current password/i.test(msg);
      if (r.status === 401 && !fieldRefusal) sessionEnded();
      const err = new Error(msg); err.status = r.status; err.field = fieldRefusal; throw err;
    }),
    // "Sign out of every other device" (cron 2026-11-01). The server moves the account's session
    // line and mints a FRESH token for this tab, because the caller's own old token dies with the
    // others; the caller must adopt the new one or it is silently signed out of the page it is
    // looking at. Idempotent, and it names no account — the session decides whose sessions end.
    logoutAll: () => send(base + '/auth/logout-all', { method:'POST', headers: headers() }).then(handle),
    updateProfile: (patch) => send(base + '/auth/profile', { method:'PUT', headers: headers(), body: JSON.stringify(patch) }).then(handle),
    // Ask to move the account's SIGN-IN ADDRESS. The server writes a PENDING request and mails the
    // confirmation link to the NEW address; `users.email` moves only when that link is opened, so a
    // typo in the new address can never lock the customer out. Answers
    // `{status:'pending', delivered:bool, message}` — `delivered:false` means the address is a
    // reserved test address and nothing was mailed (the row is still written).
    requestEmailChange: (newEmail) => send(base + '/auth/email-change', { method:'POST', headers: headers(), body: JSON.stringify({ new_email: newEmail }) }).then(handle),
    // The profile picture is sent as `multipart/form-data` (field name `file`, the image as the
    // only part) — the FLEET-WIDE upload convention every other app's console uses (kanban
    // t_39cea779). The server takes the first non-empty part and sniffs its magic bytes; the part
    // name is not significant, and the bearer token is still attached (the route is private).
    uploadAvatar: (blob) => { const fd = new FormData(); fd.append('file', blob, blob.name || 'avatar'); return send(base + '/auth/avatar', { method:'POST', headers: { ...(token ? { 'Authorization': 'Bearer ' + token } : {}) }, body: fd }).then(handle); },
    // The REMOVAL twin of the upload. The upload upserts ONE row per user, so until this route
    // existed a picture could be swapped for another one but never taken down. An authenticated
    // DELETE on the caller's OWN picture — the session decides whose row goes, there is no path id
    // to spoof — idempotent on the server (`removed` = 1/0), and it answers `avatar_url: ""`.
    deleteAvatar: () => send(base + '/auth/avatar', { method:'DELETE', headers: headers() }).then(handle),
    // Per-account email branding (kanban t_c3cfe7ba). The logo uses the same multipart envelope.
    uploadBrandingLogo: (blob) => { const fd = new FormData(); fd.append('file', blob, blob.name || 'logo'); return send(base + '/settings/branding/logo', { method:'POST', headers: { ...(token ? { 'Authorization': 'Bearer ' + token } : {}) }, body: fd }).then(handle); },
    deleteBrandingLogo: () => send(base + '/settings/branding/logo', { method:'DELETE', headers: headers() }).then(handle),
    get: (p) => send(base + p, { headers: headers() }).then(handle),
    post: (p, b) => send(base + p, { method:'POST', headers: headers(), body: b === undefined ? undefined : JSON.stringify(b) }).then(handle),
    put: (p, b) => send(base + p, { method:'PUT', headers: headers(), body: JSON.stringify(b) }).then(handle),
    patch: (p, b) => send(base + p, { method:'PATCH', headers: headers(), body: JSON.stringify(b) }).then(handle),
    del: (p) => send(base + p, { method:'DELETE', headers: headers() }).then(handle),
    getIndustries: () => send(base + '/industries', { headers: headers() }).then(handle),
    getAccountIndustry: () => send(base + '/accounts/industry', { headers: headers() }).then(handle),
    putAccountIndustry: (slug, primary) => send(base + '/accounts/industry', { method:'PUT', headers: headers(), body: JSON.stringify({ industry_slug: slug, set_as_primary: !!primary }) }).then(handle),
    getDashboardWidgets: (slug) => send(base + '/dashboard/widgets' + (slug ? ('?industry=' + encodeURIComponent(slug)) : ''), { headers: headers() }).then(handle),
    getDashboardTabs: (slug) => send(base + '/dashboard/tabs' + (slug ? ('?industry=' + encodeURIComponent(slug)) : ''), { headers: headers() }).then(handle),
    // The per-metric SPA helper that called that route was removed with it (kanban t_0fffb921): it
    // was defined here and never called, and the per-widget data the dashboard needs already arrives
    // in getDashboardWidgets (each widget carries its own `data`).
    pushDashboardData: (industry_slug, metric_key, value) => send(base + '/dashboard/push-widget-data', { method:'POST', headers: headers(), body: JSON.stringify({ industry_slug, metric_key, value }) }).then(handle),
    // TWO credential kinds, and they are NOT interchangeable (kanban t_6c39f2b6):
    //  * PROGRAMMATIC keys (`api_keys`, `workflowswift_…`) are the credential a `Authorization:
    //    Bearer` call and the Chrome extension actually authenticate with — /api-keys.
    //  * INTEGRATION keys (`user_api_keys`: webhook secrets, surface tokens) are records this app
    //    stores and audits; no verifier reads them for authentication — /user-keys.
    listApiKeys: () => send(base + '/api-keys', { headers: headers() }).then(handle),
    createApiKey: (name) => send(base + '/api-keys', { method:'POST', headers: headers(), body: JSON.stringify({ name }) }).then(handle),
    revokeApiKey: (id) => send(base + '/api-keys/' + encodeURIComponent(id), { method:'DELETE', headers: headers() }).then(handle),
    // Reveal is ONE CLICK (plan §6.2/§8): a console session is the only credential. No body is
    // needed; we send `{}` so the request is a well-formed empty JSON object for older proxies.
    revealApiKey: (id) => send(base + '/api-keys/' + encodeURIComponent(id) + '/reveal', { method:'POST', headers: headers(), body: JSON.stringify({}) }).then(handle),
    regenerateApiKey: (id) => send(base + '/api-keys/' + encodeURIComponent(id) + '/regenerate', { method:'POST', headers: headers(), body: JSON.stringify({}) }).then(handle),
    listUserKeys: () => send(base + '/user-keys', { headers: headers() }).then(handle),
    createUserKey: (key_type, label) => send(base + '/user-keys/generate', { method:'POST', headers: headers(), body: JSON.stringify({ key_type, label }) }).then(handle),
    revokeUserKey: (id) => send(base + '/user-keys/' + encodeURIComponent(id), { method:'DELETE', headers: headers() }).then(handle),
    revealUserKey: (id) => send(base + '/user-keys/' + encodeURIComponent(id) + '/reveal', { method:'POST', headers: headers(), body: JSON.stringify({}) }).then(handle),
    regenerateUserKey: (id) => send(base + '/user-keys/' + encodeURIComponent(id) + '/regenerate', { method:'POST', headers: headers(), body: JSON.stringify({}) }).then(handle),
    // --- Provider keys (the platform's third-party credentials, per account). The API
    // masks on read (`api_key` comes back as `sk-...xyz`) and encrypts at rest; the value
    // is only ever sent on write. NOTE: the routes are `/provider-keys` and
    // `/provider-keys/{provider}` (DELETE by provider, not by id).
    listProviderKeys: () => send(base + '/provider-keys', { headers: headers() }).then(handle),
    // The Notify step's two vocabularies (kanban t_d3ff37ef): which channels this install can
    // really deliver on, and which of the account's own people a step may reach.
    notifyChannels: () => send(base + '/notify/channels', { headers: headers() }).then(handle),
    notifyRecipients: () => send(base + '/notify/recipients', { headers: headers() }).then(handle),
    // Step-provider resolution (GET /integrations/resolve?step_type=…&provider=…): the server's own
    // answer to which providers this step type can use and whether the account holds a key for the
    // one picked. The Builder's Provider picker reads available_providers from here (kanban t_dc2421bc).
    resolveStepProvider: (stepType, provider) => send(base + '/integrations/resolve?step_type=' + encodeURIComponent(stepType) + (provider ? '&provider=' + encodeURIComponent(provider) : ''), { headers: headers() }).then(handle),
    // GET /api/v1/available-providers -- the catalogue this app actually accepts: every ACTIVE
    // provider with its own name, its `coming_soon` flag and whether it takes a custom base URL.
    // The Provider Keys screen used to keep its own hardcoded list of ten, so five providers the
    // API accepts (twilio, funnelswift, incentiveswift, google_places, hexomatic) could not be
    // connected from the UI at all, and a provider whose account needs its own endpoint had
    // nowhere to put it.
    availableProviders: () => send(base + '/available-providers', { headers: headers() }).then(handle),
    saveProviderKey: (provider, api_key, base_url) => send(base + '/provider-keys', { method:'POST', headers: headers(), body: JSON.stringify(base_url ? { provider, api_key, base_url } : { provider, api_key }) }).then(handle),
    deleteProviderKey: (provider) => send(base + '/provider-keys/' + encodeURIComponent(provider), { method:'DELETE', headers: headers() }).then(handle),
    // --- Payment processors (kanban t_4bdff519): three slots + ONE active per workspace. ---
    // GET /payment-processors answers {active, active_source, not_configured_sentence, count, items:[…]}
    // where each item's field names (configured, enabled, api_key_masked, secrets_masked, metadata,
    // requires_metadata, requires_secrets, base_url, active, webhook_url) are exactly what the
    // Payments view binds to. PUT switches the active processor (a setting, not a deploy); it is
    // refused in words when the slot is not connected. POST …/test is a NO-CHARGE connection test
    // whose `message` is the PROVIDER's own sentence — never invented on this side.
    listPaymentProcessors: () => send(base + '/payment-processors', { headers: headers() }).then(handle),
    setActiveProcessor: (p) => send(base + '/payment-processors', { method:'PUT', headers: headers(), body: JSON.stringify({ provider: p }) }).then(handle),
    testPaymentProcessor: (p) => send(base + '/payment-processors/' + encodeURIComponent(p) + '/test', { method:'POST', headers: headers(), body: JSON.stringify({}) }).then(handle),
    // Saving a slot is the SAME provider-keys door. Companion credentials ride in `secrets`
    // (each non-empty value sealed individually), non-secret fields (NMI username, EPI terminal id)
    // in `metadata`; both objects are optional — absent means leave the stored value untouched.
    savePaymentSlot: (b) => send(base + '/provider-keys', { method:'POST', headers: headers(), body: JSON.stringify(b) }).then(handle),
    // --- Team management (see TeamView). NOTE: /users and /users/team are registered WITHOUT a
    // trailing slash — a request to /api/v1/users/ answers 404 while /api/v1/users answers 200.
    listUsers: () => send(base + '/users', { headers: headers() }).then(handle),
    inviteUser: (b) => send(base + '/users/invite', { method:'POST', headers: headers(), body: JSON.stringify(b) }).then(handle),
    setUserPermissions: (id, permissions) => send(base + '/users/' + encodeURIComponent(id) + '/permissions', { method:'PUT', headers: headers(), body: JSON.stringify({ permissions }) }).then(handle),
    setUserRole: (id, role) => send(base + '/users/' + encodeURIComponent(id) + '/role', { method:'PUT', headers: headers(), body: JSON.stringify({ role }) }).then(handle),
    removeUser: (id) => send(base + '/users/' + encodeURIComponent(id), { method:'DELETE', headers: headers() }).then(handle),
    // --- Panel wiring: endpoints that were served but reachable from no shipped surface ---
    getTimeline: () => send(base + '/dashboard/timeline', { headers: headers() }).then(handle),
    // GET /dashboard/workspace -- the account's running/in-progress/pending instances plus its
    // automation count, in one call (kanban t_b2f20b5b: the route answered 200 with real rows and
    // no served surface called it). The window is deliberately wide -- a running instance must not
    // drop off the dashboard just because it started weeks ago (the started_at recency-gate class,
    // kanban t_da64fe12) -- and limit is high so active_count is the real count, not the page cap.
    // GET /dashboard/stats -- the account's own totals. Free to read (the work that produced
    // them was paid for at execution time). These three numbers are the ones NO other page shows:
    // the "running now" count is the separate /dashboard/workspace tile (kanban t_b2f20b5b), so
    // this route's unique value is workflows / clients / templates (kanban t_3a8ccd2a).
    getDashboardStats: () => send(base + '/dashboard/stats', { headers: headers() }).then(handle),
    // GET /dashboard/workspace -- the "running now" panel (kanban t_b2f20b5b). The panel at
    // `#wsdash` has always read `S.wsDash.active_count / total_automations / active_instances`,
    // but the call it makes (API.getWorkspaceDashboard) was never DEFINED here: the call threw
    // a TypeError, `loadWsDash` caught it and left `S.wsDash` null, so the whole card silently
    // never rendered for ANY workspace. The route answers
    // {"dashboard":{active_count,total_automations,active_instances[]}}.
    getWorkspaceDashboard: () => send(base + '/dashboard/workspace', { headers: headers() }).then(handle),
    // Extension-collected research (kanban t_1012c99a): the Swift Market Intel extension PUSHES
    // rows to /bridge/research; the dashboard reads them back here, and /bridge/status reports the
    // extension's honest connected/offline state (only "Collect now" is affected by offline — a
    // workflow never waits on the browser).
    getResearchItems: () => send(base + '/bridge/research', { headers: headers() }).then(handle),
    getExtensionStatus: () => send(base + '/bridge/status', { headers: headers() }).then(handle),
    collectNow: (url) => send(base + '/bridge/collect', { method:'POST', headers: headers(), body: JSON.stringify({ url }) }).then(handle),
    // Live research arrivals (kanban t_a210cdb0): open the SSE stream and call onEvent(summary)
    // for each `research.item.collected` broadcast. fetch + ReadableStream (not EventSource) so the
    // Authorization header rides along instead of leaking the token into the URL. Fire-and-forget:
    // a refused/ended stream is silent — the next navigation re-subscribes.
    subscribeResearch: (onEvent) => {
      const h = { 'Accept': 'text/event-stream', ...(token ? { 'Authorization': 'Bearer ' + token } : {}) };
      fetch(base + '/bridge/events', { headers: h }).then(async (resp) => {
        if (!resp.ok || !resp.body) return;
        const reader = resp.body.getReader();
        const decoder = new TextDecoder();
        let buf = '';
        while (true) {
          const { value, done } = await reader.read();
          if (done) break;
          buf += decoder.decode(value, { stream: true });
          let idx;
          while ((idx = buf.indexOf('\n\n')) >= 0) {
            const frame = buf.slice(0, idx);
            buf = buf.slice(idx + 2);
            const data = frame.split('\n').filter(l => l.indexOf('data:') === 0).map(l => l.slice(5).trimStart()).join('\n');
            if (!data) continue;
            try { onEvent(JSON.parse(data)); } catch (e) { /* malformed frame is dropped */ }
          }
        }
      }).catch(() => {});
    },
    getPlanCapabilities: () => send(base + '/plans/capabilities', { headers: headers() }).then(handle),
    // GET /auth/me/usage -- this workspace's own counts (workflows, users, templates, instances,
    // automations, integrations, api keys, clients, tags, industries). The route has been served
    // since the app shipped and NO surface called it (measured 2026-10-16, grep over every served
    // root). It is the authenticated twin of GET /plans/capabilities, which carries the industry
    // allowance only.
    getUsage: () => send(base + '/auth/me/usage', { headers: headers() }).then(handle),
    // --- Plan & Billing (zz-ws-upgrade-gap, 2026-10-15). WorkflowSwift could sell nothing from
    // any shipped surface: `plan_tiers` holds four ACTIVE priced tiers, POST /checkout/create was
    // mounted and called by NO console, and the Templates pane's own "Upgrade to Unlock" opened the
    // marketing site's #features anchor, which never mentions upgrading. GET /plans is
    // authenticated (an anonymous call answers 401), so the catalogue is read with the tenant token.
    listPlans: () => send(base + '/plans', { headers: headers() }).then(handle),
    createCheckout: (b) => send(base + '/checkout/create', { method:'POST', headers: headers(), body: JSON.stringify(b) }).then(handle),
  checkoutStatus: () => send(base + '/checkout/status', { headers: headers() }).then(handle),
    listCheckoutSessions: () => send(base + '/checkout/sessions', { headers: headers() }).then(handle),
    // GET /api/v1/invoices — what the OPERATOR has billed this workspace (2026-11-23). Card
    // payment is off on this installation, so the invoice IS the bill: the operator raises it from
    // the admin console after a plan request, and this is the customer's copy of the record. The
    // handler scopes every row to the caller's own account, so it can only ever return our own.
    listMyInvoices: () => send(base + '/invoices', { headers: headers() }).then(handle),
    rolloverCredits: () => send(base + '/credits/rollover', { method:'POST', headers: headers(), body: JSON.stringify({}) }).then(handle),
    removeAccountIndustry: (slug) => send(base + '/accounts/industry/' + encodeURIComponent(slug), { method:'DELETE', headers: headers() }).then(handle),
    // --- Prospecting surface: enrich (paid/mocked server-side) + the Hexomatic enrichment key ---
    enrichBusiness: (b) => send(base + '/prospecting/enrich', { method:'POST', headers: headers(), body: JSON.stringify(b) }).then(handle),
    getHexomaticKey: () => send(base + '/accounts/hexomatic-key', { headers: headers() }).then(handle),
    setHexomaticKey: (key) => send(base + '/accounts/hexomatic-key', { method:'PUT', headers: headers(), body: JSON.stringify({ key }) }).then(handle),
    // --- Saved prospect searches (kanban t_55404649). GET/POST /dashboard/prospecting and
    // DELETE /dashboard/prospecting/{id} were mounted and served since the app shipped with NO
    // console caller, so the screen's own guide promise "Save the results" had no door. These are
    // their only callers; the `prospect` modal is the save form.
    listProspectSearches: () => send(base + '/dashboard/prospecting', { headers: headers() }).then(handle),
    createProspectSearch: (b) => send(base + '/dashboard/prospecting', { method:'POST', headers: headers(), body: JSON.stringify(b) }).then(handle),
    deleteProspectSearch: (id) => send(base + '/dashboard/prospecting/' + encodeURIComponent(id), { method:'DELETE', headers: headers() }).then(handle),
    // --- Builder + Renditions (kanban t_ef3b13f4): the step-config and rendition APIs were
    // served with NO caller — the Builder view was a stub. These are the only callers.
    getSteps: (id) => send(base + '/workflows/' + encodeURIComponent(id) + '/steps', { headers: headers() }).then(handle),
    addStep: (id, b) => send(base + '/workflows/' + encodeURIComponent(id) + '/steps', { method:'POST', headers: headers(), body: JSON.stringify(b) }).then(handle),
    updateStep: (id, sid, b) => send(base + '/workflows/' + encodeURIComponent(id) + '/steps/' + encodeURIComponent(sid), { method:'PUT', headers: headers(), body: JSON.stringify(b) }).then(handle),
    deleteStep: (id, sid) => send(base + '/workflows/' + encodeURIComponent(id) + '/steps/' + encodeURIComponent(sid), { method:'DELETE', headers: headers() }).then(handle),
    reorderSteps: (id, step_ids) => send(base + '/workflows/' + encodeURIComponent(id) + '/steps/reorder', { method:'PUT', headers: headers(), body: JSON.stringify({ step_ids }) }).then(handle),
    validateSteps: (steps) => send(base + '/workflows/validate-steps', { method:'POST', headers: headers(), body: JSON.stringify({ steps }) }).then(handle),
    renditionSummary: () => send(base + '/renditions/summary', { headers: headers() }).then(handle),
    listRenditions: (qs) => send(base + '/renditions' + (qs ? ('?' + qs) : ''), { headers: headers() }).then(handle),
    workflowRenditions: (id) => send(base + '/renditions/workflow/' + encodeURIComponent(id), { headers: headers() }).then(handle),
    stitchRenditions: (b) => send(base + '/renditions/stitch', { method:'POST', headers: headers(), body: JSON.stringify(b) }).then(handle),
    get token(){ return token; }, get user(){ return user; },
    get isLoggedIn(){ return !!sessionStorage.getItem('wf_token'); },
    setAuth(t, u){ token = t; user = u; sessionStorage.setItem('wf_token', t); sessionStorage.setItem('wf_user', JSON.stringify(u)); },
    // Refresh the cached identity WITHOUT touching the token (kanban t_39cea779): the console reads
    // /auth/me on boot to learn the REAL plan name, company and picture, which the login response
    // does not carry.
    setUser(u){ user = u; try { sessionStorage.setItem('wf_user', JSON.stringify(u)); } catch(e){} },
    // Sign Out must ACTUALLY sign out (kanban t_39cea779). login.html stores the session in BOTH
    // storages (`ws_fs_token` in localStorage and `wf_token` in sessionStorage) and the boot IIFE
    // re-adopts whichever survives — so clearing only sessionStorage left the SPA signed in after a
    // reload and the password-change acceptance leg ("Sign Out -> sign in with the NEW password")
    // could never run. Every key the boot adoption reads is cleared here.
    logout(){
      token = null; user = null;
      try { sessionStorage.removeItem('wf_token'); sessionStorage.removeItem('wf_user'); } catch(e){}
      try { localStorage.removeItem('ws_fs_token'); localStorage.removeItem('token'); localStorage.removeItem('access_token'); } catch(e){}
    }
  };
})();

const S = { view:'login', sessionEnded:false, loading:false, error:null, showRegister:false, current:'dashboard', toast:null, modal:null, industries:null, accIndustry:null, widgets:null, widgetsSlug:null, dashboardTabs:null, pickingIndustry:false, pendingView:'app', accLoaded:false, accLoadFailed:false, accPromise:null, dataVer:0, apiKeys:null, userKeys:null, extBuild:null, hexKey:null, hexKeyInput:'', enrich:null, enriching:null, newApiKey:null, builder:null, steps:null, stepsWf:null, stepValidation:null, stepDraft:null, widgetCat:null, notifyChannels:null, notifyRecipients:null, rendSummary:null, renditions:null, rendWf:'', rendStatus:'active', rendSel:null, stitchName:'', modalErr:null, plans:null, plansTried:false, checkoutStatus:null, checkoutStatusTried:false, checkoutSessions:null, checkoutSessionsTried:false, checkoutMsg:null, checkoutBusy:false, requestForPlan:null, requestPlanBusy:false, requestPlanMsg:null, planReqs:null, planReqsTried:false, planReqWithdrawBusy:false, planReqMsg:null, invoices:null, invoicesTried:false };

// Views call their loaders from inside render (the house pattern: `if(!S.x) loadX();`), and
// every loader calls renderApp() again — a *re-entrant* preact render. The inner render
// replaces preact's root vnode while the outer diff is still running; after that every later
// render diffs against a stale tree and the DOM stops updating altogether (the app "freezes"
// on whichever view is open when the first request lands). Defer re-entrant renders instead.

let __rendering = false;

let __pendingRender = false;

const renderApp = () => {
  if (__rendering) { __pendingRender = true; return; }
  __rendering = true;
  try { render(html`<${App} />`, root); } finally { __rendering = false; }
  // Keep the inline guide on the screen the tenant is looking at (the widget cannot follow a SPA by
  // path/hash). Only when signed in, so the sign-in screen shows no screen's guide.
  if (window.inlineGuidePage && API.isLoggedIn && S.current) window.inlineGuidePage(S.current);
  if (__pendingRender) { __pendingRender = false; renderApp(); }
};

const toast = (msg, type) => { S.toast = { msg, type: type==='err'?'t-err':'t-ok' }; renderApp(); setTimeout(() => { S.toast = null; renderApp(); }, 3000); };

const setView = (v, params) => { S.current = v; S.viewParams = params || {}; renderApp(); };

const closeModal = () => { S.modal = null; renderApp(); };
// Team / plan / timeline state (kept out of the S literal above so the two lanes editing this
// file do not collide on one very long line).
Object.assign(S, { users:null, teamErr:null, invited:null, permsTarget:null, timeline:null, planCaps:null, rolloverMsg:null, timelineTried:false, planCapsTried:false, wsDash:null, wsDashTried:false, stats:null, statsTried:false, usage:null, usageTried:false, availableProviders:null, providersTried:false, research:null, researchTried:false, extStatus:null, extStatusTried:false, collectBusy:false });
// The rows GET /auth/me/usage reports, in the order a tenant reads them. Declared here, with the
// state, so the Plan & Billing pane can never render before they exist.

const USAGE_ROWS = [
  { key: 'workflows', label: 'Workflows' }, { key: 'instances', label: 'Instances' },
  { key: 'automations', label: 'Automations' }, { key: 'templates', label: 'Templates' },
  { key: 'clients', label: 'Clients' }, { key: 'tags', label: 'Tags' },
  { key: 'integrations', label: 'Integrations' }, { key: 'api_keys', label: 'API keys' },
  { key: 'users', label: 'Users' }, { key: 'industries', label: 'Industries' }
];
// The plan's own ceilings now ride beside the counts: GET /auth/me/usage publishes `limits`
// (resolved through the SAME resolve_limit the write gates enforce, so the number printed here can
// never disagree with the number that refuses a write; -1 = unlimited) and a `credits` balance.
// The industries fallback stays for a payload from an older server, and a counter with no readable
// ceiling shows its count alone rather than an invented limit.

const usageLimitFor = (key) => {
  const l = S.usage && S.usage.limits;
  if (l && l[key] != null) return l[key];
  return (key === 'industries' && S.planCaps && S.planCaps.max_industries != null)
    ? S.planCaps.max_industries : null;
};
// The plan block the same payload carries, for the heading and the credit allowance. Display only:
// an absent plan (older server, or an unreadable tier) names nothing, never an invented "Free".

const usagePlan = () => (S.usage && S.usage.plan) || null;

const usagePlanName = () => { const p = usagePlan(); return p && p.name ? String(p.name) : ''; };

const usageCreditMonth = () => { const p = usagePlan(); return p && p.credits_monthly != null ? p.credits_monthly : null; };

// Draft state for the auth + invite forms (kanban t_7e48aeb7) — the shared-object idiom guard
// rule 5 wants, kept out of the long S literal so the lanes editing this file do not collide.
Object.assign(S, { views: {} });

const viewState = (name, defaults = {}) => { if (!S.views[name]) S.views[name] = Object.assign({}, defaults); return S.views[name]; };

// ── The signed-in identity, read from the server (kanban t_39cea779) ─────────────────────────
// A session token carries no name/company/level/avatar, and BOTH sign-in paths (`/login` and the
// in-app form) store only the token plus whatever the login response happened to include. So the
// console reads GET /auth/me once on boot: that is where the REAL plan name comes from (never the
// role word "User"), together with the company and the stored picture. Silent on failure — an
// expired token is answered by the next API call, and a transient error must not blank the screen.

const refreshMe = async (after) => {
  if (!API.isLoggedIn) { if (after) after(); return; }
  try { const r = await API.me(); if (r && r.user) API.setUser(r.user); } catch (e) { /* keep cached */ }
  if (after) after(); else renderApp();
};
// The account's level badge: the SERVER's plan name — never the role word "User" (the FunnelSwift
// defect this card exists to avoid), and never an INVENTED "Free". A workspace whose plan read has
// not answered is named nothing rather than "Free" — telling a paid workspace it is on Free because
// a read failed is a false statement about what they bought, which is the rule adaswift and
// incentiveswift already follow. `plan` is a plan OBJECT on endpoints like /me/usage, so it is read
// by `.name`: the old form interpolated the object and printed "[object Object]".

const planLabel = (u) => {
  if (!u) return '';
  const raw = u.plan_name != null ? u.plan_name
    : (typeof u.plan === 'string' ? u.plan : (u.plan && u.plan.name));
  return raw == null ? '' : String(raw).trim();
};
// A picture URL, with a cache-buster ONLY when one is passed (the endpoint itself is no-store, so
// a plain <img> re-fetches; the buster is for the Profile preview's explicit repaint after upload).
// The server already stamps its own version into the URL it hands back (`?v=<epoch of the avatar
// row's updated_at>`), so the buster must JOIN that query instead of starting a second one: appending
// `?t=` produced `/api/v1/auth/avatar/<id>?v=1794424215?t=1794424215238`, and a browser reads
// everything after the FIRST `?` as one query — the buster became part of `v`'s value and did nothing
// (the server stamp is second-granular, so two uploads inside a second could paint the old picture).

const avatarSrc = (u, stamp) => {
  if (!u || !u.avatar_url) return null;
  if (!stamp) return u.avatar_url;
  return u.avatar_url + (u.avatar_url.indexOf('?') === -1 ? '?' : '&') + 't=' + stamp;
};

const initials = (u) => { const s = (u && (u.name || u.email)) || '?'; return s.trim().slice(0, 1).toUpperCase() || '?'; };
// A round avatar: the stored picture when there is one, otherwise the account's initial.

const Avatar = ({ u, size, stamp, id }) => {
  const src = avatarSrc(u, stamp);
  const px = size || 32;
  const style = 'width:' + px + 'px;height:' + px + 'px;border-radius:9999px;object-fit:cover;flex:0 0 auto';
  return html`${src
    ? html`<img id=${id || ''} src=${src} alt="Profile picture" style=${style} />`
    : html`<div id=${id || ''} style=${style + ';background:#e0e7ff;color:#3730a3;display:flex;align-items:center;justify-content:center;font-weight:700;font-size:' + Math.round(px * 0.42) + 'px'}>${initials(u)}</div>`}`;
};

const statusBadge = (s) => {
  const m = { active:'b-green', pending:'b-amber', running:'b-blue', completed:'b-green', failed:'b-red', draft:'b-gray', deleted:'b-red', paused:'b-gray', won:'b-green', lost:'b-red', open:'b-blue', closed:'b-gray' };
  return html`<span class="badge ${m[String(s).toLowerCase()] || 'b-gray'}">${s || '—'}</span>`;
};
// What happened to this lead's delivery to CoreSwift. The lead row carries the outcome AND the
// reason the hub gave, so a refusal is visible where the lead lives — not only in the app log
// (kanban t_26a98918). Blank means no attempt: lead sync was off when the lead arrived. The reason
// is printed in full beside the badge (a tooltip is not reachable on a phone).

const syncBadge = (s, detail) => {
  const k = String(s || '').toLowerCase();
  if (!k) return html`<span class="text-gray-400">—</span>`;
  const m = { pushed:'b-green', failed:'b-red', skipped:'b-gray' };
  const label = { pushed:'Sent', failed:'Failed', skipped:'Skipped' }[k] || k;
  const why = String(detail || '').trim();
  return html`<span class="badge ${m[k] || 'b-gray'}">${label}</span>${why ? ' ' + why : ''}`;
};

const fmtDate = (d) => d ? new Date(d).toLocaleString() : '—';

const fmtAmt = (n) => n === undefined || n === null ? '—' : Number(n).toLocaleString();
// The RESULT a step produced, from its `output_data` (the engine writes the step's result there on
// every attempt). A control that runs but never shows what it made is cosmetic: this surfaces the
// outcome of a step — a webhook/http response body, a data-card metric, generated content, a
// rendered asset id — beside its badge. A FAILED step's reason is already shown in red via
// `error_message` (rendered next to the badge), so that is not duplicated here. Truncated so a long
// upstream body cannot flood the run-history row.

const logResult = (l) => {
  const o = l && l.output_data;
  if (o == null) return null;
  if (typeof o === 'string') return o.trim() || null;
  if (typeof o !== 'object') return String(o);
  const g = (k) => { const v = o[k]; return (v == null || v === '') ? null : String(v); };
  let head = g('response') || g('generated_content')
    || (g('rendition_id') ? 'rendition ' + g('rendition_id') : null)
    || (o.metric_value != null ? 'metric_value ' + JSON.stringify(o.metric_value) : null)
    || g('reason');
  if (head == null) head = JSON.stringify(o);
  if (!head) return null;
  const MAX = 500;
  return head.length > MAX ? head.slice(0, MAX) + '…' : head;
};
// A NEGATIVE limit is the plan API's own "no limit" sentinel, not a number to print. /plans/capabilities
// hands max_industries: -1 (and industries_remaining: -1) for a tier whose allowance is unlimited --
// Enterprise today -- and this page used to read those out literally, so an Enterprise customer's own
// card said "Industries: 1 of -1 used — -1 left" (measured in Chromium on app.workflowswift.com,
// 2026-10-29, card cron1029-ws-unlimited). fmtLimit() is the one place a LIMIT is worded; counts still
// go through fmtAmt().

const fmtLimit = (n) => n === undefined || n === null ? '\u2014' : (Number(n) < 0 ? 'Unlimited' : Number(n).toLocaleString());

// ---- Auth views ----

const LoginView = () => {
  // kanban t_7e48aeb7 — the login draft lives in the SHARED view object (S.views['login_form']), never a
  // per-render local: the Sign In handler itself calls renderApp() (S.loading / S.error), so the old
  // `let email='', password=''` was re-initialised on every attempt and a resubmit after a failure was
  // a silent no-op (`if(!f.email||!f.password) return;` now read ''). value=${...} makes it visible.
  const f = viewState('login_form', { email: '', password: '' });
  const submit = async (e) => { e.preventDefault(); if(!f.email||!f.password) return; S.loading=true; S.error=null; renderApp();
    try { const r = await API.login(f.email, f.password); API.setAuth(r.token || r.access_token, r.user || r); f.email=''; f.password=''; S.sessionEnded=false; S.view='app'; refreshMe(); checkOnboarding(); }
    catch(err){ S.error=err.message; } S.loading=false; renderApp(); };
  return html`
    <div class="flex items-center justify-center min-h-screen px-4">
      <div class="card w-full max-w-md">
        <div class="text-center mb-8"><div class="text-4xl mb-3">⚡</div><h1 class="text-2xl font-extrabold text-gray-900">WorkflowSwift</h1><p class="text-sm text-gray-500 mt-2">Sign in to your workspace</p></div>
        <form onSubmit=${submit} class="space-y-5">
          <div><label class="label">Email</label><input type="email" class="input" value=${f.email} onInput=${e=>f.email=e.target.value} placeholder="you@company.com" autocomplete="email" required /></div>
          <div><label class="label">Password</label><input type="password" class="input" value=${f.password} onInput=${e=>f.password=e.target.value} placeholder="••••••••" autocomplete="current-password" required /></div>
          ${S.sessionEnded && html`<div class="bg-amber-50 border border-amber-200 text-amber-800 text-sm rounded-lg p-3">Your session ended, so you were signed out. Sign in again to carry on.</div>`}
          ${S.dzDone && html`<div class="bg-green-50 border border-green-200 text-green-800 text-sm rounded-lg p-3 flex items-center gap-2"><span>✓</span> ${S.dzDone}</div>`}
          ${S.error && html`<div class="bg-red-50 border border-red-200 text-red-700 text-sm rounded-lg p-3 flex items-center gap-2"><span>⚠️</span> ${S.error}</div>`}
          <button type="submit" class="btn w-full" disabled=${S.loading}>${S.loading?'Signing in...':'Sign In'}</button>
        </form>
        <button class="btn-outline w-full mt-4 text-sm" onClick=${()=>{S.formSeeded=false;S.showRegister=true;S.error=null;renderApp();}}>Create Free Account</button>
        <div class="mt-6 text-center text-xs text-gray-400"><p>WorkflowSwift v2.0</p></div>
      </div>
    </div>`;
};

const RegisterView = () => {
  // The chosen password lives in the DOM node, never in the shared state object (a password has no
  // business surviving a re-render or a view change). `initPwEl` is re-pointed on every render.
  let initPwEl = null;
  // kanban t_7e48aeb7 — same class, create-only: the draft lives in the SHARED object and is seeded ON
  // OPEN (the "Create Free Account" button clears S.formSeeded), so a renderApp() while the form is on
  // screen cannot reset it to the literals; value=${...} makes the shared state visible.
  const f = viewState('register_form', { name: '', email: '', workspace: '' });
  if (!S.formSeeded) { f.name=''; f.email=''; f.workspace=''; S.signupSent=false; S.signupEmail=''; S.formSeeded = true;
    S.signupToken=null; S.initPwError=null; S.initPwSaved=false; S.initPwBusy=false; }
  // David's signup model (as IncentiveSwift/FunnelSwift ship): NAME + WORKSPACE NAME + EMAIL only.
  // The server mints the login credentials and emails them, so there is NO auto-login — the user
  // confirms their address by signing in with the password we sent (the real two-step check).
  const submit = async (e) => { e.preventDefault(); if(!f.name||!f.workspace||!f.email){S.error='Name, workspace name and work email are required.';renderApp();return;} S.loading=true; S.error=null; renderApp();
    // Capture the answer: the server says whether the login mail actually LEFT. A signup whose
    // mail failed holds an account whose first password is on no inbox, so the next screen must
    // not say "check your email" (parity with the other five fleet apps).
    try { const d = await API.register(f.name, f.email, f.workspace); S.signupMailed = !(d && d.credentials_emailed === false); S.signupSent=true; S.signupEmail=f.email;
      // The token this signup returned is the ONLY credential that may set a password through the
      // failed-mail door below (a sign-in session, an impersonation token and an API key all carry
      // `pwd_minted: false`). Kept on the shared state so the save can use it after a re-render.
      S.signupToken = (d && (d.access_token || d.token)) || null; f.name=''; f.email=''; f.workspace=''; }
    catch(err){ S.error=err.message; } S.loading=false; renderApp(); };
  // THE PASSWORD FIELD IS REAL, NOT A PROMISE (kanban t_9cd40660). `register` mints the first
  // password on the server and emails it; when that send fails the account exists and nobody can
  // sign into it, and /forgot-password.html mails a code through the same broken mailer. This is
  // the one path that survives it: POST /api/v1/auth/initial-password with the token the signup
  // just returned. The server accepts it only while `users.password_undelivered` is set, so the
  // offer is one-shot, and it ends the token when it succeeds. A raw fetch on purpose: the shared
  // API helper treats ANY 401 as a dead session, and a replayed/expired token here must read as a
  // message next to the field, not as a thrown login screen.
  const saveInitialPw = async () => {
    const pw = (initPwEl && initPwEl.value) || '';
    if (pw.length < 8) { S.initPwError='Use at least 8 characters.'; renderApp(); return; }
    if (!S.signupToken) { S.initPwError='This page lost the signup session — sign in with your login details, or use the reset code.'; renderApp(); return; }
    S.initPwBusy=true; S.initPwError=null; renderApp();
    try {
      const r = await fetch('/api/v1/auth/initial-password', { method:'POST',
        headers:{'Content-Type':'application/json','Authorization':'Bearer '+S.signupToken},
        body: JSON.stringify({password: pw}) });
      const d = await r.json().catch(()=>({}));
      if (!r.ok) throw new Error(d.message || d.error || 'That did not save. Please try again.');
      S.initPwSaved=true;
    } catch(err){ S.initPwError=err.message; }
    S.initPwBusy=false; renderApp();
  };
  if (S.signupSent) {
    return html`
    <div class="flex items-center justify-center min-h-screen px-4">
      <div class="card w-full max-w-md text-center">
        <div class="text-4xl mb-3">📧</div>
        <h1 class="text-2xl font-extrabold text-gray-900">${S.signupMailed===false?'Account created':'Check your email'}</h1>
        ${S.signupMailed===false
          ? html`<p class="text-sm text-gray-500 mt-3"><strong>Account created — but we could not send your login details to ${S.signupEmail}.</strong> The password for this account was generated on our side — choose your own below and sign in with it.</p>
        ${S.initPwSaved
          ? html`<p class="text-sm text-green-700 mt-4 font-semibold">Password saved — sign in with the address you just used.</p>`
          : html`<div class="mt-4 text-left">
          <label class="label">Choose your password (at least 8 characters)</label>
          <input type="password" class="input" autocomplete="new-password" ref=${el=>{ initPwEl = el; }} />
          <button type="button" class="btn w-full mt-3" disabled=${S.initPwBusy} onClick=${saveInitialPw}>${S.initPwBusy?'Saving...':'Save my password'}</button>
          ${S.initPwError && html`<p class="text-xs text-red-600 mt-2">${S.initPwError}</p>`}
        </div>`}
        <p class="text-xs text-gray-500 mt-3">A reset code would be emailed by the same mailer that just failed, so it would not arrive either. The field above is the door that works — your account already exists.</p>`
          : html`<p class="text-sm text-gray-500 mt-3">Account created! Check your email — we sent your login details to <strong>${S.signupEmail}</strong>.</p>
        <p class="text-xs text-gray-500 mt-3">Nothing in your inbox after a minute? Check your spam folder, then <a class="underline font-semibold" href="https://app.workflowswift.com/forgot-password.html?email=${encodeURIComponent(S.signupEmail)}">send yourself a reset code</a>.</p>`}
        <button class="btn w-full mt-6" onClick=${()=>{ S.signupSent=false; S.showRegister=false; S.error=null; renderApp(); }}>Go to Sign In</button>
      </div>
    </div>`;
  }
  return html`
    <div class="flex items-center justify-center min-h-screen px-4">
      <div class="card w-full max-w-md">
        <div class="text-center mb-8"><div class="text-4xl mb-3">🚀</div><h1 class="text-2xl font-extrabold text-gray-900">Create your account</h1><p class="text-sm text-gray-500 mt-2">Start automating with WorkflowSwift</p></div>
        <form onSubmit=${submit} class="space-y-5">
          <div><label class="label">Full name</label><input type="text" class="input" value=${f.name} onInput=${e=>f.name=e.target.value} placeholder="Jane Doe" required /></div>
          <div><label class="label">Workspace name</label><input type="text" class="input" value=${f.workspace} onInput=${e=>f.workspace=e.target.value} placeholder="Your company name" required /></div>
          <div><label class="label">Work email</label><input type="email" class="input" value=${f.email} onInput=${e=>f.email=e.target.value} placeholder="you@company.com" required /></div>
          <p class="text-xs text-gray-500">No password to choose — we'll email your login details so you confirm your address by signing in.</p>
          <p class="text-xs text-gray-500">By creating an account you agree to our <a class="underline font-semibold" href="https://workflowswift.com/terms" target="_blank" rel="noopener">Terms of Service</a> and <a class="underline font-semibold" href="https://workflowswift.com/privacy" target="_blank" rel="noopener">Privacy Policy</a>.</p>
          ${S.error && html`<div class="bg-red-50 border border-red-200 text-red-700 text-sm rounded-lg p-3 flex items-center gap-2"><span>⚠️</span> ${S.error}</div>`}
          <button type="submit" class="btn w-full" disabled=${S.loading}>${S.loading?'Creating...':'Create free account'}</button>
        </form>
        <button class="btn-outline w-full mt-4 text-sm" onClick=${()=>{S.showRegister=false;S.error=null;renderApp();}}>Back to Sign In</button>
      </div>
    </div>`;
};

// ---- Industry picker (signup step: industry = category) ----

const normaliseAccountIndustry = () => {
  if (S.accIndustry && Array.isArray(S.accIndustry.industries)) {
    S.accIndustry.industries = S.accIndustry.industries.filter(x => x.is_active !== false);
    const slugs = S.accIndustry.industries.map(x => x.industry_slug || x.slug);
    if (S.accIndustry.primary_industry && slugs.indexOf(S.accIndustry.primary_industry) === -1)
      S.accIndustry.primary_industry = slugs[0] || null;
    if (!S.accIndustry.primary_industry && slugs[0]) S.accIndustry.primary_industry = slugs[0];
  }
  return S.accIndustry;
};
// ONE transient failure of GET /accounts/industry used to strand the whole dashboard on the
// "Pick your industry" picker for the life of the page load (kanban t_800990f8): `accLoaded` was
// set BEFORE the fetch resolved, the catch swallowed the error, and nothing ever asked again — so
// a customer whose industry WAS set was told to choose one, and the shell never even reached the
// /dashboard/widgets request (measured live: 1 of ~13 first loads, no page error, a reload fixed
// it). Now `accLoaded` means "the server ANSWERED", concurrent callers share one in-flight
// request, a failed attempt is retried a bounded 3 times with backoff, and if every attempt fails
// the dashboard SAYS so and offers Try again instead of dead-ending on the picker.

const ACC_RETRY_DELAYS = [0, 400, 1200];

const loadAccountIndustry = (force) => {
  if (force) { S.accIndustry = null; S.accLoaded = false; S.accLoadFailed = false; }
  if (S.accLoaded) return Promise.resolve(S.accIndustry);
  // A failed load is retried only by an explicit Try again (loadAccountIndustry(true)); without
  // this the shell's own render would re-enter the fetch on every frame of a real outage.
  if (S.accLoadFailed) return Promise.resolve(null);
  if (S.accPromise) return S.accPromise;              // one request per page load
  S.accPromise = (async () => {
    for (let i = 0; i < ACC_RETRY_DELAYS.length; i++) {
      if (ACC_RETRY_DELAYS[i]) await new Promise(r => setTimeout(r, ACC_RETRY_DELAYS[i]));
      try {
        S.accIndustry = await API.getAccountIndustry();
        normaliseAccountIndustry();
        S.accLoaded = true; S.accLoadFailed = false;
        return S.accIndustry;
      } catch (e) { /* transient — fall through to the next bounded attempt */ }
    }
    S.accIndustry = null; S.accLoadFailed = true;
    return null;
  })().finally(() => { S.accPromise = null; });
  return S.accPromise;
};
// The visible half of that failure: the customer sees a sentence and a button, not a picker for an
// industry they already have.

const retryAccountIndustry = async () => {
  S.loading = true; S.widgetsSlug = null; renderApp();
  await loadAccountIndustry(true);
  S.loading = false;
  const s = currentIndustrySlug();
  if (s) { S.widgetsSlug = s; loadDashTabs(s); loadWidgets(s); }
  renderApp();
};

const currentIndustrySlug = () => { const a = S.accIndustry; const s = (a && (a.primary_industry || (a.industries&&a.industries[0]&&(a.industries[0].industry_slug||a.industries[0].slug)))); if (s) return s; if (S.viewParams?.industry) return S.viewParams.industry; return null; };

const currentIndustryName = () => { const a=S.accIndustry; const slug=currentIndustrySlug(); if(a&&a.industries){ const it=a.industries.find(x=>x.industry_slug===slug||x.slug===slug||x.id===slug); if(it) return it.industry_name||it.name||slug; } return S.selectedIndustryName||slug; };
// The dashboard header is customer-facing copy: it must never print the database slug or a bare
// "null". `currentIndustrySlug()` is a stored value ("site-flipping") and reads as jargon to the
// person using the app — measured live 2026-10-18 on a fresh signup, whose dashboard said
// "Live KPIs for site-flipping" under a title that correctly said "Site Flipping Dashboard". A
// workspace with NO industry yet had nothing to print at all and rendered "Live KPIs for  —".
// Both helpers below resolve the display NAME first, humanise the slug if no row can name it, and
// fall back to a sentence that says what to do next instead of an empty slot.

const industryDisplayName = () => {
  const a = S.accIndustry;
  const slug = currentIndustrySlug();
  if (a && Array.isArray(a.industries)) {
    const it = a.industries.find(x => x.industry_slug === slug || x.slug === slug || x.id === slug);
    const nm = it && (it.industry_name || it.name);
    if (nm) return nm;
  }
  if (S.selectedIndustryName && S.selectedIndustryName !== slug) return S.selectedIndustryName;
  if (!slug) return '';
  return String(slug).replace(/[-_]+/g, ' ').replace(/\b\w/g, c => c.toUpperCase());
};

const dashTitle = () => { const n = industryDisplayName(); return n ? '\u{1F4CA} ' + n + ' Dashboard' : '\u{1F4CA} Dashboard'; };

const kpiSubtitle = () => { const n = industryDisplayName();
  // A failed industry read renders NO picker (the card below offers Try again instead), so the
  // header must not tell the customer to use one. Measured live 2026-10-22 in Chromium: with the
  // fetch stubbed to 503 the header still read "choose your industry from the picker" while the
  // card said the dashboard could not be loaded.
  if (!n && S.accLoadFailed) return 'Live KPIs \u2014 we could not load this workspace\u2019s settings; use Try again below';
  return n ? 'Live KPIs for ' + n + ' \u2014 updated by your automations'
           : 'Live KPIs \u2014 choose your industry from the picker and this dashboard fills in from your own automations'; };

// ---- Modal helpers ----

const ModalShell = ({title, children, onClose}) => html`
  <div class="modal-bg">
    <div class="modal"><h2 class="text-lg font-bold text-gray-900 mb-4">${title}</h2>${children}<div class="mt-4 flex justify-end gap-2"><button class="btn-outline text-sm" onClick=${onClose}>Close</button></div></div>
  </div>`;

const spinner = () => html`<span class="spinner" role="status" aria-label="Loading"></span>`;


// ===== Dashboard (per-category visual dashboard) =====

const fetchSurfaces = (done) => {
  API.get('/surfaces')
    .then(r => { S.surfaces = (r && r.surfaces) || []; })
    .catch(() => { S.surfaces = []; })
    .then(() => { const q = (S.surfaceCbs || []).concat(done || []); S.surfaceCbs = []; q.forEach(f => f()); });
};

const ensureSurfaces = () => {
  if (S.surfacesTried) return;          // loaded, in flight, or already failed — never re-render
  S.surfacesTried = true;
  fetchSurfaces([() => { if (!S.modal) renderApp(); }]);
};
// Open the create/edit workflow modal. The surface select needs the registry, so wait for it
// (asynchronously) before mounting the form — mounting first and re-rendering later would wipe
// whatever the operator had typed.

const loadSurfacesOnce = (cb) => {
  if (S.surfaces) { if (cb) cb(); return; }
  if (S.surfacesTried) { S.surfaceCbs = (S.surfaceCbs || []).concat(cb || []); return; }
  S.surfacesTried = true;
  fetchSurfaces(cb ? [cb] : []);
};

const SurfaceFilter = ({ value, onChange }) => {
  ensureSurfaces();
  const list = S.surfaces || [];
  if (!list.length) return null;
  return html`<select class="input text-sm" aria-label="Filter by surface" style="max-width:200px" value=${value || ''} onChange=${e => onChange(e.target.value)}>
    <option value="">Surface: All</option>
    ${list.map(s => html`<option key=${s.id} value=${s.id}>Surface: ${s.name}</option>`)}
  </select>`;
};

// ===== Credits =====

const loadPlanCaps = async () => { try { S.planCaps = await API.getPlanCapabilities(); } catch(e){ S.planCaps = null; } renderApp(); };
// GET /auth/me/usage, loaded the same way as the capabilities read above.
