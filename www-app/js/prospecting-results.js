"use strict";
const ProspectingResultsView = () => {
  const res = S.searchResults || [];
  const arr = Array.isArray(res) ? res : (res.items || res.results || []);
  return html`
    <div>
      <header class="flex items-start justify-between mb-5"><div><h1 class="text-xl font-extrabold text-gray-900">Search Results</h1><p class="text-sm text-gray-500 mt-1">${arr.length} businesses found</p></div><button class="btn-outline text-sm" onClick=${()=>setView('prospecting')}>Back</button></header>
      ${arr.length === 0 ? html`<div class="empty">No results yet. Run a search on the Prospecting screen and its matches appear here, ready to enrich.</div>` : html`
      <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
        ${arr.map((b,i) => html`<div class="card" key=${i} style="margin-bottom:0"><h3 class="font-semibold text-gray-800">${b.name || b.business_name || 'Business '+(i+1)}</h3>
          ${b.website ? html`<a class="text-sm text-blue-600" href=${b.website} target="_blank">${b.website}</a>` : ''}
          ${b.address ? html`<p class="text-sm text-gray-500 mt-1">${b.address}</p>` : ''}
          ${b.phone ? html`<p class="text-sm text-gray-500">${b.phone}</p>` : ''}
          ${b.social_links && Object.keys(b.social_links).length ? html`<div class="mt-2">${Object.entries(b.social_links).filter(([k,v])=>v).map(([k,v])=>html`<span class="chip">${k}</span>`)}</div>` : ''}
          <div class="mt-3 flex items-center gap-2">
            <button class="btn-outline text-xs" onClick=${()=>enrichBusiness(b, i)} disabled=${S.enriching === i}>${S.enriching === i ? spinner() : '\u2728 Enrich'}</button>
          </div>
          ${(S.enrich && S.enrich[i]) ? html`<div class="mt-3 text-xs text-gray-600" style="border-top:1px solid #e2e8f0;padding-top:8px">
            <div><b>Industry:</b> ${S.enrich[i].industry || '\u2014'}</div>
            <div><b>Location:</b> ${S.enrich[i].location || '\u2014'}</div>
            <div><b>Size:</b> ${S.enrich[i].estimated_size || '\u2014'}</div>
            ${S.enrich[i].contact_email ? html`<div><b>Email:</b> ${S.enrich[i].contact_email}</div>` : ''}
            ${S.enrich[i].contact_phone ? html`<div><b>Phone:</b> ${S.enrich[i].contact_phone}</div>` : ''}
            ${(S.enrich[i].insights || []).map(x => html`<div>\u2022 ${x}</div>`)}
          </div>` : ''}
        </div>`)}
      </div>`}
    </div>`;
};

// ===== Brand Monitor (/brand-monitors -> {brand_monitors: [...]}) =====
