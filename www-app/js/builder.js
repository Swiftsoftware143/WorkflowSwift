"use strict";
// ORDER IS A COST DECISION (kanban t_f16cf7ef): the deterministic step types come first, and the one
// type that spends a paid AI call is offered LAST, in its own "uses your AI key" group, labelled with
// that cost. A tenant reaching for a decision meets Condition before AI Action — the free path is the
// default path, and the AI step names itself as the one that costs money.
const STEP_TYPES = [
  { k:'data-card', label:'Data Card', hint:'Always step 1 — pulls the run\'s data from a named dashboard widget.' },
  { k:'condition', label:'Condition', hint:'Decides with a rule you write — is this tag present, did the amount clear the limit? FREE: makes no AI call, every run.' },
  { k:'notify', label:'Notify', hint:'POSTs the run data to a webhook URL you own.' },
  { k:'delay', label:'Delay / Wait', hint:'Parks the instance until due; the execution worker advances it.' },
  { k:'fork', label:'Fork', hint:'Splits the run into parallel branches.' },
];
// Every type offered here is executable by the engine (src/execution.rs EXECUTABLE_STEP_TYPES,
// pinned by the test `the_console_picker_offers_only_executable_step_types`): a picker entry the
// engine cannot run is a step the tenant builds, deploys and watches silently do nothing. `research`
// was retired for exactly that reason — no path in this app performs a research call.

const STEP_TYPES_EXTRA = [
  { k:'http-request', label:'HTTP Request', hint:'Calls your URL with the method you choose, inside this run. FREE: no AI call.' },
  { k:'action', label:'Action', hint:'The same outbound call, for API actions. FREE: no AI call.' },
  { k:'webhook', label:'Webhook', hint:'POSTs the run to a URL you own. FREE: no AI call.' },
  { k:'manual', label:'Manual / Approval', hint:'Waits for a person to approve or reject. FREE: no AI call.' },
  { k:'render_video', label:'Render Video', hint:'Calls your provider endpoint and logs the result under Renditions. FREE: no AI call.' },
  { k:'render_image', label:'Render Image', hint:'Calls your provider endpoint and logs the result under Renditions. FREE: no AI call.' },
  { k:'render_audio', label:'Render Audio', hint:'Calls your provider endpoint and logs the result under Renditions. FREE: no AI call.' },
  // The ONLY paid step type. Labelled with its cost here because this list is what the tenant picks
  // from: an AI Action sends a prompt to the provider key they connected, and that provider bills
  // them for the call (BYOK — no credit markup from us). src/ai_llm.rs is the call it makes.
  { k:'ai-action', label:'AI Action — paid AI call (your key)', hint:'One billable call on the provider key you connect under Provider Keys, at that provider\'s own price — no credit markup. Use it only where judgement is needed (tone, intent, a drafted reply); if a rule can decide it, use Condition instead.' },
];

const ALL_STEP_TYPES = STEP_TYPES.concat(STEP_TYPES_EXTRA);

const stepTypeLabel = (k) => ((ALL_STEP_TYPES.filter(t => t.k === k)[0]) || {}).label || k;

const stepTypeHint = (k) => ((ALL_STEP_TYPES.filter(t => t.k === k)[0]) || {}).hint || '';

const cfgOf = (s) => (s && s.config && typeof s.config === 'object') ? s.config : {};

const stepSummary = (s) => { const c = cfgOf(s);
  return c.widget_name || c.prompt || c.url || c.query || c.recipient || c.destination || c.endpoint
    || (c.duration_seconds ? (c.duration_seconds + 's') : '')
    || (Array.isArray(c.branches) ? (c.branches.length + ' branch(es)') : '') || '—'; };

const loadSteps = async (wfId) => { S.loading = true; renderApp();
  try { const r = await API.getSteps(wfId); S.steps = r.steps || []; }
  catch(e){ toast(e.message,'err'); S.steps = []; }
  S.stepsWf = wfId; S.loading = false; renderApp(); };
// The Data Card selector must offer real dashboard widgets BY NAME (contract §E), so it reads the
// same endpoint the dashboard renders from, and keeps both halves of the config (name + metric_key).

