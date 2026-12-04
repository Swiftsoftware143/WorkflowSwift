"use strict";
async function renderRenditions(c){
  c.innerHTML='';
  c.appendChild(h('h2',{style:'font-size:20px;font-weight:700;margin-bottom:4px'},'Renditions'));
  c.appendChild(h('p',{style:'font-size:13px;color:#64748b;margin-bottom:14px'},
    'Generated media versions of workflow output. Edit the status, preview and thumbnail of one rendition, expire (delete) one, or purge every rendition whose retention window has passed.'));
  const card=h('div',{className:'card'});
  const bar=h('div',{style:'display:flex;align-items:center;justify-content:space-between;margin-bottom:12px;flex-wrap:wrap;gap:8px'});
  bar.appendChild(h('h3',{style:'font-size:15px;font-weight:600'},'All renditions'));
  const purgeBtn=h('button',{className:'btn btn-sm',type:'button'},'Purge expired');
  purgeBtn.onclick=async()=>{
    if(!confirm('Purge every expired rendition (sets their status to "purged")? This cannot be undone.'))return;
    const was=purgeBtn.textContent; purgeBtn.disabled=true; purgeBtn.textContent='Purging\u2026';
    const r=await api('/renditions/purge-expired',{method:'POST',body:'{}'});
    purgeBtn.disabled=false; purgeBtn.textContent=was;
    if(!r){showMsg('Purge failed: '+(LAST_ERR||'request failed'),'error');return;}
    showMsg(r.message||('Purged '+(r.purged_count||0)+' expired renditions'),'success');
    renderRenditions(c);
  };
  bar.appendChild(purgeBtn);
  card.appendChild(bar);
  const list=h('div',{}); card.appendChild(list);
  c.appendChild(card);
  list.appendChild(h('p',{className:'text-sm text-gray-400'},'Loading\u2026'));
  let data=null;
  try{ data=await api('/renditions?limit=200'); }catch(e){ data=null; }
  const items=unwrapList(data);
  if(!items.length){ list.innerHTML='<p class="text-gray-400 text-sm">No renditions yet. A Render step (Builder) or the n8n mirror\u2019s log node posts one here per generated asset.</p>'; return; }
  const cols=['step_name','provider','asset_type','status','preview_url','created_at'];
  const HEAD={step_name:'Step',provider:'Provider',asset_type:'Type',status:'Status',preview_url:'Preview',created_at:'Created'};
  const fmtWhen=(v)=>{ if(v===undefined||v===null||v==='') return '<span class="text-gray-400">never</span>';
    const d=new Date(v); return escHtml(isNaN(d)?String(v):d.toLocaleString()); };
  const cell=(f,it)=>{ const v=it[f];
    if(f==='status') return escHtml(String(v===undefined||v===null?'':v));
    if(f==='preview_url') return v?('<a href="'+escHtml(String(v))+'" target="_blank" rel="noopener">open</a>'):'<span class="text-gray-400">\u2014</span>';
    if(f==='created_at') return fmtWhen(v);
    return escHtml(String(v===undefined||v===null?'':v)); };
  const tbody=items.map(it=>'<tr>'+cols.map(f=>'<td>'+cell(f,it)+'</td>').join('')
    +'<td class="text-right" style="white-space:nowrap">'
    +'<button class="btn btn-sm btn-ghost" data-rend-edit="'+escHtml(it.id)+'">Edit</button> '
    +'<button class="btn btn-sm btn-danger" data-rend-del="'+escHtml(it.id)+'">Del</button></td></tr>').join('');
  list.innerHTML='<table class="table"><thead><tr>'+cols.map(f=>'<th>'+escHtml(HEAD[f]||f.replace(/_/g,' ').replace(/\b\w/g,l=>l.toUpperCase()))+'</th>').join('')+'<th style="width:130px"></th></tr></thead><tbody>'+tbody+'</tbody></table>';
  list.querySelectorAll('button[data-rend-edit]').forEach(b=>b.onclick=(ev)=>{ev.preventDefault();
    const id=b.getAttribute('data-rend-edit'); const it=items.find(x=>String(x.id)===String(id));
    openRenditionEdit(id,it,()=>renderRenditions(c));});
  list.querySelectorAll('button[data-rend-del]').forEach(b=>b.onclick=(ev)=>{ev.preventDefault();
    const id=b.getAttribute('data-rend-del'); delRendition(id,()=>renderRenditions(c));});
}

