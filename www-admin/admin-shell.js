"use strict";
const API='/api/v1';

// ── Mode-split navigation styles (David fleet rule 2026-12-15) ─────────────────────────────────
// The nav's CSS lives beside the nav's renderer (this module), not inline in the shell, so a shell
// edit is never the blast radius for a nav change (modularity gate, kanban t_9744c573). Injected once
// at boot; the light rules use the console's light palette, the dark rules flip via `data-theme`.
(function(){
  var css = [
    ".mode-switch{display:flex;background:#eef2f6;border:1px solid #e5e7eb;border-radius:8px;margin:0 12px 10px;padding:3px;gap:3px}",
    ".mode-switch-btn{flex:1;padding:6px 8px;font-size:12px;font-weight:600;border:none;background:transparent;color:#64748b;border-radius:6px;cursor:pointer;transition:all .12s}",
    ".mode-switch-btn:hover{color:#374151}",
    ".mode-switch-btn.active{background:#fff;color:#2563eb;box-shadow:0 1px 2px rgba(0,0,0,.08)}",
    ".section-title{padding:10px 16px 4px;font-size:10px;font-weight:700;letter-spacing:.06em;text-transform:uppercase;color:#94a3b8}",
    ".nav-item{display:block;width:100%;text-align:left;padding:7px 16px;font-size:13px;color:#475569;cursor:pointer;border:none;background:none;border-radius:6px;transition:all .1s}",
    ".nav-item:hover{background:#f3f4f6;color:#111827}",
    ".nav-item.active{background:#eff6ff;color:#2563eb;font-weight:600}",
    ".pillar-header{display:flex;width:100%;align-items:center;justify-content:space-between;padding:9px 16px;font-size:13px;font-weight:600;color:#374151;cursor:pointer;border:none;background:none;border-radius:6px;transition:all .1s}",
    ".pillar-header:hover{background:#f3f4f6}",
    ".pillar-header.open{color:#111827}",
    ".pillar-label{flex:1;text-align:left}",
    ".pillar-caret{font-size:10px;color:#94a3b8;margin-left:6px}",
    ".pillar-empty{padding:6px 16px 10px 28px;font-size:12px;color:#94a3b8}",
    ".avatar-btn{display:block;width:100%;padding:0;border:none;background:none;cursor:pointer;text-align:left;border-radius:8px}",
    ".avatar-btn:hover{background:#f3f4f6}",
    ".avatar-menu{position:absolute;left:8px;right:8px;top:100%;z-index:30;background:#fff;border:1px solid #e5e7eb;border-radius:8px;box-shadow:0 8px 24px rgba(0,0,0,.12);padding:4px;margin-top:2px}",
    ".avatar-menu-item{display:block;width:100%;text-align:left;padding:8px 10px;font-size:13px;color:#374151;border:none;background:none;border-radius:6px;cursor:pointer}",
    ".avatar-menu-item:hover{background:#f3f4f6}",
    'html[data-theme="dark"] .mode-switch{background:var(--surface-1);border-color:var(--line)}',
    'html[data-theme="dark"] .mode-switch-btn{color:var(--muted)}',
    'html[data-theme="dark"] .mode-switch-btn:hover{color:var(--ink)}',
    'html[data-theme="dark"] .mode-switch-btn.active{background:var(--surface-2);color:var(--accent);box-shadow:none}',
    'html[data-theme="dark"] .section-title{color:var(--muted)}',
    'html[data-theme="dark"] .nav-item{color:var(--muted)}',
    'html[data-theme="dark"] .nav-item:hover{background:var(--surface-2);color:var(--ink)}',
    'html[data-theme="dark"] .nav-item.active{background:var(--accent-soft);color:var(--accent)}',
    'html[data-theme="dark"] .pillar-header{color:var(--muted)}',
    'html[data-theme="dark"] .pillar-header:hover{background:var(--surface-2);color:var(--ink)}',
    'html[data-theme="dark"] .pillar-header.open{color:var(--ink)}',
    'html[data-theme="dark"] .pillar-caret{color:var(--muted)}',
    'html[data-theme="dark"] .pillar-empty{color:var(--muted)}',
    'html[data-theme="dark"] .avatar-btn:hover{background:var(--surface-2)}',
    'html[data-theme="dark"] .avatar-menu{background:var(--surface-3);border-color:var(--line);box-shadow:var(--shadow-2)}',
    'html[data-theme="dark"] .avatar-menu-item{color:var(--ink)}',
    'html[data-theme="dark"] .avatar-menu-item:hover{background:var(--surface-2)}'
  ].join("\n");
  var st = document.createElement('style');
  st.id = 'ws-nav-css';
  st.textContent = css;
  document.head.appendChild(st);
})();


let TOKEN=localStorage.getItem('ws_token')||'';
// kanban t_32a0f1f9 — the Admin Guide footer markup lives in the served shell (index.html
// #console-nav-footer) so the admin index carries the door as BYTES and not only as JS that a grep
// cannot see. Detach it once at boot: it must never paint on the sign-in screen, and renderApp() wipes
// document.body on every render, so this reference keeps the node alive and sidebar() re-appends it.
const GUIDE_FOOTER_NODE=document.getElementById('console-nav-footer');
if(GUIDE_FOOTER_NODE&&GUIDE_FOOTER_NODE.parentNode) GUIDE_FOOTER_NODE.parentNode.removeChild(GUIDE_FOOTER_NODE);
// Active impersonation: {admin_token, tenant_id, user_name, expires_at}. While set, TOKEN is the
// tenant-scoped 15-minute JWT POST /impersonate minted, so every panel call acts as that
// tenant. Stop calls POST /stop-impersonation for real and restores the admin token.

let IMPERSONATION=null;
// The console holds TWO sessions during a support call and they are stored in two places on purpose:
// `localStorage['ws_token']` is the OPERATOR's own sign-in (line 37 — the only thing login() writes,
// a day long), and the tenant's 15-minute impersonation token lives under its OWN sessionStorage
// keys together with the record the banner needs. Measured live 2026-10-16 (audit ws-imp-reload,
// card t_b44d6384): the tenant token used to exist in the `TOKEN` variable ONLY, so a page reload —
// or ANY navigation, since this console has no client-side routing — silently dropped the support
// session: banner and Stop control went with it and the console quietly became the operator again,
// with no notice and no way back to the tenant except re-impersonating. A reload now re-adopts the
// parked session, and every path that ends a session (Log Out, a 401, a failed identity read)
// clears BOTH halves, so the tenant half can never outlive the operator's sign-out (the FunnelSwift
// class: a parked token one click from restoring a session that was supposed to be over).

const IMP_TOKEN_KEY='ws_impersonation_token', IMP_REC_KEY='ws_impersonation';

function readParkedImpersonation(){
  try{
    const t=sessionStorage.getItem(IMP_TOKEN_KEY)||'';
    const r=JSON.parse(sessionStorage.getItem(IMP_REC_KEY)||'null');
    if(!t||!r||!r.tenant_id)return null;
    // The record carries the server's own expires_in, so an expired support session is not a
    // session: it is never adopted, it is dropped.
    if(!(Number(r.expires_at)>Math.floor(Date.now()/1000)))return null;
    return {token:t,rec:r};
  }catch(e){return null}
}

function clearImpersonation(){
  try{sessionStorage.removeItem(IMP_TOKEN_KEY);sessionStorage.removeItem(IMP_REC_KEY)}catch(e){}
  IMPERSONATION=null;
}
// The ONE way a session ends. Every caller goes through it: the Log Out control, api()'s 401 arm
// and a failed identity read. Nothing the console holds may still be live after a sign-out.

function clearSession(){
  TOKEN='';ME=null;
  try{localStorage.removeItem('ws_token')}catch(e){}
  clearImpersonation();
  renderLogin();
}
// Adopt a parked support session. boot() calls this only once the OPERATOR's own /auth/me has been
// read, so a parked tenant token can never stand alone in front of a dead operator session.

function adoptImpersonation(){
  const had=!!sessionStorage.getItem(IMP_REC_KEY);
  const parked=readParkedImpersonation();
  if(!parked){if(had)clearImpersonation();return false}
  const own=localStorage.getItem('ws_token')||'';
  if(!own){clearImpersonation();return false}
  IMPERSONATION={admin_token:own,tenant_id:parked.rec.tenant_id,user_name:parked.rec.user_name,
    expires_at:parked.rec.expires_at};
  TOKEN=parked.token;
  return true;
}
// This account's own /auth/me payload, read once per page load. It carries `perm_is_super_admin`,
// the SAME flag the backend's admin middleware enforces, so the console can stop showing the
// operator-only Admin tab to a tenant user whose calls under it would all answer 403.

let ME=null;

function showAdminTab(){return !!(ME&&ME.perm_is_super_admin)&&!IMPERSONATION;}

let app={tab:'dashboard',sub:'overview',data:{},openTickets:0,mode:'workspace',avatarOpen:false,pillarOpen:null};
// Last failed request's server message. api() otherwise swallows the body (returns null),
// so a refused write (e.g. the 403 on surface CRUD for non-admins, or the Duplicate slug
// error) had no way to reach the operator. showForm surfaces this on failure.

let LAST_ERR='';

/* Provider-preset destinations. GET /provider-presets carries a `base_url` per preset, and for the
   platform's OWN destinations that value is LOOPBACK: measured live 2026-10-15, `coreswift` and
   `coreswift_crm` are `http://localhost:8084` (the CoreSwift hub this app pushes into, read from its
   CORESWIFT_URL) and `n8n` is `http://localhost:5678`. Those are the addresses the SERVER dials —
   neither reachable nor owned by the operator choosing a preset — so printing them in the picker
   named the destination in terms useless to the person picking it (the sibling consoles mask the
   same class: kanban t_ff1f0d6b on FunnelSwift, b76f8e1 on ADASwift). A public base_url still
   prints; an internal one is named instead of quoted. */

function publicBase(u){
  const s=String(u==null?'':u).trim();
  if(!s)return '';
  return /^https?:\/\/(localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1\]|host\.docker\.internal|[A-Za-z0-9_-]+\.internal|10\.[0-9]|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.)/i.test(s)?'':s;
}

function presetLabel(p){
  const pub=publicBase(p&&p.base_url);
  const where=pub?' — '+escHtml(pub):((p&&p.base_url)?' — in-platform':'');
  return escHtml((p&&p.name)||'')+' ('+escHtml((p&&p.key)||'')+')'+where;
}

async function api(path,opts={}){
  const h={...opts.headers,'Content-Type':'application/json'};
  if(TOKEN)h['Authorization']='Bearer '+TOKEN;
  const r=await fetch(API+path,{...opts,headers:h});
  if(r.status===401){
    // A refused TENANT session falls back to the operator's own sign-in instead of ending it: the
    // support token lasts 15 minutes, the operator's a day. Any other 401 ends the session whole.
    const own=IMPERSONATION?(localStorage.getItem('ws_token')||''):'';
    if(own){clearImpersonation();TOKEN=own;renderPage();showMsg('The support session ended; you are back as yourself','error');return null}
    clearSession();return null;
  }
  if(!r.ok){
    let msg='HTTP '+r.status;
    try{const j=await r.json();msg=(j&&(j.message||(typeof j.error==='string'&&j.error)))||msg;}catch(e){}
    LAST_ERR=String(msg);
    return null;
  }
  if(r.status===204)return null;
  LAST_ERR='';
  return r.json();
}

