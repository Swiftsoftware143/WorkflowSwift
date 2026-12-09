"use strict";
// Onboarding wizard — the customer-facing questionnaire (kanban t_dbdeab02).
// Driven ENTIRELY by the published form (GET /onboarding/form): the questions the
// admin edits are the questions the customer answers, so an admin edit reaches the
// wizard with no deploy. Industry is question one; answering it applies the
// industry's dashboard + template set. Required minimum = industry, business name,
// website; optional answers never block. An account with no industry is shown this
// wizard again on every sign-in (the persistent "choose your industry" prompt).

const ONB_ICONS = {
  'site-flipping':'💻','e-commerce':'🛒','saas':'☁️','real-estate':'🏠','marketing-agency':'🎯',
  'government-contracting':'🏛️','dental':'🦷','healthcare':'🏥','construction':'🏗️','auto':'🚗',
  'restaurant':'🍽️','legal':'⚖️','finance':'🏦','education':'🎓','fitness':'💪','beauty':'💅',
  'home-services':'🔧','travel':'✈️','logistics':'🚚','tech':'💻'
};

function onbEmpty(v){
  if(v===undefined||v===null) return true;
  if(typeof v==='string') return v.trim()==='';
  if(Array.isArray(v)) return v.length===0;
  return false;
}

// Load the form + this account's answers + the industry list.
const loadOnboarding = async () => {
  if(S.onbLoading||S.onbTried) return;
  S.onbLoading=true; renderApp();
  try{
    const form = await API.get('/onboarding/form');
    const answers = await API.get('/onboarding/answers');
    S.onbForm = (form&&form.form)||{};
    S.onbQuestions = (form&&form.questions)||[];
    const prev = (answers&&answers.answers)||{};
    S.onbAnswers = {};
    for(const q of S.onbQuestions){
      let v = prev[q.key];
      if(q.maps_to==='industry_slug' && onbEmpty(v) && answers.industry_slug) v = answers.industry_slug;
      if(!onbEmpty(v)) S.onbAnswers[q.key]=v;
    }
  }catch(e){ toast(e.message,'err'); }
  if(!S.industries && !S.loading){ await loadIndustries(); }
  S.onbLoading=false; S.onbTried=true; renderApp();
};

// Route a signed-in account that still needs onboarding into the wizard. Called after
// sign-in and on a page reload; a failed status check must never block the app.
const checkOnboarding = async () => {
  if(!API.isLoggedIn || S.view!=='app') return;
  try{
    const r = await API.get('/onboarding/status');
    if(r && r.needs_onboarding){ S.view='onboarding'; renderApp(); }
  }catch(e){ /* non-fatal */ }
};
window.checkOnboarding = checkOnboarding;

function onbSet(key, v){
  S.onbAnswers = Object.assign({}, S.onbAnswers, {[key]:v});
  renderApp();
}

function onbConditionMet(q){
  const c = q.conditional;
  if(!c || !c.key) return true;
  const v = S.onbAnswers[c.key];
  if(c.operator==='is_empty') return onbEmpty(v);
  if(c.operator==='equals') return String(v||'')===String(c.value||'');
  return true;
}

function onbRequiredMissing(){
  const missing=[];
  for(const q of S.onbQuestions){
    if(!q.required) continue;
    if(q.maps_to==='industry_slug'){ if(onbEmpty(S.onbAnswers[q.key])) missing.push(q.key); }
    else if(onbEmpty(S.onbAnswers[q.key])) missing.push(q.key);
  }
  return missing;
}

const submitOnboarding = async () => {
  const missing = onbRequiredMissing();
  if(missing.length){
    const q = S.onbQuestions.find(x=>x.key===missing[0]);
    toast('Please answer: '+(q?q.label:'a required question'),'err');
    return;
  }
  S.onbBusy=true; renderApp();
  try{
    const r = await API.post('/onboarding/answers', { answers: S.onbAnswers });
    if(r && r.applied_industry){ toast('Industry applied — dashboard and templates ready'); }
    else { toast('Saved!'); }
    S.view='app'; S.current='dashboard';
    // Re-read the account's industry + dashboard so the new industry renders at once.
    S.accIndustry=null; S.accLoaded=false; S.accLoadFailed=false; S.widgets=null; S.widgetsSlug=null; S.viewParams={};
    refreshMe();
    loadAccountIndustry();
  }catch(e){ toast(e.message,'err'); }
  S.onbBusy=false; renderApp();
};

// Skip the optional questions (never blocks); the wizard reappears on next sign-in if
// a required answer — most of all the industry — is still missing.
const skipOnboarding = () => {
  S.view='app'; S.current='dashboard'; renderApp();
  loadAccountIndustry();
};

