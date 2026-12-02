"use strict";
const ROLE_LABELS={owner:'Owner',admin:'Admin',super_admin:'Super admin',agency_admin:'Agency admin',
  client_admin:'Client admin',company_admin:'Company admin',team_member:'Team member',
  member:'Member',user:'Owner',viewer:'Viewer'};
// Unknown values are shown as-is (honest, never an invented role); a missing one is an em-dash.

const roleLabel=r=>{const s=String(r==null?'':r).trim();if(!s)return '—';return ROLE_LABELS[s.toLowerCase()]||s};

function renderProfile(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-4">My Profile</h2><div id="pdata"><p class="text-gray-400">Loading...</p></div></div>';
  const host=c.querySelector('#pdata');
  api('/auth/me').then(d=>{
    if(!d){host.innerHTML='<p class="text-red-400">Could not load your profile: '+escHtml(LAST_ERR||'request failed')+'</p>';return}
    const me=(d&&d.user)||d||{};
    host.innerHTML='';
    const wrap=h('div',{className:'grid grid-cols-2 gap-6'});
    const left=h('div',{}),right=h('div',{});
    wrap.appendChild(left);wrap.appendChild(right);host.appendChild(wrap);

    // ── picture + name + company (the editable half) ──
    left.appendChild(h('label',{className:'text-xs text-gray-500'},'Profile picture'));
    const picRow=h('div',{className:'flex items-center gap-3 mt-1 mb-3'});
    // BOTH cells are built and then shown/hidden by `paint()` below, so an upload and a removal can
    // each repaint this screen IN PLACE. A full renderApp() here would rebuild the screen and throw
    // away the confirmation message that very action is; the fleet's FunnelSwift hit exactly that.
    const im=h('img',{id:'wsac-av',alt:'Profile picture',style:'width:72px;height:72px;border-radius:50%;object-fit:cover;border:1px solid #e5e7eb;flex:none'});
    const ph=h('span',{id:'wsac-avph',style:'width:72px;height:72px;border-radius:50%;background:#4f46e5;color:#fff;display:flex;align-items:center;justify-content:center;font-weight:600;font-size:24px;flex:none'},(me.name||me.email||'U').charAt(0).toUpperCase());
    if(me.avatar_url){im.src=me.avatar_url;im.style.display='';ph.style.display='none'}
    else{im.style.display='none';ph.style.display='flex'}
    picRow.appendChild(im);picRow.appendChild(ph);
    const fileIn=h('input',{id:'wsac-file',type:'file',accept:'image/png,image/jpeg,image/webp,image/gif',style:'display:none'});
    const pickBtn=h('button',{className:'btn btn-ghost btn-sm',id:'wsac-avpick'},me.avatar_url?'Replace picture':'Upload picture');
    pickBtn.onclick=()=>fileIn.click();
    // The REMOVAL twin. The email-branding logo has had its own DELETE since it shipped, but the
    // profile picture could only ever be REPLACED: the upload upserts one row per user, so an
    // operator who wanted their initials back had no way to ask and this screen could only offer
    // "Upload picture". Painted HIDDEN while no picture exists, REVEALED by a successful upload in
    // place, WITHDRAWN again once the removal lands.
    const delBtn=h('button',{className:'btn btn-ghost btn-sm',id:'wsac-avdel',style:'margin-left:6px'},'Remove picture');
    delBtn.style.display=me.avatar_url?'':'none';
    const avMsg=h('span',{id:'wsac-avmsg',className:'text-xs text-gray-500',style:'margin-left:8px'},'');
    // One repaint for both actions, so the three UI states can never disagree with the state the
    // server just reported: the picture, the placeholder and the Remove control move together.
    const paint=()=>{
      const url=me.avatar_url||'';
      if(url){im.src=url;im.style.display='';ph.style.display='none'}
      else{im.removeAttribute('src');im.style.display='none';ph.style.display='flex'}
      pickBtn.textContent=url?'Replace picture':'Upload picture';
      delBtn.style.display=url?'':'none';
    };
    fileIn.onchange=async()=>{
      const f=fileIn.files&&fileIn.files[0];if(!f)return;
      if(f.size>2*1024*1024){showMsg('That image is larger than 2 MB','error');fileIn.value='';return}
      const fd=new FormData();fd.append('file',f,f.name||'picture');
      pickBtn.disabled=true;
      try{
        const res=await fetch(API+'/auth/avatar',{method:'POST',headers:TOKEN?{'Authorization':'Bearer '+TOKEN}:{},body:fd});
        const j=await res.json().catch(()=>({}));
        if(!res.ok)throw new Error(j.message||j.error||('HTTP '+res.status));
        me.avatar_url=j.avatar_url||'';
        // The screen was painted when there was NO picture, so the Remove control came out hidden.
        // `paint()` reveals it here rather than making the operator reopen the tab.
        paint();avMsg.textContent='Picture updated';
        showMsg('Profile picture updated','success');
      }catch(e){showMsg('Upload failed: '+e.message,'error');fileIn.value='';avMsg.textContent=''}
      pickBtn.disabled=false;
    };
    delBtn.onclick=async()=>{
      if(!me.avatar_url){showMsg('There is no picture to remove','error');return}
      if(!window.confirm('Remove your profile picture?'))return;
      delBtn.disabled=true;
      try{
        const res=await fetch(API+'/auth/avatar',{method:'DELETE',headers:TOKEN?{'Authorization':'Bearer '+TOKEN}:{}});
        const j=await res.json().catch(()=>({}));
        if(!res.ok)throw new Error(j.message||j.error||('HTTP '+res.status));
        me.avatar_url='';
        paint();avMsg.textContent='Picture removed';
        showMsg('Profile picture removed','success');
      }catch(e){showMsg('Remove failed: '+e.message,'error')}
      delBtn.disabled=false;
    };
    picRow.appendChild(h('div',{},pickBtn,delBtn,h('p',{className:'text-xs text-gray-400'},'PNG, JPEG, WebP or GIF, up to 2 MB.'),fileIn,avMsg));
    left.appendChild(picRow);

    left.appendChild(h('label',{className:'text-xs text-gray-500'},'Name'));
    const nameIn=h('input',{className:'input mb-3',maxlength:'200'});nameIn.value=me.name||'';
    left.appendChild(nameIn);
    // Username (kanban 2026-10-28): PUT /auth/profile has taken name/username/company since
    // t_39cea779, /auth/me returns it, and the TENANT SPA edits it — but this screen rendered only
    // Name and Company and sent only those two keys, so an operator working in the console could
    // neither see nor set the field. Blank is legal and clears it (COALESCE on the server keeps
    // only a key the caller omitted).
    left.appendChild(h('label',{className:'text-xs text-gray-500'},'Username'));
    const userIn=h('input',{className:'input mb-3',maxlength:'255',id:'pf-user',placeholder:'Optional'});userIn.value=me.username||'';
    left.appendChild(userIn);
    left.appendChild(h('label',{className:'text-xs text-gray-500'},'Company'));
    const compIn=h('input',{className:'input mb-3',maxlength:'200'});compIn.value=me.company||'';
    left.appendChild(compIn);
    const saveBtn=h('button',{className:'btn btn-primary'},'Update profile');
    saveBtn.onclick=async()=>{
      const name=nameIn.value.trim(),company=compIn.value.trim(),uname=userIn.value.trim();
      if(!name){showMsg('Name cannot be empty','error');return}
      saveBtn.disabled=true;saveBtn.textContent='Saving...';
      const r=await api('/auth/profile',{method:'PUT',body:JSON.stringify({name,company,username:uname})});
      saveBtn.disabled=false;saveBtn.textContent='Update profile';
      if(r){showMsg('Profile updated','success');renderApp();}else showMsg('Save failed: '+(LAST_ERR||'request failed'),'error');
    };
    left.appendChild(saveBtn);

    // ── read-only identity + the password box ──
    right.appendChild(h('label',{className:'text-xs text-gray-500'},'Email'));
    right.appendChild(h('p',{className:'font-semibold mb-3'},me.email||'-'));
    right.appendChild(h('label',{className:'text-xs text-gray-500'},'Role'));
    right.appendChild(h('p',{className:'font-semibold mb-3'},roleLabel(me.role)));
    right.appendChild(h('label',{className:'text-xs text-gray-500'},'Plan'));
    // Same rule as the account header: name the tier the gates enforce, but never present
    // the install's fallback as a plan the customer holds (`plan_assigned` is false there).
    right.appendChild(h('p',{className:'font-semibold mb-4'},(!me.plan_name)?'\u2014':(me.plan_assigned?me.plan_name:'No plan chosen \u2014 running on '+me.plan_name)));

    right.appendChild(h('label',{className:'text-xs text-gray-500'},'Change password'));
    const curIn=h('input',{className:'input mb-2',type:'password',autocomplete:'current-password',placeholder:'Current password'});
    const newIn=h('input',{className:'input mb-2',type:'password',autocomplete:'new-password',placeholder:'New password (8+ characters)'});
    right.appendChild(curIn);right.appendChild(newIn);
    const pwBtn=h('button',{className:'btn btn-primary'},'Update password');
    pwBtn.onclick=async()=>{
      const cur=curIn.value,nw=newIn.value;
      if(!cur||!nw){showMsg('Enter your current and new password','error');return}
      if(nw.length<8){showMsg('New password must be at least 8 characters','error');return}
      pwBtn.disabled=true;pwBtn.textContent='Saving...';
      const r=await api('/auth/password',{method:'PUT',body:JSON.stringify({current_password:cur,new_password:nw})});
      pwBtn.disabled=false;pwBtn.textContent='Update password';
      // A password change moves the account's session line, so the token in hand dies with it.
      // The route now mints a FRESH token for the tab that pressed the button (cron 2026-11-06);
      // adopt it the same way the "sign out every other device" control beside it already does,
      // or this screen says "Password updated" while every panel behind it answers 401.
      if(r&&r.token){TOKEN=r.token;try{localStorage.setItem('ws_token',TOKEN)}catch(e){}}
      if(r){showMsg('Password updated','success');curIn.value='';newIn.value='';}else showMsg('Password change failed: '+(LAST_ERR||'request failed'),'error');
    };
    right.appendChild(pwBtn);

    // ── signed-in devices (2026-11-04) ──
    // POST /api/v1/auth/logout-all has been mounted since 2026-11-01 and the customer console
    // presses it, but this operator console had no control: an operator who believed their
    // password had leaked could change the password yet could not end a session sitting on a
    // device they no longer hold. The route moves the account's session line and mints a FRESH
    // token for THIS tab (the caller's old token dies with the others), so the new token has to
    // be adopted or the operator is silently signed out of the screen in front of them. A 200
    // with no token is reported as a failure rather than as a sign-out that never happened.
    // Hidden while impersonating: the session in hand there is the TENANT's, and ending a
    // customer's devices is not this operator's click to make from a support session.
    if(!IMPERSONATION){
      right.appendChild(h('label',{className:'text-xs text-gray-500 mt-4'},'Signed-in devices'));
      right.appendChild(h('p',{className:'text-xs text-gray-400 mb-2'},'Signed in somewhere you no longer control \u2014 an old phone, a shared laptop? This ends every other session on the account. This screen stays signed in.'));
      const soBtn=h('button',{className:'btn'},'Sign out every other device');
      soBtn.onclick=async()=>{
        if(!window.confirm('Sign out every other device signed into this account? This screen stays signed in.'))return;
        soBtn.disabled=true;soBtn.textContent='Signing out...';
        const r=await api('/auth/logout-all',{method:'POST',body:'{}'});
        soBtn.disabled=false;soBtn.textContent='Sign out every other device';
        if(r&&r.token){
          TOKEN=r.token;
          try{localStorage.setItem('ws_token',TOKEN)}catch(e){}
          showMsg(r.message||'Every other device has been signed out. This one stays signed in.','success');
        }else{
          showMsg('Could not sign the other devices out'+(LAST_ERR?': '+LAST_ERR:''),'error');
        }
      };
      right.appendChild(soBtn);
    }
    // ── sign-in address (cron 2026-10-20) ──
    // The change pair (POST /api/v1/auth/email-change + its public /confirm twin) shipped with no
    // console surface in this app: the Email line above is read-only, so an operator with a new
    // mailbox had no way to move it. This control only ASKS — the server writes one pending row and
    // mails the NEW address, and the account address does not move until that link is opened, which
    // is what makes a typo harmless. A reserved test address answers delivered:false and the
    // server's own sentence is shown, so a withheld mail is never reported as a send.
    right.appendChild(h('label',{className:'text-xs text-gray-500 mt-4'},'Change sign-in email'));
    right.appendChild(h('p',{className:'text-xs text-gray-400 mb-2'},'We email a confirmation link to the new address. Your current address keeps working until you open that link, and the link expires in two hours.'));
    const ecIn=h('input',{className:'input mb-2',type:'email',maxlength:'254',autocomplete:'email',placeholder:'New email address'});
    right.appendChild(ecIn);
    const ecBtn=h('button',{className:'btn btn-primary'},'Send confirmation link');
    ecBtn.onclick=async()=>{
      const v=ecIn.value.trim();
      if(!v){showMsg('Enter the new email address first','error');return}
      if(!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(v)){showMsg('That does not look like an email address','error');return}
      ecBtn.disabled=true;ecBtn.textContent='Sending...';
      const d=await api('/auth/email-change',{method:'POST',body:JSON.stringify({new_email:v})});
      ecBtn.disabled=false;ecBtn.textContent='Send confirmation link';
      if(d===null){showMsg('Could not start the change: '+(LAST_ERR||'request failed'),'error');return}
      if(d.delivered===false){showMsg(d.message||'That address cannot receive mail, so nothing was sent.','error');return}
      ecIn.value='';
      showMsg('Confirmation link sent to '+v+'. Your sign-in address stays as it is until you open it.','success');
    };
    right.appendChild(ecBtn);

    // ── close the account (2026-11-14): close-account control ──
    // POST /api/v1/auth/close-account has been mounted since 2026-11-13 — typed confirmation,
    // password re-check judged on the SERVER, closure recorded as a STATE (closed_at +
    // sessions_valid_from moved, API keys retired, workflows kept on record) — and this console had
    // no control for it. The only way out of the app was asking support to DELETE the user row, and
    // every foreign key from the account CASCADEs, so a privacy request destroyed the business's
    // history as a side effect. A backend route with no UI is a defect.
    // Hidden while impersonating: the session in hand there is the TENANT's, and closing a
    // customer's account is not a support operator's click to make from their session.
    if(!IMPERSONATION && !(me.role==='admin'||me.role==='super_admin'||me.is_super_admin)){
      right.appendChild(h('label',{className:'text-xs text-gray-500 mt-4'},'Close this account'));
      right.appendChild(h('p',{className:'text-xs text-gray-400 mb-2'},'Closing ends every session and retires every API key on this account. Your data is kept on record rather than deleted, but this screen cannot reopen it.'));
      const caPw=h('input',{className:'input mb-2',id:'ca-pw',type:'password',autocomplete:'current-password',placeholder:'Your password'});
      const caCf=h('input',{className:'input mb-2',id:'ca-cf',maxlength:'16',placeholder:'Type CLOSE to confirm'});
      right.appendChild(caPw);right.appendChild(caCf);
      const caBtn=h('button',{className:'btn btn-danger',id:'ca-btn'},'Close my account');
      caBtn.onclick=async()=>{
        const pw=caPw.value;
        if(!pw){showMsg('Enter your password first','error');return}
        if(caCf.value.trim().toUpperCase()!=='CLOSE'){showMsg('Type CLOSE in the confirmation box','error');return}
        if(!window.confirm('Close this account? Every session and API key on it will be ended.'))return;
        caBtn.disabled=true;caBtn.textContent='Closing...';
        const r=await api('/auth/close-account',{method:'POST',body:JSON.stringify({password:pw,confirm:caCf.value.trim()})});
        caBtn.disabled=false;caBtn.textContent='Close my account';
        // A 200 that is not an `account_closed` acknowledgement is reported as a failure rather than
        // painted as a closure that never happened.
        if(r&&r.status==='account_closed'){showMsg(r.message||'Your account is closed.','success');logout();return}
        showMsg('Could not close the account: '+(LAST_ERR||'check your password and try again'),'error');
      };
      right.appendChild(caBtn);
    }

    // ── download your data (2026-11-16) ────────────────────────────────────────────────
    // GET /api/v1/account/export has been mounted since 2026-11-15 (routes.rs, parity with
    // FunnelSwift) and this console had no control for it: a backend route with no UI is a defect.
    // It is scoped by THIS session's account, so there is nothing to type and nothing to choose —
    // the button is the whole interaction. The filename the server sends is the one that is saved.
    const dlCard = h('div', { className: 'card', id: 'wsac-dl', style: 'margin-top:24px' });
    dlCard.appendChild(h('h2', { className: 'text-xl font-bold mb-2' }, 'Download your data'));
    dlCard.appendChild(h('p', { className: 'text-sm text-gray-500 mb-3' },
      'One file with everything your account holds for you: your account details, plan, team, '
      + 'workspaces, workflows, leads, clients, tags, automations, invoices, brand monitors, '
      + 'prospecting leads and API key names. Passwords, API secrets and mail-server credentials are '
      + 'never included, and the file says so.'));
    const dlBtn = h('button', { className: 'btn btn-primary', id: 'wsac-dlbtn' }, 'Download my data');
    const dlMsg = h('span', { className: 'text-xs text-gray-500', style: 'margin-left:8px' }, '');
    dlBtn.onclick = async () => {
      dlBtn.disabled = true;
      const label = dlBtn.textContent;
      dlBtn.textContent = 'Preparing your copy…';
      dlMsg.textContent = '';
      try {
        const r = await fetch(API + '/account/export', { headers: { 'Authorization': 'Bearer ' + TOKEN } });
        if (!r.ok) {
          let d = null; try { d = await r.json(); } catch (e) {}
          throw new Error((d && (d.message || d.error)) || ('Error ' + r.status));
        }
        const blob = await r.blob();
        const cd = r.headers.get('Content-Disposition') || '';
        const m = cd.match(/filename="([^"]+)"/);
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = (m && m[1]) || 'workflowswift-account.json';
        document.body.appendChild(a); a.click(); a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 4000);
        dlMsg.textContent = 'Saved ' + a.download + ' (' + Math.max(1, Math.round(blob.size / 1024)) + ' KB).';
      } catch (e) {
        dlMsg.textContent = 'Could not build your copy: ' + (e.message || e);
      }
      dlBtn.disabled = false;
      dlBtn.textContent = label;
    };
    dlCard.appendChild(dlBtn);
    dlCard.appendChild(dlMsg);
    host.appendChild(dlCard);
  });
}

