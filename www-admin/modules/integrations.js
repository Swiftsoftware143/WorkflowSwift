"use strict";
function renderIntegrationTargets(c){
  c.innerHTML='<div class="card"><div class="flex items-center justify-between mb-4"><h2 class="text-xl font-bold">Integration Targets</h2><button class="btn btn-primary btn-sm" id="tgtAdd">+ Add</button></div>'
    +'<p class="text-xs text-gray-400 mb-4">A target needs a URL source: a webhook URL, or a provider preset from the catalogue (GET /provider-presets) whose base_url the dispatch resolves and appends the step\'s path to. Targets are aid-scoped.</p>'
    +'<div id="tgtList"><p class="text-gray-400 text-sm">Loading...</p></div></div>';
  const list=c.querySelector('#tgtList');
  const load=async()=>{
    const d=await api('/integration-targets');
    if(d===null){list.innerHTML='<p class="text-red-400 text-sm">Could not load targets: '+escHtml(LAST_ERR||'request failed')+'</p>';return}
    const items=(d&&d.integration_targets)||[];
    if(!items.length){list.innerHTML='<p class="text-gray-400 text-sm">No targets yet.</p>';return}
    list.innerHTML='<table class="table"><thead><tr><th>Name</th><th>Provider</th><th>Preset</th><th>Webhook URL</th><th>Active</th><th style="width:130px"></th></tr></thead><tbody>'
      +items.map(t=>'<tr><td><strong>'+escHtml(t.name)+'</strong></td><td>'+escHtml(t.provider)+'</td>'
        +'<td>'+(t.provider_preset?escHtml(t.provider_preset):'<span class="text-gray-400">none</span>')+'</td>'
        +'<td class="text-xs">'+(t.webhook_url?escHtml(t.webhook_url):'<span class="text-gray-400">none</span>')+'</td>'
        +'<td>'+(t.is_active?'Active':'Inactive')+'</td>'
        +'<td class="text-right"><button class="btn btn-sm btn-ghost" data-edit="'+escHtml(t.id)+'">Edit</button>'
        +'<button class="btn btn-sm btn-danger" data-del="'+escHtml(t.id)+'">Del</button></td></tr>').join('')
      +'</tbody></table>';
    list.querySelectorAll('[data-edit]').forEach(b=>b.onclick=()=>form(b.getAttribute('data-edit')));
    list.querySelectorAll('[data-del]').forEach(b=>b.onclick=async()=>{
      if(!confirm('Delete this target?'))return;
      const id=b.getAttribute('data-del');
      const r=await api('/integration-targets/'+encodeURIComponent(id),{method:'DELETE'});
      showMsg(r?'Deleted':('Delete failed: '+(LAST_ERR||'request failed')),r?undefined:'error');
      if(r)load();
    });
  };
  const form=async(id)=>{
    // The catalogue is the app's own routable-provider list; if it cannot be read, a literal-URL
    // target is still perfectly creatable, so this degrades to "none" instead of blocking the form.
    let presets=[];
    const pd=await api('/provider-presets');
    if(pd&&pd.providers)presets=pd.providers;
    let item={};
    if(id){const d=await api('/integration-targets');const it=((d&&d.integration_targets)||[]).find(x=>x.id===id);if(it)item=it}
    const modal=h('div',{className:'modal-overlay',onclick:function(e){if(e.target===modal)modal.remove()}});
    const box=h('div',{className:'modal-box'});
    box.innerHTML='<h2 class="text-lg font-bold mb-4">'+(id?'Edit':'Add')+' Integration Target</h2>'
      +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Name</label><input class="input" id="tg_name" value="'+escHtml(item.name||'')+'"></div>'
      +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Provider label</label><input class="input" id="tg_provider" value="'+escHtml(item.provider||'webhook')+'"></div>'
      +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Provider preset</label>'
      +'<select class="input" id="tg_preset"><option value="">none (route by webhook URL)</option>'
      +presets.map(p=>'<option value="'+escHtml(p.key)+'"'+(item.provider_preset===p.key?' selected':'')+'>'+presetLabel(p)+'</option>').join('')
      +'</select></div>'
      +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Webhook URL</label>'
      +'<input class="input" id="tg_url" value="'+escHtml(item.webhook_url||'')+'" placeholder="https://… (leave blank when a preset routes the target)"></div>'
      +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Active</label>'
      +'<input type="checkbox" id="tg_active" '+(item.is_active===false?'':'checked')+'></div>'
      +'<div id="tg_msg" class="text-sm mb-2"></div>'
      +'<div class="flex justify-end gap-2"><button class="btn btn-ghost" id="tg_cancel">Cancel</button><button class="btn btn-primary" id="tg_save">Save</button></div>';
    box.querySelector('#tg_cancel').onclick=()=>modal.remove();
    box.querySelector('#tg_save').onclick=async()=>{
      const preset=box.querySelector('#tg_preset').value;
      const url=box.querySelector('#tg_url').value.trim();
      const msg=box.querySelector('#tg_msg');
      if(preset===''&&url===''){msg.className='text-sm mb-2 text-red-500';msg.textContent='A target needs a webhook URL or a provider preset.';return}
      // provider_preset goes as null when "none" is chosen so the field can be CLEARED; the API reads
      // an absent field as "leave alone" and an explicit null as "clear" (same contract as api_key).
      const body={name:box.querySelector('#tg_name').value.trim()||'Target',
                  provider:box.querySelector('#tg_provider').value.trim()||'webhook',
                  provider_preset:preset===''?null:preset,
                  webhook_url:url,
                  is_active:box.querySelector('#tg_active').checked};
      const r=await api(id?'/integration-targets/'+encodeURIComponent(id):'/integration-targets',{method:id?'PUT':'POST',body:JSON.stringify(body)});
      if(r){showMsg('Saved!');modal.remove();load()}
      else{msg.className='text-sm mb-2 text-red-500';msg.textContent='Error saving: '+(LAST_ERR||'request failed')}
    };
    modal.appendChild(box);document.body.appendChild(modal);
  };
  c.querySelector('#tgtAdd').onclick=()=>form(null);
  load();
}

// The providers this platform actually uses, enumerated from the code:
/// integration_provider_presets (migration 045 + the preset seed), the AI providers in
/// src/handlers/user_integration_handler.rs, and the email providers in the admin email
/// settings. Keep this list and that union in step.
// 2026-10-11 programme run: this list is validated against `available_providers` by
// POST /provider-keys, and three of its old entries could never be saved —
// `mailchimp` (no transport in EMAIL_PROVIDERS and nothing reads it) and `webhook` (a per-step
// Notify CHANNEL whose URL lives in the step config, not a stored provider key) are gone, and
// `coreswift_crm` was corrected to the catalogue's real key `coreswift`. `gemini` and `sendgrid`
// stayed: both ARE callable (AI_PROVIDERS / EMAIL_PROVIDERS) and gained catalogue rows in 086.

