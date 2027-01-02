"use strict";
function renderSurfaces(c){
  renderCRUD(c,'surfaces','Surface',['name','slug','description'],'/surfaces',['name','slug','description']);
}


// --- Plan requests (2026-10-19) --------------------------------------------------------------
// WHY THIS SCREEN EXISTS: the customer's Plan & Billing screen files "Plan request — <plan>" as a
// real ticket with source='plan_request' (POST /tickets). `GET /tickets` is TENANT-SCOPED, and this
// console's own Support > Tickets panel calls exactly that route — so the request sat inside the
// customer's workspace and the operator could not see it without impersonating them first. Measured
// live 2026-10-19: a customer filed one (201) and a super-admin session's ticket list answered 200
// without it, while /admin/tickets was 404. The super-admin read route now exists; this panel is
// its screen. Read across workspaces, act by status only — the customer's words are not editable
// from here.

function renderPlanRequests(c){
  const card=h('div',{className:'card'});
  card.appendChild(h('h2',{className:'text-xl font-bold mb-2'},'Plan requests'));
  card.appendChild(h('p',{className:'text-sm text-gray-500 mb-4'},
    'Every account that asked to move to a paid plan, or for a credit pack. Nothing is charged '
    +'when a request is filed: our team makes the switch or adds the credits on the account, then '
    +'marks the request handled here. Marking a plan request handled moves the account onto the tier '
    +'it asked for; marking a credit request handled adds the pack\u2019s credits. Either way the '
    +'customer is emailed straight away, so nobody is left waiting on an answer.'));
  const bar=h('div',{className:'flex items-center gap-3 mb-3'});
  const note=h('span',{className:'text-xs text-gray-500'},'loading…');
  const refresh=h('button',{className:'btn btn-sm btn-outline',onClick:()=>load()},'Refresh');
  // Hide the harness rows on demand. The filter is CLIENT-side over the rows already fetched, so the
  // server still returns every request and turning it on can never lose a row (cron 2026-10-20).
  const hideWrap=h('label',{className:'text-xs text-gray-600 flex items-center gap-1'});
  const hideBox=h('input',{type:'checkbox',id:'planRequestsHideHarness'});
  hideBox.addEventListener('change',()=>{
    body.querySelectorAll('tr[data-probe="1"]').forEach(tr=>{ tr.style.display=hideBox.checked?'none':''; });
  });
  hideWrap.appendChild(hideBox); hideWrap.appendChild(document.createTextNode('Hide test-harness rows'));
  bar.appendChild(refresh); bar.appendChild(hideWrap); bar.appendChild(note);
  card.appendChild(bar);
  const body=h('div',{});
  card.appendChild(body);
  c.appendChild(card);

  async function load(){
    note.textContent='loading…';
    while(body.firstChild)body.removeChild(body.firstChild);
    // Both sources: 'plan_request' is what the console files today, 'billing' is what it filed
    // before 2026-10-20 (and what any other client may send). The server filter is an EXACT match,
    // so asking for one source makes the other invisible here.
    // THREE sources now: 'plan_request' (what the console files today), 'billing' (what it filed
    // before 2026-10-20) and 'credit_pack_request' (a Credits-screen pack ask, cron 2026-10-24).
    // The server filter is an EXACT match, so a source nobody asks for is invisible here — which is
    // why the pack ask is named explicitly instead of relying on "all tickets".
    const [a,b,cp]=await Promise.all([
      api('/admin/tickets?source=plan_request&per_page=100'),
      api('/admin/tickets?source=billing&per_page=100'),
      api('/admin/tickets?source=credit_pack_request&per_page=100'),
    ]);
    if(a===null&&b===null&&cp===null){
      note.textContent='';
      body.appendChild(h('div',{className:'text-sm text-red-600'},
        'Could not read the queue: '+(LAST_ERR||'request failed')));
      return;
    }
    const pick=x=>(x&&(x.items||x.tickets))||[];
    const seen={};
    const rows=pick(a).concat(pick(b)).concat(pick(cp)).filter(r=>{
      if(!r||!r.id) return true;
      if(seen[r.id]) return false;
      seen[r.id]=1; return true;
    }).sort((x,y)=>String(y.created_at||'').localeCompare(String(x.created_at||'')));
    // Canonical three-state queue value (2026-11-27): the server sends `queue_status`
    // (open|contacted|closed) on every admin row; fall back to the raw stored status when it is
    // absent. Anything unrecognised still reads `open` so nothing hides from the queue.
    const qs=r=>{
      const s=String((r&&r.queue_status)||(r&&r.status)||'open').trim().toLowerCase();
      if(s==='contacted'||s==='pending'||s==='in_progress') return 'contacted';
      if(/^(closed|resolved|done|solved|declined|withdrawn)$/.test(s)) return 'closed';
      return 'open';
    };
    const QSLABEL={open:'Open',contacted:'Contacted',closed:'Closed'};
    const QSBADGE={open:'badge-yellow',contacted:'badge-blue',closed:'badge-green'};
    // A TEST-HARNESS ROW IS NOT A CUSTOMER ASK. The workspace that filed it carries
    // `accounts.probe_harness` (e.g. `auto-example.invalid`), served here as `account_probe`.
    // Measured live before this: BOTH open "Upgrade request: Professional plan" rows in this queue
    // came from harness accounts, and the screen made them read as customers waiting on an answer.
    const isProbe=r=>!!String((r&&r.account_probe)||'').trim();
    const probeCount=rows.filter(isProbe).length;
    const open=rows.filter(r=>qs(r)==='open').length;
    note.textContent=rows.length+' request(s) — '+open+' still open'
      +(probeCount?' — '+probeCount+' from a test harness':'');
    if(!rows.length){
      body.appendChild(h('div',{className:'text-sm text-gray-500'},
        'No plan requests yet. A customer who presses “Request this plan” on their Plan & Billing '
        +'screen appears here with the account it came from.'));
      return;
    }
    const tbl=h('table',{className:'table',id:'planRequestsTable'});
    const head=h('tr',{});
    ['Account','Plan asked for','Request','Status','Filed',''].forEach(x=>head.appendChild(h('th',{},x)));
    tbl.appendChild(h('thead',{},head));
    const tb=h('tbody',{});
    rows.forEach(r=>{
      const tr=h('tr',{});
      if(isProbe(r)) tr.setAttribute('data-probe','1');
      const wsCell=h('td',{className:'font-medium'}, r.account_name||'(unknown account)');
      if(isProbe(r)){
        const probeBadge=h('span',{className:'badge',style:'margin-left:6px;background:#e5e7eb;color:#374151'},'harness');
        probeBadge.title='Filed by a test harness ('+String(r.account_probe)+'), not a customer';
        wsCell.appendChild(probeBadge);
      }
      tr.appendChild(wsCell);
      // The TIER, read from the request itself (cron 2026-10-20). Before this the operator had to
      // work the plan out of the subject line ("Upgrade request: Professional plan") and then go
      // switch the workspace by hand on another screen. `plan_name` is the joined catalogue name;
      // the tick-mark means the resolve has already moved the workspace onto it.
      const planTxt=(r.plan_name||r.plan_slug||'');
      const planCell=h('td',{className:'text-xs'},
        planTxt ? (planTxt + (r.plan_applied_at ? ' \u2713' : '')) : '\u2014');
      if(r.plan_applied_at) planCell.title='Already switched on '+String(r.plan_applied_at).slice(0,10);
      tr.appendChild(planCell);
      tr.appendChild(h('td',{className:'text-xs'}, r.subject||''));
      tr.appendChild(h('td',{},h('span',{className:'badge '+QSBADGE[qs(r)]},
        QSLABEL[qs(r)])));
      tr.appendChild(h('td',{className:'text-xs text-gray-500'},String(r.created_at||'').slice(0,10)));
      const td=h('td',{});
      // The queue speaks exactly three states (open → contacted → closed). Each button PUTs the
      // canonical value; the server maps `contacted` onto its own stored vocabulary. Only `closed`
      // triggers the plan/credit switch, so its feedback below is unchanged (cron 2026-10-20).
      const moveTo=(target)=>{
        const isCur=target===qs(r);
        // `h()` sets every prop via setAttribute, so a literal `disabled:false` would still read as
        // disabled (the string "false" is truthy). Only attach the attribute when it is actually true.
        const btnProps={
          className:'btn btn-sm '+(isCur?'btn':'btn-outline'),
          onClick:async()=>{
            b.disabled=true; b.textContent='Saving…';
            const ok=await api('/admin/tickets/'+r.id,{method:'PUT',body:JSON.stringify({status:target})});
            if(ok===null){
              b.disabled=false; b.textContent=QSLABEL[target];
              body.appendChild(h('div',{className:'text-sm text-red-600 mt-2'},
                'Could not update that request: '+(LAST_ERR||'request failed')));
              return;
            }
            if(target==='closed'){
              // The resolve now MOVES the workspace onto the tier it asked for, so the operator is
              // told what actually happened instead of just "saved" (cron 2026-10-20).
              const applied=!!(ok&&ok.plan_applied);
              const name=(ok&&ok.plan_name)||r.plan_name||r.plan_slug||'';
              // A pack request is fulfilled by the SAME resolve now (cron 2026-10-24): say how many
              // credits landed instead of "Marked handled", which reads as if nothing happened.
              const granted=(ok&&ok.credits_applied)||0;
              showMsg(granted
                ? ('Marked handled \u2014 '+granted+' credits added to the account'
                    +(ok.credits_balance!=null?(' (balance '+ok.credits_balance+')'):''))
                : applied
                ? ('Marked handled \u2014 the account is now on '+(name||'the requested plan'))
                : (name
                    ? ('Marked handled \u2014 that request\u2019s plan was not switched automatically; set it on the account')
                    : 'Marked handled'));
            } else {
              showMsg(target==='contacted' ? 'Marked contacted' : 'Marked open');
            }
            load();
          }
        };
        if(isCur) btnProps.disabled=true;
        const b=h('button',btnProps,QSLABEL[target]);
        td.appendChild(b);
      };
      ['open','contacted','closed'].forEach(moveTo);
      tr.appendChild(td);
      tb.appendChild(tr);
    });
    tbl.appendChild(tb);
    body.appendChild(tbl);
  }
  load();
}

// --- Support queue (2026-11-06) ---------------------------------------------------------------
// THE OPERATOR'S ANSWER. `GET /api/v1/admin/tickets` has always returned every workspace's
// tickets, but the only write was a status, so this app could not ANSWER a customer: the row went
// to "resolved" and the customer was mailed that it had been handled, with no sentence in it. The
// handler now stores `reply` on the request itself and `PUT /admin/tickets/{id}` writes it, so the
// customer reads the answer on their own Tickets screen (same shape as FunnelSwift's support
// requests and the ticket threads on the other apps).
//
// Plan and credit requests are still handled on Plan Requests: that panel MOVES a workspace onto a
// tier or grants credits, and it must not look like a plain answer box. This panel changes nothing
// about money.

let USAGE_SHOW_PROBES=false;
// What to tell the operator about the mail the app sends when a workspace is moved onto a plan BY
// HAND (2026-11-12). This install has no payment provider, so the operator's click IS the purchase —
// "did the customer hear about it?" is part of the action, not an afterthought. One helper so both
// plan pickers (Platform Usage and Tenants) answer it in the same words.

function planToldNote(r){
  if(!r) return '';
  if(r.notified===true) return ' The customer has been emailed about the change.';
  if(r.notify_reason==='unchanged') return ' The account was already on that plan, so no email was sent.';
  if(r.notify_reason==='no_recipient') return ' No customer email address was found, so nobody was told.';
  if(r.notify_reason==='mail_failed') return ' The customer could NOT be emailed — the plan is set, so tell them yourself.';
  return '';
}

function renderAdminUsage(c){
  c.innerHTML='<div class="card"><div class="flex items-center justify-between mb-1"><h2 class="text-xl font-bold">Platform Usage</h2>'
   +'<div class="flex items-center gap-2"><label class="flex items-center gap-1 text-xs text-gray-600" title="Probe accounts (harness-minted, or owned by an address on a reserved test domain) are not customers. Hidden by default, exactly as on the Accounts screen; tick this to include them in the table and the totals."><input type="checkbox" id="usageShowProbes" data-usage="show-probes"'+ (USAGE_SHOW_PROBES?' checked':'') +'> show probe accounts</label>'
   +'<span class="text-xs text-gray-400" id="utot"></span></div></div>'
   +'<p class="text-xs text-gray-400 mb-4">One row per account: the plan it is on, its credit balance, how many workflow runs it has made, and whether its automation backend is provisioned. Totals for the platform sit above the table. Test machinery this app runs itself (the tenancy canaries and any harness account) is counted as a customer only while the switch above is ticked.</p>'
   +'<div id="udata"><p class="text-gray-400 text-sm">Loading...</p></div></div>';
  const fail=()=>{const h=c.querySelector('#udata');if(h)h.innerHTML='<p class="text-red-400">Not available.</p>'};
  const spBox=c.querySelector('#usageShowProbes');
  if(spBox) spBox.addEventListener('change',()=>{ USAGE_SHOW_PROBES=!!spBox.checked; renderAdminUsage(c); });
  Promise.all([api('/admin/usage'+(USAGE_SHOW_PROBES?'?include_probe=1':'')),api('/admin/plans')]).then(res=>{
    const d=res[0];
    const PD=res[1];
    const PLANS=((PD&&(PD.plans||PD.items))||[]).filter(p=>p&&p.is_active!==false&&p.slug);
    const host=c.querySelector('#udata');
    if(!host)return;
    if(!d||!Array.isArray(d.accounts)){fail();return}
    const rows=d.accounts;
    const credits=rows.reduce((s,r)=>s+Number(r.credits_balance||0),0);
    const runs=rows.reduce((s,r)=>s+Number(r.workflows_run||0),0);
    const prov=rows.filter(r=>r.n8n_provisioned).length;
    const esc=v=>escHtml(String(v==null?'':v));
    // The Plan cell is WRITABLE. This screen is the operator's one view of what each
    // workspace is on, so a read-only badge here meant switching screens to change it.
    // PUT /admin/accounts/{aid}/plan is the SAME handler Admin > Users (Tenants) uses, so
    // there is one write path, and the row the operator reads is the row that changes.
    const planPicker=(r)=>{
      const cur=String(r.plan_slug||'');
      if(!PLANS.length)return cur?'<span class="badge badge-blue">'+esc(r.plan_name||cur)+'</span>':'<span class="text-gray-400">\u2014</span>';
      const none=cur?'':'<option value="" disabled selected>\u2014 no plan \u2014</option>';
      const opts=PLANS.map(p=>'<option value="'+esc(p.slug)+'"'+(p.slug===cur?' selected':'')+'>'+esc(p.name)+'</option>').join('');
      return '<select class="input text-xs" data-usage-plan="'+esc(r.aid)+'">'+none+opts+'</select>';
    };
    const when=v=>{const t=Date.parse(v);return isNaN(t)?'\u2014':new Date(t).toLocaleDateString()};
    const kpi=(label,val)=>'<div class="rounded-lg bg-gray-50 px-3 py-2"><div class="text-xs uppercase text-gray-400">'+label+'</div><div class="text-lg font-semibold">'+val+'</div></div>';
    let html='<div class="grid grid-cols-4 gap-3 mb-4">'
      +kpi('Accounts',rows.length)
      +kpi('Workflow runs',runs.toLocaleString())
      +kpi('Credits outstanding',credits.toLocaleString())
      +kpi('Automation provisioned',prov+' / '+rows.length)+'</div>';
    html+='<div class="overflow-x-auto"><table class="w-full text-sm"><thead><tr class="text-left text-xs uppercase text-gray-400 border-b">'
      +'<th class="py-2">Account</th><th class="py-2">Plan</th><th class="py-2">Credits</th><th class="py-2">Workflow runs</th><th class="py-2">Automation</th><th class="py-2">Created</th></tr></thead><tbody>';
    rows.forEach(r=>{
      const probeBadge=r.reserved_owner||r.probe_harness?' <span class="badge badge-yellow" title="Fleet machinery, not a customer: a harness-minted account or an owner on a reserved test domain. Hidden unless the switch above is ticked.">probe</span>':'';
      html+='<tr class="border-b last:border-0"><td class="py-2 font-medium">'+esc(r.account_name||'(untitled account)')+probeBadge+'</td>'
        +'<td class="py-2">'+planPicker(r)+'</td>'
        +'<td class="py-2">'+Number(r.credits_balance||0).toLocaleString()+'</td>'
        +'<td class="py-2">'+Number(r.workflows_run||0).toLocaleString()+'</td>'
        +'<td class="py-2">'+(r.n8n_provisioned?'<span class="badge badge-green">provisioned</span>':'<span class="badge">not yet</span>')+'</td>'
        +'<td class="py-2 text-gray-500">'+when(r.created_at)+'</td></tr>';
    });
    html+='</tbody></table></div>';
    html+='<details class="mt-4"><summary class="text-xs text-gray-400 cursor-pointer">Raw API answer</summary><pre class="text-xs bg-gray-50 p-4 rounded-lg overflow-x-auto mt-2">'+escHtml(JSON.stringify(d,null,2))+'</pre></details>';
    host.innerHTML=html;
    host.querySelectorAll('select[data-usage-plan]').forEach(sel=>{
      sel.onchange=async()=>{
        const aid=sel.getAttribute('data-usage-plan'), slug=sel.value;
        if(!aid||!slug)return;
        if(!confirm('Move this account to the "'+slug+'" plan?')){renderAdminUsage(c);return;}
        const r=await api('/admin/accounts/'+encodeURIComponent(aid)+'/plan',{method:'PUT',body:JSON.stringify({plan_slug:slug})});
        if(r)showMsg('Account moved to the '+slug+' plan.'+planToldNote(r));
        else showMsg('Plan change failed: '+LAST_ERR,'error');
        renderAdminUsage(c);
      };
    });
    const tot=c.querySelector('#utot');if(tot)tot.textContent=rows.length+' accounts'+(Number(d.probe_hidden||0)>0?' (+'+d.probe_hidden+' probe hidden)':'');
  }).catch(fail);
}