async function loadMe(){
  // One read of who we are, so the sidebar knows whether the Admin tab is ours. api() answers null
  // (and switches to the login screen) on a 401.
  const r=await api('/auth/me');
  if(r&&r.user)ME=r.user;
}

// Sign in. Returns `{ok:true}` on success, or `{ok:false, message}` carrying the SERVER's own
// sentence ("Invalid credentials") for the caller to print. Measured live 2026-11-05: the old
// version raised a browser `alert('Login failed')` and threw the server's sentence away, so an
// operator who mistyped their password got a modal dialog that named nothing.

async function login(email,pw){
  const r=await fetch(API+'/auth/login',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({email,password:pw})});
  if(!r.ok){
    let message='Login failed';
    try{const d=await r.json();if(d&&d.message)message=d.message}catch(e){}
    return {ok:false,message};
  }
  const d=await r.json();
  TOKEN=d.access_token||'';
  localStorage.setItem('ws_token',TOKEN);
  // A fresh sign-in starts with no support session: anything parked belongs to the session that
  // just ended, and `ws_token` is about to point at a different operator's day.
  clearImpersonation();
  await loadMe();
  renderApp();
  return {ok:true};
}

// Signing out ends EVERY session this console holds — the operator's own and a parked support
// session — through the one clearSession() the other ending paths use too.

function logout(){clearSession()}

function h(tag,props={},...children){
  const el=document.createElement(tag);
  Object.entries(props).forEach(([k,v])=>{
    if(k==='className')el.className=v;
    else if(k.startsWith('on'))el[k.toLowerCase()]=v;
    else el.setAttribute(k,v);
  });
  children.forEach(c=>{if(typeof c==='string')el.appendChild(document.createTextNode(c));else if(c)el.appendChild(c)});
  return el;
}

function showMsg(msg,type='info'){
  // THE TOAST HOST LIVES ON <html>, NOT ON <body> (measured 2026-11-12, real Chromium click):
  // every screen render starts with `document.body.innerHTML=''` (renderApp/renderLogin), so a
  // message appended to the body was wiped in the SAME tick as the save that produced it. Measured
  // on Email Branding: the save answered 200 and the operator saw nothing — no "saved", no warning,
  // no error. Four surfaces re-render immediately after saying their piece (Profile saved, Email
  // branding saved, Logo uploaded, Logo removed), and any future panel that re-renders would have
  // the same hole. A host on <html> survives every render; it is created once and reused, and it
  // takes itself away when the last message expires so nothing is left on the page.
  let host=document.getElementById('toast-host');
  if(!host){
    host=document.createElement('div');
    host.id='toast-host';
    host.className='fixed top-4 right-4 z-50 flex flex-col items-end gap-2';
    document.documentElement.appendChild(host);
  }
  const el=h('div',{className:'px-4 py-3 rounded-lg text-white text-sm font-semibold shadow '+(type==='error'?'bg-red-600':'bg-green-600')},msg);
  el.setAttribute('role','status');
  host.appendChild(el);
  setTimeout(()=>{el.remove();if(host&&!host.children.length)host.remove();},3000);
}

function renderLogin(){
  document.body.innerHTML='';
  const div=h('div',{className:'flex items-center justify-center min-h-screen bg-gray-100'});
  const box=h('div',{className:'card w-full max-w-sm'});
  box.innerHTML=`
    <h1 class="text-2xl font-bold mb-6 text-center text-gray-800">WorkflowSwift Admin</h1>
    <input id="le" class="input mb-3" placeholder="Email" autocomplete="username" aria-label="Email">
    <input id="lp" class="input mb-4" type="password" placeholder="Password" aria-label="Password">
    <button id="lb" class="btn btn-primary w-full">Log In</button>
    <p class="text-center mt-3"><a href="https://app.workflowswift.com/forgot-password.html" class="text-sm text-blue-600 hover:underline">Forgot password?</a></p>
    <p id="err" class="text-red-500 text-sm mt-3 hidden text-center"></p>
  `;
  // Sign-in is one guarded submit for BOTH input methods: the button, and Enter from either field.
  // Measured live 2026-11-05: the fields were bare <input>s with no key handler, so Enter posted
  // NOTHING (0 requests) and a user who typed their email and pressed Enter saw no reaction at all.
  // `busy` is the double-submit guard the button used to lack, so a held key cannot post twice.
  const le=box.querySelector('#le'), lp=box.querySelector('#lp'), lb=box.querySelector('#lb'), er=box.querySelector('#err');
  let busy=false;
  const submit=async()=>{
    if(busy)return;
    er.className='text-red-500 text-sm mt-3 hidden text-center'; er.textContent='';
    // Enter with no password is a user mid-typing, not a sign-in attempt: say what is missing and
    // put the cursor in the field instead of spending a request on a 401.
    if(!lp.value){ er.className='text-red-500 text-sm mt-3 text-center'; er.textContent='Enter your password'; lp.focus(); return; }
    busy=true; lb.disabled=true; lb.textContent='Signing in\u2026';
    let res;
    try { res=await login(le.value.trim(), lp.value); }
    catch(e) {
      // A blocked or dead network makes fetch throw instead of answering: without this the busy
      // guard above left the button disabled on "Signing in…" for ever with no message at all
      // (measured live 2026-11-05 with the login POST aborted: buttonDisabled=true, errText="").
      res={ok:false,message:'Cannot reach the server — check your connection and try again.'};
    }
    busy=false; lb.disabled=false; lb.textContent='Log In';
    if(!res.ok || !TOKEN){
      er.className='text-red-500 text-sm mt-3 text-center';
      er.textContent=res.ok?'Login failed':res.message;
      lp.value=''; lp.focus();
    }
  };
  lb.onclick=submit;
  const onKey=(e)=>{ if(e.key==='Enter'){ e.preventDefault(); submit(); } };
  le.onkeydown=onKey; lp.onkeydown=onKey;
  le.focus();
  div.appendChild(box);
  document.body.appendChild(div);
}

// ── WORKSPACES (kanban B203) ───────────────────────────────────────────────────────────────────
// `src/workspaces/` serves list / create / rename / set-default / remove / switch. The console
// listed and created them and nothing else, so four doors had no caller — the fleet's own rule is
// that a backend route with no UI is a defect. The session token carries `wsid`, so the ACTIVE
// workspace is read from the token, never guessed.

let WS_CACHE = null;      // [{id,name,is_default}] — refreshed after every mutation

let WS_CUR = '';          // wsid from the current token

function wsCurId(){
  try{
    const part=String(TOKEN||'').split('.')[1]; if(!part) return '';
    const claims=JSON.parse(atob(part.replace(/-/g,'+').replace(/_/g,'/')));
    return claims&&claims.wsid?String(claims.wsid):'';
  }catch(e){return ''}
}

function wsSanity(){ WS_CUR = wsCurId(); return WS_CUR; }

async function wsLoad(){
  const d=await api('/workspaces');
  WS_CACHE = d&&Array.isArray(d.workspaces)?d.workspaces:[];
  wsSanity();
  return WS_CACHE;
}

async function wsSwitchTo(id){
  const r=await api('/workspaces/'+encodeURIComponent(id)+'/switch',{method:'POST'});
  if(!r||!r.token){ showMsg('Could not switch workspace: '+(LAST_ERR||'no token returned'),'error'); return; }
  TOKEN=r.token;
  localStorage.setItem('ws_token',TOKEN);
  // the account's own read and every list belong to the workspace we just left
  WS_CACHE=null;
  try{ await loadMe(); }catch(e){}
  await wsLoad();
  showMsg('Switched workspace','success');
  renderApp();
}
// The two-level switcher: the account is the session, the workspace is what every screen shows.

async function wsPaintSwitcher(){
  const box=document.getElementById('ws-switch-box');
  if(!box) return;
  if(!WS_CACHE){ try{ await wsLoad(); }catch(e){ WS_CACHE=[]; } }
  box.innerHTML='';
  if(!WS_CACHE||!WS_CACHE.length) return;
  const cur=wsSanity()||((WS_CACHE.find(w=>w.is_default)||{}).id||'');
  const sel=h('select',{className:'input',id:'ws-switcher-select',style:'padding:6px 8px;font-size:13px',
    title:'Switch the console to another workspace',
    onchange:(e)=>{ const v=e.target.value; if(v&&v!==wsCurId()) wsSwitchTo(v); }},
    ...WS_CACHE.map(w=>h('option',{value:w.id,selected:(String(w.id)===String(cur))?'':'selected'},w.name+(w.is_default?' (default)':''))));
  box.appendChild(h('div',{style:'font-size:11px;text-transform:uppercase;letter-spacing:.4px;color:#94a3b8;margin-bottom:4px'},'Workspace'));
  box.appendChild(sel);
  box.appendChild(h('button',{className:'btn btn-sm btn-ghost',type:'button',style:'margin-top:6px;width:100%','data-ws-manage':'1',
    onclick:()=>{ app.tab='automation'; app.sub='workspaces'; renderApp(); }},'Manage workspaces'));
}

function renderApp(){
  // kanban t_ws-nav-top — clicking any tab/sub/pillar scrolls the page to the TOP (the console
  // scrolls the window, not an inner panel, so a deep table left the next screen scrolled halfway).
  window.scrollTo(0,0);
  document.body.innerHTML='';
  // kanban t_b92fbd43 — below 820px the sidebar is an off-canvas drawer (CSS .sidebar/.main).
  // Any action taken inside it closes the drawer, so a tap on a tab/sub does not leave the panel
  // covering the screen it just opened.
  const sb=h('div',{className:'sidebar'},sidebar());
  sb.addEventListener('click',e=>{if(e.target.closest('button,a'))sb.classList.remove('open')});
  document.body.appendChild(sb);
  document.body.appendChild(h('button',{className:'nav-toggle',type:'button','aria-label':'Menu',
    onclick:()=>sb.classList.toggle('open')},'\u2630'));
  const main=h('div',{className:'main'},content());
  if(IMPERSONATION)main.insertBefore(impersonationBanner(),main.firstChild);
  document.body.appendChild(main);
  if(window.inlineGuidePage)window.inlineGuidePage(app.tab+':'+app.sub);
  mountFeedbackFab();
  if(TOKEN&&!IMPERSONATION) wsPaintSwitcher();
}

function impersonationBanner(){
  const b=h('div',{className:'card'});
  b.style.borderLeft='4px solid #f59e0b';b.style.background='#fffbeb';b.style.marginBottom='16px';
  const row=h('div',{className:'flex items-center justify-between gap-3'});
  const left=h('div',{});
  left.appendChild(h('strong',{},'Impersonating '+(IMPERSONATION.user_name||IMPERSONATION.tenant_id)));
  left.appendChild(h('span',{className:'text-xs text-gray-500 ml-2'},
    'tenant '+IMPERSONATION.tenant_id+' \u00b7 token expires '+(IMPERSONATION.expires_at?new Date(IMPERSONATION.expires_at*1000).toLocaleTimeString():'-')));
  row.appendChild(left);
  row.appendChild(h('button',{className:'btn btn-sm btn-danger',onclick:stopImpersonation},'Stop impersonation'));
  b.appendChild(row);
  return b;
}

