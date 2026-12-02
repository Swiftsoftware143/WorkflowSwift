"use strict";
async function renderWorkspaces(c){
  c.innerHTML='';
  const list = await wsLoad();
  const cur = wsSanity();
  const canManage = (()=>{ const r=String((ME&&ME.role)||''); return ['user','company_admin','admin','super_admin','agency_admin'].indexOf(r)>=0; })();
  c.appendChild(h('h2',{style:'font-size:20px;font-weight:700;margin-bottom:4px'},'Workspaces'));
  c.appendChild(h('p',{style:'font-size:13px;color:#64748b;margin-bottom:14px'},
    'Each workspace keeps its own workflows, leads and dashboards. Switch between them from the sidebar.'));
  const card=h('div',{className:'card'});
  card.appendChild(h('h3',{style:'font-size:15px;font-weight:600;margin-bottom:10px'},'Your workspaces'));
  const table=h('table',{className:'table',style:'width:100%','data-workspaces-table':'1'});
  const thead=h('thead'); const htr=h('tr');
  ['Name','Default','Active','Actions'].forEach(t=>htr.appendChild(h('th',{},t)));
  thead.appendChild(htr); table.appendChild(thead);
  const tbody=h('tbody');
  if(!list.length){
    const tr=h('tr'); const td=h('td',{colspan:'4',style:'text-align:center;color:#94a3b8;padding:18px'},'No workspaces yet.');
    tr.appendChild(td); tbody.appendChild(tr);
  }
  list.forEach(w=>{
    const tr=h('tr',{'data-workspace-row':w.id});
    tr.appendChild(h('td',{'data-ws-name':w.id},h('strong',{},w.name)));
    tr.appendChild(h('td',{},w.is_default?h('span',{className:'badge',style:'background:#dbeafe;color:#1e40af'},'Default'):h('span',{style:'color:#94a3b8'},'\u2014')));
    tr.appendChild(h('td',{},String(w.id)===String(cur)?h('span',{className:'badge',style:'background:#d1fae5;color:#065f46'},'Active'):h('span',{style:'color:#94a3b8'},'\u2014')));
    const act=h('td',{style:'text-align:right;white-space:nowrap'});
    if(String(w.id)!==String(cur)) act.appendChild(h('button',{className:'btn btn-sm',type:'button',onclick:()=>wsSwitchTo(w.id)},'Switch to'));
    if(canManage) act.appendChild(h('button',{className:'btn btn-sm btn-ghost',type:'button',style:'margin-left:6px',
      onclick:()=>{
        const cell=tr.querySelector('[data-ws-name="'+w.id+'"]'); if(!cell) return;
        cell.innerHTML='';
        const inp=h('input',{className:'input',id:'ws-rename-input',style:'max-width:240px',value:w.name});
        inp.addEventListener('keydown',e=>{ if(e.key==='Enter') doRename(w.id); });
        cell.appendChild(inp);
        cell.appendChild(h('button',{className:'btn btn-sm',type:'button',style:'margin-left:6px',onclick:()=>doRename(w.id)},'Save'));
        cell.appendChild(h('button',{className:'btn btn-sm btn-ghost',type:'button',style:'margin-left:4px',onclick:()=>renderApp()},'Cancel'));
        inp.focus();
      }},'Rename'));
    if(canManage&&!w.is_default) act.appendChild(h('button',{className:'btn btn-sm btn-ghost',type:'button',style:'margin-left:6px',
      onclick:async()=>{
        const r=await api('/workspaces/'+encodeURIComponent(w.id)+'/default',{method:'POST'});
        if(!r){ showMsg('Could not change the default: '+(LAST_ERR||'failed'),'error'); return; }
        WS_CACHE=null; showMsg('Default workspace changed','success'); renderApp();
      }},'Make default'));
    if(canManage&&list.length>1) act.appendChild(h('button',{className:'btn btn-sm btn-danger',type:'button',style:'margin-left:6px',
      onclick:async()=>{
        if(!confirm('Remove the workspace "'+w.name+'"? This cannot be undone.')) return;
        const r=await api('/workspaces/'+encodeURIComponent(w.id),{method:'DELETE'});
        if(!r){ showMsg(LAST_ERR||'Could not remove this workspace','error'); return; }
        WS_CACHE=null; showMsg('Workspace removed','success'); renderApp();
      }},'Remove'));
    tr.appendChild(act); tbody.appendChild(tr);
  });
  table.appendChild(tbody); card.appendChild(table);
  card.appendChild(h('p',{style:'font-size:12px;color:#64748b;margin-top:10px'},
    'An account always keeps at least one workspace, and the workspace you are signed into cannot be removed \u2014 switch away first. Portfolio businesses always keep their workspaces.'));
  c.appendChild(card);

  const addCard=h('div',{className:'card'});
  addCard.appendChild(h('h3',{style:'font-size:15px;font-weight:600;margin-bottom:10px'},'Add a workspace'));
  const nameIn=h('input',{className:'input',id:'ws-new-name',placeholder:'e.g. Second team',style:'max-width:320px'});
  const addBtn=h('button',{className:'btn btn-sm',type:'button',style:'margin-left:8px',
    onclick:async()=>{
      const name=String(nameIn.value||'').trim();
      if(!name){ showMsg('Give the workspace a name','error'); return; }
      const r=await api('/workspaces',{method:'POST',body:JSON.stringify({name})});
      if(!r){ showMsg(LAST_ERR||'Could not add the workspace','error'); return; }
      WS_CACHE=null; showMsg('Workspace added','success'); renderApp();
    }},'Add workspace');
  nameIn.addEventListener('keydown',e=>{ if(e.key==='Enter') addBtn.click(); });
  const row=h('div',{style:'display:flex;align-items:flex-end;gap:8px;flex-wrap:wrap'},nameIn,addBtn);
  addCard.appendChild(row);
  addCard.appendChild(h('p',{style:'font-size:12px;color:#64748b;margin-top:8px'},
    'If your plan includes a set number of workspaces, adding past it tells you to upgrade \u2014 the ceiling comes from your plan, not this screen.'));
  c.appendChild(addCard);
}

async function doRename(id){
  const inp=document.getElementById('ws-rename-input');
  const name=inp?String(inp.value||'').trim():'';
  if(!name){ showMsg('Give the workspace a name','error'); return; }
  const r=await api('/workspaces/'+encodeURIComponent(id),{method:'PATCH',body:JSON.stringify({name})});
  if(!r){ showMsg(LAST_ERR||'Could not rename the workspace','error'); return; }
  WS_CACHE=null; showMsg('Workspace renamed','success'); renderApp();
}
