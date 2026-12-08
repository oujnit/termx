//! Dual-role Chrome Native Messaging relay (`run_native_host`) and async TUI worker (`spawn_worker`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine;
use directories::ProjectDirs;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::media_cache;
use crate::model::{BridgeCommand, FeedKind, Tweet, UserProfile, Viewer, WorkerEvent};
use crate::store::Store;

pub const EXTENSION_ID: &str = "gjcgohbobigfnbjbgcdihndfcdnjonoj";
pub const EXPECTED_EXTENSION_VERSION: &str = "0.4.8";
pub const HOST_NAME: &str = "dev.termx.bridge";
pub const DEFAULT_BRIDGE_PORT: u16 = 17472;

const MAX_FRAME_BYTES: usize = 24 * 1024 * 1024;
/// Chromium `NativeMessageProcessHost` enforces a strict 1 MiB limit on frames written
/// from Native Host stdout -> Chrome extension; keep each upload chunk at 384 KiB raw
/// (~512 KiB base64) so multi-image posts never trip Chrome's 1 MiB pipe limit.
const UPLOAD_CHUNK_RAW_BYTES: usize = 384 * 1024;
const RPC_TIMEOUT: Duration = Duration::from_secs(35);

const EXT_MANIFEST: &str = include_str!("../extension/manifest.json");
const EXT_POPUP: &str = include_str!("../extension/popup.html");
const EXT_CONTENT: &str = include_str!("../extension/content.js");
const EXT_PAGE_BRIDGE: &str = include_str!("../extension/page_bridge.js");
const EXT_BACKGROUND: &str = include_str!("../extension/background.js");

#[must_use]
pub fn bridge_port() -> u16 {
    std::env::var("TERMX_BRIDGE_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(DEFAULT_BRIDGE_PORT)
}

#[must_use]
pub fn app_data_dir() -> Result<PathBuf> {
    if let Some(custom) = std::env::var_os("TERMX_DATA_DIR") {
        return Ok(PathBuf::from(custom));
    }
    let dirs = ProjectDirs::from("dev", "termx", "Termx")
        .ok_or_else(|| anyhow!("Could not resolve user data directory"))?;
    Ok(dirs.data_dir().to_path_buf())
}

#[must_use]
pub fn is_native_host_arg(arg: &str) -> bool {
    arg.starts_with("chrome-extension://")
}

pub struct InstallReport {
    pub extension_dir: PathBuf,
    pub host_manifests: Vec<PathBuf>,
    pub binary_path: PathBuf,
}

pub fn install_extension() -> Result<InstallReport> {
    let data_dir = app_data_dir()?;
    let ext_dir = data_dir.join("extension");
    std::fs::create_dir_all(&ext_dir)?;

    for (name, content) in [
        ("manifest.json", EXT_MANIFEST),
        ("popup.html", EXT_POPUP),
        ("content.js", EXT_CONTENT),
        ("page_bridge.js", EXT_PAGE_BRIDGE),
        ("background.js", EXT_BACKGROUND),
    ] {
        std::fs::write(ext_dir.join(name), content)
            .with_context(|| format!("Failed to write extension/{name}"))?;
    }

    let binary_path = std::env::current_exe()
        .context("Failed to determine current executable path")?
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from("tx"));

    let manifest_payload = serde_json::to_vec_pretty(&json!({
        "name": HOST_NAME,
        "description": "TermX local browser bridge",
        "path": binary_path.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": [
            format!("chrome-extension://{EXTENSION_ID}/")
        ]
    }))?;

    let mut host_manifests = Vec::new();
    for dir in candidate_native_host_dirs() {
        std::fs::create_dir_all(&dir)?;
        let file_path = dir.join(format!("{HOST_NAME}.json"));
        std::fs::write(&file_path, &manifest_payload)?;
        host_manifests.push(file_path);
    }

    Ok(InstallReport {
        extension_dir: ext_dir,
        host_manifests,
        binary_path,
    })
}

