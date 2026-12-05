"use strict";
const TEAM_PERMS = ['dashboard','workflows','templates','instances','automations','leads','surfaces','prospecting','brand_monitor','competitors','credits','api_keys','tickets'];

const teamRoleLabel = (r) => ({ user:'Owner', admin:'Admin', super_admin:'Super admin', agency_admin:'Agency admin', company_admin:'Admin', team_member:'Team member' })[r] || r || '—';

const permChips = (p) => { const ks = Object.keys(p || {}).filter(k => p[k]); return ks.length ? ks.join(', ') : 'none'; };
// The two roles a workspace can hand out. `user` (owner), `admin`/`agency_admin` (platform) and
// `super_admin` are not tenant-editable — the API refuses them, so the screen does not offer them.

const TEAM_ROLES = ['team_member','company_admin'];

const teamEditable = (r) => TEAM_ROLES.indexOf(r) !== -1;

const teamRoleName = (r) => r === 'company_admin' ? 'Admin' : 'Member';
// Only account admins can manage the team (the API enforces it too). Unknown role -> show the
// controls and let the server answer, so a missing field never locks an owner out.

const teamAmAdmin = () => { const r = (API.user || {}).role; return !r || ['user','company_admin','admin','super_admin','agency_admin'].indexOf(r) !== -1; };

const TeamView = () => {
  if (!S.users && !S.loading) loadUsers();
  const list = S.users || [];
  const fresh = S.invited;
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Team</h1><p class="text-sm text-gray-500 mt-1">Invite people to this account, scope what they can reach, and remove them.</p></div>
        <div class="flex gap-2">
          <button class="btn-outline text-sm" onClick=${loadUsers} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button>
          ${teamAmAdmin() ? html`<button class="btn text-sm" onClick=${()=>{S.formSeeded=false;S.invited=null;S.teamErr=null;S.modal='invite';renderApp();}}>+ Invite Member</button>` : ''}
        </div>
      </header>
      ${fresh ? html`<div class="card" style="border:2px solid #16a34a">
        <h3 class="font-semibold text-gray-800 mb-2">${fresh.name || fresh.email} was invited</h3>
        ${fresh.email_sent
          ? html`<p class="text-sm text-gray-500">An invite email was sent with a temporary password.</p>`
          : html`<p class="text-sm text-gray-500 mb-3">No invite email was sent by the server — share this temporary password with them yourself. They can change it from Profile after signing in.</p>
                 <code style="display:block;word-break:break-all;background:#0f172a;color:#7dd3fc;padding:12px 14px;border-radius:10px;font-size:13px">${fresh.temporary_password}</code>`}
        <div class="mt-3"><button class="btn-outline text-sm" onClick=${()=>{S.invited=null;renderApp();}}>Done</button></div>
      </div>` : ''}
      ${list.length === 0 ? html`<div class="empty">No team members yet.</div>` : html`
      <div class="card" style="padding:0;overflow:auto"><table class="table"><thead><tr><th>Name</th><th>Email</th><th>Role</th><th>Status</th><th>Permissions</th><th></th></tr></thead><tbody>
        ${list.map(u => html`<tr key=${u.id}>
          <td class="font-semibold">${u.name || '—'}</td>
          <td>${u.email || '—'}</td>
          <td>${teamEditable(u.role) && teamAmAdmin() ? html`
            <select class="input" aria-label="Role for this member" style="padding:4px 8px;font-size:13px;width:auto" value=${u.role} disabled=${S.loading} onChange=${e=>setMemberRole(u, e.target.value)}>
              <option value="team_member">Member</option>
              <option value="company_admin">Admin</option>
            </select>` : html`<span>${teamRoleLabel(u.role)}</span>`}</td>
          <td>${statusBadge(u.is_active === false ? 'paused' : 'active')}</td>
          <td style="font-size:12px;color:var(--muted)">${permChips(u.permissions)}</td>
          <td class="text-right whitespace-nowrap">
            ${teamEditable(u.role) ? html`
              <button class="btn-outline text-xs" onClick=${()=>{S.permsTarget=u;S.modalErr=null;S.modal='perms';renderApp();}}>Permissions</button>
              <button class="btn-red text-xs" style="margin-left:6px" onClick=${()=>removeTeamMember(u)}>Remove</button>
            ` : html`<span class="text-xs" style="color:var(--muted)">view only</span>`}
          </td></tr>`)}
      </tbody></table></div>`}
      <p class="text-xs text-gray-500 mt-2">Roles: <strong>Member</strong> can reach only what you tick for them; <strong>Admin</strong> can manage the team too. The account owner and platform roles are view-only here — they cannot be invited, re-roled or removed.</p>
      <p class="text-xs text-gray-500 mt-1">Seats: your plan's user allowance (Free includes 2: you plus one teammate). Inviting past it is refused until you upgrade.</p>
    </div>`;
};

const setMemberRole = async (u, role) => {
  const who = u.name || u.email;
  if (!confirm('Change ' + who + ' to ' + teamRoleName(role) + '?')) { S.users = null; loadUsers(); return; }
  S.loading = true; renderApp();
  try { await API.setUserRole(u.id, role); toast(who + ' is now ' + teamRoleName(role)); }
  catch(e){ toast(e.message,'err'); }
  S.users = null; S.loading = false; loadUsers();
};

const loadUsers = async () => { if(S.loading)return; S.loading=true; renderApp(); try { S.users = (await API.listUsers()).users || []; } catch(e){ toast(e.message,'err'); S.users=[]; } S.loading=false; renderApp(); };

const removeTeamMember = async (u) => {
  if(!confirm('Remove ' + (u.name || u.email) + ' from this account? They lose access immediately.')) return;
  try { await API.removeUser(u.id); toast('Team member removed'); S.users=null; loadUsers(); }
  catch(e){ toast(e.message,'err'); }
};

const InviteModal = () => {
  // kanban t_7e48aeb7 — same class, modal form: the draft lives in the SHARED object and is seeded ON
  // OPEN (the "+ Invite Member" button clears S.formSeeded), so the save's own renderApp() cannot reset
  // it to the literals and a second attempt is not a silent no-op.
  const f = viewState('invite_form', { name: '', email: '', role: 'team_member' });
  if (!S.formSeeded) { f.name=''; f.email=''; f.role='team_member'; S.formSeeded = true; }
  const perms = {};
  const save = async () => {
    if(!f.name || !f.email) return toast('A name and an email address are required.','err');
    S.loading=true; S.modalErr=null; renderApp();
    try {
      const permissions = {}; TEAM_PERMS.forEach(k => { if(perms[k]) permissions[k]=true; });
      const r = await API.inviteUser({ name: f.name, email: f.email, role: f.role, permissions });
      S.invited = r; S.users=null; closeModal(); toast('Team member invited');
    } catch(e){ S.modalErr = e.message || 'Could not invite that person'; toast(S.modalErr,'err'); }
    S.loading=false; renderApp();
  };
  return html`<${ModalShell} title="Invite Team Member" onClose=${closeModal}>
    <div class="mb-4"><label class="label">Name</label><input class="input" aria-label="Member name" value=${f.name} onInput=${e=>f.name=e.target.value} placeholder="Jordan Smith" /></div>
    <div class="mb-4"><label class="label">Email</label><input class="input" aria-label="Member email" value=${f.email} onInput=${e=>f.email=e.target.value} placeholder="jordan@company.com" /></div>
    <div class="mb-4"><label class="label">Role</label>
      <select class="input" aria-label="Role for the invitation" value=${f.role} onChange=${e=>f.role=e.target.value}>
        <option value="team_member">Member — only the permissions you tick below</option>
        <option value="company_admin">Admin — full workspace access, can manage the team</option>
      </select>
      <p class="text-xs text-gray-500 mt-1">Platform roles (super admin, agency admin) cannot be granted from a workspace.</p></div>
    <div class="mb-4"><label class="label">Permissions</label>
      <div style="display:grid;grid-template-columns:1fr 1fr;gap:6px 14px">${TEAM_PERMS.map(k=>html`<label style="font-size:13px;display:flex;gap:8px;align-items:center"><input type="checkbox" onChange=${e=>{perms[k]=e.target.checked;}} />${k.replace(/_/g,' ')}</label>`)}</div></div>
    ${S.modalErr && html`<div style="background:#fef2f2;border:1px solid #fecaca;color:var(--danger);padding:12px;border-radius:10px;font-size:13px;margin-bottom:16px">${S.modalErr}</div>`}
    <button class="btn w-full" onClick=${save} disabled=${S.loading}>${S.loading?spinner():'Send Invite'}</button>
  <//>`;
};