// Edit one rendition: PUT /renditions/{id}. The handler COALESCEs every omitted field against the
// stored row, so a blank box leaves the stored value alone. `status` is a select of the three values
// the API writes (active / expired / purged). `sort_order` is sent as a real number, not a string.

async function openRenditionEdit(id,it,cb){
  const modal=h('div',{className:'modal-overlay',onclick:function(e){if(e.target===modal)modal.remove()}});
  const box=h('div',{className:'modal-box'});
  const statuses=['active','expired','purged'];
  const curStatus=String((it&&it.status)||'active');
  box.innerHTML='<h2 class="text-lg font-bold mb-4">Edit Rendition</h2><form id="rendf">'
    +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Status</label><select class="input" name="status">'
    +statuses.map(s=>'<option value="'+s+'"'+(s===curStatus?' selected':'')+'>'+s+'</option>').join('')+'</select></div>'
    +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Preview URL</label><input class="input" name="preview_url" value="'+escHtml(String((it&&it.preview_url)||''))+'" placeholder="Leave empty to keep the stored URL"></div>'
    +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Thumbnail URL</label><input class="input" name="thumbnail_url" value="'+escHtml(String((it&&it.thumbnail_url)||''))+'" placeholder="Leave empty to keep the stored URL"></div>'
    +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Sort order</label><input class="input" name="sort_order" type="number" step="1" value="'+escHtml(String((it&&it.sort_order!=null)?it.sort_order:''))+'" placeholder="Leave empty to keep the current order"></div>'
    +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Retention expires at (UTC)</label><input class="input" name="retention_expires_at" value="'+escHtml(String((it&&it.retention_expires_at)||''))+'" placeholder="RFC3339, e.g. 2026-12-01T00:00:00Z"></div>'
    +'</form><div class="flex justify-end gap-2 mt-4"><button class="btn btn-ghost" id="rendCancel">Cancel</button><button class="btn btn-primary" id="rendSave">Save</button></div>';
  modal.appendChild(box); document.body.appendChild(modal);
  box.querySelector('#rendCancel').onclick=()=>modal.remove();
  box.querySelector('#rendSave').onclick=async()=>{
    const body={};
    box.querySelectorAll('#rendf input,#rendf select').forEach(inp=>{
      if(inp.name==='sort_order'){ const t=String(inp.value).trim(); if(t!==''){const n=Number(t); if(Number.isFinite(n))body.sort_order=n;} }
      else if(String(inp.value).trim()!==''){ body[inp.name]=String(inp.value).trim(); }
    });
    const r=await api('/renditions/'+encodeURIComponent(id),{method:'PUT',body:JSON.stringify(body)});
    if(!r){showMsg('Error saving: '+(LAST_ERR||'request failed'),'error');return;}
    modal.remove(); showMsg('Saved!','success'); if(cb)cb();
  };
}

async function delRendition(id,cb){
  if(!confirm('Expire this rendition? It is soft-deleted (its status becomes "expired"), not removed.'))return;
  const r=await api('/renditions/'+encodeURIComponent(id),{method:'DELETE'});
  showMsg(r?('Expired'):('Delete failed: '+(LAST_ERR||'request failed')),r?undefined:'error');
  if(cb)cb();
}

const STEP_TYPES = [
  { k:'data-card', label:'Data Card', hint:"Always step 1 — pulls the run's data from a named dashboard widget." },
  { k:'ai-action', label:'AI Action', hint:'One billable call on the provider key the account connected — no credit markup from us. Use it only where judgement is needed; if a rule can decide it, the free Condition step does.' },
  { k:'notify', label:'Notify', hint:"Reaches your account's own people, or POSTs the run data to a webhook you own." },
  { k:'delay', label:'Delay / Wait', hint:'Parks the instance until due; the execution worker advances it.' },
  { k:'fork', label:'Fork', hint:'Splits the run into parallel branches.' },
];

const STEP_TYPES_EXTRA = [
  { k:'http-request', label:'HTTP Request', hint:'Calls your URL with the method you choose, inside this run.' },
  { k:'action', label:'Action', hint:'The same outbound call, for API actions.' },
  { k:'render_video', label:'Render Video', hint:'Calls your provider endpoint and logs the result under Renditions.' },
  { k:'render_image', label:'Render Image', hint:'Calls your provider endpoint and logs the result under Renditions.' },
  { k:'render_audio', label:'Render Audio', hint:'Calls your provider endpoint and logs the result under Renditions.' },
  { k:'condition', label:'Condition' }, { k:'webhook', label:'Webhook' }, { k:'manual', label:'Manual / Approval' },
];