const PROVIDER_SLOTS = [
  ['openai','OpenAI'], ['anthropic','Anthropic'], ['deepseek','DeepSeek'], ['gemini','Google Gemini'],
  ['mailgun','Mailgun'], ['sendgrid','SendGrid'], ['sendiio','Sendiio'],
  ['n8n','n8n'], ['coreswift','CoreSwift CRM'], ['smtp','SMTP'],
];

// Written out by hand because the generic renderCRUD form CANNOT work for a credential:
// it renders one plain-text input per field name, and this panel was declared as
// ['provider','key_prefix','is_active'] — so there was no input for the secret at all.
// Every save posted {provider,key_prefix,is_active}, and the API correctly answered
// 400 "api_key is required": the admin side had NO SLOT to enter a key. `key_prefix`
// is not even a property of the response, so that list column was always blank too.
// The provider list is the INSTALL's catalogue (GET /api/v1/available-providers), never a list kept
// by hand in this file. Measured live 2026-10-30: `google_places` is ACTIVE in `available_providers`
// — the table Prospecting's handler reads — yet this select carried four AI providers only, so the
// one key that makes Prospecting work could not be entered anywhere, while the guide AND the app's
// own refusal ("Connect the Google Places key under Provider Keys") both pointed the customer here.
// A catalogue-driven list cannot drift from the handlers again; the hand-kept list stays only as the
// fallback for a console that cannot reach the API.

async function providerOptions(){
  try {
    const d = await api('/available-providers');
    const rows = (d && (d.available_providers || d.providers)) || [];
    const opts = rows.filter(p => p && p.key && !p.coming_soon).map(p => [p.key, p.name || p.key]);
    if (opts.length) return opts;
  } catch (e) {}
  return PROVIDER_SLOTS;
}

async function renderProviderKeys(c){
  const opts = await providerOptions();
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-2">Provider Keys</h2>'
    +'<p class="text-xs text-gray-400 mb-4">Per-account API keys for the providers this platform uses. '
    +'Reads only ever return a mask; the Encrypted column states whether the saved copy is encrypted at rest.</p>'
    +'<div class="grid grid-cols-1 md:grid-cols-4 gap-3 items-end mb-5">'
    +'<div><label class="block text-xs font-medium text-gray-500 mb-1">Provider</label>'
    +'<select id="pk_provider" class="input">'
    +opts.map(function(s){return '<option value="'+s[0]+'">'+s[1]+' ('+s[0]+')</option>'}).join('')
    +'</select></div>'
    +'<div class="md:col-span-2"><label class="block text-xs font-medium text-gray-500 mb-1">API key</label>'
    +'<input id="pk_key" class="input" type="password" autocomplete="new-password" '
    +'placeholder="paste the provider key"></div>'
    +'<div><button class="btn btn-primary" id="pk_save">Save key</button></div>'
    +'</div><div id="pkdata"><p class="text-gray-400 text-sm">Loading...</p></div></div>';

  const list=c.querySelector('#pkdata');
  const short=(p)=>{const i=opts.findIndex(s=>s[0]===p);return i>=0?opts[i][1]:p};

  const load=async()=>{
    const d=await api('/provider-keys');
    const items=(d&&d.provider_keys)||[];
    if(!items.length){
      list.innerHTML='<p class="text-gray-400 text-sm">No provider keys stored yet. Pick a provider above, paste its key and press Save — an empty slot is fine, it is filled when the key arrives.</p>';
      return;
    }
    list.innerHTML='<table class="table"><thead><tr><th>Provider</th><th>Key</th><th>Stored</th><th>Encrypted</th><th>Active</th><th></th></tr></thead><tbody>'
      +items.map(k=>'<tr><td><strong>'+short(k.provider)+'</strong>'
        +'<span class="text-xs text-gray-400 ml-2">'+k.provider+'</span></td>'
        +'<td>'+(k.api_key||'(empty)')+'</td>'
        +'<td class="text-xs text-gray-500">'+String(k.updated_at||k.created_at||'').slice(0,10)+'</td>'
        +'<td>'+(k.has_key===false?'<span class="text-gray-400">'+"\u2014"+'</span>':(k.sealed===true?'<span style="background:#dcfce7;color:#166534;padding:2px 8px;border-radius:9999px;font-size:12px" data-pk="sealed">'+"\uD83D\uDD12 encrypted"+'</span>':'<span style="background:#fee2e2;color:#991b1b;padding:2px 8px;border-radius:9999px;font-size:12px" data-pk="plain">'+"\u26A0 in the clear"+'</span>'))+'</td>'
        +'<td>'+(k.is_active?'Yes':'No')+'</td>'
        +'<td class="text-right"><button class="btn btn-sm btn-danger" data-del="'+k.provider+'">Delete</button></td></tr>').join('')
      +'</tbody></table>';
    list.querySelectorAll('button[data-del]').forEach(b=>b.onclick=async()=>{
      const p=b.getAttribute('data-del');
      if(!confirm('Delete the stored key for '+p+'?'))return;
      const r=await api('/provider-keys/'+encodeURIComponent(p),{method:'DELETE'});
      showMsg(r?'Deleted '+p:('Delete failed: '+LAST_ERR),r?undefined:'error');
      load();
    });
  };

  c.querySelector('#pk_save').onclick=async()=>{
    const provider=c.querySelector('#pk_provider').value;
    const api_key=c.querySelector('#pk_key').value.trim();
    if(!api_key){showMsg('Paste the key value first — an empty value is rejected by the API.','error');return}
    const r=await api('/provider-keys',{method:'POST',body:JSON.stringify({provider,api_key})});
    if(r){showMsg('Stored key for '+provider);c.querySelector('#pk_key').value='';load();}
    else showMsg('Save failed: '+LAST_ERR,'error');
  };

  load();
}

// --- Payments: Payment Providers (kanban t_cp-pay-ui) ---
// This panel was `renderCRUD(c,'payments','Payment Provider',['provider_type','is_active'],'/payment-providers')`,
// and against THIS resource the generic CRUD cannot work — three independent measurements:
//   * Add posts only provider_type + is_active, but POST /payment-providers refuses a create with no
//     api_key ("api_key is required when creating a new provider") — measured live: 400.
//   * the generic Edit does GET <ep>/<id> then PUT <ep>/<id>; NEITHER route exists for this resource
//     (both answer 405 Method Not Allowed) — so Edit could never open or save.
//   * the generic Del sends the row's `id` (a uuid), while DELETE /payment-providers/{provider_type}
//     matches on provider_type — so Delete raised "not found" for every row.
// Same rule the API Keys panel below already follows: a resource that is not a CRUD row gets its own
// renderer. The fields are the handler's own ones. A blank secret is the "not submitted" signal the
// handler keys on, so an edit that leaves both secret boxes empty KEEPS the stored credential rather
// than wiping it (the failure class fixed on the FunnelSwift console today).