const loadWidgetCatalog = async () => { if (S.widgetCat) return;
  try { const r = await API.getDashboardWidgets(currentIndustrySlug());
    S.widgetCat = (r.widgets || []).map(w => ({ id: w.id, title: w.title || w.name || '', metric_key: ((w.config || {}).metric_key || '') })); }
  catch(e){ S.widgetCat = []; } renderApp(); };
// Notify's two vocabularies, fetched before its form is drawn (kanban t_d3ff37ef): the channels
// this install can REALLY deliver on (so nothing undeliverable is ever offered) and the account's
// own people (the only destinations a step may name). Cached per session.

const loadNotifyMeta = async () => {
  if (!S.notifyChannels) { try { S.notifyChannels = await API.notifyChannels(); } catch(e){ S.notifyChannels = { channels:['webhook'], scopes:['all_users','billing_contact','user'] }; } }
  if (!S.notifyRecipients) { try { const r = await API.notifyRecipients(); S.notifyRecipients = r.recipients || []; } catch(e){ S.notifyRecipients = []; } }
};

// Which providers a step type may resolve to — asked of the server (GET /integrations/resolve) so
// the Provider picker offers the same vocabulary the write path accepts (kanban t_dc2421bc).
const loadStepResolve = async (stepType, provider) => {
  const key = stepType + '|' + (provider || '');
  if (S.stepResolveKey === key || S.stepResolveBusy === key) return;
  S.stepResolveBusy = key;
  try { const r = await API.resolveStepProvider(stepType, provider || ''); S.stepResolve = (r && r.resolution) ? r.resolution : r; }
  catch(e){ S.stepResolve = null; }
  S.stepResolveKey = key; S.stepResolveBusy = null; renderApp();
};

const openStepModal = (wfId, step) => { loadWidgetCatalog(); loadNotifyMeta(); S.stepValidation = null;
  const c = cfgOf(step);
  // FREE PATH FIRST, LITERALLY (kanban t_f16cf7ef): the first step must be a Data Card, but an
  // appended step defaults to Condition — the free decision — instead of the paid AI Action. The
  // tenant can still pick anything from the list; the default is the one that costs nothing.
  const defaultType = (S.stepsWf === wfId && (S.steps || []).length) ? 'condition' : 'data-card';
  const base = { wfId, id: step ? step.id : null, type: step ? step.step_type : defaultType, name: '', desc: '', widget_name: '', metric_key: '',
    prompt: '', url: '', method: 'GET', destination: 'csv', channel: 'webhook', recipient: '',
    recipient_scope: 'all_users', recipient_user_id: '', message: '', subject: '',
    duration_seconds: 60, branches: '', query: '', provider: '', endpoint: '' };
  S.stepDraft = step ? Object.assign(base, { name: step.name || '', desc: step.description || '',
    widget_name: c.widget_name || '', metric_key: c.metric_key || '', prompt: c.prompt || '', url: c.url || '',
    method: c.method || 'GET', destination: c.destination || 'csv', channel: c.channel || 'webhook',
    recipient: c.recipient || '', recipient_scope: c.recipient_scope || 'all_users',
    recipient_user_id: c.recipient_user_id || '', message: c.message || '', subject: c.subject || '',
    duration_seconds: c.duration_seconds || (c.duration_ms ? Math.round(c.duration_ms / 1000) : 60),
    branches: Array.isArray(c.branches) ? c.branches.map(b => typeof b === 'string' ? b : ((b && b.name) || '')).join('\n') : '',
    query: c.query || '', provider: c.provider || '', endpoint: c.endpoint || '' }) : base;
  S.modal = 'step'; renderApp(); };
// The config keys below are the ones the execution engine actually reads (src/execution.rs):
// data-card reads widget_name + metric_key, export reads format + targets, delay reads
// duration_seconds, fork reads branches, notify reads channel + recipient.

