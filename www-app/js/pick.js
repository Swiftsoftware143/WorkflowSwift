"use strict";
const IndustryPickerView = ({ asModal }) => {
  if (!S.industries && !S.loading) { loadIndustries(); }
  if (!S.accIndustry && !S.loading) { loadAccountIndustry(); }
  const list = S.industries || [];
  const mine = (S.accIndustry && S.accIndustry.industries) || [];
  const removeIndustry = async (slug, nm) => {
    if (!confirm('Remove the ' + (nm || slug) + ' dashboard from your account? Your stored data is kept.')) return;
    try {
      const r = await API.removeAccountIndustry(slug);
      toast((r && r.message) || ("Industry '" + slug + "' dashboard removed"));
      S.accIndustry = null; S.accLoaded = false; S.accLoadFailed = false; S.widgets = null; S.widgetsSlug = null; S.viewParams = {};
      await loadAccountIndustry();
    } catch(e) { toast(e.message, 'err'); }
    renderApp();
  };
  let sel = S.selectedIndustry || null;
  const pick = async (ic) => { try { sel = ic.slug || ic.industry_slug || ic.id; S.selectedIndustry = sel; renderApp(); } catch(e){} };
  const done = async () => { if(!sel) return toast('Pick an industry to continue','err'); S.loading=true; renderApp();
    try { await API.putAccountIndustry(sel, true); toast('Dashboard ready for ' + (S.selectedIndustryName||sel));
      if (S.pickingIndustry) { S.pickingIndustry=false; S.view='app'; S.current='dashboard'; S.widgets=null; S.widgetsSlug=null; S.accIndustry=null; S.accLoaded=false; S.accLoadFailed=false; S.viewParams={industry: sel}; }
      else { closeModal(); }
    } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };
  const card = (ic) => { const slug = ic.slug || ic.industry_slug || ic.id; const nm = ic.name || ic.industry_name || slug; const up = (slug||'').replace(/_/g,'-');
    const ICONS = { 'site-flipping':'💻', 'e-commerce':'🛒', 'saas':'☁️', 'real-estate':'🏠', 'marketing-agency':'🎯', 'government-contracting':'🏛️', 'dental':'🦷', 'healthcare':'🏥', 'construction':'🏗️', 'auto':'🚗', 'restaurant':'🍽️', 'legal':'⚖️', 'finance':'🏦', 'education':'🎓', 'fitness':'💪', 'beauty':'💅', 'home-services':'🔧', 'travel':'✈️', 'logistics':'🚚', 'tech':'💻' };
    const icon = ICONS[up] || ic.icon || ['📁','🏢','🛠️','🛒','🎓','⚕️','🚜','🖥️','💼','📊'][Math.abs((up||'').split('').reduce((a,c)=>a+c.charCodeAt(0),0))%10];
    return html`<div class="ind-card ${sel===slug?'sel':''}" key=${slug} onClick=${()=>{sel=slug;S.selectedIndustry=slug;S.selectedIndustryName=nm;renderApp();}}><div class="ind-ico">${icon}</div><div class="font-bold text-gray-900">${nm}</div><div class="text-xs text-gray-400 mt-1">${ic.template_count!=null ? (ic.template_count + (ic.template_count===1?' template':' templates')) : ''}</div></div>`; };
  const inner = html`
    <div class="p-2"><h2 class="text-xl font-extrabold text-gray-900 mb-1">${asModal?'Switch industry':'Welcome! Pick your industry'}</h2>
    <p class="text-sm text-gray-500 mb-5">Your industry determines your dashboard. You can change it anytime.</p>
    ${mine.length ? html`<div class="mb-5"><h3 class="text-sm font-semibold text-gray-800 mb-2">Your industry dashboards</h3>
      <div class="flex flex-wrap gap-2">${mine.map(m => { const s = m.industry_slug || m.slug || m.id; const nm = m.industry_name || m.name || s;
        return html`<span class="chip" key=${s}>${nm}${m.is_primary ? ' · primary' : ''}<button class="btn-red text-xs" style="margin-left:6px" onClick=${()=>removeIndustry(s, nm)}>Remove</button></span>`; })}</div></div>` : ''}
    ${list.length===0 ? html`<div class="empty">Loading industries…</div>` : html`<div class="ind-grid">${list.map(card)}</div>`}
    <div class="mt-6 flex items-center justify-between gap-3">
      <button class="btn-outline text-sm" onClick=${()=>{ if(S.pickingIndustry){API.logout();S.pickingIndustry=false;S.view='login';S.showRegister=false;} else closeModal(); renderApp(); }}>Not now</button>
      <button class="btn" onClick=${done} disabled=${!sel || S.loading}>${S.loading?'Saving…':'Continue'}</button>
    </div></div>`;
  if (asModal) return html`<${ModalShell} title=${''} onClose=${closeModal}>${inner}</${ModalShell}>`;
  return html`<div class="flex items-center justify-center min-h-screen px-4"><div class="card w-full max-w-3xl">${inner}</div></div>`;
};

const loadIndustries = async () => { if(S.loading)return; S.loading=true; renderApp(); try { const r = await API.getIndustries(); S.industries = r.industries || r.categories || r.items || r || []; } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };

const openIndustryPicker = () => { if(!S.industries && !S.loading) loadIndustries(); S.pickingIndustry=false; S.modal='industry'; renderApp(); };
// GET /accounts/industry answers EVERY linked row — a removed dashboard is soft-deactivated
// (is_active=false) rather than dropped, so it would otherwise stay selectable AND get picked
// as the current industry by the [0] fallback right after a Remove. Keep the active rows only,
// and re-point a primary that the removal left dangling.

MODALS.industry = IndustryPickerView;