async function startImpersonation(tenantId){
  if(!tenantId)return showMsg('This row has no tenant id','error');
  if(!confirm('Start impersonating tenant '+tenantId+'? The panel will act as that tenant.'))return;
  const r=await api('/impersonate',{method:'POST',body:JSON.stringify({tenant_id:tenantId})});
  if(!r||!r.impersonation_token){showMsg('Impersonate failed: '+(LAST_ERR||'no token returned'),'error');return}
  IMPERSONATION={admin_token:TOKEN,tenant_id:r.tenant_id,user_name:r.user_name,
    expires_at:Math.floor(Date.now()/1000)+(r.expires_in||900)};
  // PARK the tenant session before the panel acts as it. `ws_token` is left alone: it is the
  // operator's OWN sign-in and is the way back (Stop restores it, and a reload needs it to prove an
  // operator session is still behind the parked one).
  try{
    sessionStorage.setItem(IMP_TOKEN_KEY,r.impersonation_token);
    sessionStorage.setItem(IMP_REC_KEY,JSON.stringify({tenant_id:r.tenant_id,user_name:r.user_name,
      expires_at:IMPERSONATION.expires_at}));
  }catch(e){}
  TOKEN=r.impersonation_token;
  showMsg('Impersonating '+(r.user_name||r.tenant_id));
  renderPage();
}

async function stopImpersonation(){
  const was=IMPERSONATION?(IMPERSONATION.user_name||IMPERSONATION.tenant_id):'tenant';
  // Restore the admin token FIRST: the stop call must go out as the admin, not as the
  // short-lived impersonation token the server just minted. The operator's session is the one this
  // console keeps in `ws_token`, so the way back survives a reload that dropped the in-memory copy.
  const own=(IMPERSONATION&&IMPERSONATION.admin_token)||localStorage.getItem('ws_token')||'';
  if(own)TOKEN=own;
  // The tenant session is over BEFORE the call, so a refused stop cannot leave it parked (and a
  // reload can never resurrect it).
  clearImpersonation();
  const r=await api('/stop-impersonation',{method:'POST',body:JSON.stringify({})});
  showMsg(r?('Stopped impersonating '+was):('Stop failed: '+(LAST_ERR||'request failed')),r?undefined:'error');
  renderPage();
}
window.startImpersonation=startImpersonation;

// kanban t_zz-tickets — the slug a sub-item's panel actually matches. `content()` compares
// app.sub against the SLUG ('tickets', 'all-workflows'), but the TAB button used to store the
// sub's LABEL ('Tickets', 'All Workflows') in app.sub — so clicking any sidebar tab rendered an
// EMPTY panel until the operator clicked the sub-item underneath it. Measured live 2026-10-14:
// click '🎫 Support' -> main innerHTML length 11, 0 `.card`, no + Add; click 'Tickets' -> the
// panel. Same for '⚙️ Workflows' -> 'All Workflows'. One slug function, used by both callers.

const subSlug=s=>s.toLowerCase().replace(/\s+&?\s*/g,'-').replace(/[^a-z0-9-]/g,'');

// Panes that belong to the PLATFORM operator even though they sit under a tenant tab: hidden from a
// tenant in the sidebar and refused by a defence-in-depth pane below. `Payments` is the gateway
// configuration the operator manages; `Bridge` reads /opt/ai-bridge — the platform-wide AI queue,
// which no account owns (kanban t_9aee74f9; its two listings answer 403 to anything but the
// operator flag). A tenant opening either used to get a raw 403 from the API and an empty card.

const OPERATOR_ONLY_SUBS=new Set(['Payments','Bridge']);

function subLabel(t,s){const tab=tabs.find(x=>x.id===t);if(!tab)return '';const hit=tab.subs.find(x=>subSlug(x)===s);return hit||''}

const tabs=[
  {id:'dashboard',label:'📊 Dashboard',subs:['Overview','Brand Monitor','Competitor Watch','Prospecting']},
  {id:'workflows',label:'⚙️ Workflows',subs:['All Workflows','Instances','Templates','Renditions']},
  {id:'automation',label:'🤖 Automation',subs:['Automations','Agents','Workspaces']},
  {id:'crm',label:'👥 CRM',subs:['Leads']},
  {id:'tags',label:'🏷️ Tags & Labels',subs:['Tags','Tag Groups']},
  {id:'integrations',label:'🔌 Integrations',subs:['Integration Targets','Destination Values','Provider Keys','CoreSwift Sync','API Keys','MCP','n8n Proxy','Bridge']},
  {id:'support',label:'🎫 Support',subs:['Tickets']},
  {id:'profile',label:'👤 Profile & Account',subs:['My Profile','Team','Plans & Credits','Email Branding','Invoices','Payments','Checkout Sessions']},
  {id:'comms',label:'📧 Communications',subs:['Webhooks']},
  {id:'admin',label:'🛠️ Admin',subs:['Usage','Settings','Users','Accounts','Portfolio Companies','Plans','Feature Definitions','Plan Requests','Credit Packs','Surfaces','Email Templates','Template Library','Industry Sources','Onboarding','Site Config','Feedback']},
];

// ── Mode-split navigation (David fleet rule 2026-12-15) ─────────────────────────────────────────
// The console menu is a MODE SWITCHER, not a stacked split. `USER_MENU` is the flat, three-section
// list every signed-in user sees — Overview (daily) / Workspace & Brand / Developer & Account — and
// the Admin mode is an accordion of six pillars. Every item is a [tabId, subLabel] pair — the SAME
// keys `content()` dispatches on — so the nav is a pure re-arrangement of `tabs`, never a second
// source of truth. "My Profile" moved to the avatar menu; "Payments"/"Bridge" are operator-only and
// live under the Admin pillars. "Loyalty & Rewards" is present but empty: this app has no loyalty or
// rewards module (no route, no table), so the pillar shows all six and says so rather than skipping.
const USER_MENU=[
  {section:'Overview (daily)',items:[
    ['dashboard','Overview'],['workflows','Instances'],['support','Tickets'],
  ]},
  {section:'Workspace & Brand',items:[
    ['workflows','All Workflows'],['workflows','Renditions'],
    ['automation','Automations'],['automation','Agents'],['automation','Workspaces'],
    ['crm','Leads'],['tags','Tags'],['tags','Tag Groups'],
    ['dashboard','Brand Monitor'],['dashboard','Competitor Watch'],['dashboard','Prospecting'],
    ['profile','Email Branding'],['profile','Team'],
  ]},
  {section:'Developer & Account',items:[
    ['integrations','API Keys'],['integrations','Provider Keys'],
    ['integrations','Integration Targets'],['integrations','Destination Values'],
    ['integrations','CoreSwift Sync'],['integrations','MCP'],['integrations','n8n Proxy'],
    ['comms','Webhooks'],['profile','Plans & Credits'],['profile','Invoices'],['profile','Checkout Sessions'],
  ]},
];

const ADMIN_MENU=[
  {pillar:'Overview & Ops',items:[
    ['admin','Usage'],['admin','Settings'],['admin','Plan Requests'],['admin','Onboarding'],
  ]},
  {pillar:'Campaigns & Engagement',items:[
    ['admin','Email Templates'],['admin','Template Library'],['admin','Surfaces'],
  ]},
  {pillar:'Loyalty & Rewards',items:[]},
  {pillar:'Audience & Comms',items:[
    ['admin','Industry Sources'],['admin','Feedback'],
  ]},
  {pillar:'Tenants & Billing',items:[
    ['admin','Users'],['admin','Accounts'],['admin','Plans'],['admin','Credit Packs'],
    ['admin','Portfolio Companies'],['profile','Payments'],
  ]},
  {pillar:'System & Support',items:[
    ['admin','Feature Definitions'],['admin','Site Config'],['integrations','Bridge'],
  ]},
];

// LIBRARY — a TOP-LEVEL section (David fleet rule 2026-12-15), not a pillar and not a workspace
// list item. Tabs are per-app; WorkflowSwift's are Legal (the shared fleet tab) + Templates (this
// app's own library material). Rendered in BOTH modes, below the mode switcher, above the menus.
const LIBRARY_MENU=[
  ['library','Legal'],['library','Templates'],
];