fn candidate_native_host_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return dirs;
    };

    #[cfg(target_os = "macos")]
    {
        let app_support = home.join("Library/Application Support");
        let chrome_default = app_support.join("Google/Chrome/NativeMessagingHosts");
        dirs.push(chrome_default);
        for extra in [
            "Microsoft Edge",
            "BraveSoftware/Brave-Browser",
            "Chromium",
            "Arc/User Data",
        ] {
            let base = app_support.join(extra);
            if base.is_dir() {
                dirs.push(base.join("NativeMessagingHosts"));
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let cfg = home.join(".config");
        dirs.push(cfg.join("google-chrome/NativeMessagingHosts"));
        for extra in ["microsoft-edge", "BraveSoftware/Brave-Browser", "chromium"] {
            let base = cfg.join(extra);
            if base.is_dir() {
                dirs.push(base.join("NativeMessagingHosts"));
            }
        }
    }

    dirs
}

pub struct StatusReport {
    pub bridge_listening: bool,
    pub signed_in: bool,
    pub viewer: Option<Viewer>,
    pub extension_version: Option<String>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadOutcome {
    Offline,
    Reloaded,
    DeferredWindowless,
    LegacyUnsupported,
}

/// Attempts to hot-reload the running Chrome extension over the active bridge port.
pub async fn request_extension_reload() -> ReloadOutcome {
    let port = bridge_port();
    let Ok(Ok(stream)) = tokio::time::timeout(
        Duration::from_millis(1200),
        TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    else {
        return ReloadOutcome::Offline;
    };

    let (mut reader, mut writer) = stream.into_split();
    let Ok(req_bytes) = serde_json::to_vec(&json!({ "id": 1, "op": "reload_extension" })) else {
        return ReloadOutcome::LegacyUnsupported;
    };
    if write_frame(&mut writer, &req_bytes).await.is_err() {
        return ReloadOutcome::Offline;
    }

    match tokio::time::timeout(Duration::from_secs(3), read_frame(&mut reader)).await {
        Ok(Ok(Some(bytes))) => {
            let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
                return ReloadOutcome::LegacyUnsupported;
            };
            if val.get("ok").and_then(Value::as_bool) == Some(true) {
                let deferred = val
                    .get("result")
                    .and_then(|r| r.get("deferred_windowless"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if deferred {
                    ReloadOutcome::DeferredWindowless
                } else {
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                    ReloadOutcome::Reloaded
                }
            } else {
                ReloadOutcome::LegacyUnsupported
            }
        }
        _ => ReloadOutcome::LegacyUnsupported,
    }
}

pub async fn check_status() -> StatusReport {
    let port = bridge_port();
    let started = Instant::now();
    let first_try = tokio::time::timeout(
        Duration::from_secs(2),
        TcpStream::connect(("127.0.0.1", port)),
    )
    .await;
    let stream = match first_try {
        Ok(Ok(s)) => s,
        _ => {
            if maybe_wake_windowless_chrome_profile().await
                && let Ok(Ok(s)) = tokio::time::timeout(
                    Duration::from_secs(2),
                    TcpStream::connect(("127.0.0.1", port)),
                )
                .await
            {
                s
            } else {
                return StatusReport {
                    bridge_listening: false,
                    signed_in: false,
                    viewer: None,
                    extension_version: None,
                    latency_ms: None,
                    error: Some(format!(
                        "未检测到 Chrome 桥接监听端口 127.0.0.1:{port}，请确认已在 Chrome 加载扩展并保持 Chrome 运行"
                    )),
                };
            }
        }
    };

    let (mut reader, mut writer) = stream.into_split();
    let req = json!({ "id": 1, "op": "ping" });
    if let Err(err) = write_frame(&mut writer, &serde_json::to_vec(&req).unwrap_or_default()).await
    {
        return StatusReport {
            bridge_listening: true,
            signed_in: false,
            viewer: None,
            extension_version: None,
            latency_ms: None,
            error: Some(format!("发送探测请求失败: {err:#}")),
        };
    }

    match tokio::time::timeout(Duration::from_secs(5), read_frame(&mut reader)).await {
        Ok(Ok(Some(bytes))) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(val) if val.get("ok").and_then(Value::as_bool) == Some(true) => {
                let res = val.get("result").cloned().unwrap_or(Value::Null);
                let signed_in = res.get("signed_in").and_then(Value::as_bool).unwrap_or(false);
                let viewer = res
                    .get("viewer")
                    .and_then(|v| serde_json::from_value::<Viewer>(v.clone()).ok())
                    .filter(|v| !v.handle.is_empty() || !v.id.is_empty());
                let extension_version = res
                    .get("extension_version")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let version_warning = match extension_version.as_deref() {
                    Some(v) if v == EXPECTED_EXTENSION_VERSION => None,
                    Some(v) => Some(format!(
                        "Chrome 内存中扩展版本为 v{v}，预期 v{EXPECTED_EXTENSION_VERSION}，请在 chrome://extensions 刷新 TermX 或重启 Chrome"
                    )),
                    None => Some(format!(
                        "Chrome 内存中仍运行着旧版扩展进程，尚未加载最新 v{EXPECTED_EXTENSION_VERSION}，请在 chrome://extensions 点击 TermX 刷新图标或按 Cmd+Q 重启一次 Chrome"
                    )),
                };
                StatusReport {
                    bridge_listening: true,
                    signed_in,
                    viewer,
                    extension_version,
                    latency_ms: Some(started.elapsed().as_millis() as u64),
                    error: version_warning,
                }
            }
            Ok(val) => StatusReport {
                bridge_listening: true,
                signed_in: false,
                viewer: None,
                extension_version: None,
                latency_ms: Some(started.elapsed().as_millis() as u64),
                error: val
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| Some("Bridge returned an error".to_owned())),
            },
            Err(err) => StatusReport {
                bridge_listening: true,
                signed_in: false,
                viewer: None,
                extension_version: None,
                latency_ms: None,
                error: Some(format!("Invalid bridge response JSON: {err}")),
            },
        },
        _ => StatusReport {
            bridge_listening: true,
            signed_in: false,
            viewer: None,
            extension_version: None,
            latency_ms: None,
            error: Some("等待 Chrome 扩展响应超时".to_owned()),
        },
    }
}

async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Option<Vec<u8>>> {
    let mut len_buf = [0_u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err.into()),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    ensure!(
        len <= MAX_FRAME_BYTES,
        "Bridge frame length {len} exceeds maximum {MAX_FRAME_BYTES}"
    );
    let mut payload = vec![0_u8; len];
    reader.read_exact(&mut payload).await?;
    Ok(Some(payload))
}

async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, payload: &[u8]) -> Result<()> {
    ensure!(
        payload.len() <= MAX_FRAME_BYTES,
        "Outgoing frame length {} exceeds maximum {MAX_FRAME_BYTES}",
        payload.len()
    );
    let len = u32::try_from(payload.len())?.to_le_bytes();
    writer.write_all(&len).await?;
    writer.write_all(payload).await?;
    writer.flush().await?;
    Ok(())
}

/// Runs when Chrome launches `tx chrome-extension://<ID>/` over Native Messaging stdio.
/// Multiplexes multiple local TCP clients (`tx` TUI + `tx extension status`) without dropping any!
pub async fn run_native_host() -> Result<()> {
    let port = bridge_port();
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .with_context(|| format!("Could not bind TermX bridge on 127.0.0.1:{port}"))?;

    let clients: Arc<Mutex<HashMap<u64, mpsc::Sender<Vec<u8>>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let (to_chrome_tx, mut to_chrome_rx) = mpsc::channel::<Vec<u8>>(128);

    // Task 1: Forward outgoing frames to Chrome stdout
    let stdout_task = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(frame) = to_chrome_rx.recv().await {
            if write_frame(&mut stdout, &frame).await.is_err() {
                break;
            }
        }
    });

    // Task 1b: Periodic 25s lightweight heartbeat over Native Messaging pipe
    // so Chrome's MV3 Service Worker idle timer never expires when all browser windows are closed.
    let keepalive_sender = to_chrome_tx.clone();
    let keepalive_task = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(25));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick.tick().await;
        let payload = br#"{"id":"0:0","op":"keepalive"}"#.to_vec();
        loop {
            tick.tick().await;
            if keepalive_sender.send(payload.clone()).await.is_err() {
                break;
            }
        }
    });

    // Task 2: Accept local TCP clients (`tx` TUI or status check)
    let clients_accept = Arc::clone(&clients);
    let accept_task = tokio::spawn(async move {
        let mut next_client_id = 1_u64;
        while let Ok((stream, _)) = listener.accept().await {
            let _ = stream.set_nodelay(true);
            let client_id = next_client_id;
            next_client_id = next_client_id.wrapping_add(1);

            let (mut tcp_read, mut tcp_write) = stream.into_split();
            let (client_tx, mut client_rx) = mpsc::channel::<Vec<u8>>(64);
            clients_accept.lock().await.insert(client_id, client_tx);

            let clients_cleanup = Arc::clone(&clients_accept);
            let chrome_sender = to_chrome_tx.clone();

            tokio::spawn(async move {
                while let Some(frame) = client_rx.recv().await {
                    if write_frame(&mut tcp_write, &frame).await.is_err() {
                        break;
                    }
                }
            });

            tokio::spawn(async move {
                while let Ok(Some(raw)) = read_frame(&mut tcp_read).await {
                    if let Ok(mut json_val) = serde_json::from_slice::<Value>(&raw)
                        && let Some(obj) = json_val.as_object_mut()
                    {
                        let orig_id = obj.get("id").cloned().unwrap_or(Value::Null);
                        let namespaced = format!(
                            "{client_id}:{}",
                            serde_json::to_string(&orig_id).unwrap_or_else(|_| "0".to_owned())
                        );
                        obj.insert("id".to_owned(), Value::String(namespaced));
                        if let Ok(encoded) = serde_json::to_vec(&json_val)
                            && chrome_sender.send(encoded).await.is_err()
                        {
                            break;
                        }
                    }
                }
                clients_cleanup.lock().await.remove(&client_id);
            });
        }
    });

    // Main loop: Read responses from Chrome stdin and route back to the originating TCP client
    let mut stdin = tokio::io::stdin();
    while let Ok(Some(raw)) = read_frame(&mut stdin).await {
        if let Ok(mut json_val) = serde_json::from_slice::<Value>(&raw)
            && let Some(obj) = json_val.as_object_mut()
            && let Some(id_str) = obj.get("id").and_then(Value::as_str).map(str::to_owned)
            && let Some((cid_str, orig_json)) = id_str.split_once(':')
            && let Ok(client_id) = cid_str.parse::<u64>()
        {
            if client_id == 0 {
                continue;
            }
            let restored_id = serde_json::from_str::<Value>(orig_json).unwrap_or(Value::Null);
            obj.insert("id".to_owned(), restored_id);
            if let Ok(encoded) = serde_json::to_vec(&json_val)
                && let Some(sender) = clients.lock().await.get(&client_id).cloned()
            {
                let _ = sender.send(encoded).await;
            }
        }
    }

    keepalive_task.abort();
    accept_task.abort();
    stdout_task.abort();
    Ok(())
}

