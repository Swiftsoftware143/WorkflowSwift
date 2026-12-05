"use strict";
const BrandMonitorView = () => {
  if (!S.brands && !S.loading) loadBrands();
  const list = S.brands || [];
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Brand Monitor</h1><p class="text-sm text-gray-500 mt-1">Track mentions of your brand</p></div>
        <button class="btn text-sm" onClick=${openBrandModal}>+ New Monitor</button>
      </header>
      ${list.length === 0 ? html`<div class="empty">No brand monitors yet. Press \u201c+ New Monitor\u201d to track your first brand.</div>` : html`
      <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
        ${list.map(b => html`<div class="card" key=${b.id} style="margin-bottom:0"><h3 class="font-semibold text-gray-800">${b.brand_name}</h3>
          <div class="mt-2">${(b.platforms||[]).map(p=>html`<span class="chip">${p}</span>`)}</div>
          ${b.keywords && b.keywords.length ? html`<p class="text-xs text-gray-400 mt-1">${b.keywords.join(', ')}</p>` : ''}
          <p class="text-sm text-gray-500 mt-2">${statusBadge(b.is_active?'active':'paused')}${b.last_scanned_at ? ' · scanned ' + fmtDate(b.last_scanned_at) : ''}</p>
          <div class="mt-3 flex gap-2"><button class="btn-outline text-xs" onClick=${()=>scanBrand(b.id)} disabled=${S.scanning === b.id}>${S.scanning === b.id ? spinner() : 'Scan for mentions'}</button><button class="btn-red text-xs" onClick=${()=>delBrand(b.id)}>Delete</button></div>${(S.mentions && S.mentionsFor === b.id) ? html`<div class="mt-3" style="border-top:1px solid #e2e8f0;padding-top:8px">${(S.mentions||[]).length === 0 ? html`<p class="text-sm" style=${S.mentionsErr ? 'color:var(--warn)' : 'color:var(--muted)'}>${S.mentionsErr || 'No mentions found.'}</p>` : html`${(S.mentions||[]).map(m=>html`<div style="margin-bottom:8px"><p class="text-sm font-semibold text-gray-800">${m.title || '(mention)'}</p><p class="text-xs text-gray-600">${m.snippet || ''}</p><p class="text-xs text-gray-400">${m.platform || ''}${m.sentiment ? ' · ' + m.sentiment : ''}</p></div>`)}`}${S.mentionsSample ? html`<p class="text-xs mt-2" style="color:var(--warn);font-weight:600">sample data — live mention search is not connected yet, so these mentions are illustrative</p>` : ''}</div>` : ''}</div>`)}
      </div>`}
    </div>`;
};

const loadBrands = async () => { if(S.loading)return; S.loading=true; renderApp(); try { S.brands = (await API.get('/brand-monitors')).brand_monitors || []; } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };

const scanBrand = async (id) => { S.scanning = id; S.mentionsErr = ''; renderApp(); try { const r = await API.post('/brand-monitors/search', { brand_monitor_id: id }); S.mentions = r.mentions || []; S.mentionsFor = id; S.mentionsSample = r.sample_data === true; toast(((r.mentions||[]).length) + ' mention(s)'); } catch(e){ // A refusal NAMES its cause: show the whole sentence under the monitor being scanned instead of a toast that fades, and leave nothing that could read as "no mentions found".
    S.mentions = []; S.mentionsFor = id; S.mentionsErr = e.message || String(e); } S.scanning = null; renderApp(); };

const delBrand = async (id) => { if(!confirm('Delete this monitor?'))return; try { await API.del('/brand-monitors/'+id); toast('Monitor deleted'); S.brands=null; loadBrands(); } catch(e){ toast(e.message,'err'); } };

// ===== Competitors (/competitors -> {competitors: [...]}, field=name/website) =====

const openBrandModal = () => { S.formSeeded=false; S.modal='brand'; renderApp(); };

const BrandModal = () => {
  // kanban t_8b4aba31 — create-only modal draft in the SHARED view object (seed ON OPEN via
  // S.formSeeded). The old mid-line declaration was reset by save()'s own renderApp(), so a resubmit
  // after a failure was a silent no-op with NO request issued (the DOM kept the text because no
  // value=${...} binding existed). value=${f.<key>} now makes the shared draft visible.
  const f = viewState('brand_form', { name:'', kw:'' });
  if (!S.formSeeded) { f.name=''; f.kw=''; S.formSeeded = true; }
  const save = async () => { if(!f.name) return toast('A brand name is required.','err'); const keywords = f.kw.split(',').map(s=>s.trim()).filter(Boolean); S.loading=true; renderApp(); try { await API.post('/brand-monitors', { brand_name: f.name, keywords, platforms: ['web','news','social'] }); toast('Brand monitor created'); S.brands=null; closeModal(); } catch(e){ toast(e.message,'err'); } S.loading=false; renderApp(); };
  return html`<${ModalShell} title="New Brand Monitor" onClose=${closeModal}>
    <div class="mb-4"><label class="label">Brand Name</label><input class="input" aria-label="Brand name" value=${f.name} onInput=${e=>f.name=e.target.value} placeholder="Your Company" /></div>
    <div class="mb-4"><label class="label">Keywords (comma separated)</label><input class="input" aria-label="Keywords, comma separated" value=${f.kw} onInput=${e=>f.kw=e.target.value} placeholder="brand, product, keyword" /></div>
    <button class="btn w-full" onClick=${save} disabled=${S.loading}>${S.loading?spinner():'Create Monitor'}</button>
  <//>`; };

MODALS.brand = BrandModal;