function sidebar(){
  const nav=h('div',{className:'py-4'});
  nav.appendChild(h('div',{className:'px-4 py-2 text-lg font-bold text-gray-800'},'WorkflowSwift'));
  nav.appendChild(h('div',{className:'px-4 text-xs text-gray-400 mb-4'},'Admin Dashboard'));
  // ── Who is signed in, and on which plan ──────────────────────────────────────────────────────
  // The sidebar carried only the product name and the nav, so an operator could be signed in and
  // still not see their own name or the workspace's tier without opening My Profile / My Plan.
  // Both come from the ONE reader this console already has: `ME` (GET /auth/me, read at boot and
  // again inside login() BEFORE the first render, so the very first paint after signing in is
  // correct). The badge paints the REAL plan name — never the raw role word ("User"), and an em
  // dash when no tier was read rather than an invented "Free": telling a paying workspace it is on
  // Free because a read failed is a false statement about what they bought. While a SUPPORT session
  // is open the token belongs to the customer, so the block names THAT account and says so instead
  // of claiming the operator's own tier for someone else's data.
  (()=>{
    const imp=IMPERSONATION||null;
    const me=ME||{};
    const meName=imp?String(imp.user_name||'Customer account'):String(me.name||me.email||'Account');
    const mePlan=imp?'':String(me.plan_name==null?'':me.plan_name).trim();
    const av=h('div',{style:'width:28px;height:28px;border-radius:50%;background:#4f46e5;color:#fff;display:flex;align-items:center;justify-content:center;font-weight:600;font-size:12px;flex-shrink:0'},(meName.charAt(0)||'?').toUpperCase());
    const meAssigned=!!(me&&me.plan_assigned);
    const mePlanTxt=!mePlan?'\u2014':(meAssigned?mePlan:'No plan chosen \u2014 running on '+mePlan);
    const sub=imp?'Support session':mePlanTxt;
    // AVATAR MENU (David fleet rule 2026-12-15): "Profile" lives HERE, not in the nav. The account
    // block is the one click that opens it — My Profile + Log Out. The name and plan still paint so
    // an operator always sees who they are and what tier the account is on.
    const wrap=h('div',{className:'mx-3 mb-3 px-2 pb-2',style:'border-bottom:1px solid #f1f5f9;position:relative'});
    wrap.appendChild(h('button',{type:'button',className:'avatar-btn',title:'Account menu','aria-haspopup':'menu','aria-expanded':app.avatarOpen?'true':'false',onclick:()=>{app.avatarOpen=!app.avatarOpen;renderApp()}},
      h('div',{className:'flex items-center gap-2'},
        av,
        h('div',{style:'min-width:0;text-align:left'},
          h('div',{id:'me-name',title:meName,style:'font-size:13px;font-weight:600;color:#1e293b;overflow:hidden;text-overflow:ellipsis;white-space:nowrap'},meName),
          h('div',{id:'me-plan',style:'margin-top:3px;font-size:11px;color:#475569'},sub)))));
    if(app.avatarOpen){
      const menu=h('div',{className:'avatar-menu'});
      menu.appendChild(h('button',{type:'button',className:'avatar-menu-item',onclick:()=>{app.avatarOpen=false;app.tab='profile';app.sub='my-profile';renderApp()}},'👤 My Profile'));
      menu.appendChild(h('button',{type:'button',className:'avatar-menu-item',onclick:logout},'🚪 Log Out'));
      wrap.appendChild(menu);
    }
    nav.appendChild(wrap);
  })();
  // ── MODE SWITCHER (David fleet rule 2026-12-15) ──────────────────────────────────────────────
  // A segmented toggle at the top of the sidebar, shown ONLY to the operator: a regular user never
  // sees it, and every /admin/* route still answers 403 to their session server-side (the toggle is
  // a convenience, never the guard). Each mode renders only its own menu.
  const isAdmin=showAdminTab();
  const mode=isAdmin?(app.mode||'workspace'):'workspace';
  if(isAdmin){
    const sw=h('div',{className:'mode-switch',role:'tablist','aria-label':'Console mode'});
    sw.appendChild(h('button',{type:'button',role:'tab','aria-selected':mode==='workspace'?'true':'false',className:'mode-switch-btn'+(mode==='workspace'?' active':''),onclick:()=>{app.mode='workspace';app.tab='dashboard';app.sub='overview';app.pillarOpen=null;renderApp()}},'My Workspace'));
    sw.appendChild(h('button',{type:'button',role:'tab','aria-selected':mode==='admin'?'true':'false',className:'mode-switch-btn'+(mode==='admin'?' active':''),onclick:()=>{app.mode='admin';app.tab='admin';app.sub='usage';app.pillarOpen=null;renderApp()}},'Admin'));
    nav.appendChild(sw);
  }
  // The workspace switcher is a WORKSPACE concern — it belongs to My Workspace, not the platform
  // Admin pillars. Filled asynchronously by wsPaintSwitcher().
  if(!IMPERSONATION&&mode==='workspace') nav.appendChild(h('div',{id:'ws-switch-box',className:'mx-3 mb-3','data-workspace-switcher':'1'}));
  // ── LIBRARY (top-level section, both modes) ────────────────────────────────────────────────
  // Legal is the shared fleet tab; Templates is this app's own library material. The section is
  // NOT a pillar and NOT a mode: it sits above the mode-specific menu so it is reachable from both.
  nav.appendChild(h('div',{className:'section-title'},'Library'));
  LIBRARY_MENU.forEach(([tid,label])=>{
    const sid=subSlug(label);
    nav.appendChild(h('button',{className:'nav-item'+(app.tab===tid&&app.sub===sid?' active':''),onclick:()=>{app.tab=tid;app.sub=sid;renderApp()}},label));
  });
  if(mode==='workspace'){
    // USER MENU — a FLAT list in three labelled sections, no accordion.
    USER_MENU.forEach(sec=>{
      nav.appendChild(h('div',{className:'section-title'},sec.section));
      sec.items.forEach(([tid,label])=>{
        const sid=subSlug(label);
        const item=h('button',{className:'nav-item'+(app.tab===tid&&app.sub===sid?' active':''),onclick:()=>{app.tab=tid;app.sub=sid;renderApp()}},label);
        // The waiting-count badge that used to ride the Support tab now rides the Tickets item.
        if(tid==='support'&&(app.openTickets||0)>0){
          item.appendChild(h('span',{id:'support-badge',className:'badge',style:'margin-left:6px;background:#fef3c7;color:#92400e',title:app.openTickets+(app.openTickets===1?' support request is':' support requests are')+' still waiting for an answer'},String(app.openTickets)));
        }
        nav.appendChild(item);
      });
    });
  }else{
    // ADMIN MENU — an accordion of six pillars, collapsed by default with the ACTIVE group open.
    // Every item is a [tabId, subLabel] pair into the same `tabs`/`content()` dispatch.
    const activeIdx=ADMIN_MENU.findIndex(p=>p.items.some(([tid,label])=>app.tab===tid&&app.sub===subSlug(label)));
    const openIdx=(typeof app.pillarOpen==='number')?app.pillarOpen:activeIdx;
    ADMIN_MENU.forEach((p,idx)=>{
      const open=idx===openIdx;
      nav.appendChild(h('button',{type:'button',className:'pillar-header'+(open?' open':''),'aria-expanded':open?'true':'false',onclick:()=>{app.pillarOpen=(openIdx===idx)?-1:idx;renderApp()}},
        h('span',{className:'pillar-label'},p.pillar),
        h('span',{className:'pillar-caret','aria-hidden':'true'},open?'▾':'▸')));
      if(open){
        if(!p.items.length){
          nav.appendChild(h('div',{className:'pillar-empty'},'Not applicable — WorkflowSwift has no '+(p.pillar.toLowerCase())+' module (no route, no table).'));
        }else{
          p.items.forEach(([tid,label])=>{
            const sid=subSlug(label);
            nav.appendChild(h('button',{className:'nav-item'+(app.tab===tid&&app.sub===sid?' active':''),onclick:()=>{app.tab=tid;app.sub=sid;renderApp()}},label));
          });
        }
      }
    });
  }
  // kanban t_06354530 / t_32a0f1f9 — the fleet guide standard: the console links its admin guide on
  // its OWN origin, and it is reachable from the console nav rather than merely served. The markup is
  // the node carried by the served shell (index.html #console-nav-footer), adopted here so the page
  // bytes and the rendered nav are the SAME single link — index.html is what a grep for the entry
  // point finds. The literal fallback keeps the link present if an older served index.html (one
  // published before the node existed) is ever served against this shell.
  if(GUIDE_FOOTER_NODE){ GUIDE_FOOTER_NODE.hidden=false; nav.appendChild(GUIDE_FOOTER_NODE); }
  else nav.insertAdjacentHTML('beforeend','<div class="px-4 mt-4"><a id="admin-guide-link" class="btn btn-ghost w-full" href="/admin-guide.html" style="text-decoration:none">📘 Admin Guide</a></div>');
  // Public Updates + Roadmap (kanban B209, t_2b4e36f9): one canonical URL fleet-wide. Literal
  // markup on purpose, so the served shell CARRIES the two hrefs as bytes for a grep to find.
  nav.insertAdjacentHTML('beforeend','<div class="px-4 mt-2"><a class="btn btn-ghost w-full" href="https://swiftsoftware.net/updates" target="_blank" rel="noopener" style="text-decoration:none">📣 Updates</a></div>');
  nav.insertAdjacentHTML('beforeend','<div class="px-4 mt-2"><a class="btn btn-ghost w-full" href="https://swiftsoftware.net/workflowswift-roadmap" target="_blank" rel="noopener" style="text-decoration:none">🗺️ Roadmap</a></div>');
  nav.insertAdjacentHTML('beforeend','<div class="px-4 mt-2"><a class="btn btn-ghost w-full" href="https://swiftsoftware.net/workflowswift-feedback" target="_blank" rel="noopener" style="text-decoration:none">💬 Feedback</a></div>');
  // Log Out moved to the avatar menu (David fleet rule 2026-12-15) — the account block is the one
  // place for account actions, so there is no second sign-out link cluttering the nav footer.
  return nav;
}