// ── EMAIL BRANDING (per-account identity on transactional email) ────────────────────
// The per-account email-branding backend (kanban t_c3cfe7ba) shipped with NO screen in this
// console: GET|PUT /api/v1/settings/branding carries brand_name/brand_color, the logo BYTES
// go to POST|DELETE /api/v1/settings/branding/logo as `multipart/form-data` (field `file`), the
// fleet-wide upload convention; the public GET /api/v1/branding/logo/{account_id} streams it
// back for a mail client's <img src>. A backend route with no UI is a defect.

async function renderBranding(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-4">&#127912; Email Branding</h2><div id="bdata"><p class="text-gray-400">Loading...</p></div></div>';
  const host=c.querySelector('#bdata');
  const d=await api('/settings/branding');
  if(d===null&&LAST_ERR){host.innerHTML='<p class="text-red-400">Could not load branding: '+LAST_ERR+'</p>';return}
  const doc=d||{};
  const branded=!!(doc.brand_name||doc.logo_url);
  host.innerHTML='';
  const badge=h('span',{className:'badge',style:branded?'background:#d1fae5;color:#065f46':'background:#fef3c7;color:#92400e'},branded?'branded':'not branded');
  const head=h('div',{className:'flex items-center gap-3 mb-2'},h('span',{className:'font-semibold'},'Your branding on transactional email'),badge);
  host.appendChild(head);
  host.appendChild(h('p',{className:'text-sm text-gray-500 mb-4'},'This is what your customers see at the top of the workflow and account emails sent for your account. Leave it empty to send with WorkflowSwift\'s own identity.'));

  const wrap=h('div',{className:'grid grid-cols-2 gap-6'});
  const left=h('div',{}),right=h('div',{});
  wrap.appendChild(left);wrap.appendChild(right);host.appendChild(wrap);

  const nameIn=h('input',{className:'input mb-3',placeholder:'e.g. Acme Corp',maxlength:'60'});nameIn.value=doc.brand_name||'';
  nameIn.oninput=()=>paint();
  left.appendChild(h('label',{className:'text-xs text-gray-500'},'Brand display name'));
  left.appendChild(nameIn);
  const colorIn=h('input',{className:'input'});colorIn.value=/^#[0-9a-fA-F]{3,8}$/.test(doc.brand_color||'')?doc.brand_color:'#4f46e5';
  const picker=h('input',{type:'color',style:'width:44px;height:34px;padding:2px;border:1px solid #cbd5e1;border-radius:8px;background:#fff'});
  picker.value=/^#[0-9a-fA-F]{6}$/.test(colorIn.value)?colorIn.value:'#4f46e5';
  picker.oninput=()=>{colorIn.value=picker.value;paint();};
  colorIn.oninput=()=>{if(/^#[0-9a-fA-F]{6}$/.test(colorIn.value.trim()))picker.value=colorIn.value.trim();paint();};
  left.appendChild(h('label',{className:'text-xs text-gray-500 mt-2'},'Brand colour'));
  left.appendChild(h('div',{className:'flex items-center gap-2'},picker,colorIn));
  left.appendChild(h('p',{className:'text-xs text-gray-400 mt-1'},'A hex colour such as #4f46e5. It draws the rule under your logo.'));
  const saveBtn=h('button',{className:'btn btn-primary mt-4'},'Save branding');
  saveBtn.onclick=async()=>{
    saveBtn.disabled=true;saveBtn.textContent='Saving...';
    const r=await api('/settings/branding',{method:'PUT',body:JSON.stringify({brand_name:nameIn.value.trim(),brand_color:colorIn.value.trim()})});
    saveBtn.disabled=false;saveBtn.textContent='Save branding';
    if(r){showMsg('Email branding saved','success');renderApp();}else showMsg('Save failed: '+LAST_ERR,'error');
  };
  left.appendChild(saveBtn);
  // The operator's own inbox proof (cron 2026-10-24). The card above paints a MOCK header; this
  // sends the real thing through the same door every customer email takes, so what lands in their
  // inbox IS what a recipient sees. The backend takes NO recipient — it mails the signed-in user's
  // own address — so this button can never be turned into a relay, and it answers `sent:false` with
  // the reason (e.g. a reserved test address) instead of claiming a send that never happened.
  const prevBtn=h('button',{className:'btn btn-ghost mt-2',id:'brand-preview-btn'},'Send me a preview email');
  prevBtn.onclick=async()=>{
    prevBtn.disabled=true;prevBtn.textContent='Sending...';
    const r=await api('/settings/branding/preview',{method:'POST'});
    prevBtn.disabled=false;prevBtn.textContent='Send me a preview email';
    if(r&&r.sent)showMsg(r.detail||('Preview sent to '+(r.to||'your address')),'success');
    else if(r)showMsg(r.detail||'No preview was sent.','error');
    else showMsg('Preview failed: '+LAST_ERR,'error');
  };
  left.appendChild(prevBtn);
  // The exact bytes the mail path emits, RENDERED BY THE SERVER and returned (no send). The box
  // lower down is painted by this browser, so it can describe a header the mailer never emits;
  // this answers with the real message -- same template, same merge fields, same branding header.
  const exactBtn=h('button',{className:'btn btn-ghost mt-2 ml-2',id:'brand-exact-btn'},'Show the exact email');
  const exactWrap=h('div',{id:'brand-exact-wrap',style:'display:none;margin-top:10px'});
  left.appendChild(exactBtn);
  left.appendChild(exactWrap);
  exactBtn.onclick=async()=>{
    exactBtn.disabled=true;exactBtn.textContent='Rendering...';
    const r=await api('/settings/branding/preview-body');
    exactBtn.disabled=false;exactBtn.textContent='Show the exact email';
    if(!r){showMsg('Could not render the exact email: '+LAST_ERR,'error');return}
    const esc=(t)=>String(t||'').replace(/[&<>]/g,(c)=>({'&':'&amp;','<':'&lt;','>':'&gt;'}[c]));
    exactWrap.innerHTML='';
    exactWrap.appendChild(h('div',{style:'font:600 12px/1.4 -apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;color:#334155;padding:8px 10px;background:#f1f5f9;border:1px solid #e2e8f0;border-bottom:0;border-radius:8px 8px 0 0'},'Subject: '+(r.subject||'(no subject)')));
    const ifr=h('iframe',{title:'The exact email this account sends',sandbox:'',style:'width:100%;height:460px;border:1px solid #e2e8f0;border-radius:0 0 8px 8px;background:#fff'});
    ifr.setAttribute('srcdoc', r.html || ('<pre style="font:13px/1.5 -apple-system,Segoe UI,Roboto,sans-serif;white-space:pre-wrap;padding:16px;color:#111827">'+esc(r.text)+'</pre>'));
    exactWrap.appendChild(ifr);
    exactWrap.style.display='block';
    showMsg(r.logo_is_own
      ? 'This is the exact mail, with YOUR logo and name at the top of it.'
      : (r.branded
        ? 'This is the exact mail. Your branding has no logo yet, so the header carries the WorkflowSwift wordmark.'
        : 'This is the exact mail. Nothing is branded yet, so it carries the WorkflowSwift identity.'),'success');
  };
  left.appendChild(h('p',{className:'text-xs text-gray-400 mt-1'},'Sends the real branded message to your own address — nothing is sent to a customer.'));

  right.appendChild(h('label',{className:'text-xs text-gray-500'},'Logo'));
  const box=h('div',{style:'border:1px dashed #cbd5e1;border-radius:10px;height:110px;display:flex;align-items:center;justify-content:center;background:#f8fafc;overflow:hidden'});
  if(doc.logo_url){const img=h('img',{alt:doc.brand_name||'Your logo',style:'max-width:100%;max-height:100%'});img.src=doc.logo_url;box.appendChild(img);}
  else box.appendChild(h('span',{className:'text-xs text-gray-400'},'No logo yet'));
  right.appendChild(box);
  const fileIn=h('input',{type:'file',accept:'image/png,image/jpeg,image/webp,image/gif',style:'display:none'});
  fileIn.onchange=async()=>{
    const f=fileIn.files&&fileIn.files[0];if(!f)return;
    if(f.size>2*1024*1024){showMsg('That image is larger than 2 MB','error');fileIn.value='';return}
    const fd=new FormData();fd.append('file',f,f.name||'logo');const res=await fetch(API+'/settings/branding/logo',{method:'POST',headers:{'Authorization':'Bearer '+TOKEN},body:fd});
    const j=await res.json().catch(()=>({}));
    if(!res.ok){showMsg('Upload failed: '+(j.message||j.error||('HTTP '+res.status)),'error');fileIn.value='';return}
    showMsg('Logo uploaded','success');renderApp();
  };
  right.appendChild(fileIn);
  const pickBtn=h('button',{className:'btn btn-ghost btn-sm mt-2'},doc.logo_url?'Replace logo':'Upload logo');
  pickBtn.onclick=()=>fileIn.click();
  const btns=h('div',{className:'flex gap-2'},pickBtn);
  if(doc.logo_url){
    const rmBtn=h('button',{className:'btn btn-ghost btn-sm'},'Remove');
    rmBtn.onclick=async()=>{if(!confirm('Remove your email logo?'))return;const r=await api('/settings/branding/logo',{method:'DELETE'});if(r){showMsg('Logo removed','success');renderApp();}else showMsg('Remove failed: '+LAST_ERR,'error');};
    btns.appendChild(rmBtn);
  }
  right.appendChild(btns);
  right.appendChild(h('p',{className:'text-xs text-gray-400 mt-2'},'PNG, JPEG, WebP or GIF, up to 2 MB.'));

  // What a RECIPIENT sees — mirrors the SEND path: Branding::header_html (src/branding.rs) for an
  // account that has set something, and email.rs::app_default_branding() for one that has not. A
  // centred logo (max 56px high / 240px wide); otherwise the brand name in 20px #111827; then a 3px
  // rule in the brand colour. An UNBRANDED account is not blank (kanban t_081edaac): its mail
  // carries the WorkflowSwift wordmark and name, which is exactly what this box paints so the
  // screen cannot promise a header the message does not have. Repainted from the FIELD values on
  // every keystroke (not from the saved document), so a colour or name can be judged before saving.
  // It sends nothing and saves nothing.
  const prevWrap=h('div',{className:'mt-5 pt-4',style:'border-top:1px solid #e2e8f0'});
  prevWrap.appendChild(h('div',{className:'font-semibold mb-1'},'What your recipients see'));
  prevWrap.appendChild(h('p',{className:'text-xs text-gray-500 mb-3'},'The header block the app puts at the top of every email this account sends. It follows the fields above as you type; this preview sends nothing and saves nothing.'));
  const bpBox=h('div',{id:'bp-box',style:'border:1px solid #e2e8f0;border-radius:12px;padding:22px;background:#fff;max-width:560px'});
  prevWrap.appendChild(bpBox);
  const bpBlank=h('div',{id:'bp-blank',className:'text-xs text-gray-400 mt-2'});
  prevWrap.appendChild(bpBlank);
  host.appendChild(prevWrap);

  // ── THE WORKSPACE SIGNATURE (2026-11-12) ────────────────────────────────────────────────────
  // The mail client tells a customer to set the workspace signature "in Email Branding in the CRM",
  // and until now this screen had no such control — a dead-end instruction, and
  // `PUT /api/v1/private-email/signature/workspace` (the ONLY writer of `tenant_email_signatures`)
  // had no UI at all. One row per account, five plain fields, read back from the same route.
  const sigCard=h('div',{className:'mt-5 pt-4',style:'border-top:1px solid #e2e8f0'});
  sigCard.appendChild(h('div',{className:'font-semibold mb-1',id:'wsig-title'},'Account signature'));
  sigCard.appendChild(h('p',{className:'text-xs text-gray-500 mb-3'},'The default signature every address in this account uses under the logo: name, title, company, phone and one short line. An address can override it, or turn it off, in the mail client. A field left blank here stays blank in the message — it is never invented.'));
  const sigFields=[['full_name','Name','e.g. Dana Whitfield',60],['job_title','Title','e.g. Managing Director',60],['company','Company','e.g. Acme Corp',60],['phone','Phone','e.g. +1 305 555 0123',40],['line','One line under it','e.g. Acme Corp — fixed prices, written quotes',160]];
  const sigInputs={};
  const sigGrid=h('div',{className:'grid grid-cols-2 gap-4'});
  sigFields.forEach(([key,label,ph,max])=>{
    const cell=h('div',{className:key==='line'?'col-span-2':''});
    cell.appendChild(h('label',{className:'text-xs text-gray-500'},label));
    const inp=h('input',{className:'input',placeholder:ph,maxlength:String(max),id:'wsig-'+key});
    sigInputs[key]=inp; cell.appendChild(inp); sigGrid.appendChild(cell);
  });
  sigCard.appendChild(sigGrid);
  const sigMsg=h('p',{className:'text-xs mt-2',id:'wsig-msg'});
  sigCard.appendChild(sigMsg);
  const sigSave=h('button',{className:'btn btn-primary mt-3',id:'wsig-save'},'Save signature');
  sigSave.onclick=async()=>{
    const body={};Object.keys(sigInputs).forEach(k=>body[k]=sigInputs[k].value.trim());
    sigSave.disabled=true;sigSave.textContent='Saving...';
    const r=await api('/private-email/signature/workspace',{method:'PUT',body:JSON.stringify(body)});
    sigSave.disabled=false;sigSave.textContent='Save signature';
    if(r){sigMsg.textContent=r.detail||'Saved.';sigMsg.style.color='#065f46';showMsg('Account signature saved','success');}
    else {sigMsg.textContent='Save failed: '+LAST_ERR;sigMsg.style.color='#b91c1c';}
  };
  sigCard.appendChild(sigSave);
  host.appendChild(sigCard);
  (async()=>{
    const r=await api('/private-email/signature/workspace');
    if(!r){sigMsg.textContent='Could not load the account signature: '+LAST_ERR;sigMsg.style.color='#b91c1c';return}
    Object.keys(sigInputs).forEach(k=>{sigInputs[k].value=((r.signature||{})[k]||'');});
    sigMsg.textContent=r.has_signature?'This signature is added to every message unless an address changes it.':'No account signature yet — a field left blank stays blank in every message.';
    sigMsg.style.color='#64748b';
  })();

  const paint=()=>{
    const nm=(nameIn.value||'').trim();
    const logo=(doc.logo_url||'').trim();
    const col=/^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/.test((colorIn.value||'').trim())?(colorIn.value||'').trim():'#4f46e5';
    const branded=!!(nm||logo);
    bpBox.innerHTML='';
    const line=h('div',{style:'text-align:center;padding:18px 0 6px'});
    let rule=col;
    if(branded){
      if(logo){const im=h('img',{id:'bp-logo',alt:nm||'Your logo',style:'max-height:56px;max-width:240px;display:inline-block'});im.src=logo;line.appendChild(im);}
      else line.appendChild(h('span',{id:'bp-name',style:'font:700 20px/1.3 -apple-system,\'Segoe UI\',Roboto,Helvetica,Arial,sans-serif;color:#111827'},nm));
    } else {
      // The app's OWN header, the one an unbranded account really sends (email.rs).
      const im=h('img',{id:'bp-default-logo',alt:'WorkflowSwift',style:'max-height:56px;max-width:240px;display:inline-block'});im.src='/logo.png';line.appendChild(im);
      rule='#4f46e5';
    }
    bpBox.appendChild(line);
    bpBox.appendChild(h('div',{id:'bp-rule',style:'border-top:3px solid '+rule+';margin:0 0 18px'}));
    bpBox.appendChild(h('div',{style:'font:14px/1.5 -apple-system,\'Segoe UI\',Roboto,Helvetica,Arial,sans-serif;color:#111827'},'Hi Alex — this is a sample of the message body. Only the header above comes from your branding.'));
    bpBlank.style.display=branded?'none':'block';
    bpBlank.textContent=branded?'':'Nothing is set yet, so every mail carries the WorkflowSwift wordmark and name — the header above. Set a name or upload a logo to make it yours.';
  };
  paint();

  // ── RECENT PLATFORM MAIL (2026-11-16) ───────────────────────────────────────────────────────
  // `GET /api/v1/admin/email-log` has existed since the operator's "customer never got in"
  // remedy was built, and NO console screen called it — so the one answer the operator needs
  // ("did that customer's welcome mail go out?") still needed a psql session, and a silent mail
  // failure looked exactly like a quiet week. That is the missing half of a shipped feature, not
  // a new one. Operator-only: the route is `require_admin`, and the table carries no account id,
  // so a per-tenant read is not expressible and a tenant must never see another's recipients.
  if(showAdminTab()){
    const mailCard=h('div',{className:'mt-5 pt-4',id:'mail-log-card',style:'border-top:1px solid #e2e8f0'});
    mailCard.appendChild(h('div',{className:'font-semibold mb-1'},'Recent platform mail'));
    mailCard.appendChild(h('p',{className:'text-xs text-gray-500 mb-3'},'What this app actually handed to the mail provider, newest first. Test addresses are tagged "test" so fleet machinery never reads as customer mail. Withheld test deliveries are counted, not listed.'));
    const mailBody=h('div',{id:'mail-log-body'},h('p',{className:'text-gray-400 text-sm'},'Loading...'));
    mailCard.appendChild(mailBody);
    host.appendChild(mailCard);
    (async()=>{
      const r=await api('/admin/email-log');
      if(!r){mailBody.innerHTML='<p class="text-red-400 text-sm">Could not load the mail log: '+(LAST_ERR||'unknown error')+'</p>';return}
      const sends=r.sends||[];
      const withheld=Number(r.withheld_7d||0);
      const head=h('div',{className:'flex gap-2 mb-3',style:'flex-wrap:wrap'});
      head.appendChild(h('span',{className:'badge',style:'background:#eef2ff;color:#3730a3'},sends.length+' shown'));
      head.appendChild(h('span',{className:'badge',style:'background:#f1f5f9;color:#475569'},withheld+' test sends withheld in 7 days'));
      mailBody.innerHTML='';
      mailBody.appendChild(head);
      if(!sends.length){mailBody.appendChild(h('p',{className:'text-gray-400 text-sm'},'No customer mail has been sent by this app yet.'));return}
      const tbl=h('table',{className:'tbl',style:'width:100%;font-size:12px'});
      const hr=h('tr');
      ['When','Recipient','Template','Status','Detail'].forEach(t=>hr.appendChild(h('th',{},t)));
      tbl.appendChild(h('thead',{},hr));
      const tb=h('tbody');
      sends.forEach(it=>{
        const tr=h('tr');
        tr.appendChild(h('td',{},(it.at||'').replace('T',' ').slice(0,16)));
        const isTest=/@(example\.invalid|example\.test|example\.com|test\.com|x\.com)$/i.test(it.to||'')||/^(probe-|canary-|bounce\+|verify)/i.test(it.to||'');
        const recTd=h('td',{},it.to||'');
        if(isTest)recTd.appendChild(h('span',{className:'badge',style:'background:#f1f5f9;color:#64748b;margin-left:6px'},'test'));
        tr.appendChild(recTd);
        tr.appendChild(h('td',{},it.template||'\u2014'));
        const ok=/^(sent|delivered|accepted)$/i.test(it.status||'');
        const bad=/^(failed|error|bounced)$/i.test(it.status||'');
        tr.appendChild(h('td',{},h('span',{style:'color:'+(ok?'#065f46':(bad?'#b91c1c':'#92400e'))+';font-weight:600'},it.status||'\u2014')));
        tr.appendChild(h('td',{style:'color:#64748b'},String(it.detail||'').slice(0,80)));
        tb.appendChild(tr);
      });
      tbl.appendChild(tb);
      mailBody.appendChild(tbl);
    })();
  }
}

// The signed-in account's OWN tier comes from GET /auth/me (`plan_name`), which the server
// resolves through the SAME resolver every entitlement gate uses (features::resolve_plan_id), so
// this screen can never name a different tier from the one the app enforces. The catalogue from
// GET /plans is only what else is on offer. Before this, the card headed "My Plan" printed the
// whole catalogue and never said which plan the account was actually on — the one place a level
// appears on this console, showing every level instead of theirs.
// ── PLAN REQUESTS (2026-10-19) ────────────────────────────────────────────────────────────────
// "Ask support if you need a different plan" WAS the upgrade path on this screen: the customer
// could see every plan and its price and then had to leave the console and write an email, so the
// ask was never recorded against the workspace. Each paid plan now carries a Request button that
// files the ask as a real tenant-scoped ticket (POST /tickets — the same queue the operator already
// answers under Support > Tickets), so the request is recorded, attributed and visible.
// No payment is taken here and the message says so; the ask carries `plan_slug` so the operator's
// Resolve can actually move the workspace onto it, and a second click on a plan that already has an
// OPEN ask is refused locally AND by the server, so the queue cannot be spammed.
// ── THE TILL (2026-11-07) ──────────────────────────────────────────────────
// Every paid tier used to offer ONE action — "Request this plan" — which files a ticket and takes no
// money, even when the operator had pasted a hosted payment page into the tier or armed a provider
// key. MEASURED 2026-11-07: `POST /checkout/create` could charge through a provider, hand the buyer to
// the tier's own payment page, or record the refusal as the very same ticket — and NOTHING in this
// console ever called it, so both ways this install can be paid were unreachable from the screen that
// sells. This is that call. `GET /checkout/status` says whether the install can take money at all;
// when it is not answered (an older build) the screen keeps the request-only behaviour rather than
// offering a purchase it cannot complete.

async function buyPlan(btn){
  const id=btn.getAttribute('data-plan-id')||'';
  const price=Number(btn.getAttribute('data-plan-price')||'0');
  if(!id||!(price>0)){return requestPlan(btn);}   // nothing to charge: filing the ask is the honest path
  const label=btn.textContent;
  btn.disabled=true; btn.textContent='Opening checkout…';
  const r=await api('/checkout/create',{method:'POST',body:JSON.stringify({
    purchasable_type:'plan',purchasable_id:id,amount:price,currency:'USD'})});
  const url=(r&&(r.checkout_url||r.url))||'';
  if(url){
    // A provider's own session page, or the tier's hosted payment page. On a hosted hand-off the
    // server has ALREADY filed the plan request, so the operator's queue shows the sale in flight.
    showMsg('Taking you to the payment page…');
    window.location.assign(url);
    return;
  }
  // No page was opened. The server's refusal sentence says which case this is — provider not
  // configured, and whether the ask was recorded — so print it verbatim and leave the button live.
  showMsg(LAST_ERR||'Could not open a payment page. Nothing was charged — please try again.','error');
  btn.textContent=label; btn.disabled=false;
}

async function requestPlan(btn){
  const name=btn.getAttribute('data-plan-name')||'';
  const slug=btn.getAttribute('data-plan-slug')||'';
  const price=btn.getAttribute('data-plan-price')||'';
  if(!slug){showMsg('That plan carries no identifier — ask support to add one','error');return}
  const label=btn.textContent;
  btn.disabled=true; btn.textContent='Requesting…';
  try{
    const existing=await api('/tickets?per_page=50');
    const items=(existing&&Array.isArray(existing.items))?existing.items:[];
    const already=items.find(t=>/^Plan request/i.test(String(t.subject||''))
      && String(t.subject||'').includes(name)
      && !['closed','resolved','done'].includes(String(t.status||'').toLowerCase()));
    if(already){
      showMsg('You already have an open request for '+name+' — no need to ask twice');
      btn.textContent='Requested'; btn.disabled=false; return;
    }
    const priced=price?('$'+price+'/mo'):'price on request';
    const r=await api('/tickets',{method:'POST',body:JSON.stringify({
      subject:'Plan request — '+name+' ('+priced+')',
      description:'This account asked to move to the '+name+' plan (slug: '+slug+', '+priced+').\n\n'
        +'Filed from Admin > Profile & Account > Plans & Credits. No payment was taken in the console: '
        +'our team sets the plan up on this account and confirms.',
      priority:'high',
      source:'plan_request',
      // The tier travels with the row (2026-10-21). Without it the operator's Resolve had
      // nothing machine-readable to move the workspace onto: measured live, a Professional
      // request filed from this screen resolved as "handled" while the workspace stayed on
      // Free. The server also dedupes on this value, so a second press returns the open ask.
      plan_slug:slug
    })});
    if(!r){
      showMsg('Could not file the request: '+(LAST_ERR||'please try again'),'error');
      btn.textContent=label; btn.disabled=false; return;
    }
    if(r.already_open){
      showMsg('You already have an open request for '+name+' — our team is on it, and its live status is listed below.');
      btn.textContent='Requested'; btn.disabled=false; return;
    }
    showMsg('Request sent — our team will move this account to '+name+'. Nothing was charged.');
    btn.textContent='Requested';
  }catch(e){
    showMsg('Could not file the request: '+String((e&&e.message)||e),'error');
    btn.textContent=label; btn.disabled=false;
  }
}

async function renderPlansCredits(c){
  c.innerHTML=`<div class="space-y-4">
    <div class="card"><h2 class="text-xl font-bold mb-4">My Plan</h2><div id="pldata"><p class="text-gray-400 text-sm">Loading...</p></div></div>
    <div class="card"><h2 class="text-xl font-bold mb-4">Credits</h2><div id="crdata"><p class="text-gray-400 text-sm">Loading...</p></div></div>
    <div class="card"><h2 class="text-xl font-bold mb-4">All plans</h2><div id="plall"><p class="text-gray-400 text-sm">Loading...</p></div></div>
    <div class="card" id="packsadmin" style="display:none"><h2 class="text-xl font-bold mb-1">Credit packs for sale</h2><p class="text-sm text-gray-500 mb-4">What a customer can ask for on their Credits screen. Change a price or add a pack here; a retired pack stops being offered but stays on the requests that already asked for it.</p><div id="pkadmin"><p class="text-gray-400 text-sm">Loading...</p></div></div>
    <div class="card" id="invadmin" style="display:none"><h2 class="text-xl font-bold mb-1">Invoices</h2><p class="text-sm text-gray-500 mb-4">What a customer owes while card payments are off. Raise one here for a workspace that asked to buy; the customer sees it on their own Plan screen, and marking it paid records the day the money arrived.</p><div id="invadminhost"><p class="text-gray-400 text-sm">Loading...</p></div></div>
  </div>`;
  const me=await api('/auth/me');
  const cat=await api('/plans');
  const plans=(cat&&Array.isArray(cat.plans))?cat.plans:[];
  // What the till can do on THIS install (2026-11-07). A 404 from an older build (or a network miss)
  // leaves `sale` null and the screen keeps the request-only behaviour it shipped with, rather than
  // offering a purchase that cannot complete.
  let sale=null;
  try{ sale=await api('/checkout/status'); }catch(e){ sale=null; }
  const canSell=!!(sale&&(sale.configured||Number(sale.sellable_links)>0));
  // `/auth/me` answers `{"user": {...}}` — the server wraps MeResponse (src/auth/handlers.rs::me ends
  // with `json!({ "user": me })`), so the tier lives at `me.user.plan_name`. Measured live
  // 2026-10-18: that field answers "Professional" for the operator account.
  const myName=String((me&&me.user&&me.user.plan_name)||'').trim();
  const same=n=>String(n||'').trim().toLowerCase()===myName.toLowerCase();
  const mine=myName?plans.find(p=>same(p.name)||same(p.slug)):null;

  const el=c.querySelector('#pldata');
  if(!myName){
    el.innerHTML='<p class="text-red-400 text-sm">Could not read your plan: '+escHtml(LAST_ERR||'request failed')+'</p>';
  }else{
    el.innerHTML='';
    el.appendChild(h('div',{className:'flex items-center gap-3'},
      h('div',{className:'text-3xl font-bold text-blue-600'},myName),
      h('span',{className:'badge',style:'background:#d1fae5;color:#065f46'},'current plan')));
    const price=mine?(mine.price_monthly!=null?mine.price_monthly:mine.price):null;
    el.appendChild(h('p',{className:'text-sm text-gray-500 mt-2'},
      price!=null&&price!==''
        ?('$'+price+' per month. '+(
            canSell
              ? 'Pick another plan in the list below and press Buy to pay on the payment page this installation provides — your request is filed with it, so the team can seat you either way.'
              : 'Pick another plan in the list below and press Request — nothing is charged here.'))
        :'This is the plan your account runs on.'));
    // A tier's `features` is a JSONB OBJECT of enforced limits (max_users, max_instances,
    // max_tags ...), not a list of sentences: print only the caps the app actually enforces,
    // with -1 / "unlimited" read as unlimited. Retired and support-promise keys are never
    // named here (see admin-guide.html, "Plan limits - settable AND enforced").
    const f=(mine&&mine.features&&typeof mine.features==='object'&&!Array.isArray(mine.features))?mine.features:null;
    const LAB={max_users:'users',max_instances:'instances',max_tags:'tags',max_workflows:'workflows'};
    const lim=k=>{
      const v=f?f[k]:null;
      if(v==null||v==='')return '';
      if(v===-1||v==='unlimited')return 'unlimited '+LAB[k];
      if(typeof v==='number'||/^[0-9]+$/.test(String(v)))return String(v).replace(/\B(?=(\d{3})+(?!\d))/g,',')+' '+LAB[k];
      return '';
    };
    const bits=['max_users','max_instances','max_tags','max_workflows'].map(lim).filter(Boolean);
    if(bits.length)el.appendChild(h('p',{className:'text-xs text-gray-500 mt-2'},'Included: '+bits.join(' \u00b7 ')));
  }

  const all=c.querySelector('#plall');
  if(!plans.length){
    all.innerHTML='<p class="text-gray-400 text-sm">No plans are on offer right now.</p>';
  }else{
    all.innerHTML=plans.map(p=>{
      const pr=(p.price_monthly!=null?p.price_monthly:p.price);
      const isMine=same(p.name)||same(p.slug);
      const paid=Number(pr)>0;
      return '<div class="flex justify-between items-center p-3 border-b">'
        +'<div><strong>'+escHtml(p.name||'')+'</strong>'
        +(isMine?'<span class="badge ml-2" style="background:#d1fae5;color:#065f46">your plan</span>':'')
        +'<span class="text-xs text-gray-500 ml-2">'+escHtml(p.slug||'')+'</span></div>'
        +'<div class="flex items-center gap-3">'
        +'<span class="font-semibold text-sm">$'+escHtml(pr==null?'0':pr)+'/mo</span>'
        +(paid&&!isMine
          ? (canSell
              ? '<button class="btn btn-primary btn-sm" data-buy-plan="'+escHtml(p.id||'')+'" '
                +'data-plan-id="'+escHtml(p.id||'')+'" '
                +'data-plan-name="'+escHtml(p.name||'')+'" data-plan-price="'+escHtml(String(pr))+'" '
                +'title="Opens the payment page this installation provides. The plan request is filed at the same time, so nothing is lost if the payment does not complete.">Buy this plan</button>'
              : '<button class="btn btn-primary btn-sm" data-plan-slug="'+escHtml(p.slug||'')+'" '
                +'data-plan-name="'+escHtml(p.name||'')+'" data-plan-price="'+escHtml(String(pr))+'">Request this plan</button>')
          : '')
        +'</div></div>';
    }).join('');
    all.querySelectorAll('button[data-plan-slug]').forEach(btn=>{
      btn.onclick=()=>requestPlan(btn);
    });
    all.querySelectorAll('button[data-buy-plan]').forEach(btn=>{
      btn.onclick=()=>buyPlan(btn);
    });
  }

  // ── Credit packs for sale (operator only, cron run 2026-11-20) ─────────────────────────────
  // The customer console lists these packs and files a `credit_pack_request` ticket to obtain one.
  // Until this card the only writers of `credit_packages` were the seed migration and hand-run SQL,
  // so re-pricing what the business sells meant editing production tables. The card is drawn only
  // for a super admin — a workspace token is refused by the routes themselves as well.
  if(ME&&ME.perm_is_super_admin){
    const pkCard=c.querySelector('#packsadmin');
    const pkHost=c.querySelector('#pkadmin');
    if(pkCard)pkCard.style.display='';
    const pkInput='border rounded px-2 py-1 text-sm';
    const drawPacks=async()=>{
      if(!pkHost)return;
      pkHost.innerHTML='<p class="text-gray-400 text-sm">Loading...</p>';
      const d=await api('/admin/credit-packages');
      if(!d||!Array.isArray(d.packages)){
        pkHost.innerHTML='<p class="text-red-400 text-sm">Could not load the packs'+(LAST_ERR?': '+escHtml(LAST_ERR):'')+'</p>';
        return;
      }
      const rows=d.packages;
      pkHost.innerHTML='<table class="table"><thead><tr><th>Pack</th><th>Credits</th><th>Price</th><th>Status</th><th></th></tr></thead><tbody>'
        + rows.map(p=>'<tr data-pack="'+escHtml(p.id)+'">'
          +'<td><input class="'+pkInput+'" data-f="name" value="'+escHtml(p.name)+'" style="width:180px"></td>'
          +'<td><input class="'+pkInput+'" data-f="credits" type="number" min="1" value="'+escHtml(String(p.credits))+'" style="width:100px"></td>'
          +'<td><input class="'+pkInput+'" data-f="price" type="number" min="0" step="0.01" value="'+Number(p.price||0).toFixed(2)+'" style="width:110px"></td>'
          +'<td>'+(p.is_active?'<span class="badge badge-green">On sale</span>':'<span class="badge">Retired</span>')+'</td>'
          +'<td class="text-right whitespace-nowrap"><button class="btn btn-sm btn-primary" data-pksave="'+escHtml(p.id)+'">Save</button> '
            +(p.is_active
              ?'<button class="btn btn-sm" data-pkretire="'+escHtml(p.id)+'">Retire</button>'
              :'<button class="btn btn-sm" data-pkrevive="'+escHtml(p.id)+'">Put back on sale</button>')
          +'</td></tr>').join('')
        +'</tbody></table>'
        +'<div class="flex flex-wrap items-end gap-3 mt-4 pt-4 border-t">'
        +'<div><label class="block text-xs text-gray-500 mb-1">New pack name</label><input id="pk_new_name" class="'+pkInput+'" placeholder="e.g. Team Pack"></div>'
        +'<div><label class="block text-xs text-gray-500 mb-1">Credits</label><input id="pk_new_credits" class="'+pkInput+'" type="number" min="1" value="1000" style="width:100px"></div>'
        +'<div><label class="block text-xs text-gray-500 mb-1">Price ($)</label><input id="pk_new_price" class="'+pkInput+'" type="number" min="0" step="0.01" value="99.00" style="width:110px"></div>'
        +'<button class="btn btn-primary btn-sm" id="pk_add">Add pack</button>'
        +'</div>';
      pkHost.querySelectorAll('button[data-pksave]').forEach(b=>{
        b.onclick=async()=>{
          const tr=b.closest('tr');
          const val=f=>{const el=tr.querySelector('input[data-f="'+f+'"]');return el?el.value:''};
          b.disabled=true; b.textContent='Saving…';
          const r=await api('/admin/credit-packages/'+encodeURIComponent(b.getAttribute('data-pksave')),{method:'PUT',body:JSON.stringify({name:val('name'),credits:Number(val('credits')),price:val('price')})});
          if(r){showMsg('Pack saved','success');drawPacks();}
          else{showMsg('Could not save: '+(LAST_ERR||'unknown error'),'error');b.disabled=false;b.textContent='Save';}
        };
      });
      pkHost.querySelectorAll('button[data-pkretire]').forEach(b=>{
        b.onclick=async()=>{
          if(!confirm('Stop offering this pack? Requests that already asked for it keep their record.'))return;
          b.disabled=true; b.textContent='Retiring…';
          const r=await api('/admin/credit-packages/'+encodeURIComponent(b.getAttribute('data-pkretire')),{method:'DELETE'});
          if(r){showMsg('Pack retired','success');drawPacks();}
          else{showMsg('Could not retire: '+(LAST_ERR||'unknown error'),'error');b.disabled=false;b.textContent='Retire';}
        };
      });
      pkHost.querySelectorAll('button[data-pkrevive]').forEach(b=>{
        b.onclick=async()=>{
          b.disabled=true; b.textContent='Restoring…';
          const r=await api('/admin/credit-packages/'+encodeURIComponent(b.getAttribute('data-pkrevive')),{method:'PUT',body:JSON.stringify({is_active:true})});
          if(r){showMsg('Pack is on sale again','success');drawPacks();}
          else{showMsg('Could not restore: '+(LAST_ERR||'unknown error'),'error');b.disabled=false;b.textContent='Put back on sale';}
        };
      });
      const addBtn=pkHost.querySelector('#pk_add');
      if(addBtn)addBtn.onclick=async()=>{
        const name=(pkHost.querySelector('#pk_new_name').value||'').trim();
        const credits=Number(pkHost.querySelector('#pk_new_credits').value||0);
        const price=pkHost.querySelector('#pk_new_price').value||'';
        if(!name){showMsg('Give the pack a name','error');return;}
        if(!(credits>0)){showMsg('Credits must be at least 1','error');return;}
        addBtn.disabled=true; addBtn.textContent='Adding…';
        const r=await api('/admin/credit-packages',{method:'POST',body:JSON.stringify({name:name,credits:credits,price:price,is_active:true})});
        if(r){showMsg('Pack added — it is on sale now','success');drawPacks();}
        else{showMsg('Could not add: '+(LAST_ERR||'unknown error'),'error');addBtn.disabled=false;addBtn.textContent='Add pack';}
      };
    };
    drawPacks();

  }

  const cr=await api('/credits/balance');
  c.querySelector('#crdata').innerHTML='<div class="text-center py-4"><div class="text-4xl font-bold text-blue-600">'+escHtml((cr&&cr.balance)||0)+'</div><div class="text-xs text-gray-500 mt-1">credits remaining</div></div>';
}

// INVOICES — the operator's ledger, on its own screen (2026-11-23). The nav has carried an
// `Invoices` item under Profile & Account since the console shipped, wired to the TENANT-scoped
// `/invoices` through the generic list renderer: it showed the operator's OWN account (empty)
// and each row as a truncated JSON blob. Card payment is off on this install, so the operator's
// ledger IS the till — it belongs on the screen the nav already names.

function renderInvoicesAdmin(c){
  c.innerHTML=`<div class="card"><h2 class="text-xl font-bold mb-1">Invoices</h2><p class="text-sm text-gray-500 mb-4">What a customer owes while card payments are off. Raise one here for a workspace that asked to buy; the customer sees it on their own Plan screen, and marking it paid records the day the money arrived.</p><div id="invadminhost"><p class="text-gray-400 text-sm">Loading...</p></div></div>`;
  // ── Invoices (2026-11-23) ────────────────────────────────────────────────────────────────
  // The operator's invoice ledger. `invoices` and the customer's read door have existed since
  // migration 010, but nothing in this console could raise a row — so a workspace that asked to
  // buy could not be billed while card payments are off. Left aligned with ADASwift (036) and
  // FunnelSwift (140): the operator picks a workspace, a plan and an amount; the customer sees
  // the row on their own screen; marking it paid stamps the day the money arrived.
  const invCard=c.querySelector('#invadmin');
  const invHost=c.querySelector('#invadminhost');
  if(invCard)invCard.style.display='';
  const invInput='border rounded px-2 py-1 text-sm';
  const money=v=>'$'+Number(v||0).toFixed(2);
  const drawInvoices=async()=>{
    if(!invHost)return;
    invHost.innerHTML='<p class="text-gray-400 text-sm">Loading...</p>';
    const [book,accs,cat2]=await Promise.all([api('/admin/invoices'),api('/admin/accounts'),api('/plans')]);
    if(!book||!Array.isArray(book.invoices)){
      invHost.innerHTML='<p class="text-red-400 text-sm">Could not load the invoices'+(LAST_ERR?': '+escHtml(LAST_ERR):'')+'</p>';
      return;
    }
    const rows=book.invoices;
    const accounts=(accs&&Array.isArray(accs.accounts))?accs.accounts:[];
    const plans=(cat2&&Array.isArray(cat2.plans))?cat2.plans:[];
    const due=rows.filter(r=>r.status==='pending').reduce((s,r)=>s+Number(r.amount||0),0);
    const paid=rows.filter(r=>r.status==='paid').reduce((s,r)=>s+Number(r.amount||0),0);
    const badge=r=>r.status==='paid'?'<span class="badge badge-green">Paid</span>'
      :(r.status==='void'?'<span class="badge" style="background:#fee2e2;color:#991b1b">Void</span>'
      :'<span class="badge">Pending</span>');
    const day=v=>v?String(v).slice(0,10):'—';
    let html='<div class="text-sm text-gray-600 mb-3">Outstanding <strong>'+money(due)+'</strong> · collected <strong>'+money(paid)+'</strong> · '+rows.length+' invoice'+(rows.length===1?'':'s')+'</div>';
    if(!rows.length){
      html+='<p class="text-gray-400 text-sm">No invoices yet. Raise one below for a workspace that asked to buy.</p>';
    }else{
      html+='<table class="table"><thead><tr><th>Workspace</th><th>Plan</th><th>Amount</th><th>Status</th><th>Due</th><th>Raised</th><th></th></tr></thead><tbody>'
        +rows.map(r=>'<tr data-inv="'+escHtml(r.id)+'">'
          +'<td>'+escHtml(r.account_name||(r.aid?'—':'Workspace erased / invoice retained'))+'</td>'
          +'<td>'+escHtml(r.plan_name||'—')+'</td>'
          +'<td class="font-semibold">'+money(r.amount)+'</td>'
          +'<td>'+badge(r)+(r.paid_at?'<span class="text-xs text-gray-500 ml-2">'+day(r.paid_at)+'</span>':'')+'</td>'
          +'<td>'+day(r.due_date)+'</td>'
          +'<td class="text-xs text-gray-500">'+day(r.created_at)+'</td>'
          +'<td class="text-right whitespace-nowrap">'
            +(r.status!=='paid'?'<button class="btn btn-sm btn-primary" data-invpaid="'+escHtml(r.id)+'">Mark paid</button> ':'')
            +(r.status!=='void'?'<button class="btn btn-sm" data-invvoid="'+escHtml(r.id)+'">Void</button> ':'')
            +(r.status!=='pending'?'<button class="btn btn-sm" data-invreopen="'+escHtml(r.id)+'">Reopen</button>':'')
          +'</td></tr>').join('')
        +'</tbody></table>';
    }
    html+='<div class="flex flex-wrap items-end gap-3 mt-4 pt-4 border-t">'
      +'<div><label class="block text-xs text-gray-500 mb-1">Workspace</label><select id="inv_new_account" class="'+invInput+'" style="min-width:220px">'
        +'<option value="">Choose a workspace…</option>'
        +accounts.map(a=>'<option value="'+escHtml(a.id)+'">'+escHtml(a.name||a.id)+'</option>').join('')
      +'</select></div>'
      +'<div><label class="block text-xs text-gray-500 mb-1">Plan</label><select id="inv_new_plan" class="'+invInput+'" style="min-width:180px">'
        +'<option value="">Choose a plan…</option>'
        +plans.map(p=>'<option value="'+escHtml(p.id)+'" data-price="'+escHtml(String(p.price_monthly!=null?p.price_monthly:p.price||0))+'">'+escHtml(p.name||'')+' — '+money(p.price_monthly!=null?p.price_monthly:p.price)+'</option>').join('')
      +'</select></div>'
      +'<div><label class="block text-xs text-gray-500 mb-1">Amount ($)</label><input id="inv_new_amount" class="'+invInput+'" type="number" min="0.01" step="0.01" style="width:120px"></div>'
      +'<div><label class="block text-xs text-gray-500 mb-1">Due date</label><input id="inv_new_due" class="'+invInput+'" type="date"></div>'
      +'<button class="btn btn-primary btn-sm" id="inv_add">Raise invoice</button>'
    +'</div>';
    invHost.innerHTML=html;
    invHost.querySelectorAll('button[data-invpaid]').forEach(b=>{
      b.onclick=async()=>{
        b.disabled=true; b.textContent='Saving…';
        const r=await api('/admin/invoices/'+encodeURIComponent(b.getAttribute('data-invpaid')),{method:'PUT',body:JSON.stringify({status:'paid'})});
        if(r){showMsg('Invoice marked paid','success');drawInvoices();}
        else{showMsg('Could not save: '+(LAST_ERR||'unknown error'),'error');b.disabled=false;b.textContent='Mark paid';}
      };
    });
    invHost.querySelectorAll('button[data-invvoid]').forEach(b=>{
      b.onclick=async()=>{
        if(!confirm('Void this invoice? The customer still sees the row, marked void.'))return;
        b.disabled=true; b.textContent='Voiding…';
        const r=await api('/admin/invoices/'+encodeURIComponent(b.getAttribute('data-invvoid')),{method:'PUT',body:JSON.stringify({status:'void'})});
        if(r){showMsg('Invoice voided','success');drawInvoices();}
        else{showMsg('Could not void: '+(LAST_ERR||'unknown error'),'error');b.disabled=false;b.textContent='Void';}
      };
    });
    invHost.querySelectorAll('button[data-invreopen]').forEach(b=>{
      b.onclick=async()=>{
        b.disabled=true; b.textContent='Reopening…';
        const r=await api('/admin/invoices/'+encodeURIComponent(b.getAttribute('data-invreopen')),{method:'PUT',body:JSON.stringify({status:'pending'})});
        if(r){showMsg('Invoice reopened','success');drawInvoices();}
        else{showMsg('Could not reopen: '+(LAST_ERR||'unknown error'),'error');b.disabled=false;b.textContent='Reopen';}
      };
    });
    const planSel=invHost.querySelector('#inv_new_plan');
    const amtEl=invHost.querySelector('#inv_new_amount');
    if(planSel&&amtEl)planSel.onchange=()=>{
      const opt=planSel.options[planSel.selectedIndex];
      const p=opt?String(opt.getAttribute('data-price')||''):'';
      if(p&&!(Number(amtEl.value)>0))amtEl.value=Number(p).toFixed(2);
    };
    const addBtn=invHost.querySelector('#inv_add');
    if(addBtn)addBtn.onclick=async()=>{
      const account=(invHost.querySelector('#inv_new_account').value||'').trim();
      const plan=(planSel?planSel.value:'').trim();
      const amount=(amtEl?amtEl.value:'').trim();
      const dueV=(invHost.querySelector('#inv_new_due').value||'').trim();
      if(!account){showMsg('Choose the workspace this invoice is for','error');return;}
      if(!plan){showMsg('Choose the plan this invoice covers','error');return;}
      if(!(Number(amount)>0)){showMsg('Enter an amount above zero','error');return;}
      addBtn.disabled=true; addBtn.textContent='Raising…';
      const r=await api('/admin/invoices',{method:'POST',body:JSON.stringify({account_id:account,plan_id:plan,amount:amount,due_date:dueV})});
      if(r){showMsg('Invoice raised — the customer sees it on their Plan screen','success');drawInvoices();}
      else{showMsg('Could not raise it: '+(LAST_ERR||'unknown error'),'error');addBtn.disabled=false;addBtn.textContent='Raise invoice';}
    };
  };
  drawInvoices();
}

function renderCheckoutSessions(c){
  c.innerHTML='<div class="card"><h2 class="text-xl font-bold mb-1">Checkout Sessions</h2>'
   +'<p class="text-xs text-gray-400 mb-4">Read-only history of this account\'s checkout sessions (GET /checkout/sessions). Amounts are echoed exactly as the server formats them.</p>'
   +'<div id="csdata"><p class="text-gray-400 text-sm">Loading...</p></div></div>';
  api('/checkout/sessions').then(d=>{
    const el=c.querySelector('#csdata');if(!el)return;
    const items=(d&&d.sessions)||[];
    if(!items.length){el.innerHTML='<p class="text-gray-400 text-sm">No checkout sessions yet.</p>';return}
    el.innerHTML='<table class="table"><thead><tr><th>Provider</th><th>Type</th><th>Amount</th><th>Status</th><th>Created</th><th>Session</th></tr></thead><tbody>'
     +items.map(s=>'<tr><td>'+String(s.provider_type||'-')+'</td><td>'+String(s.purchasable_type||'-')+'</td>'
       +'<td>'+String(s.amount==null?'-':s.amount)+' '+String(s.currency||'')+'</td>'
       +'<td><span class="badge">'+String(s.status||'-')+'</span></td>'
       +'<td class="text-xs text-gray-400">'+(s.created_at?(()=>{const d=new Date(s.created_at);return isNaN(d.getTime())?String(s.created_at):d.toLocaleString()})():'')+'</td>'
       +'<td class="text-xs text-gray-400">'+String(s.id||'').slice(0,8)+'</td></tr>').join('')+'</tbody></table>';
  });
}

// --- Integration destination values (GET /integration-destinations) ---------------------------
// The provider / action / destination-type lists come from the destination CATALOGUE route
// GET /integration-destinations: its 3-level cascade (no params -> providers, ?provider= ->
// actions, ?provider=&action= -> destination types) is exactly the shape this panel needs.
// Before kanban t_92388cf3 all three lists were hardcoded here (3 providers, 3-3-2 types), so the
// panel could not reach catalogue tuples /values DOES serve — e.g. coreswift / add_note / category.
// The value lookup itself is unchanged: GET /integration-destinations/values?provider=&
// destination_type= answers 400 unless BOTH params are present, so Load stays disabled until a
// destination type is picked.
