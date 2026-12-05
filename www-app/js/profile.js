"use strict";
let pendingAvatar = null;
// The size the SERVER refuses (`image_store::MAX_IMAGE_BYTES` = the 2 MB upload envelope
// minus its 64 KB multipart headroom). Checked here too, so a phone photo over the cap is
// refused in the picker instead of being uploaded in full and then answered 413 — the shared
// backend module states that both consoles refuse the SAME set of files, and this one did not.

const PICTURE_MAX_BYTES = 2031616;

const PICTURE_TOO_BIG = 'That file is too large to upload. The maximum size is 2 MB - please choose a smaller image and try again.';

// What a RECIPIENT sees — mirrors Branding::header_html (src/branding.rs): a centred logo
// (max 56px high / 240px wide, alt = the display name); otherwise the display name in 20px bold
// #111827; then a 3px rule in the effective brand colour; and nothing at all (just the note) when
// neither is set, which is when mail keeps WorkflowSwift's own header. Reads THIS pane's own
// controls and the logo the template already rendered, so it sends nothing and cannot disagree
// with what Save would store.

const wfBrandEffColor = (c) => /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/.test(String(c || '').trim())
  ? String(c).trim() : '#2563eb';

function syncBrandPreview() {
  const wrap = document.getElementById('brand-bp-header');
  const blank = document.getElementById('brand-bp-blank');
  if (!wrap || !blank) return;
  const srcImg = document.getElementById('branding-logo-preview');
  const bpImg = document.getElementById('brand-bp-logo');
  const logo = (srcImg && srcImg.getAttribute('src')) ? srcImg.getAttribute('src') : '';
  const nameEl = document.getElementById('branding-name');
  const colourEl = document.getElementById('branding-color');
  const name = ((nameEl && nameEl.value) || '').trim();
  const colour = wfBrandEffColor(colourEl && colourEl.value);
  const branded = !!(logo || name);
  wrap.style.display = branded ? 'block' : 'none';
  blank.style.display = branded ? 'none' : 'block';
  if (bpImg) {
    if (logo) bpImg.setAttribute('src', logo);
    bpImg.style.display = logo ? 'inline-block' : 'none';
    bpImg.setAttribute('alt', name);
  }
  const nm = document.getElementById('brand-bp-name');
  if (nm) { nm.textContent = name; nm.style.display = (branded && !logo) ? 'block' : 'none'; }
  const rule = document.getElementById('brand-bp-rule');
  if (rule) rule.style.borderTop = '3px solid ' + colour;
}

