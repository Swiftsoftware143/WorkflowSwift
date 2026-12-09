"use strict";
// Onboarding questionnaire — admin editor (kanban t_dbdeab02).
// The questions are DATA, not code: this panel edits the same rows the customer wizard
// and the API/MCP doors serve, so an edit here reaches customers with no deploy. A
// LIVE PREVIEW renders the wizard exactly as a new customer sees it.

const OB_TYPES = ['text','url','phone','select','multiselect','toggle','number'];
const OB_MAPS = [
  ['industry_slug','Industry (question one)'],
  ['business.name','Business name'],
  ['business.website','Website'],
  ['business.hours','Hours'],
  ['business.booking_link','Booking link'],
  ['business.tone','Tone'],
];

let OB = null; // the loaded form payload { form, questions }

async function obLoad(){
  OB = await api('/admin/onboarding');
  return OB;
}

function obTypeIcon(t){
  const m = { text:'🔤', url:'🔗', phone:'📞', select:'▾', multiselect:'☑️', toggle:'🔘', number:'🔢' };
  return m[t] || '🔤';
}

// Render one option row for a select/multiselect question.
function obOptionsToList(options){
  if(Array.isArray(options)) return options.map(x => String(x==null?'':x));
  if(options && Array.isArray(options.options)) return options.options.map(x=>String(x==null?'':x));
  return [];
}

function renderOnboarding(c){
  c.innerHTML =
    '<div class="card"><div class="flex items-center justify-between mb-3">' +
      '<div><h2 class="text-xl font-bold">Onboarding questionnaire</h2>' +
      '<p class="text-xs text-gray-400">Every question a new customer is asked. Industry is question one and drives the dashboard + templates. Changes reach the wizard with no deploy; <b>Publish</b> advances the version so an account keeps the version it answered.</p></div>' +
      '<div class="flex gap-2"><button class="btn btn-sm" id="obPreview">👁 Preview wizard</button>' +
      '<button class="btn btn-primary btn-sm" id="obPublish">🚀 Publish</button></div></div>' +
    '<div id="obBody"><p class="text-gray-400 text-sm">Loading…</p></div>' +
    '<div class="mt-4"><button class="btn btn-sm" id="obAdd">+ Add question</button></div></div>' +
    '<div id="obModal"></div>';

  c.querySelector('#obAdd').onclick = () => obOpenEditor(null);
  c.querySelector('#obPublish').onclick = obPublish;
  c.querySelector('#obPreview').onclick = obPreview;

  (async () => {
    const d = await obLoad();
    if(!d){ c.querySelector('#obBody').innerHTML = '<p class="text-red-400 text-sm">Could not load the form: '+escHtml(LAST_ERR||'')+'</p>'; return; }
    obRenderList(c.querySelector('#obBody'));
  })();
}

function obRenderList(el){
  const qs = (OB && OB.questions) || [];
  const f = (OB && OB.form) || {};
  el.innerHTML =
    '<div class="text-xs text-gray-400 mb-2">Form “'+escHtml(f.name||'Customer onboarding')+'” · version <b>'+escHtml(f.version)+'</b> · <span class="badge '+(f.status==='published'?'badge-green':'badge-yellow')+'">'+escHtml(f.status)+'</span> · '+qs.length+' questions</div>' +
    '<table class="table"><thead><tr><th class="w-10">#</th><th>Key</th><th>Question</th><th>Type</th><th>Req</th><th>Maps to</th><th>Active</th><th class="w-32"></th></tr></thead><tbody>' +
    qs.map((q,i) => {
      const mapLabel = q.maps_to ? (q.maps_to + (q.maps_to==='industry_slug'?' ★':'')) : '—';
      return '<tr>' +
        '<td class="text-xs text-gray-400">'+(i+1)+'</td>' +
        '<td><code>'+escHtml(q.key)+'</code></td>' +
        '<td>'+escHtml(q.label)+ (q.help_text ? '<div class="text-xs text-gray-400">'+escHtml(q.help_text)+'</div>' : '') +'</td>' +
        '<td>'+obTypeIcon(q.type)+' '+escHtml(q.type)+'</td>' +
        '<td>'+(q.required?'<span class="badge badge-red">required</span>':'<span class="text-gray-400 text-xs">optional</span>')+'</td>' +
        '<td class="text-xs">'+escHtml(mapLabel)+'</td>' +
        '<td>'+(q.is_active?'<span class="badge badge-green">yes</span>':'<span class="badge">no</span>')+'</td>' +
        '<td class="text-right whitespace-nowrap">' +
          '<button class="btn btn-xs" data-ob-up="'+escHtml(q.id)+'" title="Move up">↑</button> ' +
          '<button class="btn btn-xs" data-ob-down="'+escHtml(q.id)+'" title="Move down">↓</button> ' +
          '<button class="btn btn-xs" data-ob-edit="'+escHtml(q.id)+'">Edit</button> ' +
          '<button class="btn btn-xs btn-red" data-ob-del="'+escHtml(q.id)+'">Del</button>' +
        '</td></tr>';
    }).join('') + '</tbody></table>';

  el.querySelectorAll('[data-ob-edit]').forEach(b => b.onclick = () => obOpenEditor(b.getAttribute('data-ob-edit')));
  el.querySelectorAll('[data-ob-del]').forEach(b => b.onclick = () => obDelete(b.getAttribute('data-ob-del')));
  el.querySelectorAll('[data-ob-up]').forEach(b => b.onclick = () => obMove(b.getAttribute('data-ob-up'), -1));
  el.querySelectorAll('[data-ob-down]').forEach(b => b.onclick = () => obMove(b.getAttribute('data-ob-down'), 1));
}