function renderPaymentProviders(c){
    // At-rest posture of a payment provider's SAVED credential (kanban t_d1fcda7e). Measured by the
  // API off the ciphertext COLUMN, never asserted here: until 2026-10-16 this panel promised
  // "stored encrypted" whatever the row held, and `key_status` cannot tell a sealed row from a
  // legacy plaintext one. Tri-state — a missing field prints "unknown", never "in the clear".
  const postureCell=(set,sealed)=>!set?'<span class="text-gray-400">—</span>'
    :(sealed===true?'<span style="background:#dcfce7;color:#166534;padding:2px 8px;border-radius:9999px;font-size:12px" data-pp="sealed">encrypted</span>'
    :sealed===false?'<span style="background:#fee2e2;color:#991b1b;padding:2px 8px;border-radius:9999px;font-size:12px" data-pp="plain">in the clear</span>'
    :'<span class="text-gray-400" data-pp="unknown">unknown</span>');
// ONLY the arms this install can actually charge with (2026-11-23). Square and Paddle were offered
// here and accepted by the API, sealed, and armable — while `create_checkout_session` matches only
// `stripe` and `paypal`, so the panel could read "connected" above a till that only ever refused.
// The server refuses them at the door now; the picker must not offer what the till cannot honour.

const PSLOTS=[['stripe','Stripe'],['paypal','PayPal']];
  const pname=(p)=>{const i=PSLOTS.findIndex(s=>s[0]===p);return i>=0?PSLOTS[i][1]:(p||'')};
  c.innerHTML='<div class="card"><div class="flex items-center justify-between mb-2"><h2 class="text-xl font-bold">Payment Providers</h2>'
    +'<button class="btn btn-primary btn-sm" id="pp_add">+ Add provider</button></div>'
    +'<p class="text-xs text-gray-400 mb-4">The payment accounts this install can take money through at checkout. A platform administrator manages them here; the secret key and the webhook signing secret are never shown back, and the Encrypted column states whether the saved copy is encrypted at rest.</p>'
    // HOW A CUSTOMER PAYS YOU (2026-11-16, fleet parity with FunnelSwift/IncentiveSwift/ADASwift).
    // With no provider row the till answers "request", so a plan REQUEST is the buying path — and
    // until this box existed the product never told the customer where to send the money. The
    // operator's own words, stored platform-wide (admin_settings key billing), read back by the
    // customer Plan screen, the plan-request receipt, and (2026-11-18) the public pricing page.
    +'<div class="card mb-4" data-pay-instructions="1" style="border-left:4px solid #2563eb">'
    +'<h3 class="font-bold mb-1">How a customer pays you</h3>'
    +'<p class="text-xs text-gray-500 mb-2">With no card provider connected, a plan request is the buying path: the customer presses &ldquo;Request &lt;plan&gt;&rdquo; and a request is filed for you. Write how you take payment &mdash; bank details, an invoice, any rail of your own &mdash; and the same words appear on the public pricing page (so a visitor sees them before signing up), on the customer plan screen, and in their receipt email. Leave it empty and every surface behaves exactly as it did before.</p>'
    +'<textarea id="pp_pay_text" class="input" rows="4" data-pay-field="1" placeholder="e.g. Pay by bank transfer to Acme Ltd, sort code 00-00-00, account 12345678, and put your account name as the reference. A person on our team switches your plan on as soon as the payment lands."></textarea>'
    +'<div class="flex items-center gap-3 mt-2"><button class="btn btn-primary btn-sm" id="pp_pay_save">Save</button><span class="text-xs text-gray-600" id="pp_pay_msg" data-pay-msg="1">Reading&hellip;</span></div></div>'
    +'<div id="ppdata"><p class="text-gray-400 text-sm">Loading...</p></div></div>';
  const list=c.querySelector('#ppdata');

  // HOW A CUSTOMER PAYS YOU (2026-11-16). A failed read leaves the words untouched and SAYS SO,
  // rather than showing an empty field that would look like "nothing is published". An empty save
  // is a deliberate CLEAR (the server treats it as the feature going back to off).
  const payBox=c.querySelector('#pp_pay_text'), payMsg=c.querySelector('#pp_pay_msg'), paySave=c.querySelector('#pp_pay_save');
  const payState=(set)=>{payMsg.textContent=set?'Published to customers who ask to buy.':'Nothing written yet — nothing is shown to customers.'};
  const loadPay=async()=>{
    const d=await api('/admin/billing-settings');
    if(!d){payMsg.textContent='The saved words could not be read ('+(LAST_ERR||'no answer')+'), so this box may not show what is published. Reload before saving.';return}
    payBox.value=(d&&d.payment_instructions)||'';
    payState(!!(d&&d.payment_instructions_set));
  };
  paySave.onclick=async()=>{
    paySave.disabled=true;payMsg.textContent='Saving…';
    const d=await api('/admin/billing-settings',{method:'PUT',body:JSON.stringify({payment_instructions:payBox.value||''})});
    paySave.disabled=false;
    if(!d){payMsg.textContent='Not saved: '+(LAST_ERR||'the server refused');return}
    payState(!!(d&&d.payment_instructions_set));
  };
  loadPay();

  // kanban t_48e4dd2a — ask the provider directly whether a payment key works (the FunnelSwift
  // console's button, ported; precedent commit b153f98). Read-only: the app performs ONE balance or
  // token call and stores NOTHING when the key came from the box.
  //
  // A RAW fetch, NOT this panel's api() helper: api() reads the body of a failed answer only to
  // lift `message` into LAST_ERR and returns null, so a 424 refusal would reach the operator as the
  // bare provider sentence — with the MASK and the INACTIVE warning (both carried in the same body)
  // silently dropped. Measured before this change: the toast read "Stripe refused the key: Invalid
  // API Key provided: sk_test_***…" and nothing else. The key itself is never echoed back by either
  // form of the answer: only a mask is.
  const testKey=async(ptype,apiKey)=>{
    const p=String(ptype||'').trim();
    if(!p){showMsg('Choose a provider first','error');return}
    const usingBox=!!(apiKey&&String(apiKey).trim());
    showMsg('Testing the '+(usingBox?'key in the box':('stored '+(pname(p)||p)+' key'))+'…');
    try{
      const res=await fetch(API+'/payment-providers/'+encodeURIComponent(p)+'/test',{
        method:'POST',
        headers:Object.assign({'Content-Type':'application/json'},TOKEN?{'Authorization':'Bearer '+TOKEN}:{}),
        body:JSON.stringify({api_key:usingBox?String(apiKey).trim():''})
      });
      let j={};
      try{j=await res.json()}catch(e){j={}}
      const tail=j.api_key_masked?(' (key '+j.api_key_masked+')'):'';
      const inactive=(j.stored_active===false)?' — this provider row is INACTIVE, so checkout still refuses until it is set Active.':'';
      showMsg((j.message||(res.ok?'The provider accepted the key':'The key test could not run'))+tail+inactive,
              res.ok?undefined:'error');
    }catch(err){
      showMsg('Could not run the key test: '+((err&&err.message)?err.message:err),'error');
    }
  };

  const form=(row)=>{
    const isEdit=!!row;
    const val=(k,d)=>((row&&row[k]!==undefined&&row[k]!==null)?String(row[k]):(d===undefined?'':d));
    const modal=h('div',{className:'modal-overlay'});
    modal.onclick=(e)=>{if(e.target===modal)modal.remove()};
    const box=h('div',{className:'modal-box'});
    box.innerHTML='<h2 class="text-lg font-bold mb-4">'+(isEdit?'Edit':'Add')+' payment provider</h2><form id="ppf">'
      +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Provider</label>'
      +'<select class="input" name="provider_type"'+(isEdit?' disabled':'')+'>'
      +PSLOTS.map(s=>'<option value="'+s[0]+'"'+(val('provider_type')===s[0]?' selected':'')+'>'+s[1]+'</option>').join('')
      +'</select></div>'
      +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Label (what this install calls it)</label>'
      +'<input class="input" name="label" value="'+escHtml(val('label',''))+'"></div>'
      +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Secret key'+(isEdit?' &mdash; leave blank to keep the stored key':'')+'</label>'
      +'<input class="input" type="password" name="api_key" autocomplete="new-password" placeholder="'+(isEdit?'(unchanged)':'sk_live_... / sk_test_...')+'"></div>'
      +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Webhook signing secret'+(isEdit?' &mdash; leave blank to keep the stored secret':'')+'</label>'
      +'<input class="input" type="password" name="webhook_secret" autocomplete="new-password" placeholder="'+(isEdit?'(unchanged)':'whsec_...')+'"></div>'
      +'<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Publishable key</label>'
      +'<input class="input" name="publishable_key" value="'+escHtml(val('publishable_key',''))+'"></div>'
      +'<div class="mb-2 flex items-center gap-2"><input type="checkbox" id="pp_test"'+(isEdit&&row.is_test_mode===false?'':' checked')+'>'
      +'<label for="pp_test" class="text-sm">Test mode (use the provider\'s sandbox)</label></div>'
      +'<div class="mb-1 flex items-center gap-2"><input type="checkbox" id="pp_active"'+(isEdit&&row.is_active?' checked':'')+'>'
      +'<label for="pp_active" class="text-sm">Active (offer this provider at checkout)</label></div>'
      +'</form><div class="flex justify-end gap-2 mt-4"><button class="btn btn-ghost" id="pp_tk" title="Asks the provider whether the key in this box works, without saving it.">Test key</button><button class="btn btn-ghost" id="pp_cancel">Cancel</button><button class="btn btn-primary" id="pp_save">Save</button></div>';
    modal.appendChild(box);document.body.appendChild(modal);
    const q=(n)=>box.querySelector('[name='+n+']');
    box.querySelector('#pp_cancel').onclick=()=>modal.remove();
    // kanban t_48e4dd2a — the box's own "Test key": whatever is in the Secret key field is tested
    // AS TYPED and never stored, so a key can be checked before it is committed — and a bad key can
    // no longer be discovered only by a customer pressing Upgrade.
    box.querySelector('#pp_tk').onclick=()=>testKey(q('provider_type').value,q('api_key').value);
    box.querySelector('#pp_save').onclick=async()=>{
      const body={
        provider_type:isEdit?row.provider_type:q('provider_type').value,
        label:q('label').value.trim(),
        publishable_key:q('publishable_key').value.trim(),
        is_test_mode:box.querySelector('#pp_test').checked,
        is_active:box.querySelector('#pp_active').checked,
      };
      const k=q('api_key').value.trim();if(k)body.api_key=k;
      const w=q('webhook_secret').value.trim();if(w)body.webhook_secret=w;
      if(!isEdit&&!body.api_key){showMsg('The secret key is required when adding a provider — the API refuses a create without it.','error');return}
      const r=await api('/payment-providers',{method:'POST',body:JSON.stringify(body)});
      if(r){showMsg(r.status==='created'?('Added '+pname(body.provider_type)):('Updated '+pname(body.provider_type)));modal.remove();load();}
      else showMsg('Save failed: '+LAST_ERR,'error');
    };
  };

  const load=async()=>{
    const d=await api('/payment-providers');
    const items=(d&&d.providers)||[];
    if(!items.length){
      list.innerHTML='<p class="text-gray-400 text-sm">No payment provider is configured yet. Add one above and checkout will offer it; until then checkout should refuse rather than pretend to charge.</p>';
      return;
    }
    list.innerHTML='<table class="table"><thead><tr><th>Provider</th><th>Label</th><th>Secret key</th><th>Encrypted</th><th>Mode</th><th>Active</th><th></th></tr></thead><tbody>'
      +items.map(p=>'<tr><td><strong>'+escHtml(pname(p.provider_type))+'</strong>'
        +'<span class="text-xs text-gray-400 ml-2">'+escHtml(p.provider_type||'')+'</span></td>'
        +'<td>'+escHtml(p.label||'')+'</td>'
        +'<td>'+(p.key_status==='configured'?'stored':'not set')+'</td>'
        +'<td data-pp-posture>key '+postureCell(p.api_key_set,p.api_key_sealed)+' webhook '+postureCell(p.webhook_secret_set,p.webhook_secret_sealed)+'</td>'
        +'<td>'+(p.is_test_mode?'Test':'Live')+'</td>'
        +'<td>'+(p.is_active?'Yes':'No')+'</td>'
        +'<td class="text-right"><button class="btn btn-sm btn-ghost" data-test="'+escHtml(p.provider_type||'')+'" title="Asks the provider whether the STORED key of this row works.">Test stored key</button> '
        +'<button class="btn btn-sm btn-ghost" data-edit="'+escHtml(p.provider_type||'')+'">Edit</button> '
        +'<button class="btn btn-sm btn-danger" data-del="'+escHtml(p.provider_type||'')+'">Remove</button></td></tr>').join('')
      +'</tbody></table>';
    list.querySelectorAll('button[data-test]').forEach(b=>b.onclick=()=>testKey(b.getAttribute('data-test'),''));
    list.querySelectorAll('button[data-edit]').forEach(b=>b.onclick=()=>form(items.find(x=>x.provider_type===b.getAttribute('data-edit'))));
    list.querySelectorAll('button[data-del]').forEach(b=>b.onclick=async()=>{
      const p=b.getAttribute('data-del');
      if(!confirm('Remove the '+pname(p)+' configuration? Checkout will stop offering it.'))return;
      const r=await api('/payment-providers/'+encodeURIComponent(p),{method:'DELETE'});
      showMsg(r?('Removed '+pname(p)):('Remove failed: '+LAST_ERR),r?undefined:'error');
      load();
    });
  };

  c.querySelector('#pp_add').onclick=()=>form(null);
  load();
}

