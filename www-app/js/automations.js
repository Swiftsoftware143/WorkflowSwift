"use strict";
// ── Automations — the operator-agent run cards (kanban t_1a57e128) ──────────────────────────────
// One card per automation: name, schedule, next run, last run + outcome, a 24h run count, a
// "Start now" button and (opened) the run history. Start now calls POST /automations/{id}/run,
// writes an `automation_runs` row, fires the agent's n8n webhook, and the card repaints in place —
// never a whole-app reload.
const AutomationsView = () => {
  if (!S.automations && !S.loading) loadAutomations();
  const list = S.automations || [];
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div>
          <h1 class="text-xl font-extrabold text-gray-900">Automations</h1>
          <p class="text-sm text-gray-500 mt-1">Your operator agents — what each one did last, when it runs next, and a Start now to fire it.</p>
        </div>
        <button class="btn-outline text-sm" onClick=${loadAutomations} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button>
      </header>
      ${list.length === 0 ? html`<div class="empty">No automations yet. An automation appears here once it has a schedule and a trigger.</div>` : html`
      <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
        ${list.map(a => automationCard(a))}
      </div>`}
    </div>`;
};

const agentTitle = (name) => {
  const slug = String(name || '').replace(/^agent:/, '');
  if (!slug) return name || 'Automation';
  return slug.charAt(0).toUpperCase() + slug.slice(1) + ' agent';
};

const automationCard = (a) => {
  const runs = a.runs || { last_24h: 0, success: 0, failed: 0, running: 0 };
  const open = S.openAuto === a.id;
  return html`
    <div class="card">
      <header class="flex items-start justify-between gap-3 mb-3">
        <div>
          <h2 class="font-bold text-gray-900">${agentTitle(a.name)}</h2>
          <p class="text-xs text-gray-400 font-mono">${a.name}</p>
        </div>
        ${statusBadge(a.is_active ? 'active' : 'paused')}
      </header>
      ${a.description ? html`<p class="text-sm text-gray-500 mb-3">${a.description}</p>` : null}
      <dl class="text-sm mb-3 space-y-1">
        <div class="flex justify-between gap-2"><dt class="text-gray-500">Schedule</dt><dd class="font-medium">${a.schedule || (a.trigger_config && a.trigger_config.cron) || '—'}</dd></div>
        <div class="flex justify-between gap-2"><dt class="text-gray-500">Next run</dt><dd class="font-medium">${fmtDate(a.next_run)}</dd></div>
        <div class="flex justify-between gap-2 items-start"><dt class="text-gray-500">Last run</dt><dd class="text-right">${lastRunLine(a)}</dd></div>
        <div class="flex justify-between gap-2"><dt class="text-gray-500">Last 24h</dt><dd class="font-medium">${runs.last_24h} runs · ${runs.success} ok · ${runs.failed} failed${runs.running ? ` · ${runs.running} running` : ''}</dd></div>
      </dl>
      <footer class="flex gap-2 pt-2 border-t border-gray-100">
        <button class="btn-green text-sm" onClick=${()=>startNow(a.id)} disabled=${S.runBusy === a.id}>
          ${S.runBusy === a.id ? spinner() : 'Start now'}
        </button>
        <button class="btn-outline text-sm" onClick=${()=>toggleHistory(a.id)}>${open ? 'Hide history' : 'History'}</button>
      </footer>
      ${open ? historyPanel(a.id) : null}
    </div>`;
};

const lastRunLine = (a) => {
  const lr = a.last_run;
  if (!lr || !lr.status) return html`<span class="text-gray-400">No runs yet</span>`;
  const cls = lr.status === 'success' ? 'b-green' : lr.status === 'failed' ? 'b-red' : 'b-blue';
  const detail = lr.status === 'failed' ? (lr.error || '') : (lr.result || '');
  return html`
    <div>
      <span class="badge ${cls}">${lr.status}</span>
      <div class="text-xs text-gray-500 mt-1">${fmtDate(lr.at)}${lr.duration_ms != null ? ` · ${Math.max(0, Math.round(lr.duration_ms/1000))}s` : ''}</div>
      ${detail ? html`<div class="text-xs text-gray-500 mt-1 max-w-xs break-words">${detail}</div>` : null}
    </div>`;
};

const historyPanel = (id) => {
  const st = (S.autoRuns && S.autoRuns[id]) || { loading: false, runs: [] };
  if (st.loading) return html`<div class="mt-3 text-sm text-gray-400">${spinner()} Loading runs…</div>`;
  if (st.err) return html`<div class="mt-3 text-sm text-red-500">${st.err}</div>`;
  const runs = st.runs || [];
  if (runs.length === 0) return html`<div class="mt-3 text-sm text-gray-400">No runs recorded yet. Press Start now.</div>`;
  return html`
    <div class="mt-3 border-t border-gray-100 pt-2">
      <table class="table text-xs"><thead><tr><th>Started</th><th>Status</th><th>Result</th></tr></thead><tbody>
        ${runs.map(r => {
          const cls = r.status === 'success' ? 'b-green' : r.status === 'failed' ? 'b-red' : 'b-blue';
          const detail = r.status === 'failed' ? (r.error || '') : (r.result || '');
          return html`<tr><td class="whitespace-nowrap">${fmtDate(r.started_at || r.created_at)}</td><td><span class="badge ${cls}">${r.status}</span></td><td class="text-gray-600 max-w-xs break-words">${detail || '—'}</td></tr>`;
        })}
      </tbody></table>
    </div>`;
};

const loadAutomations = async () => { if(S.loading)return; S.loading=true; renderApp(); try { S.automations = (await API.get('/automations')).automations || []; } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };

const toggleHistory = async (id) => {
  if (S.openAuto === id) { S.openAuto = null; renderApp(); return; }
  S.openAuto = id;
  S.autoRuns = S.autoRuns || {};
  S.autoRuns[id] = { loading: true, runs: [] };
  renderApp();
  try {
    const r = await API.get('/automations/'+id+'/runs');
    S.autoRuns[id] = { loading: false, runs: (r.runs || []) };
  } catch(e) { S.autoRuns[id] = { loading: false, runs: [], err: e.message }; }
  renderApp();
};

const startNow = async (id) => {
  if (S.runBusy) return;
  S.runBusy = id; renderApp();
  try {
    const r = await API.post('/automations/'+id+'/run', {});
    toast(r && r.webhook_fired ? 'Run started' : 'Run recorded');
    // Poll the run until the n8n callback settles it, then repaint the card in place.
    if (r && r.run_id) await pollRun(id, r.run_id);
  } catch(e){ toast(e.message,'err'); }
  S.runBusy = null;
  await loadAutomations();
  renderApp();
};

const pollRun = async (id, runId) => {
  for (let i = 0; i < 15; i++) {
    await new Promise(res => setTimeout(res, 2000));
    try {
      const res = await API.get('/automations/'+id+'/runs');
      const run = (res.runs || []).find(x => x.id === runId);
      if (run && (run.status === 'success' || run.status === 'failed')) {
        toast(run.status === 'success' ? 'Run finished' : 'Run failed', run.status === 'success' ? 'ok' : 'err');
        return;
      }
    } catch(e) { /* keep polling */ }
  }
};

const runAuto = (id) => startNow(id);


// ===== Prospecting (search + results + saved searches) =====
// kanban t_55404649: the saved-search routes (GET/POST /dashboard/prospecting, DELETE
// /dashboard/prospecting/{id}) were served with NO console caller, while this screen's own guide
// promises "Save the results". The list below is the read half; the `prospect` modal is the write
// half — it was an opener with no renderer before this change.
Object.assign(S, { prospectSearches:null, prospectListBusy:false, prospectListErr:'' });