async function obMove(id, delta){
  const qs = (OB && OB.questions) || [];
  const idx = qs.findIndex(q => String(q.id)===String(id));
  const j = idx + delta;
  if(idx<0 || j<0 || j>=qs.length) return;
  const order = qs.map(q => q.key);
  const t = order[idx]; order[idx] = order[j]; order[j] = t;
  const r = await api('/admin/onboarding/reorder', { method:'POST', body: JSON.stringify({ order }) });
  showMsg(r ? 'Reordered' : 'Reorder failed: '+LAST_ERR, r?undefined:'error');
  await obLoad(); obRenderList(document.getElementById('obBody'));
}

async function obDelete(id){
  const q = (OB.questions||[]).find(x => String(x.id)===String(id));
  if(!confirm('Delete question “'+(q?q.key:id)+'”?')) return;
  const r = await api('/admin/onboarding/questions/'+id, { method:'DELETE' });
  showMsg(r ? 'Deleted' : 'Delete failed: '+LAST_ERR, r?undefined:'error');
  await obLoad(); obRenderList(document.getElementById('obBody'));
}

async function obPublish(){
  if(!confirm('Publish the questionnaire? This advances the version — accounts that already answered keep the version they answered.')) return;
  const r = await api('/admin/onboarding/publish', { method:'POST', body:'{}' });
  showMsg(r ? ('Published v' + r.version) : 'Publish failed: '+LAST_ERR, r?undefined:'error');
  await obLoad(); obRenderList(document.getElementById('obBody'));
}

// ── Add / Edit form ────────────────────────────────────────────────────────────
function obOpenEditor(id){
  const q = id ? (OB.questions||[]).find(x => String(x.id)===String(id)) : null;
  const opts = q ? obOptionsToList(q.options).join('\n') : '';
  const m = q && q.maps_to ? q.maps_to : '';
  const condKey = (q && q.conditional && q.conditional.key) || '';
  const mEl = document.getElementById('obModal');
  const mapOptions = OB_MAPS.map(([k,l]) => '<option value="'+escHtml(k)+'"'+(m===k?' selected':'')+'>'+escHtml(l)+'</option>').join('');
  const typeOptions = OB_TYPES.map(t => '<option value="'+t+'"'+((q?q.type:'text')===t?' selected':'')+'>'+t+'</option>').join('');

  mEl.innerHTML =
    '<div class="fixed inset-0 bg-black bg-opacity-40 flex items-center justify-center z-50" style="padding:16px">' +
    '<div class="card w-full max-w-2xl" style="max-height:90vh;overflow:auto">' +
      '<h3 class="text-lg font-bold mb-3">'+(q?'Edit question':'Add question')+'</h3>' +
      '<div class="grid grid-cols-2 gap-3">' +
        '<div><label class="text-xs text-gray-400">Key (stable, e.g. <code>industry</code>)</label><input id="obFKey" class="input w-full" value="'+escHtml(q?q.key:'')+'" placeholder="industry"></div>' +
        '<div><label class="text-xs text-gray-400">Question text</label><input id="obFLabel" class="input w-full" value="'+escHtml(q?q.label:'')+'" placeholder="What industry are you in?"></div>' +
      '</div>' +
      '<div class="mt-2"><label class="text-xs text-gray-400">Helper text (optional)</label><input id="obFHelp" class="input w-full" value="'+escHtml(q?q.help_text||'':'')+'"></div>' +
      '<div class="grid grid-cols-2 gap-3 mt-2">' +
        '<div><label class="text-xs text-gray-400">Type</label><select id="obFType" class="input w-full">'+typeOptions+'</select></div>' +
        '<div><label class="text-xs text-gray-400">Maps to (merge token / field)</label><select id="obFMaps" class="input w-full"><option value="">— none —</option>'+mapOptions+'</select></div>' +
      '</div>' +
      '<div class="mt-2"><label class="text-xs text-gray-400">Options — one per line (select / multiselect only)</label><textarea id="obFOpts" class="input w-full" rows="3">'+escHtml(opts)+'</textarea></div>' +
      '<div class="grid grid-cols-2 gap-3 mt-2">' +
        '<div><label class="text-xs text-gray-400">Show only when this key is EMPTY (optional)</label><input id="obFCond" class="input w-full" value="'+escHtml(condKey)+'" placeholder="e.g. booking_link"></div>' +
        '<div class="flex items-end"><label class="inline-flex items-center gap-2"><input type="checkbox" id="obFReq" '+(q&&q.required?'checked':'')+'> <span class="text-xs text-gray-400">Required (part of the minimum)</span></label></div>' +
      '</div>' +
      '<div class="flex justify-end gap-2 mt-4">' +
        '<button class="btn" id="obCancel">Cancel</button>' +
        '<button class="btn btn-primary" id="obSave">'+(q?'Save changes':'Add question')+'</button>' +
      '</div>' +
    '</div></div>';

  mEl.querySelector('#obCancel').onclick = () => { mEl.innerHTML=''; };
  mEl.querySelector('#obSave').onclick = () => obSave(id);
}

