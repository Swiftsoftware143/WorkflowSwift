"use strict";
function renderSupportQueue(c){
  const card=h('div',{className:'card'});
  card.appendChild(h('h2',{className:'text-xl font-bold mb-2'},'Support tickets'));
  card.appendChild(h('p',{className:'text-sm text-gray-500 mb-4'},
    'Every ticket any account has filed, newest first. Write the answer and press Send — the '
    +'customer reads that sentence on their own Tickets screen and is emailed that the request '
    +'moved. Plan and credit requests are resolved on Plan Requests, where the account is '
    +'actually moved onto the tier it asked for.'));
  const bar=h('div',{className:'flex items-center gap-3 mb-3'});
  const note=h('span',{className:'text-xs text-gray-500'},'loading…');
  bar.appendChild(h('button',{className:'btn btn-sm btn-outline',onClick:()=>load()},'Refresh'));
  bar.appendChild(note);
  card.appendChild(bar);
  const body=h('div',{});
  card.appendChild(body);
  c.appendChild(card);

  const isOpen=t=>!/^(closed|resolved|done)$/i.test(String((t&&t.status)||'open'));

  async function load(){
    note.textContent='loading…';
    while(body.firstChild)body.removeChild(body.firstChild);
    const r=await api('/admin/tickets?per_page=200');
    if(r===null){
      note.textContent='';
      body.appendChild(h('div',{className:'text-sm text-red-600'},
        'Could not read the queue: '+(LAST_ERR||'request failed')));
      return;
    }
    const rows=((r&&(r.items||r.tickets))||[]).slice()
      .sort((x,y)=>String(y.created_at||'').localeCompare(String(x.created_at||'')));
    note.textContent=rows.length+' ticket(s) — '+rows.filter(isOpen).length+' still open';
    if(!rows.length){
      body.appendChild(h('div',{className:'text-sm text-gray-500'},
        'No tickets yet. An account files one from its own Tickets screen.'));
      return;
    }
    rows.forEach(t=>{
      const box=h('div',{className:'card',style:'margin-bottom:10px'});
      const head=h('div',{className:'flex items-center justify-between mb-1'});
      const who=(t.account_name||'(unknown account)');
      const harness=String(t.account_probe||'').trim();
      head.appendChild(h('div',{className:'font-semibold text-sm'},
        who+' — '+String(t.subject||'')+(harness?' (harness)':'')));
      head.appendChild(h('span',{className:'badge '+(isOpen(t)?'badge-yellow':'badge-green')},
        String(t.status||'open')));
      box.appendChild(head);
      if(t.description){
        box.appendChild(h('div',{className:'text-xs text-gray-600',
          style:'white-space:pre-wrap;margin-bottom:6px'},String(t.description)));
      }
      if(t.reply){
        box.appendChild(h('div',{className:'text-xs',
          style:'background:#f0fdf4;color:#166534;border-left:3px solid #22c55e;padding:6px 8px;border-radius:6px;margin-bottom:6px'},
          'Our answer: '+String(t.reply)));
      }
      if(isOpen(t)){
        const ta=h('textarea',{rows:'2',placeholder:'Write the answer the customer will read',
          style:'width:100%;font-size:12px;padding:6px;border:1px solid #e5e7eb;border-radius:6px'});
        ta.value=t.reply||'';
        box.appendChild(ta);
        const send=h('button',{className:'btn btn-sm btn-outline',style:'margin-top:6px'},'Send answer');
        send.onclick=async()=>{
          const txt=String(ta.value||'').trim();
          if(!txt){ showMsg('Write the answer first','error'); return; }
          send.disabled=true; send.textContent='Sending…';
          const ok=await api('/admin/tickets/'+encodeURIComponent(t.id),
            {method:'PUT',body:JSON.stringify({status:'resolved',reply:txt})});
          if(ok===null){
            send.disabled=false; send.textContent='Send answer';
            showMsg('Could not save that answer: '+(LAST_ERR||'request failed'),'error');
            return;
          }
          showMsg(ok&&ok.reply_saved
            ? 'Answer saved — the customer reads it on their Tickets screen'
            : 'Saved');
          load();
        };
        box.appendChild(send);
      }
      body.appendChild(box);
    });
  }
  load();
}

// --- Templates (kanban t_be118f36) ----------------------------------------------------------
// HAND-WRITTEN, not renderCRUD, for the same reason Integration Targets is: a template is not a
// flat row of text. `POST /api/v1/templates` REQUIRES `steps: Vec<TemplateStep>` — measured live
// 2026-10-14: this console's old Add body `{name,category,description}` answered
// `422 Failed to deserialize the JSON body into the target type: missing field `steps`` — while
// `{…, steps: []}` answered 201. The console had NO step editor at all (`GET /templates/{id}/steps`
// is read-only; the only step writers are import/export), so a template created from here could only
// ever be an empty shell — which is why `+ Add` was WITHDRAWN rather than shipped as a button that
// cannot work. This is the step editor that closes it: a template is authored WITH its steps — add,
// name, configure, move up/down, remove — and the panel refuses to save the empty shell the API
// would happily store and `POST /templates/{id}/install` would later refuse ("Template has no
// steps").
//
// The step-1 rule is stated on the step itself, not discovered at Save: the API refuses a template
// whose lowest `sort_order` is not a Data Card ("...would be step 1 of the workflow this template
// installs") because install copies these steps into a new workflow verbatim, and the Builder
// refuses a workflow that opens with anything else.
//
// Two vocabularies are READ, never written here, because the app owns them:
//  * step types — exactly the types the engine can execute (`src/execution.rs`
//    EXECUTABLE_STEP_TYPES; the same arrays www-app's Builder offers, and the app-side test
//    `the_console_picker_offers_only_executable_step_types` now pins BOTH consoles to it). A step
//    type with no executor is a step that silently does nothing.
//  * Notify channels — built from `GET /notify/channels`, the channels THIS install can deliver on.
//    `email`/`sms` are fail-closed until the matching sender exists under Admin > Settings, and the
//    write path refuses a step that names one of them without a sender.
