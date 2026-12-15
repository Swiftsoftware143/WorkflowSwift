"use strict";
// Library > Legal — the per-account Legal Library (David fleet standard 2026-12-15).
//
// One screen over `legal_documents`: list every doc kind, edit the account default in place, and
// present the resolved text the way the fleet rule says — a plain LINK to the ONE shared legal page
// for admin/portfolio accounts, a POP-UP at the point of use for every other account. The resolved
// text the pop-up shows is the SAME text the email footer carries (one resolver, no copy).

function renderLegalLibrary(c){
  const card=h('div',{className:'card'});
  card.appendChild(h('h2',{className:'text-xl font-bold mb-1'},'Legal Library'));
  card.appendChild(h('p',{className:'text-sm text-gray-500 mb-4'},
    'Your campaign rules, privacy policy, GDPR and cookie text are stored ONCE here. '+
    'Every workflow and every email footer reads them at send time — edit once, and every '+
    'surface that still points at the default updates at once. A workflow can carry its own '+
    'override without touching the default.'));
  const list=h('div',{});
  card.appendChild(list);
  card.appendChild(h('p',{className:'text-xs text-gray-400 mt-3'},
    'New campaigns and emails inherit these defaults automatically — nothing is copy-pasted.'));
  c.appendChild(card);

  const load=async()=>{
    list.innerHTML='';
    list.appendChild(h('div',{className:'text-sm text-gray-500'},'loading…'));
    const d=await api('/legal-library');
    if(!d){ list.innerHTML=''; list.appendChild(h('div',{className:'text-sm text-red-500'},'Could not load the Legal Library ('+(LAST_ERR||'request failed')+').')); return; }
    list.innerHTML='';
    const useLink=showAdminTab()||d.is_portfolio;
    (d.items||[]).forEach(it=>{
      const row=h('div',{className:'border rounded-lg p-3 mb-2',style:'border-color:#e5e7eb'});
      const head=h('div',{className:'flex items-center justify-between gap-2 mb-1'});
      head.appendChild(h('div',{className:'font-semibold text-sm'},it.title));
      const badges=h('div',{className:'flex items-center gap-2'});
      badges.appendChild(h('span',{className:'badge',style:'background:'+(it.stored?'#ecfdf5':'#fef3c7')+';color:'+(it.stored?'#065f46':'#92400e')},it.stored?'stored':'sample'));
      if(it.ack_line)badges.appendChild(h('span',{className:'badge',style:'background:#eef2ff;color:#3730a3'},'ack line set'));
      head.appendChild(badges);
      row.appendChild(head);
      row.appendChild(h('div',{className:'text-xs text-gray-500 mb-2 line-clamp-2'},(it.body||'(empty)').slice(0,160)+(it.body&&it.body.length>160?'…':'')));
      const btns=h('div',{className:'flex items-center gap-2'});
      if(useLink){
        const url='/api/v1/legal/'+encodeURIComponent(it.slug)+'?account_id='+encodeURIComponent(d.account_id);
        btns.appendChild(h('a',{className:'btn btn-sm btn-outline',href:url,target:'_blank',rel:'noopener',style:'text-decoration:none'},'View shared page ↗'));
      }else{
        btns.appendChild(h('button',{className:'btn btn-sm btn-outline',onclick:()=>openLegalPopup(it)},'View'));
      }
      btns.appendChild(h('button',{className:'btn btn-sm',onclick:()=>editDoc(it)},'Edit'));
      row.appendChild(btns);
      list.appendChild(row);
    });
  };
  load();
}

