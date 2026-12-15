"use strict";
// ── Assistant — the customer agent's shipped skill library (kanban t_7d8b9511) ─────────────────
// GET /agent/skills answers the shipped, read-only, versioned skill library every account's
// assistant holds (name + description of each capability). The endpoint had no screen anywhere in
// the customer console: a customer could not see what their assistant can do. This view is that
// list, read fresh each visit. It is the SAME library for every account — it carries no tenant
// data by design, so nothing here can leak another workspace's rows.
Object.assign(S, { assistantSkills: null, assistantSkillsTried: false, assistantLoading: false, assistantErr: '', assistantVersion: null });

const AssistantView = () => {
  if (!S.assistantSkillsTried && !S.assistantLoading) loadSkills();
  const skills = S.assistantSkills || [];
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div>
          <h1 class="text-xl font-extrabold text-gray-900">Assistant</h1>
          <p class="text-sm text-gray-500 mt-1">What your assistant can do. Each skill below is a capability it holds — the same library for every account, shown here so you can see the range before you build.</p>
        </div>
        <button class="btn-outline text-sm" onClick=${loadSkills} disabled=${S.assistantLoading}>${S.assistantLoading?spinner():'Refresh'}</button>
      </header>
      ${S.assistantErr ? html`<div class="alert alert-error mb-4" role="alert">${S.assistantErr}</div>` : null}
      ${S.assistantLoading && !skills.length ? html`<div class="empty">${spinner()} Loading the skill library…</div>`
        : skills.length === 0 ? html`<div class="empty">The skill library is empty right now. Check back shortly.</div>`
        : html`
          ${S.assistantVersion ? html`<p class="text-xs text-gray-400 mb-4">Library version ${S.assistantVersion} · ${skills.length} skill${skills.length===1?'':'s'}</p>` : null}
          <ul class="grid grid-cols-1 md:grid-cols-2 gap-4" role="list" style="list-style:none;padding:0;margin:0">
            ${skills.map(s => skillCard(s))}
          </ul>`}
    </div>`;
};

const skillCard = (s) => html`
  <li class="card" role="listitem">
    <header class="flex items-start justify-between gap-3 mb-2">
      <h2 class="font-bold text-gray-900">${s.name || s.key}</h2>
      ${s.version ? html`<span class="badge b-blue">v${s.version}</span>` : null}
    </header>
    ${s.key ? html`<p class="text-xs text-gray-400 font-mono mb-2">${s.key}</p>` : null}
    <p class="text-sm text-gray-600">${s.description || '—'}</p>
  </li>`;

const loadSkills = async () => {
  if (S.assistantLoading) return;
  S.assistantLoading = true; renderApp();
  try {
    const d = await API.get('/agent/skills');
    S.assistantSkills = (d && d.skills) || [];
    S.assistantVersion = d && d.library_version;
    S.assistantErr = '';
  } catch(e) { S.assistantErr = e.message; S.assistantSkills = []; }
  S.assistantSkillsTried = true; S.assistantLoading = false;
  renderApp();
};
