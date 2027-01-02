// CoreSwift Sync — two-column field mapper (kanban t_addbe2d6, contract §8).
//
// Left column = THIS app's lead/event fields; right column = the destination's LIVE fields (proxied
// from the CoreSwift hub GET /api/external/contact-fields — never hardcoded). Save writes ONE
// document into accounts.settings.coreswift_sync via the existing PUT /integrations/coreswift/sync.
// The header reads "Connected to <workspace>" (hub whoami) or the refusal sentence — never a bare 500.

// The source field a WorkflowSwift capture can produce, in the exact vocabulary the normaliser
// accepts (coreswift_external::sync_settings_from_value): name | full_name | email | phone | company
// | field:<answer key>.
const CORESWIFT_SOURCE_FIELDS=[
  ['name','Full name'],
  ['full_name','Full name (alt)'],
  ['email','Email'],
  ['phone','Phone'],
  ['company','Company'],
];

async function renderCoreswiftSync(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-1">CoreSwift Sync</h2>'
    +'<p class="text-sm text-gray-500 mb-4">Send captured leads into CoreSwift, and fold this app\'s lead/event fields onto the CRM\'s own live fields.</p>'
    +'<div id="cs_conn" class="mb-4"></div><div id="cs_body"></div></div>';
  const connBox=c.querySelector('#cs_conn'), bodyBox=c.querySelector('#cs_body');

  const status=await api('/integrations/coreswift/status');
  const connected=!!(status&&status.connected);
  const sync=(status&&status.sync)||{enabled:false,list_id:null,tags:[],mapping:[]};

  if(!connected){
    connBox.innerHTML='<div class="rounded border border-amber-300 bg-amber-50 px-3 py-2 text-sm text-amber-800">'
      +'CoreSwift is not connected. Store your CoreSwift API key under <b>Integrations &rarr; Provider Keys</b>, then return here to switch on sync and map fields.</div>';
    bodyBox.innerHTML='<p class="text-gray-400 text-sm">Field mapping needs a live CoreSwift connection — the destination fields are read from your CRM, never hardcoded.</p>';
    return;
  }

  const [who, fields, lists]=await Promise.all([
    api('/integrations/coreswift/whoami'),
    api('/integrations/coreswift/fields'),
    api('/integrations/coreswift/lists'),
  ]);

  const wsName=(who&&(who.name||who.slug))||String(status.base_url||'CoreSwift');
  connBox.innerHTML='<div class="rounded border border-emerald-300 bg-emerald-50 px-3 py-2 text-sm text-emerald-800">'
    +'Connected to <b>'+escHtml(wsName)+'</b>.</div>';

  if(!fields){
    bodyBox.innerHTML='<div class="rounded border border-red-300 bg-red-50 px-3 py-2 text-sm text-red-800">'
      +'Could not read the destination fields: '+escHtml(LAST_ERR||'request failed')+'</div>';
    return;
  }
  const destFields=(Array.isArray(fields.fields))?fields.fields:[];
  if(!destFields.length){
    bodyBox.innerHTML='<p class="text-sm text-gray-500">CoreSwift answered with no contact fields yet, so there is nothing to map. Add a custom field in CoreSwift, then reload this screen.</p>';
    return;
  }

  // Destination field vocabulary: option value = the field KEY, label = the human label.
  const destByKey={};
  destFields.forEach(f=>{ destByKey[String(f.key).toLowerCase()]=f; });
  const destOpts=destFields.map(f=>'<option value="'+escHtml(f.key)+'">'+escHtml(f.label||f.key)+'</option>').join('');
  // Resolve a saved `to` to today's key (case-insensitive on key AND label), so a rule aimed at
  // the label "Employee Count" still selects the current "employee count" key after a reload.
  function destKeyFor(to){
    if(!to)return '';
    const t=String(to).trim().toLowerCase();
    if(destByKey[t])return destByKey[t].key;
    for(const f of destFields){ if(String(f.label||'').trim().toLowerCase()===t)return f.key; }
    return '';
  }

  const listRows=(lists&&Array.isArray(lists.items))?lists.items:((lists&&Array.isArray(lists.lists))?lists.lists:[]);
  const listOpts='<option value="">No list — into the CRM only</option>'
    +listRows.map(l=>'<option value="'+escHtml(l.id)+'">'+escHtml(l.name||l.id)+'</option>').join('');

  bodyBox.innerHTML=''
    +'<div class="flex items-center gap-3 mb-5"><label class="flex items-center gap-2 text-sm font-medium">'
    +'<input type="checkbox" id="cs_enabled" class="h-4 w-4"> Send captured leads into CoreSwift</label></div>'
    +'<div class="grid grid-cols-1 md:grid-cols-2 gap-4 mb-5">'
    +'<div><label class="block text-xs font-medium text-gray-500 mb-1">Target list</label>'
    +'<select id="cs_list" class="input w-full">'+listOpts+'</select></div>'
    +'<div><label class="block text-xs font-medium text-gray-500 mb-1">Tags (comma-separated)</label>'
    +'<input id="cs_tags" class="input w-full" placeholder="vip, webinar"></div></div>'
    +'<h3 class="text-sm font-semibold mb-2">Field mapping</h3>'
    +'<p class="text-xs text-gray-400 mb-3">For each row, pick a WorkflowSwift field on the left and the CoreSwift field it should land in on the right. Rows left empty are ignored on save.</p>'
    +'<table class="table"><thead><tr><th>WorkflowSwift field</th><th>CoreSwift field</th><th></th></tr></thead>'
    +'<tbody id="cs_rows"></tbody></table>'
    +'<button class="btn btn-ghost btn-sm mt-2" id="cs_add">+ Add mapping</button>'
    +'<div class="mt-5 flex items-center gap-3"><button class="btn btn-primary" id="cs_save">Save</button>'
    +'<button class="btn btn-ghost" id="cs_push" title="POST /integrations/coreswift/push — send the most recently captured lead to CoreSwift now (manual fallback)">Push last captured lead</button>'
    +'<span id="cs_status" class="text-sm text-gray-500"></span></div>';

  const enabledEl=bodyBox.querySelector('#cs_enabled');
  const listEl=bodyBox.querySelector('#cs_list');
  const tagsEl=bodyBox.querySelector('#cs_tags');
  const rowsBox=bodyBox.querySelector('#cs_rows');
  const saveBtn=bodyBox.querySelector('#cs_save');
  const statusEl=bodyBox.querySelector('#cs_status');

  enabledEl.checked=!!sync.enabled;
  listEl.value=sync.list_id||'';
  tagsEl.value=(sync.tags||[]).join(', ');

  // A saved `to` that is no longer in the live catalogue must still be offered, or a re-save would
  // silently drop the rule. Add it as a "(saved)" option on its own select.
  function rowDestOpts(to){
    const k=destKeyFor(to);
    if(k)return {opts:destOpts, key:k};
    if(to)return {opts:'<option value="'+escHtml(to)+'">'+escHtml(to)+' (saved)</option>'+destOpts, key:to};
    return {opts:destOpts, key:''};
  }

  function addRow(from, to){
    const tr=document.createElement('tr');
    const tdSrc=document.createElement('td');
    const srcSel=document.createElement('select');
    srcSel.className='input w-full';
    srcSel.innerHTML='<option value="">—</option>'
      +CORESWIFT_SOURCE_FIELDS.map(s=>'<option value="'+escHtml(s[0])+'">'+escHtml(s[1])+'</option>').join('')
      +'<option value="__custom__">Custom field (field:…)</option>';
    const customInp=document.createElement('input');
    customInp.className='input w-full mt-1'; customInp.placeholder='answer key'; customInp.style.display='none';
    tdSrc.appendChild(srcSel); tdSrc.appendChild(customInp);

    const tdDst=document.createElement('td');
    const destSel=document.createElement('select');
    destSel.className='input w-full';
    const dres=rowDestOpts(to);
    destSel.innerHTML=dres.opts; destSel.value=dres.key;
    tdDst.appendChild(destSel);

    const tdRm=document.createElement('td');
    const rm=document.createElement('button');
    rm.className='btn btn-ghost btn-sm'; rm.textContent='×'; rm.title='Remove this mapping';
    rm.onclick=()=>tr.remove();
    tdRm.appendChild(rm);

    srcSel.onchange=()=>{ customInp.style.display=(srcSel.value==='__custom__'?'':'none'); };

    if(from&&from.indexOf('field:')===0){ srcSel.value='__custom__'; customInp.value=from.slice(6); customInp.style.display=''; }
    else srcSel.value=from||'';

    tr.appendChild(tdSrc); tr.appendChild(tdDst); tr.appendChild(tdRm);
    rowsBox.appendChild(tr);
  }

  const mapping=sync.mapping||[];
  (mapping.length?mapping:[{}]).forEach(m=>addRow(m.from, m.to));
  bodyBox.querySelector('#cs_add').onclick=()=>addRow('','');

  saveBtn.onclick=async()=>{
    statusEl.textContent='';
    const mappingOut=[];
    rowsBox.querySelectorAll('tr').forEach(tr=>{
      const sel=tr.querySelectorAll('select');
      const src=sel[0].value, dst=sel[1].value;
      let from=src;
      if(src==='__custom__'){
        const key=tr.querySelector('input').value.trim();
        if(!key)return;
        from='field:'+key;
      }
      if(!from||!dst)return;
      mappingOut.push({from:from,to:dst});
    });
    const tags=tagsEl.value.split(',').map(s=>s.trim()).filter(Boolean);
    saveBtn.disabled=true; statusEl.textContent='Saving…';
    const r=await api('/integrations/coreswift/sync',{method:'PUT',body:JSON.stringify({
      enabled:enabledEl.checked, list_id:listEl.value, tags:tags, mapping:mappingOut,
    })});
    saveBtn.disabled=false;
    if(r){
      const n=(r.sync&&r.sync.mapping)?r.sync.mapping.length:0;
      showMsg('CoreSwift sync saved');
      statusEl.textContent='Saved — '+n+' mapping rule'+(n===1?'':'s')+'.';
    }else{
      statusEl.textContent='Save failed: '+(LAST_ERR||'request failed');
      showMsg(statusEl.textContent,'error');
    }
  };

  // Manual fallback push (POST /integrations/coreswift/push, kanban t_dc2421bc): sends the most
  // recently captured lead for this account. A refusal names its cause (no lead captured yet, or
  // CoreSwift's own reason).
  const pushBtn=bodyBox.querySelector('#cs_push');
  if(pushBtn)pushBtn.onclick=async()=>{
    if(!confirm('Push the most recently captured lead for this account to CoreSwift now?'))return;
    pushBtn.disabled=true; statusEl.textContent='Pushing…';
    const r=await api('/integrations/coreswift/push',{method:'POST',body:'{}'});
    pushBtn.disabled=false;
    if(r){
      const c=(r&&r.contact)||{};
      statusEl.textContent='Pushed '+(c.name||c.email||'the last captured lead')+' to CoreSwift ('+(r.status||'ok')+').';
      showMsg(statusEl.textContent);
    }else{
      statusEl.textContent='Push failed: '+(LAST_ERR||'request failed');
      showMsg(statusEl.textContent,'error');
    }
  };
}