// A POP-UP at the point of use (the non-portfolio presentation). A bare overlay, no navigation —
// closing it returns the user to the exact screen they were on.
function openLegalPopup(it){
  const overlay=h('div',{style:'position:fixed;inset:0;background:rgba(15,23,42,.5);display:flex;align-items:center;justify-content:center;z-index:100;padding:20px'});
  const box=h('div',{style:'background:#fff;color:#111;border-radius:12px;max-width:560px;width:100%;max-height:80vh;overflow:auto;box-shadow:0 20px 50px rgba(0,0,0,.3)'});
  const body=h('div',{style:'padding:24px'});
  body.appendChild(h('h3',{style:'font-size:1.1rem;font-weight:700;margin:0 0 4px'},it.title));
  body.appendChild(h('div',{style:'font-size:12px;color:#94a3b8;margin-bottom:14px'},it.source==='sample'?'Sample text — edit to make it your own.':'Your account default.'));
  body.appendChild(h('div',{style:'white-space:pre-wrap;font-size:14px;line-height:1.6'},it.body||'(no text set)'));
  if(it.ack_line)body.appendChild(h('p',{style:'font-size:13px;color:#4f46e5;margin:16px 0 0;padding-top:12px;border-top:1px solid #eef2f7'},it.ack_line));
  const close=h('button',{className:'btn w-full',style:'margin-top:20px',onclick:()=>overlay.remove()},'Close');
  body.appendChild(close);
  box.appendChild(body);
  overlay.appendChild(box);
  overlay.addEventListener('click',(e)=>{ if(e.target===overlay)overlay.remove(); });
  document.body.appendChild(overlay);
}

function editDoc(it){
  const overlay=h('div',{style:'position:fixed;inset:0;background:rgba(15,23,42,.5);display:flex;align-items:center;justify-content:center;z-index:100;padding:20px'});
  const box=h('div',{style:'background:#fff;color:#111;border-radius:12px;max-width:600px;width:100%;max-height:85vh;overflow:auto;box-shadow:0 20px 50px rgba(0,0,0,.3)'});
  const body=h('div',{style:'padding:24px'});
  body.appendChild(h('h3',{style:'font-size:1.1rem;font-weight:700;margin:0 0 2px'},'Edit '+it.title));
  body.appendChild(h('p',{style:'font-size:12px;color:#94a3b8;margin:0 0 14px'},'This is the ACCOUNT default — every workflow and email that has not set its own override follows it.'));
  const f=h('div',{className:'space-y-3'});
  const titleEl=h('input',{className:'input',value:it.title,placeholder:'Title'});
  const bodyEl=h('textarea',{className:'input',rows:8,placeholder:'Body text'},it.body||'');
  const ackEl=h('input',{className:'input',value:it.ack_line||'',placeholder:'Acknowledgement line (optional — shown beside a checkbox / in the email footer)'});
  f.appendChild(h('label',{className:'block text-xs font-semibold text-gray-600'},'Title')); f.appendChild(titleEl);
  f.appendChild(h('label',{className:'block text-xs font-semibold text-gray-600'},'Body')); f.appendChild(bodyEl);
  f.appendChild(h('label',{className:'block text-xs font-semibold text-gray-600'},'Acknowledgement line')); f.appendChild(ackEl);
  body.appendChild(f);
  const err=h('div',{className:'text-sm text-red-500',style:'margin-top:10px'});
  body.appendChild(err);
  const btns=h('div',{className:'flex gap-2',style:'margin-top:16px'});
  btns.appendChild(h('button',{className:'btn flex-1',onclick:async()=>{
    const saved=await api('/legal-library/'+encodeURIComponent(it.doc_key),{method:'PUT',body:JSON.stringify({title:titleEl.value.trim()||it.title,body:bodyEl.value,ack_line:(ackEl.value.trim()||null)})});
    if(!saved){ err.textContent='Could not save: '+(LAST_ERR||'request failed'); return; }
    overlay.remove(); showMsg('Saved — every surface still pointing at the default now carries the new text.','success'); renderApp();
  }},'Save'));
  btns.appendChild(h('button',{className:'btn btn-ghost',onclick:()=>overlay.remove()},'Cancel'));
  body.appendChild(btns);
  box.appendChild(body);
  overlay.appendChild(box);
  overlay.addEventListener('click',(e)=>{ if(e.target===overlay)overlay.remove(); });
  document.body.appendChild(overlay);
}
