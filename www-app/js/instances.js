"use strict";
const InstancesView = () => {
  if (!S.instances && !S.loading) loadInstances();
  const list = S.instances || [];
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Instances</h1><p class="text-sm text-gray-500 mt-1">Running and historical workflow instances</p></div>
        <div class="flex gap-2">
          <button class="btn-outline text-sm" onClick=${exportRuns} title="Download every run this workspace has had as a spreadsheet">Export CSV</button>
          <button class="btn-outline text-sm" onClick=${loadInstances} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button>
        </div>
      </header>
      ${list.length === 0 ? html`<div class="empty">No instances yet. Every workflow run is recorded here — run a workflow from Workflows, then press Refresh.</div>` : html`
      <div class="card" style="padding:0;overflow:auto"><table class="table"><thead><tr><th>Name</th><th>Status</th><th>Step</th><th>Started</th><th>Completed</th><th></th></tr></thead><tbody>
        ${list.map(i => html`<tr key=${i.id}><td class="font-semibold">${i.name}</td><td>${statusBadge(i.status)}</td><td>${i.current_step_order ?? '—'}</td><td>${fmtDate(i.started_at)}</td><td>${fmtDate(i.completed_at)}</td><td class="text-right whitespace-nowrap"><button class="btn-outline text-xs" onClick=${()=>openLogs(i.id)}>Logs</button></td></tr>`)}
      </tbody></table></div>`}
    </div>`;
};

const loadInstances = async () => { if(S.loading)return; S.loading=true; renderApp(); try { S.instances = (await API.get('/instances')).instances || []; } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };
// No row-level "Advance" control here (kanban t_afccb1a8). The row's only action is "Logs": the run history it opens carries the real settle controls (Approve / Reject / Run now), one per
// waiting step, wired to POST /instances/{id}/steps/{step_id}/decision. A row button can neither say
// which step to settle nor reach the engine, and the one that used to be here answered 400 on every
// click and advanced nothing even when the body parsed — so it is removed rather than repaired.

// Run history for one instance: GET /instances/{id}/logs (workflow_execution_logs).
// One row per step attempt, written by the execution engine — this is the surface
// that makes the log table readable instead of write-only.

const LogsModal = () => {
  const inst = (S.instances || []).find(x => x.id === S.logsInstanceId);
  const logs = S.instanceLogs;
  return html`<${ModalShell} title=${inst ? 'Run history — ' + inst.name : 'Run history'} onClose=${closeModal}>
    ${inst ? html`<p class="text-sm text-gray-500 mb-3">Instance status: <b>${inst.status}</b>${inst.completed_at ? ' · finished ' + fmtDate(inst.completed_at) : ' · not finished'}</p>` : null}
    ${inst && inst.status === 'pending' ? html`<p class="text-xs text-gray-500 mb-3">A <b>delay</b> step advances by itself once its due time passes (background worker). A <b>manual</b> step waits for a decision — Approve or Reject below.</p>` : null}
    ${logs ? html`<${RunCostPanel} logs=${logs} />` : null}
    ${logs === null ? html`<p class="text-sm text-gray-500">Loading…</p>`
      : logs.length === 0 ? html`<p class="text-sm text-gray-500">No log rows for this instance. Runs before execution logging was added have none.</p>`
      : html`<table class="table"><thead><tr><th>#</th><th>Step</th><th>Status</th><th>ms</th><th></th></tr></thead><tbody>
        ${logs.map(l => html`<tr key=${l.id}><td>${(l.sort_order ?? 0) + 1}</td><td>${l.step_name}<div class="text-xs text-gray-400">${l.step_type} <${StepCostChip} stepType=${l.step_type} />${stepUsesAi(l.step_type) && aiTokensIn(l) != null ? html`<span class="text-xs text-gray-500"> · ${fmtTokenCount(aiTokensIn(l))} tokens</span>` : null}</div>${logResult(l) ? html`<div class="text-xs text-gray-500" style="margin-top:2px;max-width:56ch;word-break:break-word"><span class="font-medium">Result:</span> ${logResult(l)}</div>` : null}${l.error_message ? html`<div class="text-xs text-red-600">${l.error_message}</div>` : null}${l.due_date ? html`<div class="text-xs text-gray-400">due ${fmtDate(l.due_date)}</div>` : null}</td><td>${statusBadge(l.status)}</td><td>${l.duration_ms ?? '—'}</td><td class="text-right whitespace-nowrap">${canDecideStep(l) ? (isWaitStep(l.step_type) ? html`<button class="btn-green text-xs" onClick=${()=>decideStep(S.logsInstanceId, l.instance_step_id, 'approve')}>Run now</button>` : html`<button class="btn-green text-xs" onClick=${()=>decideStep(S.logsInstanceId, l.instance_step_id, 'approve')}>Approve</button> <button class="btn-outline text-xs" onClick=${()=>decideStep(S.logsInstanceId, l.instance_step_id, 'reject')}>Reject</button>`) : null}</td></tr>`)}
      </tbody></table>`}
  <//>`;
};
// A log row is actionable exactly when its step row is still waiting AND the step
// is one the engine cannot settle alone: a manual/approval gate, or a delay that
// can be fast-forwarded. UI half of POST /instances/{id}/steps/{step_id}/decision
// (backend: instance_handler::decide_instance_step).

const isWaitStep = (t) => t === 'delay' || t === 'wait';

const canDecideStep = (l) => !!l.instance_step_id && ['manual', 'approval', 'delay', 'wait'].includes(l.step_type) && (l.instance_step_status === 'pending' || l.instance_step_status === 'in_progress');

const decideStep = async (instanceId, stepId, decision) => {
  if (!instanceId || !stepId) return;
  try {
    const r = await API.post('/instances/' + instanceId + '/steps/' + stepId + '/decision', { decision: decision });
    const pend = r.pending_steps || 0;
    const failed = r.failed_steps || 0;
    toast(`Step ${decision}d — run ${r.status}${pend ? `, ${pend} still waiting` : ''}${failed ? `, ${failed} failed` : ''}`, (r.status !== 'completed') ? 'err' : undefined);
    S.instances = null;
    await loadInstances();
    try { const lg = await API.get('/instances/' + instanceId + '/logs'); S.instanceLogs = lg.logs || []; } catch(e) { S.instanceLogs = []; }
    renderApp();
  } catch(e) { toast(e.message, 'err'); }
};

const openLogs = async (id) => {
  S.logsInstanceId = id; S.instanceLogs = null; S.modal = 'logs'; renderApp();
  try { const r = await API.get('/instances/' + id + '/logs'); S.instanceLogs = r.logs || []; } catch(e){ S.instanceLogs = []; toast(e.message,'err'); }
  renderApp();
};

// ===== Automations =====

const exportRuns = async () => {
  const t = sessionStorage.getItem('wf_token') || localStorage.getItem('ws_fs_token');
  try {
    const res = await fetch('/api/v1/instances/export?format=csv', { headers: t ? { 'Authorization': 'Bearer ' + t } : {} });
    if (!res.ok) { toast('Export failed: the server answered HTTP ' + res.status, 'err'); return; }
    const blob = await res.blob();
    const cd = res.headers.get('content-disposition') || '';
    const m = /filename="([^"]+)"/.exec(cd);
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = m ? m[1] : 'run-history.csv';
    document.body.appendChild(a); a.click(); a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 4000);
    toast('Exported ' + a.download);
  } catch (e) { toast('Export failed: ' + e.message, 'err'); }
};

MODALS.logs = LogsModal;
