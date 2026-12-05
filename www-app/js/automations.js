"use strict";
const AutomationsView = () => {
  if (!S.automations && !S.loading) loadAutomations();
  const list = S.automations || [];
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Automations</h1><p class="text-sm text-gray-500 mt-1">Trigger-based automations</p></div>
        <button class="btn-outline text-sm" onClick=${loadAutomations} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button>
      </header>
      ${list.length === 0 ? html`<div class="empty">No automations yet. An automation appears here once a workflow has a trigger attached — open a workflow in the Builder to add one.</div>` : html`
      <div class="card" style="padding:0;overflow:auto"><table class="table"><thead><tr><th>Name</th><th>Trigger</th><th>Action</th><th>Status</th><th></th></tr></thead><tbody>
        ${list.map(a => html`<tr key=${a.id}><td class="font-semibold">${a.name}</td><td>${a.trigger_type}</td><td>${a.action_type}</td><td>${statusBadge(a.is_active?'active':'paused')}</td><td class="text-right"><button class="btn-green text-xs" onClick=${()=>runAuto(a.id)}>Run</button></td></tr>`)}
      </tbody></table></div>`}
    </div>`;
};

const loadAutomations = async () => { if(S.loading)return; S.loading=true; renderApp(); try { S.automations = (await API.get('/automations')).automations || []; } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };

const runAuto = async (id) => { try { await API.post('/automations/'+id+'/run', {}); toast('Automation triggered'); } catch(e){ toast(e.message,'err'); } };


// ===== Prospecting (search + results + saved searches) =====
// kanban t_55404649: the saved-search routes (GET/POST /dashboard/prospecting, DELETE
// /dashboard/prospecting/{id}) were served with NO console caller, while this screen's own guide
// promises "Save the results". The list below is the read half; the `prospect` modal is the write
// half — it was an opener with no renderer before this change.
Object.assign(S, { prospectSearches:null, prospectListBusy:false, prospectListErr:'' });