async function obSave(id){
  const key = document.getElementById('obFKey').value.trim();
  const label = document.getElementById('obFLabel').value.trim();
  if(!key || !label){ showMsg('Key and question text are required','error'); return; }
  const type = document.getElementById('obFType').value;
  const maps_to = document.getElementById('obFMaps').value || null;
  const help_text = document.getElementById('obFHelp').value.trim() || null;
  const required = document.getElementById('obFReq').checked;
  const condKey = document.getElementById('obFCond').value.trim();
  const conditional = condKey ? { key: condKey, operator: 'is_empty' } : null;
  const optsRaw = document.getElementById('obFOpts').value.split('\n').map(s=>s.trim()).filter(s=>s);
  const options = (type==='select'||type==='multiselect') ? optsRaw : [];
  const body = { key, label, help_text, type, options, required, maps_to, conditional };
  const r = id
    ? await api('/admin/onboarding/questions/'+id, { method:'PUT', body: JSON.stringify(body) })
    : await api('/admin/onboarding/questions', { method:'POST', body: JSON.stringify(body) });
  if(!r){ showMsg('Save failed: '+LAST_ERR, 'error'); return; }
  document.getElementById('obModal').innerHTML='';
  showMsg(id?'Saved':'Added');
  await obLoad(); obRenderList(document.getElementById('obBody'));
}

// ── Live preview: the wizard exactly as a new customer sees it ─────────────────
function obPreview(){
  const qs = (OB && OB.questions) || [];
  const mEl = document.getElementById('obModal');
  const q0 = qs.find(q => q.maps_to === 'industry_slug');
  const rest = qs.filter(q => q !== q0);
  const row = (q) => {
    const req = q.required ? ' <span class="text-red-400">*</span>' : ' <span class="text-gray-400 text-xs">(optional)</span>';
    let input = '<input class="input w-full" placeholder="'+(q.type==='url'?'https://':q.type==='phone'?'+1 …':'')+'" disabled>';
    if(q.type==='toggle') input = '<label class="inline-flex items-center gap-2"><input type="checkbox" disabled> <span class="text-sm">Yes</span></label>';
    else if(q.type==='select' || q.type==='multiselect'){ input = '<select class="input w-full" disabled><option>Choose…</option>'+obOptionsToList(q.options).map(o=>'<option>'+escHtml(o)+'</option>').join('')+'</select>'; }
    return '<div class="mt-3"><label class="text-sm font-semibold">'+escHtml(q.label)+req+'</label>'+(q.help_text?'<div class="text-xs text-gray-400">'+escHtml(q.help_text)+'</div>':'')+input+'</div>';
  };
  mEl.innerHTML =
    '<div class="fixed inset-0 bg-black bg-opacity-40 flex items-center justify-center z-50" style="padding:16px">' +
    '<div class="card w-full max-w-xl" style="max-height:90vh;overflow:auto">' +
      '<div class="flex items-center justify-between mb-1"><h3 class="text-lg font-bold">Wizard preview</h3><button class="btn btn-sm" id="obPrevClose">Close</button></div>' +
      '<p class="text-xs text-gray-400 mb-2">Exactly what a new customer sees. Industry is question one.</p>' +
      '<div class="p-3 rounded-lg border">' +
        (q0 ? '<div class="text-sm font-semibold">'+escHtml(q0.label)+' <span class="text-red-400">*</span></div><div class="text-xs text-gray-400 mb-2">Your industry drives your dashboard and templates.</div><div class="flex flex-wrap gap-2">'+obOptionsToList(q0.options).slice(0,6).map(o=>'<span class="chip">'+escHtml(o)+'</span>').join('')+(obOptionsToList(q0.options).length>6?'<span class="chip">…</span>':'')+'</div>' : '<p class="text-red-400 text-sm">No industry question — add one that maps to <code>industry_slug</code>.</p>') +
        rest.map(row).join('') +
      '</div>' +
    '</div></div>';
  mEl.querySelector('#obPrevClose').onclick = () => { mEl.innerHTML=''; };
}