const ALL_STEP_TYPES = STEP_TYPES.concat(STEP_TYPES_EXTRA);

const stepTypeLabel = k => ((ALL_STEP_TYPES.filter(t=>t.k===k)[0])||{}).label||k;

const stepTypeHint = k => ((ALL_STEP_TYPES.filter(t=>t.k===k)[0])||{}).hint||'';
// The four AI providers this app can really call (src/ai_llm.rs AI_PROVIDERS): an AI Action step
// naming anything else is refused on the way in.

const AI_PROVIDER_SLOTS=[['openai','OpenAI'],['anthropic','Anthropic'],['deepseek','DeepSeek'],['gemini','Google Gemini']];

const NOTIFY_CHANNEL_LABELS={webhook:'Webhook',email:'Email',sms:'SMS'};

const NOTIFY_SCOPE_LABELS={all_users:'All account users',billing_contact:'Billing contact',user:'One named account user'};

function tplStepSummary(s){const c=(s&&s.config&&typeof s.config==='object')?s.config:{};
  return c.widget_name||c.prompt||c.url||c.recipient_scope||c.endpoint||(c.duration_seconds?(c.duration_seconds+'s'):'')
    ||(Array.isArray(c.branches)?(c.branches.length+' branch(es)'):'')||'—';}

const tplCfg=s=>(s&&s.cfg&&typeof s.cfg==='object')?s.cfg:{};

function renderTemplates(c){
  c.innerHTML='<div class="card"><div class="flex items-center justify-between mb-4"><h2 class="text-xl font-bold">Templates</h2>'
    +'<button class="btn btn-primary btn-sm" id="tplAdd">+ Add Template</button></div>'
    +'<p class="text-xs text-gray-400 mb-4">A template is a reusable blueprint, and creating one saves its STEPS with it. Step 1 must be a Data Card — install copies these steps into a new workflow, and the Builder refuses a workflow that opens with anything else.</p>'
    +'<div id="tplList"><p class="text-gray-400 text-sm">Loading...</p></div></div>';
  const list=c.querySelector('#tplList');
  // Ownership is the API's own answer (`is_mine` on every row): `update_template` and
  // `delete_template` scope by `aid`, so Edit/Del on a platform (aid IS NULL) template answer 404 —
  // measured live. The panel draws those controls only on rows that really carry them.
  const load=async()=>{
    const d=await api('/templates');
    if(d===null){list.innerHTML='<p class="text-red-400 text-sm">Could not load templates: '+escHtml(LAST_ERR||'request failed')+'</p>';return}
    const items=unwrapList(d);
    if(!items.length){list.innerHTML='<p class="text-gray-400 text-sm">No templates yet.</p>';return}
    list.innerHTML='<table class="table"><thead><tr><th>Name</th><th>Category</th><th>Public</th><th>Owner</th><th style="width:210px"></th></tr></thead><tbody>'
      +items.map(t=>'<tr><td><strong>'+escHtml(t.name)+'</strong></td><td>'+escHtml(t.category)+'</td>'
        +'<td>'+(t.is_public?'Yes':'No')+'</td>'
        +'<td>'+(t.is_mine?'Yours':'<span class="text-gray-400" title="A platform template, shared with every account — your account cannot edit or delete it">Platform</span>')+'</td>'
        +'<td class="text-right"><button class="btn btn-sm btn-ghost" data-steps="'+escHtml(t.id)+'">Steps</button>'
        +(t.is_mine?'<button class="btn btn-sm btn-ghost" data-edit="'+escHtml(t.id)+'">Edit</button>'
                   +'<button class="btn btn-sm btn-danger" data-del="'+escHtml(t.id)+'">Del</button>':'')
        +'</td></tr>').join('')+'</tbody></table>';
    list.querySelectorAll('[data-steps]').forEach(b=>b.onclick=()=>{
      const t=items.find(x=>String(x.id)===b.getAttribute('data-steps'));if(t)showTemplateSteps(t);});
    list.querySelectorAll('[data-edit]').forEach(b=>b.onclick=()=>{
      const t=items.find(x=>String(x.id)===b.getAttribute('data-edit'));
      if(t)showForm('templates','Template',['name','category','description'],'/templates',t.id,load,t);});
    list.querySelectorAll('[data-del]').forEach(b=>b.onclick=async()=>{
      const t=items.find(x=>String(x.id)===b.getAttribute('data-del'));if(!t)return;
      if(!confirm('Delete the template "'+t.name+'" and its steps?'))return;
      const r=await api('/templates/'+encodeURIComponent(t.id),{method:'DELETE'});
      showMsg(r?'Template deleted':('Delete failed: '+(LAST_ERR||'request failed')),r?undefined:'error');
      if(r)load();});
  };
  c.querySelector('#tplAdd').onclick=()=>showTemplateForm(load);
  load();
}