// --- Async Multiplexed TUI Bridge Worker ---

#[derive(Clone)]
struct RpcConnection {
    writer: mpsc::Sender<Vec<u8>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>,
    next_id: Arc<AtomicU64>,
}

impl RpcConnection {
    async fn connect(port: u16, disconnect_tx: mpsc::Sender<()>) -> Result<Self> {
        let stream = tokio::time::timeout(
            Duration::from_millis(1200),
            TcpStream::connect(("127.0.0.1", port)),
        )
        .await
        .context("Bridge connect timeout")??;
        let _ = stream.set_nodelay(true);
        let (mut reader, mut tcp_writer) = stream.into_split();
        let (write_tx, mut write_rx) = mpsc::channel::<Vec<u8>>(64);
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        tokio::spawn(async move {
            while let Some(frame) = write_rx.recv().await {
                if write_frame(&mut tcp_writer, &frame).await.is_err() {
                    break;
                }
            }
        });

        let pending_reader = Arc::clone(&pending);
        tokio::spawn(async move {
            while let Ok(Some(raw)) = read_frame(&mut reader).await {
                if let Ok(val) = serde_json::from_slice::<Value>(&raw)
                    && let Some(id) = val.get("id").and_then(Value::as_u64)
                    && let Some(tx) = pending_reader.lock().await.remove(&id)
                {
                    if val.get("ok").and_then(Value::as_bool) == Some(true) {
                        let _ = tx.send(Ok(val.get("result").cloned().unwrap_or(Value::Null)));
                    } else {
                        let err = val
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Bridge RPC error")
                            .to_owned();
                        let _ = tx.send(Err(anyhow!("{err}")));
                    }
                }
            }
            let mut map = pending_reader.lock().await;
            for (_, tx) in map.drain() {
                let _ = tx.send(Err(anyhow!("Chrome bridge connection closed")));
            }
            let _ = disconnect_tx.send(()).await;
        });

        Ok(Self {
            writer: write_tx,
            pending,
            next_id: Arc::new(AtomicU64::new(1)),
        })
    }

    async fn call(&self, mut payload: Value) -> Result<oneshot::Receiver<Result<Value>>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("id".to_owned(), json!(id));
        }
        let bytes = serde_json::to_vec(&payload)?;
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        if self.writer.send(bytes).await.is_err() {
            self.pending.lock().await.remove(&id);
            bail!("Bridge socket disconnected");
        }
        Ok(rx)
    }

    async fn call_wait(&self, payload: Value, timeout: Duration) -> Result<Value> {
        let rx = self.call(payload).await?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => bail!("Chrome bridge connection closed"),
            Err(_) => bail!("请求 Chrome 桥接超时"),
        }
    }
}

pub struct WorkerHandle {
    pub commands: mpsc::Sender<BridgeCommand>,
    pub events: mpsc::Receiver<WorkerEvent>,
}

#[must_use]
pub fn spawn_worker() -> WorkerHandle {
    let (cmd_tx, cmd_rx) = mpsc::channel::<BridgeCommand>(128);
    let (evt_tx, evt_rx) = mpsc::channel::<WorkerEvent>(256);
    tokio::spawn(worker_loop(cmd_rx, evt_tx));
    WorkerHandle {
        commands: cmd_tx,
        events: evt_rx,
    }
}