// --- API Keys (tenant-scoped: POST /api-keys -> {key, prefix, message}) ---
// Stripped out of the generic renderCRUD for exactly the reason an API key is not a CRUD
// row: the value is minted by the server, not typed by the operator. POST /api-keys answers
// {key, prefix, message} and GET /api-keys only ever returns `prefix` — the account reads the
// value back from API Keys in the app (View, one click behind the console session; kanban
// t_6c39f2b6 + plan §6.2), so this console hands it over once and keeps the prefix as the
// identifier that survives.

function renderApiKeys(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-2">API Keys</h2>'
    +'<p class="text-xs text-gray-400 mb-4">Bearer credentials for the WorkflowSwift API and the Swift Market Intel Chrome extension. '
    +'The value is shown once at creation. You can show or copy it again, or rotate it, on this screen — a signed-in console session is the only credential that needs.</p>'
    +'<div class="grid grid-cols-1 md:grid-cols-4 gap-3 items-end mb-5">'
    +'<div class="md:col-span-3"><label class="block text-xs font-medium text-gray-500 mb-1">Name</label>'
    +'<input id="ak_name" class="input" placeholder="what this key is for (e.g. market-intel-extension)"></div>'
    +'<div><button class="btn btn-primary" id="ak_create">Create key</button></div></div>'
    +'<div id="aknew"></div><div id="akdata"><p class="text-gray-400 text-sm">Loading...</p></div></div>';

  const list=c.querySelector('#akdata');

  const showOnce=function(k,again){
    c.querySelector('#aknew').innerHTML='<div class="p-3 mb-4 rounded-lg bg-amber-50 border border-amber-300">'
      +'<p class="text-sm font-semibold text-amber-800 mb-1">'+(again?'Here is the key again — copy it now.':'Copy this key now — you can show it again here any time.')+'</p>'
      +'<div class="flex items-center gap-2"><code class="text-xs break-all bg-white border rounded px-2 py-1 flex-1">'+escHtml(k.key)+'</code>'
      +'<button class="btn btn-sm" id="ak_copy">Copy</button></div></div>';
    const b=c.querySelector('#ak_copy');
    if(b)b.onclick=function(){
      if(navigator.clipboard&&navigator.clipboard.writeText){
        navigator.clipboard.writeText(k.key).then(function(){showMsg('API key copied')},function(){showMsg('Copy blocked — select the value above','error')});
      }else showMsg('Copy blocked — select the value above','error');
    };
  };

  const load=async()=>{
    const d=await api('/api-keys');
    if(d===null){list.innerHTML='<p class="text-red-400 text-sm">'+escHtml(LAST_ERR||'Could not load API keys')+'</p>';return}
    const items=unwrapList(d);
    if(!items.length){list.innerHTML='<p class="text-gray-400 text-sm">No API keys yet. Name one above and press Create — the value is handed to you right after it is minted, and the account can view it again later.</p>';return}
    list.innerHTML='<table class="table"><thead><tr><th>Name</th><th>Key prefix</th><th>Created</th><th>Last used</th><th>Active</th><th style="width:100px"></th></tr></thead><tbody>'
      +items.map(k=>'<tr><td><strong>'+escHtml(k.name||'-')+'</strong></td>'
        +'<td class="text-xs text-gray-500">'+escHtml(k.prefix||'-')+'…</td>'
        +'<td class="text-xs text-gray-500">'+String(k.created_at||'').slice(0,10)+'</td>'
        +'<td class="text-xs text-gray-500">'+(k.last_used_at?(()=>{const d=new Date(k.last_used_at);return isNaN(d.getTime())?String(k.last_used_at):d.toLocaleString()})():'never')+'</td>'
        +'<td>'+(k.is_active?'Yes':'No')+'</td>'
        +'<td class="text-right" style="white-space:nowrap"><button class="btn btn-sm" data-copy="'+escHtml(k.id)+'">Copy</button> '
        +'<button class="btn btn-sm" data-view="'+escHtml(k.id)+'">Show</button> '
        +'<button class="btn btn-sm" data-rot="'+escHtml(k.id)+'">Rotate</button> '
        +'<button class="btn btn-sm btn-danger" data-del="'+escHtml(k.id)+'">Delete</button></td></tr>').join('')
      +'</tbody></table>';
    // Show / Copy / Rotate work on the caller's OWN key only: the endpoints are scoped by user AND
    // account. Reveal is ONE CLICK (plan §6.2/§8, David 2026-11-25): a valid console session is the
    // only credential — the view is audited server-side, so there is no password prompt here any
    // more. Copy fetches the sealed value and writes it straight to the clipboard without painting
    // it. Without these controls an operator who lost a key could only delete it and mint a new
    // one, which silently breaks whatever held the old value (the Chrome extension / a customer's
    // integration).
    list.querySelectorAll('button[data-copy]').forEach(b=>b.onclick=async()=>{
      const id=b.getAttribute('data-copy');
      const r=await api('/api-keys/'+encodeURIComponent(id)+'/reveal',{method:'POST',body:JSON.stringify({})});
      if(!r||!r.key){showMsg('Could not copy the key: '+(LAST_ERR||'request failed'),'error');return}
      if(navigator.clipboard&&navigator.clipboard.writeText){
        navigator.clipboard.writeText(r.key).then(function(){showMsg('API key copied')},function(){showMsg('Copy blocked — press Show to see the key','error')});
      } else showMsg('Copy blocked — press Show to see the key','error');
    });
    list.querySelectorAll('button[data-view]').forEach(b=>b.onclick=async()=>{
      const id=b.getAttribute('data-view');
      const r=await api('/api-keys/'+encodeURIComponent(id)+'/reveal',{method:'POST',body:JSON.stringify({})});
      if(!r||!r.key){showMsg('Could not show the key: '+(LAST_ERR||'request failed'),'error');return}
      showOnce(r,true);
    });
    list.querySelectorAll('button[data-rot]').forEach(b=>b.onclick=async()=>{
      const id=b.getAttribute('data-rot');
      if(!confirm('Rotate this key? The old value stops working immediately — anything using it must be updated.'))return;
      const r=await api('/api-keys/'+encodeURIComponent(id)+'/regenerate',{method:'POST',body:JSON.stringify({})});
      if(!r||!r.key){showMsg('Could not rotate the key: '+(LAST_ERR||'request failed'),'error');return}
      showMsg('API key rotated');
      showOnce(r,true);
      load();
    });
    list.querySelectorAll('button[data-del]').forEach(b=>b.onclick=async()=>{
      const id=b.getAttribute('data-del');
      if(!confirm('Delete this API key? Anything using it stops working immediately.'))return;
      const r=await api('/api-keys/'+encodeURIComponent(id),{method:'DELETE'});
      showMsg(r?'API key deleted':('Delete failed: '+(LAST_ERR||'request failed')),r?undefined:'error');
      load();
    });
  };

  c.querySelector('#ak_create').onclick=async()=>{
    const name=(c.querySelector('#ak_name').value||'').trim()||'default';
    const r=await api('/api-keys',{method:'POST',body:JSON.stringify({name})});
    if(!r||!r.key){
      // No `key` in the answer means the mint never ran: the plan gate answers 402
      // ("API access is not included in your current plan…"). LAST_ERR holds the API's own
      // sentence, so show that verbatim instead of a generic failure.
      showMsg('Create failed: '+(LAST_ERR||'no key returned'),'error');return;
    }
    c.querySelector('#ak_name').value='';
    showMsg('API key created');
    showOnce(r);
    load();
  };

  load();
}

