// TermX MV3 Background Service Worker
// Connects to `tx` Native Messaging host ("dev.termx.bridge") and executes X GraphQL
// reads (direct SW fetch or page tab) and writes (MAIN-world page tab with native txId).

const HOST_NAME = "dev.termx.bridge";
const ALARM_NAME = "termx-native-keepalive";
const X_WEB_BEARER =
  "Bearer AAAAAAAAAAAAAAAAAAAAANRILgAAAAAAnNwIzUejRCOuH5E6I8xnZz4puTs%3D1Zv7ttfk8LF81IUq16cHjhLTvJu4FA33AGWWjCpTnA";

const GQL_OP_REGEX =
  /queryId:"([A-Za-z0-9_-]+)",operationName:"([^"]+)",operationType:"(query|mutation)",metadata:\{featureSwitches:\[([^\]]*)\],fieldToggles:\[([^\]]*)\]\}/g;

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

const FALLBACK_OPS = {
  FavoriteTweet: { queryId: "lI07N6Otwv1PhnEgXILM7A", operationName: "FavoriteTweet", operationType: "mutation", featureNames: [], fieldNames: [] },
  UnfavoriteTweet: { queryId: "ZYKSe-w7KEslx3JhSIk5LA", operationName: "UnfavoriteTweet", operationType: "mutation", featureNames: [], fieldNames: [] },
  CreateBookmark: { queryId: "aoDbu3RHznuiSkQ9aNM67Q", operationName: "CreateBookmark", operationType: "mutation", featureNames: [], fieldNames: [] },
  DeleteBookmark: { queryId: "Wlmlj2-xzyS1GN3a6cj-mQ", operationName: "DeleteBookmark", operationType: "mutation", featureNames: [], fieldNames: [] },
  CreateRetweet: { queryId: "mbRO74GrOvSfRcJnlMapnQ", operationName: "CreateRetweet", operationType: "mutation", featureNames: [], fieldNames: [] },
  DeleteRetweet: { queryId: "ZyZigVsNiFO6v1dEks1eWg", operationName: "DeleteRetweet", operationType: "mutation", featureNames: [], fieldNames: [] },
};

let nativePort = null;
let reconnectTimer = null;
let directClient = null;
let directClientPromise = null;
const userCache = new Map();

function connectNativeHost() {
  if (nativePort) return;
  if (reconnectTimer) {
    clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
  try {
    const port = chrome.runtime.connectNative(HOST_NAME);
    nativePort = port;
    port.onMessage.addListener((msg) => {
      handleRpcMessage(msg, port);
    });
    port.onDisconnect.addListener(() => {
      void chrome.runtime.lastError;
      if (nativePort === port) {
        nativePort = null;
      }
      reconnectTimer = setTimeout(connectNativeHost, 1500);
    });
  } catch (_) {
    nativePort = null;
    reconnectTimer = setTimeout(connectNativeHost, 3000);
  }
}

chrome.runtime.onInstalled.addListener(() => {
  chrome.alarms.create(ALARM_NAME, { periodInMinutes: 1 });
  connectNativeHost();
});

chrome.runtime.onStartup.addListener(() => {
  chrome.alarms.create(ALARM_NAME, { periodInMinutes: 1 });
  connectNativeHost();
});

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === ALARM_NAME) {
    connectNativeHost();
  }
});

connectNativeHost();

async function getCt0Cookie() {
  const cookie = await chrome.cookies.get({ url: "https://x.com/", name: "ct0" });
  return cookie?.value || null;
}