function content(){
  const c=h('div',{});
  const t=app.tab,s=app.sub;

  if(t==='dashboard'){
    if(s==='overview')renderDashboardOverview(c);
    else if(s==='brand-monitor')renderCRUD(c,'brand-monitor','Brand Monitor',['name','query','active'],'/dashboard/brand-monitor',false,[{label:'Results',fn:'brandMonitorResults'}]);
    else if(s==='competitor-watch')renderCRUD(c,'competitor-watch','Competitor',['name','url','active'],'/dashboard/competitor-watch',false);
    else if(s==='prospecting')renderCRUD(c,'prospecting','Prospect',['name','industry','status'],'/dashboard/prospecting',false,[{label:'Results',fn:'prospectingResults'}]);
  }else if(t==='workflows'){
    if(s==='all-workflows')renderCRUD(c,'workflows','Workflow',['name','status','created_at'],'/workflows');
    // kanban t_zz-tickets (instances arm) — measured live 2026-10-14 against this app's own API:
    // POST /instances answers 405 (the route table serves GET|PUT /instances/{id} only), so this
    // panel's + Add minted nothing; and `instance_handler::update_instance` reads ONLY
    // `req.get("status")`, so the default ['name'] Edit box prefilled the instance name and saved it
    // into a request field nothing looks at — a green 200 and no change. Edit now offers the one
    // field the route honours, and the create control is therefore withdrawn.
    else if(s==='instances')renderCRUD(c,'instances','Instance',['workflow_id','status','created_at'],'/instances',['status'],undefined,false,'/instances/export?format=csv');
    // Templates are HAND-WRITTEN, not renderCRUD (kanban t_be118f36). POST /templates REQUIRES
    // `steps: Vec<TemplateStep>`, and a flat text form cannot express a step list — which is why
    // `+ Add` was withdrawn. The panel now authors the steps WITH the template: renderTemplates.
    else if(s==='templates')renderTemplates(c);
    else if(s==='renditions')renderRenditions(c);
  }else if(t==='automation'){
    if(s==='automations')renderCRUD(c,'automations','Automation',['name','trigger_type','enabled'],'/automations');
    else if(s==='agents')renderCRUD(c,'agents','Agent',['name','provider','is_active'],'/agents',false);
    else if(s==='workspaces')renderWorkspaces(c);
  }else if(t==='crm'){
    if(s==='leads')renderCRUD(c,'leads','Lead',['name','status','source'],'/leads');
  }else if(t==='tags'){
    if(s==='tags')renderCRUD(c,'tags','Tag',['name','color'],'/tags',null,[{label:'Assign',fn:'assignTag'},{label:'Unassign',fn:'unassignTag'}]);
    else if(s==='tag-groups')renderCRUD(c,'tag-groups','Tag Group',['name','description'],'/tag-groups',['name','description']);
  }else if(t==='integrations'){
    if(s==='integration-targets')renderIntegrationTargets(c);
    else if(s==='destination-values')renderDestinationValues(c);
    else if(s==='provider-keys')renderProviderKeys(c);
    // CoreSwift Sync (kanban t_addbe2d6): the two-column field mapper — this account's lead/event
    // fields on the left, the destination's LIVE fields on the right — plus the lead-sync switch.
    else if(s==='coreswift-sync')renderCoreswiftSync(c);
    else if(s==='api-keys')renderApiKeys(c);
    // The fleet MCP server (hooks.swiftsoftware.net/mcp) already serves this app's data —
    // twelve read-only entity tools, scoped by the workspace's own API key. Every other
    // fleet console has a screen that names the endpoint and prints a ready config; this one
    // had none, so the operator had no way to discover the capability existed at all.
    else if(s==='mcp')renderMcp(c);
    else if(s==='n8n-proxy')renderN8N(c);
    else if(s==='bridge')renderBridge(c);
  }else if(t==='support'){
    // kanban t_zz-tickets — measured live 2026-10-14 against this app's own API: this panel's form
    // fields and its first COLUMN were written with a key the handler does not have. The row JSON
    // from GET|POST /tickets carries `subject` (never `title`), so the first column rendered BLANK
    // on every row; `handlers::tickets_handler::CreateInput` REQUIRES `subject`, so the console's
    // own Add body ({title,status,priority}) was refused 422 "missing field `subject`"; and
    // `UpdateInput` accepts {subject,description,status,priority} — a PUT of {"name":…} answered a
    // green 200 and changed NOTHING, because no field of that name exists and every column is
    // COALESCE'd against its current value. All three now use the API's real field names.
    // 2026-11-06: the OPERATOR answers customer tickets here. `/tickets` is tenant-scoped, so the
    // old CRUD showed only the operator's own workspace and could not reach a customer's ticket at
    // all; `/admin/tickets` is every workspace's, and its PUT now stores the written answer the
    // customer reads. A non-operator keeps the plain tenant CRUD, so nothing changes for them.
    if(s==='tickets'){
      if(showAdminTab())renderSupportQueue(c);
      else renderCRUD(c,'tickets','Ticket',['subject','status','priority'],'/tickets',['subject','description','status','priority'],undefined,['subject','description','status','priority']);
    }
  }else if(t==='profile'){
    // Defence in depth, the same shape as the Admin tab's below: a stale app.sub or a restored
    // session must not land a tenant on an operator-only pane.
    if(!showAdminTab()&&OPERATOR_ONLY_SUBS.has(subLabel(t,s))){
      c.appendChild(h('div',{className:'card'},
        h('h2',{className:'text-xl font-bold mb-4'},'Access Denied'),
        h('p',{className:'text-sm text-gray-500'},'This screen shows platform-wide settings and is available to the platform operator only.')));
      return c;
    }
    if(s==='my-profile')renderProfile(c);
    else if(s==='email-branding')renderBranding(c);
    // kanban 2026-11-23 - PUT /users/{id}/role has existed since the team screen landed but had NO
    // caller here, so promoting a member to company admin (or demoting one) still needed psql. The
    // action is drawn only on rows the route accepts (the two tenant roles, never your own row):
    // a button the API refuses is worse than no button, this file's own rule.
    else if(s==='team')renderCRUD(c,'team','Team Member',['name','email','role','last_login_at'],{list:'/users',create:'/users/invite',del:'/users'},false,{label:'Change role',fn:'teamRoleChange',show:function(it){const r=String((it&&it.role)||'').toLowerCase();if(r!=='team_member'&&r!=='company_admin')return false;if(ME&&ME.id&&String(it.id)===String(ME.id))return false;return true;}});
    else if(s==='plans-credits')renderPlansCredits(c);
    else if(s==='invoices')renderInvoicesAdmin(c);
    else if(s==='payments')renderPaymentProviders(c);
    else if(s==='checkout-sessions')renderCheckoutSessions(c);
  }else if(t==='comms'){
    // The Communications -> Email Templates panel is GONE (kanban t_00e7b709). It called the
    // tenant-scoped `/email-templates` family, and every arm of that family was dead: create
    // answered 500 (its INSERT omitted the NOT NULL template_type), list answered
    // {"items":[],"count":0} over a table with rows, get/put answered 500, and its DELETE removed a
    // system-wide template for ANY authenticated caller. Templates are platform-wide, not
    // per-account (src/email.rs resolves them with no `aid` filter), and the super-admin-gated
    // Admin -> Email Templates panel (`/admin/email-templates`) is the one surface for them.
    if(s==='webhooks')renderCRUD(c,'webhooks','Webhook',['name','url','is_active'],'/webhooks',['name','url','is_active']);
  }else if(t==='admin'){
    // Defence in depth for the sidebar gate above: a deep link / stale app.tab must not reach an
    // operator-only screen either. Every Admin sub calls /admin/* and answers 403 for a non-operator.
    if(!showAdminTab()){
      c.appendChild(h('div',{className:'card'},
        h('h2',{className:'text-xl font-bold mb-4'},'Access Denied'),
        h('p',{className:'text-sm text-gray-500'},'The Admin screens are available to the platform operator only.')));
      return c;
    }
    if(s==='usage')renderAdminUsage(c);
    else if(s==='settings')renderAdminSettings(c);
    else if(s==='users')renderAdminUsers(c);
    else if(s==='accounts')renderAdminAccounts(c);
    else if(s==='portfolio-companies')renderAdminPortfolio(c);
    else if(s==='plans')renderAdminPlans(c);
    else if(s==='feature-definitions')renderFeatureDefinitions(c);
    else if(s==='plan-requests')renderPlanRequests(c);
    else if(s==='credit-packs')renderAdminCreditPacks(c);
    else if(s==='surfaces')renderSurfaces(c);
    // kanban t_ws-mailtpl — the Add AND Edit field lists must carry every column the API writes.
    // They carried ['name','subject'] only, so: (a) a create sent no template_type, the handler
    // defaulted it to 'custom', and no sender selects that type - measured live 2026-10-14, the
    // resolver returns 0 rows for it; (b) is_default was never sendable, and the resolver's own
    // predicate is `template_type = $1 AND (is_default = true OR is_default IS NULL)`; and (c) the
    // BODY - the thing the screen exists to change - could not be edited at all, though
    // admin_update_email_template sets body/html_body/is_html/template_type for any of them.
    else if(s==='email-templates')renderCRUD(c,'admin-email-templates','Email Template',
      ['name','template_type','subject','body','html_body','is_default'],
      '/admin/email-templates',
      ['name','template_type','subject','body','html_body','is_default']);
    // The template LIBRARY (kanban t_e923a89b): the tier each template needs and what each
    // account already holds. Both controls write data (migration 144), never code.
    else if(s==='template-library')renderAdminTemplateLibrary(c);
    else if(s==='industry-sources')renderIndustrySources(c);
    else if(s==='onboarding')renderOnboarding(c);
    else if(s==='site-config')renderSiteConfig(c);
    else if(s==='feedback')renderFeedback(c);
  }else if(t==='library'){
    // LIBRARY — top-level section (David fleet rule 2026-12-15). Legal is the shared fleet tab;
    // Templates is this app's own library material (the account's editable template library).
    if(s==='legal')renderLegalLibrary(c);
    else if(s==='templates')renderTemplates(c);
  }
  return c;
}

// --- Response envelope helpers ---
// The API answers lists under a NAMED key — {users:[…]}, {providers:[…]}, {agents:[…]},
// {sources:[…]}, {workflows:[…]}, {surfaces:[…]} — and only a few under {items:[…]}.
// renderCRUD read data.items only, so every named-envelope section rendered
// "No items yet." even when rows existed; with no rows rendered there was no Edit/Del
// button, so every per-row PUT/DELETE route stayed uncalled. Unwrap the envelope.

function unwrapList(d){
  if(Array.isArray(d))return d;
  if(!d||typeof d!=='object')return [];
  if(Array.isArray(d.items))return d.items;
  // kanban t_zz-tickets (templates arm) — a NAMED array key must beat "whichever array comes first".
  // `GET /api/v1/templates` answers ONE envelope, `{templates, available_public, plan}`, and
  // serde_json serialises the object alphabetically, so the first array in `Object.keys` is
  // `available_public` — the plan's public-template catalogue (3 rows, fields
  // id/name/description/category/industry_name). The Templates panel therefore listed the WRONG
  // collection: the tenant's own `templates` (5 rows, incl. aid-scoped ones) were never shown, and
  // its "Is Public" column read a key those rows do not carry, so it rendered blank on every row
  // (measured live 2026-10-14: API `templates` = 5 rows with is_public, panel = 3 rows without it).
  for(const k of ['templates']) if(Array.isArray(d[k])) return d[k];
  for(const k of Object.keys(d)){ if(Array.isArray(d[k]))return d[k]; }
  return [];
}
// Row identifier for the generic Edit/Del actions: several resources key on something
// other than `id` (payment providers on provider_type, sources on industry_slug, …).

function rowId(it){
  if(!it||typeof it!=='object')return '';
  return it.id||it.provider_type||it.slug||it.uuid||it.api_key_id||it.industry_slug||it.name||'';
}
// GET <ep>/<id> answers a NAMED single envelope too ({surface:{…}}, {user:{…}}), so the edit
// form prefilled every field blank. Unwrap one level when the payload is a wrapper object.

function unwrapOne(d){
  if(!d||typeof d!=='object'||Array.isArray(d))return {};
  if(d.id||d.name||d.slug||d.provider_type)return d;
  for(const k of Object.keys(d)){
    const v=d[k];
    if(v&&typeof v==='object'&&!Array.isArray(v))return v;
  }
  return d;
}

// --- Generic CRUD ---
// `editFields` (optional) = the fields the Edit form exposes; without it Edit stays on
// ['name'] as before. Sections whose real shape is name/slug/description (surfaces) pass it
// so an edit can actually change the slug/description, not just the name.
// `addFields` (optional) = the fields the ADD form exposes when they differ from the COLUMN set —
// a resource whose table is deliberately narrow (Plans) still needs its whole settable surface in
// the Add form. Omitted -> the columns are also the Add form, exactly as before.
// The Workspaces screen (kanban B203). Every action calls the backend door it names and re-reads the
// list afterwards, so the table can never show a state the server does not hold.