// Generic single-setting editor (any key in admin_settings is editable here).

async function editSetting(key){
  const d=await api('/admin/settings/'+encodeURIComponent(key));
  if(!d){alert('Could not load setting '+key);return}
  const cur=typeof d.value==='string'?d.value:JSON.stringify(d.value,null,2);
  const next=prompt('Value for "'+key+'" (text or JSON):',cur);
  if(next===null)return;
  let value=next;
  try{value=JSON.parse(next)}catch(e){/* keep as plain text */}
  const r=await api('/admin/settings/'+encodeURIComponent(key),{method:'PUT',body:JSON.stringify({value})});
  alert(r?'Saved '+key:'Save failed for '+key);
  if(r)renderPage();
}

function renderAdminSettings(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-1">Tag &rarr; free account</h2>'
   +'<p class="text-xs text-gray-500 mb-4">When FunnelSwift tags one of its leads with WorkflowSwift, this app creates a free account for that business on the plan you pick here and emails them their login. On by default &mdash; switch it off here if you do not want tags to create accounts.</p>'
   +'<div id="provbody"><p class="text-gray-400 text-sm">Loading...</p></div></div>'
   +'<div class="card mt-4"><h2 class="text-xl font-bold mb-1">Sales alerts</h2>'
   +'<p class="text-xs text-gray-500 mb-3">When an account asks to buy a plan &mdash; from its Plan &amp; Billing screen, or by pressing Upgrade while checkout is not switched on &mdash; the request lands in Plans &rarr; Plan requests. Put your own address here and WorkflowSwift emails you the moment the ask is filed, so you are told about the row you have to move. Leave it empty to send nothing.</p>'
   +'<div class="flex gap-2 items-center flex-wrap"><input id="oa_email" type="email" placeholder="you@yourdomain.com" style="max-width:320px;padding:7px 9px;border:1px solid #d1d5db;border-radius:6px;font-size:13px"><button class="btn btn-primary btn-sm" id="oa_save">Save alert address</button><span id="oa_msg" class="text-xs"></span></div></div>'
   +'<div class="card mt-4"><h2 class="text-xl font-bold mb-4">Platform Settings</h2><div id="sdata"><p class="text-gray-400 text-sm">Loading...</p></div></div>'
   +'<div class="card mt-4"><h2 class="text-xl font-bold mb-1">Retention policy</h2>'
   +'<p class="text-xs text-gray-500 mb-3">How long execution data is kept by default, and the floor and ceiling an account override must stay inside. This is the global policy row (GET /admin/retention); an account can still be given its own number on the Accounts screen.</p>'
   +'<div class="flex gap-3 items-end flex-wrap">'
   +'<div><label class="block text-xs font-medium text-gray-500 mb-1" for="rt_default">Default days</label><input id="rt_default" type="number" min="1" class="input" style="width:120px"></div>'
   +'<div><label class="block text-xs font-medium text-gray-500 mb-1" for="rt_min">Minimum days</label><input id="rt_min" type="number" min="1" class="input" style="width:120px"></div>'
   +'<div><label class="block text-xs font-medium text-gray-500 mb-1" for="rt_max">Maximum days</label><input id="rt_max" type="number" min="1" class="input" style="width:120px"></div>'
   +'<button class="btn btn-primary btn-sm" id="rt_save">Save retention policy</button><span id="rt_msg" class="text-xs"></span></div></div>'
   +'<div class="card mt-4"><h2 class="text-xl font-bold mb-1">Email Provider</h2>'
   +'<p class="text-xs text-gray-500 mb-4">Pick the transport WorkflowSwift sends with. These credentials live in the database and are read at send time &mdash; no server environment variables are consulted. Save, then send a test to prove it works.</p>'
   +'<div id="eposture" class="mb-3"></div>'
   +'<div id="estatus"></div>'
   +'<div id="emailform" class="grid grid-cols-2 gap-3"></div>'
   +'<div class="flex gap-2 mt-4"><button class="btn btn-primary btn-sm" id="esave">Save email provider</button>'
   +'<button class="btn btn-sm btn-ghost" id="etest">Send test email</button></div>'
   +'<pre id="eresult" class="text-xs text-gray-600 mt-3 whitespace-pre-wrap"></pre></div>'
   +'<div class="card mt-4"><h2 class="text-xl font-bold mb-1">Recent sends</h2>'
   +'<p class="text-xs text-gray-500 mb-3">The last 50 transactional emails this installation tried to send, newest first. The one-line status above only remembers the MOST RECENT message &mdash; every later mail overwrites it &mdash; so this list is the history: a welcome or password mail the provider refused stays visible here after other mail succeeds. Reserved/test addresses are not listed &mdash; a withheld row was never an attempt and no customer was affected. A refusal for an address on the do-not-mail list IS listed, because that is a real person to act on.</p>'
   +'<div id="esends"><p class="text-gray-400 text-sm">Loading...</p></div></div>'
   // The do-not-mail list (2026-11-20). The workflow notification mail now carries a "Stop these
   // emails" link; this is where the operator sees who took it up, and where an address can be
   // stopped by hand (a phone request, a complaint). Backed by /admin/do-not-mail.
   +'<div class="card mt-4"><h2 class="text-xl font-bold mb-1">Do not mail</h2>'
   +'<p class="text-xs text-gray-500 mb-3">Anyone who pressed &ldquo;Stop these emails&rdquo; in a notification is listed here, and no workflow mail is sent to them again. Receipts, password resets and security notices keep working &mdash; those are not optional. Adding an address below stops workflow mail to it immediately.</p>'
   +'<div class="flex gap-2 items-center flex-wrap mb-3"><input id="dnm_addr" type="email" placeholder="someone@example.com" style="max-width:320px;padding:7px 9px;border:1px solid #d1d5db;border-radius:6px;font-size:13px"><button class="btn btn-primary btn-sm" id="dnm_add">Stop mail to this address</button><button class="btn btn-sm btn-ghost" id="dnm_csv">Download CSV</button><span id="dnm_msg" class="text-xs"></span><span id="dnm_csv_msg" class="text-xs"></span></div>'
   +'<div id="dnm_list"><p class="text-gray-400 text-sm">Loading...</p></div>'
   // The provider's reports arrive on their own (2026-11-23): the safety net is OURS, its copy lives
   // here, and this line says whether it has actually reported yet. Nobody pastes this address into
   // anything — the fleet registers the three event types per sending domain; the address stays on
   // screen for support only.
   +'<div class="mt-4 pt-3" style="border-top:1px solid #e5e7eb"><p class="text-xs font-medium text-gray-600 mb-1">Bounces and complaints report themselves</p>'
   +'<p class="text-xs text-gray-500 mb-2" id="dnm_hook_status">Checking whether the mail service has reported anything&hellip;</p>'
   // The address row is the OWNER's line only: the handler answers the safety-net STATUS to every
   // caller but withholds the capability URL from a non-operator, so this row is built by the
   // renderer below instead of being painted unconditionally (2026-11-24).
   +'<div class="flex items-center gap-2 flex-wrap" id="dnm_hook_row" style="display:none"><span class="text-xs text-gray-400" id="dnm_hook_note">For support, the address the mail service posts to is</span><code id="dnm_hook" class="text-xs font-mono" style="word-break:break-all"></code>'
   +'<button class="btn btn-sm btn-ghost" id="dnm_hook_copy" aria-label="Copy the delivery-events address">Copy</button><span id="dnm_hook_msg" class="text-xs"></span></div></div></div>';

  // Tag → free account (design §3.3): the master toggle + the in-app entry-plan picker. Both keys
  // are read by POST /api/v1/internal/provision-free-account, the receiver FunnelSwift's tag
  // orchestrator calls; this card is where they are set.
  api('/admin/provisioning-settings').then(d=>{
    const el=c.querySelector('#provbody');
    if(!el)return;
    if(!d){el.innerHTML='<p class="text-red-400 text-sm">Not available.</p>';return}
    el.innerHTML='<div class="flex items-center gap-2 mb-3"><input type="checkbox" id="prov_on"'+(d.provision_from_tags_enabled?' checked':'')+'><label class="text-sm">Enable auto-provisioning from tags</label></div>'
      +'<div class="flex items-center gap-2"><label class="text-sm">Entry plan</label><select id="prov_plan" class="input">'
      +(d.free_plans||[]).map(p=>'<option value="'+p.slug+'"'+(p.slug===d.provision_entry_plan_slug?' selected':'')+'>'+p.name+'</option>').join('')
      +'</select><span class="text-xs text-gray-400">Only free plans are listed.</span></div>';
    const on=el.querySelector('#prov_on'), pl=el.querySelector('#prov_plan');
    const save=async()=>{
      const r=await api('/admin/provisioning-settings',{method:'PUT',body:JSON.stringify({provision_from_tags_enabled:on.checked,provision_entry_plan_slug:pl.value})});
      showMsg(r?'Provisioning settings saved':('Save failed: '+(LAST_ERR||'request failed')),r?undefined:'error');
    };
    if(on)on.onchange=save;
    if(pl)pl.onchange=save;
  });

  // Sales alerts (2026-11-09): the operator's own address for "someone asked to buy a plan".
  // Stored beside the billing settings so the backend reads it from one place; saving merges the
  // WHOLE billing object back, because PUT /admin/settings/billing replaces the row.
  api('/admin/settings/billing').then(d=>{
    const inp=c.querySelector('#oa_email'), btn=c.querySelector('#oa_save'), msg=c.querySelector('#oa_msg');
    if(!inp||!btn)return;
    const v=(d&&d.value)||{};
    inp.value=v.operator_alert_email||'';
    btn.onclick=async()=>{
      const addr=(inp.value||'').trim();
      if(addr&&!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(addr)){
        if(msg){msg.textContent='That does not look like an email address.';msg.style.color='#b91c1c';}
        return;
      }
      const merged=Object.assign({},v,{operator_alert_email:addr});
      const r=await api('/admin/settings/billing',{method:'PUT',body:JSON.stringify({value:merged})});
      if(r)v.operator_alert_email=addr;
      if(msg){msg.textContent=r?'Saved':('Save failed: '+(LAST_ERR||'request failed'));msg.style.color=r?'#166534':'#b91c1c';}
    };
  });

  api('/admin/settings').then(d=>{
    const el=c.querySelector('#sdata');
    if(!el)return;
    const items=(d&&d.items)||[];
    if(!items.length){el.innerHTML='<p class="text-gray-400 text-sm">No settings.</p>';return}
    el.innerHTML=items.map(s=>{
      const shown=typeof s.value==='string'?s.value:JSON.stringify(s.value);
      return '<div class="flex justify-between p-3 border-b"><div><strong>'+s.key+'</strong><span class="text-xs text-gray-500 ml-2">'+String(shown||'').slice(0,90)+'</span></div><button class="btn btn-sm btn-ghost" data-k="'+s.key+'">Edit</button></div>';
    }).join('');
    el.querySelectorAll('button[data-k]').forEach(b=>b.onclick=()=>editSetting(b.getAttribute('data-k')));
  });

  // The send HISTORY (GET /admin/email-log, migration 091). Loaded beside the one-line status
  // because that status slot is overwritten by the next mail: an operator asking "did this
  // customer ever get their password?" can only be answered here. Defined at screen scope so the
  // "Send test email" press can refresh it too.
  const loadSends=async()=>{
    const el=c.querySelector('#esends');
    if(!el)return;
    const sd=await api('/admin/email-log');
    if(!sd||!sd.sends){el.innerHTML='<p class="text-red-500 text-sm">Could not load the send history.</p>';return}
    if(!sd.sends.length){el.innerHTML='<p class="text-gray-400 text-sm">No email has been attempted from this install yet.</p>';return}
    const esc2=s=>String(s==null?'':s).replace(/[&<>"]/g,m=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[m]));
    const isOptOut=s=>s.status==='withheld'&&/do-not-mail list/i.test(String(s.detail||''));
    const tone=s=>s.status==='sent'?'background:#dcfce7;color:#166534':(s.status==='withheld'?'background:#fef3c7;color:#92400e':'background:#fee2e2;color:#991b1b');
    const label=s=>s.status==='sent'?'sent':(isOptOut(s)?'not sent (do-not-mail)':(s.status==='withheld'?'withheld':'FAILED'));
    el.innerHTML='<table class="w-full text-sm"><thead><tr class="text-xs text-gray-500 text-left"><th class="py-1">When</th><th>To</th><th>Email</th><th>Result</th><th></th></tr></thead><tbody>'
      +sd.sends.map(s=>'<tr class="border-t"><td class="py-1 whitespace-nowrap text-xs text-gray-500">'+esc2(s.at?new Date(s.at).toLocaleString():'')+'</td><td class="text-xs font-mono">'+esc2(s.to)+'</td><td class="text-xs">'+esc2(s.template||'')+'</td><td><span style="padding:1px 8px;border-radius:9999px;font-size:11px;'+tone(s)+'" title="'+esc2(s.detail||'')+'">'+label(s)+'</span></td><td class="text-right"><button class="btn btn-sm btn-ghost" data-reset="'+esc2(s.to)+'" title="Mail this customer a fresh password-reset link">Send reset</button></td></tr>').join('')
      +'</tbody></table>'
      +'<p class="text-xs text-gray-400 mt-2">A customer who never received their credentials mail cannot use &ldquo;forgot password&rdquo; &mdash; that mail fails the same way. <strong>Send reset</strong> mints a fresh link and mails it through the same sender, so branding and the reserved-address withhold behave identically.</p>'
      +'<p id="esendresetresult" class="text-xs mt-1"></p>'
      +'<p class="text-xs text-gray-400 mt-2">Reserved/test addresses (the fleet\'s own probes) are not listed here &mdash; '+(sd.withheld_7d||0)+' withheld in the last 7 days, and none of them were attempts. A refusal for an address on the do-not-mail list IS listed, because that is a real person to act on &mdash; '+(sd.opt_out_7d||0)+' in the last 7 days.</p>'
      +'<div class="mt-3 flex gap-2 items-center"><input id="esendresetaddr" type="email" placeholder="customer@company.com" style="max-width:280px;padding:6px 8px;border:1px solid #d1d5db;border-radius:6px;font-size:13px"><button class="btn btn-sm btn-ghost" id="esendresetany">Send sign-in help</button></div>';
    // The remedy is NOT limited to the last 50 attempts (2026-10-31): the customer who needs it most
    // is the one whose credentials mail failed months ago, whose address is no longer in this window.
    // The same call is therefore offered for ANY typed address, through ONE handler so the two doors
    // cannot drift.
    const sendResetTo=async(to,btn)=>{
      const out=()=>el.querySelector('#esendresetresult');
      if(btn)btn.disabled=true;
      if(out()){out().textContent='Sending a reset link to '+to+'\u2026';out().style.color='#374151';}
      const r=await api('/admin/email-log/send-reset',{method:'POST',body:JSON.stringify({email:to})});
      if(btn)btn.disabled=false;
      const msg=(r&&r.message)?r.message:'The request failed \u2014 nothing was sent.';
      // A real send appends a row the operator should see; a withheld/failed one appends nothing
      // listed, so the sentence stays where it was written.
      if(r&&r.sent===true){ try{ await loadSends(); }catch(e){} }
      if(out()){out().textContent=msg;out().style.color=(r&&r.sent===true)?'#166534':((r&&r.withheld)?'#92400e':'#b91c1c');}
    };
    el.querySelectorAll('button[data-reset]').forEach(b=>b.onclick=()=>sendResetTo(b.getAttribute('data-reset'),b));
    const anyBtn=el.querySelector('#esendresetany');
    if(anyBtn)anyBtn.onclick=()=>{
      const inp=el.querySelector('#esendresetaddr');
      const to=((inp&&inp.value)||'').trim();
      if(!to){const o=el.querySelector('#esendresetresult');if(o){o.textContent='Type the address the customer signed up with.';o.style.color='#b91c1c';}return;}
      return sendResetTo(to,anyBtn);
    };
  };
  loadSends();

  // The do-not-mail list: the same discipline as the send history above — a failed read is an ERROR,
  // never an empty list ("nobody has opted out" is a statement about the customer's list).
  const loadDnm=async()=>{
    const el=c.querySelector('#dnm_list');
    if(!el)return;
    const d=await api('/admin/do-not-mail');
    if(!d||!d.suppressions){el.innerHTML='<p class="text-red-500 text-sm">Could not load the do-not-mail list. It is not empty &mdash; it could not be read.</p>';return}
    if(!d.suppressions.length){el.innerHTML='<p class="text-gray-400 text-sm">Nobody has asked this app to stop mailing them.</p>';return}
    const esc2=s=>String(s==null?'':s).replace(/[&<>"]/g,m=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[m]));
    el.innerHTML='<table class="w-full text-sm"><thead><tr class="text-xs text-gray-500 text-left"><th class="py-1">When</th><th>Address</th><th>Stops</th><th>Why</th><th></th></tr></thead><tbody>'
      +d.suppressions.map(s=>'<tr class="border-t"><td class="py-1 whitespace-nowrap text-xs text-gray-500">'+esc2(s.created_at?new Date(s.created_at).toLocaleString():'')+'</td><td class="text-xs font-mono">'+esc2(s.address)+'</td><td class="text-xs">'+(s.mail_class==='all'?'all workflow mail':esc2(s.mail_class))+'</td><td class="text-xs" title="'+esc2(s.source||'')+'">'+esc2(s.reason)+'</td><td class="text-right"><button class="btn btn-sm btn-ghost" data-allow="'+esc2(s.address)+'">Allow again</button></td></tr>').join('')
      +'</tbody></table>';
    el.querySelectorAll('button[data-allow]').forEach(b=>b.onclick=async()=>{
      b.disabled=true;
      const r=await api('/admin/do-not-mail/'+encodeURIComponent(b.getAttribute('data-allow')),{method:'DELETE'});
      if(!r){b.disabled=false;showMsg('Could not lift the block: '+(LAST_ERR||'request failed'),'error');return}
      showMsg('Mail to that address is allowed again');
      await loadDnm();
    });
  };
  loadDnm();
  // The same list as a file (2026-11-23): a compliance hand-off, or an answer to "who did we stop
  // mailing?". Fetched with the session credential — a bare <a href> carries no Authorization header
  // and would be answered 401, so the button builds the download from the response body.
  const dnmCsv=c.querySelector('#dnm_csv');
  if(dnmCsv)dnmCsv.onclick=async()=>{
    const m=c.querySelector('#dnm_csv_msg');
    dnmCsv.disabled=true;
    try{
      const r=await fetch(API+'/admin/do-not-mail.csv',{headers:TOKEN?{'Authorization':'Bearer '+TOKEN}:{}});
      if(!r.ok)throw new Error('HTTP '+r.status);
      const txt=await r.text();
      const url=URL.createObjectURL(new Blob([txt],{type:'text/csv;charset=utf-8'}));
      const a=document.createElement('a');a.href=url;a.download='do-not-mail.csv';
      document.body.appendChild(a);a.click();a.remove();
      setTimeout(()=>URL.revokeObjectURL(url),1000);
      if(m){m.textContent='Saved do-not-mail.csv';m.style.color='#166534'}
    }catch(e){
      if(m){m.textContent='Could not download the list: '+e.message;m.style.color='#b91c1c'}
    }
    dnmCsv.disabled=false;
  };
  // The provider's reports arrive on their own (2026-11-23). This line says whether they HAVE: a
  // verified POST writes `mail_events_last`, and `last_event_at` carries its date back here. Nobody
  // pastes anything — the fleet registers the three event types per sending domain.
  // A 200 WITHOUT `url` is a legitimate answer, not a failed read (2026-11-24): the handler tells
  // every caller whether reports are arriving and withholds only the capability address from a
  // non-operator. Measured live: this card painted 'the address could not be read just now' in red
  // on a healthy workspace for the app's own signup, pointing a customer at a server fault that
  // does not exist. The red sentence is now reserved for a read that actually failed.
  api('/settings/do-not-mail/webhook').then(d=>{
    const el=c.querySelector('#dnm_hook'), st=c.querySelector('#dnm_hook_status');
    if(!el)return;
    const row=c.querySelector('#dnm_hook_row'), note=c.querySelector('#dnm_hook_note'), cp=c.querySelector('#dnm_hook_copy');
    if(!d){
      el.textContent='';
      if(row)row.style.display='none';
      if(st){st.textContent='The mail-report status could not be read just now. Reload this screen to try again — nothing has been changed.';st.style.color='#b91c1c'}
      return;
    }
    if(st){
      st.style.color='';
      if(d.last_event_at){
        let when=d.last_event_at;
        try{when=new Date(d.last_event_at).toLocaleString()}catch(e){}
        st.textContent='Connected. The mail service sends its problem reports here — the most recent arrived '+when+'. A hard-bounced or complained address joins the list above by itself.';
      }else{
        st.textContent='Connected, waiting for its first report. When a message hard-bounces or a recipient marks it as spam, the mail service tells this workspace and the address joins the list above. There is nothing to set up.';
      }
    }
    if(row)row.style.display='';
    if(d.url){
      el.textContent=d.url;
      el.style.display='';
      if(note)note.textContent='For support, the address the mail service posts to is';
      if(cp)cp.style.display='';
      if(cp)cp.onclick=async()=>{
        const m=c.querySelector('#dnm_hook_msg');
        try{await navigator.clipboard.writeText(d.url);if(m){m.textContent='Copied.';m.style.color='#166534'}}
        catch(e){if(m){m.textContent='Select the address and copy it.';m.style.color='#64748b'}}
      };
    }else{
      // Withheld on purpose: the address is a capability URL, so only the operator sees it. Say so
      // in one sentence — never as an error.
      el.textContent='';
      el.style.display='none';
      if(cp)cp.style.display='none';
      if(note)note.textContent='The exact address the mail service posts to is shown to the platform operator only. Reports reach this list either way — there is nothing here to set up.';
    }
  });
  const dnmAdd=c.querySelector('#dnm_add'), dnmAddr=c.querySelector('#dnm_addr'), dnmMsg=c.querySelector('#dnm_msg');
  if(dnmAdd)dnmAdd.onclick=async()=>{
    const addr=((dnmAddr&&dnmAddr.value)||'').trim();
    if(!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(addr)){
      if(dnmMsg){dnmMsg.textContent='That does not look like an email address.';dnmMsg.style.color='#b91c1c'}
      return;
    }
    dnmAdd.disabled=true;
    const r=await api('/admin/do-not-mail',{method:'POST',body:JSON.stringify({address:addr})});
    dnmAdd.disabled=false;
    if(dnmMsg){dnmMsg.textContent=r?'Saved — workflow mail to that address stops now.':('Save failed: '+(LAST_ERR||'request failed'));dnmMsg.style.color=r?'#166534':'#b91c1c'}
    if(r){if(dnmAddr)dnmAddr.value='';await loadDnm();}
  };

  api('/admin/settings/email').then(d=>{
    const form=c.querySelector('#emailform');
    if(!form)return;
    const v=(d&&d.value)||{};
    const esc=s=>String(s==null?'':s).replace(/[&<>"]/g,m=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[m]));
    const st=c.querySelector('#estatus');
    // ONE renderer, called on load AND after the test press (2026-10-14). Three states, not two: a
    // WITHHELD send (reserved/test recipient — nothing was attempted) is not a FAILURE and must not
    // tell the operator to go fix the transport, and it must not read as a success either.
    const renderStatus=(val)=>{
      if(!st)return;
      val=val||{};
      if(val.last_send_withheld===true){
        st.innerHTML='<div class="mb-4 rounded border p-3 text-sm" style="border-color:#d97706;background:#fffbeb;color:#92400e"><strong>&#9940; Last email was NOT SENT</strong> &mdash; the recipient is a reserved/test address, so no customer mail was affected.<br><span class="font-mono text-xs">'+esc(val.last_send_template)+' @ '+esc(val.last_send_at)+'</span><br>'+esc(val.last_send_error)+'</div>';
      }else if(val.last_send_ok===false&&val.last_send_error){
        st.innerHTML='<div class="mb-4 rounded border p-3 text-sm" style="border-color:#dc2626;background:#fef2f2;color:#991b1b"><strong>Last email send FAILED</strong> &mdash; no user is receiving mail until this is fixed.<br><span class="font-mono text-xs">'+esc(val.last_send_template)+' @ '+esc(val.last_send_at)+'</span><br>'+esc(val.last_send_error)+'</div>';
      }else if(val.last_send_ok===true){
        st.innerHTML='<div class="mb-4 rounded border p-3 text-sm" style="border-color:#16a34a;background:#f0fdf4;color:#166534">Last email send succeeded (template '+esc(val.last_send_template)+' at '+esc(val.last_send_at)+').</div>';
      }else{
        st.innerHTML='<div class="mb-4 rounded border p-3 text-sm" style="border-color:#d1d5db;background:#f9fafb;color:#374151">No email has been sent from this install yet &mdash; press <em>Send test email</em> to prove the transport works.</div>';
      }
    };
    window._wfEmailStatus=renderStatus;
    renderStatus(v);

    // At-rest posture of the SAVED credential, PRINTED and not asserted (rule: CoreSwift's panel,
    // kanban t_d1fcda7e). "Configured" and "encrypted at rest" are two different facts and the
    // operator sees both: the API answers `credential_present`/`sealed` from the STORED row.
    const epost=c.querySelector('#eposture');
    if(epost){
      if(!d||d.credential_present!==true){epost.innerHTML='';}
      else if(d.sealed===true){epost.innerHTML='<span style="background:#dcfce7;color:#166534;padding:2px 8px;border-radius:9999px;font-size:12px" data-email-provider="sealed">'+"\uD83D\uDD12 credential encrypted at rest"+'</span>';}
      else{epost.innerHTML='<span style="background:#fee2e2;color:#991b1b;padding:2px 8px;border-radius:9999px;font-size:12px" data-email-provider="sealed">'+"\u26A0 credential stored in the clear"+'</span> <span class="text-xs text-red-600">The saved key is readable in the database as it stands. Restart the app (or save the key again from this panel) and it is encrypted at rest.</span>';}
    }

    const f=(id,label,ph,val)=>'<div><label class="text-xs text-gray-500">'+label+'</label><input id="'+id+'" class="input" placeholder="'+(ph||'')+'" value="'+String(val==null?'':val).replace(/"/g,'&quot;')+'"></div>';
    form.innerHTML='<div><label class="text-xs text-gray-500">Provider</label><select id="e_provider" class="input">'
      +['smtp','mailgun','sendgrid','sendiio'].map(p=>'<option value="'+p+'"'+((v.provider||'smtp')===p?' selected':'')+'>'+p+'</option>').join('')
      +'</select></div>'
      +f('e_from_address','From address','billing@yourdomain.com',v.from_address)
      +f('e_from_name','From name','WorkflowSwift',v.from_name)
      +f('e_api_url','API URL (mailgun / sendgrid / sendiio)','https://api.mailgun.net/v3/<domain>/messages',v.api_url)
      +f('e_api_key','API key (leave the mask to keep the stored key)','',v.api_key)
      +f('e_smtp_host','SMTP host','smtp.mailgun.org',v.smtp_host)
      +f('e_smtp_port','SMTP port','587',v.smtp_port||587)
      +f('e_smtp_username','SMTP username','postmaster@yourdomain.com',v.smtp_username)
      +f('e_smtp_password','SMTP password (leave the mask to keep it)','',v.smtp_password)
      +'<div><label class="text-xs text-gray-500">SMTP encryption</label><select id="e_smtp_encryption" class="input">'
      +['tls','ssl','none'].map(p=>'<option value="'+p+'"'+((v.smtp_encryption||'tls')===p?' selected':'')+'>'+p+'</option>').join('')
      +'</select></div>';
  });

  const esave=c.querySelector('#esave'), etest=c.querySelector('#etest');
  if(esave)esave.onclick=async()=>{
    const g=id=>{const e=c.querySelector('#'+id);return e?e.value:''};
    const value={provider:g('e_provider'),from_address:g('e_from_address'),from_name:g('e_from_name'),
      api_url:g('e_api_url'),api_key:g('e_api_key'),smtp_host:g('e_smtp_host'),
      smtp_port:parseInt(g('e_smtp_port')||'587',10),smtp_username:g('e_smtp_username'),
      smtp_password:g('e_smtp_password'),smtp_encryption:g('e_smtp_encryption')};
    const r=await api('/admin/settings/email',{method:'PUT',body:JSON.stringify({value,description:'Email provider configuration'})});
    c.querySelector('#eresult').textContent=r?'Saved email provider: '+value.provider:'Save failed.';
  };
  if(etest)etest.onclick=async()=>{
    // Default the recipient to the operator's own sign-in address: the person proving outbound mail
    // is the person who should receive it, and a typed address is one more thing to get wrong.
    let own='';
    try{ const mm=await api('/auth/me'); own=String((mm&&((mm.user&&mm.user.email)||mm.email))||''); }catch(e){}
    const to=prompt('Send a test email to:',own);if(!to)return;
    c.querySelector('#eresult').textContent='Sending...';
    const r=await api('/admin/settings/email/test',{method:'POST',body:JSON.stringify({to})});
    c.querySelector('#eresult').textContent=r?JSON.stringify(r,null,2):'Request failed.';
    // Re-read the last-send line: the press just moved it (a withheld recipient is recorded as the
    // non-send it is), and an operator looking at the panel must see the attempt they just made.
    try{ const d2=await api('/admin/settings/email'); if(typeof window._wfEmailStatus==='function') window._wfEmailStatus((d2&&d2.value)||{}); }catch(e){}
    // The press just appended a history row too — an operator must see the attempt they made.
    try{ await loadSends(); }catch(e){}
  };

  // ── SMS Provider (kanban t_d3ff37ef) ───────────────────────────────────────────────────────────
  // The transport a Notify step's SMS channel sends with. Same discipline as the Email Provider
  // above: the credential lives in admin_settings.sms (sealed at rest), is read at send time, and
  // is NEVER copied into n8n. Until a provider is saved here the SMS channel is not offered by the
  // tenant console and an `sms` step is refused at the write path — nothing is sold undeliverable.
  c.insertAdjacentHTML('beforeend',
    '<div class="card mt-4"><h2 class="text-xl font-bold mb-1">SMS Provider</h2>'
   +'<p class="text-xs text-gray-500 mb-4">The transport the Notify step\u2019s <strong>SMS</strong> channel sends with. Credentials are stored in the database and read at send time &mdash; no environment variables, and nothing is copied into n8n. Save, then send a test to prove it works.</p>'
   +'<div id="sposture" class="mb-3"></div>'
   +'<div id="smsform" class="grid grid-cols-2 gap-3"></div>'
   +'<div class="flex gap-2 mt-4"><button class="btn btn-primary btn-sm" id="ssave">Save SMS provider</button>'
   +'<button class="btn btn-sm btn-ghost" id="stest">Send test SMS</button></div>'
   +'<pre id="sresult" class="text-xs text-gray-600 mt-3 whitespace-pre-wrap"></pre></div>');

  api('/admin/settings/sms').then(d=>{
    const form=c.querySelector('#smsform');
    if(!form)return;
    const v=(d&&d.value)||{};
    const f=(id,label,ph,val)=>'<div><label class="text-xs text-gray-500">'+label+'</label><input id="'+id+'" class="input" placeholder="'+(ph||'')+'" value="'+String(val==null?'':val).replace(/"/g,'&quot;')+'"></div>';
    form.innerHTML='<div><label class="text-xs text-gray-500">Provider</label><select id="s_provider" class="input">'
      +['twilio','vonage'].map(p=>'<option value="'+p+'"'+((v.provider||'twilio')===p?' selected':'')+'>'+p+'</option>').join('')
      +'</select></div>'
      +f('s_from_number','From number (E.164)','+15551234567',v.from_number)
      +f('s_api_key','API key / auth token (leave the mask to keep it)','',v.api_key)
      +f('s_api_secret','API secret (vonage only, leave the mask to keep it)','',v.api_secret)
      +f('s_account_sid','Account SID (twilio only)','ACxxxxxxxxxxxx',v.account_sid)
      +f('s_api_url','API URL override (optional)','',v.api_url);
    // Same rule as the Email Provider panel above (kanban t_d1fcda7e): the SAVED secret's at-rest
    // posture is measured, never asserted. Until 2026-10-16 this line said "sealed at rest"
    // whatever the row actually held.
    const spost=c.querySelector('#sposture');
    if(spost){
      if(!d||d.credential_present!==true){spost.innerHTML='';}
      else if(d.sealed===true){spost.innerHTML='<span style="background:#dcfce7;color:#166534;padding:2px 8px;border-radius:9999px;font-size:12px" data-sms-provider="sealed">'+"\uD83D\uDD12 credential encrypted at rest"+'</span>';}
      else{spost.innerHTML='<span style="background:#fee2e2;color:#991b1b;padding:2px 8px;border-radius:9999px;font-size:12px" data-sms-provider="sealed">'+"\u26A0 credential stored in the clear"+'</span> <span class="text-xs text-red-600">The saved secret is readable in the database as it stands. Restart the app (or save it again from this panel) and it is encrypted at rest.</span>';}
    }
  });
  const ssave=c.querySelector('#ssave'), stest=c.querySelector('#stest');
  if(ssave)ssave.onclick=async()=>{
    const g=id=>{const e=c.querySelector('#'+id);return e?e.value:''};
    const value={provider:g('s_provider'),from_number:g('s_from_number'),api_key:g('s_api_key'),
      api_secret:g('s_api_secret'),account_sid:g('s_account_sid'),api_url:g('s_api_url')};
    const r=await api('/admin/settings/sms',{method:'PUT',body:JSON.stringify({value,description:'SMS provider configuration'})});
    c.querySelector('#sresult').textContent=r?'Saved SMS provider: '+value.provider:'Save failed.';
  };
  if(stest)stest.onclick=async()=>{
    const to=prompt('Send a test SMS to (E.164, e.g. +15551234567):');if(!to)return;
    c.querySelector('#sresult').textContent='Sending...';
    const r=await api('/admin/settings/sms/test',{method:'POST',body:JSON.stringify({to})});
    c.querySelector('#sresult').textContent=r?JSON.stringify(r,null,2):'Request failed.';
  };

  // ── Retention policy (GET|PUT /admin/retention) ───────────────────────────────────────────────
  // The policy row was served with no screen on any console surface; the operator reads the live
  // policy here and saves it back. Every retention rule reads this one row.
  {
    const g=id=>{const e=c.querySelector('#'+id);return e?e.value:''};
    api('/admin/retention').then(d=>{
      const p=(d&&d.policy)||{};
      const set=(id,v)=>{const e=c.querySelector('#'+id); if(e&&v!=null)e.value=v;};
      set('rt_default', p.default_days!=null?p.default_days:90);
      set('rt_min', p.min_days!=null?p.min_days:1);
      set('rt_max', p.max_days!=null?p.max_days:365);
    });
    const rtSave=c.querySelector('#rt_save');
    if(rtSave)rtSave.onclick=async()=>{
      const payload={default_days:parseInt(g('rt_default'),10),min_days:parseInt(g('rt_min'),10),max_days:parseInt(g('rt_max'),10)};
      const r=await api('/admin/retention',{method:'PUT',body:JSON.stringify(payload)});
      const msg=c.querySelector('#rt_msg');
      if(msg)msg.textContent=r?(r.message||'Retention policy saved'):('Save failed: '+(LAST_ERR||'request failed'));
    };
  }
}

// The workspace's OWN owner, for the operator lists (kanban t_81a1ba13). GET /admin/accounts
// answers `owner_email` (the account's own user row; `email` carries the same value for the older
// spelling). A reserved-domain address can never be a customer, so it is badged as a probe - that is
// what keeps a leftover probe account from reading like a paying one. The badge carries its colours
// INLINE: this console's Tailwind build ships no yellow utility (measured: /tw.css holds no
// `yellow` rule at all), so a utility class here would render an unstyled word.
//
// kanban cron-1016: the badge's first cut tested only the reserved TLDs, so the fleet's OWN
// machine-minted probe addresses - which are not reserved domains - went unbadged. Measured live
// 2026-10-16 against this app's own `accounts` + `users` rows: THREE rows sat in the operator's list
// looking like customers - `Tenancy Canary A/B` and `Verify Fixture`, owners
// `probe-canary-a@swiftsoftware.dev` and `verify-fixture-...@swiftsoftware.dev`. Two arms now, the
// fleet shape: the reserved TLDs (and example.com/.net/.org), and the fleet's own probe domains
// (swiftsoftware.dev/.local, sw.dev, local.<app>, and maxxspace.com - the mail.tm probe inbox).
// `swiftsoftware.com` is deliberately NOT here: real, routable, the operator's own.

const RESERVED_ADDR_RE = /@(?:[^@]*\.)?(?:invalid|example|test|local)$|@(?:[^@]*\.)?example\.(?:com|net|org)$/i;

const FLEET_PROBE_ADDR_RE = /@(?:[^@]*\.)?(?:swiftsoftware\.(?:dev|local)|sw\.dev|maxxspace\.com)$|@local\.(?:funnelswift|coreswift|adaswift|incentiveswift|workflowswift|missedcallrespondr|multidirectory)$/i;

const isProbeAddress = (addr) => RESERVED_ADDR_RE.test(String(addr || '')) || FLEET_PROBE_ADDR_RE.test(String(addr || ''));
// The AUTHORITATIVE arm (kanban t_c13803ad): `accounts.probe_harness` is written at signup by the
// door that minted the workspace, so a non-empty value names a harness even when the owner address
// looks ordinary. Before this the list could only GUESS from the address, so a harness that signed
// up with an ordinary-looking address rendered as an ordinary customer. The address arms stay as a
// FALLBACK for accounts minted before the column existed — the column simply outranks them.

const probeHarnessOf = (a) => String((a && a.probe_harness) || '').trim();

function probeBadgeHtml(harness){
  const title = harness
    ? 'minted by the &quot;' + escHtml(harness) + '&quot; test harness &mdash; a probe, not a customer'
    : 'a reserved or fleet-probe address &mdash; a probe, not a customer';
  return ' <span class="badge" style="background:#fef3c7;color:#92400e" title="' + title + '">probe</span>';
}
// A workspace that has NO login at all (2026-11-14). `users` holds not one row for it, so nobody can
// sign in: `owner_email` is NULL and every action on this screen is keyed on a user id, which left the
// operator with a psql session as the only repair. `user_count` (published by GET /admin/accounts) is
// the state; the `Create login` button on the row is the repair.

function noLoginBadgeHtml(a){
  if(!(a && (a.user_count||0)===0)) return '';
  return '<div style="margin-top:4px"><span class="badge" style="background:#fee2e2;color:#991b1b" title="This account exists but nobody can sign in to it: it has no login at all. Press Create login to mint the owner account and email its details.">no login yet</span></div>';
}

function ownerCellHtml(a){
  const oe=String((a&&(a.owner_email||a.email))||'').trim();
  const harness=probeHarnessOf(a);
  if(!oe) return '<span class="text-gray-400">\u2014</span>'+noLoginBadgeHtml(a)+(harness ? probeBadgeHtml(harness) : '');
  const probe=!!harness || isProbeAddress(oe);
  return escHtml(oe)+(probe ? probeBadgeHtml(harness) : '');
}

// A workspace whose OWNER never received the first password we minted for them (2026-11-05).
// The signup door sets `users.password_undelivered` when the credentials mail never left, so
// nobody has ever read that password and the workspace cannot be signed into. The accounts list
// publishes the flag and the remedy is POST /admin/accounts/{id}/resend-credentials — which, until
// now, had no control anywhere in this console. The badge names the state; the button below the
// table clears it.

function credUndeliveredHtml(a){
  if(!(a && a.owner_credentials_undelivered)) return '';
  return '<div style="margin-top:4px"><span class="badge" style="background:#fef3c7;color:#92400e" title="The first password we minted for this owner was never delivered &mdash; a provider refusal, or a reserved test address withheld at source. Nobody has ever read it, so this account cannot be signed in to until you send a new one.">password never delivered</span></div>';
}

// WHEN a workspace was last actually used (cron 2026-10-27). `last_sign_in` is the newest
// `users.last_login_at` in the account, so an empty value means nobody in that workspace has ever
// signed in - the signups that were minted, mailed a password and never came back. Those rows used to
// read exactly like a workspace in daily use. "Never" is spelled out in grey rather than left blank so
// it cannot be mistaken for a missing value or for today's date.

function lastSignInHtml(a){
  const raw=String((a&&a.last_sign_in)||'').trim();
  if(!raw) return '<span class="text-gray-400" title="Nobody in this account has ever signed in">Never</span>';
  const d=new Date(raw);
  if(isNaN(d.getTime())) return escHtml(raw);
  const pad=n=>String(n).padStart(2,'0');
  return escHtml(d.getFullYear()+'-'+pad(d.getMonth()+1)+'-'+pad(d.getDate())+' '+pad(d.getHours())+':'+pad(d.getMinutes()));
}

// The portfolio switch's state lives OUTSIDE the render, the same trap documented for
// ACC_SHOW_PROBES below: the switch's own handler re-renders this panel, so a flag declared inside
// `renderAdminUsers` would reset to false on every click and the list would never change. OFF by
// default — the operator's own companies are held out because they are not customers.

let USERS_SHOW_PORTFOLIO = false;

function renderAdminUsers(c){
  c.innerHTML='<div class="card"><div class="flex items-center justify-between mb-4"><h2 class="text-xl font-bold">Users (Tenants)</h2><div class="flex items-center gap-2"><label class="flex items-center gap-1 text-xs text-gray-600" title="Your own portfolio companies. Hidden by default because they are not customers; tick this and they are listed carrying a portfolio badge."><input type="checkbox" id="audShowPortfolio"'+(USERS_SHOW_PORTFOLIO?' checked':'')+'> Include portfolio companies</label><button class="btn btn-primary btn-sm" id="addTenant">+ Add Tenants</button></div></div><p class="text-xs text-gray-400 mb-4">All registered tenants. Tenants manage their own workflows, automations, and integrations. Their portfolio companies are managed here under Admin → Portfolio Companies.</p><p class="text-xs text-gray-400 mb-4">Plan changing is the only supported way to move an account between tiers — there is no self-serve checkout, and a tier that denies API access keeps <code>POST /api-keys</code> at 402 for that account.</p><div id="audata"><p class="text-gray-400 text-sm">Loading...</p></div></div>';
  const upBox=c.querySelector('#audShowPortfolio');
  if(upBox) upBox.addEventListener('change',()=>{ USERS_SHOW_PORTFOLIO=!!upBox.checked; renderAdminUsers(c); });
  Promise.all([api('/admin/accounts'+(USERS_SHOW_PORTFOLIO?'?include_portfolio=1':'')),api('/admin/plans')]).then(res=>{
    const d=res[0],pd=res[1];
    const items=(d&&d.accounts)||(d&&d.items)||[];
    const planRows=(((pd&&(pd.plans||pd.items))||[])).filter(p=>p&&p.is_active!==false&&p.slug);
    const plans=planRows.map(p=>p.slug);
    // The option VALUE stays the slug (the Set-plan PUT below sends `plan_slug`), but the LABEL the
    // operator reads is the tier's catalogue NAME - this picker printed the internal key until
    // 2026-10-29, so every row offered "free" / "professional".
    const planLabels={}; planRows.forEach(p=>{ planLabels[String(p.slug)]=p.name||p.slug; });
    const el=c.querySelector('#audata');
    if(!items.length){el.innerHTML='<p class="text-gray-400 text-sm">No tenants yet.</p>';return}
    el.innerHTML=`<table class="table"><thead><tr><th>Name</th><th>Owner</th><th>Slug</th><th>Plan</th><th>Credits</th><th>Last sign-in</th><th>Created</th><th style="width:140px"></th></tr></thead><tbody>`+
      items.map(i=>{const cur=(i.plan&&(i.plan.slug||i.plan.name))||i.plan_slug||i.plan_name||'';
        const opts=(plans.length?plans:[cur].filter(Boolean)).map(p=>`<option value="${escHtml(p)}"${p===cur?' selected':''}>${escHtml(planLabels[p]||p)}</option>`).join('');
        const id=escHtml(String(i.id));
        return `<tr><td><strong>${escHtml(i.name)}</strong>${i.is_portfolio?' <span class="badge badge-muted" title="One of your own portfolio companies, not a customer">portfolio</span>':''}</td><td>${ownerCellHtml(i)}</td><td>${escHtml(i.slug||i.account_slug||'')||'-'}</td>`+
          `<td><select class="input" data-plan-for="${id}">${opts}</select></td>`+
          `<td class="text-xs" data-credits-for="${id}">${i.credits_balance==null?'-':escHtml(String(i.credits_balance))}</td>`+
          `<td class="text-xs">${lastSignInHtml(i)}</td>`+
          `<td class="text-xs text-gray-400">${escHtml((i.created_at||'').slice(0,10))}</td>`+
          `<td class="text-right"><button class="btn btn-sm btn-ghost" data-set-plan="${id}">Set plan</button> <button class="btn btn-sm btn-ghost" data-adj-credits="${id}" title="Add or remove credits for this account">Adjust credits</button></td></tr>`;}).join('')+'</tbody></table>';
    // This panel lists TENANTS (GET /admin/accounts) but its columns were `website`/`industry` — which
    // no account row has — and its Edit/Del buttons called /portfolio-companies/{id} with an ACCOUNT
    // id: Edit opened a "Portfolio Company" form over a tenant, and Del asked the portfolio API to
    // delete a company whose id merely happened to equal that account's (it deleted nothing and, once
    // the handler started reporting 404 for a non-existent row, said so). Those two buttons are gone;
    // the plan select uses the PUT /admin/accounts/{id}/plan handler that was already bound below.
    // Deleting a tenant is the Accounts panel's bulk retire.
    el.querySelectorAll('button[data-set-plan]').forEach(b=>b.onclick=async()=>{
      const id=b.getAttribute('data-set-plan');
      const sel=el.querySelector('select[data-plan-for="'+id+'"]');
      if(!sel)return;
      const slug=sel.value;
      // Name the tier the operator picked in the tier's own words, not its slug.
      const label=(sel.options[sel.selectedIndex]||{}).text||slug;
      if(!confirm('Move this account to the "'+label+'" plan?'))return;
      const r=await api('/admin/accounts/'+id+'/plan',{method:'PUT',body:JSON.stringify({plan_slug:slug})});
      if(r){showMsg('Account moved to the '+slug+' plan.'+planToldNote(r));setTimeout(()=>renderPage(),400);}
      else showMsg('Plan change failed: '+LAST_ERR,'error');
    });
    // Credits (2026-11-09). POST /admin/accounts/{id}/credits is the ONE credit movement the app
    // had no door for: a signup grant, workflow usage, rollover and a credit-pack ticket are all
    // recorded, but a refund, a goodwill top-up, or reversing a grant made to the wrong workspace
    // had to be done in SQL — while the customer's own /credits/deduct can only SPEND. The note is
    // mandatory server-side because the customer reads this line in their own credit history.
    el.querySelectorAll('button[data-adj-credits]').forEach(b=>b.onclick=async()=>{
      const id=b.getAttribute('data-adj-credits');
      const cell=el.querySelector('td[data-credits-for="'+id+'"]');
      const shown=cell?cell.textContent.trim():'';
      const raw=prompt('Credits to add or remove for this account. Enter 100 to add 100, -25 to remove 25.'
        +(shown&&shown!=='-'?' It currently has '+shown+'.':''),'');
      if(raw===null)return;
      const amount=parseInt(String(raw).trim(),10);
      if(!amount||isNaN(amount)){showMsg('Enter a whole number of credits, for example 100 or -25','error');return}
      const note=prompt("Why? This line is shown on the account's own credit history (at least 3 characters).",'');
      if(note===null)return;
      if(String(note).trim().length<3){showMsg('A note of at least 3 characters is required','error');return}
      const r=await api('/admin/accounts/'+id+'/credits',{method:'POST',body:JSON.stringify({amount:amount,note:String(note).trim()})});
      if(r){showMsg((r.message||'Credits adjusted')+(r.balance!=null?' \u2014 balance now '+r.balance:''));setTimeout(()=>renderPage(),500);}
      else showMsg('Adjustment failed: '+LAST_ERR,'error');
    });
  });
  // The "+ Add Tenants" button rendered with NO handler while POST /admin/accounts/create
  // (admin_create_account, which also sends the welcome credentials email) existed and was
  // reachable — a backend route with no UI. Wire it to the same generic form the Portfolio /
  // Surfaces editors already use, so an operator can actually create a tenant here.
  const addBtn=c.querySelector('#addTenant');
  if(addBtn)addBtn.onclick=()=>showForm('account','Tenant',['name','email','account_name','plan_slug'],'/admin/accounts/create',null,()=>renderPage());
}

// ── Accounts: the platform-wide list + the bulk retire write (kanban t_265ce9f9) ──────────────
// The read is the same platform-gated list the Users (Tenants) panel already uses
// (GET /admin/accounts). Selection is a per-row checkbox plus a select-all header; the ONE write is
// POST /admin/accounts/bulk-delete, which answers PER ID — a row the backend refuses (the account
// you are signed in as, a portfolio company, this app's own workspace, or one whose `WFS <id>` n8n
// mirrors cannot be retired) keeps its reason on screen instead of vanishing behind a generic
// failure. The single-account DELETE (/admin/accounts/{id}) is the same operation for one row; this
// panel is the batch form of it, so the operator no longer needs a psql session to clear junk.
// The probe-visibility switch's state lives OUTSIDE the render. It used to be `let showProbes=false`
// inside `renderAdminAccounts`, and the switch's own handler re-renders that function — so every
// click reset the flag to false and re-fetched the customer-only list. Measured live 2026-10-25: the
// box ticked, the table did not change (12 rows before and after, picker stuck at (1)) while the API
// answered 14 rows / 2 tagged for the very same flag. A control that looks armed and does nothing is
// worse than a missing one.

let ACC_SHOW_PROBES = false;
// Same trap, same fix (2026-11-21): the portfolio switch also re-renders this panel, so its state
// lives out here too. OFF by default — the operator's own companies are not customers.

let ACC_SHOW_PORTFOLIO = false;

function renderAdminAccounts(c){
  // Show the workspaces the API holds back from this list (cron 2026-10-25). `GET /admin/accounts`
  // hides every row whose `accounts.probe_harness` tag is set — the attribution a test harness writes
  // at signup — and offers `?include_probe=1` to see them. Until now no caller sent it, so those rows
  // were unreachable from this screen: the [probe] badge and "Select probes (n)" could only count what
  // the ADDRESS heuristic found on a row the list was willing to show. Measured live the same day on
  // FunnelSwift and IncentiveSwift: a harness-minted workspace was invisible to the panel entirely.
  c.innerHTML='<div class="card"><div class="flex items-center justify-between mb-4"><h2 class="text-xl font-bold">Accounts</h2>'+
    '<div class="flex items-center gap-2"><input type="text" id="accSearch" class="input text-xs" data-tenants="search" placeholder="Search name, owner, slug or plan" style="width:230px" autocomplete="off" title="Filter the list as you type — matches the account name, its owner address, the slug and the plan."><span class="text-xs text-gray-500" id="accCount" aria-live="polite"></span><label class="flex items-center gap-1 text-xs text-gray-600" title="Probe accounts a test harness minted. Hidden by default because they are not customers; tick this and they are listed so Select probes can reach them."><input type="checkbox" id="accShowProbes" data-tenants="show-probes"'+ (ACC_SHOW_PROBES?' checked':'') +'> show probe accounts</label>'+
    '<label class="flex items-center gap-1 text-xs text-gray-600" title="Your own portfolio companies. Hidden by default because they are not customers; tick this and they are listed carrying a portfolio badge, exactly as on the Portfolio Companies screen."><input type="checkbox" id="accShowPortfolio" data-tenants="show-portfolio"'+ (ACC_SHOW_PORTFOLIO?' checked':'') +'> Include portfolio companies</label>'+
    '<button class="btn btn-outline btn-sm" id="accProbes" data-tenants="select-probes" disabled>Select probes (0)</button>'+
    '<span class="text-xs text-gray-500" id="accMonitors" title="live tenancy-canary fixtures that a cron monitor seeds and checks — they stay in the list and are never mass-deleted"></span>'+
    '<button class="btn btn-danger btn-sm" id="accDel" disabled>Delete selected</button></div></div>'+
    '<p class="text-xs text-gray-400 mb-4">Every customer account on this platform — your own portfolio companies are held out unless <b>Include portfolio companies</b> above is ticked. Tick rows and press <b>Delete selected</b> to remove them permanently, with all their data. Three are refused by rule and cannot be forced here: the account you are signed in as, a portfolio company (SwiftImpact / ZaarHub / Giraudy) and this app\'s own account — the reason is kept next to the row that was kept.</p>'+
    '<div id="accdata"><p class="text-gray-400 text-sm">Loading...</p></div></div>';
  const btn=c.querySelector('#accDel');
  // The visibility switch (cron 2026-10-25): re-render this panel with the flag flipped, so the row
  // set, the [probe] badges and the "Select probes (n)" count are all rebuilt from ONE listing.
  const spBox=c.querySelector('#accShowProbes');
  if(spBox) spBox.addEventListener('change',()=>{ ACC_SHOW_PROBES=!!spBox.checked; renderAdminAccounts(c); });
  // The portfolio switch, same pattern: flip the flag, re-render, one listing decides rows, badges
  // and the count.
  const pfBox=c.querySelector('#accShowPortfolio');
  if(pfBox) pfBox.addEventListener('change',()=>{ ACC_SHOW_PORTFOLIO=!!pfBox.checked; renderAdminAccounts(c); });
  // Refusals from the last write, rendered ONCE on the re-render that follows it.
  let reasons=[];
  // The row set the picker works from (cron 2026-10-18). One click ticks every probe row — the same
  // two arms the badge already uses (`probe_harness`, else a reserved/fleet-probe owner address) — so
  // a test-account sweep cannot under-count and no longer means ticking rows by eye. Rows the API
  // refuses are NOT filtered out: bulk-delete answers per id and the reason stays on the row.
  let LIST=[];
  const box=()=>Array.from(c.querySelectorAll('.acc-chk'));
  const sync=()=>{
    const picked=box().filter(b=>b.checked);
    btn.disabled=picked.length===0;
    btn.textContent=picked.length?('Delete selected ('+picked.length+')'):'Delete selected';
    const a=c.querySelector('#accAll');
    if(a)a.checked=box().length>0&&picked.length===box().length;
  };
  const load=()=>api('/admin/accounts'+(()=>{const q=[];if(ACC_SHOW_PROBES)q.push('include_probe=1');if(ACC_SHOW_PORTFOLIO)q.push('include_portfolio=1');return q.length?('?'+q.join('&')):'';})()).then(d=>{
    const items=(d&&d.accounts)||(d&&d.items)||[];
    LIST=items;
    const el=c.querySelector('#accdata');
    if(!items.length){el.innerHTML='<p class="text-gray-400 text-sm">No accounts yet.</p>';sync();return}
    el.innerHTML='<table class="table"><thead><tr><th style="width:32px"><input type="checkbox" id="accAll" title="Select all"></th><th>Name</th><th>Owner</th><th>Slug</th><th>Plan</th><th>Active</th><th>Last sign-in</th><th>Created</th><th></th></tr></thead><tbody>'+
      items.map(i=>{
        // The API answers the tier nested as plan:{name,slug}; the flat spellings stay as fallback.
        // The NAME is what the cell prints: `slug` is the picker's KEY (the Users screen resolves its
        // <option>s by it), so printing it here read "free"/"professional" - the catalogue's internal
        // spelling - on the one screen where the operator reads a torn tier (measured 2026-10-29).
        const cur=(i.plan&&(i.plan.name||i.plan.slug))||i.plan_name||i.plan_slug||'';
        // `plan` above is the tier the app RESOLVES to, and for an account nobody ever put on a
        // plan that is the install's fallback tier. The API says which one it is with
        // `plan_assigned` (2026-10-29); the cell used to print the fallback as a bare tier, so
        // this list claimed a plan for every workspace when 10 of 12 hold none (measured).
        const planAssigned = i.plan_assigned !== false;
        const planCell = cur
          ? (planAssigned ? cur : (cur + ' <span class="text-xs text-gray-400">(no plan chosen)</span>'))
          : '-';
        const aid=i.id||i.account_id||'';
        return '<tr data-acc="'+aid+'">'+
        '<td><input type="checkbox" class="acc-chk" value="'+aid+'"></td>'+
        '<td class="acc-name"><strong>'+(i.name||'-')+'</strong>'+(i.is_portfolio?' <span class="badge badge-muted" title="One of your own portfolio companies, not a customer. Listed only because the portfolio switch above is ticked.">portfolio</span>':'')+'</td>'+
        '<td class="acc-owner">'+ownerCellHtml(i)+credUndeliveredHtml(i)+'</td>'+
        '<td>'+(i.account_slug||i.slug||'-')+'</td>'+
        '<td>'+planCell+'</td>'+
        '<td><span class="badge '+(i.is_active?'bg-green-100 text-green-700':'bg-red-100 text-red-700')+'">'+(i.is_active?'Active':'Inactive')+'</span></td>'+
        '<td class="text-xs">'+lastSignInHtml(i)+'</td>'+
        '<td class="text-xs text-gray-400">'+((i.created_at||'').slice(0,10))+'</td>'+
        '<td class="text-right">'+(i.user_count===0 && aid ? '<button class="btn btn-sm btn-primary acc-owner" data-acc="'+aid+'" data-name="'+escHtml(String(i.name||''))+'" title="Create the first login for this account and email the details to its owner">Create login</button> ' : '')+(i.owner_credentials_undelivered && aid ? '<button class="btn btn-sm btn-primary acc-resend" data-acc="'+aid+'" data-email="'+escHtml(String(i.owner_email||i.email||''))+'" title="Mint a brand-new password for this account\'s owner and email it">Send login</button> ' : '')+(aid && !i.is_portfolio ? '<button class="btn btn-sm btn-ghost acc-active" data-acc="'+aid+'" data-activate="'+(i.is_active?'0':'1')+'" title="'+(i.is_active?'Suspend this account: every session and every API key for it is refused until you reactivate it. Nothing is deleted and its queued workflow steps stop advancing.':'Reactivate this account: its users and API keys work again, and its queued workflow steps resume.')+'">'+(i.is_active?'Suspend':'Reactivate')+'</button> ' : '')+(aid ? '<button class="btn btn-sm btn-ghost acc-retention" data-acc="'+aid+'" data-days="'+escHtml(String(i.retention_days==null?'':i.retention_days))+'" title="Set this account\'s own retention window, in days">Retention</button> ' : '')+'<button class="btn btn-sm btn-ghost" onclick="event.preventDefault();startImpersonation(\''+aid+'\')">Impersonate</button></td>'+
      '</tr>'}).join('')+'</tbody></table>';
    const a=el.querySelector('#accAll');
    if(a)a.addEventListener('change',()=>{box().forEach(b=>{b.checked=a.checked});sync()});
    box().forEach(b=>b.addEventListener('change',sync));
    // SEARCH (2026-11-17): the guide has always promised "Search for an account" (the
    // admin:accounts actions) and this console carried NO search box on any screen, while
    // every sibling console does. Filter the RENDERED rows as the operator types — name,
    // owner address, slug and plan, lower-cased — hiding non-matches rather than removing
    // them, so the tick state and the "Select probes" picker keep working on the same set.
    // The count line says "N of M" so an empty list reads as "no match", not "no accounts".
    const searchEl=c.querySelector('#accSearch'), countEl=c.querySelector('#accCount');
    const applyFilter=()=>{
      const q=((searchEl&&searchEl.value)||'').trim().toLowerCase();
      let shown=0;
      el.querySelectorAll('tbody tr[data-acc]').forEach(tr=>{
        const hit=!q||(tr.innerText||'').toLowerCase().indexOf(q)>=0;
        tr.style.display=hit?'':'none'; if(hit)shown++;
      });
      if(countEl) countEl.textContent=q
        ? shown+' of '+LIST.length+' accounts match "'+q+'"'
        : LIST.length+' account(s)';
    };
    if(searchEl) searchEl.addEventListener('input',applyFilter);
    applyFilter();
    // The reason a row was KEPT — written into that row's name cell, so it is not a generic toast.
    reasons.forEach(f=>{
      const note=document.createElement('div');
      note.className='text-xs text-red-600';
      note.textContent=f.error;
      const row=el.querySelector('tr[data-acc="'+f.id+'"]');
      const cell=row&&row.querySelector('td.acc-name');
      if(cell)cell.appendChild(note);
      else el.appendChild(note);
    });
    reasons=[];
    // THE OPERATOR'S REMEDY for "I never got the email and I can't sign in" (2026-11-05).
    // POST /admin/accounts/{id}/resend-credentials mints a new password with the app's own
    // generator, clears `users.password_undelivered`, ends the account's sessions and mails it
    // through the welcome template. The password comes back in `handover_password` ONLY when no
    // mail left (reserved address withheld at source, or a send failure) — so it is shown INLINE
    // and stays on screen, never in the 3-second toast: the operator has to hand it over.
    el.querySelectorAll('button.acc-resend').forEach(b=>b.addEventListener('click', async ()=>{
      const aid=b.getAttribute('data-acc'), mail=b.getAttribute('data-email')||'the owner';
      if(!aid) return;
      if(!confirm('Send '+mail+' a brand-new password? Their current password stops working immediately.')) return;
      b.disabled=true; const label=b.textContent; b.textContent='sending...';
      const r=await api('/admin/accounts/'+encodeURIComponent(aid)+'/resend-credentials',{method:'POST',body:'{}'});
      b.disabled=false; b.textContent=label;
      const row=b.closest('tr'), cell=row&&row.querySelector('td.acc-owner');
      const old=row&&row.querySelector('.acc-resend-msg'); if(old)old.remove();
      const note=document.createElement('div');
      note.className='acc-resend-msg text-xs';
      note.style.marginTop='6px';
      const withPassword=(prefix)=>{
        note.textContent=prefix;
        const code=document.createElement('code');
        code.style.cssText='background:#f1f5f9;padding:2px 6px;border-radius:4px';
        code.textContent=(r&&r.handover_password)||'';
        note.appendChild(code);
      };
      if(!r){ note.style.color='#b91c1c'; note.textContent='Could not send a password: '+(LAST_ERR||'the request failed'); }
      else {
        // The latch is CLEARED server-side the moment the password is minted, whether or not a
        // mail left — so the badge and the button describe a state that no longer exists. Drop
        // both; keep the note, because a withheld/failed send is the operator's only copy of the
        // password and it has to stay on screen long enough to hand over.
        const badge=row&&row.querySelector('.badge[title*="never delivered"]');
        if(badge&&badge.parentElement)badge.parentElement.remove();
        if(r.credentials_emailed){ note.style.color='#15803d'; note.textContent='A new password was emailed to '+mail+'.'; }
        else if(r.withheld){ note.style.color='#b45309'; withPassword('Nothing was emailed ('+mail+' is a reserved test address). Hand them this password: '); }
        else { note.style.color='#b45309'; withPassword('No email left the system. Hand them this password: '); }
        b.remove();
      }
      if(cell)cell.appendChild(note);
    }));
    // THE OPERATOR'S REMEDY for a workspace with NO login (2026-11-14). POST
    // /admin/accounts/{id}/owner mints that workspace's first owner with the app's own password
    // generator, its keys in the same transaction, and mails the credentials through the welcome
    // template. A reserved test address is withheld at the source, so the password comes back in
    // `handover_password` and stays INLINE on the row — the operator has to hand it over, and a
    // 3-second toast is not a place to keep a credential.
    el.querySelectorAll('button.acc-owner').forEach(b=>b.addEventListener('click', async ()=>{
      const aid=b.getAttribute('data-acc'); if(!aid) return;
      const label=b.textContent;
      const wsName=b.getAttribute('data-name')||'this account';
      const mail=String(prompt('The email address of the person who should own '+wsName+':','')||'').trim();
      if(!mail) return;
      if(!confirm('Create the first login for '+wsName+' and email the details to '+mail+'?')) return;
      b.disabled=true; b.textContent='creating...';
      const r=await api('/admin/accounts/'+encodeURIComponent(aid)+'/owner',{method:'POST',body:JSON.stringify({email:mail})});
      b.disabled=false; b.textContent=label;
      const row=b.closest('tr'), cell=row&&row.querySelector('td.acc-owner');
      const old=row&&row.querySelector('.acc-owner-msg'); if(old)old.remove();
      const note=document.createElement('div');
      note.className='acc-owner-msg text-xs';
      note.style.marginTop='6px';
      if(!r){ note.style.color='#b91c1c'; note.textContent='Could not create the login: '+(LAST_ERR||'the request failed'); }
      else {
        const pw=(r&&r.handover_password)||'';
        if(r.credentials_emailed){ note.style.color='#15803d'; note.textContent='Login created and the details were emailed to '+mail+'.'; }
        else if(r.withheld){ note.style.color='#b45309'; note.textContent='Login created. Nothing was emailed ('+mail+' is a reserved test address). Hand them this password: '; }
        else { note.style.color='#b45309'; note.textContent='Login created, but no email left the system. Hand them this password: '; }
        if(pw){ const code=document.createElement('code'); code.style.cssText='background:#f1f5f9;padding:2px 6px;border-radius:4px'; code.textContent=pw; note.appendChild(code); }
        // The row now HAS a login: drop the action and the badge it described, and show the address
        // it was given — without re-rendering, which would take the password off the screen.
        b.remove();
        const badge=row&&row.querySelector('.badge[title*="no login at all"]');
        if(badge&&badge.parentElement)badge.parentElement.remove();
        const grey=cell&&cell.querySelector('span.text-gray-400');
        if(grey)grey.textContent=mail;
      }
      if(cell)cell.appendChild(note);
    }));
    // THE OPERATOR'S SUSPENSION SWITCH (kanban t_7f53bd68). PUT /admin/accounts/{id}/active sets
    // `accounts.is_active`, the ONE column both credential paths now read: a suspended account's
    // sessions and API keys are refused 401 on the very next request, and its queued workflow steps
    // stop advancing. Nothing is deleted, so Reactivate is the exact undo. A portfolio row carries no
    // button (the backend refuses those by rule) and the button is only rendered when the API gave a
    // real id.
    el.querySelectorAll('button.acc-active').forEach(b=>b.addEventListener('click', async ()=>{
      const aid=b.getAttribute('data-acc'); if(!aid) return;
      const activate=b.getAttribute('data-activate')==='1';
      if(!activate && !confirm('Suspend this account? Every signed-in user and every API key for it is refused on the next request. Nothing is deleted, and Reactivate undoes it.')) return;
      const label=b.textContent; b.disabled=true; b.textContent=activate?'reactivating...':'suspending...';
      const r=await api('/admin/accounts/'+encodeURIComponent(aid)+'/active',{method:'PUT',body:JSON.stringify({is_active:activate})});
      b.disabled=false; b.textContent=label;
      if(!r){ showMsg('Could not change the account: '+(LAST_ERR||'the request failed'),'error'); return; }
      showMsg(r.message||(activate?'Account reactivated.':'Account suspended.'),'success');
      load();
    }));
    // PER-ACCOUNT RETENTION (PUT /admin/accounts/{id}/retention) — the override the global policy
    // lets an operator set. Shows the account's current days and writes the new number; the
    // server refuses anything below 1 and the sentence comes back verbatim.
    el.querySelectorAll('button.acc-retention').forEach(b=>b.addEventListener('click', async ()=>{
      const aid=b.getAttribute('data-acc'); if(!aid) return;
      const cur=b.getAttribute('data-days')||'';
      const v=prompt('Retention window for this account, in days:', cur||'90');
      if(v===null) return;
      const days=parseInt(String(v).trim(),10);
      if(!days || days<1){ showMsg('Retention days must be at least 1.','error'); return; }
      const r=await api('/admin/accounts/'+encodeURIComponent(aid)+'/retention',{method:'PUT',body:JSON.stringify({retention_days:days})});
      if(!r){ showMsg('Could not change retention: '+(LAST_ERR||'the request failed'),'error'); return; }
      showMsg(r.message||'Account retention updated.','success');
      load();
    }));
    // The picker: count the probe rows the list actually holds, then tick exactly them.
    const pb=c.querySelector('#accProbes');
    if(pb){
      // Live MONITORS are not cleanup candidates (cron 2026-10-19): the tenancy-canary fixtures
      // (`Tenancy Canary A/B`, `probe-canary-*@swiftsoftware.dev`) match the same probe predicate,
      // and a cron re-seeds them in every app — so ticking them for deletion just churns live
      // monitoring. They keep the [probe] badge and stay in the table; only the counter changes.
      const isMonitor=(i)=>/^tenancy canary/i.test(String((i&&i.name)||''))||
        /^probe-canary/i.test(String((i&&(i.owner_email||i.email))||''));
      const isProbe=(i)=>!isMonitor(i)&&(!!probeHarnessOf(i)||isProbeAddress(String((i&&(i.owner_email||i.email))||'')));
      const probes=LIST.filter(isProbe);
      const monitors=LIST.filter(isMonitor).length;
      const mnote=c.querySelector('#accMonitors');
      if(mnote)mnote.textContent=monitors?(monitors+' live monitor(s) excluded'):'';
      pb.textContent='Select probes ('+probes.length+')';
      pb.disabled=probes.length===0;
      pb.onclick=()=>{
        const want=new Set(probes.map(i=>i.id||i.account_id));
        box().forEach(b=>{b.checked=want.has(b.value)});
        sync();
      };
    }
    sync();
  });
  btn.onclick=async()=>{
    const ids=box().filter(b=>b.checked).map(b=>b.value).filter(Boolean);
    if(!ids.length)return;
    if(!confirm('Delete '+ids.length+' account(s)? This permanently removes the account and all of its data. This cannot be undone.'))return;
    btn.disabled=true;
    const r=await api('/admin/accounts/bulk-delete',{method:'POST',body:JSON.stringify({ids})});
    if(!r){showMsg('Delete failed: '+LAST_ERR,'error');load();return}
    const failed=(r&&r.failed)||[];
    reasons=failed;
    const n=(r&&typeof r.deleted==='number')?r.deleted:0;
    showMsg(n+' account(s) deleted'+(failed.length?(' — '+failed.length+' refused or not found'):''),failed.length?'error':'success');
    load();
  };
  load();
}

function renderAdminPortfolio(c){
  c.innerHTML='<div class="card"><div class="flex items-center justify-between mb-4"><h2 class="text-xl font-bold">Portfolio Companies</h2><button class="btn btn-primary btn-sm" id="addP">+ Add Company</button></div><p class="text-xs text-gray-400 mb-4">Your portfolio companies — SwiftSoftware, SwiftImpact, Giraudy Capital, etc. Admin-only. These are YOUR businesses, not customers, so they are held out of the customer list; <b>Open</b> enters a company\'s own account (it impersonates that company, never the account that owns the list). A company with no account behind it says <b>No account</b> rather than offering a button that goes nowhere.</p><div id="plist"><p class="text-gray-400 text-sm">Loading...</p></div></div>';
  api('/portfolio-companies').then(d=>{
    // The API answers a NAMED envelope (`{portfolio_companies:[…]}`); this panel read `d.items`
    // only, so it printed "No companies yet." even when the account had rows (the super-admin has
    // three). unwrapList finds the array whatever the key. The columns are the fields the list route
    // actually returns — `website`/`industry` came from no route at all.
    const items=unwrapList(d);
    const el=c.querySelector('#plist');
    const openForm=(id,row)=>showForm('portfolio','Portfolio Company',['name','domain','email','description'],'/portfolio-companies',id,()=>renderPage(),row);
    c.querySelector('#addP').onclick=()=>openForm(null,null);
    if(!items.length){el.innerHTML='<p class="text-gray-400 text-sm">No companies yet.</p>';return}
    // WHICH ACCOUNT A COMPANY OPENS (2026-11-21). `account_id` is resolved SERVER-side and is never
    // the row's `aid`: `aid` is the account that OWNS this portfolio entry (SwiftSoftware owns
    // Giraudy Capital, SwiftImpact and ZaarHub), so opening it would impersonate the owner and show
    // every company at once. The server resolves the company's OWN account (same id, else the
    // sibling account carrying its slug) and answers null when there is none — measured live
    // 2026-11-21: 7 of 8 rows resolve, SwiftImpact has no account. A null gets the muted badge, never
    // a button that goes nowhere.
    el.innerHTML=`<table class="table"><thead><tr><th>Name</th><th>Account</th><th>Website</th><th>Email</th><th>Description</th><th style="width:200px"></th></tr></thead><tbody>`+
      items.map(i=>{
        const accId=i.account_id?String(i.account_id):'';
        const accCell=accId
          ? '<span class="text-xs">'+(escHtml(i.account_name||'')||'-')+'</span>'
          : '<span class="badge badge-muted" title="No account exists behind this company yet, so there is nothing to open.">No account</span>';
        return `<tr><td><strong>${escHtml(i.name)}</strong></td><td>${accCell}</td><td>${escHtml(i.domain)||'-'}</td><td>${escHtml(i.email)||'-'}</td><td class="text-xs text-gray-500">${escHtml(i.description)||'-'}</td><td class="text-right">
        ${accId?'<button class="btn btn-sm btn-primary" data-open="'+escHtml(accId)+'" title="Enter this company\'s own account">Open</button> ':''}
        <button class="btn btn-sm btn-ghost" data-edit="${escHtml(rowId(i))}">Edit</button>
        <button class="btn btn-sm btn-danger" data-del="${escHtml(rowId(i))}">Del</button>
      </td></tr>`}).join('')+'</tbody></table>';
    // Open = the console's ONE impersonation path, so the support session, its banner and its Stop
    // button behave exactly as they do from the Accounts panel.
    el.querySelectorAll('button[data-open]').forEach(b=>b.onclick=(ev)=>{ev.preventDefault();
      startImpersonation(b.getAttribute('data-open'));});
    // Bound by data attribute and handed the ROW OBJECT the list already holds — no GET <ep>/{id},
    // so Edit opens prefilled with the fields the table shows.
    el.querySelectorAll('button[data-edit]').forEach(b=>b.onclick=(ev)=>{ev.preventDefault();
      const id=b.getAttribute('data-edit');
      openForm(id,items.find(x=>String(rowId(x))===String(id)));});
    el.querySelectorAll('button[data-del]').forEach(b=>b.onclick=(ev)=>{ev.preventDefault();
      delIt('portfolio','Portfolio Company','/portfolio-companies',b.getAttribute('data-del'));});
  });
}

function renderAdminPlans(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-4">Plans Management</h2>'+
    '<p class="text-xs text-gray-400 mb-4">A tier IS its entitlements: the limits and flags below are what the plan gate enforces (<code>plan_limits</code>), so this is where a plan\'s price and what it grants are set. They were reachable in the API (POST/PUT /admin/plans) but absent from this panel, so a tier could be created and then never configured — price and limits frozen at their creation values. A BLANK box is left as it is on save; type a new value to change one. The one exception is <b>Payment link</b>: it is the tier\'s own hosted payment page, and an EMPTY box there CLEARS a stored link (that is how a tier comes off sale-by-link). Flags take true/false.</p>'+
    '<div id="apldata"></div>'+
    // ── CHECK THE PAYMENT PAGES (2026-11-13) ──────────────────────────────────────────────
    // A tier's hosted payment page is proven ONCE, when it is saved. Nothing looked again, and a
    // provider can retire the page: the plan still reads sellable while a buyer pressing Upgrade
    // lands on a 404. This button re-opens every stored page NOW and puts the verdict on the plan
    // it belongs to, instead of a buyer finding out at the till.
    '<div class="flex items-center gap-3 mt-6 mb-3"><button class="btn btn-primary btn-sm" id="ppcheck">Check payment pages</button>'+
    '<span class="text-xs text-gray-500">Re-opens every plan\'s saved payment page and says what a buyer would land on.</span></div>'+
    '<div id="ppresult" class="mb-4"></div></div>';
  // The COLUMN set stays narrow (a readable table); the full settable surface goes to BOTH forms.
  // `checkout_url` is the tier's OWN hosted payment page (2026-10-24): it is the one field that can
  // make a tier sellable on an install with no payment provider key, so it is settable in BOTH forms
  // and shown in the table as Set/dash rather than as a long URL.
  // ── CREDITS INCLUDED PER MONTH (2026-11-07) ────────────────────────────────────────────────
  // The signup grants a new workspace `features->>'credits_monthly'` credits when its tier declares
  // them (src/auth/signup.rs). No tier declared one and NO box on this screen could write it, so the
  // grant never fired: every new workspace started at 0 credits and the dashboard told the customer
  // "Workflows will not run until credits are added" with no way for the operator to fund a tier.
  // `credits_monthly` is accepted by both plan doors (collect_plan_limits) and echoed by
  // GET /admin/plans, so the box prefills what is stored and saving it is what the grant reads.
  const WF_PLAN_FIELDS=['name','slug','price_monthly','price_yearly','is_active','sort_order','description','max_workflows','max_users','industries_allowed','retention_days','max_notify_per_hour','credits_monthly','can_deploy_n8n','has_api_access','payment_provider','checkout_url'];
  renderCRUD(c.querySelector('#apldata'),'plans','Plan',['name','slug','price_monthly','price_yearly','is_active','checkout_url'],'/admin/plans',WF_PLAN_FIELDS,undefined,WF_PLAN_FIELDS);
  // The verdict for each plan's saved payment page, read from the app (it opens the pages
  // server-side, so no payment provider's CORS policy can make a live page look dead).
  const ppb=c.querySelector('#ppcheck');
  if(ppb) ppb.onclick=async()=>{
    const box=c.querySelector('#ppresult');
    ppb.disabled=true; const was=ppb.textContent; ppb.textContent='Checking…';
    box.innerHTML='<div class="text-sm text-gray-500">Opening each plan\'s payment page…</div>';
    const badge=(r)=>r==='ok'?'<span class="badge badge-green">opens</span>'
      :r==='dead'?'<span class="badge badge-red">dead page — a buyer lands on nothing</span>'
      :r==='not_https'?'<span class="badge badge-yellow">not an https address</span>'
      :r==='needs_browser'?'<span class="badge badge-yellow">refuses a script — open it yourself</span>'
      :'<span class="badge badge-yellow">could not be reached from here</span>';
    try{
      const r=await api('/admin/plans/payment-pages/check',{method:'POST',body:JSON.stringify({})});
      const rows=(r&&r.plans)||[];
      box.innerHTML='<div class="text-sm mb-2">'+escHtml((r&&r.message)||'')+'</div>'
        +(rows.length?'<table class="w-full text-sm"><tbody>'+rows.map(p=>'<tr><td class="py-1 pr-3">'+escHtml(String(p.name||''))
          +(p.active?'':' <span class="text-xs text-gray-400">(not on sale)</span>')+'</td><td class="py-1">'+badge(p.reason)
          +(p.status?' <span class="text-xs text-gray-400">HTTP '+escHtml(String(p.status))+'</span>':'')+'</td></tr>').join('')+'</tbody></table>':'');
    }catch(e){ box.innerHTML='<div class="text-sm text-red-700">'+escHtml((e&&e.message)||'The check could not run just now.')+'</div>'; }
    ppb.disabled=false; ppb.textContent=was||'Check payment pages';
  };
}

// --- Feature definitions (2026-12-15) --------------------------------------------------------
// WHY THIS SCREEN EXISTS: GET /admin/feature-definitions answers the catalogue of every feature a
// plan can gate or grant (name, what it controls, type, unit, category, order), but the console had
// nowhere to show it — an operator could edit a plan's limits without ever seeing the full list of
// features available to gate, or what each one controls. This screen is that list, grouped by
// category, read straight from the endpoint. Read-only: the per-plan values are set on Admin → Plans.
function renderFeatureDefinitions(c){
  c.innerHTML='<div class="card"><div class="flex items-center justify-between mb-2">'
    +'<h2 class="text-xl font-bold">Feature definitions</h2>'
    +'<button class="btn btn-sm btn-outline" id="fdRefresh">Refresh</button></div>'
    +'<p class="text-xs text-gray-400 mb-4">Every feature a plan can gate or grant, grouped by category. '
    +'This is the catalogue the plan editor draws from — the name, what it controls, its type, its unit and its order. '
    +'It is read-only here: the per-plan values are set on <b>Admin → Plans</b>, where each plan form lists the limits and flags it grants.</p>'
    +'<div id="fddata"><p class="text-gray-400 text-sm">Loading…</p></div></div>';
  const box=c.querySelector('#fddata');
  c.querySelector('#fdRefresh').onclick=()=>load();
  const CAT={limits:'Limits',access:'Access',retention:'Retention',support:'Support'};
  function catLabel(cat){ return CAT[cat]||(String(cat||'').charAt(0).toUpperCase()+String(cat||'').slice(1)); }
  async function load(){
    const r=await api('/admin/feature-definitions');
    if(r===null){ box.innerHTML='<p class="text-sm text-red-600">Could not read the feature definitions: '+(LAST_ERR||'request failed')+'</p>'; return; }
    const feats=(r&&r.features)||[];
    if(!feats.length){ box.innerHTML='<p class="text-gray-400 text-sm">No feature definitions yet.</p>'; return; }
    const groups={};
    feats.forEach(f=>{ const cat=f.category||'general'; (groups[cat]=groups[cat]||[]).push(f); });
    const cats=Object.keys(groups).sort();
    let html='';
    cats.forEach(cat=>{
      html+='<h3 class="font-semibold text-gray-800 mt-5 mb-2">'+escHtml(catLabel(cat))+'</h3>'
        +'<table class="table text-sm"><thead><tr>'
        +'<th class="text-left">Feature</th><th class="text-left">What it controls</th>'
        +'<th class="text-left">Type</th><th class="text-left">Unit</th><th class="text-right">Order</th>'
        +'</tr></thead><tbody>';
      groups[cat].forEach(f=>{
        html+='<tr>'
          +'<td><span class="font-medium">'+escHtml(f.label||f.key||'')+'</span>'
          +'<div class="text-xs text-gray-400 font-mono">'+escHtml(f.key||'')+'</div></td>'
          +'<td class="text-gray-600">'+escHtml(f.description||'')+'</td>'
          +'<td>'+escHtml(f.value_type||'')+'</td>'
          +'<td class="text-gray-500">'+escHtml(f.unit||'—')+'</td>'
          +'<td class="text-right text-gray-500">'+escHtml(String(f.sort_order!=null?f.sort_order:''))+'</td>'
          +'</tr>';
      });
      html+='</tbody></table>';
    });
    box.innerHTML=html+'<p class="text-xs text-gray-400 mt-4">'+feats.length+' feature(s) across '+cats.length+' categor'+(cats.length===1?'y':'ies')+'.</p>';
  }
  load();
}

function renderIndustrySources(c){
  c.innerHTML='<div class="card"><div class="flex items-center justify-between mb-4"><h2 class="text-xl font-bold">Industry Sources</h2><button class="btn btn-primary btn-sm" id="seedBtn">Seed defaults</button></div>'+
    '<p class="text-xs text-gray-400 mb-4">One row per data source feeding the industry dashboards. <b>Seed defaults</b> inserts the built-in sources for every active industry (POST /admin/industry-sources/seed) — it was served but unreachable from this panel before.</p>'+
    '<div id="isdata"></div></div>';
  c.querySelector('#seedBtn').onclick=async()=>{
    if(!confirm('Seed the default industry sources for every active industry?'))return;
    const r=await api('/admin/industry-sources/seed',{method:'POST',body:JSON.stringify({})});
    showMsg(r?('Seeded '+(r.created??r.count??r.seeded??'the')+' source(s)'):'Seed failed');
    renderPage();
  };
  // `upsert:true` (measured live 2026-10-14): this resource's ONLY write is POST /admin/industry-sources,
  // an ON CONFLICT (industry_slug, source_name) DO UPDATE. The /{id} route serves DELETE only, so the
  // generic Edit's PUT answered 405 and the fixed panel offered an Edit that could never save. Edit now
  // posts the same upsert the Add form does, prefilled from the row.
  // The field list is passed THREE ways on purpose: it is the table's columns, the Edit modal's
  // inputs and the Add modal's inputs. Without the explicit `editFields` argument renderCRUD falls
  // back to `['name']`, so Edit opened with ONE stray box named `name` — a field the upsert POST
  // does not accept (CreateSourceRequest wants industry_slug/source_name/...), which would have
  // answered a deserialisation 4xx the moment it was saved (measured live 2026-10-14).
  const IS_FIELDS=['industry_slug','source_name','source_type','endpoint','refresh_cadence','credit_cost','is_active'];
  renderCRUD(c.querySelector('#isdata'),'industry-sources','Industry Source',IS_FIELDS,{list:'/admin/industry-sources',create:'/admin/industry-sources',del:'/admin/industry-sources',upsert:true,ints:['credit_cost']},IS_FIELDS);

  // The five feeds every seeded source names (GET /api/v1/satellite/*). Until 2026-11-06 all five
  // answered 404 while this panel listed 115 active sources pointing at them; the endpoints exist
  // now, so the panel PROVES it with a live read instead of asking the operator to trust the
  // stored `endpoint` string.
  const IS_FEEDS=[['market-research','Market research','/satellite/market-research'],['news','News & mentions','/satellite/news'],['competitors','Competitors','/satellite/competitors'],['leads','Leads','/satellite/leads'],['trends','Trends','/satellite/trends']];
  const fbox=document.createElement('div');
  fbox.className='card mt-6';
  fbox.innerHTML='<h2 class="text-xl font-bold mb-1">Feed status</h2>'
   +'<p class="text-xs text-gray-400 mb-4">Each source above names an endpoint in this app. This reads every one now and reports what it actually answers \u2014 a live response, not a stored flag.</p>'
   +'<div id="isfeeds"><p class="text-gray-400 text-sm">Loading...</p></div>'
   +'<div id="isfeeditems" class="mt-4"></div>';
  c.appendChild(fbox);
  (async()=>{
    const el=fbox.querySelector('#isfeeds'), det=fbox.querySelector('#isfeeditems');
    const out=[];
    for(const pair of IS_FEEDS){
      const slug=pair[0], label=pair[1], path=pair[2];
      const d=await api(path);
      if(d===null){
        out.push('<tr><td>'+escHtml(label)+'</td><td><span class="badge badge-yellow">unavailable</span></td><td class="text-xs text-gray-400">'+escHtml(LAST_ERR||'-')+'</td><td></td></tr>');
        continue;
      }
      const n=(d&&typeof d.count==='number')?d.count:((d&&d.items&&d.items.length)||0);
      out.push('<tr><td>'+escHtml(label)+'</td><td><span class="badge badge-green">answering</span></td><td>'+n+'</td><td><button class="btn btn-sm" data-feed="'+slug+'" data-feed-path="'+escHtml(path)+'" data-label="'+escHtml(label)+'">View</button></td></tr>');
    }
    if(!el)return;
    el.innerHTML='<table class="table"><thead><tr><th>Feed</th><th>Status</th><th>Rows</th><th></th></tr></thead><tbody>'+out.join('')+'</tbody></table>';
    el.querySelectorAll('button[data-feed]').forEach(b=>{
      b.onclick=async()=>{
        const label=b.getAttribute('data-label');
        const d=await api(b.getAttribute('data-feed-path'));
        if(d===null){det.innerHTML='<p class="text-sm">'+escHtml(LAST_ERR||'Feed unavailable')+'</p>';return}
        const items=(d&&d.items)||[];
        if(!items.length){det.innerHTML='<p class="text-gray-400 text-sm">'+escHtml(label)+': no rows stored for this account yet.</p>';return}
        const cols=Object.keys(items[0]);
        det.innerHTML='<h3 class="font-bold mb-2">'+escHtml(label)+'</h3><div class="overflow-auto"><table class="table"><thead><tr>'
          +cols.map(k=>'<th>'+escHtml(k)+'</th>').join('')+'</tr></thead><tbody>'
          +items.map(it=>'<tr>'+cols.map(k=>'<td class="text-xs">'+escHtml(it[k]==null?'':String(it[k]))+'</td>').join('')+'</tr>').join('')
          +'</tbody></table></div>';
      };
    });
  })();
}

// --- Checkout Sessions (GET /checkout/sessions -> {sessions:[...]}) — read-only history ---

function renderSiteConfig(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-4">Site Configuration</h2><p class="text-xs text-gray-400 mb-4">SEO, tracking, legal pages, and homepage content. Changes are materialized on the host within 5 minutes.</p><div id="scdata"><p class="text-gray-400 text-sm">Loading...</p></div></div>';
  var L=function(n,v,t){var tp=t||"text";return tp==="textarea"?"<div class=\"form-group\"><label class=\"block text-xs font-medium text-gray-500\">"+v+"</label><textarea class=\"input\" name=\""+n+"\" rows=\"3\"></textarea></div>":"<div class=\"form-group\"><label class=\"block text-xs font-medium text-gray-500\">"+v+"</label><input class=\"input\" type=\""+tp+"\" name=\""+n+"\"></div>"};
  var GV=function(id){var el=document.querySelector('[name="'+id+'"]');return el?el.value:""};
  api("/admin/site").then(function(d){
    if(!d){c.querySelector("#scdata").innerHTML="<p class=\"text-red-400\">Not available.</p>";return}
    var hp=d.homepage||{};
    var h="";
    h+="<div class=\"space-y-4\">";
    h+="<div class=\"border-b pb-4\"><h3 class=\"font-semibold text-gray-700 mb-2\">🔍 SEO & Meta</h3>";
    h+=L("title","Page Title")+L("description","Meta Description","textarea");
    h+=L("keywords","Keywords","textarea")+L("canonical_url","Canonical URL");
    h+=L("og_title","OG Title")+L("og_description","OG Description","textarea");
    h+=L("og_image_url","OG Image URL")+L("favicon_url","Favicon URL");
    h+="</div>";
    h+="<div class=\"border-b pb-4\"><h3 class=\"font-semibold text-gray-700 mb-2\">📊 Analytics & Tracking</h3>";
    h+=L("ga_id","Google Analytics ID")+L("gtm_id","Google Tag Manager ID");
    h+=L("head_scripts","Head Scripts","textarea")+L("body_scripts","Body Scripts","textarea");
    h+="</div>";
    h+="<div class=\"border-b pb-4\"><h3 class=\"font-semibold text-gray-700 mb-2\">🏠 Homepage</h3>";
    h+=L("homepage_logo_text","Logo Text")+L("homepage_sign_in_url","Sign In URL");
    h+=L("homepage_nav_cta_text","Nav CTA Text")+L("homepage_headline","Headline (HTML ok)","textarea");
    h+=L("homepage_subheadline","Subheadline","textarea")+L("homepage_button_text","CTA Button");
    h+=L("homepage_secondary_button_text","Secondary Button");
    h+=L("homepage_features_heading","Features Heading");
    h+=L("homepage_cta_heading","CTA Heading")+L("homepage_cta_text","CTA Text","textarea");
    h+=L("homepage_footer_text","Footer Text");
    h+="</div>";
    h+="<div class=\"border-b pb-4\"><h3 class=\"font-semibold text-gray-700 mb-2\">⚖️ Legal Pages</h3>";
    h+="<p class=\"text-xs text-gray-400 mb-2\">These render on your marketing site at /terms.html, /privacy.html, and /refunds.html.</p>";
    h+=L("legal_tos","Terms of Service","textarea")+L("legal_privacy","Privacy Policy","textarea");
    h+=L("legal_refunds","Refund & Cancellation Policy","textarea");
    h+="</div>";
    h+="<div><h3 class=\"font-semibold text-gray-700 mb-2\">📋 Structured Data (JSON-LD)</h3>";
    h+=L("schema_json","Schema.org JSON","textarea");
    h+="</div>";
    h+="<button class=\"btn btn-primary\" id=\"savesite\">Save Site Configuration</button><span id=\"savestatus\" class=\"text-sm ml-3\"></span></div>";
    c.querySelector("#scdata").innerHTML=h;
    // Populate values
    var fv=function(nm,v){var el=document.querySelector('[name="'+nm+'"]');if(el)el.value=v||""};
    fv("title",d.title);fv("description",d.description);fv("keywords",d.keywords);
    fv("canonical_url",d.canonical_url);fv("og_title",d.og_title);fv("og_description",d.og_description);
    fv("og_image_url",d.og_image_url);fv("favicon_url",d.favicon_url);
    fv("ga_id",d.ga_id);fv("gtm_id",d.gtm_id);fv("head_scripts",d.head_scripts);fv("body_scripts",d.body_scripts);
    fv("homepage_logo_text",hp.logo_text);fv("homepage_sign_in_url",hp.sign_in_url);
    fv("homepage_nav_cta_text",hp.nav_cta_text);fv("homepage_headline",hp.headline);
    fv("homepage_subheadline",hp.subheadline);fv("homepage_button_text",hp.button_text);
    fv("homepage_secondary_button_text",hp.secondary_button_text);
    fv("homepage_features_heading",hp.features_heading);fv("homepage_cta_heading",hp.cta_heading);
    fv("homepage_cta_text",hp.cta_text);fv("homepage_footer_text",hp.footer_text);
    fv("legal_tos",d.legal_tos);fv("legal_privacy",d.legal_privacy);fv("legal_refunds",d.legal_refunds);
    fv("schema_json",d.schema_json);
    document.getElementById("savesite").onclick=async function(){
      var body={};
      body.title=GV("title");body.description=GV("description");body.keywords=GV("keywords");
      body.canonical_url=GV("canonical_url");body.og_title=GV("og_title");body.og_description=GV("og_description");
      body.og_image_url=GV("og_image_url");body.favicon_url=GV("favicon_url");
      body.ga_id=GV("ga_id");body.gtm_id=GV("gtm_id");body.head_scripts=GV("head_scripts");body.body_scripts=GV("body_scripts");
      // `homepage.features` is deliberately NOT posted: the panel has no features editor and nothing
      // reads the key (kanban t_e8bfd1f3) — posting an empty array only kept a dead key alive in the
      // settings row. The six feature cards are shipped page copy.
      body.homepage={logo_text:GV("homepage_logo_text"),sign_in_url:GV("homepage_sign_in_url"),nav_cta_text:GV("homepage_nav_cta_text"),headline:GV("homepage_headline"),subheadline:GV("homepage_subheadline"),button_text:GV("homepage_button_text"),secondary_button_text:GV("homepage_secondary_button_text"),features_heading:GV("homepage_features_heading"),cta_heading:GV("homepage_cta_heading"),cta_text:GV("homepage_cta_text"),footer_text:GV("homepage_footer_text")};
      body.legal_tos=GV("legal_tos");body.legal_privacy=GV("legal_privacy");body.legal_refunds=GV("legal_refunds");
      body.schema_json=GV("schema_json");
      var st=document.getElementById("savestatus");st.textContent="Saving...";st.className="text-sm ml-3 text-blue-600";
      var r=await api("/admin/site",{method:"PUT",body:JSON.stringify(body)});
      if(r){st.textContent="Saved! Pages materialize on the host within 5 minutes.";st.className="text-sm ml-3 text-green-600"}
      else{st.textContent="Error saving.";st.className="text-sm ml-3 text-red-600"}
    };
  }).catch(function(){c.querySelector("#scdata").innerHTML="<p class=\"text-red-400\">Not available.</p>"});
}
// Init
// This script sits in <head>, so it runs BEFORE the parser has created <body> and
// document.body is still null — renderApp()/renderLogin() both start with
// document.body.innerHTML='' and threw "Cannot set properties of null", leaving
// admin.workflowswift.com a blank page for every account. Wait for the DOM instead.
/// (JS) Refresh the Support tab's waiting count from the operator queue (2026-11-07).
/// The route answers `open_count` from the DATABASE over the whole queue, so the badge is the real
/// backlog and a workspace's own ticket or a contact-page message both raise it. Read-only, admin
/// only (a tenant token would be refused 403, and the tab is hidden from a tenant anyway).
function renderAdminCreditPacks(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-4">Credit Packs</h2>'+
    '<p class="text-xs text-gray-400 mb-4">The credit packs an account can request from its Credits screen: each one is its name, how many credits it grants, and the price shown. Deleting a pack retires it from sale (the row is kept).</p>'+
    '<div id="cpdata"></div></div>';
  const CP_FIELDS=['name','credits','price','is_active'];
  renderCRUD(c.querySelector('#cpdata'),'credit-packs','Credit Pack',CP_FIELDS,{list:'/admin/credit-packages',create:'/admin/credit-packages',del:'/admin/credit-packages',ints:['credits']},CP_FIELDS);
}

// ===== TEMPLATE LIBRARY (kanban t_e923a89b) =====
// The operator's view of the same rows the customer sees: the shared library (one row per template,
// with the PLAN TIER it needs and how many accounts hold a copy), and one row per account showing
// what it already holds. Both controls are data changes — no deploy — because templates are records
// (migration 144): `min_tier_slug` is what the provisioning function compares against the account's
// tier rank, and "Add missing" runs the same function the signup and plan-change triggers run.
function renderAdminTemplateLibrary(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-2">Template Library</h2>'
    +'<p class="text-xs text-gray-500 mb-3">Guide: set the tier each template needs; every account receives its own editable copy of what its tier allows, on creation and on every plan change, and no copy a customer edited is ever rewritten here. Every account is pre-populated with the templates its plan tier allows, as its own editable copy — on creation, and again on every plan change. A template needs a tier here; lowering it hands the template to the accounts that now qualify the moment you save, and no existing copy is ever changed. <strong>Add missing</strong> re-runs the same provisioning for one account.</p>'
    +'<div id="tlib-status" class="text-xs mb-3"></div>'
    +'<h3 class="font-semibold mb-2">The library</h3><div id="tlib-library" class="text-sm text-gray-500">Loading…</div>'
    +'<h3 class="font-semibold mt-6 mb-2">Accounts</h3><div id="tlib-accounts" class="text-sm text-gray-500">Loading…</div></div>';
  const esc=(x)=>String(x==null?'':x).replace(/[<>&"]/g,ch=>({'<':'&lt;','>':'&gt;','&':'&amp;','"':'&quot;'}[ch]));
  const status=(msg,err)=>{const el=c.querySelector('#tlib-status');if(el){el.style.color=err?'#b91c1c':'#166534';el.textContent=msg||'';}};

  const load=async()=>{
    const d=await api('/admin/template-library');
    if(!d){status(LAST_ERR||'Could not read the library',true);return;}
    const tiers=d.tiers||[];
    const lib=d.library||[];
    c.querySelector('#tlib-library').innerHTML='<table class="table w-full"><thead><tr>'
      +'<th>Template</th><th>Needs plan</th><th>Steps</th><th>Accounts holding it</th><th>Edited copies</th></tr></thead><tbody>'
      +lib.map(t=>'<tr><td><strong>'+esc(t.name)+'</strong>'+(t.library_key?'<br><span class="text-xs text-gray-400">'+esc(t.library_key)+'</span>':'')+'</td>'
        +'<td><select data-tier-for="'+esc(t.id)+'">'+tiers.map(tr=>'<option value="'+esc(tr.slug)+'"'+(tr.slug===t.min_tier_slug?' selected':'')+'>'+esc(tr.name)+'</option>').join('')+'</select>'
        +(t.tier_known?'':'<div class="text-xs" style="color:#b91c1c">unknown tier — nobody receives this</div>')+'</td>'
        +'<td>'+Number(t.steps||0)+'</td><td>'+Number(t.installed_count||0)+'</td><td>'+Number(t.edited_count||0)+'</td></tr>').join('')
      +'</tbody></table>';
    c.querySelectorAll('[data-tier-for]').forEach(sel=>sel.addEventListener('change',async()=>{
      const id=sel.getAttribute('data-tier-for');
      status('Saving…');
      const r=await api('/admin/template-library/'+id,{method:'PUT',body:JSON.stringify({min_tier_slug:sel.value})});
      if(!r){status(LAST_ERR||'Could not change that tier',true);return;}
      status(r.message||'Saved');
      load();
    }));
    const accts=d.accounts||[];
    c.querySelector('#tlib-accounts').innerHTML='<table class="table w-full"><thead><tr>'
      +'<th>Account</th><th>Plan</th><th>Templates held</th><th></th></tr></thead><tbody>'
      +accts.map(a=>'<tr><td>'+esc(a.name)+'<br><span class="text-xs text-gray-400">'+esc(a.account_slug)+'</span></td>'
        +'<td>'+esc(a.plan_name)+'</td><td>'+Number(a.template_count||0)+'</td>'
        +'<td><button class="btn btn-sm btn-outline" data-provision="'+esc(a.id)+'" data-name="'+esc(a.name)+'">Add missing</button></td></tr>').join('')
      +'</tbody></table>';
    c.querySelectorAll('[data-provision]').forEach(b=>b.addEventListener('click',async()=>{
      b.disabled=true;
      const r=await api('/admin/accounts/'+b.getAttribute('data-provision')+'/template-library/provision',{method:'POST',body:'{}'});
      b.disabled=false;
      if(!r){status(LAST_ERR||'Could not add the missing templates',true);return;}
      status(r.message||'Done');
      load();
    }));
  };
  load();
}
