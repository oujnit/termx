// MAIN-world runtime inside https://x.com/*
// Extracts live GraphQL operation definitions, feature switches, and X's native
// x-client-transaction-id generator directly from loaded Webpack modules.
(() => {
  if (window.__TERMX_PAGE_BRIDGE_V3__) return;
  window.__TERMX_PAGE_BRIDGE_V3__ = true;

  const CHANNEL_REQ = "termx.bridge.req.v3";
  const CHANNEL_RES = "termx.bridge.res.v3";
  const X_WEB_BEARER =
    "Bearer AAAAAAAAAAAAAAAAAAAAANRILgAAAAAAnNwIzUejRCOuH5E6I8xnZz4puTs%3D1Zv7ttfk8LF81IUq16cHjhLTvJu4FA33AGWWjCpTnA";

  const FORCE_TRUE_FEATURES = new Set([
    "responsive_web_grok_show_grok_translated_post",
    "longform_notetweets_consumption_enabled",
    "longform_notetweets_rich_text_read_enabled",
    "longform_notetweets_inline_media_enabled",
    "articles_preview_enabled",
    "responsive_web_twitter_article_tweet_consumption_enabled",
    "rweb_tipjar_consumption_enabled",
  ]);
  const FORCE_TRUE_FIELD_TOGGLES = new Set([
    "withArticleRichContentState",
    "withArticlePlainText",
  ]);

  const originalFetch = window.fetch.bind(window);
  let webpackRequire = null;
  let nativeGenTxId = null;
  const operationRegistry = new Map();
  const cachedSwitches = {};

  function harvestInitialStateSwitches() {
    try {
      const fs = window.__INITIAL_STATE__?.featureSwitch;
      if (!fs) return;
      const merged = {
        ...(fs.defaultConfig || {}),
        ...(fs.user?.config || {}),
      };
      for (const [k, v] of Object.entries(merged)) {
        if (v && typeof v === "object" && "value" in v) {
          cachedSwitches[k] = Boolean(v.value);
        } else if (typeof v === "boolean") {
          cachedSwitches[k] = v;
        }
      }
    } catch (_) {}
  }

  harvestInitialStateSwitches();
  document.addEventListener("readystatechange", harvestInitialStateSwitches);
  document.addEventListener("DOMContentLoaded", harvestInitialStateSwitches);

  // Passive capture of GraphQL queryIds, featureSwitches, and fieldToggles from live X web requests.
  window.fetch = function (...args) {
    try {
      harvestInitialStateSwitches();
      const rawUrl = typeof args[0] === "string" ? args[0] : args[0]?.url;
      if (rawUrl && rawUrl.includes("/i/api/graphql/")) {
        const u = new URL(rawUrl, location.origin);
        const parts = u.pathname.split("/").filter(Boolean);
        const gqlIdx = parts.indexOf("graphql");
        if (gqlIdx >= 0 && parts.length >= gqlIdx + 3) {
          const queryId = parts[gqlIdx + 1];
          const opName = parts[gqlIdx + 2];
          let parsedFeatures = null;
          let parsedToggles = null;
          const fParam = u.searchParams.get("features");
          const tParam = u.searchParams.get("fieldToggles");
          if (fParam) {
            try {
              parsedFeatures = JSON.parse(fParam);
            } catch (_) {}
          }
          if (tParam) {
            try {
              parsedToggles = JSON.parse(tParam);
            } catch (_) {}
          }
          if (!parsedFeatures && typeof args[1]?.body === "string") {
            try {
              const bodyObj = JSON.parse(args[1].body);
              if (bodyObj?.features && typeof bodyObj.features === "object") {
                parsedFeatures = bodyObj.features;
              }
              if (bodyObj?.fieldToggles && typeof bodyObj.fieldToggles === "object") {
                parsedToggles = bodyObj.fieldToggles;
              }
            } catch (_) {}
          }
          if (parsedFeatures && typeof parsedFeatures === "object") {
            for (const [fk, fv] of Object.entries(parsedFeatures)) {
              if (typeof fv === "boolean") {
                cachedSwitches[fk] = fv;
              }
            }
          }
          const featureNames =
            parsedFeatures && typeof parsedFeatures === "object" ? Object.keys(parsedFeatures) : [];
          const fieldNames =
            parsedToggles && typeof parsedToggles === "object" ? Object.keys(parsedToggles) : [];
          const existing = operationRegistry.get(opName);
          if (!existing || (existing.featureNames.length === 0 && featureNames.length > 0)) {
            operationRegistry.set(opName, {
              queryId,
              operationName: opName,
              operationType:
                (args[1]?.method || "GET").toUpperCase() === "POST" ? "mutation" : "query",
              featureNames: featureNames.length > 0 ? featureNames : existing?.featureNames || [],
              fieldNames: fieldNames.length > 0 ? fieldNames : existing?.fieldNames || [],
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

  function registerCandidateOp(candidate) {
    if (
      !candidate ||
      typeof candidate !== "object" ||
      typeof candidate.queryId !== "string" ||
      typeof candidate.operationName !== "string"
    ) {
      return false;
    }
    const featureNames = candidate.metadata?.featureSwitches || [];
    const fieldNames = candidate.metadata?.fieldToggles || [];
    const existing = operationRegistry.get(candidate.operationName);
    if (!existing || featureNames.length >= existing.featureNames.length) {
      operationRegistry.set(candidate.operationName, {
        queryId: candidate.queryId,
        operationName: candidate.operationName,
        operationType: candidate.operationType || "query",
        featureNames: featureNames.length > 0 ? featureNames : existing?.featureNames || [],
        fieldNames: fieldNames.length > 0 ? fieldNames : existing?.fieldNames || [],
      });
    }
    return true;
  }

  function scanWebpackModules() {
    harvestInitialStateSwitches();
    const req = hookWebpack();
    if (!req || !req.c) return;
    for (const mod of Object.values(req.c)) {
      const exp = mod && mod.exports;
      if (!exp || typeof exp !== "object") continue;

      if (registerCandidateOp(exp)) {
        continue;
      }
      for (const sub of Object.values(exp)) {
        if (sub && typeof sub === "object") {
          registerCandidateOp(sub);
        }
      }

      if (!nativeGenTxId) {
        const fns = Object.values(exp).filter((v) => typeof v === "function");
        if (fns.length >= 3 && fns.length <= 7) {
          const txFn = fns.find(
            (f) => f.length === 3 && f.constructor && f.constructor.name === "AsyncFunction"
          );
          if (txFn) {
            // Pure static source inspection only — NEVER invoke unknown Webpack module functions!
            const sources = fns.map((f) => {
              try {
                return Function.prototype.toString.call(f);
              } catch {
                return "";
              }
            });
            const hasHostLiteral = sources.some(
              (src) => src.includes("https://x.com") || src.includes("https://twitter.com")
            );
            const hasMethodLiteral = sources.some(
              (src) => src.includes('"POST"') || src.includes("'POST'") || src.includes('"GET"')
            );
            if (hasHostLiteral && hasMethodLiteral) {
              nativeGenTxId = txFn;
            }
          }
        }
      }
    }
  }

  function readCookie(name) {
    const match = document.cookie.match(new RegExp("(?:^|;\\s*)" + name + "=([^;]*)"));
    return match ? decodeURIComponent(match[1]) : null;
  }

  function collectFeatureSwitches(fallbackSwitches) {
    harvestInitialStateSwitches();
    return {
      ...(fallbackSwitches && typeof fallbackSwitches === "object" ? fallbackSwitches : {}),
      ...cachedSwitches,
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
      fallbackSwitches = null,
      extraFeatures = {},
      extraFieldToggles = {},
    } = payload;

    const regOp = operationRegistry.get(opName);
    const op = regOp
      ? {
          ...regOp,
          featureNames:
            regOp.featureNames && regOp.featureNames.length > 0
              ? regOp.featureNames
              : fallbackOp?.featureNames || [],
          fieldNames:
            regOp.fieldNames && regOp.fieldNames.length > 0
              ? regOp.fieldNames
              : fallbackOp?.fieldNames || [],
        }
      : fallbackOp;
    if (!op || !op.queryId) {
      throw new Error(`GraphQL operation not found in page runtime: ${opName}`);
    }

    const ct0 = readCookie("ct0");
    if (!ct0) {
      throw new Error("Not signed in to x.com in Chrome (missing ct0 cookie)");
    }

    const switches = collectFeatureSwitches(fallbackSwitches);
    const features = {};
    for (const name of op.featureNames || []) {
      if (FORCE_TRUE_FEATURES.has(name)) {
        features[name] = true;
      } else if (Object.prototype.hasOwnProperty.call(switches, name)) {
        features[name] = Boolean(switches[name]);
      } else {
        features[name] = false;
      }
    }
    Object.assign(features, extraFeatures);

    const fieldToggles = {};
    for (const name of op.fieldNames || []) {
      fieldToggles[name] = FORCE_TRUE_FIELD_TOGGLES.has(name);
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
          const srcLang =
            json.localizedSourceLanguage ||
            json.sourceLanguage ||
            json.source_language ||
            "";
          const baseSrc = src === "X" ? "Grok" : json.translationSource || "X";
          return {
            translation: json.translation.trim(),
            source: srcLang ? `${baseSrc}:${srcLang}` : baseSrc,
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