// Escape anything that came out of the API or an operator's typing before it is
// concatenated into innerHTML — a key *name* is free text, and so is a workspace name
// (tenant-controlled at the unauthenticated signup door: kanban t_d5d208d3).

function renderN8N(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-4">n8n Proxy</h2><div id="n8ndata"></div></div>';
  api('/n8n/health').then(d=>{
    c.querySelector('#n8ndata').innerHTML=d?`<div class="p-4 bg-green-50 rounded-lg"><p class="text-green-700 font-semibold">✅ n8n Connected</p><pre class="text-xs text-green-600 mt-2 overflow-x-auto">${escHtml(JSON.stringify(d,null,2))}</pre></div>`:'<p class="text-red-400">n8n unreachable.</p>';
  });
}

function renderBridge(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-4">AI Bridge</h2>'
    +'<h3 class="font-semibold text-gray-700 mt-1 mb-2">Inbound tasks</h3><div id="bridata"></div>'
    +'<h3 class="font-semibold text-gray-700 mt-4 mb-2">Outbound results</h3><div id="bridata-out"></div></div>';
  api('/bridge-tasks').then(d=>{
    const el=c.querySelector('#bridata');
    // A REFUSED read is not an empty queue (kanban t_9aee74f9). The listing is the platform
    // operator's — the queue lives on the server's own filesystem, not in any workspace — so a 403
    // must say so instead of printing "nothing is queued", which would be a lie to a tenant.
    if(!d){el.innerHTML='<p class="text-sm" style="color:#991b1b">'+escHtml(LAST_ERR||'The queue could not be read.')+'</p>';return}
    if(!d.tasks||!d.tasks.length){el.innerHTML='<p class="text-gray-400 text-sm">No inbound AI task files are queued.</p>';return}
    el.innerHTML=d.tasks.map(t=>`<div class="p-3 border-b"><strong>${escHtml(t.name||t.id)}</strong><span class="text-xs text-gray-500 ml-2">${escHtml(t.status)}</span></div>`).join('');
  });
  // The outbound half of the queue: GET /bridge-results answered 200 for a super-admin but no
  // panel read it, so a completed AI task's result file existed on the server's own filesystem and
  // the operator could never see it. Same super-admin gate and same "a refusal is not an empty
  // list" contract as its inbound twin above.
  api('/bridge-results').then(d=>{
    const el=c.querySelector('#bridata-out');
    if(!d){el.innerHTML='<p class="text-sm" style="color:#991b1b">'+escHtml(LAST_ERR||'The results could not be read.')+'</p>';return}
    if(!d.results||!d.results.length){el.innerHTML='<p class="text-gray-400 text-sm">No outbound AI results yet.</p>';return}
    el.innerHTML=d.results.map(r=>`<div class="p-3 border-b"><strong>${escHtml(r.name||r.id||r.task_id||r.result||'result')}</strong><span class="text-xs text-gray-500 ml-2">${escHtml(r.status||'done')}</span></div>`).join('');
  });
}

