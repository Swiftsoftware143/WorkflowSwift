
// ===== YOUR TEMPLATES (the library, pre-populated as your own editable copies) =====
// kanban t_e923a89b. Migration 144 gives every account a copy of each library template its plan
// allows, on creation and again on every plan change. This pane is the screen door for those copies:
// preview, edit, install and reset — and the LOCKED library rows stay visible with the sentence that
// says which plan they need, because a refusal must be spoken, not merely absent.

const tplEsc = (x) => String(x == null ? '' : x).replace(/[<>&"]/g, c => ({ '<': '&lt;', '>': '&gt;', '&': '&amp;', '"': '&quot;' }[c]));

const loadMyTemplates = async () => {
  S.myLoading = true;
  try {
    const copies = await API.get('/account-templates');
    S.myTemplates = copies.templates || [];
    S.myPlan = copies.plan || null;
    const library = await API.get('/template-library');
    S.tplLibrary = library.templates || [];
    S.tplLibraryPlan = library.plan || null;
  } catch (e) {
    S.myTemplates = [];
    S.tplLibrary = [];
    S.myTplError = e.message;
  }
  S.myLoading = false;
  renderMyTemplates();
};

const myTemplatesRefresh = () => { S.myTemplates = null; S.tplLibrary = null; S.myTplOpen = null; loadMyTemplates(); };

// POST /template-library/{id}/claim — the door that SPEAKS the plan gate (kanban t_dc2421bc): an
// allowed template is (re)provisioned into the account's copies; a bigger-plan template answers
// 402 with the server's own sentence naming the plan, which the toast shows verbatim.
const claimLibraryTemplate = async (id, btn) => {
  if (btn) btn.disabled = true;
  try {
    const r = await API.post('/template-library/' + encodeURIComponent(id) + '/claim', {});
    toast((r && r.message) || 'Added to your templates');
    myTemplatesRefresh();
  } catch (e) {
    toast((e && e.message) || 'Could not add this template', 'err');
    if (btn) btn.disabled = false;
  }
};

const renderMyTemplates = () => {
  const wrap = document.getElementById('my-tpl-wrap');
  if (!wrap) return;
  const plan = S.myPlan || {};
  const copies = S.myTemplates || [];
  const library = S.tplLibrary || [];
  const head = '<div class="flex items-baseline justify-between mt-1 mb-2 flex-wrap gap-2">'
    + '<h2 class="text-base font-bold text-gray-900">Your templates</h2>'
    + '<span class="chip">' + (plan.name ? tplEsc(plan.name) + ' plan' : 'your plan') + '</span>'
    + '</div>'
    + '<p class="text-sm text-gray-500 mb-3">These are yours. Every template your plan allows is already here as your own copy — edit the wording and the waits to match your business. Changing one never changes the shared library or another customer\'s copy.</p>';

  if (S.myTplError) {
    wrap.innerHTML = head + '<div class="card"><p class="text-sm text-red-600">' + tplEsc(S.myTplError) + '</p>'
      + '<button class="btn-outline text-sm mt-2" data-my-refresh="1">Try again</button></div>';
    wireMyTemplates(wrap);
    return;
  }
  if (!S.myTemplates) {
    wrap.innerHTML = head + '<div class="empty">Loading your templates…</div>';
    return;
  }

  const cards = copies.length ? copies.map(c => {
    const steps = Array.isArray(c.steps) ? c.steps : [];
    const open = S.myTplOpen && S.myTplOpen.id === c.id ? S.myTplOpen.mode : null;
    const badge = c.is_edited
      ? '<span class="badge b-blue">your edits · v' + Number(c.version || 1) + '</span>'
      : '<span class="badge b-gray">library copy · v' + Number(c.version || 1) + '</span>';
    let body = '<div class="flex items-start justify-between"><h3 class="font-semibold text-gray-800">' + tplEsc(c.name) + '</h3>' + badge + '</div>'
      + '<p class="text-sm text-gray-500 mt-1 mb-3">' + tplEsc(c.description || 'No description') + '</p>'
      + '<div class="mb-3"><span class="chip">' + tplEsc(c.category || 'general') + '</span>'
      + '<span class="chip">' + steps.length + (steps.length === 1 ? ' step' : ' steps') + '</span>'
      + (c.above_plan ? '<span class="chip" style="color:#92400e">needs a bigger plan to use</span>' : '')
      + '</div>'
      + '<div class="flex gap-2 flex-wrap">'
      + '<button class="btn-outline text-sm" data-my-preview="' + tplEsc(c.id) + '">Preview</button>'
      + '<button class="btn-outline text-sm" data-my-edit="' + tplEsc(c.id) + '"' + (c.above_plan ? ' disabled title="This copy came from a bigger plan — upgrade to edit and use it"' : '') + '>Edit</button>'
      + '<button class="btn text-sm" data-my-install="' + tplEsc(c.id) + '"' + (c.above_plan ? ' disabled' : '') + '>Install as Workflow</button>'
      + '<button class="btn-outline text-sm" data-my-reset="' + tplEsc(c.id) + '"' + (c.above_plan ? ' disabled' : '') + '>Reset to library</button>'
      + '</div>';

    if (open === 'preview') {
      body += '<div class="mt-3 border-t pt-3"><p class="text-sm font-semibold text-gray-800 mb-2">What this run does, in order</p>'
        + (steps.length ? '<ol class="text-sm text-gray-600" style="list-style:decimal;padding-left:18px">'
          + steps.map(st => '<li class="mb-1"><strong>' + tplEsc(st.name) + '</strong> <span class="chip">' + tplEsc(st.step_type) + '</span>'
            + (st.description ? '<br><span class="text-gray-500">' + tplEsc(st.description) + '</span>' : '') + '</li>').join('')
          + '</ol>' : '<p class="text-sm text-gray-500">This copy carries no steps.</p>')
        + '<button class="btn-outline text-sm mt-2" data-my-close="1">Close</button></div>';
    } else if (open === 'edit') {
      body += '<div class="mt-3 border-t pt-3">'
        + '<label class="label text-sm">Template name</label>'
        + '<input class="input w-full mb-2" data-my-field="name" value="' + tplEsc(c.name) + '">'
        + '<label class="label text-sm">Description</label>'
        + '<textarea class="input w-full mb-3" rows="2" data-my-field="description">' + tplEsc(c.description || '') + '</textarea>'
        + '<p class="text-sm font-semibold text-gray-800 mb-1">Steps</p>'
        + '<p class="text-xs text-gray-500 mb-2">Each step keeps its type. Edit what it says, the wait, or the webhook address it sends to.</p>'
        + steps.map((st, i) => {
          const isWebhook = st.step_type === 'notify' && st.config && st.config.channel === 'webhook';
          const secs = st.step_type === 'delay' && st.config && st.config.duration_seconds;
          return '<div class="card" style="margin-bottom:8px" data-my-step="' + i + '" data-my-type="' + tplEsc(st.step_type) + '">'
            + '<div class="flex items-center gap-2 mb-1"><strong class="text-sm">Step ' + (i + 1) + '</strong><span class="chip">' + tplEsc(st.step_type) + '</span></div>'
            + '<input class="input w-full mb-1" data-my-step-name="' + i + '" value="' + tplEsc(st.name) + '">'
            + '<textarea class="input w-full" rows="2" data-my-step-desc="' + i + '">' + tplEsc(st.description || '') + '</textarea>'
            + (isWebhook ? '<input class="input w-full mt-1" data-my-step-url="' + i + '" placeholder="https:// where this message is sent (your email/SMS sender)" value="' + tplEsc((st.config && st.config.recipient) || '') + '">' : '')
            + (secs ? '<input class="input w-full mt-1" type="number" min="0" data-my-step-secs="' + i + '" value="' + Number(secs) + '" placeholder="wait in seconds">' : '')
            + '</div>';
        }).join('')
        + '<div class="flex gap-2 mt-2"><button class="btn text-sm" data-my-save="' + tplEsc(c.id) + '">Save my copy</button>'
        + '<button class="btn-outline text-sm" data-my-close="1">Cancel</button></div></div>';
    }
    return '<div class="card" style="margin-bottom:0" data-my-card="' + tplEsc(c.id) + '">' + body + '</div>';
  }).join('') : '<div class="empty">No templates yet. A template your plan allows is added the moment your plan allows it — press Refresh, or ask support to re-run your library.</div>';

  const locked = library.filter(t => t.locked);
  const locks = locked.length ? ('<div class="flex items-baseline justify-between mt-6 mb-2"><h2 class="text-base font-bold text-gray-900">Bigger plans also include</h2></div>'
    + '<p class="text-sm text-gray-500 mb-3">Listed so you can see what a bigger plan adds. Nothing here is in your account yet.</p>'
    + '<div class="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">'
    + locked.map(t => '<div class="card" style="margin-bottom:0"><div class="flex items-start justify-between"><h3 class="font-semibold text-gray-800">' + tplEsc(t.name) + '</h3><span class="badge b-gray">Locked</span></div>'
      + '<p class="text-sm text-gray-500 mt-1 mb-2">' + tplEsc(t.description || '') + '</p>'
      + '<div class="mb-3"><span class="chip">' + tplEsc(t.min_tier_name || t.min_tier_slug || 'higher plan') + '</span><span class="chip">' + Number(t.steps_count || 0) + ' steps</span></div>'
      + '<p class="text-sm" style="color:#92400e">' + tplEsc(t.lock_reason || 'This template needs a bigger plan.') + '</p>'
      + '<button class="btn-outline text-sm mt-2" data-tpl-claim="' + tplEsc(t.id) + '">Add to my templates</button> '
      + '<button class="btn text-sm mt-2" data-tpl-upgrade="1">See plans</button></div>').join('')
    + '</div>') : '';

  wrap.innerHTML = head
    + '<div class="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">' + cards + '</div>'
    + locks
    + '<div class="mt-3"><button class="btn-outline text-sm" data-my-refresh="1">Refresh</button></div>';
  wireMyTemplates(wrap);
};

const wireMyTemplates = (wrap) => {
  wrap.querySelectorAll('[data-my-refresh]').forEach(b => b.addEventListener('click', () => { S.myTplError = null; myTemplatesRefresh(); }));
  wrap.querySelectorAll('[data-tpl-upgrade]').forEach(b => b.addEventListener('click', () => upgradeTemplates()));
  wrap.querySelectorAll('[data-tpl-claim]').forEach(b => b.addEventListener('click', () => claimLibraryTemplate(b.getAttribute('data-tpl-claim'), b)));
  wrap.querySelectorAll('[data-my-close]').forEach(b => b.addEventListener('click', () => { S.myTplOpen = null; renderMyTemplates(); }));
  wrap.querySelectorAll('[data-my-preview]').forEach(b => b.addEventListener('click', () => { S.myTplOpen = { id: b.getAttribute('data-my-preview'), mode: 'preview' }; renderMyTemplates(); }));
  wrap.querySelectorAll('[data-my-edit]').forEach(b => b.addEventListener('click', () => { S.myTplOpen = { id: b.getAttribute('data-my-edit'), mode: 'edit' }; renderMyTemplates(); }));
  wrap.querySelectorAll('[data-my-install]').forEach(b => b.addEventListener('click', () => installMyTemplate(b.getAttribute('data-my-install'), b)));
  wrap.querySelectorAll('[data-my-reset]').forEach(b => b.addEventListener('click', () => resetMyTemplate(b.getAttribute('data-my-reset'), b)));
  wrap.querySelectorAll('[data-my-save]').forEach(b => b.addEventListener('click', () => saveMyTemplate(b.getAttribute('data-my-save'), b)));
};

const myCopyById = (id) => (S.myTemplates || []).find(c => String(c.id) === String(id));

const saveMyTemplate = async (id, btn) => {
  const copy = myCopyById(id);
  const card = btn.closest('[data-my-card]');
  if (!copy || !card) return;
  const name = (card.querySelector('[data-my-field="name"]') || {}).value;
  const description = (card.querySelector('[data-my-field="description"]') || {}).value;
  if (!name || !String(name).trim()) { toast('Give the template a name first', 'err'); return; }
  const steps = (Array.isArray(copy.steps) ? copy.steps : []).map((st, i) => {
    const nameEl = card.querySelector('[data-my-step-name="' + i + '"]');
    const descEl = card.querySelector('[data-my-step-desc="' + i + '"]');
    const urlEl = card.querySelector('[data-my-step-url="' + i + '"]');
    const secsEl = card.querySelector('[data-my-step-secs="' + i + '"]');
    const config = Object.assign({}, st.config || {});
    if (urlEl) config.recipient = urlEl.value.trim();
    if (secsEl) config.duration_seconds = Math.max(0, parseInt(secsEl.value || '0', 10) || 0);
    return {
      step_type: st.step_type,
      name: nameEl ? nameEl.value.trim() : st.name,
      description: descEl ? descEl.value : (st.description || ''),
      sort_order: i,
      config: Object.keys(config).length ? config : null,
    };
  });
  btn.disabled = true;
  try {
    const r = await API.put('/account-templates/' + id, { name: String(name).trim(), description: description, definition: { steps } });
    toast((r && r.message) || 'Saved your copy');
    S.myTplOpen = null;
    myTemplatesRefresh();
  } catch (e) {
    toast(e.message, 'err');
    btn.disabled = false;
  }
};

const installMyTemplate = async (id, btn) => {
  btn.disabled = true;
  try {
    await API.post('/account-templates/' + id + '/install', {});
    toast('Installed as a workflow — opening Workflows');
    S.workflows = null;
    setView('workflows');
  } catch (e) {
    toast(e.message, 'err');
    btn.disabled = false;
  }
};

const resetMyTemplate = async (id, btn) => {
  if (!confirm('Reset this template to the shared library version? Your edits to this copy are replaced.')) return;
  btn.disabled = true;
  try {
    const r = await API.post('/account-templates/' + id + '/reset', {});
    toast((r && r.message) || 'Reset to the library version');
    myTemplatesRefresh();
  } catch (e) {
    toast(e.message, 'err');
    btn.disabled = false;
  }
};