function parseOperationsFromBundle(source, targetMap) {
  const unquote = (raw) => [...raw.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
  for (const match of source.matchAll(GQL_OP_REGEX)) {
    const [, queryId, operationName, operationType, rawFeatures, rawFields] = match;
    targetMap.set(operationName, {
      queryId,
      operationName,
      operationType,
      featureNames: unquote(rawFeatures),
      fieldNames: unquote(rawFields),
    });
  }
}

function discoverChunkUrls(html, keyword) {
  const escaped = keyword.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const nameRegex = new RegExp(`(\\d+):"([^"]*${escaped}[^"]*)"`, "g");
  const urls = [];
  for (const [, chunkId, chunkName] of html.matchAll(nameRegex)) {
    if (chunkName.startsWith("loader.")) continue;
    const hashMatches = [...html.matchAll(new RegExp(`\\b${chunkId}:"([a-f0-9]{7,})"`, "g"))];
    const hash = hashMatches.at(-1)?.[1];
    if (hash) {
      urls.push(`https://abs.twimg.com/responsive-web/client-web/${chunkName}.${hash}a.js`);
    }
  }
  return urls;
}

function extractInitialState(html) {
  const marker = "window.__INITIAL_STATE__=";
  const start = html.indexOf(marker);
  if (start < 0) return null;
  const jsonStart = start + marker.length;
  const endMarkers = [";window.__META_DATA__", ";</script>", "</script>"];
  let end = -1;
  for (const m of endMarkers) {
    const idx = html.indexOf(m, jsonStart);
    if (idx > jsonStart && (end < 0 || idx < end)) {
      end = idx;
    }
  }
  if (end < 0) return null;
  try {
    return JSON.parse(html.slice(jsonStart, end));
  } catch {
    return null;
  }
}

async function ensureDirectClient(forceReload = false) {
  if (directClient && !forceReload) return directClient;
  if (directClientPromise && !forceReload) return directClientPromise;

  directClientPromise = (async () => {
    const resp = await fetch("https://x.com/home", { credentials: "include" });
    if (!resp.ok) {
      throw new Error(`Failed to bootstrap x.com/home (HTTP ${resp.status})`);
    }
    const html = await resp.text();
    const state = extractInitialState(html);
    const switches = {
      ...(state?.featureSwitch?.defaultConfig || {}),
      ...(state?.featureSwitch?.user?.config || {}),
    };
    const flatSwitches = {};
    for (const [k, v] of Object.entries(switches)) {
      flatSwitches[k] = Boolean(v && typeof v === "object" && "value" in v ? v.value : v);
    }
    for (const forced of FORCE_TRUE_FEATURES) {
      flatSwitches[forced] = true;
    }
    const uid = state?.session?.user_id;
    const rawViewer = uid ? state?.entities?.users?.entities?.[uid] : null;
    const viewer = uid
      ? {
          id: String(uid),
          handle: rawViewer?.screen_name || "",
          name: rawViewer?.name || "",
        }
      : null;

    const ops = new Map(Object.entries(FALLBACK_OPS));
    const bundleUrls = new Set();
    const mainUrl = html.match(
      /https:\/\/abs\.twimg\.com\/responsive-web\/client-web\/main\.[^"']+\.js/
    )?.[0];
    if (mainUrl) bundleUrls.add(mainUrl);
    for (const u of discoverChunkUrls(html, "bundle.HomeTimeline")) bundleUrls.add(u);
    for (const u of discoverChunkUrls(html, "bundle.Bookmarks")) bundleUrls.add(u);
    for (const u of discoverChunkUrls(html, "bundle.Notifications")) bundleUrls.add(u);
    for (const u of discoverChunkUrls(html, "bundle.TweetDetail").slice(0, 2)) bundleUrls.add(u);
    for (const u of discoverChunkUrls(html, "bundle.Search").slice(0, 2)) bundleUrls.add(u);
    for (const u of discoverChunkUrls(html, "bundle.UserProfile").slice(0, 2)) bundleUrls.add(u);

    await Promise.all(
      [...bundleUrls].map(async (url) => {
        try {
          const r = await fetch(url);
          if (r.ok) {
            const js = await r.text();
            parseOperationsFromBundle(js, ops);
          }
        } catch (_) {}
      })
    );

    const built = { ops, switches, flatSwitches, viewer, loadedAt: Date.now() };
    directClient = built;
    directClientPromise = null;
    return built;
  })();

  try {
    return await directClientPromise;
  } catch (err) {
    directClientPromise = null;
    throw err;
  }
}

async function findOrCreateXTab(createIfMissing) {
  const tabs = await chrome.tabs.query({ url: "https://x.com/*" });
  const activeCandidate =
    tabs.find((t) => t.id && !t.discarded && t.status === "complete") ||
    tabs.find((t) => t.id && !t.discarded);
  if (activeCandidate?.id) {
    if (activeCandidate.status !== "complete") {
      await waitForTabComplete(activeCandidate.id, 12000);
    }
    return activeCandidate.id;
  }
  if (!createIfMissing) return null;

  // Only create a background tab if at least one normal browser window is open,
  // so we never pop up an unexpected window when Chrome is minimized/windowless on macOS.
  const windows = await chrome.windows.getAll({ windowTypes: ["normal"] }).catch(() => []);
  if (!windows || windows.length === 0) {
    return null;
  }

  const created = await chrome.tabs.create({
    url: "https://x.com/home",
    active: false,
    windowId: windows[0].id,
  });
  if (created.id) {
    try {
      await chrome.tabs.update(created.id, { muted: true, autoDiscardable: false });
    } catch (_) {}
    await waitForTabComplete(created.id, 15000);
    await new Promise((r) => setTimeout(r, 600));
    return created.id;
  }
  return null;
}

function waitForTabComplete(tabId, timeoutMs) {
  return new Promise((resolve) => {
    let settled = false;
    const done = () => {
      if (settled) return;
      settled = true;
      chrome.tabs.onUpdated.removeListener(listener);
      clearTimeout(timer);
      resolve();
    };
    const listener = (id, info) => {
      if (id === tabId && info.status === "complete") {
        done();
      }
    };
    const timer = setTimeout(done, timeoutMs);
    chrome.tabs.onUpdated.addListener(listener);
  });
}

function sendToTabOnce(tabId, action, payload) {
  return new Promise((resolve) => {
    chrome.tabs.sendMessage(
      tabId,
      { target: "termx-page-v2", action, payload },
      (response) => {
        if (chrome.runtime.lastError) {
          resolve({ ok: false, error: chrome.runtime.lastError.message || "Tab sendMessage error" });
          return;
        }
        resolve(response || { ok: false, error: "Empty response from page bridge" });
      }
    );
  });
}

async function reinjectBridgeScripts(tabId) {
  if (!chrome.scripting) return false;
  try {
    await chrome.scripting.executeScript({
      target: { tabId },
      files: ["page_bridge.js"],
      world: "MAIN",
    });
    await chrome.scripting.executeScript({
      target: { tabId },
      files: ["content.js"],
    });
    await new Promise((r) => setTimeout(r, 120));
    return true;
  } catch (_) {
    return false;
  }
}

async function sendToTab(tabId, action, payload) {
  const first = await sendToTabOnce(tabId, action, payload);
  if (
    !first.ok &&
    typeof first.error === "string" &&
    (first.error.includes("Receiving end does not exist") ||
      first.error.includes("Could not establish connection") ||
      first.error.includes("message port closed"))
  ) {
    const injected = await reinjectBridgeScripts(tabId);
    if (injected) {
      return sendToTabOnce(tabId, action, payload);
    }
  }
  return first;
}

async function directFetchGraphql(opName, method, variables, forceReload = false) {
  const ct0 = await getCt0Cookie();
  if (!ct0) {
    throw new Error("Chrome 中尚未登录 x.com，请先在 Chrome 打开 https://x.com 登录账号");
  }
  const client = await ensureDirectClient(forceReload);
  const op = client.ops.get(opName);
  if (!op) {
    throw new Error(`Operation metadata unavailable for ${opName}`);
  }

  const features = {};
  for (const name of op.featureNames || []) {
    if (FORCE_TRUE_FEATURES.has(name)) {
      features[name] = true;
    } else {
      features[name] = Boolean(client.flatSwitches?.[name]);
    }
  }
  const fieldToggles = {};
  for (const name of op.fieldNames || []) {
    fieldToggles[name] = FORCE_TRUE_FIELD_TOGGLES.has(name);
  }

  const httpMethod = method.toUpperCase();
  let url = `https://x.com/i/api/graphql/${op.queryId}/${opName}`;
  let body = undefined;
  if (httpMethod === "GET") {
    const params = new URLSearchParams();
    params.set("variables", JSON.stringify(variables));
    if (Object.keys(features).length > 0) params.set("features", JSON.stringify(features));
    if (Object.keys(fieldToggles).length > 0) params.set("fieldToggles", JSON.stringify(fieldToggles));
    url += `?${params.toString()}`;
  } else {
    const payload = { variables, queryId: op.queryId };
    if (Object.keys(features).length > 0) payload.features = features;
    if (Object.keys(fieldToggles).length > 0) payload.fieldToggles = fieldToggles;
    body = JSON.stringify(payload);
  }

  const resp = await fetch(url, {
    method: httpMethod,
    credentials: "include",
    headers: {
      authorization: X_WEB_BEARER,
      "content-type": "application/json",
      "x-csrf-token": ct0,
      "x-twitter-active-user": "yes",
      "x-twitter-auth-type": "OAuth2Session",
      "x-twitter-client-language": "zh-cn",
    },
    body,
  });

  const text = await resp.text();
  let json = null;
  try {
    json = JSON.parse(text);
  } catch (_) {}

  if (!resp.ok) {
    if (!forceReload && (resp.status === 400 || resp.status === 404)) {
      return directFetchGraphql(opName, method, variables, true);
    }
    const detail = json?.errors?.[0]?.message || text.slice(0, 200) || `HTTP ${resp.status}`;
    const err = new Error(`X GraphQL ${opName} failed (${resp.status}): ${detail}`);
    err.status = resp.status;
    throw err;
  }

  return { json, viewer: client.viewer };
}

async function runGraphql(opName, method, variables, { requirePageTab = false } = {}) {
  const ct0 = await getCt0Cookie();
  if (!ct0) {
    throw new Error("Chrome 中尚未登录 x.com，请先在 Chrome 打开 https://x.com 登录账号");
  }

  // Prefer an existing x.com tab (or create a background tab when required for heavy mutations)
  const tabId = await findOrCreateXTab(requirePageTab);
  if (tabId) {
    let fallbackOp = directClient?.ops?.get(opName) || FALLBACK_OPS[opName] || null;
    if (!fallbackOp || !directClient?.flatSwitches) {
      try {
        const client = await ensureDirectClient(false);
        fallbackOp = fallbackOp || client.ops.get(opName) || null;
      } catch (_) {}
    }
    const pageRes = await sendToTab(tabId, "graphql", {
      opName,
      method,
      variables,
      fallbackOp,
      fallbackSwitches: directClient?.flatSwitches || null,
    });
    if (pageRes.ok && pageRes.data?.json) {
      return {
        json: pageRes.data.json,
        viewer: pageRes.data.viewer || directClient?.viewer || null,
      };
    }
    if (requirePageTab) {
      // Retry once with refreshed bundle metadata, and if tab messaging still fails,
      // fall back to direct Service Worker GraphQL fetch so likes/bookmarks still succeed!
      try {
        const client = await ensureDirectClient(true);
        const retryRes = await sendToTab(tabId, "graphql", {
          opName,
          method,
          variables,
          fallbackOp: client.ops.get(opName) || FALLBACK_OPS[opName] || null,
          fallbackSwitches: client.flatSwitches || null,
        });
        if (retryRes.ok && retryRes.data?.json) {
          return {
            json: retryRes.data.json,
            viewer: retryRes.data.viewer || client.viewer,
          };
        }
      } catch (_) {}
      return directFetchGraphql(opName, method, variables, false);
    }
  }

  // Tabless path via Service Worker direct fetch (works even when all Chrome windows are closed!).
  try {
    return await directFetchGraphql(opName, method, variables, false);
  } catch (err) {
    const bgTabId = await findOrCreateXTab(true);
    if (!bgTabId) throw err;
    const client = await ensureDirectClient(false).catch(() => null);
    const pageRes = await sendToTab(bgTabId, "graphql", {
      opName,
      method,
      variables,
      fallbackOp: client?.ops?.get(opName) || FALLBACK_OPS[opName] || null,
      fallbackSwitches: client?.flatSwitches || null,
    });
    if (pageRes.ok && pageRes.data?.json) {
      return {
        json: pageRes.data.json,
        viewer: pageRes.data.viewer || client?.viewer || null,
      };
    }
    throw err;
  }
}

// --- JSON Normalization ---

function decodeHtmlEntities(str) {
  if (!str || typeof str !== "string") return "";
  return str
    .replace(/&amp;/g, "&")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'");
}

function unwrapResult(node) {
  let cur = node;
  for (let i = 0; i < 6 && cur && typeof cur === "object"; i++) {
    if (cur.result && typeof cur.result === "object") {
      cur = cur.result;
    } else if (cur.tweet && typeof cur.tweet === "object") {
      cur = cur.tweet;
    } else {
      break;
    }
  }
  return cur;
}

function extractUser(userNode) {
  const u = unwrapResult(userNode);
  if (!u || typeof u !== "object") return null;
  const legacy = u.legacy || {};
  const core = u.core || {};
  const handle = core.screen_name || legacy.screen_name || "";
  const name = core.name || legacy.name || handle || "Unknown";
  const id = String(u.rest_id || u.id_str || legacy.id_str || "");
  if (!id && !handle) return null;
  return {
    id,
    handle,
    name: decodeHtmlEntities(name),
    verified: Boolean(u.is_blue_verified || legacy.verified),
    bio: decodeHtmlEntities(legacy.description || ""),
    followers_count: Number(legacy.followers_count || 0),
    following_count: Number(legacy.friends_count || 0),
  };
}

function extractArticleContent(tweet) {
  const article = unwrapResult(tweet?.article?.article_results || tweet?.article);
  if (!article || typeof article !== "object") return null;

  const title = typeof article.title === "string" ? article.title.trim() : "";
  const plainText =
    typeof article.plain_text === "string" && article.plain_text.trim()
      ? article.plain_text.trim()
      : "";

  let blocksText = "";
  const blocks = article.content_state?.blocks;
  if (!plainText && Array.isArray(blocks) && blocks.length > 0) {
    blocksText = blocks
      .map((b) => (typeof b?.text === "string" ? b.text.trimEnd() : ""))
      .filter((line, idx, arr) => line.length > 0 || (idx > 0 && arr[idx - 1].length > 0))
      .join("\n\n")
      .trim();
  }

  const previewText =
    typeof article.preview_text === "string" ? article.preview_text.trim() : "";
  const fullBody = plainText || blocksText;
  const body = fullBody || previewText;
  if (!title && !body) return null;

  const formatted =
    title && body
      ? `📄 ${title}\n\n${body}`
      : title
        ? `📄 ${title}`
        : body;

  const coverUrl =
    article.cover_media?.media_info?.original_img_url ||
    article.cover_media?.media_results?.result?.media_info?.original_img_url ||
    null;

  return {
    text: formatted,
    isTruncated: Boolean(!fullBody && previewText),
    coverUrl,
  };
}

function parseTweetObject(rawNode, retweetDepth = 0, quoteDepth = 0) {
  const tweet = unwrapResult(rawNode);
  if (!tweet || typeof tweet !== "object") return null;
  const typename = tweet.__typename;
  if (typename === "TweetTombstone" || typename === "TweetUnavailable") {
    return null;
  }
  const legacy = tweet.legacy;
  const restId = String(tweet.rest_id || legacy?.id_str || "");
  if (!restId || !legacy) return null;

  // Handle pure Retweet wrapper: unwrap inner original tweet without consuming quoteDepth
  if (retweetDepth < 2 && legacy.retweeted_status_result) {
    const reposter = extractUser(tweet.core?.user_results || tweet.author_results);
    const inner = parseTweetObject(legacy.retweeted_status_result, retweetDepth + 1, quoteDepth);
    if (inner) {
      inner.reposted_by = reposter ? `${reposter.name} (@${reposter.handle})` : "Retweeted";
      return inner;
    }
  }

  const author = extractUser(tweet.core?.user_results || tweet.author_results || legacy.user_results) || {
    id: String(legacy.user_id_str || ""),
    handle: "unknown",
    name: "Unknown",
    verified: false,
  };

  const noteResult = unwrapResult(tweet.note_tweet?.note_tweet_results);
  const noteText =
    typeof noteResult?.text === "string" && noteResult.text.trim() ? noteResult.text : null;
  const articleInfo = extractArticleContent(tweet);

  let rawText =
    noteText ||
    articleInfo?.text ||
    legacy.full_text ||
    legacy.text ||
    "";

  const isTruncated = Boolean(
    (tweet.note_tweet?.is_expandable && !noteText) || articleInfo?.isTruncated
  );

  // Replace t.co shortened links with expanded URLs across both note_tweet and legacy entities
  const urls = [];
  const seenUrls = new Set();
  const urlEntities = [
    ...(noteResult?.entity_set?.urls || []),
    ...(legacy.entities?.urls || []),
  ];
  for (const u of urlEntities) {
    if (u?.url && u?.expanded_url) {
      rawText = rawText.split(u.url).join(u.expanded_url);
      if (!seenUrls.has(u.expanded_url)) {
        seenUrls.add(u.expanded_url);
        urls.push(u.expanded_url);
      }
    }
  }

  const mediaList = [];
  const rawMedia = legacy.extended_entities?.media || legacy.entities?.media || [];
  for (const m of rawMedia) {
    if (!m) continue;
    if (m.url) {
      rawText = rawText.split(m.url).join("").trimEnd();
    }
    const previewUrl = m.media_url_https || m.media_url || "";
    if (!previewUrl) continue;
    let kind = "photo";
    let videoUrl = null;
    if (m.type === "video" || m.type === "animated_gif") {
      kind = m.type === "animated_gif" ? "gif" : "video";
      const variants = (m.video_info?.variants || [])
        .filter((v) => v?.content_type === "video/mp4" && v?.url)
        .sort((a, b) => (b.bitrate || 0) - (a.bitrate || 0));
      videoUrl = variants[0]?.url || null;
    }
    mediaList.push({
      kind,
      url: previewUrl,
      video_url: videoUrl,
      width: Number(m.original_info?.width || m.sizes?.large?.w || 0),
      height: Number(m.original_info?.height || m.sizes?.large?.h || 0),
    });
  }
  if (mediaList.length === 0 && articleInfo?.coverUrl) {
    mediaList.push({
      kind: "photo",
      url: articleInfo.coverUrl,
      video_url: null,
      width: 0,
      height: 0,
    });
  }

  let quoted = null;
  if (quoteDepth < 1 && (tweet.quoted_status_result || legacy.quoted_status_result)) {
    quoted = parseTweetObject(
      tweet.quoted_status_result || legacy.quoted_status_result,
      0,
      quoteDepth + 1
    );
  }

  const viewCountRaw = tweet.views?.count;
  const viewCount = viewCountRaw ? Number(viewCountRaw) || 0 : 0;
  const cleanedText = decodeHtmlEntities(rawText).trim();

  // Extract inline Grok auto-translation when returned directly by X GraphQL
  let translation = null;
  let translationSource = null;
  const grokTr = tweet.grok_translated_post_with_availability;
  if (grokTr?.is_available && typeof grokTr?.data?.translation === "string") {
    let trRaw = grokTr.data.translation;
    const trUrls = grokTr.data?.entities?.urls || urlEntities;
    for (const u of trUrls) {
      if (u?.url && u?.expanded_url) {
        trRaw = trRaw.split(u.url).join(u.expanded_url);
      }
    }
    for (const m of rawMedia) {
      if (m?.url) {
        trRaw = trRaw.split(m.url).join("").trimEnd();
      }
    }
    const cleanTr = decodeHtmlEntities(trRaw).trim();
    if (cleanTr && cleanTr !== cleanedText) {
      translation = cleanTr;
      translationSource = "Grok";
    }
  }

  return {
    id: restId,
    conversation_id: String(legacy.conversation_id_str || restId),
    author_id: author.id,
    author_name: author.name,
    author_handle: author.handle,
    author_verified: author.verified,
    created_at: legacy.created_at || "",
    lang: String(legacy.lang || ""),
    text: cleanedText,
    is_truncated: isTruncated,
    translation,
    translation_source: translationSource,
    reply_count: Number(legacy.reply_count || 0),
    retweet_count: Number(legacy.retweet_count || 0) + Number(legacy.quote_count || 0),
    like_count: Number(legacy.favorite_count || 0),
    view_count: viewCount,
    favorited: Boolean(legacy.favorited),
    bookmarked: Boolean(legacy.bookmarked),
    retweeted: Boolean(legacy.retweeted),
    in_reply_to_id: legacy.in_reply_to_status_id_str ? String(legacy.in_reply_to_status_id_str) : null,
    in_reply_to_handle: legacy.in_reply_to_screen_name || null,
    reposted_by: null,
    quoted,
    media: mediaList,
    urls,
  };
}

function normalizeTimeline(rootJson) {
  const tweets = [];
  const seenIds = new Set();
  let topCursor = null;
  let bottomCursor = null;

  function visit(node) {
    if (!node || typeof node !== "object") return;
    if (Array.isArray(node)) {
      for (const item of node) visit(item);
      return;
    }

    // Skip promoted / ad entries cleanly
    if (typeof node.entryId === "string" && node.entryId.startsWith("promoted-")) {
      return;
    }
    if (node.promotedMetadata || node.itemContent?.promotedMetadata) {
      return;
    }

    // Capture pagination cursors
    if (typeof node.value === "string") {
      const cType = node.cursorType || "";
      const eId = typeof node.entryId === "string" ? node.entryId : "";
      if (cType === "Top" || eId.startsWith("cursor-top-")) {
        topCursor = topCursor || node.value;
      } else if (
        cType === "Bottom" ||
        cType === "ShowMoreThreads" ||
        eId.startsWith("cursor-bottom-")
      ) {
        bottomCursor = node.value;
      }
    }

    // Check if this is an itemContent / tweet_results wrapper
    if (node.tweet_results) {
      const parsed = parseTweetObject(node.tweet_results, 0);
      if (parsed && !seenIds.has(parsed.id)) {
        seenIds.add(parsed.id);
        tweets.push(parsed);
      }
      return;
    }

    for (const val of Object.values(node)) {
      if (val && typeof val === "object") {
        visit(val);
      }
    }
  }

  visit(rootJson);
  return {
    tweets,
    top_cursor: topCursor,
    bottom_cursor: bottomCursor,
  };
}

function base64ToUint8Array(b64) {
  const binary = atob(b64);
  const len = binary.length;
  const bytes = new Uint8Array(len);
  for (let i = 0; i < len; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

async function uploadSingleMedia({ base64, mime }) {
  const ct0 = await getCt0Cookie();
  if (!ct0) {
    throw new Error("Chrome 中尚未登录 x.com，无法上传图片");
  }
  const bytes = base64ToUint8Array(base64);
  if (bytes.byteLength === 0) {
    throw new Error("待上传图片数据为空");
  }
  const mediaType = mime || "image/png";
  const category = mediaType === "image/gif" ? "tweet_gif" : "tweet_image";
  const baseHeaders = {
    authorization: X_WEB_BEARER,
    "x-csrf-token": ct0,
    "x-twitter-active-user": "yes",
    "x-twitter-auth-type": "OAuth2Session",
  };

  // 1. INIT (always read media_id_string to avoid JS 64-bit integer precision loss!)
  const initParams = new URLSearchParams({
    command: "INIT",
    total_bytes: String(bytes.byteLength),
    media_type: mediaType,
    media_category: category,
  });
  const initResp = await fetch(`https://upload.x.com/i/media/upload.json?${initParams}`, {
    method: "POST",
    credentials: "include",
    headers: baseHeaders,
  });
  const initJson = await initResp.json().catch(() => null);
  if (!initResp.ok || !initJson?.media_id_string) {
    const errMsg =
      initJson?.errors?.[0]?.message || initJson?.error || `HTTP ${initResp.status}`;
    throw new Error(`图片上传初始化失败: ${errMsg}`);
  }
  const mediaId = String(initJson.media_id_string);

  // 2. APPEND (4 MiB segments)
  const CHUNK_SIZE = 4 * 1024 * 1024;
  let segIndex = 0;
  for (let offset = 0; offset < bytes.byteLength; offset += CHUNK_SIZE) {
    const slice = bytes.subarray(offset, Math.min(offset + CHUNK_SIZE, bytes.byteLength));
    const form = new FormData();
    form.append("media", new Blob([slice], { type: "application/octet-stream" }), "blob");
    const appendParams = new URLSearchParams({
      command: "APPEND",
      media_id: mediaId,
      segment_index: String(segIndex),
    });
    const appendResp = await fetch(
      `https://upload.x.com/i/media/upload.json?${appendParams}`,
      {
        method: "POST",
        credentials: "include",
        headers: baseHeaders,
        body: form,
      }
    );
    if (!appendResp.ok) {
      const txt = await appendResp.text().catch(() => "");
      throw new Error(`图片分片上传失败 (HTTP ${appendResp.status}): ${txt.slice(0, 120)}`);
    }
    segIndex += 1;
  }

  // 3. FINALIZE
  const finParams = new URLSearchParams({
    command: "FINALIZE",
    media_id: mediaId,
  });
  const finResp = await fetch(`https://upload.x.com/i/media/upload.json?${finParams}`, {
    method: "POST",
    credentials: "include",
    headers: baseHeaders,
  });
  const finJson = await finResp.json().catch(() => null);
  if (!finResp.ok) {
    const errMsg =
      finJson?.errors?.[0]?.message || finJson?.error || `HTTP ${finResp.status}`;
    throw new Error(`图片上传完成确认失败: ${errMsg}`);
  }

  // 4. Optional async STATUS polling (e.g. for animated GIFs)
  let proc = finJson?.processing_info;
  let polls = 0;
  while (proc && proc.state && proc.state !== "succeeded" && polls < 20) {
    if (proc.state === "failed") {
      throw new Error(proc.error?.message || "X 服务端处理图片失败");
    }
    const waitSec = Math.min(Math.max(Number(proc.check_after_secs) || 1, 1), 4);
    await new Promise((r) => setTimeout(r, waitSec * 1000));
    const stParams = new URLSearchParams({
      command: "STATUS",
      media_id: mediaId,
    });
    const stResp = await fetch(`https://upload.x.com/i/media/upload.json?${stParams}`, {
      method: "GET",
      credentials: "include",
      headers: baseHeaders,
    });
    const stJson = await stResp.json().catch(() => null);
    proc = stJson?.processing_info;
    polls += 1;
  }

  return mediaId;
}

function arrayBufferToBase64(buffer) {
  const bytes = new Uint8Array(buffer);
  const chunkSize = 0x8000;
  let binary = "";
  for (let i = 0; i < bytes.length; i += chunkSize) {
    binary += String.fromCharCode.apply(null, bytes.subarray(i, i + chunkSize));
  }
  return btoa(binary);
}

// --- RPC Dispatcher ---

async function dispatchOp(msg) {
  const op = msg.op;

  if (op === "ping" || op === "me") {
    const ct0 = await getCt0Cookie();
    if (!ct0) {
      return { signed_in: false, viewer: null };
    }
    try {
      const client = await ensureDirectClient(false);
      return { signed_in: true, viewer: client.viewer };
    } catch {
      return { signed_in: true, viewer: directClient?.viewer || null };
    }
  }

  if (op === "feed") {
    const kind = msg.kind || "for_you";
    const cursor = msg.cursor || undefined;
    if (kind === "for_you" || kind === "following") {
      const gqlOp = kind === "for_you" ? "HomeTimeline" : "HomeLatestTimeline";
      const vars = {
        count: 25,
        includePromotedContent: false,
        latestControlAvailable: true,
        requestContext: cursor ? undefined : "launch",
        withCommunity: true,
      };
      if (cursor) vars.cursor = cursor;
      const { json, viewer } = await runGraphql(gqlOp, "GET", vars);
      return { ...normalizeTimeline(json), viewer };
    }
    if (kind === "bookmarks") {
      const vars = { count: 25, includePromotedContent: false };
      if (cursor) vars.cursor = cursor;
      const { json, viewer } = await runGraphql("Bookmarks", "GET", vars);
      return { ...normalizeTimeline(json), viewer };
    }
    if (kind === "mentions") {
      const client = await ensureDirectClient(false);
      const handle = client.viewer?.handle;
      if (!handle) {
        throw new Error("无法识别当前登录用户名以查询提及列表");
      }
      const vars = {
        rawQuery: `@${handle}`,
        count: 25,
        querySource: "typed_query",
        product: "Latest",
      };
      if (cursor) vars.cursor = cursor;
      const { json, viewer } = await runGraphql("SearchTimeline", "GET", vars);
      return { ...normalizeTimeline(json), viewer };
    }
    throw new Error(`Unsupported feed kind: ${kind}`);
  }

  if (op === "thread") {
    const vars = {
      focalTweetId: String(msg.tweet_id),
      with_rux_injections: false,
      rankingMode: "Relevance",
      includePromotedContent: false,
      withCommunity: true,
      withQuickPromoteEligibilityTweetFields: true,
      withBirdwatchNotes: true,
      withVoice: true,
      withV2Timeline: true,
    };
    if (msg.cursor) vars.cursor = msg.cursor;
    const { json, viewer } = await runGraphql("TweetDetail", "GET", vars);
    return { ...normalizeTimeline(json), viewer };
  }

  if (op === "search") {
    const vars = {
      rawQuery: String(msg.query || ""),
      count: 25,
      querySource: "typed_query",
      product: msg.product || "Latest",
    };
    if (msg.cursor) vars.cursor = msg.cursor;
    const { json, viewer } = await runGraphql("SearchTimeline", "GET", vars);
    return { ...normalizeTimeline(json), viewer };
  }

  if (op === "user_tweets") {
    const cleanHandle = String(msg.handle || "").replace(/^@/, "").trim();
    if (!cleanHandle) throw new Error("Missing @handle");
    let profile = userCache.get(cleanHandle.toLowerCase());
    if (!profile) {
      const { json: uJson } = await runGraphql("UserByScreenName", "GET", {
        screen_name: cleanHandle,
        withSafetyModeUserFields: true,
      });
      profile = extractUser(uJson?.data?.user);
      if (!profile || !profile.id) {
        throw new Error(`未找到用户 @${cleanHandle}`);
      }
      userCache.set(cleanHandle.toLowerCase(), profile);
    }
    const vars = {
      userId: profile.id,
      count: 25,
      includePromotedContent: false,
      withQuickPromoteEligibilityTweetFields: true,
      withVoice: true,
      withV2Timeline: true,
    };
    if (msg.cursor) vars.cursor = msg.cursor;
    const { json, viewer } = await runGraphql("UserTweets", "GET", vars);
    return { ...normalizeTimeline(json), profile, viewer };
  }

  if (op === "like" || op === "unlike") {
    const gqlOp = op === "like" ? "FavoriteTweet" : "UnfavoriteTweet";
    const { json } = await runGraphql(
      gqlOp,
      "POST",
      { tweet_id: String(msg.tweet_id) },
      { requirePageTab: true }
    );
    const errCode = json?.errors?.[0]?.code;
    if (json?.errors?.length && errCode !== 139 && errCode !== 144) {
      throw new Error(json.errors[0].message || `${gqlOp} failed`);
    }
    return { tweet_id: String(msg.tweet_id), favorited: op === "like" };
  }

  if (op === "bookmark" || op === "unbookmark") {
    const gqlOp = op === "bookmark" ? "CreateBookmark" : "DeleteBookmark";
    const { json } = await runGraphql(
      gqlOp,
      "POST",
      { tweet_id: String(msg.tweet_id) },
      { requirePageTab: true }
    );
    if (json?.errors?.length) {
      throw new Error(json.errors[0].message || `${gqlOp} failed`);
    }
    return { tweet_id: String(msg.tweet_id), bookmarked: op === "bookmark" };
  }

  if (op === "retweet" || op === "unretweet") {
    const gqlOp = op === "retweet" ? "CreateRetweet" : "DeleteRetweet";
    const vars =
      op === "retweet"
        ? { tweet_id: String(msg.tweet_id), dark_request: false }
        : { source_tweet_id: String(msg.tweet_id), dark_request: false };
    const { json } = await runGraphql(gqlOp, "POST", vars, { requirePageTab: true });
    if (json?.errors?.length) {
      throw new Error(json.errors[0].message || `${gqlOp} failed`);
    }
    return { tweet_id: String(msg.tweet_id), retweeted: op === "retweet" };
  }

  if (op === "post_tweet") {
    const text = String(msg.text || "").trim();
    const attachments = Array.isArray(msg.attachments) ? msg.attachments.slice(0, 4) : [];
    if (!text && attachments.length === 0) {
      throw new Error("推文文字与图片不能同时为空");
    }

    const mediaEntities = [];
    for (const att of attachments) {
      if (att && att.base64) {
        const mediaId = await uploadSingleMedia({
          base64: att.base64,
          mime: att.mime || "image/png",
        });
        mediaEntities.push({
          media_id: mediaId,
          tagged_users: [],
        });
      }
    }

    const vars = {
      tweet_text: text,
      dark_request: false,
      media: {
        media_entities: mediaEntities,
        possibly_sensitive: false,
      },
      semantic_annotation_ids: [],
    };
    if (msg.reply_to_id) {
      vars.reply = {
        in_reply_to_tweet_id: String(msg.reply_to_id),
        exclude_reply_user_ids: [],
      };
    }
    if (msg.quote_url) {
      vars.attachment_url = String(msg.quote_url);
    }
    const { json } = await runGraphql("CreateTweet", "POST", vars, {
      requirePageTab: true,
    });
    if (json?.errors?.length && !json?.data?.create_tweet?.tweet_results) {
      throw new Error(json.errors[0].message || "发布推文失败");
    }
    const created = parseTweetObject(json?.data?.create_tweet?.tweet_results, 0);
    return { tweet: created };
  }

  if (op === "fetch_media") {
    let url = String(msg.url || "");
    if (!url) throw new Error("Missing media URL");
    if (url.includes("pbs.twimg.com/media/") && !url.includes("name=")) {
      url += (url.includes("?") ? "&" : "?") + "name=medium";
    }
    const resp = await fetch(url);
    if (!resp.ok) {
      throw new Error(`Media download failed (HTTP ${resp.status})`);
    }
    const buf = await resp.arrayBuffer();
    if (buf.byteLength > 16 * 1024 * 1024) {
      throw new Error("Media exceeds 16 MiB bridge transfer limit");
    }
    return {
      mime: resp.headers.get("content-type") || "image/jpeg",
      base64: arrayBufferToBase64(buf),
    };
  }

  if (op === "translate") {
    const tweetId = String(msg.tweet_id || "");
    const rawText = String(msg.text || "").trim();
    const targetLang = String(msg.target_lang || "zh-cn");

    // Tier 1: X official native Strato Grok / X translation service
    if (tweetId) {
      const tabId = await findOrCreateXTab(false);
      if (tabId) {
        const pageRes = await sendToTab(tabId, "translate_tweet", {
          tweetId,
          targetLang,
        });
        if (pageRes.ok && pageRes.data?.translation) {
          return {
            tweet_id: tweetId,
            translation: decodeHtmlEntities(pageRes.data.translation),
            source: pageRes.data.source || "Grok",
          };
        }
      }

      const ct0 = await getCt0Cookie();
      if (ct0) {
        for (const src of ["X", "Google"]) {
          try {
            const path = `/i/api/1.1/strato/column/None/tweetId=${tweetId},destinationLanguage=None,translationSource=Some(${src}),feature=None,timeout=None,onlyCached=None/translation/service/translateTweet`;
            const resp = await fetch(`https://x.com${path}`, {
              method: "GET",
              credentials: "include",
              headers: {
                authorization: X_WEB_BEARER,
                "x-csrf-token": ct0,
                "x-twitter-active-user": "yes",
                "x-twitter-auth-type": "OAuth2Session",
                "x-twitter-client-language": targetLang,
              },
            });
            if (resp.ok) {
              const data = await resp.json().catch(() => null);
              if (data && typeof data.translation === "string" && data.translation.trim()) {
                return {
                  tweet_id: tweetId,
                  translation: decodeHtmlEntities(data.translation.trim()),
                  source: src === "X" ? "Grok" : data.translationSource || "X",
                };
              }
            }
          } catch (_) {}
        }
      }
    }

    // Tier 2: Chrome built-in lightweight dictionary/translation fallback so cold/quoted posts never fail
    if (rawText) {
      const q = encodeURIComponent(rawText);
      const fallbackUrl = `https://clients5.google.com/translate_a/t?client=dict-chrome-ex&sl=auto&tl=zh-CN&q=${q}`;
      const resp = await fetch(fallbackUrl);
      if (resp.ok) {
        const data = await resp.json().catch(() => null);
        // Formats: [["译文", "en"]] or ["译文"]
        let translated = "";
        if (Array.isArray(data)) {
          if (Array.isArray(data[0])) {
            translated = data.map((item) => (Array.isArray(item) ? item[0] : "")).join("");
          } else if (typeof data[0] === "string") {
            translated = data[0];
          }
        }
        if (translated.trim()) {
          return {
            tweet_id: tweetId,
            translation: translated.trim(),
            source: "译",
          };
        }
      }
    }

    throw new Error("暂时无法获取该推文的译文");
  }

  throw new Error(`Unknown bridge op: ${op}`);
}

async function handleRpcMessage(msg, port) {
  if (!msg || typeof msg.id === "undefined") return;
  const id = msg.id;
  try {
    const result = await dispatchOp(msg);
    port.postMessage({ id, ok: true, result });
  } catch (err) {
    port.postMessage({
      id,
      ok: false,
      error: err?.message || String(err),
    });
  }
}