// ── MY PROFILE (fleet profile contract) ─────────────────────────────────────────────
// The backend has carried the whole profile surface since card t_39cea779 — PUT /auth/profile
// (name/username/company), POST /auth/avatar (multipart picture) and PUT /auth/password
// (current + new) — and the tenant SPA exercises it, but THIS console's My Profile screen was
// read-only: name and email as text, no picture, no company, no password box. The console's own
// guide (MYPROFILE_HELP below) tells the operator "Set your name, company and picture" and
// "Change your password", so a documented surface the screen does not offer is the defect this
// closes. A backend route with no UI is a defect — the same rule ADASwift's console applied.
// The Role line below printed `me.role` verbatim, so an operator read the database's own enum
// (`super_admin`, `company_admin`, `team_member`, ...) — the same defect CoreSwift's panel fixed
// with roleLabel, and the same one this app's own tenant console avoids. This is the last place
// in the fleet that showed a raw role enum; a missing role is an em-dash, never a made-up word.

const MCP_ENDPOINT='https://hooks.swiftsoftware.net/mcp';

const MCP_TOOLS=[
  ['workflowswift_summary','How many leads this account holds. Takes no arguments.'],
  ['workflowswift_search','Text search across this account\'s leads — name, email and company. Optional q (empty returns the newest rows) and limit (1-200, default 25), newest first.'],
  ['workflowswift_list_tenants','ADMIN ONLY: every account in WorkflowSwift with its lead count. An account key is refused this view; the two tools above show only the caller\'s own data.'],
];

function mcpCopy(text){
  if(navigator.clipboard&&navigator.clipboard.writeText){
    navigator.clipboard.writeText(text).then(function(){showMsg('Copied')},function(){showMsg('Copy blocked — select the text and copy it','error')});
  }else showMsg('Copy blocked — select the text and copy it','error');
}

