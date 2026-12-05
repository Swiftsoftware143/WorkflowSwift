"use strict";
const CompetitorsView = () => {
  if (!S.competitors && !S.loading) loadCompetitors();
  const list = S.competitors || [];
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Competitors</h1><p class="text-sm text-gray-500 mt-1">Watch changes from competitors</p></div>
        <button class="btn text-sm" onClick=${openCompetitorModal}>+ Add Competitor</button>
      </header>
      ${list.length === 0 ? html`<div class="empty">No competitors tracked yet. Press \u201c+ Add Competitor\u201d to watch a competitor's site.</div>` : html`
      <div class="card" style="padding:0;overflow:auto"><table class="table"><thead><tr><th>Name</th><th>Website</th><th>Status</th><th>Last Checked</th><th></th></tr></thead><tbody>
        ${list.map(c => html`<tr key=${c.id}><td class="font-semibold">${c.name}</td><td>${c.website ? html`<a class="text-blue-600" href=${c.website} target="_blank">${c.website}</a>` : '—'}</td><td>${statusBadge(c.is_active?'active':'paused')}</td><td>${fmtDate(c.last_checked_at)}</td><td class="text-right" style="white-space:nowrap"><button class="btn-outline text-xs" onClick=${()=>checkCompetitor(c.id)}>Check</button><button class="btn-outline text-xs" style="margin-left:4px" onClick=${()=>openCompetitorEdit(c)}>Edit</button><button class="btn-outline text-xs" style="margin-left:4px" onClick=${()=>showCompetitorHistory(c)}>History</button><button class="btn-red text-xs" style="margin-left:4px" onClick=${()=>delCompetitor(c.id)}>Delete</button></td></tr>`)}
      </tbody></table></div>`}
            ${S.compHistory ? html`<div class="card" style="margin-top:16px">
        <div class="flex items-center justify-between mb-3"><h3 class="font-semibold text-gray-800">${S.compHistoryName || 'Competitor'} &mdash; change history</h3><button class="btn-outline text-xs" onClick=${()=>{S.compHistory=null;renderApp();}}>Close</button></div>
        ${(S.compHistory||[]).length === 0 ? html`<p class="text-sm text-gray-500">No checks recorded yet — press Check to take the first snapshot.</p>` : html`
        <table class="table"><thead><tr><th>When</th><th>What</th><th>Detail</th></tr></thead><tbody>
          ${S.compHistory.map(h => html`<tr key=${h.id}><td class="text-xs text-gray-500" style="white-space:nowrap">${fmtDate(h.detected_at)}</td><td><span class="chip">${h.change_type === 'baseline' ? 'first check' : 'page changed'}</span></td><td class="text-sm text-gray-700">${h.description || ''}</td></tr>`)}
        </tbody></table>`}
      </div>` : ''}
${S.checkResult ? html`<div class="card" style="margin-top:16px">
        <h3 class="font-semibold text-gray-800">${S.checkResult.name || 'Competitor'} — last check</h3>
        <p class="text-sm text-gray-600 mt-1">${S.checkResult.summary || ''}</p>
        <p class="text-xs text-gray-400 mt-1">checked ${fmtDate(S.checkResult.checked_at)}</p>
        ${S.checkSample ? html`<p class="text-xs mt-2" style="color:var(--warn);font-weight:600">sample data — live competitor monitoring is not connected yet, so this check is illustrative</p>` : ''}
      </div>` : ''}
    </div>`;
};

const loadCompetitors = async () => { if(S.loading)return; S.loading=true; renderApp(); try { S.competitors = (await API.get('/competitors')).competitors || []; } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };

const checkCompetitor = async (id) => { try { const r = await API.post('/competitors/'+id+'/check'); S.checkResult = r.check_result || r; S.checkSample = r.sample_data === true; toast('Check complete'); renderApp(); } catch(e){ toast(e.message,'err'); } };

const delCompetitor = async (id) => { if(!confirm('Delete this competitor?'))return; try { await API.del('/competitors/'+id); toast('Competitor removed'); S.competitors=null; loadCompetitors(); } catch(e){ toast(e.message,'err'); } };
// Edit an existing competitor: the check refuses a competitor with no website, so a typo made at
// creation had no way back — the operator was told to add the website and the screen offered no
// field. PUT /competitors/{id} accepts name, website, description and is_active.

const openCompetitorEdit = (c) => { S.formSeeded=false; S.compEdit = { id:c.id, name:c.name||'', website:c.website||'', description:c.description||'', is_active:c.is_active!==false }; S.modal='compedit'; renderApp(); };

const showCompetitorHistory = async (c) => { S.compHistoryName = c.name || 'Competitor'; S.compHistory = []; renderApp(); try { const r = await API.get('/competitors/'+c.id+'/changes'); S.compHistory = r.changes || []; } catch(e){ toast(e.message,'err'); S.compHistory=null; } renderApp(); };

// ===== Leads (/leads -> {leads: [...], count}, fields: name/email/phone/company/status) =====

const openCompetitorModal = () => { S.formSeeded=false; S.modal='comp'; renderApp(); };

const CompetitorModal = () => {
  // kanban t_8b4aba31 — create-only modal draft in the SHARED view object (seed ON OPEN via
  // S.formSeeded); same silent no-op on resubmit as its sibling modals, same missing value=${...}
  // binding (the DOM kept the text while the handlers read the emptied locals).
  const f = viewState('comp_form', { name:'', web:'' });
  if (!S.formSeeded) { f.name=''; f.web=''; S.formSeeded = true; }
  const save = async () => { if(!f.name) return toast('A competitor name is required.','err'); S.loading=true; renderApp(); try { await API.post('/competitors', { name: f.name, website: f.web }); toast('Competitor added'); S.competitors=null; closeModal(); } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };
  return html`<${ModalShell} title="Add Competitor" onClose=${closeModal}>
    <div class="mb-4"><label class="label">Competitor Name</label><input class="input" aria-label="Competitor name" value=${f.name} onInput=${e=>f.name=e.target.value} placeholder="Competitor Inc" /></div>
    <div class="mb-4"><label class="label">Website</label><input class="input" aria-label="Competitor website" value=${f.web} onInput=${e=>f.web=e.target.value} placeholder="https://competitor.com" /></div>
    <button class="btn w-full" onClick=${save} disabled=${S.loading}>${S.loading?spinner():'Add Competitor'}</button>
  <//>`; };

const CompetitorEditModal = () => {
  const d = S.compEdit || {};
  const save = async () => { if(!String(d.name||'').trim()) return toast('A competitor name is required.','err'); S.loading=true; renderApp(); try { await API.put('/competitors/'+d.id, { name: d.name, website: d.website, description: d.description, is_active: d.is_active!==false }); toast('Competitor updated'); S.competitors=null; S.compEdit=null; closeModal(); } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };
  return html`<${ModalShell} title="Edit Competitor" onClose=${()=>{S.compEdit=null;closeModal();}}>
    <div class="mb-4"><label class="label">Competitor Name</label><input class="input" aria-label="Competitor name" value=${d.name||''} onInput=${e=>{d.name=e.target.value;}} placeholder="Competitor Inc" /></div>
    <div class="mb-4"><label class="label">Website</label><input class="input" aria-label="Competitor website" value=${d.website||''} onInput=${e=>{d.website=e.target.value;}} placeholder="https://competitor.com" /></div>
    <div class="mb-4"><label class="label">Notes</label><input class="input" aria-label="Competitor notes" value=${d.description||''} onInput=${e=>{d.description=e.target.value;}} placeholder="What you watch about them" /></div>
    <label class="flex items-center gap-2 mb-4 text-sm"><input type="checkbox" checked=${d.is_active!==false} onChange=${e=>{d.is_active=e.target.checked;}} /> Watch this competitor (uncheck to pause checks)</label>
    <button class="btn w-full" onClick=${save} disabled=${S.loading}>${S.loading?spinner():'Save changes'}</button>
  <//>`; };
// ===== Builder (kanban t_ef3b13f4) =====
// GET/POST /workflows/{id}/steps, PUT/DELETE /workflows/{id}/steps/{step_id},
// PUT /workflows/{id}/steps/reorder and POST /workflows/validate-steps were all served and
// called by NOTHING: this view was the literal stub "Builder interface — step configuration
// coming next." while the feature contract requires it (§E: steps can be added, edited,
// reordered, deleted; §G: "Builder" is in the user nav). This is that surface. No server
// change was needed — every call below hits an existing, live handler.

MODALS.comp = CompetitorModal;
MODALS.compedit = CompetitorEditModal;