// The Steps viewer. It is also the honest answer to "why will this template not install?" — an
// empty template is refused by `POST /templates/{id}/install` with "Template has no steps", and four
// of the five seeded platform templates are empty.

async function showTemplateSteps(t){
  const modal=h('div',{className:'modal-overlay',onclick:function(e){if(e.target===modal)modal.remove()}});
  const box=h('div',{className:'modal-box'});box.style.maxWidth='780px';box.style.maxHeight='80vh';box.style.overflow='auto';
  box.innerHTML='<h2 class="text-lg font-bold mb-3">'+escHtml(t.name)+' — steps</h2><div id="ts_body"><p class="text-gray-400 text-sm">Loading...</p></div>'
    +'<div class="flex justify-end mt-4"><button class="btn btn-ghost" id="ts_close">Close</button></div>';
  modal.appendChild(box);document.body.appendChild(modal);
  box.querySelector('#ts_close').onclick=()=>modal.remove();
  const body=box.querySelector('#ts_body');
  const d=await api('/templates/'+encodeURIComponent(t.id)+'/steps');
  if(d===null){body.innerHTML='<p class="text-red-400 text-sm">Could not read the steps: '+escHtml(LAST_ERR||'request failed')+'</p>';return}
  const steps=(d&&d.steps)||[];
  if(!steps.length){body.innerHTML='<p class="text-sm text-red-500">This template has no steps, and installing it is refused ("Template has no steps"). A template created from this panel always carries its steps, so this row predates the editor.</p>';return}
  body.innerHTML='<table class="table"><thead><tr><th>#</th><th>Type</th><th>Name</th><th>Configuration</th></tr></thead><tbody>'
    +steps.map((s,i)=>'<tr><td>'+(i+1)+'</td><td class="text-xs">'+escHtml(stepTypeLabel(s.step_type))+'</td>'
      +'<td>'+escHtml(s.name)+'</td><td class="text-xs text-gray-600">'+escHtml(tplStepSummary(s))+'</td></tr>').join('')
    +'</tbody></table>';
}

// The Add form: template metadata + the step editor that `POST /templates` requires.