function renderMcp(c){
  const cfg=JSON.stringify({mcpServers:{workflowswift:{type:'http',url:MCP_ENDPOINT,
    headers:{Authorization:'Bearer YOUR_API_KEY'}}}},null,2);
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-1">MCP — connect your AI tools</h2>'
    +'<p class="text-sm text-gray-500 mb-5">Point any MCP client (Claude Code, Cursor, Hermes, or your own agent) at the endpoint below and it can read this account\'s WorkflowSwift leads. The client authenticates with this account\'s API key, so it only ever sees this account. Read-only.</p>'
    +'<div class="mb-5"><label class="block text-xs font-medium text-gray-500 mb-1">Endpoint</label>'
    +'<div class="flex items-center gap-2"><code id="mcp_ep" class="text-xs break-all bg-slate-50 border rounded px-2 py-1 flex-1">'+escHtml(MCP_ENDPOINT)+'</code>'
    +'<button class="btn btn-sm" id="mcp_ep_copy">Copy</button></div></div>'
    +'<div class="mb-5"><label class="block text-xs font-medium text-gray-500 mb-1">Your key</label>'
    +'<div id="mcp_key"><p class="text-gray-400 text-sm">Loading...</p></div></div>'
    +'<div class="mb-5"><label class="block text-xs font-medium text-gray-500 mb-1">Client config — replace YOUR_API_KEY with the key above</label>'
    +'<pre id="mcp_cfg" style="background:#0f172a;color:#e2e8f0;padding:12px;border-radius:8px;font-size:11px;overflow-x:auto;margin:0">'+escHtml(cfg)+'</pre>'
    +'<button class="btn btn-sm mt-2" id="mcp_cfg_copy">Copy config</button></div>'
    +'<h3 class="text-sm font-semibold mb-2">What it can do</h3>'
    +'<p class="text-xs text-gray-500 mb-3">Three read-only tools, scoped to the key\'s own account. The list below is what the server answers for this app today.</p>'
    +'<table class="table"><thead><tr><th>Tool</th><th>What it answers</th></tr></thead><tbody>'
    +MCP_TOOLS.map(function(p){return '<tr><td><code class="text-xs">'+escHtml(p[0])+'</code></td><td class="text-xs text-gray-500">'+escHtml(p[1])+'</td></tr>'}).join('')
    +'</tbody></table></div>';

  c.querySelector('#mcp_ep_copy').onclick=function(){mcpCopy(MCP_ENDPOINT)};
  c.querySelector('#mcp_cfg_copy').onclick=function(){mcpCopy(cfg)};

  const box=c.querySelector('#mcp_key');
  api('/api-keys').then(function(d){
    if(d===null){box.innerHTML='<p class="text-red-400 text-sm">'+escHtml(LAST_ERR||'Could not read this account\'s API keys')+'</p>';return}
    const items=unwrapList(d).filter(function(k){return k.is_active});
    if(!items.length){
      box.innerHTML='<p class="text-sm text-gray-500">No active API key on this account yet. Create one under <b>Integrations &rarr; API Keys</b>, then come back to this screen — the MCP server accepts that key as a Bearer token.</p>';
      return;
    }
    box.innerHTML='<p class="text-sm text-gray-600 mb-2">Use one of these keys as the Bearer token. Only the prefix is shown; open <b>Integrations &rarr; API Keys</b> and press Show or Copy to read the full value (one click, no password).</p>'
      +'<table class="table"><thead><tr><th>Name</th><th>Prefix</th></tr></thead><tbody>'
      +items.map(function(k){return '<tr><td><strong>'+escHtml(k.name||'-')+'</strong></td><td class="text-xs text-gray-500">'+escHtml(k.prefix||'-')+'&#8230;</td></tr>'}).join('')
      +'</tbody></table>';
  });
}

// --- Admin Views ---
// Admin > Usage. Until 2026-10-19 this screen printed the API's JSON into a <pre>: the operator's
// only view of platform usage was escaped JSON, so "how many workspaces / runs / credits are out
// there" could not be read at a glance. It is a real table now — totals, one row per workspace —
// with the raw answer kept behind a disclosure for support. Each row also carries the workspace's
// PLAN TIER, read from the same field /admin/accounts reports (the tier the gates enforce), so an
// operator can see who is on what without switching screens.
// The probe-visibility switch's state lives OUTSIDE the render (same reason as
// ACC_SHOW_PROBES on the Accounts pane): a flag inside renderAdminUsage would be
// reset to false by its own change handler.