#[allow(clippy::too_many_lines)]
async fn worker_loop(
    mut commands: mpsc::Receiver<BridgeCommand>,
    events: mpsc::Sender<WorkerEvent>,
) {
    let data_dir = match app_data_dir() {
        Ok(dir) => dir,
        Err(err) => {
            let _ = events.send(WorkerEvent::Error(format!("{err:#}"))).await;
            return;
        }
    };
    let _ = std::fs::create_dir_all(&data_dir);
    let media_dir = data_dir.join("media");
    let _ = media_cache::prepare_sync(&media_dir);

    let store = match Store::open(&data_dir.join("cache.sqlite3")).await {
        Ok(s) => Some(Arc::new(s)),
        Err(err) => {
            let _ = events
                .send(WorkerEvent::Error(format!("SQLite cache warning: {err:#}")))
                .await;
            None
        }
    };

    // Instant 0ms local cache bootstrap before touching network/bridge
    if let Some(store_ref) = &store {
        let mut cached_feeds = Vec::new();
        let mut media_paths = Vec::new();
        let mut seen_urls = HashSet::new();
        for kind in [
            FeedKind::ForYou,
            FeedKind::Following,
            FeedKind::Bookmarks,
            FeedKind::Likes,
            FeedKind::LikedMe,
            FeedKind::Mentions,
        ] {
            if let Ok(tweets) = store_ref.load_feed(&kind.storage_key(), 80).await
                && !tweets.is_empty()
            {
                collect_cached_media(&media_dir, &tweets, &mut seen_urls, &mut media_paths);
                cached_feeds.push((kind, tweets));
            }
        }
        let drafts = store_ref.load_all_drafts().await.unwrap_or_default();
        if !cached_feeds.is_empty() || !drafts.is_empty() {
            let _ = events
                .send(WorkerEvent::CachedBootstrap {
                    feeds: cached_feeds,
                    media_paths,
                    drafts,
                })
                .await;
        }
    }

    let port = bridge_port();
    let (disc_tx, mut disc_rx) = mpsc::channel::<()>(8);
    let mut conn: Option<RpcConnection> = None;
    let mut initial_synced = false;
    let media_sem = Arc::new(tokio::sync::Semaphore::new(3));
    let mut in_flight_media: HashSet<String> = HashSet::new();
    let (media_done_tx, mut media_done_rx) = mpsc::channel::<String>(64);

    let translate_sem = Arc::new(tokio::sync::Semaphore::new(2));
    let mut in_flight_tr: HashSet<String> = HashSet::new();
    let mut failed_tr: HashSet<String> = HashSet::new();
    let (tr_done_tx, mut tr_done_rx) = mpsc::channel::<(String, bool)>(64);
    let mut last_wake_attempt: Option<Instant> = None;

    // Attempt immediate initial connect (auto-waking windowless macOS Chrome if running in Dock)
    if let Ok(mut c) = RpcConnection::connect(port, disc_tx.clone()).await {
        probe_and_report(&mut c, &events).await;
        conn = Some(c);
    } else {
        last_wake_attempt = Some(Instant::now());
        if maybe_wake_windowless_chrome_profile().await
            && let Ok(mut c) = RpcConnection::connect(port, disc_tx.clone()).await
        {
            probe_and_report(&mut c, &events).await;
            conn = Some(c);
        } else {
            let _ = events
                .send(WorkerEvent::BridgeStatus {
                    connected: false,
                    signed_in: false,
                    viewer: None,
                    latency_ms: None,
                    message: Some("离线缓存模式 · 打开 Chrome 并加载插件即自动连接".to_owned()),
                })
                .await;
        }
    }

    let mut reconnect_tick = tokio::time::interval(Duration::from_secs(3));
    reconnect_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        if conn.is_some()
            && !initial_synced
            && let Some(c) = conn.as_mut()
        {
            initial_synced = true;
            spawn_feed_rpc(
                c,
                FeedKind::ForYou,
                None,
                false,
                store.clone(),
                media_dir.clone(),
                events.clone(),
            )
            .await;
        }

        tokio::select! {
            Some(done_url) = media_done_rx.recv() => {
                in_flight_media.remove(&done_url);
            }
            Some((done_tid, ok)) = tr_done_rx.recv() => {
                in_flight_tr.remove(&done_tid);
                if !ok {
                    failed_tr.insert(done_tid);
                }
            }
            Some(()) = disc_rx.recv() => {
                conn = None;
                let _ = events.send(WorkerEvent::BridgeStatus {
                    connected: false,
                    signed_in: false,
                    viewer: None,
                    latency_ms: None,
                    message: Some("Chrome 桥接已断开，正在等待重连…".to_owned()),
                }).await;
            }
            _ = reconnect_tick.tick(), if conn.is_none() => {
                if let Ok(mut c) = RpcConnection::connect(port, disc_tx.clone()).await {
                    probe_and_report(&mut c, &events).await;
                    conn = Some(c);
                } else if last_wake_attempt.is_none_or(|t| t.elapsed() >= Duration::from_secs(12)) {
                    last_wake_attempt = Some(Instant::now());
                    if maybe_wake_windowless_chrome_profile().await
                        && let Ok(mut c) = RpcConnection::connect(port, disc_tx.clone()).await
                    {
                        probe_and_report(&mut c, &events).await;
                        conn = Some(c);
                    }
                }
            }
            maybe_cmd = commands.recv() => {
                let Some(cmd) = maybe_cmd else { break; };
                match cmd {
                    BridgeCommand::SaveDraft { key, text } => {
                        if let Some(s) = &store {
                            let s = Arc::clone(s);
                            tokio::spawn(async move {
                                let _ = s.save_draft(&key, &text).await;
                            });
                        }
                    }
                    BridgeCommand::SearchLocal { query, request_id } => {
                        if let Some(s) = &store {
                            let s = Arc::clone(s);
                            let ev = events.clone();
                            let md = media_dir.clone();
                            tokio::spawn(async move {
                                match s.search_regex(&query, 100).await {
                                    Ok(tweets) => {
                                        let mut seen = HashSet::new();
                                        let mut ready = Vec::new();
                                        collect_cached_media(&md, &tweets, &mut seen, &mut ready);
                                        for (url, path) in ready {
                                            let _ = ev.send(WorkerEvent::MediaReady { url, path }).await;
                                        }
                                        let _ = ev.send(WorkerEvent::LocalSearchResults {
                                            query,
                                            request_id,
                                            tweets,
                                        }).await;
                                    }
                                    Err(err) => {
                                        let _ = ev.send(WorkerEvent::Error(format!("正则语法错误: {err}"))).await;
                                    }
                                }
                            });
                        }
                    }
                    BridgeCommand::FetchMedia { url } => {
                        if let Some(existing) = media_cache::lookup_existing(&media_dir, &url) {
                            let _ = events.send(WorkerEvent::MediaReady { url, path: existing }).await;
                            continue;
                        }
                        if in_flight_media.contains(&url) {
                            continue;
                        }
                        let Some(c) = conn.as_mut() else { continue; };
                        if let Ok(rx) = c.call(json!({ "op": "fetch_media", "url": url })).await {
                            in_flight_media.insert(url.clone());
                            let sem = Arc::clone(&media_sem);
                            let ev = events.clone();
                            let md = media_dir.clone();
                            let done_tx = media_done_tx.clone();
                            tokio::spawn(async move {
                                let _permit = sem.acquire_owned().await;
                                match tokio::time::timeout(RPC_TIMEOUT, rx).await {
                                    Ok(Ok(Ok(val))) => {
                                        let mime = val.get("mime").and_then(Value::as_str).unwrap_or("image/jpeg").to_owned();
                                        let b64 = val.get("base64").and_then(Value::as_str).unwrap_or("");
                                        match base64::engine::general_purpose::STANDARD.decode(b64) {
                                            Ok(bytes) if !bytes.is_empty() => {
                                                match media_cache::store_bytes(md, url.clone(), mime, bytes).await {
                                                    Ok(path) => {
                                                        let _ = ev.send(WorkerEvent::MediaReady { url: url.clone(), path }).await;
                                                    }
                                                    Err(err) => {
                                                        let _ = ev.send(WorkerEvent::MediaFailed { url: url.clone(), error: err.to_string() }).await;
                                                    }
                                                }
                                            }
                                            _ => {
                                                let _ = ev.send(WorkerEvent::MediaFailed { url: url.clone(), error: "Invalid image payload".to_owned() }).await;
                                            }
                                        }
                                    }
                                    Ok(Ok(Err(err))) => {
                                        let _ = ev.send(WorkerEvent::MediaFailed { url: url.clone(), error: err.to_string() }).await;
                                    }
                                    _ => {
                                        let _ = ev.send(WorkerEvent::MediaFailed { url: url.clone(), error: "Media download timed out".to_owned() }).await;
                                    }
                                }
                                let _ = done_tx.send(url).await;
                            });
                        }
                    }
                    BridgeCommand::TranslateTweet { tweet_id, text } => {
                        if in_flight_tr.contains(&tweet_id) || failed_tr.contains(&tweet_id) {
                            continue;
                        }
                        let Some(c) = conn.as_mut() else { continue; };
                        if let Ok(rx) = c.call(json!({
                            "op": "translate",
                            "tweet_id": tweet_id,
                            "text": text,
                            "target_lang": "zh-cn",
                        })).await {
                            in_flight_tr.insert(tweet_id.clone());
                            let sem = Arc::clone(&translate_sem);
                            let ev = events.clone();
                            let st = store.clone();
                            let done_tx = tr_done_tx.clone();
                            tokio::spawn(async move {
                                let _permit = sem.acquire_owned().await;
                                let mut succeeded = false;
                                if let Ok(Ok(Ok(val))) = tokio::time::timeout(Duration::from_secs(15), rx).await
                                    && let Some(tr) = val.get("translation").and_then(Value::as_str)
                                    && !tr.trim().is_empty()
                                {
                                    let clean_tr = tr.trim().to_owned();
                                    let source = val.get("source").and_then(Value::as_str).unwrap_or("Grok").to_owned();
                                    if let Some(s) = st {
                                        let _ = s.save_translation(&tweet_id, &clean_tr, &source).await;
                                    }
                                    let _ = ev.send(WorkerEvent::TweetTranslated {
                                        tweet_id: tweet_id.clone(),
                                        translation: clean_tr,
                                        source,
                                    }).await;
                                    succeeded = true;
                                }
                                let _ = done_tx.send((tweet_id, succeeded)).await;
                            });
                        }
                    }
                    BridgeCommand::Ping => {
                        if conn.is_none()
                            && let Ok(c) = RpcConnection::connect(port, disc_tx.clone()).await
                        {
                            conn = Some(c);
                        }
                        if let Some(c) = conn.as_mut() {
                            probe_and_report(c, &events).await;
                        } else {
                            let _ = events.send(WorkerEvent::Error("尚未连接到 Chrome 桥接，请运行 `tx extension install` 并在 Chrome 加载插件".to_owned())).await;
                        }
                    }
                    BridgeCommand::LoadFeed {
                        feed,
                        cursor,
                        append,
                        skip_cache,
                    } => {
                        // Serve local cache first only on initial cold open (never on explicit user refresh!)
                        if !skip_cache
                            && !append
                            && cursor.is_none()
                            && let Some(s) = &store
                            && let Ok(cached) = s.load_feed(&feed.storage_key(), 60).await
                            && !cached.is_empty()
                        {
                            let mut seen = HashSet::new();
                            let mut ready = Vec::new();
                            collect_cached_media(&media_dir, &cached, &mut seen, &mut ready);
                            for (url, path) in ready {
                                let _ = events.send(WorkerEvent::MediaReady { url, path }).await;
                            }
                            let _ = events.send(WorkerEvent::FeedLoaded {
                                feed: feed.clone(),
                                tweets: cached,
                                bottom_cursor: None,
                                profile: None,
                                append: false,
                            }).await;
                        }
                        if let Some(c) = conn.as_mut() {
                            spawn_feed_rpc(c, feed, cursor, append, store.clone(), media_dir.clone(), events.clone()).await;
                        } else if append {
                            let _ = events.send(WorkerEvent::Error("当前处于离线状态，无法加载更多推文".to_owned())).await;
                        } else if skip_cache {
                            let _ = events.send(WorkerEvent::Error("当前未连接 Chrome 桥接，无法在线刷新最新推文".to_owned())).await;
                        }
                    }
                    BridgeCommand::LoadThread { focal_id, cursor, append } => {
                        let Some(c) = conn.as_mut() else {
                            let _ = events.send(WorkerEvent::Error("当前处于离线状态，无法加载在线评论串".to_owned())).await;
                            continue;
                        };
                        if let Ok(rx) = c.call(json!({
                            "op": "thread",
                            "tweet_id": focal_id,
                            "cursor": cursor,
                        })).await {
                            let ev = events.clone();
                            let st = store.clone();
                            let md = media_dir.clone();
                            tokio::spawn(async move {
                                match tokio::time::timeout(RPC_TIMEOUT, rx).await {
                                    Ok(Ok(Ok(val))) => {
                                        let mut tweets: Vec<Tweet> = val.get("tweets")
                                            .and_then(|v| serde_json::from_value(v.clone()).ok())
                                            .unwrap_or_default();
                                        let bottom_cursor = val.get("bottom_cursor").and_then(Value::as_str).map(str::to_owned);
                                        if let Some(s) = st {
                                            let _ = s.upsert_tweets(&tweets).await;
                                            s.hydrate_translations(&mut tweets).await;
                                        }
                                        let mut seen = HashSet::new();
                                        let mut ready = Vec::new();
                                        collect_cached_media(&md, &tweets, &mut seen, &mut ready);
                                        for (url, path) in ready {
                                            let _ = ev.send(WorkerEvent::MediaReady { url, path }).await;
                                        }
                                        let _ = ev.send(WorkerEvent::ThreadLoaded {
                                            focal_id,
                                            tweets,
                                            bottom_cursor,
                                            append,
                                        }).await;
                                    }
                                    Ok(Ok(Err(err))) => {
                                        let _ = ev.send(WorkerEvent::Error(format!("加载评论失败: {err}"))).await;
                                    }
                                    _ => {
                                        let _ = ev.send(WorkerEvent::Error("加载评论超时".to_owned())).await;
                                    }
                                }
                            });
                        }
                    }
                    BridgeCommand::HydrateTweet { tweet_id } => {
                        let Some(c) = conn.as_mut() else {
                            let _ = events.send(WorkerEvent::Error("当前处于离线状态，无法拉取长推文全文".to_owned())).await;
                            continue;
                        };
                        if let Ok(rx) = c.call(json!({
                            "op": "thread",
                            "tweet_id": tweet_id,
                        })).await {
                            let ev = events.clone();
                            let st = store.clone();
                            let md = media_dir.clone();
                            tokio::spawn(async move {
                                match tokio::time::timeout(RPC_TIMEOUT, rx).await {
                                    Ok(Ok(Ok(val))) => {
                                        let mut tweets: Vec<Tweet> = val.get("tweets")
                                            .and_then(|v| serde_json::from_value(v.clone()).ok())
                                            .unwrap_or_default();
                                        if let Some(s) = st {
                                            let _ = s.upsert_tweets(&tweets).await;
                                            s.hydrate_translations(&mut tweets).await;
                                        }
                                        let mut seen = HashSet::new();
                                        let mut ready = Vec::new();
                                        collect_cached_media(&md, &tweets, &mut seen, &mut ready);
                                        for (url, path) in ready {
                                            let _ = ev.send(WorkerEvent::MediaReady { url, path }).await;
                                        }
                                        let _ = ev.send(WorkerEvent::TweetHydrated {
                                            focal_id: tweet_id,
                                            tweets,
                                        }).await;
                                    }
                                    Ok(Ok(Err(err))) => {
                                        let _ = ev.send(WorkerEvent::Error(format!("展开长文失败: {err}"))).await;
                                    }
                                    _ => {
                                        let _ = ev.send(WorkerEvent::Error("展开长文请求超时".to_owned())).await;
                                    }
                                }
                            });
                        }
                    }
                    BridgeCommand::ToggleLike { tweet_id, like } => {
                        let Some(c) = conn.as_mut() else {
                            let _ = events.send(WorkerEvent::LikeFailed {
                                tweet_id,
                                revert_to: !like,
                                error: "未连接 Chrome 桥接，无法点赞".to_owned(),
                            }).await;
                            continue;
                        };
                        let op = if like { "like" } else { "unlike" };
                        if let Ok(rx) = c.call(json!({ "op": op, "tweet_id": tweet_id })).await {
                            let ev = events.clone();
                            let st = store.clone();
                            tokio::spawn(async move {
                                match tokio::time::timeout(RPC_TIMEOUT, rx).await {
                                    Ok(Ok(Ok(_))) => {
                                        if let Some(s) = st {
                                            let _ = s.set_liked(&tweet_id, like).await;
                                        }
                                        let _ = ev.send(WorkerEvent::LikeConfirmed { tweet_id, favorited: like }).await;
                                    }
                                    Ok(Ok(Err(err))) => {
                                        let _ = ev.send(WorkerEvent::LikeFailed { tweet_id, revert_to: !like, error: err.to_string() }).await;
                                    }
                                    _ => {
                                        let _ = ev.send(WorkerEvent::LikeFailed { tweet_id, revert_to: !like, error: "点赞请求超时".to_owned() }).await;
                                    }
                                }
                            });
                        }
                    }
                    BridgeCommand::ToggleBookmark { tweet, bookmark } => {
                        let tweet_id = tweet.id.clone();
                        if let Some(s) = &store {
                            let _ = s.set_bookmarked(&tweet, bookmark).await;
                        }
                        let Some(c) = conn.as_mut() else {
                            let _ = events.send(WorkerEvent::Error("已保存至本地书签库；当前未连接 Chrome 桥接，未同步至云端".to_owned())).await;
                            continue;
                        };
                        let op = if bookmark { "bookmark" } else { "unbookmark" };
                        if let Ok(rx) = c.call(json!({ "op": op, "tweet_id": tweet_id })).await {
                            let ev = events.clone();
                            tokio::spawn(async move {
                                match tokio::time::timeout(RPC_TIMEOUT, rx).await {
                                    Ok(Ok(Ok(_))) => {
                                        let _ = ev.send(WorkerEvent::BookmarkConfirmed { tweet_id, bookmarked: bookmark }).await;
                                    }
                                    Ok(Ok(Err(err))) => {
                                        let _ = ev.send(WorkerEvent::BookmarkFailed { tweet_id, revert_to: !bookmark, error: err.to_string() }).await;
                                    }
                                    _ => {
                                        let _ = ev.send(WorkerEvent::BookmarkFailed { tweet_id, revert_to: !bookmark, error: "书签请求超时".to_owned() }).await;
                                    }
                                }
                            });
                        }
                    }
                    BridgeCommand::ToggleRetweet { tweet_id, retweet } => {
                        let Some(c) = conn.as_mut() else {
                            let _ = events.send(WorkerEvent::RetweetFailed {
                                tweet_id,
                                revert_to: !retweet,
                                error: "未连接 Chrome 桥接，无法转推".to_owned(),
                            }).await;
                            continue;
                        };
                        let op = if retweet { "retweet" } else { "unretweet" };
                        if let Ok(rx) = c.call(json!({ "op": op, "tweet_id": tweet_id })).await {
                            let ev = events.clone();
                            let st = store.clone();
                            tokio::spawn(async move {
                                match tokio::time::timeout(RPC_TIMEOUT, rx).await {
                                    Ok(Ok(Ok(_))) => {
                                        if let Some(s) = st {
                                            let _ = s.set_retweeted(&tweet_id, retweet).await;
                                        }
                                        let _ = ev.send(WorkerEvent::RetweetConfirmed { tweet_id, retweeted: retweet }).await;
                                    }
                                    Ok(Ok(Err(err))) => {
                                        let _ = ev.send(WorkerEvent::RetweetFailed { tweet_id, revert_to: !retweet, error: err.to_string() }).await;
                                    }
                                    _ => {
                                        let _ = ev.send(WorkerEvent::RetweetFailed { tweet_id, revert_to: !retweet, error: "转推请求超时".to_owned() }).await;
                                    }
                                }
                            });
                        }
                    }
                    BridgeCommand::PostTweet {
                        text,
                        reply_to_id,
                        quote_url,
                        attachments,
                    } => {
                        if conn.is_none() {
                            if let Ok(mut fresh) = RpcConnection::connect(port, disc_tx.clone()).await {
                                probe_and_report(&mut fresh, &events).await;
                                conn = Some(fresh);
                            } else {
                                tokio::time::sleep(Duration::from_millis(1600)).await;
                                if let Ok(mut fresh) = RpcConnection::connect(port, disc_tx.clone()).await {
                                    probe_and_report(&mut fresh, &events).await;
                                    conn = Some(fresh);
                                }
                            }
                        }
                        let Some(c) = conn.as_ref() else {
                            let _ = events.send(WorkerEvent::PostFailed {
                                error: "未连接 Chrome 桥接，草稿与图片已保留，连接后可重试发送".to_owned(),
                            }).await;
                            continue;
                        };
                        let mut raw_attachments: Vec<(String, Vec<u8>)> =
                            Vec::with_capacity(attachments.len());
                        let mut temp_paths = Vec::new();
                        let mut read_err = None;
                        for att in &attachments {
                            match tokio::fs::read(&att.path).await {
                                Ok(bytes) if !bytes.is_empty() => {
                                    raw_attachments.push((att.mime.clone(), bytes));
                                    if att.is_temp {
                                        temp_paths.push(att.path.clone());
                                    }
                                }
                                Ok(_) => {
                                    read_err = Some(format!("待发图片文件为空: {}", att.label));
                                    break;
                                }
                                Err(err) => {
                                    read_err = Some(format!("读取待发图片失败 {}: {err}", att.label));
                                    break;
                                }
                            }
                        }
                        if let Some(err_msg) = read_err {
                            let _ = events.send(WorkerEvent::PostFailed { error: err_msg }).await;
                            continue;
                        }

                        let rpc = c.clone();
                        let ev = events.clone();
                        let st = store.clone();
                        tokio::spawn(async move {
                            static UPLOAD_SEQ: AtomicU64 = AtomicU64::new(1);
                            let mut media_ids = Vec::with_capacity(raw_attachments.len());

                            for (mime, bytes) in raw_attachments {
                                let seq = UPLOAD_SEQ.fetch_add(1, Ordering::Relaxed);
                                let upload_id = format!("up-{}-{seq}", std::process::id());
                                for chunk in bytes.chunks(UPLOAD_CHUNK_RAW_BYTES) {
                                    let b64 = base64::engine::general_purpose::STANDARD.encode(chunk);
                                    if let Err(err) = rpc
                                        .call_wait(
                                            json!({
                                                "op": "stage_media_chunk",
                                                "upload_id": upload_id,
                                                "base64": b64,
                                            }),
                                            Duration::from_secs(20),
                                        )
                                        .await
                                    {
                                        let _ = rpc
                                            .call(json!({
                                                "op": "discard_staged_media",
                                                "upload_id": upload_id,
                                            }))
                                            .await;
                                        let _ = ev
                                            .send(WorkerEvent::PostFailed {
                                                error: format!("分片传输图片失败: {err}"),
                                            })
                                            .await;
                                        return;
                                    }
                                }

                                match rpc
                                    .call_wait(
                                        json!({
                                            "op": "commit_staged_media",
                                            "upload_id": upload_id,
                                            "mime": mime,
                                        }),
                                        Duration::from_secs(60),
                                    )
                                    .await
                                {
                                    Ok(res) => {
                                        if let Some(mid) =
                                            res.get("media_id").and_then(Value::as_str)
                                            && !mid.is_empty()
                                        {
                                            media_ids.push(mid.to_owned());
                                        } else {
                                            let _ = ev
                                                .send(WorkerEvent::PostFailed {
                                                    error: "上传图片未返回有效 media_id".to_owned(),
                                                })
                                                .await;
                                            return;
                                        }
                                    }
                                    Err(err) => {
                                        let _ = ev
                                            .send(WorkerEvent::PostFailed {
                                                error: err.to_string(),
                                            })
                                            .await;
                                        return;
                                    }
                                }
                            }

                            match rpc
                                .call_wait(
                                    json!({
                                        "op": "post_tweet",
                                        "text": text,
                                        "reply_to_id": reply_to_id,
                                        "quote_url": quote_url,
                                        "media_ids": media_ids,
                                    }),
                                    Duration::from_secs(45),
                                )
                                .await
                            {
                                Ok(val) => {
                                    for tp in temp_paths {
                                        let _ = tokio::fs::remove_file(tp).await;
                                    }
                                    let created = val
                                        .get("tweet")
                                        .and_then(|v| serde_json::from_value::<Tweet>(v.clone()).ok());
                                    if let (Some(s), Some(tw)) = (&st, &created) {
                                        let _ = s.upsert_tweets(std::slice::from_ref(tw)).await;
                                    }
                                    let _ = ev
                                        .send(WorkerEvent::TweetPosted {
                                            tweet: created,
                                            reply_to_id,
                                        })
                                        .await;
                                }
                                Err(err) => {
                                    let _ = ev
                                        .send(WorkerEvent::PostFailed {
                                            error: err.to_string(),
                                        })
                                        .await;
                                }
                            }
                        });
                    }
                }
            }
        }
    }
}

