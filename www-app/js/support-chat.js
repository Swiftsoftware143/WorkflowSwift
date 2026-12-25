// ── IN-APP SUPPORT CHAT (2026-12-25, David via Muse) ──────────────────────────────────────────
// The CoreSwift support chat/ticket belongs INSIDE the logged-in console; NewOaks stays on the
// public marketing pages only, and no page carries both widgets.
//
// The console embeds the SAME support widget the CoreSwift help centre serves
// (https://app.coreswiftcrm.com/s/<tenant>/widget.js). The widget derives its API base from its
// own <script> src, so it works cross-origin (CoreSwift's API answers access-control-allow-origin:
// * on the kb and ticket routes). The tenant id is this deployment's own desk, read at runtime
// from the public help-centre index (field tenant_id) — no id is hardcoded here.
//
// Loaded only while a console session is live; removed when the session ends so the bubble never
// sits on the sign-in screen. One widget per page: this console loads no NewOaks embed, and the
// script tag id makes a second load a no-op.

var CS_SUPPORT_ORIGIN = 'https://app.coreswiftcrm.com';

function csSupportChatStyle() {
  // The console keeps the per-screen guide "?" in the bottom-right corner (inline-guide-widget.js,
  // 48px at bottom 24 / right 24). One corner, no overlap: the support bubble sits directly ABOVE
  // that button, never on top of it.
  if (document.getElementById('workflowswift-support-chat-style')) return;
  var st = document.createElement('style');
  st.id = 'workflowswift-support-chat-style';
  st.textContent = '.csb-fab{bottom:84px !important}';
  document.head.appendChild(st);
}

function csSupportChatLoad() {
  if (!API.isLoggedIn) return;
  if (document.getElementById('workflowswift-support-chat')) return;
  function inject(tid) {
    if (!API.isLoggedIn || !tid || document.getElementById('workflowswift-support-chat')) return;
    csSupportChatStyle();
    var s = document.createElement('script');
    s.id = 'workflowswift-support-chat';
    s.src = CS_SUPPORT_ORIGIN + '/s/' + encodeURIComponent(tid) + '/widget.js';
    s.async = true;
    document.body.appendChild(s);
  }
  if (csSupportChatLoad.tid) { inject(csSupportChatLoad.tid); return; }
  fetch(CS_SUPPORT_ORIGIN + '/api/public/helpdesk/kb/index')
    .then(function (r) { return r.ok ? r.json() : null; })
    .then(function (d) {
      var tid = d && d.tenant_id ? String(d.tenant_id) : '';
      if (!tid) return;
      csSupportChatLoad.tid = tid;
      inject(tid);
    })
    .catch(function () { /* the console works without the bubble */ });
}

function csSupportChatUnload() {
  var s = document.getElementById('workflowswift-support-chat');
  if (s) s.remove();
  var st = document.getElementById('workflowswift-support-chat-style');
  if (st) st.remove();
  var leftovers = document.querySelectorAll('.csb-fab, .csb-panel, #crm-support-root');
  for (var i = 0; i < leftovers.length; i++) leftovers[i].remove();
}

// One sync entry point: a live console session (any view except the sign-in screen — the first-run
// questionnaire and the industry picker are signed in too) loads the widget; the sign-in screen and
// the session-ended bounce remove it. renderApp is a preact const owned by core.js, so this file
// watches the state it exposes on a short tick instead of editing core.js. The guards in
// Load/Unload make a tick that changes nothing free.
function csSupportChatSync() {
  try {
    if (API.isLoggedIn && S.view !== 'login') csSupportChatLoad();
    else csSupportChatUnload();
  } catch (e) { /* before core.js has initialised its consts — try again next tick */ }
}

window.csSupportChatSync = csSupportChatSync;
if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', csSupportChatSync);
else csSupportChatSync();
setInterval(csSupportChatSync, 400);