const draftConfig = (d) => { switch (d.type) {
  case 'data-card': return { widget_name: d.widget_name, metric_key: d.metric_key };
  // `provider` is REQUIRED by the write path and read by the engine (src/execution.rs -> src/ai_llm.rs):
  // the step names the provider whose key it uses, and only the four this app can call are accepted.
  case 'ai-action': return { prompt: d.prompt, provider: d.provider };
  case 'export': return { destination: d.destination, format: 'csv', targets: [d.destination] };
  // A Notify step's config is CHANNEL-SHAPED (kanban t_d3ff37ef). `webhook` posts `{message, data}`
  // to a URL the tenant owns, so it carries `recipient`. `email` and `sms` reach the account's OWN
  // people only, so they carry `recipient_scope` (all account users | billing contact | one named
  // account user) and NEVER a free-text address: the API refuses one, and the app resolves the
  // destination itself from the account.
  case 'notify': {
    const ch = d.channel || 'webhook';
    if (ch === 'webhook') return { channel: 'webhook', recipient: d.recipient, message: d.message };
    const cfg = { channel: ch, recipient_scope: d.recipient_scope || 'all_users' };
    if (cfg.recipient_scope === 'user') cfg.recipient_user_id = d.recipient_user_id || '';
    if (d.message) cfg.message = d.message;
    if (ch === 'email' && d.subject) cfg.subject = d.subject;
    return cfg;
  }
  // duration_ms is the key BOTH the executor (delay_duration_ms) and validate-steps read — validate
  // only looks at duration_ms, so writing duration_seconds alone made a correct delay step report
  // "Delay duration is 0ms". Both keys are written so the edit form round-trips in seconds.
  case 'delay': case 'wait': return { duration_ms: (Number(d.duration_seconds) || 0) * 1000, duration_seconds: Number(d.duration_seconds) || 0 };
  case 'fork': return { branches: String(d.branches || '').split('\n').map(s => s.trim()).filter(Boolean).map(n => ({ name: n })) };
  case 'http-request': case 'action': return { url: d.url, method: String(d.method || 'GET').toUpperCase() };
  case 'webhook': return { url: d.url };
  case 'render_video': case 'render_image': case 'render_audio': case 'render_media':
    return { provider: d.provider, endpoint: d.endpoint };
  default: return {};
} };