const PermsModal = () => {
  const u = S.permsTarget || {};
  const cur = u.permissions || {};
  const perms = {}; TEAM_PERMS.forEach(k => { perms[k] = !!cur[k]; });
  const save = async () => {
    S.loading=true; S.modalErr=null; renderApp();
    try { await API.setUserPermissions(u.id, perms); toast('Permissions updated'); S.users=null; S.permsTarget=null; closeModal(); loadUsers(); }
    catch(e){ S.modalErr = e.message || 'Could not update permissions'; toast(S.modalErr,'err'); }
    S.loading=false; renderApp();
  };
  return html`<${ModalShell} title=${'Permissions — ' + (u.name || u.email || '')} onClose=${closeModal}>
    <div style="display:grid;grid-template-columns:1fr 1fr;gap:6px 14px" class="mb-4">${TEAM_PERMS.map(k=>html`<label style="font-size:13px;display:flex;gap:8px;align-items:center"><input type="checkbox" checked=${perms[k]} onChange=${e=>{perms[k]=e.target.checked;}} />${k.replace(/_/g,' ')}</label>`)}</div>
    ${S.modalErr && html`<div style="background:#fef2f2;border:1px solid #fecaca;color:var(--danger);padding:12px;border-radius:10px;font-size:13px;margin-bottom:16px">${S.modalErr}</div>`}
    <button class="btn w-full" onClick=${save} disabled=${S.loading}>${S.loading?spinner():'Save Permissions'}</button>
  <//>`;
};

// ===== Profile =====
// The fleet account screen (programme card t_2cb77960, this app's card t_39cea779): Name + Company +
// a Profile picture, the REAL level from /auth/me, and a Change Password block ordered
// NEW -> CONFIRM -> CURRENT-as-verification. The picture is chosen in a plain file input and
// uploaded as RAW bytes; `pendingAvatar` is a module local (not reactive) so choosing a file does
// not re-render the form under the operator's keystrokes.

MODALS.invite = InviteModal;
MODALS.perms = PermsModal;