const OnboardingView = () => {
  if(!S.onbQuestions && !S.onbLoading) loadOnboarding();
  const questions = S.onbQuestions || [];
  const industryQ = questions.find(q => q.maps_to==='industry_slug');
  const others = questions.filter(q => q!==industryQ);
  const industries = S.industries || [];
  const sel = (industryQ && S.onbAnswers[industryQ.key]) || null;
  const missing = onbRequiredMissing();
  const canContinue = missing.length===0 && !S.onbBusy;

  const indCard = (ic) => {
    const slug = ic.slug || ic.industry_slug || ic.id;
    const nm = ic.name || ic.industry_name || slug;
    const up = (slug||'').replace(/_/g,'-');
    const icon = ONB_ICONS[up] || ic.icon || '📁';
    return html`
      <div class="ind-card ${sel===slug?'sel':''}" key=${slug} onClick=${()=>onbSet(industryQ.key, slug)}>
        <div class="ind-ico">${icon}</div>
        <div class="font-bold text-gray-900">${nm}</div>
      </div>`;
  };

  const field = (q) => {
    const v = S.onbAnswers[q.key];
    const req = q.required ? ' <span class="text-red-400">*</span>' : ' <span class="text-gray-400 text-xs">(optional)</span>';
    if(q.type==='toggle'){
      return html`<div class="mt-4">
        <label class="text-sm font-semibold text-gray-800">${q.label}${req}</label>
        ${q.help_text?html`<div class="text-xs text-gray-400 mt-1">${q.help_text}</div>`:''}
        <label class="inline-flex items-center gap-2 mt-2 cursor-pointer">
          <input type="checkbox" checked=${!!v} onChange=${(e)=>onbSet(q.key, e.target.checked)} class="rounded">
          <span class="text-sm">Yes</span>
        </label>
      </div>`;
    }
    if(q.type==='select' || q.type==='multiselect'){
      const opts = (Array.isArray(q.options)?q.options:[]).map(o=>String(o==null?'':o));
      return html`<div class="mt-4">
        <label class="text-sm font-semibold text-gray-800">${q.label}${req}</label>
        ${q.help_text?html`<div class="text-xs text-gray-400 mt-1">${q.help_text}</div>`:''}
        <select class="input w-full mt-2" value=${v||''} onChange=${(e)=>onbSet(q.key, e.target.value)}>
          <option value="">Choose…</option>
          ${opts.map(o=>html`<option value=${o} selected=${v===o}>${o}</option>`)}
        </select>
      </div>`;
    }
    return html`<div class="mt-4">
      <label class="text-sm font-semibold text-gray-800">${q.label}${req}</label>
      ${q.help_text?html`<div class="text-xs text-gray-400 mt-1">${q.help_text}</div>`:''}
      <input class="input w-full mt-2" type=${q.type==='number'?'number':(q.type==='url'?'url':(q.type==='phone'?'tel':'text'))}
        value=${v||''} placeholder=${q.type==='url'?'https://':(q.type==='phone'?'+1 …':'')}
        onInput=${(e)=>onbSet(q.key, e.target.value)} />
    </div>`;
  };

  return html`
    <div class="flex items-center justify-center min-h-screen px-4 py-8" style="background:var(--surface-1)">
      <div class="card w-full max-w-2xl">
        <div class="flex items-center gap-2 mb-1">
          <span class="text-2xl">⚡</span>
          <h1 class="text-xl font-extrabold text-gray-900">Welcome to WorkflowSwift</h1>
        </div>
        <p class="text-sm text-gray-500 mb-5">Answer these few questions to set up your workspace. ${industryQ?'Your industry determines the dashboard and templates you start with.':''}</p>

        ${industryQ ? html`
          <div class="mb-2">
            <label class="text-sm font-semibold text-gray-800">${industryQ.label} <span class="text-red-400">*</span></label>
            ${industryQ.help_text?html`<div class="text-xs text-gray-400 mt-1">${industryQ.help_text}</div>`:''}
          </div>
          ${industries.length===0 ? html`<div class="empty">Loading industries…</div>`
            : html`<div class="ind-grid">${industries.map(indCard)}</div>`}
        ` : ''}

        ${others.filter(onbConditionMet).map(field)}

        <div class="mt-6 flex items-center justify-between gap-3">
          <button class="btn-outline text-sm" onClick=${skipOnboarding} disabled=${S.onbBusy}>Skip for now</button>
          <button class="btn" onClick=${submitOnboarding} disabled=${!canContinue}>
            ${S.onbBusy?'Saving…':'Continue'}
          </button>
        </div>
        ${missing.length ? html`<p class="text-xs text-gray-400 mt-3">Required to continue: ${missing.map(k=>{const q=S.onbQuestions.find(x=>x.key===k);return q?q.label:k}).join(', ')}.</p>`:''}
      </div>
    </div>`;
};

// Register the view with the shell so app.js's `S.view === 'onboarding'` branch finds it.
MODALS.onboarding = OnboardingView;
