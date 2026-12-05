"use strict";
const LeadsView = () => {
  if (!S.leads && !S.loading) loadLeads();
  const list = S.leads || [];
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Leads</h1><p class="text-sm text-gray-500 mt-1">Your captured leads</p></div>
        <div class="flex gap-2 items-center"><button class="btn text-sm" onClick=${openLeadModal}>+ Add Lead</button><${SurfaceFilter} value=${S.leadSurface} onChange=${setLeadSurface} /><button class="btn-outline text-sm" onClick=${loadLeads} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button></div>
      </header>
      ${list.length === 0 ? html`<div class="empty">No leads yet. Press \u201c+ Add Lead\u201d to enter one by hand, or connect a form so captured leads arrive here.</div>` : html`
      <div class="card" style="padding:0;overflow:auto"><table class="table"><thead><tr><th>Name</th><th>Email</th><th>Company</th><th>Status</th><th>CoreSwift</th><th>Created</th><th></th></tr></thead><tbody>
        ${list.map(l => html`<tr key=${l.id}><td class="font-semibold">${l.name || '—'}</td><td>${l.email || '—'}</td><td>${l.company || '—'}</td><td>${statusBadge(l.status || 'new')}</td><td>${syncBadge(l.coreswift_sync_status, l.coreswift_sync_detail)}</td><td>${fmtDate(l.created_at)}</td><td class="text-right"><button class="btn-red text-xs" onClick=${()=>delLead(l.id)}>Del</button></td></tr>`)}
      </tbody></table></div>`}
    </div>`;
};
// NOTE the param name: the leads endpoint is `?surface_id=`, NOT `?surface=` (which it ignores).

const loadLeads = async () => { if(S.loading)return; S.loading=true; renderApp(); try { S.leads = (await API.get('/leads' + (S.leadSurface ? '?surface_id=' + encodeURIComponent(S.leadSurface) : ''))).leads || []; } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };

const setLeadSurface = (v) => { S.leadSurface = v; S.leads = null; loadLeads(); };

const delLead = async (id) => { if(!confirm('Delete this lead?'))return; try { await API.del('/leads/'+id); toast('Lead deleted'); S.leads=null; loadLeads(); } catch(e){ toast(e.message,'err'); } };
// kanban (2026-10-17): POST /api/v1/leads was served and called by NOTHING on this surface — the
// screen could only list and delete, so a lead that arrived by phone or at an event had no way in.
// The handler is unchanged: `name` is the only required field and `status` defaults to 'new'.

const LEAD_STATUSES = ['new', 'contacted', 'qualified', 'won', 'lost'];

const openLeadModal = () => { S.formSeeded=false; S.modal='lead'; renderApp(); };

const LeadModal = () => {
  const f = viewState('lead_form', { name:'', email:'', phone:'', company:'', status:'new', notes:'' });
  if (!S.formSeeded) { f.name=''; f.email=''; f.phone=''; f.company=''; f.status='new'; f.notes=''; S.formSeeded = true; }
  const save = async () => {
    const name = String(f.name || '').trim();
    if (!name) return toast('A lead name is required.', 'err');
    const email = String(f.email || '').trim();
    if (email && email.indexOf('@') < 1) return toast('That email address is not valid', 'err');
    S.loading=true; renderApp();
    try {
      await API.post('/leads', { name, email: email || null, phone: String(f.phone || '').trim() || null,
        company: String(f.company || '').trim() || null, status: f.status || 'new',
        source: 'manual', notes: String(f.notes || '').trim() || null,
        surface_id: S.leadSurface || null });
      toast('Lead added');
      S.leads = null; closeModal();
    } catch(e){ toast(e.message, 'err'); }
    S.loading=false; renderApp();
  };
  return html`<${ModalShell} title="Add a Lead" onClose=${closeModal}>
    <div class="mb-4"><label class="label">Name</label><input class="input" aria-label="Lead name" value=${f.name} onInput=${e=>f.name=e.target.value} placeholder="Full name" /></div>
    <div class="mb-4"><label class="label">Email</label><input class="input" aria-label="Lead email" value=${f.email} onInput=${e=>f.email=e.target.value} placeholder="name@company.com" /></div>
    <div class="mb-4"><label class="label">Phone</label><input class="input" aria-label="Lead phone" value=${f.phone} onInput=${e=>f.phone=e.target.value} placeholder="+1 555 0100" /></div>
    <div class="mb-4"><label class="label">Company</label><input class="input" aria-label="Lead company" value=${f.company} onInput=${e=>f.company=e.target.value} placeholder="Company" /></div>
    <div class="mb-4"><label class="label">Status</label><select class="input" aria-label="Lead status" value=${f.status} onChange=${e=>f.status=e.target.value}>${LEAD_STATUSES.map(s=>html`<option value=${s} selected=${f.status===s}>${s.charAt(0).toUpperCase()+s.slice(1)}</option>`)}</select></div>
    <div class="mb-4"><label class="label">Notes</label><textarea class="input" aria-label="Lead notes" rows="3" value=${f.notes} onInput=${e=>f.notes=e.target.value} placeholder="Where they came from, what they want" style="resize:vertical"></textarea></div>
    <button class="btn w-full" onClick=${save} disabled=${S.loading}>${S.loading?spinner():'Add Lead'}</button>
  <//>`;
};


// ===== Surface selector =====
// Surfaces are DEFINED in the admin panel (admin.workflowswift.com → Admin → Surfaces).
// The user app must not create them, so the standalone Surfaces page + create modal were
// removed. What remains here is a FILTER fed by the same read-only registry, and it only
// renders when the tenant actually has >=1 surface.
//
// Param names differ by endpoint and are NOT interchangeable:
//   GET /workflows?surface=<uuid>      (workflow_handler::list_workflows)
//   GET /templates?surface=<uuid>      (template_handler::list_templates)
//   GET /leads?surface_id=<uuid>       (leads_handler::list_leads)
Object.assign(S, { surfaces:null, surfacesTried:false, surfaceCbs:null, wfSurface:'', tplSurface:'', leadSurface:'', wfEdit:null });

// Load the registry at most once per session.
// CRITICAL: nothing here may call renderApp() *synchronously* while a view is rendering.
// Views call ensureSurfaces() from inside their render body; renderApp() defers a re-entrant
// render (`__pendingRender`) and then re-runs it, so a synchronous renderApp() from inside a
// render loops forever (Maximum call stack size exceeded) and leaves the old DOM in place
// because the render that threw never removed it. Everything below is therefore async-only,
// and `surfacesTried` latches so the request is issued exactly once.

MODALS.lead = LeadModal;
