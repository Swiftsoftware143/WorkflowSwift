"use strict";
const TemplatesView = () => {
  if (S.templates && S.templates.length && !S.loading) setTimeout(renderTplGrid,0);
  if (!S.templates && !S.loading) loadTemplates();
  if (!S.myTemplates && !S.myLoading) loadMyTemplates();
  const slug = currentIndustrySlug();
  let indName=''; try { indName = currentIndustryName()||slug; } catch(e){ indName = slug; }
  const esc = (x) => String(x==null?'':x).replace(/[<>&"]/g, c=>({'<':'&lt;','>':'&gt;','&':'&amp;','"':'&quot;'}[c]));
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Templates</h1><p class="text-sm text-gray-500 mt-1" id="tpl-plan-msg">Loading templates…</p></div>
        <${SurfaceFilter} value=${S.tplSurface} onChange=${setTplSurface} />
        <input type="file" id="tpl-import-input" accept=".json,application/json" style="display:none" onChange=${onTemplateFile}/>
        <button class="btn-outline text-sm" onClick=${()=>document.getElementById('tpl-import-input').click()}>Import JSON</button>
        <button class="btn-outline text-sm" onClick=${()=>{S.templates=null; loadTemplates();}} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button>
      </header>
      <div id="my-tpl-wrap"></div>
      <div id="tpl-grid"></div>
    </div>`;
};

const renderTplGrid = () => {
  const root = document.getElementById('tpl-grid'); if (!root) return;
  const list = S.templates || [];
  const slug = currentIndustrySlug();
  let indName=''; try { indName = currentIndustryName()||slug; } catch(e){ indName = slug; }
  const esc = (x) => String(x==null?'':x).replace(/[<>&"]/g, c=>({'<':'&lt;','>':'&gt;','&':'&amp;','"':'&quot;'}[c]));
  const isPaid = S.plan ? !!S.plan.is_paid : false;
  // FREE may install templates (the plan row promises max_templates: 3); the backend's
  // max_workflows gate refuses the fourth install with its own upgrade sentence. PAID keeps the
  // industry-scoped gallery, where a template outside the tenant's industry is the upsell.
  const unlock = (t) => isPaid
    ? (!!t.category && !!slug && t.category === slug)
    : (!!t.is_mine || !!t.is_public);
  // Why a card is locked, in the card itself. Measured live 2026-10-26: every locked card on a
  // FREE plan read "Not in Marketing Agency" — the industry reason — even for a template filed
  // under that very industry, because the wholesale plan lock (lockAll) was reported as an
  // industry mismatch. The industry note only means anything once the plan is paid.
  const lockedChip = isPaid
    ? (slug ? 'Not in ' + esc(indName || slug) : 'Upgrade required')
    : 'Not in your plan';
  const msgEl = document.getElementById('tpl-plan-msg');
  if (msgEl) {
    const isPaid = S.plan ? !!S.plan.is_paid : false;
    const indTxt = (slug ? ((indName||slug)) : 'all industries');
    // Name the plan the tenant is actually on. Measured live 2026-10-26: this read
    // "Free plan (free)" — the internal SLUG in brackets, which tells a customer nothing
    // (and read "Free plan (professional)" back when the price parse was broken). The
    // server now sends the tier's `name` alongside the slug.
    const planName = (S.plan && (S.plan.name || S.plan.plan_name)) || '';
    msgEl.textContent = isPaid
      ? ("Industry: " + indTxt + " — templates are filed by industry. Switch industry to browse another set; no plan upgrade changes an industry template.")
      : ((planName ? "Plan: " + planName + " — " : "") + "templates are included. Install up to your plan's limit — the next one past it asks you to upgrade.");
  }
  if (!list.length) {
    root.innerHTML = '<div class="empty">No templates are published for ' + esc(indName || slug || 'this industry') + ' yet. Switch industry to browse another set, or build a workflow from scratch in the Builder.'
      + '<div style="margin-top:12px;display:flex;gap:8px;justify-content:center;flex-wrap:wrap"><button class="btn text-sm" data-tpl-switch="1">Switch industry</button><button class="btn-outline text-sm" data-tpl-builder="1">Open Builder</button></div></div>';
    root.querySelectorAll('[data-tpl-switch]').forEach(b => b.addEventListener('click', () => openIndustryPicker()));
    root.querySelectorAll('[data-tpl-builder]').forEach(b => b.addEventListener('click', () => setView('builder')));
    return;
  }
  const cards = list.map(t => {
    // How many steps the template carries. `steps_count` is server-computed (GET /templates) because
    // the row shape carries no count and `POST /templates/{id}/install` refuses a template with none
    // ("Template has no steps. Cannot install an empty template."). Measured live: four of the five
    // seeded platform blueprints were empty shells, so the Install button drawn on them could only
    // ever fail — and a button that cannot do anything is worse than no button (kanban t_6c589b6b).
    const nSteps = Number(t.steps_count||0);
    const stepsChip = '<span class="chip">'+nSteps+(nSteps===1?' step':' steps')+'</span>';
    if (unlock(t)) {
      return '<div class="card" style="margin-bottom:0">'
        +'<div class="flex items-start justify-between"><h3 class="font-semibold text-gray-800">'+esc(t.name)+'</h3><span class="badge '+(t.is_public?'b-green':'b-gray')+'">'+(t.is_public?'Public':'Private')+'</span></div>'
        +'<p class="text-sm text-gray-500 mt-1 mb-3">'+esc(t.description||'No description')+'</p>'
        +'<div class="mb-3">'+(t.category?'<span class="chip">'+esc(t.category)+'</span>':'')+stepsChip+'</div>'
        +'<div class="flex gap-2">'+(nSteps
          ? '<button class="btn text-sm flex-1" data-tpl-install="'+esc(t.id)+'">Install as Workflow</button>'
          : '<button class="btn text-sm flex-1" disabled title="This template carries no steps yet, so installing it would create an empty workflow">No steps to install</button>')
        +'<button class="btn-outline text-sm flex-1" data-tpl-export="'+esc(t.id)+'|'+esc(t.name)+'">Export JSON</button></div>'
        +'</div>';
    }
    return '<div class="card" style="margin-bottom:0">'
      +'<div class="flex items-start justify-between"><h3 class="font-semibold text-gray-800">'+esc(t.name)+'</h3><span class="badge b-gray">Locked</span></div>'
      +'<p class="text-sm text-gray-500 mt-1 mb-3">'+esc(t.description||'No description')+'</p>'
      +'<div class="mb-3">'+(t.category?'<span class="chip">'+esc(t.category)+'</span>':'')+stepsChip+'<span class="chip">'+lockedChip+'</span></div>'
      +'<div class="flex gap-2">'+(isPaid
        ? '<button class="btn text-sm flex-1" data-tpl-switch="1">Switch industry</button>'
        : '<button class="btn text-sm flex-1" data-tpl-upgrade="1">Upgrade to Unlock</button>')
      +'<button class="btn-outline text-sm flex-1" data-tpl-export="'+esc(t.id)+'|'+esc(t.name)+'">View JSON</button></div>'
      +'</div>';
  }).join('');
  root.innerHTML = '<div class="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">'+cards+'</div>';
  root.querySelectorAll('[data-tpl-install]').forEach(b=>b.addEventListener('click',()=>installTemplate(b.getAttribute('data-tpl-install'))));
  root.querySelectorAll('[data-tpl-export]').forEach(b=>{ const p=b.getAttribute('data-tpl-export').split('|'); b.addEventListener('click',()=>exportTemplate(p[0],p[1])); });
  root.querySelectorAll('[data-tpl-upgrade]').forEach(b=>b.addEventListener('click',()=>upgradeTemplates()));
  root.querySelectorAll('[data-tpl-switch]').forEach(b=>b.addEventListener('click',()=>openIndustryPicker()));
};
// The pane's OWN upsell used to open the marketing site's #features anchor, which never
// mentions upgrading — a CTA that led nowhere. It now opens the in-app Plan & Billing view.

const upgradeTemplates = () => { setView('plan'); toast('Choose a plan to unlock this template'); };

const loadTemplates = async () => { if(S.loading)return; S.loading=true; renderApp(); try { const _r = await API.get('/templates' + (S.tplSurface ? '?surface=' + encodeURIComponent(S.tplSurface) : '')); S.templates = _r.templates || []; S.templateAvail = _r.available_public || []; S.plan = _r.plan || null; } catch(e){ S.templates=[]; S.templateAvail=[]; S.plan=null; } S.loading=false; S.dataVer=(S.dataVer||0)+1; renderApp(); renderTplGrid(); };

const setTplSurface = (v) => { S.tplSurface = v; S.templates = null; loadTemplates(); };
// The install body must be a JSON OBJECT, not an empty request: `headers()` always sends
// `Content-Type: application/json` and the handler extracts `Json<HashMap<..>>`, so a POST with no
// body is answered 400 "Failed to parse the request body as JSON: EOF while parsing a value at line
// 1 column 0" — measured live 2026-10-14 with this console's own call. `{}` takes the route's own
// defaults (the template's name/description) and answers 201 (kanban t_6c589b6b).
/* SESSION HANDOFF TO THE MAIL CLIENT (2026-11-20). The Inbox pane promises "it is the same account, so
   there is nothing to sign in to twice", and the door dropped the customer on a login form on another
   host with a password they only ever saw once, in the welcome email. The console now hands the SAME
   session over in the URL FRAGMENT (#token=...), which a browser never sends to the server, so it
   cannot reach an nginx access log or a Referer header. The mail client stores it as its own session
   and strips the fragment before its first render. WorkflowSwift keeps its session in
   sessionStorage (`wf_token`) with a localStorage fallback. DELEGATED, capture phase, because the
   Inbox pane is re-rendered on every tab switch. */

const installTemplate = async (id) => { try { await API.post('/templates/'+id+'/install', {}); toast('Template installed as workflow'); setView('workflows'); S.workflows=null; } catch(e){ toast(e.message,'err'); } };

const exportTemplate = async (id, name) => { try { const data = await API.get('/templates/'+id+'/export'); const payload = (data && data.template) || data; const blob = new Blob([JSON.stringify(payload,null,2)], { type:'application/json' }); const url = URL.createObjectURL(blob); const a = document.createElement('a'); a.href = url; a.download = (name||'template').replace(/[^A-Za-z0-9._-]/g,'_') + '.workflowswift.json'; document.body.appendChild(a); a.click(); a.remove(); setTimeout(()=>URL.revokeObjectURL(url), 4000); toast('Template exported'); } catch(e){ toast(e.message,'err'); } };
// Run-history CSV: GET /api/v1/instances/export?format=csv is scoped by the caller's OWN
// account id from the token, so a workspace owner downloads THEIR runs (and nobody else's).
// The operator console has the same button; this one was missing here, so a customer asked by
// an auditor or a client for "every run you did" had nothing to hand over (kanban, run-history
// export). A failure is said in words — never an empty file the user only discovers on opening.

const onTemplateFile = async (ev) => { const file = ev.target.files && ev.target.files[0]; ev.target.value = ''; if(!file) return; try { const text = await file.text(); const j = JSON.parse(text); const payload = (j && j.template) ? j.template : j; await API.post('/templates/import', payload); toast('Template imported'); S.templates=null; loadTemplates(); } catch(e){ toast('Import failed: ' + e.message, 'err'); } };

// ===== Instances =====