const StepModal = () => {
  const d = S.stepDraft;
  if (!d) return null;
  const set = (k, v) => { d[k] = v; renderApp(); };
  const editing = !!d.id;
  const field = (label, key, placeholder) => html`<div class="mb-4"><label class="label">${label}</label>
    <input class="input" aria-label=${label} value=${d[key]} placeholder=${placeholder || ''} onInput=${e=>set(key, e.target.value)} /></div>`;
  const area = (label, key, placeholder) => html`<div class="mb-4"><label class="label">${label}</label>
    <textarea class="input" aria-label=${label} rows="3" value=${d[key]} placeholder=${placeholder || ''} onInput=${e=>set(key, e.target.value)}></textarea></div>`;
  const save = async () => {
    if (!d.name) return toast('Step name is required', 'err');
    const body = { step_type: d.type, name: d.name, description: d.desc || null, config: draftConfig(d) };
    S.loading = true; renderApp();
    try {
      if (editing) await API.updateStep(d.wfId, d.id, body); else await API.addStep(d.wfId, body);
      toast(editing ? 'Step saved' : 'Step added');
      S.modal = null; S.stepsWf = null; loadSteps(d.wfId);
    } catch(e){ toast(e.message, 'err'); } S.loading = false; renderApp();
  };
  const widgetField = html`<div class="mb-4"><label class="label">Data Card — dashboard widget (by name)</label>
    <select class="input" aria-label="Widget metric" value=${d.metric_key} onChange=${e => { const w = (S.widgetCat || []).filter(x => x.metric_key === e.target.value)[0];
      d.metric_key = e.target.value; d.widget_name = w ? w.title : ''; renderApp(); }}>
      <option value="">Select a widget…</option>
      ${(S.widgetCat || []).map(w => html`<option key=${w.id} value=${w.metric_key}>${w.title}${w.metric_key ? ' — ' + w.metric_key : ' (no metric key)'}</option>`)}
    </select>
    ${(S.widgetCat || []).length === 0
      ? html`<div class="text-xs text-gray-500 mt-1">No widgets on this dashboard yet — add one under Dashboard, then reopen this dialog.</div>`
      : html`<div class="text-xs text-gray-500 mt-1">Picked: <strong>${d.widget_name || '—'}</strong> · metric_key: ${d.metric_key || '—'}</div>`}
  </div>`;
  const cfgFields = () => {
    switch (d.type) {
      case 'data-card': return widgetField;
      // AI Action runs in this app's engine on the key you connected under Provider Keys
      // (src/execution.rs -> src/ai_llm.rs). The field set is exactly what the destination needs:
      // the prompt, and WHICH provider's key to use. No gateway URL — that was the old, dead
      // OpenClaw fallback (`http://localhost:18792`, nothing inside n8n).
      case 'ai-action': {
        if (!S.providerKeys && !S.loading) loadProviderKeys();
        const connected = connectedProviderSet();
        const picked = d.provider || '';
        loadStepResolve('ai-action', picked);
        const rp = (S.stepResolve && S.stepResolveKey === ('ai-action|' + picked)) ? S.stepResolve : null;
        const avail = (rp && Array.isArray(rp.available_providers) && rp.available_providers.length) ? rp.available_providers : AI_PROVIDER_SLOTS.map(p => p[0]);
        const provLabel = (k) => ((AI_PROVIDER_SLOTS.filter(p => p[0] === k)[0] || [])[1]) || k;
        return html`
          ${area('Prompt', 'prompt', 'Summarise the incoming lead and draft a reply')}
          <div class="mb-4"><label class="label">Provider</label>
            <select class="input" aria-label="Provider" value=${picked} onChange=${e=>set('provider', e.target.value)}>
              <option value="">Select the provider whose key this step uses…</option>
              ${avail.map(k => html`<option key=${k} value=${k}>${provLabel(k)}${connected.has(k) ? ' — key connected' : ' — no key yet'}</option>`)}
            </select>
            ${!picked
              ? html`<div class="text-xs text-gray-500 mt-1">This step must name a provider — the run is refused without one.</div>`
              : (connected.has(picked)
                ? html`<div class="text-xs text-gray-500 mt-1">Runs on <strong>your ${picked}</strong> key — 0 credits. If it fails, the run shows the provider's own error and status code.</div>`
                : html`<div class="text-xs text-gray-500 mt-1">No <strong>${picked}</strong> key connected yet — the step will be skipped (with that reason in the run) until you add one under Provider Keys.</div>`)}
            ${rp && rp.message ? html`<div class="text-xs text-gray-500 mt-1">${rp.message}</div>` : null}
          </div>`;
      }
      // Export is RETIRED (kanban t_02519738). It used to offer CSV / Resend / SendGrid / CoreSwift
      // CRM, and the engine POSTed every run to a platform webhook that is not registered, then
      // recorded the step as completed having exported nothing. No exporter exists to point it at,
      // so the step type is refused by the API; this branch only exists so an old row opened in the
      // Builder explains itself instead of silently showing an empty form.
      case 'export': return html`<div class="mb-4"><label class="label">Exported</label>
        <div class="text-xs text-gray-500">This Export step is retired — the app has no exporter (CSV
        has no download surface, Resend/SendGrid hold no credential here, CoreSwift CRM is an inbound
        lead push), so it exported nothing. Delete it, or use an HTTP Request step to POST the run to
        your own endpoint.</div></div>`;
      // The Channel list is EXACTLY what this install can deliver on (kanban t_d3ff37ef): the API's
      // `/notify/channels` reports the configured set, so `email`/`sms` appear only once a sender
      // exists under Admin > Settings. Choosing one replaces the free-text Recipient box with a
      // picker limited to the account's OWN people — the platform is never an open outbound relay,
      // and the API refuses a step that names an outside address.
      case 'notify': {
        const channels = (S.notifyChannels && S.notifyChannels.channels) || ['webhook'];
        const scopes = (S.notifyChannels && S.notifyChannels.scopes) || ['all_users', 'billing_contact', 'user'];
        const people = S.notifyRecipients || [];
        const scopeLabel = { all_users:'All account users', billing_contact:'Billing contact', user:'One named account user' };
        const chanLabel = { webhook:'Webhook', email:'Email', sms:'SMS' };
        return html`
          <div class="mb-4"><label class="label">Channel</label>
            <select class="input" aria-label="Notification channel" value=${d.channel} onChange=${e=>set('channel', e.target.value)}>
              ${channels.map(c => html`<option key=${c} value=${c}>${chanLabel[c] || c}</option>`)}
            </select>
            ${channels.length <= 1
              ? html`<div class="text-xs text-gray-500 mt-1">Only Webhook is available — configure a mail or SMS provider under Admin > Settings to offer those channels.</div>`
              : null}
          </div>
          ${d.channel === 'webhook'
            ? html`${field('Webhook URL', 'recipient', 'https://hooks.example.com/incoming')}
                ${area('Message (optional)', 'message', 'The workflow ran')}`
            : html`
              <div class="mb-4"><label class="label">Recipient</label>
                <select class="input" aria-label="Recipient scope" value=${d.recipient_scope} onChange=${e=>set('recipient_scope', e.target.value)}>
                  ${scopes.map(s => html`<option key=${s} value=${s}>${scopeLabel[s] || s}</option>`)}
                </select>
                <div class="text-xs text-gray-500 mt-1">${d.channel === 'sms' ? 'A text' : 'A message'} may only reach your account's own people — never an address typed here.</div>
              </div>
              ${d.recipient_scope === 'user' ? html`<div class="mb-4"><label class="label">Account user</label>
                <select class="input" aria-label="Notification recipient" value=${d.recipient_user_id} onChange=${e=>set('recipient_user_id', e.target.value)}>
                  <option value="">Select a person…</option>
                  ${people.map(p => html`<option key=${p.user_id} value=${p.user_id}>${p.name || p.email}${p.billing_contact ? ' — billing contact' : ''}${d.channel === 'sms' && !p.has_phone ? ' (no phone)' : ''}</option>`)}
                </select>
                ${people.length === 0 ? html`<div class="text-xs text-gray-500 mt-1">No people on this account yet.</div>` : null}
                ${d.channel === 'sms' ? html`<div class="text-xs text-gray-500 mt-1">A person with no phone on file cannot be texted — add one to their user record first.</div>` : null}
              </div>` : null}
              ${d.channel === 'email' ? field('Subject', 'subject', 'WorkflowSwift notification') : null}
              ${area('Message', 'message', 'The workflow ran')}
            `}
        `;
      }
      case 'delay': case 'wait': return html`<div class="mb-4"><label class="label">Wait (seconds)</label>
        <input class="input" aria-label="Wait in seconds" type="number" min="1" value=${d.duration_seconds} onInput=${e=>set('duration_seconds', e.target.value)} />
        <div class="text-xs text-gray-500 mt-1">The instance parks here and the execution worker advances it when due.</div></div>`;
      case 'fork': return area('Branches (one per line)', 'branches', 'branch-a\nbranch-b');
      case 'http-request': case 'action': return html`<div class="mb-4"><label class="label">Method</label>
        <select class="input" aria-label="HTTP method" value=${d.method} onChange=${e=>set('method', e.target.value)}>
          <option>GET</option><option>POST</option><option>PUT</option><option>PATCH</option><option>DELETE</option>
        </select></div>${field('URL', 'url', 'https://api.example.com/lead')}`;
      case 'webhook': return field('Webhook URL', 'url', 'https://hooks.example.com/incoming');
      case 'render_video': case 'render_image': case 'render_audio': case 'render_media':
        return html`${field('Provider', 'provider', 'heygen')}${field('Endpoint', 'endpoint', 'https://api.provider.com/render')}
          <div class="text-xs text-gray-500 mb-2">A render step's output is logged as a rendition and shows up under Renditions.</div>`;
      default: return html`<div class="text-xs text-gray-500 mb-2">This step type takes no extra configuration here.</div>`;
    }
  };
  return html`<${ModalShell} title=${editing ? 'Edit Step' : 'Add Step'} onClose=${()=>{S.modal=null;renderApp();}}>
    <div class="mb-4"><label class="label">Step type${editing ? ' (locked after creation)' : ''}</label>
      ${editing ? html`<div class="input" style="background:var(--surface-ref)"><strong>${stepTypeLabel(d.type)}</strong> <span class="text-xs text-gray-500">${d.type}</span></div>`
        : html`<select class="input" aria-label="Step type" value=${d.type} onChange=${e=>set('type', e.target.value)}>
            <optgroup label="Deterministic — free (no AI call)">${STEP_TYPES.concat(STEP_TYPES_EXTRA).filter(t => !stepUsesAi(t.k)).map(t => html`<option key=${t.k} value=${t.k}>${t.label}</option>`)}</optgroup>
            <optgroup label="Uses your AI key — one paid AI call">${STEP_TYPES.concat(STEP_TYPES_EXTRA).filter(t => stepUsesAi(t.k)).map(t => html`<option key=${t.k} value=${t.k}>${t.label}</option>`)}</optgroup>
          </select>`}
      ${stepTypeHint(d.type) ? html`<div class="text-xs text-gray-500 mt-1">${stepTypeHint(d.type)}</div>` : null}
    </div>
    <${StepCostNotice} stepType=${d.type} />
    ${field('Name', 'name', 'Fetch leads')}
    ${field('Description', 'desc', 'What this step does')}
    ${cfgFields()}
    <button class="btn w-full" onClick=${save} disabled=${S.loading}>${S.loading ? spinner() : (editing ? 'Save Step' : 'Add Step')}</button>
  <//>`;
};