function renderDestinationValues(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-1">Integration Destination Values</h2>'
   +'<p class="text-xs text-gray-400 mb-4">The values a step can target for a provider + destination type (GET /integration-destinations/values). Provider, action and destination type are read from the destination catalogue (GET /integration-destinations); the <b>source</b> line says whether the values are live from the provider API or the built-in fallback.</p>'
   +'<div class="flex gap-3 items-end mb-4">'
   +'<div><label class="text-xs text-gray-500">Provider</label><select id="dvprov" class="input"><option value="">Loading&hellip;</option></select></div>'
   +'<div><label class="text-xs text-gray-500">Action</label><select id="dvact" class="input"><option value="">&mdash;</option></select></div>'
   +'<div><label class="text-xs text-gray-500">Destination type</label><select id="dvtype" class="input"><option value="">&mdash;</option></select></div>'
   +'<button class="btn btn-primary btn-sm" id="dvload" disabled>Load values</button></div>'
   +'<div id="dvdata"><p class="text-gray-400 text-sm">Pick a provider and load.</p></div></div>';
  const psel=c.querySelector('#dvprov'),asel=c.querySelector('#dvact'),tsel=c.querySelector('#dvtype');
  const dbox=c.querySelector('#dvdata'),lbtn=c.querySelector('#dvload');
  const fill=(sel,rows,ph)=>{ sel.innerHTML=(rows.length?'':'<option value="">'+escHtml(ph)+'</option>')
    +rows.map(r=>'<option value="'+escHtml(r.v)+'">'+escHtml(r.l)+'</option>').join(''); };
  const fail=(what)=>{ dbox.innerHTML='<p class="text-red-500 text-sm">'+escHtml(what)+' failed: '+escHtml(LAST_ERR||'request failed')+'</p>'; lbtn.disabled=true; };
  const loadTypes=async()=>{
    fill(tsel,[],'pick an action'); lbtn.disabled=true;
    if(!psel.value||!asel.value)return;
    const d=await api('/integration-destinations?provider='+encodeURIComponent(psel.value)+'&action='+encodeURIComponent(asel.value));
    if(!d)return fail('Destination catalogue');
    const rows=((d&&d.destinations)||[]).map(x=>({v:x.type,l:x.label||x.type}));
    fill(tsel,rows,'this action targets nothing');
    lbtn.disabled=!rows.length;
    if(!rows.length)dbox.innerHTML='<p class="text-gray-400 text-sm">No destination types for '+escHtml(psel.value)+' / '+escHtml(asel.value)+'.</p>';
  };
  const loadActions=async()=>{
    fill(asel,[],'no actions'); fill(tsel,[],'pick an action'); lbtn.disabled=true;
    if(!psel.value)return;
    const d=await api('/integration-destinations?provider='+encodeURIComponent(psel.value));
    if(!d)return fail('Destination catalogue');
    const rows=((d&&d.actions)||[]).map(x=>({v:x.key,l:x.label||x.key}));
    fill(asel,rows,'no actions');
    if(!rows.length){ dbox.innerHTML='<p class="text-gray-400 text-sm">This provider has no destination catalogue rows.</p>'; return; }
    dbox.innerHTML='<p class="text-gray-400 text-sm">Pick a destination type and load.</p>';
    await loadTypes();
  };
  psel.onchange=loadActions; asel.onchange=loadTypes;
  (async()=>{
    const d=await api('/integration-destinations');
    if(!d)return fail('Destination catalogue');
    const provs=((d&&d.providers)||[]).map(x=>({v:x.key,l:x.name||x.key}));
    fill(psel,provs,'no providers');
    if(!psel.value){lbtn.disabled=true;return}
    // Land on a provider that actually HAS catalogue rows: the providers are listed by name, and
    // the platform's own list is mostly email/AI/API providers with no destinations at all. The
    // scan stops at the first hit (coreswift), so it is two requests, not twenty.
    for(const key of provs.map(x=>x.v)){
      psel.value=key; await loadActions();
      if(asel.value)break;
    }
  })();
  lbtn.onclick=async()=>{
    if(!psel.value||!tsel.value)return;
    dbox.innerHTML='<p class="text-gray-400 text-sm">Loading...</p>';
    const d=await api('/integration-destinations/values?provider='+encodeURIComponent(psel.value)+'&destination_type='+encodeURIComponent(tsel.value));
    if(!d){dbox.innerHTML='<p class="text-red-500 text-sm">Request failed: '+escHtml(LAST_ERR)+'</p>';return}
    const vals=(d&&d.values)||[];
    dbox.innerHTML='<p class="text-xs text-gray-400 mb-2">source: '+escHtml(String(d.source||'-'))+' ('+vals.length+' value'+(vals.length===1?'':'s')+')</p>'
     +(vals.length?'<table class="table"><thead><tr><th>Value id</th><th>Label</th></tr></thead><tbody>'
       +vals.map(v=>'<tr><td>'+escHtml(String(v.id==null?'-':v.id))+'</td><td>'+escHtml(String(v.label==null?'-':v.label))+'</td></tr>').join('')+'</tbody></table>'
      :'<p class="text-gray-400 text-sm">No values.</p>');
  };
}

// --- Tags: unassign (POST /tags/unassign {tag_id, entity_type, entity_id}) ---
// The route takes none of the tag_assignments id, so the panel asks for the tagged entity.
window.unassignTag=async function(tagId){
  const et=prompt('Unassign this tag from which entity TYPE? (e.g. lead, workflow, contact)');
  if(!et)return;
  const eid=prompt('Entity id (uuid) to unassign tag '+tagId+' from:');
  if(!eid)return;
  const r=await api('/tags/unassign',{method:'POST',body:JSON.stringify({tag_id:tagId,entity_type:et,entity_id:eid})});
  showMsg(r?(r.message||'Tag unassigned'):('Unassign failed: '+(LAST_ERR||'request failed')),r?undefined:'error');
  if(r)renderPage();
};

// --- Tags: assign (POST /tags/assign {tag_id, entity_type, entity_id}) ---
// The twin of Unassign above; same inputs because the route is the same shape (kanban t_dc2421bc).
window.assignTag=async function(tagId){
  const et=prompt('Assign this tag to which entity TYPE? (e.g. lead, workflow, contact)');
  if(!et)return;
  const eid=prompt('Entity id (uuid) to assign tag '+tagId+' to:');
  if(!eid)return;
  const r=await api('/tags/assign',{method:'POST',body:JSON.stringify({tag_id:tagId,entity_type:et,entity_id:eid})});
  showMsg(r?(r.message||'Tag assigned'):('Assign failed: '+(LAST_ERR||'request failed')),r?undefined:'error');
  if(r)renderPage();
};

// --- Dashboard Tabs results (GET /dashboard/brand-monitor/{id}/results, /dashboard/prospecting/{id}/results) ---
// Both answer {results:[...]}; the panel row's Results action shows them in a plain modal table.
function showResultsModal(title, rows, cols){
  const old=document.getElementById('ic-results-modal'); if(old)old.remove();
  const bg=document.createElement('div');
  bg.id='ic-results-modal';
  bg.style.cssText='position:fixed;inset:0;background:rgba(15,23,42,.45);z-index:9999;display:flex;align-items:center;justify-content:center;padding:24px';
  const box=document.createElement('div');
  box.className='card';
  box.style.cssText='max-width:920px;width:100%;max-height:80vh;overflow:auto;background:#fff;padding:18px';
  const head='<div class="flex items-center justify-between mb-3"><h3 class="font-bold">'+escHtml(title)+'</h3><button class="btn btn-sm btn-ghost" id="ic-rm-close">Close</button></div>';
  const body=(rows&&rows.length)
    ? '<table class="table"><thead><tr>'+cols.map(c=>'<th>'+escHtml(c)+'</th>').join('')+'</tr></thead><tbody>'
      +rows.map(r=>'<tr>'+cols.map(c=>'<td class="text-xs">'+escHtml(String(r[c]==null?'':r[c]))+'</td>').join('')+'</tr>').join('')
      +'</tbody></table>'
    : '<p class="text-sm text-gray-400">No results stored for this item yet.</p>';
  box.innerHTML=head+body;
  bg.appendChild(box); document.body.appendChild(bg);
  const close=()=>bg.remove();
  box.querySelector('#ic-rm-close').onclick=close;
  bg.onclick=(e)=>{ if(e.target===bg)close(); };
}
window.brandMonitorResults=async function(id){
  const d=await api('/dashboard/brand-monitor/'+encodeURIComponent(id)+'/results');
  if(!d){ showMsg('Could not load results: '+(LAST_ERR||'request failed'),'error'); return; }
  showResultsModal('Brand monitor mentions', d.results||[], ['source','title','snippet','sentiment','published_at']);
};
window.prospectingResults=async function(id){
  const d=await api('/dashboard/prospecting/'+encodeURIComponent(id)+'/results');
  if(!d){ showMsg('Could not load results: '+(LAST_ERR||'request failed'),'error'); return; }
  showResultsModal('Prospect results', d.results||[], ['business_name','business_website','business_phone','business_email','rating']);
};
