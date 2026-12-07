// MAIN-world runtime inside https://x.com/*
// Extracts live GraphQL operation definitions, feature switches, and X's native
// x-client-transaction-id generator directly from loaded Webpack modules.
(() => {
  const CHANNEL_REQ = "termx.bridge.req.v1";
  const CHANNEL_RES = "termx.bridge.res.v1";
  const X_WEB_BEARER =
    "Bearer AAAAAAAAAAAAAAAAAAAAANRILgAAAAAAnNwIzUejRCOuH5E6I8xnZz4puTs%3D1Zv7ttfk8LF81IUq16cHjhLTvJu4FA33AGWWjCpTnA";

  const originalFetch = window.fetch.bind(window);
  let webpackRequire = null;
  let nativeGenTxId = null;
  const operationRegistry = new Map();

  // Passive capture of GraphQL queryIds from normal X web requests as extra backup.
  window.fetch = function (...args) {
    try {
      const rawUrl = typeof args[0] === "string" ? args[0] : args[0]?.url;
      if (rawUrl && rawUrl.includes("/i/api/graphql/")) {
        const u = new URL(rawUrl, location.origin);
        const parts = u.pathname.split("/").filter(Boolean);
        const gqlIdx = parts.indexOf("graphql");
        if (gqlIdx >= 0 && parts.length >= gqlIdx + 3) {
          const queryId = parts[gqlIdx + 1];
          const opName = parts[gqlIdx + 2];
          if (!operationRegistry.has(opName)) {
            operationRegistry.set(opName, {
              queryId,
              operationName: opName,
              operationType: (args[1]?.method || "GET").toUpperCase() === "POST" ? "mutation" : "query",
              featureNames: [],
              fieldNames: [],
            });
          }
        }
      }
    } catch (_) {}
    return originalFetch(...args);
  };

  function hookWebpack() {
    if (webpackRequire) return webpackRequire;
    const chunks = window.webpackChunk_twitter_responsive_web;
    if (!Array.isArray(chunks)) return null;
    try {
      chunks.push([
        [Symbol("termx-probe")],
        {},
        (req) => {
          webpackRequire = req;
        },
      ]);
    } catch (_) {}
    return webpackRequire;
  }

  function scanWebpackModules() {
    const req = hookWebpack();
    if (!req || !req.c) return;
    for (const mod of Object.values(req.c)) {
      const exp = mod && mod.exports;
      if (!exp || typeof exp !== "object") continue;

      if (typeof exp.queryId === "string" && typeof exp.operationName === "string") {
        operationRegistry.set(exp.operationName, {
          queryId: exp.queryId,
          operationName: exp.operationName,
          operationType: exp.operationType || "query",
          featureNames: exp.metadata?.featureSwitches || [],
          fieldNames: exp.metadata?.fieldToggles || [],
        });
        continue;
      }

      if (!nativeGenTxId) {
        const fns = Object.values(exp).filter((v) => typeof v === "function");
        if (fns.length >= 3 && fns.length <= 7) {
          const hasMethodCheck = fns.some((f) => {
            try {
              return f.length === 1 && f("POST") === "POST" && f("TERMX_INVALID") === null;
            } catch {
              return false;
            }
          });
          const hasHostCheck = fns.some((f) => {
            try {
              return (
                f.length === 1 &&
                f("https://x.com") === true &&
                f("https://invalid.example") === false
              );
            } catch {
              return false;
            }
          });
          const txFn = fns.find(
            (f) => f.length === 3 && f.constructor && f.constructor.name === "AsyncFunction"
          );
          if (hasMethodCheck && hasHostCheck && txFn) {
            nativeGenTxId = txFn;
          }
        }
      }
    }
  }

  function readCookie(name) {
    const match = document.cookie.match(new RegExp("(?:^|;\\s*)" + name + "=([^;]*)"));
    return match ? decodeURIComponent(match[1]) : null;
  }

  function collectFeatureSwitches() {
    const fs = window.__INITIAL_STATE__?.featureSwitch;
    return {
      ...(fs?.defaultConfig || {}),
      ...(fs?.user?.config || {}),
    };
  }

  function currentViewer() {
    const state = window.__INITIAL_STATE__;
    const uid = state?.session?.user_id;
    const user = uid ? state?.entities?.users?.entities?.[uid] : null;
    if (!uid && !user) return null;
    return {
      id: String(uid || user?.id_str || ""),
      handle: user?.screen_name || "",
      name: user?.name || "",
    };
  }

  async function executeGraphql(payload) {
    scanWebpackModules();
    const {
      opName,
      method = "GET",
      variables = {},
      fallbackOp = null,
      extraFeatures = {},
      extraFieldToggles = {},
    } = payload;

    const op = operationRegistry.get(opName) || fallbackOp;
    if (!op || !op.queryId) {
      throw new Error(`GraphQL operation not found in page runtime: ${opName}`);
    }

    const ct0 = readCookie("ct0");
    if (!ct0) {
      throw new Error("Not signed in to x.com in Chrome (missing ct0 cookie)");
    }

    const switches = collectFeatureSwitches();
    const features = {};
    for (const name of op.featureNames || []) {
      if (name === "responsive_web_grok_show_grok_translated_post") {
        features[name] = true;
      } else if (Object.prototype.hasOwnProperty.call(switches, name)) {
        features[name] = Boolean(switches[name]?.value);
      } else {
        features[name] = false;
      }
    }
    Object.assign(features, extraFeatures);

    const fieldToggles = {};
    for (const name of op.fieldNames || []) {
      fieldToggles[name] = name === "withArticleRichContentState";
    }
    Object.assign(fieldToggles, extraFieldToggles);

    const httpMethod = method.toUpperCase();
    const pathname = `/i/api/graphql/${op.queryId}/${opName}`;
    let fullUrl = `https://x.com${pathname}`;
    let body = undefined;

    if (httpMethod === "GET") {
      const params = new URLSearchParams();
      params.set("variables", JSON.stringify(variables));
      if (Object.keys(features).length > 0) {
        params.set("features", JSON.stringify(features));
      }
      if (Object.keys(fieldToggles).length > 0) {
        params.set("fieldToggles", JSON.stringify(fieldToggles));
      }
      fullUrl += `?${params.toString()}`;
    } else {
      const postBody = {
        variables,
        queryId: op.queryId,
      };
      if ((op.featureNames && op.featureNames.length > 0) || Object.keys(extraFeatures).length > 0) {
        postBody.features = features;
      }
      if ((op.fieldNames && op.fieldNames.length > 0) || Object.keys(extraFieldToggles).length > 0) {
        postBody.fieldToggles = fieldToggles;
      }
      body = JSON.stringify(postBody);
    }

    const headers = {
      authorization: X_WEB_BEARER,
      "content-type": "application/json",
      "x-csrf-token": ct0,
      "x-twitter-active-user": "yes",
      "x-twitter-auth-type": "OAuth2Session",
      "x-twitter-client-language": payload.clientLanguage || "zh-cn",
    };

    if (nativeGenTxId) {
      try {
        const txId = await nativeGenTxId("https://x.com", pathname, httpMethod);
        if (txId && typeof txId === "string") {
          headers["x-client-transaction-id"] = txId;
        }
      } catch (_) {}
    }

    const response = await originalFetch(fullUrl, {
      method: httpMethod,
      credentials: "include",
      headers,
      body,
    });

    const text = await response.text();
    let json = null;
    try {
      json = JSON.parse(text);
    } catch (_) {}

    if (!response.ok) {
      const detail = json?.errors?.[0]?.message || text.slice(0, 240) || `HTTP ${response.status}`;
      const err = new Error(`X GraphQL ${opName} failed (${response.status}): ${detail}`);
      err.status = response.status;
      throw err;
    }

    return {
      status: response.status,
      json,
      viewer: currentViewer(),
    };
  }

  async function executeNativeTranslate(payload) {
    scanWebpackModules();
    const tweetId = String(payload.tweetId || "");
    const targetLang = String(payload.targetLang || "zh-cn");
    if (!tweetId) {
      throw new Error("Missing tweetId for native translation");
    }
    const ct0 = readCookie("ct0");
    if (!ct0) {
      throw new Error("Missing ct0 cookie");
    }

    for (const src of ["X", "Google"]) {
      const pathname = `/i/api/1.1/strato/column/None/tweetId=${tweetId},destinationLanguage=None,translationSource=Some(${src}),feature=None,timeout=None,onlyCached=None/translation/service/translateTweet`;
      const headers = {
        authorization: X_WEB_BEARER,
        "x-csrf-token": ct0,
        "x-twitter-active-user": "yes",
        "x-twitter-auth-type": "OAuth2Session",
        "x-twitter-client-language": targetLang,
      };
      if (nativeGenTxId) {
        try {
          const txId = await nativeGenTxId("https://x.com", pathname, "GET");
          if (txId && typeof txId === "string") {
            headers["x-client-transaction-id"] = txId;
          }
        } catch (_) {}
      }
      const resp = await originalFetch(`https://x.com${pathname}`, {
        method: "GET",
        credentials: "include",
        headers,
      });
      if (resp.ok) {
        const json = await resp.json().catch(() => null);
        if (json && typeof json.translation === "string" && json.translation.trim()) {
          return {
            translation: json.translation.trim(),
            source: src === "X" ? "Grok" : json.translationSource || "X",
          };
        }
      }
    }
    throw new Error("X native translateTweet returned empty translation");
  }

  window.addEventListener("message", async (event) => {
    if (event.source !== window || !event.data || event.data.channel !== CHANNEL_REQ) {
      return;
    }
    const { reqId, action, payload } = event.data;
    try {
      let data = null;
      if (action === "ping") {
        scanWebpackModules();
        data = {
          ready: document.readyState !== "loading",
          hasCt0: Boolean(readCookie("ct0")),
          hasNativeTxId: Boolean(nativeGenTxId),
          opCount: operationRegistry.size,
          viewer: currentViewer(),
        };
      } else if (action === "graphql") {
        data = await executeGraphql(payload || {});
      } else if (action === "translate_tweet") {
        data = await executeNativeTranslate(payload || {});
      } else {
        throw new Error(`Unknown page bridge action: ${action}`);
      }
      window.postMessage({ channel: CHANNEL_RES, reqId, ok: true, data }, "*");
    } catch (error) {
      window.postMessage(
        {
          channel: CHANNEL_RES,
          reqId,
          ok: false,
          error: error?.message || String(error),
        },
        "*"
      );
    }
  });
})();