async function renderCRUD(container,key,label,fields,ep,editFields,extraAction,addFields,exportEp){
  // `ep` is normally the resource path. It may also be {list,create,del} when a resource's list and
  // its create live at different paths (Team: GET /users, POST /users/invite).
  const EP=(typeof ep==='string')?{list:ep,create:ep,del:ep}:ep;
  // `editFields === false` means this resource has NO update route, so no Edit button is rendered —
  // a button that cannot do anything is worse than no button. Measured live on this app's own API:
  // GET and PUT <ep>/{id} both answer 405 Method Not Allowed for the brand-monitor, competitor-watch,
  // prospecting, agents, workspaces and Team panels; admin/email-templates serves PUT but no
  // GET-by-id, so its Edit could open only once the form stopped fetching the row.
  const canEdit=editFields!==false;
  const ef=(editFields&&editFields!==false)?editFields:['name'];
  // `addFields === false` is the same rule for the CREATE route, and it is measured, not assumed
  // (2026-10-14): POST /instances answers 405 Method Not Allowed — the route table serves only
  // GET|PUT /instances/{id} — so the Instances panel's + Add could never write anything. A button
  // that cannot do anything is worse than no button — this file's own rule, one arm over.
  // (The Templates panel used to be the second row here: POST /templates REQUIRES `steps`, and a flat
  // text form cannot express one. It is hand-written now — see renderTemplates, kanban t_be118f36 —
  // so `+ Add` is back there, backed by a real step editor.)
  const canAdd=addFields!==false;
  // `exportEp` (optional) = a path that answers a real FILE for this resource. Rendering a button
  // for it is only honest when the route exists — the Instances panel is the first: GET
  // /instances/export?format=csv streams the account's whole run history (kanban, run-history CSV).
  container.innerHTML=`<div class="card"><div class="flex items-center justify-between mb-4"><h2 class="text-xl font-bold">${label}s</h2><div class="flex items-center gap-2" id="hdrBtns">${canAdd?'<button class="btn btn-primary btn-sm" id="addBtn">+ Add</button>':''}</div></div><div id="list"><p class="text-gray-400 text-sm">Loading...</p></div></div>`;
  // The export button is a real DOM node, not template markup: its label is fixed text and it is
  // only drawn when the caller named a route that answers a file, so nothing here can inject.
  if(exportEp){
    const xb=h('button',{className:'btn btn-sm btn-ghost',id:'exportBtn'},'Export CSV');
    container.querySelector('#hdrBtns').prepend(xb);
  }
  // The export is a real authenticated file download: fetch it with the session token (a bare
  // <a href> could not carry the Authorization header), then hand the bytes to the browser under the
  // name the server chose. A failure is shown in words — never an empty file the operator would only
  // discover when they opened it.
  const xb=container.querySelector('#exportBtn');
  if(xb)xb.onclick=async()=>{
    const was=xb.textContent;xb.disabled=true;xb.textContent='Preparing…';
    try{
      const res=await fetch(API+exportEp,{headers:{'Authorization':'Bearer '+TOKEN}});
      if(!res.ok){showMsg('Export failed: the server answered HTTP '+res.status,'error');return;}
      const blob=await res.blob();
      const cd=res.headers.get('content-disposition')||'';
      const m=/filename="([^"]+)"/.exec(cd);
      const a=document.createElement('a');
      a.href=URL.createObjectURL(blob);
      a.download=m?m[1]:('export.csv');
      document.body.appendChild(a);a.click();a.remove();
      setTimeout(()=>URL.revokeObjectURL(a.href),4000);
      showMsg('Exported '+a.download,'success');
    }catch(e){showMsg('Export failed: '+e,'error');}
    finally{xb.disabled=false;xb.textContent=was;}
  };
  const data=await api(EP.list);
  const items=unwrapList(data);
  const list=container.querySelector('#list');
  // ── Merge-field guide (2026-11-09) ────────────────────────────────────────────────────────────
  // A template that names a field the sender never binds is DELIVERED with the {placeholder} left
  // in the message, so the operator has to know which keys the chosen type actually fills. The
  // list comes from the app itself (GET /admin/email-templates/types — the same call sites the
  // sender uses), never from a copy kept here, so it cannot drift. Only this panel draws it.
  if(key==='admin-email-templates' && !container.querySelector('#tplMerge')){
    const g=document.createElement('div');
    g.id='tplMerge'; g.className='mt-5';
    g.innerHTML='<p class="text-sm text-gray-400">Loading the merge-field guide…</p>';
    container.querySelector('.card').appendChild(g);
    api('/admin/email-templates/types').then(r=>{
      const types=(r&&Array.isArray(r.types))?r.types:unwrapList(r);
      if(!types.length){g.remove();return;}
      g.innerHTML='<h3 class="font-semibold mb-1">Fields you can use</h3>'+
        '<p class="text-sm text-gray-500 mb-2">Write a field in double braces — <code>{{name}}</code>. '+
        'Only the DEFAULT row of a type is the one that gets sent; a type marked “built-in” has no stored row '+
        'yet, so its wording is not editable on this screen.</p>'+
        '<table class="text-sm"><thead><tr><th class="text-left pr-4">Type</th>'+
        '<th class="text-left pr-4">When it is sent</th><th class="text-left">Fields</th></tr></thead><tbody>'+
        types.map(t=>'<tr><td class="pr-4"><code>'+escHtml(t.type||'')+'</code>'+
          (t.editable?'':' <span class="text-gray-400">(built-in)</span>')+'</td>'+
          '<td class="pr-4">'+escHtml(t.description||'')+'</td><td>'+
          ((t.merge_fields||[]).map(f=>'<code class="mr-1">'+escHtml('{{'+f+'}}')+'</code>').join(''))+
          '</td></tr>').join('')+'</tbody></table>';
    }).catch(()=>{ g.textContent='The merge-field guide is unavailable right now.'; });
  }
  const openAdd=()=>showForm(key,label,(addFields&&addFields.length)?addFields:fields,EP,null,()=>renderPage());
  if(!items.length){
    list.innerHTML='<p class="text-gray-400 text-sm">No items yet.</p>';
    const ab=container.querySelector('#addBtn'); if(ab)ab.onclick=openAdd;
    return;
  }
  let cols=fields;
  if(!cols.length&&items[0])cols=Object.keys(items[0]).filter(k=>k!=='id'&&k!=='aid'&&k!=='updated_at'&&k!=='created_at').slice(0,5);
  // A column's HEADER is prose, not a de-underscored column name: `last_login_at` reads
  // "Last sign-in", which is the question an operator is asking.
  const HEAD_LABELS={last_login_at:'Last sign-in'};
  const thead=cols.map(f=>`<th>${escHtml(HEAD_LABELS[f]||f.replace(/_/g,' ').replace(/\b\w/g,l=>l.toUpperCase()))}</th>`).join('');
  // kanban t_ws-team-role — a `role` column shows the WRITTEN role, never the database's own enum
  // (`user`, `company_admin`, ...). Same roleLabel the Profile screen uses; an unknown value is
  // shown as-is and a missing one as an em-dash, so an operator reads a role, not a column value.
  // A timestamp cell prints in the reader's own time zone, and a NULL says "never" in words —
  // an empty cell and a zero are indistinguishable to an operator otherwise.
  const fmtWhen=(v)=>{ if(v===undefined||v===null||v==='') return '<span class="text-gray-400">never</span>';
    const d=new Date(v); return escHtml(isNaN(d) ? String(v) : d.toLocaleString()); };
  const cellVal=(f,v)=>f==='role'?escHtml(roleLabel(v)):f==='last_login_at'?fmtWhen(v):f==='checkout_url'?(v?'Set':'&mdash;'):escHtml(String(v===undefined||v===null?'':v));
  // DO NOT DRAW A DELETE THE API WILL REFUSE (measured live 2026-10-14). `remove_user` answers
  // 422 "Cannot remove yourself" for the caller's own row and 403 "Cannot remove the super admin"
  // for a super-admin row, and the Team table drew a Del button on both - the exact "a button that
  // cannot do anything is worse than no button" this file's own rule forbids. `ME` is the
  // /auth/me payload read once per page load; when it is absent (a 401 that has already switched
  // the screen to login) only the super-admin arm applies, so a failed read never hides a real
  // control. Every other row keeps its Del button.
  const canDel=it=>{
    const r=String((it&&it.role)||'').toLowerCase();
    if(r==='super_admin')return false;
    if(ME&&ME.id&&String(rowId(it))===String(ME.id))return false;
    return true;
  };
  const extras=(extraAction?[].concat(extraAction):[]);
  const tbody=items.map(it=>'<tr>'+cols.map(f=>`<td>${cellVal(f,it[f])}</td>`).join('')+
    `<td class="text-right">`+extras.filter(a=>!a.show||a.show(it)).map(a=>`<button class="btn btn-sm btn-ghost" data-extra="${escHtml(rowId(it))}" data-extra-fn="${escHtml(a.fn)}">${escHtml(a.label)}</button>`).join('')
    +(canEdit?`<button class="btn btn-sm btn-ghost" data-edit="${escHtml(rowId(it))}">Edit</button>`:'')
    +(canDel(it)?`<button class="btn btn-sm btn-danger" data-del="${escHtml(rowId(it))}">Del</button>`:'')+'</td></tr>').join('');
  list.innerHTML=`<table class="table"><thead><tr>${thead}<th style="width:140px"></th></tr></thead><tbody>${tbody}</tbody></table>`;
  // Bound by DATA attribute (no inline onclick string) and handed the ROW OBJECT the list already
  // has, so opening Edit never issues GET <ep>/{id} — the route six of these panels do not serve.
  list.querySelectorAll('button[data-edit]').forEach(b=>b.onclick=(ev)=>{ev.preventDefault();
    const id=b.getAttribute('data-edit');const it=items.find(x=>String(rowId(x))===String(id));
    showForm(key,label,ef,EP,id,renderPage,it);});
  list.querySelectorAll('button[data-del]').forEach(b=>b.onclick=(ev)=>{ev.preventDefault();
    delIt(key,label,EP.del,b.getAttribute('data-del'));});
  if(extraAction)list.querySelectorAll('button[data-extra]').forEach(b=>b.onclick=(ev)=>{ev.preventDefault();
    const fn=b.getAttribute('data-extra-fn')||(extraAction.fn||'');
    window[fn](b.getAttribute('data-extra'));});
  const ab=container.querySelector('#addBtn'); if(ab)ab.onclick=openAdd;
}

// CHANGE A MEMBER'S ROLE FROM THIS PANEL (2026-11-23). The route (PUT /users/{id}/role) has
// existed since the team screen landed and no screen called it, so a promotion or demotion was a
// psql job. The row is re-read from the list this panel already renders, the select offers exactly
// the two tenant roles the handler accepts, and the sentence after saving comes from the SERVER's
// answer - the change ends that person's open sessions, so the new role is real the moment they
// sign in again.
window.teamRoleChange=async function(id){
  let items=[];
  try{ items=unwrapList(await api('/users')); }catch(e){ items=[]; }
  const row=items.find(x=>String(x.id)===String(id));
  const cur=String((row&&row.role)||'team_member');
  const roles=[['team_member','Team member'],['company_admin','Company admin']];
  const modal=h('div',{className:'modal-overlay',onclick:function(e){if(e.target===modal)modal.remove()}});
  const box=h('div',{className:'modal-box'});
  box.innerHTML='<h2 class="text-lg font-bold mb-2">Change role</h2>'
    +'<p class="text-sm text-gray-500 mb-4">'+escHtml(String((row&&row.email)||''))+'</p>'
    +'<label class="block text-xs font-medium text-gray-500 mb-1">Role</label>'
    +'<select class="input" id="trRole">'+roles.map(r=>'<option value="'+r[0]+'"'+(r[0]===cur?' selected':'')+'>'+r[1]+'</option>').join('')+'</select>'
    +'<p class="text-xs text-gray-500 mt-2">A company admin can open every admin screen in this workspace. The change ends that person open sessions, so they sign in again and the new role is theirs.</p>'
    +'<div class="flex justify-end gap-2 mt-4"><button class="btn btn-ghost" id="trCancel">Cancel</button><button class="btn btn-primary" id="trSave">Save</button></div>';
  modal.appendChild(box); document.body.appendChild(modal);
  box.querySelector('#trCancel').onclick=()=>modal.remove();
  box.querySelector('#trSave').onclick=async()=>{
    const role=box.querySelector('#trRole').value;
    const r=await api('/users/'+encodeURIComponent(id)+'/role',{method:'PUT',body:JSON.stringify({role:role})});
    if(!r){ showMsg('Could not change that role: '+(LAST_ERR||'the request failed'),'error'); return; }
    modal.remove();
    if(r.unchanged){ showMsg('That person already has that role.'); }
    else { showMsg('Role updated for '+((row&&row.email)||'that teammate')+(r.sessions_revoked?' - their open sessions are ended, so ask them to sign in again and they will have the new role.':'.'),'success'); }
    renderPage();
  };
};

