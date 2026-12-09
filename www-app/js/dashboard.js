"use strict";
const loadWidgets = async (slug) => { if(S.loading)return; S.loading=true; renderApp(); try { const r = await API.getDashboardWidgets(slug || currentIndustrySlug()); const w = (Array.isArray(r)? r : (Array.isArray(r.widgets)? r.widgets : (Array.isArray(r.data)? r.data : (r && r.data && Array.isArray(r.data.widgets)? r.data.widgets : [])))); S.widgets = w; S.widgetsError = false; S.widgetMeta = { dashboard_id: r?.dashboard_id, industry_name: r?.industry_name }; } catch(e){ // A failed read is NOT an empty dashboard: say so and offer a retry, otherwise a single
    // transient error leaves the customer looking at "your dashboard is ready" with no widgets
    // and no way back except a reload.
    S.widgets=[]; S.widgetsError=true; } S.loading=false; renderApp(); setTimeout(applyCountUps, 80); };

const applyCountUps = () => { (S.widgets||[]).forEach((w,i)=>{ const n=wnum(w); const id='wc_'+(w.id||i); const idc='wcur_'+(w.id||i); if(n!=null){ document.getElementById(id) && countUp(id,n); document.getElementById(idc) && countUp(idc,n); } }); };

const retryWidgets = async () => {
  S.loading = true; S.widgetsError = false; S.widgetsSlug = null; renderApp();
  await loadWidgets(currentIndustrySlug());
  S.loading = false; renderApp();
};

const loadDashTabs = async (slug) => { try { const r = await API.getDashboardTabs(slug || currentIndustrySlug()); S.dashboardTabs = r.tabs || r.items || r || []; } catch(e){ S.dashboardTabs=[]; } };
// The API names a tab `tab_label` (dashboard_tab_config.tab_label); reading only title/name left every
// pill empty and the button with no accessible name (kanban t_ef3ffc95).

const tabLabel = (t) => {
  if (typeof t === 'string') return t;
  if (!t || typeof t !== 'object') return 'Dashboard tab';
  return t.tab_label || t.title || t.name || t.label || t.tab_type || 'Dashboard tab';
};
// GET /dashboard/timeline was served but uncalled — the account's own activity feed.

// A dashboard tab is a promise that a screen exists. These pills used to answer `toast('Tab: …')`
// and nothing else, so pressing Brand Monitor / Competitor Watch / Prospecting left the customer on
// the dashboard (kanban t_1db9fd22). Each configured `tab_type` now opens the screen that does that
// job; a tab with no screen says so instead of pretending to navigate.
const DASH_TAB_VIEWS = { brand_monitor: 'brand-monitor', competitor_watch: 'competitors', prospecting: 'prospecting' };

const openDashboardTab = (t) => {
  const type = (t && typeof t === 'object') ? String(t.tab_type || '') : '';
  const view = DASH_TAB_VIEWS[type];
  if (view) return setView(view);
  toast('\u201c' + tabLabel(t) + '\u201d is a saved dashboard tab, but no screen is built for it yet.');
};

const loadTimeline = async () => { try { const r = await API.getTimeline(); S.timeline = r.timeline || r.items || []; } catch(e){ S.timeline=[]; } renderApp(); };
// GET /dashboard/workspace -- the "running now" tile (kanban t_b2f20b5b). Silent on failure:
// the tile is hidden rather than showing a false 0, so a broken call cannot lie on the dashboard.

const loadWsDash = async () => { try { const r = await API.getWorkspaceDashboard(); S.wsDash = (r && r.dashboard) ? r.dashboard : null; } catch(e){ S.wsDash = null; } renderApp(); };

