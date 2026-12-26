/* SwiftSoftware — every Contact button opens Nova, the SwiftSoftware NewOaks assistant.
   Links carry data-nova-chat and href = Nova's hosted chat page (the fallback: works with
   JS off or if the widget script has not loaded yet). When the NewOaks bubble is on the
   page the click opens the in-page Nova chat instead of leaving the site. */
(function () {
  "use strict";

  function bubble() {
    return document.querySelector('[aria-label="Chatbot Bubble Switch"]');
  }

  function chatOpen() {
    var f = document.querySelector("#embed-chatbot-iframe");
    if (!f || !f.isConnected) return false;
    var st = window.getComputedStyle(f);
    if (st.display === "none" || st.visibility === "hidden" || parseFloat(st.opacity) === 0) return false;
    var r = f.getBoundingClientRect();
    return r.width > 40 && r.height > 40;
  }

  document.addEventListener("click", function (ev) {
    var a = ev.target && ev.target.closest ? ev.target.closest("a[data-nova-chat]") : null;
    if (!a) return;
    if (ev.defaultPrevented || ev.button !== 0 || ev.metaKey || ev.ctrlKey || ev.shiftKey || ev.altKey) return;
    var b = bubble();
    if (!b) return;                 // widget not ready -> normal link opens Nova's chat page
    ev.preventDefault();
    if (chatOpen()) return;         // already chatting with Nova
    b.click();
  }, false);
})();