function renderPage(){renderApp()}
window.editIt=function(key,label,ep,id,ef,row){showForm(key,label,ef?ef.split(','):['name'],ep,id,renderPage,row)}
window.delIt=async function(key,label,ep,id){if(!confirm('Delete?'))return;const r=await api(ep+'/'+id,{method:'DELETE'});showMsg(r?'Deleted':('Delete failed: '+LAST_ERR),r?undefined:'error');renderPage()}

// --- Renditions (kanban: wire the finished-but-unreachable rendition feature) --------------------
// The catalogue (GET /renditions) is already served and the tenant console reads it. Nothing ever
// EDITED or DELETED a single rendition, and nothing purged expired ones — the three routes below
// answered with no caller in any shipped surface. This panel gives the operator all three, with
// real fetch calls. Every route is tenant-scoped, so it acts on the account this console is signed
// in as (or is impersonating) — the same scoping as the rest of the Workflows tab.

async function showForm(key,label,fields,ep,id,cb,row){
  const EP=(typeof ep==='string')?{list:ep,create:ep}:ep;
  // Prefer the row the caller already has from the list; only fall back to GET <ep>/{id} when the
  // caller has none (the portfolio panel passes its row in). admin/email-templates has PUT but no
  // GET-by-id, so this is also what lets its Edit open at all.
  let item=row||null;
  if(!item&&id)item=unwrapOne(await api(EP.list+'/'+id));
  if(!item)item={};
  const modal=h('div',{className:'modal-overlay',onclick:function(e){if(e.target===modal)modal.remove()}});
  const box=h('div',{className:'modal-box'});
  // kanban t_ws-team-role — a `role` field is a LABELLED select, not a free-text box an operator
  // has to fill with the database's own enum. The invite route accepts exactly these two tenant
  // roles (src/handlers/user_handler.rs invite_user refuses any other), so offering them as
  // written names removes the guess and the 422 that came with a typo.
  const INVITABLE_ROLES=[['team_member','Team member'],['company_admin','Company admin']];
  const fieldBox=f=>{
    const lab=f.replace(/_/g,' ').replace(/\b\w/g,l=>l.toUpperCase());
    // A TIER CAN CARRY ITS OWN PAYMENT PAGE (2026-10-24). `plan_tiers.checkout_url` has existed since
    // migration 010 and the API has always echoed it, but NO box here could write it — so on an
    // install whose payment providers table is EMPTY (this one) every press on Upgrade could only be
    // refused even when the operator already had a working way to be paid. Paste a Stripe Payment
    // Link, a PayPal button or any https payment page and the checkout hands the buyer to it, while
    // the request is still filed. CLEARING the box removes the link (that is how a tier comes off
    // sale-by-link), which is why the save handler posts this field even when it is empty.
    if(f==='checkout_url'){
      const v=item[f]===undefined||item[f]===null?'':String(item[f]).replace(/&/g,'&amp;').replace(/"/g,'&quot;').replace(/</g,'&lt;');
      return `<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Payment link (optional)</label>`
        +`<input class="input" name="checkout_url" value="${v}" placeholder="https://buy.stripe.com/...">`
        +`<p class="text-xs text-gray-500 mt-1">A hosted payment page for this tier. With a link set, a customer pressing Upgrade is taken straight to it even when no payment provider is connected here, and the request is still filed for you. Clear the box to take it off sale by link.</p></div>`;
    }
    if(f==='role'){
      const cur=String(item.role==null||item.role===''?'team_member':item.role);
      const opts=INVITABLE_ROLES.map(([v,t])=>`<option value="${v}"${v===cur?' selected':''}>${t}</option>`).join('');
      return `<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">${lab}</label><select class="input" name="${f}">${opts}</select></div>`;
    }
    // kanban t_ws-mailtpl — a template_type is a SELECT of the types this app's senders actually
    // ask for (measured in src). A free-text box is how the dead 'custom' row got minted: the
    // handler defaults an absent template_type to 'custom', and the sender resolver
    // (`WHERE template_type = $1 AND (is_default = true OR is_default IS NULL)`) selects 'custom'
    // for nobody, so a template created without this field could never be sent and the panel gave
    // an operator no way to see why.
    // The list had drifted: every inline arm added later (storage_warning, plan_changed,
    // plan_request_receipt, email_change, ticket_update, the operator alerts) was missing, so the
    // one message whose wording an operator most wants to soften — the 50/75/99 storage reminder
    // (kanban t_fb46239b) — could not be given a stored row from this panel at all.
    const TEMPLATE_TYPES=['welcome','team_invite','purchase_confirmed','password_reset','email_change','workflow_notify','workflow_failed','ticket_update','plan_changed','plan_request_receipt','plan_request_operator_alert','support_request_operator_alert','signup_operator_alert','storage_warning','email_test','branding_preview'];
    if(f==='template_type'){
      const cur=String(item.template_type==null||item.template_type===''?'welcome':item.template_type);
      const opts=TEMPLATE_TYPES.map(v=>`<option value="${v}"${v===cur?' selected':''}>${v}</option>`).join('');
      return `<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">${lab}</label><select class="input" name="${f}">${opts}</select></div>`;
    }
    // Booleans must be REAL booleans in the JSON body: a text input hands back the string "true",
    // and the handler reads these with `as_bool()`, which answers None for a string and then
    // applies its default. A select keeps the payload typed.
    // THE INDUSTRY ALLOWANCE IS NOT A plan_tiers COLUMN (2026-10-29): it lives in `feature_limits`
    // (key `max_industries`), which is the one row GET /plans/capabilities reads to word a
    // customer's "Industries: n of N" card. The API has always accepted the map; NO box named it,
    // so the only way to set a tier's industry allowance was SQL, and the tier that grants
    // unlimited (stored as -1) could not say so from the console at all. Posted by the collector
    // below as `feature_limits: {max_industries: n}`; -1 means unlimited.
    if(f==='industries_allowed'){
      const cur=item.feature_limits&&item.feature_limits.max_industries!=null?String(item.feature_limits.max_industries):'';
      return `<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">Industries allowed</label>`
        +`<input class="input" name="industries_allowed" type="number" step="1" value="${cur.replace(/"/g,'&quot;')}" placeholder="Leave empty to keep the current allowance">`
        +`<p class="text-xs text-gray-500 mt-1">How many industries this tier may switch on — <b>-1 means unlimited</b>. An empty box leaves the stored allowance alone.</p></div>`;
    }
    if(f==='is_default'||f==='is_html'){
      const cur=String(item[f]===undefined||item[f]===null?(f==='is_html'?'true':'false'):item[f]);
      const opts=['true','false'].map(v=>`<option value="${v}"${v===cur?' selected':''}>${v}</option>`).join('');
      return `<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">${lab}</label><select class="input" name="${f}">${opts}</select></div>`;
    }
    // The wording itself is prose, not a one-line token: a single-line <input> cannot be edited
    // honestly. Same name= contract, so the collector below is unchanged.
    if(f==='body'||f==='html_body'){
      // NOTE, measured on this app's own API 2026-10-14: `admin_list_email_templates` selects
      // id/name/subject/template_type/is_html/is_default and NOT body/html_body, and
      // `admin/email-templates/{id}` serves PUT but no GET, so the stored wording cannot be SHOWN
      // here. The collector below skips a blank input, and the PUT uses COALESCE, so an empty box
      // leaves the stored wording untouched. The hint says exactly that rather than showing an
      // empty box the operator would read as "this template has no body".
      const v=item[f]===undefined||item[f]===null?'':String(item[f]);
      return `<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">${lab}</label><textarea class="input" name="${f}" rows="6" style="width:100%;font-family:ui-monospace,monospace" placeholder="Leave empty to keep the wording already stored">${v.replace(/&/g,'&amp;').replace(/</g,'&lt;')}</textarea></div>`;
    }
    return `<div class="mb-3"><label class="block text-xs font-medium text-gray-500 mb-1">${lab}</label><input class="input" name="${f}" value="${item[f]===undefined||item[f]===null?'':String(item[f]).replace(/"/g,'&quot;')}"></div>`;
  };
  box.innerHTML=`<h2 class="text-lg font-bold mb-4">${id?'Edit':'Add'} ${label}</h2><form id="mf">`+
    fields.map(fieldBox).join('')+
    `</form><div class="flex justify-end gap-2 mt-4"><button class="btn btn-ghost" id="cancelBtn">Cancel</button><button class="btn btn-primary" id="saveBtn">Save</button></div>`;
  box.querySelector('#cancelBtn').onclick=()=>modal.remove();
  box.querySelector('#saveBtn').onclick=async()=>{
    // Skip blank inputs: an empty string is not "unset" server-side — POST /surfaces would
    // store slug='' instead of slugifying the name, and PUT uses COALESCE (blank can't clear).
    const body={};box.querySelectorAll('#mf input,#mf textarea,#mf select').forEach(inp=>{if(String(inp.value).trim()!=='')body[inp.name]=inp.value});
    // `industries_allowed` is a `feature_limits` row, not a plan column: send it in the ONE shape the
    // API's feature-limit writer reads, and never as a flat field the handler would ignore.
    const ia=box.querySelector('#mf [name="industries_allowed"]');
    if(ia){delete body.industries_allowed;
      if(String(ia.value).trim()!==''){const n=Number(String(ia.value).trim());
        if(!Number.isFinite(n)){showMsg('Industries allowed must be a whole number (-1 for unlimited)','error');return;}
        body.feature_limits={max_industries:n};}}
    // EXCEPT the tier's own payment link (2026-10-24): an EMPTY box there is not "leave it alone",
    // it is "take this tier off sale-by-link", and the server reads `checkout_url` as
    // absent = keep, `""`/null = CLEAR, a value = set. The blank-skipping rule above would silently
    // turn a deliberate clear into a no-op, so this field is always posted — raw text, `''` when the
    // operator emptied it (never `||null`, which would be indistinguishable from a missing field).
    const cu=box.querySelector('#mf [name="checkout_url"]');
    if(cu)body.checkout_url=String(cu.value).trim();
    // `EP.bools` names the fields the BACKEND reads with `as_bool()`. A select hands back the
    // STRING "true"/"false"; `as_bool()` answers None for a string, so the handler would silently
    // apply its default - the same class as the `credit_cost` string/i32 422 fixed above.
    ['is_default','is_html'].forEach(k=>{if(k in body)body[k]=(String(body[k]).toLowerCase()==='true')});
    // `EP.ints` names the fields the BACKEND declares as a number. An <input> hands back a STRING,
    // and `credit_cost: Option<i32>` refuses `"7"` with
    // 422 `invalid type: string "7", expected i32` (measured live against this app's own API
    // 2026-10-14) - which is why Save on the Industry Sources panel never stored anything even when
    // the route existed. Only the named fields are coerced, and only when the text is a finite
    // number, so a text field whose value merely LOOKS numeric is left exactly as typed.
    ((EP&&EP.ints)||[]).forEach(k=>{
      if(k in body){const n=Number(body[k]); if(String(body[k]).trim()!==''&&Number.isFinite(n))body[k]=n;}
    });
    // `EP.upsert` marks a resource whose ONLY write is an upsert POST (admin/industry-sources:
    // POST /admin/industry-sources is `ON CONFLICT (industry_slug, source_name) DO UPDATE`, and its
    // /{id} route serves DELETE only, so the generic Edit's PUT answered 405 Method Not Allowed -
    // measured live 2026-10-14, and this file's own rule is that a button which cannot do anything
    // is worse than no button). Edit saves with the same POST the Add form uses.
    const upsert=!!EP.upsert;
    const r=await api((id&&!upsert)?(EP.list+'/'+id):EP.create,{method:(id&&!upsert)?'PUT':'POST',body:JSON.stringify(body)});
    // MEASURED 2026-11-11 in Chromium: this toast was appended BEFORE the panel re-rendered, and
    // the re-render clears the document body — so the message was removed in the same tick and the
    // operator never saw "Saved!" or any warning. Say it AFTER the re-render, or it is never read.
    if(!r){showMsg('Error saving: '+LAST_ERR,'error');}
    else {
      modal.remove(); if(cb)cb();
      // A payment link the server could not VERIFY still saves (a Stripe/PayPal page refuses an
      // automated check, so refusing it would block a working link) and comes back as
      // `link_warning`: the operator is told to open it once himself instead of a bare "Saved!".
      if(r.link_warning)showMsg(r.link_warning); else showMsg('Saved!');
    }
  };
  modal.appendChild(box);document.body.appendChild(modal);
}

// --- Surfaces (tenant-wide definition; the ONLY place they may be created) ---
// The API refuses writes from non-admin tokens with 403 "Admin access required" and refuses a
// duplicate per-tenant slug with 409 — both now reach the operator via LAST_ERR above.
// Fields are the API's real ones (name, slug, description); slug may be omitted and is
// slugified from name. The user-facing app only *selects* from this registry.

function escHtml(s){return String(s==null?'':s).replace(/[&<>"']/g,m=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[m]))}

function renderList(c,key,label,ep){
  c.innerHTML=`<div class="card"><h2 class="text-xl font-bold mb-4">${label}s</h2><div id="ldata"></div></div>`;
  api(ep).then(d=>{
    const el=c.querySelector('#ldata');
    if(!d||!d.items||!d.items.length){el.innerHTML='<p class="text-gray-400 text-sm">No items.</p>';return}
    el.innerHTML=`<table class="table"><tbody>`+d.items.map(i=>`<tr><td>${escHtml(i.id||'-')}</td><td class="text-xs text-gray-500">${escHtml(JSON.stringify(i).slice(0,80))}</td></tr>`).join('')+'</tbody></table>';
  });
}


// --- MCP (cron 2026-11-19) ------------------------------------------------------------------
// The fleet MCP server at hooks.swiftsoftware.net/mcp is live and already carries TWELVE
// WorkflowSwift entity tools (workflowswift_clients, _workflows, _instances, _templates,
// _dashboards, _industries, _widgets, _renditions, _instance_steps, _portfolio,
// _credit_transactions, _account_plans), each exposing `<entity>_summary` and `<entity>_search`
// and scoped to the workspace that owns the API key presented as a Bearer token. Nothing in this
// console mentioned it, so the capability was invisible: an operator could not tell that Claude,
// Cursor or Hermes could read this account's data. This screen is read-only — it names the
// endpoint, shows the key that authorises it (prefix only; the secret is never printed here), and
// hands over a paste-ready client config. Key creation/rotation stays on the API Keys screen so
// there is exactly ONE writer of a key value.

function refreshSupportBadge(){
  if(!TOKEN||!showAdminTab())return;
  api('/admin/tickets?per_page=1').then(r=>{
    const n=Number(r&&r.open_count);
    if(!isFinite(n))return;
    if(n===(app.openTickets||0))return;
    app.openTickets=n;
    if(app.tab)renderApp();
  }).catch(()=>{});
}

function boot(){
  // Nothing to adopt without the operator's own session: drop any parked tenant session too, so a
  // stale support token cannot sit in storage waiting for someone else's sign-in.
  if(!TOKEN){clearImpersonation();renderLogin();return}
  // Read WHO WE ARE first — the operator's own session — and only then adopt a parked support
  // session, so the tenant half can never render in front of a dead operator session. A reload (or
  // any navigation) mid-support therefore comes back as the tenant WITH its banner and its Stop
  // control, instead of silently dropping the session and becoming the operator with no notice.
  loadMe().then(()=>{
    if(!TOKEN)return;   // the read was refused: api() already ended the session and drew the sign-in
    const hadParked=!!sessionStorage.getItem(IMP_REC_KEY);
    if(adoptImpersonation())showMsg('Resumed the support session as '+(IMPERSONATION.user_name||IMPERSONATION.tenant_id));
    else if(hadParked)showMsg('The support session has ended','error');
    renderApp();
    // The Support tab's waiting count, once the operator's own session is known (2026-11-07).
    refreshSupportBadge();
  });
}

if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',boot);else boot();

// ── Submit Feedback (kanban B209, t_2b4e36f9) ─────────────────────────────────────────────
// A "Submit Feedback" button on every signed-in screen. It captures WHO (the signed-in session),
// WHICH ACCOUNT (the session's aid), WHICH APP (WorkflowSwift, recorded server-side) and WHICH
// SCREEN (app.tab:app.sub) — so nothing arrives anonymous or untraceable. The team reads it on
// the platform-only Admin -> Feedback panel. Updates + Roadmap open the one canonical URL
// fleet-wide.

function mountFeedbackFab(){
  if(!TOKEN)return;
  if(document.getElementById('feedbackFab'))return;
  const btn=h('button',{type:'button',id:'feedbackFab','aria-label':'Submit feedback',
    style:'position:fixed;right:20px;bottom:20px;z-index:9000;display:flex;align-items:center;gap:8px;background:#4f46e5;color:#fff;border:none;border-radius:28px;padding:12px 18px;font-size:.9rem;font-weight:600;cursor:pointer;box-shadow:0 4px 16px rgba(0,0,0,.25);font-family:inherit'},'💬 Feedback');
  btn.onclick=openFeedbackModal;
  document.body.appendChild(btn);
}

function openFeedbackModal(){
  if(!TOKEN){showMsg('Sign in to send feedback','error');return}
  const screen=String((app.tab||'')+':'+(app.sub||''));
  const modal=h('div',{className:'modal-overlay',onclick:function(e){if(e.target===modal)modal.remove()}});
  const box=h('div',{className:'modal-box'});
  box.appendChild(h('h2',{className:'text-lg font-bold mb-3'},'Submit Feedback'));
  box.appendChild(h('p',{className:'text-sm text-gray-500 mb-3'},
    'Tell us what is on your mind — an idea, a bug, or a complaint. It is sent with your account and the screen you are on, so we can follow up.'));
  const kindRow=h('div',{className:'flex gap-2 mb-3 flex-wrap'});
  [['idea','💡 Idea'],['bug','🐞 Bug'],['complaint','⚠️ Complaint']].forEach(function(kv){
    const b=h('button',{type:'button',className:'btn btn-sm btn-ghost',onclick:function(){selectFeedbackKind(kv[0],b)}},kv[1]);
    b.setAttribute('data-kind',kv[0]);
    kindRow.appendChild(b);
  });
  box.appendChild(kindRow);
  box.appendChild(h('div',{className:'text-xs text-gray-400 mb-1'},'Screen: '+screen));
  box.appendChild(h('textarea',{id:'feedbackMsg',rows:5,className:'input mb-3',style:'width:100%;box-sizing:border-box;font-family:inherit',placeholder:'What happened, or what should we build?'}));
  const foot=h('div',{className:'flex justify-end gap-2'});
  foot.appendChild(h('button',{className:'btn btn-ghost',onclick:function(){modal.remove()}},'Cancel'));
  foot.appendChild(h('button',{className:'btn btn-primary',id:'feedbackSendBtn',onclick:submitFeedback},'Send feedback'));
  box.appendChild(foot);
  modal.appendChild(box);document.body.appendChild(modal);
  window.__feedbackKind='idea';
  selectFeedbackKind('idea',kindRow.querySelector('[data-kind="idea"]'));
}

function selectFeedbackKind(kind,el){
  window.__feedbackKind=kind;
  document.querySelectorAll('[data-kind]').forEach(function(b){
    const active=(b===el);
    b.style.background=active?'#4f46e5':'';
    b.style.color=active?'#fff':'';
    b.style.borderColor=active?'#4f46e5':'';
  });
}

async function submitFeedback(){
  const msg=document.getElementById('feedbackMsg');
  const btn=document.getElementById('feedbackSendBtn');
  if(!msg||!msg.value.trim()){showMsg('Please write a message','error');return}
  const kind=window.__feedbackKind||'idea';
  const screen=String((app.tab||'')+':'+(app.sub||''));
  if(btn)btn.disabled=true;
  const r=await api('/feedback',{method:'POST',body:JSON.stringify({kind:kind,screen:screen,message:msg.value.trim()})});
  if(!r){if(btn)btn.disabled=false;showMsg('Could not send: '+(LAST_ERR||'please try again'),'error');return}
  const m=document.querySelector('.modal-overlay');if(m)m.remove();
  showMsg('Thanks — your feedback was sent');
}

// Admin -> Feedback: the operator's queue (kanban B209, t_2b4e36f9). GET /feedback is
// platform-operator only (require_admin), so this panel sits under the Admin tab, which is
// itself gated by showAdminTab() — a tenant never reaches it.

async function renderFeedback(c){
  const card=h('div',{className:'card'});
  card.appendChild(h('h2',{className:'text-xl font-bold mb-2'},'Feedback'));
  card.appendChild(h('p',{className:'text-sm text-gray-500 mb-4'},
    'What customers told us — idea, bug or complaint, with the account, person, app and screen it came from.'));
  const list=h('div',{id:'feedbackList'});
  list.appendChild(h('p',{className:'text-gray-400 text-sm'},'Loading...'));
  card.appendChild(list);
  c.appendChild(card);
  const data=await api('/feedback');
  if(!data){list.innerHTML='<p class="text-sm text-red-500">Failed to load feedback: '+escHtml(LAST_ERR||'request failed')+'</p>';return}
  const items=(data&&data.feedback)||[];
  if(!items.length){list.innerHTML='<p class="text-gray-400 text-sm">No feedback yet.</p>';return}
  list.innerHTML='';
  items.forEach(function(f){
    const who=[f.name,f.email].filter(Boolean).join(' · ')||'unknown';
    const row=h('div',{className:'mb-3',style:'border:1px solid #e2e8f0;border-radius:8px;padding:12px'});
    const top=h('div',{className:'flex items-center justify-between gap-2 flex-wrap mb-1'});
    top.appendChild(h('strong',{},f.kind));
    top.appendChild(h('span',{className:'text-xs text-gray-400'},f.app+' · '+f.screen+' · '+f.created_at));
    row.appendChild(top);
    row.appendChild(h('p',{className:'text-sm mb-1',style:'white-space:pre-wrap'},f.message));
    row.appendChild(h('div',{className:'text-xs text-gray-500'},who));
    list.appendChild(row);
  });
}
