// Isolated-world relay between background service worker and MAIN-world page_bridge.js.
(() => {
  const CHANNEL_REQ = "termx.bridge.req.v3";
  const CHANNEL_RES = "termx.bridge.res.v3";
  const pending = new Map();
  let seq = 1;

  function onWindowMessage(event) {
    if (!chrome.runtime?.id) {
      window.removeEventListener("message", onWindowMessage);
      return;
    }
    if (event.source !== window || !event.data || event.data.channel !== CHANNEL_RES) {
      return;
    }
    const { reqId, ok, data, error } = event.data;
    const resolver = pending.get(reqId);
    if (!resolver) return;
    pending.delete(reqId);
    clearTimeout(resolver.timer);
    if (ok) {
      resolver.resolve({ ok: true, data });
    } else {
      resolver.resolve({ ok: false, error: error || "Page bridge error" });
    }
  }

  window.addEventListener("message", onWindowMessage);

  chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
    if (!message || message.target !== "termx-page-v3") {
      return false;
    }
    const reqId = seq++;
    const timer = setTimeout(() => {
      pending.delete(reqId);
      sendResponse({ ok: false, error: "Page bridge timed out after 25s" });
    }, 25000);
    pending.set(reqId, { resolve: sendResponse, timer });
    window.postMessage(
      {
        channel: CHANNEL_REQ,
        reqId,
        action: message.action,
        payload: message.payload || {},
      },
      "*"
    );
    return true;
  });
})();
