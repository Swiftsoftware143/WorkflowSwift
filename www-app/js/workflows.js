"use strict";
const WorkflowsView = () => {
  if (!S.workflows && !S.loading) loadWorkflows();
  const list = S.workflows || [];
  const surName = (id) => { const s = (S.surfaces||[]).find(x=>x.id===id); return s ? s.name : ''; };
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Workflows</h1><p class="text-sm text-gray-500 mt-1">All your automation workflows</p></div>
        <div class="flex gap-2 items-center"><${SurfaceFilter} value=${S.wfSurface} onChange=${setWfSurface} /><button class="btn text-sm" onClick=${()=>openWfModal()}>+ New Workflow</button><button class="btn-outline text-sm" onClick=${loadWorkflows} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button></div>
      </header>
      ${list.length === 0 ? html`<div class="empty">No workflows yet. Create your first one.</div>` : html`
      <div class="card" style="padding:0;overflow:auto"><table class="table"><thead><tr><th>Name</th><th>Category</th><th>Surface</th><th>Status</th><th>Steps</th><th>Created</th><th></th></tr></thead><tbody>
        ${list.map(w => html`<tr key=${w.id}><td class="font-semibold">${w.name}</td><td>${w.category || '—'}</td><td>${surName(w.surface_id) || '—'}</td><td>${statusBadge(w.is_active===false?'deleted':'active')}</td><td>${w.step_count != null ? w.step_count : '—'}</td><td>${fmtDate(w.created_at)}</td>
          <td class="text-right whitespace-nowrap"><button class="btn-outline text-xs" onClick=${()=>setView('builder',{id:w.id})}>Builder</button> <button class="btn-outline text-xs" onClick=${()=>openWfModal(w)}>Edit</button> <button class="btn-green text-xs" onClick=${()=>runWf(w.id)}>Run</button> <button class="btn-red text-xs" onClick=${()=>delWf(w.id)}>Del</button></td></tr>`)}
      </tbody></table></div>`}
    </div>`;
};
// Server filters on `(surface_id = $2 OR surface_id IS NULL)` — unassigned rows deliberately
// show under every surface, so a filtered list is a superset by design.

const loadWorkflows = async () => { if(S.loading)return; S.loading=true; renderApp(); try { S.workflows = (await API.get('/workflows' + (S.wfSurface ? '?surface=' + encodeURIComponent(S.wfSurface) : ''))).workflows || []; } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };

const setWfSurface = (v) => { S.wfSurface = v; S.workflows = null; loadWorkflows(); };
// ── A CREDIT REFUSAL MUST END SOMEWHERE THE CUSTOMER CAN ACT (cron 2026-11-04) ────────────────
// The run gate answers 400 with its own sentence when the workspace cannot pay for a run. Before
// this, pressing Run on a zero-credit workspace showed that sentence in a 3-second toast and left
// the screen otherwise unchanged — the refusal named the price (the server now does) but offered no
// door. The Credits screen is where a pack is REQUESTED (nothing is charged in the app), so a
// credit refusal lands there with the server's sentence still on screen.

const isCreditRefusal = (e) => !!e && (e.status === 402 || /credit/i.test(String(e.message || '')));

const landOnCredits = (msg) => { setView('credits'); toast(msg || 'Request a credit pack below — nothing is charged in the app.', 'err'); };

const runWf = async (id) => { try { const r = await API.post('/workflows/'+id+'/run', {}); const n = (r.steps_total||0); const warn = (r.warnings||[])[0]; const st = r.status || 'completed'; const pend = r.pending_steps || 0; toast(`Workflow ${st}: ${n} step(s)${pend ? `, ${pend} still pending` : ''}${warn ? ' — ' + warn : ''}`, (st !== 'completed' || warn) ? 'err' : undefined); S.instances=null; } catch(e){ toast(e.message,'err'); if (isCreditRefusal(e)) landOnCredits(e.message); } };

const delWf = async (id) => { if(!confirm('Delete this workflow?'))return; try { await API.del('/workflows/'+id); toast('Workflow deleted'); S.workflows=null; loadWorkflows(); } catch(e){ toast(e.message,'err'); } };

// ===== Templates =====

const openWfModal = (wf) => {
  // Surface reassignment lives here (item: the update path). Load the registry BEFORE mounting
  // so the form never re-renders under the operator's keystrokes.
  S.wfEdit = wf || null;
  // kanban t_8b4aba31 — every open re-seeds the shared draft (from the row for the edit modal),
  // so a reopened form never shows a stale value and a mid-save renderApp() cannot reset it.
  S.formSeeded = false;
  if (S.surfaces) { S.modal='wf'; renderApp(); return; }
  loadSurfacesOnce(() => { S.modal='wf'; renderApp(); });
};
// kanban t_55404649 — `openProspectModal` had NO caller and `S.modal='prospect'` had NO renderer:
// the Prospecting screen's own guide promises "Save the results", and the saved-search routes were
// served with no console caller. This is that door: the save form, opened from the Prospecting screen.

const WfModal = () => {
  // kanban t_8b4aba31 — same class and the WORSE one: its inputs DO carry value=${...}, so a re-render
  // while the edit modal is open REVERTED the visible fields to the stored row and Save then wrote the
  // row's OLD values back (rule 4's pattern needs an `st.editItem` read and cannot see it). The draft
  // lives in the SHARED view object, re-seeded FROM THE ROW on every open (openWfModal clears
  // S.formSeeded), so a mid-save renderApp() cannot revert it to the stored row.
  const wf = S.wfEdit || null;
  const f = viewState('wf_form', { name:'', desc:'', cat:'', surface:'', trigger:'manual', src:'', slug:'' });
  if (!S.formSeeded) {
    f.name = wf ? (wf.name || '') : ''; f.desc = wf ? (wf.description || '') : '';
    f.cat = wf ? (wf.category || '') : ''; f.surface = (wf && wf.surface_id) ? wf.surface_id : '';
    // kanban t_ca53bdcf — the trigger the receiver actually reads is seeded FROM THE ROW, so
    // reopening this modal shows the stored binding instead of quietly resetting it to manual.
    f.trigger = (wf && wf.trigger_type === 'incoming') ? 'incoming' : 'manual';
    const tc = (wf && wf.trigger_config) || {};
    f.src = (typeof tc.source === 'string') ? tc.source : '';
    f.slug = (typeof tc.campaign_slug === 'string') ? tc.campaign_slug : '';
    S.formSeeded = true;
  }
  const surfaces = S.surfaces || [];
  const save = async () => { if(!f.name) return toast('A workflow name is required.','err');
    if (f.trigger === 'incoming' && !f.src.trim()) return toast('Name the source tool that pushes to this workflow.','err');
    S.loading=true; renderApp();
    try {
      const body = { name: f.name, description: f.desc, category: f.cat };
      if (f.surface) body.surface_id = f.surface;
      // kanban t_ca53bdcf — the receiver matches trigger_type='incoming' against
      // trigger_config->>'source', so the field the customer sets here is the field that binds.
      body.trigger_type = (f.trigger === 'incoming') ? 'incoming' : 'manual';
      body.trigger_config = (f.trigger === 'incoming')
        ? { source: f.src.trim(), campaign_slug: f.slug.trim() }
        : {};
      if (wf) { await API.put('/workflows/' + wf.id, body); toast('Workflow updated'); }
      else { await API.post('/workflows', body); toast('Workflow created'); }
      S.workflows = null; closeModal();
    } catch(e){ toast(e.message,'err'); }
    S.loading=false; renderApp(); };
  return html`<${ModalShell} title=${wf ? 'Edit Workflow' : 'New Workflow'} onClose=${closeModal}>
    <div class="mb-4"><label class="label">Name</label><input class="input" aria-label="Workflow name" value=${f.name} onInput=${e=>f.name=e.target.value} placeholder="My Workflow" /></div>
    <div class="mb-4"><label class="label">Category</label><input class="input" aria-label="Workflow category" value=${f.cat} onInput=${e=>f.cat=e.target.value} placeholder="e.g. Sales" /></div>
    <div class="mb-4"><label class="label">Description</label><textarea class="input" aria-label="Workflow description" rows=3 onInput=${e=>f.desc=e.target.value} placeholder="What does this workflow do?">${f.desc}</textarea></div>
    ${surfaces.length ? html`<div class="mb-4"><label class="label">Surface</label>
      <select class="input" aria-label="Surface" value=${f.surface} onChange=${e=>f.surface=e.target.value}>
        <option value="">No surface</option>
        ${surfaces.map(s=>html`<option key=${s.id} value=${s.id}>${s.name}</option>`)}
      </select></div>` : ''}
    <div class="mb-4"><label class="label">Trigger source</label>
      <select class="input" aria-label="Trigger source" value=${f.trigger} onChange=${e=>{f.trigger=e.target.value; renderApp();}}>
        <option value="manual">Manual — only runs when you run it</option>
        <option value="incoming">Incoming — starts when another Swift tool pushes a lead</option>
      </select></div>
    ${f.trigger === 'incoming' ? html`<div class="mb-4">
      <div><label class="label">Source tool</label><input class="input" aria-label="Source tool" value=${f.src} onInput=${e=>f.src=e.target.value} placeholder="e.g. missedcallrespondr" /></div>
      <div class="mt-3"><label class="label">Campaign slug (optional)</label><input class="input" aria-label="Campaign slug (optional)" value=${f.slug} onInput=${e=>f.slug=e.target.value} placeholder="Leave blank to accept every campaign" /></div>
      <div class="text-xs text-gray-500 mt-1">A lead pushed by another Swift tool starts this workflow when the tool's source matches the box above. The source is the tool's own name — e.g. <code>missedcallrespondr</code>, <code>funnelswift</code> or <code>incentiveswift</code>. A workflow whose NAME contains that source also binds.</div>
    </div>` : ''}
    <button class="btn w-full" onClick=${save} disabled=${S.loading}>${S.loading?spinner():(wf?'Save Workflow':'Create Workflow')}</button>
  <//>`; };

MODALS.wf = WfModal;