async fn probe_and_report(conn: &mut RpcConnection, events: &mpsc::Sender<WorkerEvent>) {
    let started = Instant::now();
    if let Ok(rx) = conn.call(json!({ "op": "me" })).await {
        match tokio::time::timeout(Duration::from_secs(8), rx).await {
            Ok(Ok(Ok(val))) => {
                let signed_in = val.get("signed_in").and_then(Value::as_bool).unwrap_or(false);
                let viewer = val
                    .get("viewer")
                    .and_then(|v| serde_json::from_value::<Viewer>(v.clone()).ok())
                    .filter(|v| !v.handle.is_empty() || !v.id.is_empty());
                let ext_ver = val.get("extension_version").and_then(Value::as_str);
                let msg = if !signed_in {
                    Some("请在 Chrome 中登录 https://x.com".to_owned())
                } else if ext_ver.is_none() {
                    Some(format!(
                        "Chrome 内存中仍是旧版扩展，请在 chrome://extensions 刷新 TermX 或按 Cmd+Q 重启一次 Chrome 以启用 v{EXPECTED_EXTENSION_VERSION}"
                    ))
                } else if ext_ver != Some(EXPECTED_EXTENSION_VERSION) {
                    if let Ok(rx) = conn.call(json!({ "op": "reload_extension" })).await
                        && let Ok(Ok(Ok(r))) = tokio::time::timeout(Duration::from_secs(2), rx).await
                        && r.get("deferred_windowless").and_then(Value::as_bool) == Some(true)
                    {
                        None
                    } else {
                        Some(format!(
                            "正在自动热重载 Chrome 扩展至 v{EXPECTED_EXTENSION_VERSION}…"
                        ))
                    }
                } else {
                    None
                };
                let _ = events
                    .send(WorkerEvent::BridgeStatus {
                        connected: true,
                        signed_in,
                        viewer,
                        latency_ms: Some(started.elapsed().as_millis() as u64),
                        message: msg,
                    })
                    .await;
            }
            Ok(Ok(Err(err))) => {
                let _ = events
                    .send(WorkerEvent::BridgeStatus {
                        connected: true,
                        signed_in: false,
                        viewer: None,
                        latency_ms: None,
                        message: Some(err.to_string()),
                    })
                    .await;
            }
            _ => {}
        }
    }
}