const ProfileView = () => {
  const u = API.user || {};
  // Drafts live in the SHARED view objects (guard rule 5): the save handlers call renderApp()
  // themselves, so a per-render local would be re-initialised mid-save and the value lost.
  const f = viewState('profile_fields', { name:'', company:'', username:'', uid:null });
  if (f.uid !== (u.id || null)) { f.name = u.name || ''; f.company = u.company || ''; f.username = u.username || ''; f.uid = u.id || null; }
  // /auth/me resolves `username` and PUT /auth/profile accepts it (t_2cb77960) — it is seeded
  // above on sign-in and filled here for a session whose cached user predates the read.
  else if (!f.username && u.username) f.username = u.username;
  const pw = viewState('profile_pw', { next:'', confirm:'', current:'', error:'' });
  // The sign-in ADDRESS CHANGE draft (cron 2026-10-18). Shared view object for the same reason as
  // `pw` above: the submit handler calls renderApp() itself.
  const ec = viewState('profile_email', { next:'', busy:false, msg:'', kind:'' });
  const av = viewState('profile_avatar', { stamp: 0, uploading: false, chosen: '' });
  // Email branding (kanban t_c3cfe7ba): the account's logo + brand name appear at the top of every
  // transactional email. Loaded once per session from the account's own settings document.
  const bd = viewState('profile_branding', { name:'', color:'', logoUrl:'', chosen:null, loaded:false, uploading:false, stamp:0 });
  if (!bd.loaded) {
    bd.loaded = true;
    API.get('/settings/branding').then(v => {
      bd.name = (v && v.brand_name) || ''; bd.color = (v && v.brand_color) || ''; bd.logoUrl = (v && v.logo_url) || '';
      renderApp();
    }).catch(() => {});
  }
  const saveBranding = async () => {
    S.loading = true; renderApp();
    try {
      const v = await API.put('/settings/branding', { brand_name: (bd.name||'').trim(), brand_color: (bd.color||'').trim() });
      bd.name = (v && v.brand_name) || ''; bd.color = (v && v.brand_color) || ''; bd.logoUrl = (v && v.logo_url) || '';
      toast('Branding saved');
    } catch (err) { toast(err.message || 'Could not save branding','err'); }
    S.loading = false; renderApp();
  };
  const uploadBrandLogo = async () => {
    if (!bd.chosen) return toast('Choose a logo first','err');
    if (bd.chosen.size > PICTURE_MAX_BYTES) return toast(PICTURE_TOO_BIG,'err');
    bd.uploading = true; renderApp();
    try {
      const v = await API.uploadBrandingLogo(bd.chosen);
      bd.logoUrl = (v && v.logo_url) || ''; bd.stamp = bd.stamp + 1; bd.chosen = null;
      toast('Logo updated');
    } catch (err) { toast(err.message || 'Could not upload logo','err'); }
    bd.uploading = false; renderApp();
  };
  const removeBrandLogo = async () => {
    S.loading = true; renderApp();
    try { await API.deleteBrandingLogo(); bd.logoUrl = ''; bd.stamp = bd.stamp + 1; toast('Logo removed'); }
    catch (err) { toast(err.message || 'Could not remove logo','err'); }
    S.loading = false; renderApp();
  };

  // "Send me a preview email" (2026-10-24): the app's OWN POST /settings/branding/preview mails a sample of
  // THIS workspace's branded mail to the caller's own address. The request names no recipient, so the
  // route can never be used as a relay, and a reserved test address comes back as
  // {sent:false, detail:"…reserved test address…"} instead of a false "sent" — the sentence under the
  // button is the server's, never invented here.
  const bdPreview = viewState('profile_branding_preview', { busy:false, msg:'', ok:false });
  const sendBrandPreview = async () => {
    bdPreview.busy = true; bdPreview.msg = ''; renderApp();
    try {
      const v = await API.post('/settings/branding/preview');
      bdPreview.ok = !!(v && v.sent);
      bdPreview.msg = (v && v.detail) || (bdPreview.ok ? ('Preview sent to ' + (v && v.to)) : 'No preview was sent.');
    } catch (err) {
      bdPreview.ok = false;
      bdPreview.msg = 'Could not send the preview: ' + (err.message || 'unknown error');
    }
    bdPreview.busy = false; renderApp();
  };

  // "Show the exact email" (cron 2026-10-28, parity with FunnelSwift / IncentiveSwift / ADASwift):
  // the card above DRAWS its sample in this browser, so it can describe a header the mailer never
  // emits. This asks the server to render the account's real `branding_preview` mail -- same
  // template, same merge fields, same branding header as a real send -- and pins the returned
  // bytes into a sandboxed frame. Nothing is mailed, and the recipient is the caller's own row.
  const bdExact = viewState('profile_branding_exact', { busy:false, msg:'', ok:false, subject:'', html:'', shown:false });
  const showExactMail = async () => {
    bdExact.busy = true; bdExact.msg = ''; renderApp();
    try {
      const v = await API.get('/settings/branding/preview-body');
      const esc = (t) => String(t || '').replace(/[&<>]/g, (c) => ({ '&':'&amp;', '<':'&lt;', '>':'&gt;' }[c]));
      bdExact.subject = (v && v.subject) || '';
      bdExact.html = (v && v.html) || ('<pre style="font:13px/1.5 -apple-system,Segoe UI,Roboto,sans-serif;white-space:pre-wrap;padding:16px;color:var(--ink)">' + esc(v && v.text) + '</pre>');
      bdExact.shown = true;
      bdExact.ok = true;
      bdExact.msg = (v && v.logo_is_own)
        ? 'This is the exact mail, with YOUR logo and name at the top of it.'
        : ((v && v.branded)
          ? 'This is the exact mail. Your branding has no logo yet, so the header carries the WorkflowSwift wordmark.'
          : 'This is the exact mail with nothing branded yet — it carries the WorkflowSwift identity.');
    } catch (err) {
      bdExact.ok = false;
      bdExact.msg = 'Could not render the exact email: ' + (err.message || 'unknown error');
    }
    bdExact.busy = false; renderApp();
  };

  // The pane is rebuilt on every render, so the preview is repainted after the DOM exists.
  setTimeout(syncBrandPreview, 0);

  const saveProfile = async () => {
    const name = (f.name || '').trim();
    if (!name) return toast('Enter your name','err');
    S.loading = true; renderApp();
    try {
      await API.updateProfile({ name, username: (f.username || '').trim(), company: (f.company || '').trim() });
      await refreshMe(() => {});   // read the server's truth back (name/company/level)
      toast('Profile saved');
    } catch (err) { toast(err.message || 'Could not save profile','err'); }
    S.loading = false; renderApp();
  };

  const uploadPicture = async () => {
    if (!pendingAvatar) return toast('Choose a picture first','err');
    if (pendingAvatar.size > PICTURE_MAX_BYTES) return toast(PICTURE_TOO_BIG,'err');
    av.uploading = true; renderApp();
    try {
      await API.uploadAvatar(pendingAvatar);
      pendingAvatar = null; av.chosen = '';
      av.stamp = av.stamp + 1;      // cache-buster so the NEW face repaints immediately
      await refreshMe(() => {});    // pick up avatar_url from the server
      toast('Profile picture updated');
    } catch (err) { toast(err.message || 'Could not upload picture','err'); }
    av.uploading = false; renderApp();
  };

  // The REMOVAL twin of uploadPicture. The upload upserts ONE row per user, so before this existed
  // the picture could only ever be REPLACED: an operator who wanted their initials back had no way
  // to ask. The route is an authenticated DELETE on the caller's OWN row, so nothing but the session
  // decides whose picture goes; this screen re-reads /auth/me afterwards because the server derives
  // `avatar_url` from the row EXISTING — clearing the picture locally without the re-read would
  // leave this console and the header avatar showing a picture that no longer resolves.
  const removePicture = async () => {
    if (!(u && u.avatar_url)) return toast('There is no picture to remove','err');
    if (!window.confirm('Remove your profile picture?')) return;
    S.loading = true; renderApp();
    try {
      await API.deleteAvatar();
      av.stamp = av.stamp + 1;
      await refreshMe(() => {});    // the server's truth: avatar_url is null once the row is gone
      toast('Profile picture removed');
    } catch (err) { toast(err.message || 'Could not remove picture','err'); }
    S.loading = false; renderApp();
  };

  const changePw = async (e) => {
    e.preventDefault();
    if (!pw.next || !pw.current) return toast('Enter your new password and your current one','err');
    if (pw.next.length < 8) return toast('New password must be at least 8 characters','err');
    if (pw.next !== pw.confirm) return toast('The two new passwords do not match','err');
    S.loading = true; pw.error = ''; renderApp();
    try {
      const v = await API.changePassword(pw.current, pw.next);
      pw.current = ''; pw.next = ''; pw.confirm = ''; pw.error = '';
      // The server moved the account's session line, so the bearer this tab was holding is refused
      // from the next request on — and it answers a FRESH token for this tab (measured live
      // 2026-11-16: PUT /api/v1/auth/password -> 200 {token}, the old bearer 401, the new one 200).
      // Ignoring that token toasted "Password updated" and then signed the customer out of every
      // panel behind it: the exact trap the 2026-11-06 server-side re-mint was written to close, and
      // the same adoption `signOutOthers` below already does. Adopt it, then re-read /auth/me so
      // "this one stays signed in" is measured rather than hoped.
      if (!v || !v.token) {
        toast('Password updated. This tab\'s session ended — sign in again with the new password');
      } else {
        API.setAuth(v.token, API.user);
        await refreshMe(() => {});
        toast('Password updated. Other devices are signed out; this one stays signed in');
      }
    } catch (err) {
      // A field refusal stays BESIDE the box and the page stays as it is: the session was never
      // touched, so signing the customer out over a typo is the one thing this must not do.
      if (err && err.field) { pw.error = err.message; }
      else { toast(err.message || 'Could not update password','err'); }
    }
    S.loading = false; renderApp();
  };

  // End every OTHER signed-in device (cron 2026-11-01). Sessions are bearer tokens, so a phone
  // that was sold or lost stays signed in until the account's session line moves. This button
  // moves it; the server answers a fresh token for THIS tab, which is adopted here — the caller's
  // own old token dies with the others, so skipping the adoption would sign the customer out of
  // the page they are looking at.
  const dv = viewState('profile_devices', { busy:false, msg:'', ok:false });
  const signOutOthers = async () => {
    dv.busy = true; dv.msg = ''; renderApp();
    try {
      const v = await API.logoutAll();
      if (v && v.token) API.setAuth(v.token, API.user);
      dv.ok = true;
      dv.msg = (v && v.message) || 'Every other device has been signed out.';
    } catch (err) {
      dv.ok = false;
      dv.msg = err.message || 'Could not sign the other devices out';
    }
    dv.busy = false; renderApp();
  };

  // Download my data (2026-11-15) — the customer's OWN copy of what this workspace holds,
  // served by GET /api/v1/account/export. Fetched directly rather than through API.get()
  // because the route answers a DOCUMENT (a JSON file) the browser should SAVE, not a value
  // this page renders. Every refusal is printed in this card, in the server's own words.
  const dl = viewState('profile_data_export', { busy:false, msg:'', ok:false });
  const downloadMyData = async () => {
    dl.busy = true; dl.msg = ''; renderApp();
    try {
      const t = sessionStorage.getItem('wf_token');
      const r = await fetch('/api/v1/account/export', { headers: t ? { 'Authorization': 'Bearer ' + t } : {} });
      if (!r.ok) {
        let s = 'Could not build your copy (error ' + r.status + ').';
        try { const j = await r.json(); if (j && (j.message || j.error)) s = j.message || j.error; } catch (e) { /* not JSON */ }
        throw new Error(s);
      }
      const bl = await r.blob();
      const a = document.createElement('a');
      a.href = URL.createObjectURL(bl);
      a.download = 'workflowswift-account-' + new Date().toISOString().slice(0, 10) + '.json';
      document.body.appendChild(a);
      a.click();
      setTimeout(() => { try { URL.revokeObjectURL(a.href); } catch (e) { /* already revoked */ } a.remove(); }, 1500);
      dl.ok = true; dl.msg = 'Your copy has been downloaded.';
    } catch (err) {
      dl.ok = false; dl.msg = err.message || 'Could not build your copy.';
    }
    dl.busy = false; renderApp();
  };

  // Close my account (2026-11-13, migration 113) — the customer's own exit door. The first button
  // only REVEALS the form; the second posts the bearer, the password and the typed word CLOSE.
  // Every rule is the SERVER's (the word, the password, an operator account cannot close itself),
  // and each refusal is printed inside the card rather than softened. Posted with fetch, not
  // API.send, for the same reason the other exit controls are: the shared error handler treats a
  // 401/403 as an expired session and clears the token, so a refusal would look like a logout.
  const ca = viewState('profile_close', { armed:false, busy:false, msg:'', ok:false, pw:'', word:'' });
  const closeAccount = async () => {
    if (!ca.pw) { ca.ok = false; ca.msg = 'Enter your password.'; renderApp(); return; }
    if (String(ca.word || '').trim().toUpperCase() !== 'CLOSE') { ca.ok = false; ca.msg = 'Type CLOSE in the box to confirm.'; renderApp(); return; }
    if (!window.confirm('Close this account? You will be signed out and will not be able to sign in again.')) return;
    ca.busy = true; ca.msg = ''; ca.ok = false; window.__dzDone = true; renderApp();
    try {
      const r = await fetch('/api/v1/auth/close-account', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'Authorization': 'Bearer ' + API.token },
        body: JSON.stringify({ password: ca.pw, confirm: String(ca.word || '').trim() })
      });
      const t = await r.text(); let d = null; try { d = JSON.parse(t); } catch (_) {}
      if (!r.ok) throw new Error((d && (d.message || d.error)) || ('Request failed (' + r.status + ')'));
      ca.busy = false; ca.ok = true;
      ca.msg = (d && d.message) || 'Your account is closed.';
      ca.pw = ''; ca.word = ''; ca.armed = false;
      renderApp();
      // The server has already moved the session line, so this tab's bearer is dead: drop it here
      // rather than let the next call bounce the customer with an "expired" message.
      API.logout();
      setTimeout(() => { window.location.reload(); }, 1600);
      return;
    } catch (err) {
      window.__dzDone = false;
      ca.ok = false;
      ca.msg = err.message || 'Could not close the account.';
    }
    ca.busy = false; renderApp();
  };

  // Delete account and data (2026-11-24, migration 134) — the customer's own IRREVERSIBLE erasure.
  // The typed word and the password are re-checked by the SERVER; the browser only checks presence,
  // so a bare API call cannot skip either. Posted with fetch, not API.send, because API.send's
  // shared 401 arm ends the session — and a successful erase destroys the user row, so the 401 that
  // follows must not bounce the customer off the landing. `window.__dzDone` is set BEFORE the fetch
  // and kept on success; the shared 401 arm (sessionEnded) stays quiet while it is set, and the
  // landing clears the token WITHOUT a <meta http-equiv=refresh> (which cannot be cancelled).
  const dz = viewState('profile_danger', { armed:false, busy:false, msg:'', ok:false, pw:'', word:'' });
  const eraseAccount = async () => {
    if (!dz.pw) { dz.ok = false; dz.msg = 'Enter your password.'; renderApp(); return; }
    if (String(dz.word || '').trim().toUpperCase() !== 'DELETE') { dz.ok = false; dz.msg = 'Type DELETE in the box to confirm.'; renderApp(); return; }
    dz.busy = true; dz.msg = ''; dz.ok = false; window.__dzDone = true; renderApp();
    try {
      const r = await fetch('/api/v1/auth/erase-data', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'Authorization': 'Bearer ' + API.token },
        body: JSON.stringify({ password: dz.pw, confirm: String(dz.word || '').trim() })
      });
      const t = await r.text(); let d = null; try { d = JSON.parse(t); } catch (_) {}
      if (!r.ok) throw new Error((d && (d.message || d.error)) || ('Request failed (' + r.status + ')'));
      dz.busy = false; dz.ok = true;
      // The user row is gone, so this session is dead. Clear the token WITHOUT a redirect or a
      // <meta http-equiv=refresh> (it cannot be cancelled), and state what happened on a plain
      // landing. `window.__dzDone` stays set so no straggler 401 can bounce the landing.
      API.logout();
      S.sessionEnded = false;
      S.dzDone = 'Your account and its data were deleted on ' + new Date().toLocaleString() + '. Billing documents kept for tax were retained. You cannot sign in with this address again.';
      S.view = 'login'; S.showRegister = false; S.error = null;
      renderApp();
      return;
    } catch (err) {
      window.__dzDone = false;   // a real refusal still signs the session out normally
      dz.ok = false;
      dz.msg = err.message || 'Could not delete the account.';
    }
    dz.busy = false; renderApp();
  };

  // Ask for a NEW sign-in address (cron 2026-10-18). Nothing on `users` moves here: the server
  // writes a pending `email_changes` row and mails the confirmation link to the NEW mailbox, so the
  // sentence this paints is the honest one — "check that inbox", never "your email is now X".
  const askEmailChange = async (e) => {
    e.preventDefault();
    const next = (ec.next || '').trim();
    ec.msg = ''; ec.kind = '';
    if (!next) { ec.kind = 'err'; ec.msg = 'Enter the new sign-in address.'; renderApp(); return; }
    if (next.toLowerCase() === String(u.email || '').toLowerCase()) {
      ec.kind = 'err'; ec.msg = 'That is already your sign-in address.'; renderApp(); return;
    }
    ec.busy = true; renderApp();
    try {
      const r = await API.requestEmailChange(next);
      ec.next = '';
      ec.kind = r && r.delivered ? 'ok' : 'info';
      ec.msg = (r && r.message) || 'Check the new address for a confirmation link.';
    } catch (err) {
      ec.kind = 'err';
      ec.msg = err.message || 'Could not start the address change.';
    }
    ec.busy = false; renderApp();
  };

  return html`
    <div style="padding-bottom:96px">
      <header class="mb-5"><h1 class="text-xl font-extrabold text-gray-900">Profile</h1><p class="text-sm text-gray-500 mt-1">Your account details and sign-in for this workspace.</p></header>

      <div class="card">
        <h2 class="text-base font-bold text-gray-900 mb-3">Profile picture</h2>
        <div class="flex items-center gap-4 flex-wrap">
          <${Avatar} u=${u} size=${72} stamp=${av.stamp} id="profile-picture-preview" />
          <div>
            <input id="profile-picture-input" type="file" aria-label="Profile picture to upload" accept="image/png,image/jpeg,image/gif,image/webp"
              onChange=${e=>{ const f = (e.target.files && e.target.files[0]) || null; if (f && f.size > PICTURE_MAX_BYTES) { pendingAvatar = null; av.chosen = ''; toast(PICTURE_TOO_BIG,'err'); renderApp(); return; } pendingAvatar = f; av.chosen = f ? f.name : ''; renderApp(); }} />
            <div class="text-xs text-gray-500 mt-1">PNG, JPEG, GIF or WebP — up to 2 MB.${av.chosen ? (' Selected: ' + av.chosen) : ''}</div>
            <button class="btn text-sm mt-2" id="profile-picture-save" onClick=${uploadPicture} disabled=${av.uploading || S.loading}>${av.uploading ? 'Uploading…' : 'Upload picture'}</button>
            ${(u && u.avatar_url) ? html`<button class="btn-outline text-sm mt-2 ml-2" id="profile-picture-remove" onClick=${removePicture} disabled=${S.loading}>Remove picture</button>` : ''}
            ${(u && u.avatar_url) ? '' : html`<div class="text-xs text-gray-400 mt-2" id="profile-picture-empty">No picture yet — your initials are shown instead.</div>`}
          </div>
        </div>
      </div>

      <div class="card">
        <h2 class="text-base font-bold text-gray-900 mb-3">Account details</h2>
        <div class="space-y-4">
          <div><label class="label">Email</label><div class="font-semibold">${u.email || '—'}</div></div>
          <div><label class="label">Level</label><div>${planLabel(u) ? html`<span class="badge b-blue" id="profile-level">${planLabel(u)}</span>` : html`<span class="text-sm" style="color:var(--muted)" id="profile-level">\u2014</span>`}</div></div>
          <div><label class="label">Name</label><input class="input" aria-label="Your name" id="profile-name" value=${f.name} onInput=${e=>f.name=e.target.value} placeholder="Your name" /></div>
          <div><label class="label">Company</label><input class="input" aria-label="Your company" id="profile-company" value=${f.company} onInput=${e=>f.company=e.target.value} placeholder="Your company" /></div>
          <div><label class="label">Username</label><input class="input" id="profile-username" value=${f.username} onInput=${e=>f.username=e.target.value} placeholder="Optional" /><p class="text-xs text-gray-500 mt-1">Optional. Clear it and save to remove it.</p></div>
          <button class="btn text-sm" id="profile-save" onClick=${saveProfile} disabled=${S.loading}>Save changes</button>
        </div>
      </div>

      <div class="card">
        <h2 class="text-base font-bold text-gray-900 mb-1">Sign-in email</h2>
        <p class="text-sm text-gray-500 mb-4">This is the address you sign in with and the one we send workspace mail to. Changing it needs a confirmation from the new mailbox &mdash; your current address keeps working until you confirm, so a typo here cannot lock you out.</p>
        <form onSubmit=${askEmailChange} class="space-y-3">
          <div><label class="label">Current sign-in address</label><div class="font-semibold" id="email-current">${u.email || '&mdash;'}</div></div>
          <div><label class="label">New sign-in address</label><input class="input" id="email-new" type="email" autocomplete="email" value=${ec.next} onInput=${e=>{ec.next=e.target.value; if(ec.msg){ec.msg='';ec.kind='';}}} placeholder="you@yourcompany.com" /></div>
          <div class="text-xs text-gray-500">We email a confirmation link to the new address. It expires in 2 hours and works once.</div>
          ${ec.msg ? html`<div id="email-change-msg" role="status" style=${'padding:10px 12px;border-radius:10px;font-size:13px;' + (ec.kind === 'err' ? 'background:#fef2f2;border:1px solid #fecaca;color:var(--danger)' : (ec.kind === 'ok' ? 'background:#ecfdf5;border:1px solid #a7f3d0;color:var(--ok)' : 'background:var(--accent-soft);border:1px solid #bfdbfe;color:#1e40af'))}>${ec.msg}</div>` : ''}
          <button class="btn text-sm" id="email-change-send" disabled=${ec.busy || S.loading}>${ec.busy ? 'Sending…' : 'Send confirmation link'}</button>
        </form>
      </div>

      <div class="card">
        <h2 class="text-base font-bold text-gray-900 mb-1">Email branding</h2>
        <p class="text-sm text-gray-500 mb-4">Your logo and brand name appear at the top of every email this workspace sends.</p>
        <div class="flex items-center gap-4 flex-wrap mb-4">
          <div>
            ${bd.logoUrl
              ? html`<img id="branding-logo-preview" src=${bd.logoUrl + (bd.logoUrl.indexOf('?') >= 0 ? '&' : '?') + 'cb=' + bd.stamp} alt=${bd.name || 'Brand logo'} style="max-height:56px;max-width:220px;border:1px solid var(--line);border-radius:6px;padding:4px;background:var(--surface-2)" />`
              : html`<div class="text-xs text-gray-400" id="branding-logo-empty">No logo yet</div>`}
          </div>
          <div>
            <input id="branding-logo-input" type="file" aria-label="Email logo image to upload" accept="image/png,image/jpeg,image/gif,image/webp"
              onChange=${e=>{ const f = (e.target.files && e.target.files[0]) || null; if (f && f.size > PICTURE_MAX_BYTES) { bd.chosen = null; toast(PICTURE_TOO_BIG,'err'); renderApp(); return; } bd.chosen = f; renderApp(); }} />
            <div class="text-xs text-gray-500 mt-1">PNG, JPEG, GIF or WebP — up to 2 MB.${bd.chosen ? (' Selected: ' + bd.chosen.name) : ''}</div>
            <button class="btn text-sm mt-2" id="branding-logo-save" onClick=${uploadBrandLogo} disabled=${bd.uploading || S.loading}>${bd.uploading ? 'Uploading…' : 'Upload logo'}</button>
            ${bd.logoUrl ? html`<button class="btn-outline text-sm mt-2 ml-2" id="branding-logo-remove" onClick=${removeBrandLogo} disabled=${S.loading}>Remove</button>` : ''}
          </div>
        </div>
        <div class="space-y-4">
          <div><label class="label">Brand display name</label><input class="input" aria-label="Brand display name" id="branding-name" value=${bd.name} onInput=${e=>{ bd.name=e.target.value; syncBrandPreview(); }} placeholder="e.g. Giraudy Capital" /></div>
          <div><label class="label">Brand colour</label><input class="input" aria-label="Brand colour" id="branding-color" value=${bd.color} onInput=${e=>{ bd.color=e.target.value; syncBrandPreview(); }} placeholder="#2563eb" /></div>
          <button class="btn text-sm" id="branding-save" onClick=${saveBranding} disabled=${S.loading}>Save branding</button>
        </div>
        <div style="margin-top:16px;padding-top:14px;border-top:1px solid #e5e7eb">
          <div class="text-xs text-gray-500 mb-2">Preview &mdash; the header every email from this workspace opens with</div>
          <div style="border:1px solid var(--line);border-radius:8px;padding:16px 14px 12px;background:var(--surface-2)">
            <div id="brand-bp-header" style=${(bd.logoUrl || bd.name) ? 'display:block' : 'display:none'}>
              <div style="text-align:center;margin:0 0 8px">
                ${bd.logoUrl
                  ? html`<img id="brand-bp-logo" src=${bd.logoUrl + (bd.logoUrl.indexOf('?') >= 0 ? '&' : '?') + 'cb=' + bd.stamp} alt=${bd.name || ''} style="max-height:56px;max-width:240px;display:inline-block" />`
                  : html`<img id="brand-bp-logo" alt=${bd.name || ''} style="max-height:56px;max-width:240px;display:none" />`}
                <div id="brand-bp-name" style="font:700 20px/1.3 -apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:var(--ink)">${bd.name || ''}</div>
              </div>
              <div id="brand-bp-rule" style="border-top:3px solid #2563eb;margin:0 0 14px"></div>
            </div>
            <div id="brand-bp-blank" class="text-xs text-gray-500" style=${(bd.logoUrl || bd.name) ? 'display:none' : 'display:block'}>Nothing is set yet, so mail keeps WorkflowSwift's own header.</div>
            <div style="font-size:13.5px;color:var(--ink);line-height:1.5">Hi Alex &mdash; this is a sample of the message body. Only the header above comes from your branding.</div>
          </div>
          <div style="margin-top:14px;padding-top:14px;border-top:1px solid #e5e7eb">
            <div class="text-xs text-gray-500 mb-2">See it in your own inbox</div>
            <p class="text-xs text-gray-500" style="margin:0 0 8px">This box shows the header inside this page. The button mails the same sample to your own address &mdash; save your branding first, or the preview carries the default WorkflowSwift header.</p>
            <button class="btn text-sm" id="branding-preview-send" onClick=${sendBrandPreview} disabled=${bdPreview.busy || S.loading}>${bdPreview.busy ? 'Sending…' : 'Send me a preview email'}</button>
            ${bdPreview.msg ? html`<p id="branding-preview-msg" class="text-xs" style=${'margin:8px 0 0;color:' + (bdPreview.ok ? 'var(--ok)' : 'var(--danger)')}>${bdPreview.msg}</p>` : ''}
          </div>
          <div style="margin-top:14px;padding-top:14px;border-top:1px solid #e5e7eb">
            <div class="text-xs text-gray-500 mb-2">The exact email — rendered by our server, not drawn here</div>
            <p class="text-xs text-gray-500" style="margin:0 0 8px">Shows the real message this workspace sends: your header, the merge fields filled in, the exact wording. Nothing is emailed. Save your branding first so the preview carries it.</p>
            <button class="btn-outline text-sm" id="branding-exact-show" onClick=${showExactMail} disabled=${bdExact.busy || S.loading}>${bdExact.busy ? 'Rendering…' : (bdExact.shown ? 'Show it again' : 'Show the exact email')}</button>
            ${bdExact.msg ? html`<p id="branding-exact-msg" class="text-xs" style=${'margin:8px 0 0;color:' + (bdExact.ok ? 'var(--ok)' : 'var(--danger)')}>${bdExact.msg}</p>` : ''}
            ${bdExact.shown ? html`<div id="branding-exact-box" style="margin-top:10px;border:1px solid var(--line);border-radius:8px;overflow:hidden;background:var(--surface-2)">
              <div style="padding:10px 12px;border-bottom:1px solid #e5e7eb;background:var(--surface-ref);font-size:12px;color:var(--ink)"><strong>Subject:</strong> ${bdExact.subject || '(no subject)'}</div>
              <iframe id="branding-exact-frame" title="The exact email this workspace sends" sandbox="" srcdoc=${bdExact.html} style="width:100%;height:480px;border:0;display:block;background:var(--surface-2)"></iframe>
            </div>` : ''}
          </div>
        </div>
      </div>

      <div class="card">
        <h2 class="text-base font-bold text-gray-900 mb-1">Change password</h2>
        <p class="text-sm text-gray-500 mb-4">We emailed you a password when you signed up. Replace it here with one of your own.</p>
        <form onSubmit=${changePw} class="space-y-3">
          <div><label class="label" for="pw-new">New password</label><input type="password" class="input" id="pw-new" autocomplete="new-password" value=${pw.next} onInput=${e=>pw.next=e.target.value} /></div>
          <div><label class="label" for="pw-confirm">Confirm new password</label><input type="password" class="input" id="pw-confirm" autocomplete="new-password" value=${pw.confirm} onInput=${e=>pw.confirm=e.target.value} /></div>
          <div><label class="label" for="pw-current">Current password</label><input type="password" class="input" id="pw-current" autocomplete="current-password" value=${pw.current} onInput=${e=>{pw.current=e.target.value; if (pw.error) pw.error='';}} /><div class="text-xs text-gray-500 mt-1">For your security, confirm the password you signed in with.</div></div>
          ${pw.error ? html`<div id="pw-error" role="alert" style="background:#fef2f2;border:1px solid #fecaca;color:var(--danger);padding:10px 12px;border-radius:10px;font-size:13px">${pw.error}</div>` : ''}
          <button class="btn text-sm" id="pw-save" disabled=${S.loading}>${S.loading?spinner():'Update password'}</button>
        </form>
      </div>

      <div class="card">
        <h2 class="text-base font-bold text-gray-900 mb-1">Signed-in devices</h2>
        <p class="text-sm text-gray-500 mb-4">If you are still signed in somewhere you no longer control — an old phone, a shared laptop — this ends every other session on your account. This browser stays signed in, so you do not have to find your password again.</p>
        <button class="btn text-sm" id="profile-signout-others" onClick=${signOutOthers} disabled=${dv.busy || S.loading}>${dv.busy ? 'Signing the other devices out…' : 'Sign out of every other device'}</button>
        ${dv.msg ? html`<div id="profile-devices-msg" role="status" style=${'margin-top:10px;padding:10px 12px;border-radius:10px;font-size:13px;' + (dv.ok ? 'background:#ecfdf5;border:1px solid #a7f3d0;color:var(--ok)' : 'background:#fef2f2;border:1px solid #fecaca;color:var(--danger)')}>${dv.msg}</div>` : ''}
      </div>


      <div class="card" id="profile-data-card">
        <h2 class="text-base font-bold text-gray-900 mb-1">📦 Your data</h2>
        <p class="text-sm text-gray-500 mb-4">Download everything this workspace holds &mdash; workflows, leads, clients, tags, automations, invoices, brand monitors, prospecting lists, teammates and API-key names &mdash; as one JSON file. Passwords, API-key secrets and provider credentials are never included.</p>
        <button class="btn-outline text-sm" id="profile-data-download" onClick=${downloadMyData} disabled=${dl.busy || S.loading}>${dl.busy ? 'Preparing your copy…' : 'Download a copy of my data'}</button>
        ${dl.msg ? html`<div id="profile-data-msg" role="status" aria-live="polite" style=${'margin-top:10px;padding:10px 12px;border-radius:10px;font-size:13px;' + (dl.ok ? 'background:#ecfdf5;border:1px solid #a7f3d0;color:var(--ok)' : 'background:#fef2f2;border:1px solid #fecaca;color:var(--danger)')}>${dl.msg}</div>` : ''}
      </div>

      <div class="card" id="profile-danger-zone" style="border:1.5px solid #dc2626;background:rgba(220,38,38,.05)">
        <h2 class="text-base font-bold mb-1" style="color:#dc2626;display:flex;align-items:center;gap:8px"><span aria-hidden="true">⚠️</span> Danger zone</h2>
        <p class="text-sm text-gray-500 mb-4">These actions affect this whole account and everyone who signs in to it. Read each one before you press it.</p>

        ${(!ca.armed && !dz.armed) ? html`
        <div class="flex gap-2 flex-wrap">
          <button class="btn-outline text-sm" id="danger-cancel-plan" onClick=${()=>{ ca.armed=true; dz.armed=false; ca.msg=''; ca.ok=false; renderApp(); }} disabled=${ca.busy || dz.busy || S.loading}>Cancel plan</button>
          <button class="btn text-sm" id="danger-erase" style="background:#dc2626;color:#fff;border-color:#dc2626" onClick=${()=>{ dz.armed=true; ca.armed=false; dz.msg=''; dz.ok=false; renderApp(); }} disabled=${ca.busy || dz.busy || S.loading}>Delete account and data</button>
        </div>
        <p class="text-xs text-gray-500 mt-3"><strong>Cancel plan</strong> ends your sign-in, every API key and billing, and keeps your data on record so support can restore you. <strong>Delete account and data</strong> destroys the workspace and its data and cannot be undone.</p>
        ` : ''}

        ${ca.armed ? html`
        <div class="space-y-3">
          <p class="text-sm text-gray-600">This ends your sign-in, every API key on the account and billing. <strong>Your data is kept</strong> — workflows, runs and history stay on record, so support can help if you close it by mistake.</p>
          <div><label class="label" for="profile-close-password">Your password (proves it is you)</label><input type="password" class="input" id="profile-close-password" autocomplete="current-password" value=${ca.pw} onInput=${e=>{ca.pw=e.target.value; if (ca.msg) { ca.msg=''; ca.ok=false; }}} /></div>
          <div><label class="label" for="profile-close-word">Type CLOSE to confirm</label><input type="text" class="input" id="profile-close-word" autocomplete="off" placeholder="CLOSE" value=${ca.word} onInput=${e=>{ca.word=e.target.value; if (ca.msg) { ca.msg=''; ca.ok=false; }}} /></div>
          <div class="flex gap-2 flex-wrap">
            <button class="btn-outline text-sm" id="profile-close-do" onClick=${closeAccount} disabled=${ca.busy || S.loading}>${ca.busy ? 'Cancelling plan…' : 'Cancel plan'}</button>
            <button class="btn-outline text-sm" id="profile-close-cancel" onClick=${()=>{ ca.armed=false; ca.pw=''; ca.word=''; ca.msg=''; ca.ok=false; renderApp(); }} disabled=${ca.busy}>Never mind</button>
          </div>
        </div>` : ''}

        ${dz.armed ? html`
        <div class="space-y-3">
          <p class="text-sm text-gray-600">This permanently deletes this workspace and everything in it. <strong>It cannot be undone</strong> and there is no restore.</p>
          <p class="text-sm text-gray-600"><strong>Deleted:</strong> the workspace, every person who signs in to it, contacts, workflows and their run history, sessions, API keys and uploads.</p>
          <p class="text-sm text-gray-600"><strong>Kept:</strong> only the billing documents we must keep for tax (your invoices). They are detached from your account; nothing else survives.</p>
          <div><label class="label" for="danger-password">Your password (proves it is you)</label><input type="password" class="input" id="danger-password" autocomplete="current-password" value=${dz.pw} onInput=${e=>{dz.pw=e.target.value; if (dz.msg) { dz.msg=''; dz.ok=false; }}} /></div>
          <div><label class="label" for="danger-word">Type DELETE to confirm</label><input type="text" class="input" id="danger-word" autocomplete="off" placeholder="DELETE" value=${dz.word} onInput=${e=>{dz.word=e.target.value; if (dz.msg) { dz.msg=''; dz.ok=false; }}} /></div>
          <div class="flex gap-2 flex-wrap">
            <button class="btn text-sm" id="danger-delete" style="background:#dc2626;color:#fff;border-color:#dc2626" onClick=${eraseAccount} disabled=${dz.busy || S.loading || !(dz.pw && String(dz.word || '').trim().toUpperCase() === 'DELETE')}>${dz.busy ? 'Deleting…' : 'Delete permanently'}</button>
            <button class="btn-outline text-sm" id="danger-cancel" onClick=${()=>{ dz.armed=false; dz.pw=''; dz.word=''; dz.msg=''; dz.ok=false; renderApp(); }} disabled=${dz.busy}>Cancel</button>
          </div>
        </div>` : ''}

        ${ca.msg ? html`<div id="profile-close-msg" role="status" aria-live="polite" style=${'margin-top:10px;padding:10px 12px;border-radius:10px;font-size:13px;' + (ca.ok ? 'background:#ecfdf5;border:1px solid #a7f3d0;color:var(--ok)' : 'background:#fef2f2;border:1px solid #fecaca;color:var(--danger)')}>${ca.msg}</div>` : ''}
        ${dz.msg ? html`<div id="danger-msg" role="status" aria-live="polite" style=${'margin-top:10px;padding:10px 12px;border-radius:10px;font-size:13px;' + (dz.ok ? 'background:#ecfdf5;border:1px solid #a7f3d0;color:var(--ok)' : 'background:#fef2f2;border:1px solid #fecaca;color:var(--danger)')}>${dz.msg}</div>` : ''}
      </div>

      <div class="card flex gap-2">
        <button class="btn-outline text-sm" onClick=${()=>{API.logout(); window.location.reload();}}>Sign Out</button>
      </div>
    </div>`;
};

// ===== Modal forms =====