const BuilderView = () => {
  const wfId = S.viewParams && S.viewParams.id;
  if (!S.workflows && !S.loading) loadWorkflows();
  if (!wfId) return html`
    <div>
      <header class="mb-5"><h1 class="text-xl font-extrabold text-gray-900">Workflow Builder</h1>
        <p class="text-sm text-gray-500 mt-1">Pick a workflow to configure its steps.</p></header>
      ${(S.workflows || []).length === 0
        ? html`<div class="empty">No workflows yet. Create one under Workflows, then configure its steps here.</div>`
        : html`<div class="card" style="padding:0;overflow:auto"><table class="table"><thead><tr><th>Name</th><th>Status</th><th>Steps</th><th></th></tr></thead><tbody>
            ${(S.workflows || []).map(w => html`<tr key=${w.id}><td class="font-semibold">${w.name}</td>
              <td>${statusBadge(w.is_active ? 'active' : 'deleted')}</td><td>${w.step_count != null ? w.step_count : '—'}</td>
              <td class="text-right"><button class="btn text-xs" onClick=${()=>setView('builder', { id: w.id })}>Configure steps</button></td></tr>`)}
          </tbody></table></div>`}
    </div>`;
  if (S.stepsWf !== wfId && !S.loading) loadSteps(wfId);
  const steps = (S.stepsWf === wfId) ? (S.steps || []) : [];
  const wf = (S.workflows || []).filter(w => w.id === wfId)[0];
  const v = S.stepValidation;
  const move = async (i, dir) => { const ids = steps.map(s => s.id); const j = i + dir;
    if (j < 0 || j >= ids.length) return; const nx = ids.slice(); const t = nx[i]; nx[i] = nx[j]; nx[j] = t;
    S.loading = true; renderApp();
    try { await API.reorderSteps(wfId, nx); toast('Step order saved'); S.stepsWf = null; loadSteps(wfId); }
    catch(e){ toast(e.message, 'err'); } S.loading = false; renderApp(); };
  const validate = async () => { S.loading = true; renderApp();
    try { S.stepValidation = await API.validateSteps(steps.map(s => ({ step_type: s.step_type, name: s.name, description: s.description, config: cfgOf(s) }))); }
    catch(e){ S.stepValidation = { valid: false, errors: [e.message], warnings: [] }; }
    S.loading = false; renderApp(); };
  const del = async (sid, nm) => { if (!confirm('Delete step "' + nm + '"?')) return;
    S.loading = true; renderApp();
    try { await API.deleteStep(wfId, sid); toast('Step deleted'); S.stepsWf = null; loadSteps(wfId); }
    catch(e){ toast(e.message, 'err'); } S.loading = false; renderApp(); };
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Workflow Builder</h1>
          <p class="text-sm text-gray-500 mt-1">${wf ? wf.name : (wfId || 'Workflow')} · ${steps.length} step(s)</p></div>
        <div class="flex gap-2 items-center">
          <button class="btn-outline text-sm" onClick=${()=>{S.stepsWf=null;loadSteps(wfId);}} disabled=${S.loading}>Refresh</button>
          <button class="btn-outline text-sm" onClick=${validate} disabled=${S.loading || !steps.length}>Validate</button>
          <button class="btn text-sm" onClick=${()=>openStepModal(wfId, null)}>+ Add Step</button>
          <button class="btn-outline text-sm" onClick=${()=>setView('workflows')}>Back</button>
        </div>
      </header>
      <${BuilderCostHelp} />
      <${BuilderCostEstimate} steps=${steps} />
      ${v ? html`<div class="card mb-4" style="border-left:4px solid ${v.valid ? '#10b981' : '#ef4444'}">
        <div class="font-semibold mb-1">${v.valid ? '✓ Validation passed' : '✗ Validation failed'}</div>
        ${(v.errors || []).map((e, i) => html`<div class="text-sm text-red-600" key=${'e' + i}>• ${e}</div>`)}
        ${(v.warnings || []).map((w, i) => html`<div class="text-sm text-gray-600" key=${'w' + i}>⚠ ${w}</div>`)}
        ${!(v.errors || []).length && !(v.warnings || []).length ? html`<div class="text-sm text-gray-500">No errors or warnings.</div>` : null}
      </div>` : null}
      ${steps.length === 0 ? html`<div class="empty">No steps yet. Step 1 must be a Data Card — it is what pulls the run's data.</div>` : html`
      <div class="card" style="padding:0;overflow:auto"><table class="table"><thead><tr><th>#</th><th>Type</th><th>Name</th><th>Cost</th><th>Config</th><th></th></tr></thead><tbody>
        ${steps.map((s, i) => html`<tr key=${s.id}>
          <td class="font-semibold">${i + 1}</td>
          <td><span class="text-xs">${stepTypeLabel(s.step_type)}</span></td>
          <td class="font-semibold">${s.name}</td>
          <td><${StepCostChip} stepType=${s.step_type} /></td>
          <td class="text-xs text-gray-600" style="max-width:320px;overflow:hidden;text-overflow:ellipsis">${stepSummary(s)}</td>
          <td class="text-right whitespace-nowrap">
            <button class="btn-outline text-xs" onClick=${()=>move(i, -1)} disabled=${i === 0} title="Move up">↑</button>
            <button class="btn-outline text-xs" onClick=${()=>move(i, 1)} disabled=${i === steps.length - 1} title="Move down">↓</button>
            <button class="btn-outline text-xs" onClick=${()=>openStepModal(wfId, s)}>Edit</button>
            <button class="btn-red text-xs" onClick=${()=>del(s.id, s.name)}>Del</button>
          </td></tr>`)}
      </tbody></table></div>`}
    </div>`;
};

// ===== Renditions (kanban t_ef3b13f4) =====
// GET /renditions/summary, GET /renditions/workflow/{id} and POST /renditions/stitch were served
// with no caller in any shipped surface. A render step's output is logged into account_renditions
// (the app's own n8n converter emits that callback), so without this view a render step produced
// something the product could never show.
// GET /renditions has NO default status filter, so it returns soft-deleted rows too (DELETE sets
// status='expired'). The summary counters only count status='active', so the gallery beside them
// listed rows the counters denied — the endpoint's own `status` param is used instead.

MODALS.step = StepModal;