async fn spawn_feed_rpc(
    conn: &mut RpcConnection,
    feed: FeedKind,
    cursor: Option<String>,
    append: bool,
    store: Option<Arc<Store>>,
    media_dir: PathBuf,
    events: mpsc::Sender<WorkerEvent>,
) {
    let payload = match &feed {
        FeedKind::ForYou => json!({ "op": "feed", "kind": "for_you", "cursor": cursor }),
        FeedKind::Following => json!({ "op": "feed", "kind": "following", "cursor": cursor }),
        FeedKind::Bookmarks => json!({ "op": "feed", "kind": "bookmarks", "cursor": cursor }),
        FeedKind::Likes => json!({ "op": "feed", "kind": "likes", "cursor": cursor }),
        FeedKind::LikedMe => json!({ "op": "feed", "kind": "liked_me", "cursor": cursor }),
        FeedKind::Mentions => json!({ "op": "feed", "kind": "mentions", "cursor": cursor }),
        FeedKind::Search(q) => json!({ "op": "search", "query": q, "cursor": cursor }),
        FeedKind::User(h) => json!({ "op": "user_tweets", "handle": h, "cursor": cursor }),
    };

    let Ok(rx) = conn.call(payload).await else {
        return;
    };

    tokio::spawn(async move {
        match tokio::time::timeout(RPC_TIMEOUT, rx).await {
            Ok(Ok(Ok(val))) => {
                let mut tweets: Vec<Tweet> = val
                    .get("tweets")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let bottom_cursor = val
                    .get("bottom_cursor")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let profile = val
                    .get("profile")
                    .and_then(|v| serde_json::from_value::<UserProfile>(v.clone()).ok());
                let viewer = val
                    .get("viewer")
                    .and_then(|v| serde_json::from_value::<Viewer>(v.clone()).ok())
                    .filter(|v| !v.handle.is_empty() || !v.id.is_empty());

                if let Some(v) = viewer {
                    let _ = events
                        .send(WorkerEvent::BridgeStatus {
                            connected: true,
                            signed_in: true,
                            viewer: Some(v),
                            latency_ms: None,
                            message: None,
                        })
                        .await;
                }

                if let Some(s) = &store {
                    let _ = s.save_feed(&feed.storage_key(), &tweets, append).await;
                    s.hydrate_translations(&mut tweets).await;
                }

                let mut seen = HashSet::new();
                let mut ready = Vec::new();
                collect_cached_media(&media_dir, &tweets, &mut seen, &mut ready);
                for (url, path) in ready {
                    let _ = events.send(WorkerEvent::MediaReady { url, path }).await;
                }

                let _ = events
                    .send(WorkerEvent::FeedLoaded {
                        feed,
                        tweets,
                        bottom_cursor,
                        profile,
                        append,
                    })
                    .await;
            }
            Ok(Ok(Err(err))) => {
                let _ = events.send(WorkerEvent::Error(format!("{err}"))).await;
            }
            _ => {
                let _ = events
                    .send(WorkerEvent::Error("请求时间线超时".to_owned()))
                    .await;
            }
        }
    });
}