async function showTemplateForm(onSaved){
  // Read the vocabularies the write path validates. A failed read degrades to the smallest honest
  // set (webhook is always deliverable; `webhook` needs no provider) instead of blocking the form.
  const vocab={channels:['webhook'],scopes:['all_users','billing_contact','user'],people:[],industries:[]};
  const chd=await api('/notify/channels');
  if(chd&&Array.isArray(chd.channels)&&chd.channels.length)vocab.channels=chd.channels;
  if(chd&&Array.isArray(chd.scopes)&&chd.scopes.length)vocab.scopes=chd.scopes;
  const rcd=await api('/notify/recipients');
  if(rcd&&Array.isArray(rcd.recipients))vocab.people=rcd.recipients;
  const ind=await api('/industries');
  if(ind&&Array.isArray(ind.industries))vocab.industries=ind.industries;

  const steps=[{type:'data-card',name:'',desc:'',cfg:{}}];
  const modal=h('div',{className:'modal-overlay',onclick:function(e){if(e.target===modal)modal.remove()}});
  const box=h('div',{className:'modal-box'});box.style.maxWidth='880px';box.style.maxHeight='88vh';box.style.overflow='auto';
  box.innerHTML='<h2 class="text-lg font-bold mb-1">Add Template</h2>'
    +'<p class="text-xs text-gray-500 mb-4">The steps below are saved WITH the template — that is what the API requires, and what “install as workflow” copies into a new workflow.</p>'
    +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Name</label>'
    +'<input class="input" id="tp_name" placeholder="Weekly lead follow-up"></div>'
    +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Category</label>'
    +((vocab.industries.length)
      ? '<select class="input" id="tp_cat">'+vocab.industries.map(i=>'<option value="'+escHtml(i.slug)+'">'+escHtml(i.name)+'</option>').join('')+'</select>'
        +'<div class="text-xs text-gray-500 mt-1">The same category list the industry picker uses.</div>'
      : '<input class="input" id="tp_cat_text" placeholder="operations">'
        +'<div class="text-xs text-gray-500 mt-1">The category list could not be read — type the slug. It is required (the column is NOT NULL).</div>')
    +'</div>'
    +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Description</label>'
    +'<textarea class="input" id="tp_desc" rows="2" placeholder="What this blueprint is for"></textarea></div>'
    +'<div class="flex items-center justify-between mt-4 mb-2"><span class="text-xs font-bold text-gray-500">STEPS</span>'
    +'<button class="btn btn-ghost btn-sm" id="tp_addstep">+ Add step</button></div>'
    +'<div id="tp_steps"></div>'
    +'<div id="tp_msg" class="text-sm mt-3"></div>'
    +'<div class="flex justify-end gap-2 mt-4"><button class="btn btn-ghost" id="tp_cancel">Cancel</button>'
    +'<button class="btn btn-primary" id="tp_save">Save Template</button></div>';
  modal.appendChild(box);document.body.appendChild(modal);
  const stepsEl=box.querySelector('#tp_steps'),msgEl=box.querySelector('#tp_msg'),saveBtn=box.querySelector('#tp_save');

  // Every field is bound into the `steps` model on input, so a RE-PAINT (add / remove / move /
  // change type / change channel) never loses what is already typed.
  const sync=()=>{
    stepsEl.querySelectorAll('[data-i][data-f]').forEach(el=>{const i=+el.getAttribute('data-i');steps[i][el.getAttribute('data-f')]=el.value;});
    stepsEl.querySelectorAll('[data-i][data-c]').forEach(el=>{const i=+el.getAttribute('data-i');steps[i].cfg=steps[i].cfg||{};steps[i].cfg[el.getAttribute('data-c')]=el.value;});
  };
  const cfgInput=(i,key,label,type,ph)=>'<div class="mt-2"><label class="block text-xs font-medium text-gray-500 mb-1">'+label+'</label>'
    +'<input class="input" '+(type?'type="'+type+'" ':'')+'data-i="'+i+'" data-c="'+key+'" placeholder="'+escHtml(ph||'')+'" '
    +'value="'+escHtml(tplCfg(steps[i])[key]==null?'':tplCfg(steps[i])[key])+'"></div>';
  const cfgArea=(i,key,label,ph)=>'<div class="mt-2"><label class="block text-xs font-medium text-gray-500 mb-1">'+label+'</label>'
    +'<textarea class="input" rows="2" data-i="'+i+'" data-c="'+key+'" placeholder="'+escHtml(ph||'')+'">'
    +escHtml(tplCfg(steps[i])[key]==null?'':tplCfg(steps[i])[key])+'</textarea></div>';
  const cfgSelect=(i,key,label,opts,cur)=>'<div class="mt-2"><label class="block text-xs font-medium text-gray-500 mb-1">'+label+'</label>'
    +'<select class="input" data-i="'+i+'" data-c="'+key+'">'
    +opts.map(o=>'<option value="'+escHtml(o[0])+'"'+(String(cur)===String(o[0])?' selected':'')+'>'+escHtml(o[1])+'</option>').join('')
    +'</select></div>';

  // Per-step-type configuration. The fields are the ones the engine's executor for that type reads
  // (`src/execution.rs`), so a saved step is runnable, not just stored.
  const cfgFields=(i)=>{
    const s=steps[i],c=tplCfg(s);
    let out='<div class="mt-2"><label class="block text-xs font-medium text-gray-500 mb-1">Description (optional)</label>'
      +'<input class="input" data-i="'+i+'" data-f="desc" placeholder="What this step does" value="'+escHtml(s.desc||'')+'"></div>';
    switch(s.type){
      case 'data-card':
        out+=cfgInput(i,'widget_name','Widget name — which dashboard widget feeds this run','text','Leads this week');break;
      case 'ai-action':
        out+=cfgSelect(i,'provider','Provider — the one whose key this step runs on',AI_PROVIDER_SLOTS,c.provider||'');
        out+=cfgArea(i,'prompt','Prompt','Summarise the incoming lead and draft a reply');break;
      case 'notify': {
        const chan=String(c.channel||vocab.channels[0]||'webhook');
        out+=cfgSelect(i,'channel','Channel — only the channels this install can deliver on',vocab.channels.map(x=>[x,NOTIFY_CHANNEL_LABELS[x]||x]),chan);
        if(chan==='webhook'){
          out+=cfgInput(i,'recipient','Webhook URL','text','https://hooks.example.com/incoming');
          out+=cfgArea(i,'message','Message (optional)','The workflow ran');
        }else{
          const scope=String(c.recipient_scope||vocab.scopes[0]||'all_users');
          out+=cfgSelect(i,'recipient_scope',"Recipient — your account's own people only",vocab.scopes.map(x=>[x,NOTIFY_SCOPE_LABELS[x]||x]),scope);
          if(scope==='user'){
            out+=cfgSelect(i,'recipient_user_id','Account user',vocab.people.map(p=>[p.user_id,(p.name||p.email)+(p.billing_contact?' — billing contact':'')+(chan==='sms'&&!p.has_phone?' (no phone)':'')]),c.recipient_user_id||'');
            if(!vocab.people.length)out+='<div class="text-xs text-gray-500 mt-1">No people on this account yet.</div>';
          }
          if(chan==='email')out+=cfgInput(i,'subject','Subject','text','WorkflowSwift notification');
          out+=cfgArea(i,'message','Message','The workflow ran');
        }
        break;
      }
      case 'delay': case 'wait':
        out+=cfgInput(i,'duration_seconds','Wait (seconds)','number','60');break;
      case 'fork':
        out+=cfgArea(i,'branches','Branches (one per line)','branch-a');break;
      case 'http-request': case 'action':
        out+=cfgSelect(i,'method','Method',[['GET','GET'],['POST','POST'],['PUT','PUT'],['PATCH','PATCH'],['DELETE','DELETE']],c.method||'POST');
        out+=cfgInput(i,'url','URL — called inside this run, as your account','text','https://api.example.com/lead');break;
      case 'webhook':
        out+=cfgInput(i,'url','Webhook URL','text','https://hooks.example.com/incoming');break;
      case 'render_video': case 'render_image': case 'render_audio':
        out+=cfgInput(i,'provider','Provider','text','heygen');
        out+=cfgInput(i,'endpoint','Endpoint','text','https://api.provider.com/render');break;
      default: break;
    }
    return out;
  };

  const stepRow=(i)=>{
    const s=steps[i];
    let typeOpts='';
    [['Core step types',STEP_TYPES],['More',STEP_TYPES_EXTRA]].forEach(g=>{
      typeOpts+='<optgroup label="'+g[0]+'">'+g[1].map(t=>'<option value="'+t.k+'"'+(t.k===s.type?' selected':'')+'>'+t.label+'</option>').join('')+'</optgroup>';
    });
    const head='<div class="flex items-center gap-2"><span class="text-xs font-bold" style="min-width:16px">'+(i+1)+'</span>'
      +'<select class="input" data-i="'+i+'" data-f="type" style="max-width:200px">'+typeOpts+'</select>'
      +'<input class="input" data-i="'+i+'" data-f="name" placeholder="Step name (e.g. Fetch this week\'s leads)" value="'+escHtml(s.name||'')+'">'
      +'<button class="btn btn-sm btn-ghost" data-mv="'+i+'" data-dir="-1"'+(i===0?' disabled':'')+' title="Move up">↑</button>'
      +'<button class="btn btn-sm btn-ghost" data-mv="'+i+'" data-dir="1"'+(i===steps.length-1?' disabled':'')+' title="Move down">↓</button>'
      +'<button class="btn btn-sm btn-danger" data-rm="'+i+'" title="Remove this step">✕</button></div>';
    let note='';
    if(i===0){
      note='<div class="text-xs mt-1 '+(s.type==='data-card'?'text-gray-500':'text-red-500')+'">'
        +(s.type==='data-card'?"Step 1 — the Data Card that pulls the run's data."
          :'Step 1 must be a Data Card: install copies these steps into a new workflow, and the API refuses a template that would open with anything else.')+'</div>';
    }else if(stepTypeHint(s.type)){note='<div class="text-xs text-gray-500 mt-1">'+escHtml(stepTypeHint(s.type))+'</div>';}
    return '<div class="card" style="padding:10px;margin-bottom:8px;border:1px solid #e5e7eb">'+head+note+cfgFields(i)+'</div>';
  };

  const bindRows=()=>{
    stepsEl.querySelectorAll('[data-i][data-f]').forEach(el=>{
      const on=()=>{const i=+el.getAttribute('data-i');steps[i][el.getAttribute('data-f')]=el.value;};
      el.oninput=on;el.onchange=on;});
    stepsEl.querySelectorAll('[data-i][data-c]').forEach(el=>{
      const on=()=>{const i=+el.getAttribute('data-i');steps[i].cfg=steps[i].cfg||{};steps[i].cfg[el.getAttribute('data-c')]=el.value;};
      el.oninput=on;el.onchange=on;});
    // The three controls whose VALUE changes the fields below them re-paint: a step's type, and a
    // Notify step's channel and recipient scope.
    stepsEl.querySelectorAll('[data-f="type"],[data-c="channel"],[data-c="recipient_scope"]').forEach(el=>{
      el.onchange=()=>{sync();paint();};});
    stepsEl.querySelectorAll('[data-mv]').forEach(b=>b.onclick=()=>{
      sync();const i=+b.getAttribute('data-mv'),j=i+(+b.getAttribute('data-dir'));
      if(j<0||j>=steps.length)return;const swap=steps[i];steps[i]=steps[j];steps[j]=swap;paint();});
    stepsEl.querySelectorAll('[data-rm]').forEach(b=>b.onclick=()=>{
      sync();steps.splice(+b.getAttribute('data-rm'),1);paint();});
  };
  const paint=()=>{stepsEl.innerHTML=steps.map((s,i)=>stepRow(i)).join('');bindRows();};

  box.querySelector('#tp_cancel').onclick=()=>modal.remove();
  box.querySelector('#tp_addstep').onclick=()=>{sync();steps.push({type:'manual',name:'',desc:'',cfg:{}});paint();};
  saveBtn.onclick=async()=>{
    sync();
    const name=box.querySelector('#tp_name').value.trim();
    const catEl=box.querySelector('#tp_cat')||box.querySelector('#tp_cat_text');
    const cat=catEl?catEl.value.trim():'';
    const desc=box.querySelector('#tp_desc').value.trim();
    const problems=[];
    if(!name)problems.push('Give the template a name.');
    if(!cat)problems.push('Pick a category — the column is required.');
    if(!steps.length)problems.push('Add at least one step: POST /templates requires `steps`, and install refuses an empty template.');
    steps.forEach((s,i)=>{
      if(!String(s.name||'').trim())problems.push('Step '+(i+1)+' needs a name.');
      if(s.type==='ai-action'&&!String(tplCfg(s).provider||'').trim())problems.push('Step '+(i+1)+' (AI Action) must name a provider.');
      if(s.type==='notify'&&!String(tplCfg(s).channel||'').trim())problems.push('Step '+(i+1)+' (Notify) must name a channel.');
    });
    if(steps.length&&steps[0].type!=='data-card')problems.push('Step 1 must be a Data Card — move the Data Card to the top.');
    if(problems.length){msgEl.innerHTML=problems.map(p=>'<div class="text-red-500">• '+escHtml(p)+'</div>').join('');return}
    msgEl.innerHTML='';
    const payload={name:name,category:cat,steps:steps.map((s,i)=>{
      const cfg={};
      Object.keys(tplCfg(s)).forEach(k=>{
        const v=tplCfg(s)[k];
        if(v===undefined||v===null||String(v).trim()==='')return;
        if(k==='branches')cfg[k]=String(v).split('\n').map(x=>x.trim()).filter(Boolean);
        else if(k==='duration_seconds'){const n=Number(v);cfg[k]=Number.isFinite(n)?n:String(v);}
        else cfg[k]=v;
      });
      const step={step_type:s.type,name:String(s.name).trim(),sort_order:i,config:cfg};
      if(String(s.desc||'').trim()!=='')step.description=String(s.desc).trim();
      return step;
    })};
    if(desc!=='')payload.description=desc;
    saveBtn.disabled=true;
    const r=await api('/templates',{method:'POST',body:JSON.stringify(payload)});
    saveBtn.disabled=false;
    if(r){showMsg('Template created with '+payload.steps.length+' step(s)');modal.remove();if(onSaved)onSaved();}
    else msgEl.innerHTML='<div class="text-red-500">The API refused it: '+escHtml(LAST_ERR||'request failed')+'</div>';
  };
  paint();
}

// --- Dashboard ---