// Extension-collected research (kanban t_1012c99a). The Swift Market Intel extension PUSHES rows to
// /bridge/research; this reads them back for the dashboard and /bridge/status for the honest
// connected/offline state. Offline affects only "Collect now" — a workflow never waits on a browser.
const loadResearch = async () => { try { const r = await API.getResearchItems(); S.research = (Array.isArray(r.items) ? r.items : (Array.isArray(r) ? r : [])); } catch(e){ S.research = []; } renderApp(); };
const loadExtStatus = async () => { try { const r = await API.getExtensionStatus(); S.extStatus = (r && r.extension) ? r.extension : null; } catch(e){ S.extStatus = null; } renderApp(); };
const collectNow = async () => { const url = (S.collectUrl || '').trim(); if (!/^https?:\/\//.test(url)) { toast('Enter an http(s) page URL to collect.'); return; } S.collectBusy = true; renderApp(); try { await API.collectNow(url); S.collectUrl = ''; toast('Collect task queued — the extension opens it on its next poll.'); await Promise.all([loadExtStatus(), loadResearch()]); } catch(e){ toast(e.message || 'Collect failed'); } S.collectBusy = false; renderApp(); };

// Live research arrivals (kanban t_a210cdb0): open ONE SSE subscription and repaint the collected
// list on each push, so a captured row appears on the dashboard without a reload. The stream only
// carries summaries (id/record_type/source_domain/indexable_meta) — never the captured payload.
let researchSubStarted = false;
const startResearchSubscription = () => { if (researchSubStarted) return; researchSubStarted = true; API.subscribeResearch(() => { loadResearch(); }); };

// Sample-value generator so any account can populate its widgets without waiting on n8n.

const sampleValueFor = (w, idx) => {
  const t = String(w.title || w.widget_type || '').toLowerCase();
  const mk = String((w.config||{}).metric_key || '').toLowerCase();
  const wt = wtype(w);
  if (wt.includes('trend') || wt.includes('chart')) return [12,18,25,20,30,42,55];
  if (wt.includes('feed') || wt.includes('activity')) return 4;
  if (t.includes('solicit') || mk.includes('solicit')) return 23;
  if (t.includes('bid') || mk.includes('bid')) return 9;
  if (t.includes('awarded') || t.includes('revenu') || t.includes('value') || mk.includes('awarded') || mk.includes('revenue')) return 125000;
  if ((t.includes('pending') || t.includes('task') || mk.includes('pending')) && !mk.includes('activity')) return 12;
  if (t.includes('today')) return 3;
  if (t.includes('milestone')) return 5;
  if (t.includes('complete') || mk.includes('complete')) return 41;
  if (t.includes('active') || mk.includes('active')) return 7;
  if (t.includes('integratio')) return 6;
  return 3 + (idx || 0);
};

const seedSampleData = async () => {
  const slug = currentIndustrySlug(); if(!slug) return;
  S.loading = true; renderApp();
  try {
    const r = await API.getDashboardWidgets(slug);
    const ws = Array.isArray(r) ? r : (Array.isArray(r.widgets) ? r.widgets : []);
    let n = 0;
    for (let i=0;i<ws.length;i++){
      const mk = (ws[i].config||{}).metric_key; if(!mk) continue;
      const val = sampleValueFor(ws[i], i);
      try { await API.pushDashboardData(slug, mk, val); n++; } catch(e){}
    }
    toast('Sample data populated — '+n+' widget(s)','');
    S.loading = false; S.widgets = null; await loadWidgets(slug);
  } catch(e){ toast('Could not populate sample data','err'); }
  S.loading = false; renderApp();
};

const DashboardView = () => {
  const slug = currentIndustrySlug();
  if (slug && !S.loading && S.widgetsSlug !== slug) { S.widgetsSlug = slug; loadDashTabs(slug); loadWidgets(slug); }
  else if (!slug && !S.loading && !S.widgetsSlug && !S.accLoaded && !S.accLoadFailed) {
    // A RETURNING sign-in lands here: the dashboard renders before the account's industry has been
    // read, so the header rendered "Live KPIs for  —" and the KPI grid stayed empty while the
    // workspace DID have an industry (measured live 2026-10-18 on probe-ind-…: /api/v1/accounts/industry
    // answered Site Flipping / site-flipping / is_primary true, while the dashboard showed the
    // no-industry state). The call was fire-and-forget with nothing re-rendering when it resolved,
    // so the customer stayed in that state until they navigated away and back. Now the resolve
    // re-enters the dashboard: with an industry it loads that industry's widgets, without one it
    // re-renders once. `S.accLoaded` is set synchronously by loadAccountIndustry, so this can never
    // loop — a second render finds the flag already true.
    loadAccountIndustry().then(() => {
      const s2 = currentIndustrySlug();
      if (s2 && s2 !== S.widgetsSlug) { S.widgetsSlug = s2; loadDashTabs(s2); loadWidgets(s2); }
      else { renderApp(); }
    });
  }
  // NOTE: a plain `&& !S.loading` guard here never fires — loadCredits()/loadWidgets() set
  // S.loading = true synchronously before their first await. Use a tried-flag instead.
  if (S.timeline === null && !S.timelineTried) { S.timelineTried = true; loadTimeline(); }
  if (S.wsDash === null && !S.wsDashTried) { S.wsDashTried = true; loadWsDash(); }
  if (S.stats === null && !S.statsTried) { S.statsTried = true; loadStats(); }
  if (S.research === null && !S.researchTried) { S.researchTried = true; loadResearch(); startResearchSubscription(); }
  if (S.extStatus === null && !S.extStatusTried) { S.extStatusTried = true; loadExtStatus(); }
  const widgets = S.widgets || [];
  const metas = { bg:'#fff', fg:'#0f172a' };
  // cron 2026-10-27 — a BRAND-NEW workspace landed on this dashboard as a wall of zeros: six KPI
  // widgets all reading 0, "No activity yet", and no next step anywhere on the page. Measured live
  // on a probe account seconds after signup — the page text was the KPI grid and nothing else. The
  // two things that make this screen mean anything (a workflow to run, and Instances to see the
  // runs) were only discoverable by reading the rail and guessing the order.
  //   * It paints ONLY once /dashboard/stats AND the activity feed have both answered, so a failed
  //     read can never make a busy workspace look new.
  //   * It removes itself the moment a workflow or a client exists — never permanent furniture.
  //   * It promises only what this app does: a workflow is what runs, and every run is recorded in
  //     Instances. Plan-locked templates are deliberately NOT offered here — a free plan locks
  //     every template card, so pointing a brand-new workspace at Templates would be a dead end.
  const firstSteps = () => {
    const st = S.stats;
    if (!st || typeof st.total_workflows !== 'number' || typeof st.total_clients !== 'number') return '';
    if (st.total_workflows > 0 || st.total_clients > 0) return '';
    if (!Array.isArray(S.timeline) || S.timeline.length > 0) return '';
    const steps = [
      ['Create your first workflow', 'A workflow is the automation itself — the steps WorkflowSwift runs for you. Name it here, then add what it should do in the Builder.', 'workflows', 'Create a workflow'],
      ['Run it and see what happened', 'Every run is recorded in Instances with its status and its steps, so you can see what ran and what it did.', 'instances', 'See Instances'],
    ];
    return html`<div class="card" data-first-steps="1" style="margin-bottom:16px">
      <h3 class="font-semibold" style="margin:0 0 2px">Get started</h3>
      <p class="text-sm text-gray-500" style="margin:0 0 10px">Nothing has run yet, so the tiles below are all zero. Two steps and they start counting. This card goes away once you have a workflow or a client.</p>
      ${steps.map((s, i) => html`<div style="display:flex;gap:12px;align-items:flex-start;padding:10px 0${i ? ';border-top:1px solid #e2e8f0' : ''}">
        <div style="flex:0 0 24px;height:24px;border-radius:50%;background:var(--accent-soft);color:#4338ca;font-weight:700;font-size:12px;display:flex;align-items:center;justify-content:center">${i + 1}</div>
        <div style="flex:1">
          <div class="font-semibold text-sm">${s[0]}</div>
          <div class="text-sm text-gray-500" style="margin:2px 0 6px;max-width:60ch">${s[1]}</div>
          <button type="button" class="btn text-sm" data-first-step=${s[2]} onClick=${() => setView(s[2])}>${s[3]}</button>
        </div>
      </div>`)}
    </div>`;
  };
  return html`
    <div>
      <div class="topbar">
        <div><div class="dash-title">${dashTitle()}</div><p class="text-sm text-gray-500 mt-1">${kpiSubtitle()}</p></div>
        <div class="flex items-center gap-2">
          ${(S.dashboardTabs||[]).length ? html`<div class="tb-tabs">${S.dashboardTabs.map(t=>html`<button class="tb-tab" aria-label=${tabLabel(t)} title=${tabLabel(t)} onClick=${()=>openDashboardTab(t)}>${tabLabel(t)}</button>`)}</div>` : ''}
          <button class="ind-switch" onClick=${openIndustryPicker}>🏷 ${currentIndustryName()} ▾</button>
          <button class="btn-outline text-sm" onClick=${seedSampleData} disabled=${S.loading} title="Push sample KPI values to populate widgets">⚡ Sample data</button>
          <button class="btn-outline text-sm" onClick=${()=>{S.widgets=null;loadWidgets(slug);}} disabled=${S.loading}>${S.loading?'Loading…':'Refresh'}</button>
        </div>
      </div>
      ${firstSteps()}
      ${S.stats ? html`<div id="dstats" style="display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:12px;margin-bottom:16px">
        <div class="card flex items-center gap-4" style="padding:20px;margin-bottom:0"><div class="text-3xl">⚙️</div><div><div class="text-2xl font-bold text-gray-900" id="dstats-workflows">${S.stats.total_workflows || 0}</div><div class="text-xs text-gray-500 mt-0.5">Workflows</div></div></div>
        <div class="card flex items-center gap-4" style="padding:20px;margin-bottom:0"><div class="text-3xl">👥</div><div><div class="text-2xl font-bold text-gray-900" id="dstats-clients">${S.stats.total_clients || 0}</div><div class="text-xs text-gray-500 mt-0.5">Clients</div></div></div>
        <div class="card flex items-center gap-4" style="padding:20px;margin-bottom:0"><div class="text-3xl">📄</div><div><div class="text-2xl font-bold text-gray-900" id="dstats-templates">${S.stats.total_templates || 0}</div><div class="text-xs text-gray-500 mt-0.5">Templates</div></div></div>
      </div>` : ''}
      ${(S.timeline||[]).length ? html`<div class="card" style="margin-bottom:16px">
        <h3 class="font-semibold text-gray-800 mb-3">Recent activity</h3>
        <ul class="mfeed tfeed">${(S.timeline||[]).slice(0,8).map((t,i)=>html`<li key=${i}><span>${t.title||t.description||t.action||t.event_type||'—'}</span><span class="text-xs text-gray-400">${fmtDate(t.created_at||t.at||t.timestamp||t.occurred_at)}</span></li>`)}</ul>
      </div>` : ''}
      ${S.wsDash ? html`<div class="card" style="margin-bottom:16px" id="wsdash">
        <h3 class="font-semibold text-gray-800 mb-3">Running now</h3>
        <div class="flex items-center gap-6 mb-3">
          <div><div class="text-2xl font-extrabold text-gray-900" id="wsdash-active">${S.wsDash.active_count || 0}</div><div class="text-xs text-gray-500">active instance${(S.wsDash.active_count||0)===1?'':'s'} (running / in progress / pending)</div></div>
          <div><div class="text-2xl font-extrabold text-gray-900" id="wsdash-automations">${S.wsDash.total_automations || 0}</div><div class="text-xs text-gray-500">automation${(S.wsDash.total_automations||0)===1?'':'s'} configured</div></div>
          <div class="ml-auto"><button class="btn-outline text-sm" onClick=${()=>setView('instances')}>View instances</button></div>
        </div>
        ${(S.wsDash.active_instances||[]).length === 0 ? html`<p class="text-sm text-gray-500">Nothing running right now.</p>` : html`
          <ul class="mfeed tfeed">${(S.wsDash.active_instances||[]).slice(0,5).map((i,ix)=>html`<li key=${i.id||ix}><span>${i.workflow_name || '-'} <span class="text-xs text-gray-400">${i.status || ''}</span></span><span class="text-xs text-gray-400">${fmtDate(i.started_at || i.updated_at)}</span></li>`)}</ul>
          ${(S.wsDash.active_instances||[]).length > 5 ? html`<p class="text-xs text-gray-400 mt-2">+${(S.wsDash.active_instances||[]).length - 5} more -- see Instances.</p>` : ''}`}
      </div>` : ''}
      <div class="card" style="margin-bottom:16px" id="ext-panel">
        <div class="flex items-center justify-between mb-2">
          <h3 class="font-semibold text-gray-800" style="margin:0">Swift Market Intel extension</h3>
          <span class="text-sm font-semibold" style=${(S.extStatus && S.extStatus.status === 'connected') ? 'color:#16a34a' : 'color:#64748b'}>${(S.extStatus && S.extStatus.status === 'connected') ? '● Connected' : '○ Offline'}</span>
        </div>
        <div class="flex items-center gap-2 mb-3">
          <input class="input" aria-label="Page URL to collect" placeholder="https://example.com/page-to-collect" value=${S.collectUrl || ''} onInput=${(e) => { S.collectUrl = e.target.value; }} style="flex:1" />
          <button class="btn text-sm" onClick=${collectNow} disabled=${S.collectBusy}>${S.collectBusy ? 'Queuing…' : 'Collect now'}</button>
        </div>
        ${(S.research || []).length ? html`<ul class="mfeed tfeed">${(S.research || []).slice(0, 5).map((it, i) => html`<li key=${it.id || i}><span>${(it.indexable_meta && (it.indexable_meta.title || it.indexable_meta.company)) || it.url || it.source || '—'} <span class="text-xs text-gray-400">${it.record_type || ''}</span></span><span class="text-xs text-gray-400">${fmtDate(it.captured_at || it.created_at)}</span></li>`)}</ul>` : html`<p class="text-sm text-gray-500" style="margin:0">No collected pages yet. The extension sends what it captures while you browse.</p>`}
        <p class="text-xs text-gray-400" style="margin:8px 0 0">Install &amp; connect the extension in <a href="#api-keys" onClick=${() => setView('api-keys')}>API Keys</a>. Collection happens in your browser; a workflow bound to the <code>research.item.collected</code> event runs the moment each page lands — being offline never blocks a workflow.</p>
      </div>
      ${widgets.length === 0 ? html`
        <div class="card"><div class="empty">
          <div class="text-4xl mb-3">📈</div>
          ${S.widgetsError ? html`
            <p class="font-semibold text-gray-800 mb-1">We couldn't load your dashboard data</p>
            <p class="text-sm text-gray-500 mb-4">The connection dropped while we were reading your widgets. Nothing is lost — try again.</p>
            <button class="btn text-sm" onClick=${retryWidgets} disabled=${S.loading}>${S.loading?'Retrying…':'Try again'}</button>`
          : S.accLoadFailed ? html`
            <p class="font-semibold text-gray-800 mb-1">We couldn't load your dashboard</p>
            <p class="text-sm text-gray-500 mb-4">The connection dropped while we were reading your industry settings. Nothing is lost — try again.</p>
            <button class="btn text-sm" onClick=${retryAccountIndustry} disabled=${S.loading}>${S.loading?'Retrying…':'Try again'}</button>`
          : !S.accIndustry || !currentIndustrySlug() ? html`
            <p class="font-semibold text-gray-800 mb-1">Pick your industry to build your dashboard</p>
            <p class="text-sm text-gray-500 mb-4">Industry = category. Your dashboard and templates adapt to it.</p>
            <button class="btn text-sm" onClick=${openIndustryPicker}>Choose Industry</button>`
          : html`
            <p class="font-semibold text-gray-800 mb-1">Your ${currentIndustryName()} dashboard is ready</p>
            <p class="text-sm text-gray-500 mb-4">Widgets appear here as your automations push data. Use Sample data to preview, or run a workflow to populate real metrics.</p>
            <div class="flex items-center gap-2 justify-center">
              <button class="btn text-sm" onClick=${seedSampleData} disabled=${S.loading}>⚡ Populate sample data</button>
              <button class="btn-outline text-sm" onClick=${()=>setView('workflows')}>Open Workflows</button>
            </div>`}
        </div></div>`
      : html`<div class="widget-grid">
        ${widgets.map(w => renderWidget(w))}
      </div>`}
    </div>`;
};

// ---- Widget renderers (modern visual layer) ----

const wtype = (w) => String(w.widget_type || w.type || '').toLowerCase();

const wnum = (w) => {
  const d = w.data;
  if (typeof d === 'number' || typeof d === 'string') return d;
  if (d && typeof d === 'object') {
    for (const k of ['value','current','total','count','amount','revenue']) if (d[k]!=null) return d[k];
  }
  return null;
};

const wcfg = (w) => w.config || {};

const gradientFor = (w) => { const t=wtype(w); if(t.includes('revenue')||(wcfg(w).currency)) return 'g-gold'; if(t.includes('trend')||t.includes('chart')) return 'g-blue'; if(t.includes('feed')||t.includes('activity')) return 'g-purple'; if(t.startsWith('stat')) return 'g-green'; return 'g-slate'; };

const countUp = (id, target) => {
  const el = document.getElementById(id); if(!el || target==null) return;
  const isCurrency = el.getAttribute('data-cur')==='1';
  const s = isCurrency ? Number(target) : Number(target);
  const dur=900, t0=performance.now();
  const step=(now)=>{ const p=Math.min((now-t0)/dur,1); const v=s*p; el.textContent = isCurrency ? fmtAmt(v) : Math.round(v).toLocaleString(); if(p<1) requestAnimationFrame(step); };
  requestAnimationFrame(step);
};

const renderWidget = (w, idx) => {
  const t = wtype(w); const slug = currentIndustrySlug();
  const title = w.title || 'KPI'; const icon = w.icon || (t.includes('revenue')?'💰':t.includes('trend')?'📈':t.includes('feed')?'🗞️':'＃');
  if (t.includes('feed') || t.includes('activity')) {
    const items = Array.isArray(w.data) ? w.data : (w.data && w.data.items ? w.data.items : []);
    return html`<div class="mfeed g-slate" key=${w.id||idx} style="grid-row:span ${Math.min(2,Math.max(1,(w.position&&w.position.row)?1:2))}"><div class="mtitle-chart"><span>${icon} ${title}</span></div>${items.length?html`<ul class="mfeed">${items.map(it=>html`<li><span>${it.label||it.name||it.title||''}</span><span class="milestone">${fmtAmt(it.value??it.count??(it.milestone?'✓':'—'))}</span></li>`)}</ul>`:html`<div class="text-sm opacity-70">No activity yet.</div>`}</div>`;
  }
  const n = wnum(w);
  if (t.includes('revenue') || (wcfg(w).currency)) {
    const cur = (wcfg(w).currency || 'USD');
    const suffix = wcfg(w).suffix || '';
    const id = 'wcur_'+ (w.id||idx);
    const hasVal = n != null;
    return html`<div class="mrevenue ${gradientFor(w)}" key=${w.id||idx}><span class="mico">${icon}</span><div class="msub">${title}</div><div class="mnum" id="${hasVal?id:''}" data-cur="${hasVal?1:''}">${hasVal?'…':'—'}</div>${hasVal ? html`${wcfg(w).delta!=null?html`<div class="mtrend ${Number(wcfg(w).delta)>=0?'up':'down'}">${Number(wcfg(w).delta)>=0?'▲':'▼'} ${Math.abs(wcfg(w).delta)}${suffix||''}</div>`:''}<div class="text-xs opacity-75 mt-1">${cur} · live</div>` : html`<div class="text-xs opacity-75 mt-2">Awaiting data…</div>`}</div>`; }
  if (t.includes('trend') || t.includes('chart')) {
    return html`<div class="mchart g-blue" key=${w.id||idx} style="grid-column:span 2"><div class="mtitle-chart"><span>${icon} ${title}</span><span class="text-xs opacity-60">live</span></div>${renderSvgChart(w)}</div>`;
  }
  const suffix = wcfg(w).suffix || '';
  const id = 'wc_'+ (w.id||idx);
  const hasVal = n != null;
  return html`<div class="mcounter ${gradientFor(w)}" key=${w.id||idx}><span class="mico">${icon}</span><div class="msub">${title}</div><div class="mnum" id="${hasVal?id:''}">${hasVal?'…':'—'}</div>${hasVal ? (wcfg(w).delta!=null?html`<div class="mtrend ${Number(wcfg(w).delta)>=0?'up':'down'}">${Number(wcfg(w).delta)>=0?'▲':'▼'} ${Math.abs(wcfg(w).delta)}${suffix}</div>`:html`<div aria-hidden="true"> </div>`) : html`<div class="text-xs opacity-75 mt-2">Awaiting data…</div>`}</div>`; };

const renderSvgChart = (w) => {
  const d = w.data || {};
  const points = Array.isArray(d) ? d : (d.points || d.series || d.values || []);
  const labels = Array.isArray(d) ? null : (d.labels||null);
  const vals = points.map(p => typeof p==='number' ? p : (p.value ?? p.y ?? 0));
  // A trend widget with no points used to emit an SVG path of "" + " L320 130 …", which the
  // browser rejects ("Expected moveto path command") and nothing rendered. One point also
  // divided by (n-1)=0 and produced NaN. Both are handled here.
  if (!vals.length) return html`<div class="empty" style="height:130px;display:flex;align-items:center;justify-content:center">No data points yet</div>`;
  const max = Math.max(1, ...vals); const W=320, H=130; const n=vals.length;
  const pts = vals.map((v,i)=>({x:(n>1?(i/(n-1)):0.5)*W, y:H-(v/max)*(H-16)-6}));
  const path = pts.map((p,i)=>(i===0?'M':'L')+p.x.toFixed(1)+' '+p.y.toFixed(1)).join(' ');
  const area = path + ' L'+W+' '+H+' L0 '+H+' Z';
  const gLabels = labels || vals.map((_,i)=>'m'+(i+1));
  return html`<svg viewBox="0 0 ${W} ${H}" class="svgchart" preserveAspectRatio="none">
    <defs><linearGradient id="fillg" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#00d4ff" stop-opacity=".45"/><stop offset="100%" stop-color="#00d4ff" stop-opacity="0"/></linearGradient></defs>
    ${[0.25,0.5,0.75].map(f=>html`<line x1=0 x2=${W} y1=${H*f} y2=${H*f} stroke="rgba(255,255,255,.08)"/>`) }
    <path d=${area} fill="url(#fillg)"/>
    <path d=${path} fill="none" stroke="#fff" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>
    ${pts.map((p,i)=>html`<circle cx=${p.x.toFixed(1)} cy=${p.y.toFixed(1)} r="3" fill="#fff"><title>${gLabels[i]}: ${vals[i]}</title></circle>`)}
  </svg>`;
};

const statCard = (label, value, icon) => html`<div class="card flex items-center gap-4" style="padding:20px;margin-bottom:0"><div class="text-3xl">${icon}</div><div><div class="text-2xl font-bold text-gray-900">${fmtAmt(value)}</div><div class="text-xs text-gray-500 mt-0.5">${label}</div></div></div>`;
// GET /dashboard/stats -- silent on failure (S.stats stays null so the strip HIDES instead of
// rendering a false 0), and it deliberately does NOT set S.loading: a loader that sets S.loading
// synchronously before its first await makes the `&& !S.loading` trigger on the next line dead,
// which is how this loader ended up defined and never called. Triggered by a tried-flag below.

const loadStats = async () => { try { const r = await API.getDashboardStats(); S.stats = (r && r.stats) ? r.stats : null; } catch(e){ S.stats = null; } renderApp(); };

// ===== Workflows =====