fn collect_cached_media(
    media_dir: &Path,
    tweets: &[Tweet],
    seen: &mut HashSet<String>,
    out: &mut Vec<(String, PathBuf)>,
) {
    for tw in tweets {
        if !tw.author_avatar_url.is_empty()
            && seen.insert(tw.author_avatar_url.clone())
            && let Some(p) = media_cache::lookup_existing(media_dir, &tw.author_avatar_url)
        {
            out.push((tw.author_avatar_url.clone(), p));
        }
        for m in &tw.media {
            if !m.url.is_empty()
                && seen.insert(m.url.clone())
                && let Some(p) = media_cache::lookup_existing(media_dir, &m.url)
            {
                out.push((m.url.clone(), p));
            }
        }
        if let Some(q) = &tw.quoted {
            if !q.author_avatar_url.is_empty()
                && seen.insert(q.author_avatar_url.clone())
                && let Some(p) = media_cache::lookup_existing(media_dir, &q.author_avatar_url)
            {
                out.push((q.author_avatar_url.clone(), p));
            }
            for m in &q.media {
                if !m.url.is_empty()
                    && seen.insert(m.url.clone())
                    && let Some(p) = media_cache::lookup_existing(media_dir, &m.url)
                {
                    out.push((m.url.clone(), p));
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
async fn maybe_wake_windowless_chrome_profile() -> bool {
    let Ok(pgrep) = tokio::process::Command::new("pgrep")
        .args(["-x", "Google Chrome"])
        .output()
        .await
    else {
        return false;
    };
    if !pgrep.status.success() {
        return false;
    }

    let script = r#"
tell application "Google Chrome"
    if (count of windows) is 0 then
        set w to make new window
        set URL of active tab of w to "about:blank"
        set visible of w to false
        return "woke"
    end if
    return "noop"
end tell
"#;
    let Ok(out) = tokio::process::Command::new("osascript")
        .arg("-e")
        .arg(script)
        .output()
        .await
    else {
        return false;
    };
    if String::from_utf8_lossy(&out.stdout).trim() == "woke" {
        tokio::time::sleep(Duration::from_millis(900)).await;
        true
    } else {
        false
    }
}

#[cfg(not(target_os = "macos"))]
async fn maybe_wake_windowless_chrome_profile() -> bool {
    false
}
