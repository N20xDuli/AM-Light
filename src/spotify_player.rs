#![cfg(target_os = "windows")]

use crate::am_agent::AgentTrackInput;
use crate::audio_viz::WM_APP_AUDIO_WAKE;
use crate::smtc::SmtcState;
use crate::spotify_api;
use base64::{engine::general_purpose, Engine as _};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Read as StdRead, Write as StdWrite};
use std::net::{SocketAddr, TcpListener, TcpStream as StdTcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindow, GetWindowRect, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SetForegroundWindow, SetWindowPos,
    ShowWindow, GW_OWNER, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE,
};

/// Local CDP HTTP client (`127.0.0.1`) — MUST bypass system/WinINET proxies via `.no_proxy()`.
static SPOTIFY_CDP_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .no_proxy()
        .build()
        .expect("spotify local cdp http client")
});

static WAKE_HWND: AtomicUsize = AtomicUsize::new(0);
static SPOTIFY_ACTIVE: AtomicBool = AtomicBool::new(false);
static SPOTIFY_SEQ: AtomicU64 = AtomicU64::new(0);
static CDP_CMD_ID: AtomicU64 = AtomicU64::new(1);
static DESIRED_VOLUME_BITS: AtomicU32 = AtomicU32::new(0x3f40_0000); // 0.75f32

/// Hard 100 MiB caps for Chromium/Edge HTTP disk cache and media cache so `spotify_edge_profile`
/// never grows unboundedly.
pub const SPOTIFY_DISK_CACHE_BYTES: u64 = 104_857_600;
pub const SPOTIFY_MEDIA_CACHE_BYTES: u64 = 104_857_600;

const SPOTIFY_WEB_URL: &str = "https://open.spotify.com";

/// Injected via `Page.addScriptToEvaluateOnNewDocument` (and evaluated immediately on existing
/// documents) to:
/// 1. Passively capture live `Authorization: Bearer ...` headers sent by `open.spotify.com` via
///    `window.fetch` and `XMLHttpRequest.prototype.setRequestHeader` (zero `client_id` required,
///    completely avoids TOTP-gated `/get_access_token`).
/// 2. Hook `navigator.mediaSession.setPositionState` into `window.__amLightSpotifyPos` for exact
///    sub-second local playback position/duration polling over CDP with zero Web API rate limits.
pub const SPOTIFY_HOOK_SCRIPT: &str = r#"(() => {
    if (window.__amLightSpotifyHooked) return;
    window.__amLightSpotifyHooked = true;
    window.__amLightSpotifyToken = window.__amLightSpotifyToken || "";
    window.__amLightSpotifyApiToken = window.__amLightSpotifyApiToken || "";
    window.__amLightSpotifyTokenAt = window.__amLightSpotifyTokenAt || 0;
    window.__amLightSpotifyPos = window.__amLightSpotifyPos || null;

    const recordAuth = (headerVal, urlStr) => {
        try {
            if (typeof headerVal !== 'string') return;
            const m = headerVal.match(/^\s*Bearer\s+(\S+)\s*$/i);
            if (!m || !m[1] || m[1].length < 40) return;
            const tok = m[1];
            const u = String(urlStr || '').toLowerCase();
            if (!u || u.includes('spotify.com') || u.startsWith('/')) {
                window.__amLightSpotifyToken = tok;
                window.__amLightSpotifyTokenAt = Date.now();
                if (u.includes('api.spotify.com')) {
                    window.__amLightSpotifyApiToken = tok;
                }
            }
        } catch (_) {}
    };

    const extractFromHeaders = (headers, urlStr) => {
        try {
            if (!headers) return;
            if (typeof Headers !== 'undefined' && headers instanceof Headers) {
                const auth = headers.get('authorization') || headers.get('Authorization');
                if (auth) recordAuth(auth, urlStr);
            } else if (Array.isArray(headers)) {
                for (const pair of headers) {
                    if (Array.isArray(pair) && pair.length >= 2 && String(pair[0]).toLowerCase() === 'authorization') {
                        recordAuth(String(pair[1]), urlStr);
                    }
                }
            } else if (typeof headers === 'object') {
                for (const k of Object.keys(headers)) {
                    if (String(k).toLowerCase() === 'authorization') {
                        recordAuth(String(headers[k]), urlStr);
                    }
                }
            }
        } catch (_) {}
    };

    if (typeof window.fetch === 'function') {
        const origFetch = window.fetch.bind(window);
        window.fetch = function(input, init) {
            try {
                const urlStr = typeof input === 'string'
                    ? input
                    : (input && typeof input.url === 'string' ? input.url : '');
                if (init && init.headers) extractFromHeaders(init.headers, urlStr);
                if (input && typeof input === 'object' && input.headers) extractFromHeaders(input.headers, urlStr);
            } catch (_) {}
            return origFetch.apply(this, arguments);
        };
    }

    if (typeof XMLHttpRequest !== 'undefined' && XMLHttpRequest.prototype) {
        const origOpen = XMLHttpRequest.prototype.open;
        const origSetHeader = XMLHttpRequest.prototype.setRequestHeader;
        XMLHttpRequest.prototype.open = function(method, url) {
            try { this.__amLightUrl = typeof url === 'string' ? url : String(url || ''); } catch (_) {}
            return origOpen.apply(this, arguments);
        };
        XMLHttpRequest.prototype.setRequestHeader = function(name, value) {
            try {
                if (String(name).toLowerCase() === 'authorization') {
                    recordAuth(String(value), this.__amLightUrl || '');
                }
            } catch (_) {}
            return origSetHeader.apply(this, arguments);
        };
    }

    try {
        if (navigator.mediaSession && typeof navigator.mediaSession.setPositionState === 'function') {
            const origSetPos = navigator.mediaSession.setPositionState.bind(navigator.mediaSession);
            navigator.mediaSession.setPositionState = function(state) {
                try {
                    if (state && typeof state === 'object') {
                        window.__amLightSpotifyPos = {
                            position: Number(state.position || 0),
                            duration: Number(state.duration || 0),
                            playbackRate: Number(state.playbackRate == null ? 1 : state.playbackRate),
                            ts: Date.now()
                        };
                    } else {
                        window.__amLightSpotifyPos = null;
                    }
                } catch (_) {}
                return origSetPos.apply(this, arguments);
            };
        }
    } catch (_) {}
})();"#;

// ============================================================================
// Public Status & Runtime Types
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SpotifyWebStatus {
    pub running: bool,
    pub logged_in: bool,
    pub window_visible: bool,
    pub token_captured: bool,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub status_text: String,
    pub last_error: Option<String>,
}

type StatusFingerprint = (
    bool,
    bool,
    bool,
    bool,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
);

#[derive(Clone, Debug, Default)]
pub(crate) struct SpotifyPauseLatch {
    pub track_key: String,
    pub last_playing_pos_sec: Option<f64>,
    pub latched_paused_pos_sec: Option<f64>,
}

impl SpotifyPauseLatch {
    pub(crate) fn reset(&mut self) {
        self.track_key.clear();
        self.last_playing_pos_sec = None;
        self.latched_paused_pos_sec = None;
    }

    #[inline]
    fn track_identity(state: &SmtcState) -> String {
        if let Some(id) = state
            .adam_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return format!("id:{id}");
        }
        format!(
            "meta:{}|{}",
            state.title.trim().to_ascii_lowercase(),
            state.artist.trim().to_ascii_lowercase()
        )
    }

    /// Latches the last playing extrapolated position on `Playing -> Paused` when Spotify's raw
    /// paused position lags behind by `<= 2.5s` (instead of dropping `age_ms` and snapping back).
    /// Clears or updates immediately on track change, playback resume, or genuine seeks (`> 2.5s`
    /// backward or `> 0.25s` forward while paused).
    pub(crate) fn apply(&mut self, state: &mut SmtcState) {
        let tkey = Self::track_identity(state);
        if tkey != self.track_key {
            self.track_key = tkey;
            self.last_playing_pos_sec = None;
            self.latched_paused_pos_sec = None;
        }

        let clamp_dur = |p: f64| -> f64 {
            if state.duration_sec > 0.0 {
                p.clamp(0.0, state.duration_sec)
            } else {
                p.max(0.0)
            }
        };

        match state.status.as_str() {
            "Playing" => {
                let pos = clamp_dur(state.position_sec);
                state.position_sec = pos;
                self.last_playing_pos_sec = Some(pos);
                self.latched_paused_pos_sec = None;
            }
            "Paused" => {
                let raw_pos = clamp_dur(state.position_sec);
                if let Some(latched) = self.latched_paused_pos_sec {
                    let drop = latched - raw_pos;
                    if (drop >= 0.0 && drop <= 2.5) || (raw_pos > latched && (raw_pos - latched) <= 0.25) {
                        let held = clamp_dur(latched);
                        self.latched_paused_pos_sec = Some(held);
                        state.position_sec = held;
                    } else {
                        self.latched_paused_pos_sec = Some(raw_pos);
                        state.position_sec = raw_pos;
                    }
                } else if let Some(prev_play) = self.last_playing_pos_sec.take() {
                    let drop = prev_play - raw_pos;
                    if drop > 0.0 && drop <= 2.5 {
                        let held = clamp_dur(prev_play);
                        self.latched_paused_pos_sec = Some(held);
                        state.position_sec = held;
                    } else {
                        self.latched_paused_pos_sec = Some(raw_pos);
                        state.position_sec = raw_pos;
                    }
                } else {
                    self.latched_paused_pos_sec = Some(raw_pos);
                    state.position_sec = raw_pos;
                }
            }
            _ => {
                self.last_playing_pos_sec = None;
                self.latched_paused_pos_sec = None;
            }
        }
    }
}

struct SpotifyRuntime {
    child: Option<Child>,
    child_pid: Option<u32>,
    cdp_port: u16,
    last_ws_url: Option<String>,
    window_visible: bool,
    logged_in: bool,
    captured_bearer_token: Option<String>,
    last_seen_token: Option<String>,
    device_id: Option<String>,
    device_name: Option<String>,
    last_state: SmtcState,
    pause_latch: SpotifyPauseLatch,
    last_emitted_status_fp: Option<StatusFingerprint>,
    queue: Vec<AgentTrackInput>,
    queue_index: usize,
    last_error: Option<String>,
}

impl Default for SpotifyRuntime {
    fn default() -> Self {
        Self {
            child: None,
            child_pid: None,
            cdp_port: 0,
            last_ws_url: None,
            window_visible: true,
            logged_in: false,
            captured_bearer_token: None,
            last_seen_token: None,
            device_id: None,
            device_name: None,
            last_state: SmtcState::default(),
            pause_latch: SpotifyPauseLatch::default(),
            last_emitted_status_fp: None,
            queue: Vec::new(),
            queue_index: 0,
            last_error: None,
        }
    }
}

static RUNTIME: Lazy<Mutex<SpotifyRuntime>> = Lazy::new(|| Mutex::new(SpotifyRuntime::default()));

/// Builds Chromium/Edge command-line arguments for the isolated Spotify Web Player engine.
/// Preserves Widevine CDM (NEVER passes offscreen windowless browser mode or `--disable-component-update`).
pub fn build_edge_launch_args(
    profile: &Path,
    port: u16,
    start_url: &str,
    show_window: bool,
) -> Vec<String> {
    let mut args = vec![
        format!("--user-data-dir={}", profile.display()),
        format!("--remote-debugging-port={port}"),
        format!("--app={start_url}"),
        format!("--disk-cache-size={SPOTIFY_DISK_CACHE_BYTES}"),
        format!("--media-cache-size={SPOTIFY_MEDIA_CACHE_BYTES}"),
        "--autoplay-policy=no-user-gesture-required".to_string(),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-background-timer-throttling".to_string(),
        "--disable-renderer-backgrounding".to_string(),
        "--disable-features=HardwareMediaKeyHandling,MediaSessionService".to_string(),
        "--window-size=1060,740".to_string(),
    ];
    if !show_window {
        args.push("--window-position=-2400,-2400".to_string());
    }
    args
}

pub fn set_wake_hwnd(hwnd: usize) {
    WAKE_HWND.store(hwnd, Ordering::Release);
}

#[inline]
pub fn state_seq() -> u64 {
    SPOTIFY_SEQ.load(Ordering::Acquire)
}

#[inline]
pub fn is_active() -> bool {
    SPOTIFY_ACTIVE.load(Ordering::Acquire)
}

fn wake_ui() {
    SPOTIFY_SEQ.fetch_add(1, Ordering::AcqRel);
    let h = WAKE_HWND.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(h as *mut std::ffi::c_void)),
                WM_APP_AUDIO_WAKE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

pub fn set_saved_volume(vol: f64) {
    let v = if vol.is_finite() {
        vol.clamp(0.0, 1.0) as f32
    } else {
        0.75f32
    };
    DESIRED_VOLUME_BITS.store(v.to_bits(), Ordering::Release);
}

pub fn get_saved_volume() -> f64 {
    f32::from_bits(DESIRED_VOLUME_BITS.load(Ordering::Acquire)) as f64
}

pub fn get_queue_tracks() -> Vec<AgentTrackInput> {
    RUNTIME.lock().map(|g| g.queue.clone()).unwrap_or_default()
}

pub fn get_playback_state() -> SmtcState {
    RUNTIME
        .lock()
        .map(|g| g.last_state.clone())
        .unwrap_or_default()
}

pub fn take_captured_bearer_token() -> Option<String> {
    RUNTIME
        .lock()
        .ok()
        .and_then(|mut g| g.captured_bearer_token.take())
}

fn build_status_from_runtime(g: &SpotifyRuntime) -> SpotifyWebStatus {
    let running = g.cdp_port != 0;
    let token_captured = g.last_seen_token.is_some() || g.captured_bearer_token.is_some();
    let status_text = if !running {
        "未启动（点击「打开 Spotify 登录窗口」启动内置 Edge Widevine 引擎）".to_string()
    } else if let Some(ref e) = g.last_error {
        format!("连接异常：{e}")
    } else if g.logged_in && token_captured {
        if let Some(ref dev) = g.device_name {
            format!("已就绪并已登录 Spotify · 已连接设备 {dev}（实验性）")
        } else {
            "已就绪并已登录 Spotify · 令牌已自动同步（实验性）".to_string()
        }
    } else if g.logged_in {
        "已登录 Spotify 网页版，正在等待捕获 Bearer 令牌...".to_string()
    } else {
        "Spotify 网页引擎已启动（请在弹窗中登录 Spotify 账号以自动同步令牌）".to_string()
    };

    SpotifyWebStatus {
        running,
        logged_in: g.logged_in,
        window_visible: g.window_visible,
        token_captured,
        device_id: g.device_id.clone(),
        device_name: g.device_name.clone(),
        status_text,
        last_error: g.last_error.clone(),
    }
}

fn status_fingerprint(st: &SpotifyWebStatus) -> StatusFingerprint {
    (
        st.running,
        st.logged_in,
        st.window_visible,
        st.token_captured,
        st.device_id.clone(),
        st.device_name.clone(),
        st.status_text.clone(),
        st.last_error.clone(),
    )
}

pub fn get_status() -> SpotifyWebStatus {
    let Ok(g) = RUNTIME.lock() else {
        return SpotifyWebStatus::default();
    };
    build_status_from_runtime(&g)
}

/// Returns `Some(SpotifyWebStatus)` ONLY when at least one status field changed since the last
/// emitted snapshot, preventing redundant UI redraw/status updates every 360ms.
pub fn take_status_if_changed() -> Option<SpotifyWebStatus> {
    let Ok(mut g) = RUNTIME.lock() else {
        return None;
    };
    let st = build_status_from_runtime(&g);
    let fp = status_fingerprint(&st);
    if g.last_emitted_status_fp.as_ref() == Some(&fp) {
        return None;
    }
    g.last_emitted_status_fp = Some(fp);
    Some(st)
}

// ============================================================================
// Browser Discovery, Isolated Profile & Window Show/Hide
// ============================================================================

fn find_chromium_browser() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
        PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
        PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
    ];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
        candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn spotify_profile_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("AMLight").join("spotify_edge_profile");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn allocate_local_port() -> Result<u16, String> {
    let listener =
        TcpListener::bind("127.0.0.1:0").map_err(|e| format!("无法分配 Spotify 本地调试端口: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("读取本地调试端口失败: {e}"))?
        .port();
    drop(listener);
    Ok(port)
}

/// Shows or hides the spawned Spotify Edge window by matching `child_pid` + window class
/// `Chrome_WidgetWin_1` (NOT window title, because Spotify changes `<title>` to `Track – Artist`
/// during playback!). Also moves the window onscreen if it was spawned hidden at `-2400,-2400`.
fn apply_window_visibility(visible: bool) -> bool {
    let target_pid = {
        let Ok(mut g) = RUNTIME.lock() else {
            return false;
        };
        g.window_visible = visible;
        g.child_pid
    };
    let Some(pid) = target_pid else {
        wake_ui();
        return false;
    };

    struct EnumCtx {
        pid: u32,
        visible: bool,
        matched: bool,
    }
    let mut ctx = EnumCtx {
        pid,
        visible,
        matched: false,
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        let ctx = &mut *(lparam.0 as *mut EnumCtx);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid != ctx.pid {
            return windows::core::BOOL(1);
        }

        let mut cls_buf = [0u16; 64];
        let cls_len = GetClassNameW(hwnd, &mut cls_buf);
        if cls_len <= 0 {
            return windows::core::BOOL(1);
        }
        let cls_name = String::from_utf16_lossy(&cls_buf[..cls_len as usize]);
        if cls_name != "Chrome_WidgetWin_1" {
            return windows::core::BOOL(1);
        }

        // Skip owned helper windows and invisible zero-title message-only windows.
        if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
            if !owner.0.is_null() {
                return windows::core::BOOL(1);
            }
        }
        if GetWindowTextLengthW(hwnd) <= 0 {
            return windows::core::BOOL(1);
        }

        ctx.matched = true;
        if ctx.visible {
            let mut rc = RECT::default();
            if GetWindowRect(hwnd, &mut rc).is_ok()
                && (rc.left < -500 || rc.top < -500 || rc.right < 80 || rc.bottom < 80)
            {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    120,
                    80,
                    1060,
                    740,
                    SWP_NOZORDER | SWP_SHOWWINDOW,
                );
            }
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        } else if IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        windows::core::BOOL(1)
    }

    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut EnumCtx as isize));
    }
    wake_ui();
    ctx.matched
}

pub fn toggle_window_visibility() -> Result<bool, String> {
    let next_visible = {
        let mut g = RUNTIME.lock().map_err(|_| "Spotify 运行时锁异常".to_string())?;
        if let Some(ref mut ch) = g.child {
            if ch.try_wait().ok().flatten().is_some() {
                g.child = None;
                g.child_pid = None;
                g.cdp_port = 0;
                SPOTIFY_ACTIVE.store(false, Ordering::Release);
            }
        }
        if g.cdp_port == 0 || g.child_pid.is_none() {
            return Err("Spotify 网页引擎尚未启动，请先点击「打开 Spotify 登录窗口」".to_string());
        }
        !g.window_visible
    };
    let _ = apply_window_visibility(next_visible);
    Ok(next_visible)
}

// ============================================================================
// Lifecycle: Start, Login Window & Graceful Shutdown
// ============================================================================

pub async fn start_login_window() -> Result<SpotifyWebStatus, String> {
    ensure_started(true).await
}

pub async fn ensure_started(visible: bool) -> Result<SpotifyWebStatus, String> {
    let existing_port = {
        let mut g = RUNTIME.lock().map_err(|_| "Spotify 运行时锁异常".to_string())?;
        if let Some(ref mut ch) = g.child {
            if ch.try_wait().ok().flatten().is_some() {
                g.child = None;
                g.child_pid = None;
                g.cdp_port = 0;
                g.logged_in = false;
                g.last_ws_url = None;
            }
        }
        g.cdp_port
    };

    if existing_port != 0 {
        if find_spotify_tab_ws_url(existing_port).await.is_ok() {
            let _ = ensure_hooks_installed(existing_port).await;
            if visible {
                let _ = apply_window_visibility(true);
            }
            let _ = poll_and_sync_state().await;
            return Ok(get_status());
        }
    }

    let browser = find_chromium_browser().ok_or_else(|| {
        "未在本机找到 Microsoft Edge 或 Chrome，无法启动 Spotify 网页引擎".to_string()
    })?;
    let port = allocate_local_port()?;
    let profile = spotify_profile_dir();

    let mut cmd = Command::new(&browser);
    for arg in build_edge_launch_args(&profile, port, SPOTIFY_WEB_URL, visible) {
        cmd.arg(arg);
    }
    cmd.stdout(Stdio::null()).stderr(Stdio::null());

    let child = cmd
        .spawn()
        .map_err(|e| format!("启动 Spotify Edge 网页播放引擎失败: {e}"))?;
    let pid = child.id();

    {
        let mut g = RUNTIME.lock().map_err(|_| "Spotify 运行时锁异常".to_string())?;
        g.child = Some(child);
        g.child_pid = Some(pid);
        g.cdp_port = port;
        g.last_ws_url = None;
        g.window_visible = visible;
        g.last_error = None;
    }
    SPOTIFY_ACTIVE.store(true, Ordering::Release);

    // Wait up to 9 seconds for Edge CDP + open.spotify.com tab, then arm hooks immediately.
    for _ in 0..36 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if find_spotify_tab_ws_url(port).await.is_ok() {
            let _ = ensure_hooks_installed(port).await;
            if !visible {
                let _ = apply_window_visibility(false);
            }
            let _ = poll_and_sync_state().await;
            wake_ui();
            return Ok(get_status());
        }
    }

    if !visible {
        let _ = apply_window_visibility(false);
    }
    let _ = poll_and_sync_state().await;
    wake_ui();
    Ok(get_status())
}

pub fn shutdown() {
    let (port, last_ws, child_opt) = {
        let Ok(mut g) = RUNTIME.lock() else {
            return;
        };
        let p = g.cdp_port;
        let ws = g.last_ws_url.take();
        g.cdp_port = 0;
        g.child_pid = None;
        g.logged_in = false;
        g.captured_bearer_token = None;
        g.device_id = None;
        g.device_name = None;
        g.last_state = SmtcState::default();
        g.pause_latch.reset();
        g.last_emitted_status_fp = None;
        g.last_error = None;
        SPOTIFY_ACTIVE.store(false, Ordering::Release);
        (p, ws, g.child.take())
    };

    if let Ok(mut sess_guard) = CDP_SESSION.try_lock() {
        *sess_guard = None;
    }

    // Attempt graceful CDP `Browser.close` BEFORE `child.kill()` so Edge doesn't show crash-restore prompts.
    if port != 0 {
        try_send_cdp_browser_close_sync(port, last_ws.as_deref());
    }

    if let Some(mut ch) = child_opt {
        let mut exited = false;
        for _ in 0..12 {
            if ch.try_wait().ok().flatten().is_some() {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        if !exited {
            let _ = ch.kill();
            let _ = ch.wait();
        }
    }
    wake_ui();
}

// ============================================================================
// Local CDP State Polling (Zero Web API Rate-Limit Usage!)
// ============================================================================

#[derive(Clone, Debug)]
pub struct ParsedSpotifyPoll {
    pub ready: bool,
    pub logged_in: bool,
    pub captured_token: Option<String>,
    pub state: SmtcState,
}

/// Parses `"mm:ss"` or `"hh:mm:ss"` DOM time strings into seconds.
pub fn parse_clock_time_sec(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        2 => {
            let m = parts[0].trim().parse::<u64>().ok()?;
            let sec = parts[1].trim().parse::<u64>().ok()?;
            Some((m * 60 + sec) as f64)
        }
        3 => {
            let h = parts[0].trim().parse::<u64>().ok()?;
            let m = parts[1].trim().parse::<u64>().ok()?;
            let sec = parts[2].trim().parse::<u64>().ok()?;
            Some((h * 3600 + m * 60 + sec) as f64)
        }
        _ => None,
    }
}

/// Pure parser turning the local CDP MediaSession + DOM JSON snapshot into `ParsedSpotifyPoll`.
pub fn parse_media_session_poll_json(
    parsed: &Value,
    queue: &[AgentTrackInput],
    device_name: Option<&str>,
) -> ParsedSpotifyPoll {
    let ready = parsed
        .get("ready")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let logged_in = parsed
        .get("loggedIn")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let captured_token = parsed
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| t.len() >= 40 && !t.chars().any(|c| c.is_whitespace() || c.is_control()))
        .map(str::to_string);

    let mut title = parsed
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let mut artist = parsed
        .get("artist")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let mut album = parsed
        .get("album")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();

    let ms_state = parsed
        .get("playbackState")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let dom_playing = parsed.get("domPlaying").and_then(Value::as_bool);

    let status = match ms_state.as_str() {
        "playing" => "Playing",
        "paused" => "Paused",
        _ => match dom_playing {
            Some(true) => "Playing",
            Some(false) if !title.is_empty() => "Paused",
            _ => "Stopped",
        },
    }
    .to_string();

    let raw_track_id = parsed
        .get("trackId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| spotify_api::strip_sp_prefix(s).to_string());

    // Match against local queue to enrich track ID / album / artwork if MediaSession omitted any.
    let matched_queue_item = raw_track_id
        .as_deref()
        .and_then(|rid| {
            queue
                .iter()
                .find(|t| spotify_api::strip_sp_prefix(&t.id) == rid)
        })
        .or_else(|| {
            if title.is_empty() {
                None
            } else {
                queue.iter().find(|t| {
                    t.name.eq_ignore_ascii_case(&title)
                        && (artist.is_empty()
                            || t.artist_name.eq_ignore_ascii_case(&artist)
                            || t.artist_name
                                .to_ascii_lowercase()
                                .contains(&artist.to_ascii_lowercase())
                            || artist
                                .to_ascii_lowercase()
                                .contains(&t.artist_name.to_ascii_lowercase()))
                })
            }
        });

    if let Some(q) = matched_queue_item {
        if title.is_empty() {
            title = q.name.clone();
        }
        if artist.is_empty() {
            artist = q.artist_name.clone();
        }
        if album.is_empty() {
            album = q.album_name.clone();
        }
    }

    let mut dur = parsed
        .get("dur")
        .and_then(Value::as_f64)
        .filter(|d| d.is_finite() && *d > 0.0)
        .or_else(|| {
            parsed
                .get("domDurText")
                .and_then(Value::as_str)
                .and_then(parse_clock_time_sec)
        })
        .unwrap_or(0.0);
    if dur <= 0.0 {
        if let Some(q) = matched_queue_item {
            if q.duration_sec > 0.0 {
                dur = q.duration_sec;
            }
        }
    }

    let mut pos = if let Some(raw_pos) = parsed
        .get("pos")
        .and_then(Value::as_f64)
        .filter(|p| p.is_finite() && *p >= 0.0)
    {
        let age_ms = parsed
            .get("posAgeMs")
            .and_then(Value::as_f64)
            .filter(|a| a.is_finite() && *a >= 0.0 && *a < 15_000.0)
            .unwrap_or(0.0);
        let rate = parsed
            .get("rate")
            .and_then(Value::as_f64)
            .filter(|r| r.is_finite() && *r > 0.0)
            .unwrap_or(1.0);
        if status == "Playing" {
            raw_pos + (age_ms / 1000.0) * rate
        } else {
            raw_pos
        }
    } else {
        parsed
            .get("domPosText")
            .and_then(Value::as_str)
            .and_then(parse_clock_time_sec)
            .unwrap_or(0.0)
    };
    if dur > 0.0 {
        pos = pos.clamp(0.0, dur);
    } else {
        pos = pos.max(0.0);
    }

    let artwork_url = parsed
        .get("artwork")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .map(str::to_string)
        .or_else(|| matched_queue_item.and_then(|q| q.artwork_url.clone()));

    let volume = parsed
        .get("volume")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| if v > 1.0 { (v / 100.0).clamp(0.0, 1.0) } else { v.clamp(0.0, 1.0) })
        .unwrap_or_else(get_saved_volume);

    let canonical_id = raw_track_id
        .map(|rid| format!("sp:{rid}"))
        .or_else(|| matched_queue_item.map(|q| q.id.clone()));

    let audio_quality = Some(match device_name.filter(|s| !s.is_empty()) {
        Some(dev) => format!("Spotify Connect · {dev}"),
        None => "Spotify Web (实验性)".to_string(),
    });

    let active = !title.is_empty() || status == "Playing" || status == "Paused";

    let state = SmtcState {
        active,
        app_id: "AMLight.SpotifyWeb".to_string(),
        title,
        artist,
        album,
        status,
        position_sec: pos,
        duration_sec: dur,
        thumbnail_base64: None,
        artwork_url,
        backend_mode: "spotify".to_string(),
        audio_quality,
        volume: Some(volume),
        agent_pid: None,
        adam_id: canonical_id,
        stream_specs: None,
        sampled_at: Some(Instant::now()),
        timeline_updated_univ: 0,
        position_is_calibrated: true,
    };

    ParsedSpotifyPoll {
        ready,
        logged_in,
        captured_token,
        state,
    }
}

pub async fn poll_and_sync_state() -> Result<SmtcState, String> {
    let (port, queue_snapshot, dev_name) = {
        let Ok(mut g) = RUNTIME.lock() else {
            return Ok(SmtcState::default());
        };
        if let Some(ref mut ch) = g.child {
            if ch.try_wait().ok().flatten().is_some() {
                g.child = None;
                g.child_pid = None;
                g.cdp_port = 0;
                g.logged_in = false;
                g.last_ws_url = None;
                SPOTIFY_ACTIVE.store(false, Ordering::Release);
            }
        }
        (g.cdp_port, g.queue.clone(), g.device_name.clone())
    };

    if port == 0 {
        return Ok(SmtcState::default());
    }

    let js = r#"(() => {
        const ms = navigator.mediaSession || null;
        const md = ms && ms.metadata ? ms.metadata : null;
        let art = "";
        if (md && Array.isArray(md.artwork) && md.artwork.length > 0) {
            let best = md.artwork[md.artwork.length - 1];
            let bestW = 0;
            for (const a of md.artwork) {
                const w = parseInt(String(a.sizes || '0').split('x')[0], 10) || 0;
                if (w >= bestW && a.src) { bestW = w; best = a; }
            }
            art = best && best.src ? String(best.src) : "";
        }

        const domTitleEl = document.querySelector('[data-testid="context-item-info-title"] a, [data-testid="now-playing-widget"] [data-testid="context-item-link"]');
        const domTitle = domTitleEl ? String(domTitleEl.textContent || '').trim() : "";
        const domArtistEls = document.querySelectorAll('[data-testid="context-item-info-subtitles"] a');
        const domArtist = domArtistEls && domArtistEls.length > 0
            ? Array.from(domArtistEls).map(el => String(el.textContent || '').trim()).filter(Boolean).join(' / ')
            : "";
        if (!art) {
            const img = document.querySelector('[data-testid="now-playing-widget"] img, [data-testid="cover-art-image"]');
            if (img && img.src) art = String(img.src);
        }

        let trackId = "";
        const trackLink = document.querySelector('[data-testid="context-item-info-title"] a[href*="/track/"], [data-testid="now-playing-widget"] a[href*="/track/"]');
        const href = trackLink ? (trackLink.getAttribute('href') || '') : '';
        const hrefMatch = href.match(/\/track\/([0-9A-Za-z]{8,64})/);
        if (hrefMatch) {
            trackId = hrefMatch[1];
        } else {
            const pathMatch = String(window.location.pathname || '').match(/\/track\/([0-9A-Za-z]{8,64})/);
            if (pathMatch) trackId = pathMatch[1];
        }

        const playPauseBtn = document.querySelector('[data-testid="control-button-playpause"]');
        let domPlaying = null;
        if (playPauseBtn) {
            const lbl = String(playPauseBtn.getAttribute('aria-label') || '').toLowerCase();
            if (lbl.includes('pause') || lbl.includes('暂停') || lbl.includes('一時停止') || lbl.includes('일시')) {
                domPlaying = true;
            } else if (lbl.includes('play') || lbl.includes('播放') || lbl.includes('再生') || lbl.includes('재생')) {
                domPlaying = false;
            }
        }

        const posEl = document.querySelector('[data-testid="playback-position"]');
        const durEl = document.querySelector('[data-testid="playback-duration"]');
        const domPosText = posEl ? String(posEl.textContent || '').trim() : "";
        const domDurText = durEl ? String(durEl.textContent || '').trim() : "";

        let vol = null;
        const volInput = document.querySelector('[data-testid="volume-bar"] input[type="range"]');
        if (volInput && volInput.value !== '' && !Number.isNaN(Number(volInput.value))) {
            vol = Number(volInput.value);
        }

        const hasLoginBtn = !!document.querySelector('[data-testid="login-button"]');
        const hasUserWidget = !!document.querySelector('[data-testid="user-widget-link"], [data-testid="user-widget-avatar"], [data-testid="account-menu-button"], [data-testid="upgrade-button"]');
        const loggedIn = hasUserWidget || (!hasLoginBtn && !!window.__amLightSpotifyApiToken);

        const apiTok = String(window.__amLightSpotifyApiToken || '').trim();
        const genTok = String(window.__amLightSpotifyToken || '').trim();
        const token = apiTok.length >= 40 ? apiTok : (loggedIn && genTok.length >= 40 ? genTok : "");

        const p = window.__amLightSpotifyPos || null;
        const hasPos = p && typeof p.position === 'number' && typeof p.duration === 'number';

        return JSON.stringify({
            ready: document.readyState === 'interactive' || document.readyState === 'complete',
            loggedIn,
            token,
            playbackState: ms && ms.playbackState ? String(ms.playbackState) : "none",
            title: String((md && md.title) || domTitle || ""),
            artist: String((md && md.artist) || domArtist || ""),
            album: String((md && md.album) || ""),
            artwork: art,
            trackId,
            pos: hasPos ? p.position : null,
            dur: hasPos ? p.duration : null,
            rate: hasPos ? p.playbackRate : 1.0,
            posAgeMs: hasPos && p.ts ? Math.max(0, Date.now() - p.ts) : 0,
            domPosText,
            domDurText,
            domPlaying,
            volume: vol
        });
    })()"#;

    let val = match cdp_eval_on_port(port, js, false).await {
        Ok(v) => v,
        Err(e) => {
            if let Ok(mut g) = RUNTIME.lock() {
                g.last_error = Some(e.clone());
            }
            return Err(e);
        }
    };

    let raw_str = val.as_str().unwrap_or("{}");
    let parsed_json: Value = serde_json::from_str(raw_str).unwrap_or(Value::Null);
    let mut poll = parse_media_session_poll_json(&parsed_json, &queue_snapshot, dev_name.as_deref());

    if let Ok(mut g) = RUNTIME.lock() {
        g.pause_latch.apply(&mut poll.state);
        g.logged_in = poll.logged_in;
        if let Some(tok) = poll.captured_token {
            g.captured_bearer_token = Some(tok.clone());
            g.last_seen_token = Some(tok);
        }
        g.last_state = poll.state.clone();
        g.last_error = None;
    }

    Ok(poll.state)
}

// ============================================================================
// Playback & Control (Spotify Connect Primary + Edge CDP DOM Fallback)
// ============================================================================

fn pick_preferred_connect_device(devices: &[(String, String, bool)]) -> Option<(String, String)> {
    // 1. Prefer Web Player / Edge / Chrome (active first, then any)
    if let Some((id, name, _)) = devices.iter().find(|(_, name, active)| {
        *active && {
            let low = name.to_ascii_lowercase();
            low.contains("web player") || low.contains("edge") || low.contains("chrome")
        }
    }) {
        return Some((id.clone(), name.clone()));
    }
    if let Some((id, name, _)) = devices.iter().find(|(_, name, _)| {
        let low = name.to_ascii_lowercase();
        low.contains("web player") || low.contains("edge") || low.contains("chrome")
    }) {
        return Some((id.clone(), name.clone()));
    }
    // 2. Otherwise prefer any currently active device
    if let Some((id, name, _)) = devices.iter().find(|(_, _, active)| *active) {
        return Some((id.clone(), name.clone()));
    }
    // 3. Fallback to first available device
    devices
        .first()
        .map(|(id, name, _)| (id.clone(), name.clone()))
}

fn resolve_effective_token(bearer_token: Option<&str>) -> Option<String> {
    if let Some(tok) = bearer_token.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(clean) = spotify_api::clean_bearer_token(tok) {
            return Some(clean);
        }
    }
    RUNTIME
        .lock()
        .ok()
        .and_then(|g| g.last_seen_token.clone())
}

async fn resolve_connect_device(token: &str) -> Option<(String, String)> {
    if let Ok(devices) = spotify_api::fetch_connect_devices(token).await {
        if let Some((id, name)) = pick_preferred_connect_device(&devices) {
            if let Ok(mut g) = RUNTIME.lock() {
                g.device_id = Some(id.clone());
                g.device_name = Some(name.clone());
            }
            return Some((id, name));
        }
    }
    RUNTIME.lock().ok().and_then(|g| {
        g.device_id
            .clone()
            .map(|id| (id, g.device_name.clone().unwrap_or_else(|| "Spotify Web".to_string())))
    })
}

async fn play_track_via_cdp_fallback(port: u16, clean_track_id: &str) -> Result<(), String> {
    let target_url = format!("https://open.spotify.com/track/{clean_track_id}");
    cdp_send_on_port(port, "Page.navigate", json!({ "url": target_url }), 8).await?;

    // Wait briefly for Spotify SPA to render the track hero play button, then click it.
    let click_js = r#"(() => {
        const selectors = [
            '[data-testid="action-bar-row"] [data-testid="play-button"]',
            'main [data-testid="play-button"]',
            '[data-testid="play-button"]'
        ];
        for (const sel of selectors) {
            const btn = document.querySelector(sel);
            if (btn) {
                const lbl = String(btn.getAttribute('aria-label') || '').toLowerCase();
                if (lbl.includes('pause') || lbl.includes('暂停') || lbl.includes('一時停止') || lbl.includes('일시')) {
                    return "ALREADY_PLAYING";
                }
                btn.click();
                return "CLICKED";
            }
        }
        return "WAIT";
    })()"#;

    for _ in 0..18 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Ok(val) = cdp_eval_on_port(port, click_js, false).await {
            if matches!(val.as_str(), Some("CLICKED") | Some("ALREADY_PLAYING")) {
                return Ok(());
            }
        }
    }
    Err("Spotify 网页端未找到播放按钮，请确认已在登录窗口中完成登录".to_string())
}

fn enrich_optimistic_state(mut state: SmtcState, track: &AgentTrackInput) -> SmtcState {
    if state.title.is_empty() {
        state.active = true;
        state.title = track.name.clone();
        state.artist = track.artist_name.clone();
        state.album = track.album_name.clone();
        state.duration_sec = track.duration_sec.max(state.duration_sec);
        state.artwork_url = track.artwork_url.clone().or(state.artwork_url);
        state.adam_id = Some(track.id.clone());
        state.status = "Playing".to_string();
        state.sampled_at = Some(Instant::now());
    }
    state
}

pub async fn play_tracks(
    tracks: Vec<AgentTrackInput>,
    start_index: usize,
    bearer_token: Option<&str>,
) -> Result<SmtcState, String> {
    if tracks.is_empty() {
        return Err("Spotify 播放队列为空".to_string());
    }
    let target_orig_idx = start_index.min(tracks.len() - 1);
    let _ = ensure_started(false).await?;

    let port = RUNTIME
        .lock()
        .map_err(|_| "Spotify 运行时锁异常".to_string())?
        .cdp_port;
    if port == 0 {
        return Err("Spotify 网页引擎未能启动".to_string());
    }

    let mut clean_ids: Vec<String> = Vec::with_capacity(tracks.len());
    let mut uris: Vec<String> = Vec::with_capacity(tracks.len());
    let mut mapped_idx = 0usize;
    for (orig_i, tr) in tracks.iter().enumerate() {
        let cid = tr
            .catalog_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(spotify_api::strip_sp_prefix)
            .unwrap_or_else(|| spotify_api::strip_sp_prefix(&tr.id));
        if !cid.is_empty() {
            if orig_i == target_orig_idx {
                mapped_idx = uris.len();
            }
            clean_ids.push(cid.to_string());
            uris.push(format!("spotify:track:{cid}"));
        }
    }
    if uris.is_empty() {
        return Err("未找到有效的 Spotify 曲目 ID".to_string());
    }
    mapped_idx = mapped_idx.min(uris.len() - 1);
    let target_track = tracks[target_orig_idx].clone();
    let target_clean_id = clean_ids[mapped_idx].clone();

    if let Ok(mut g) = RUNTIME.lock() {
        g.queue = tracks;
        g.queue_index = target_orig_idx;
    }

    // 1. Primary path: Spotify Connect API (works cleanly for Premium + active Edge Web Player)
    let mut played_via_connect = false;
    if let Some(tok) = resolve_effective_token(bearer_token) {
        let dev = resolve_connect_device(&tok).await;
        let dev_id = dev.as_ref().map(|(id, _)| id.as_str());
        if spotify_api::connect_play_uris(&tok, dev_id, &uris, mapped_idx)
            .await
            .is_ok()
        {
            played_via_connect = true;
            let vol = get_saved_volume();
            let _ = spotify_api::connect_control(&tok, dev_id, "volume", Some(vol)).await;
        }
    }

    // 2. Automatic fallback: Edge CDP navigation + `[data-testid="play-button"]` click
    //    (covers Free accounts, cold-started Web Player not yet registered in Connect, or no token)
    if !played_via_connect {
        play_track_via_cdp_fallback(port, &target_clean_id).await?;
    }

    tokio::time::sleep(Duration::from_millis(280)).await;
    let polled = poll_and_sync_state().await.unwrap_or_else(|_| get_playback_state());
    let mut enriched = enrich_optimistic_state(polled, &target_track);
    if let Ok(mut g) = RUNTIME.lock() {
        g.pause_latch.reset();
        g.pause_latch.apply(&mut enriched);
        g.last_state = enriched.clone();
    }
    wake_ui();
    Ok(enriched)
}

async fn control_via_cdp_dom(port: u16, act: &str, value: Option<f64>) -> Result<(), String> {
    let js = match act {
        "play" => r#"(() => {
            const btn = document.querySelector('[data-testid="control-button-playpause"]');
            if (!btn) return "NO_BTN";
            const lbl = String(btn.getAttribute('aria-label') || '').toLowerCase();
            const isPlaying = (navigator.mediaSession && navigator.mediaSession.playbackState === 'playing')
                || lbl.includes('pause') || lbl.includes('暂停') || lbl.includes('一時停止') || lbl.includes('일시');
            if (!isPlaying) btn.click();
            return "OK";
        })()"#.to_string(),
        "pause" | "stop" => r#"(() => {
            const btn = document.querySelector('[data-testid="control-button-playpause"]');
            if (!btn) return "NO_BTN";
            const lbl = String(btn.getAttribute('aria-label') || '').toLowerCase();
            const isPlaying = (navigator.mediaSession && navigator.mediaSession.playbackState === 'playing')
                || lbl.includes('pause') || lbl.includes('暂停') || lbl.includes('一時停止') || lbl.includes('일시');
            if (isPlaying) btn.click();
            return "OK";
        })()"#.to_string(),
        "toggle" => r#"(() => {
            const btn = document.querySelector('[data-testid="control-button-playpause"]');
            if (!btn) return "NO_BTN";
            btn.click();
            return "OK";
        })()"#.to_string(),
        "next" => r#"(() => {
            const btn = document.querySelector('[data-testid="control-button-skip-forward"]');
            if (!btn || btn.disabled) return "NO_BTN";
            btn.click();
            return "OK";
        })()"#.to_string(),
        "prev" | "previous" => r#"(() => {
            const btn = document.querySelector('[data-testid="control-button-skip-back"]');
            if (!btn || btn.disabled) return "NO_BTN";
            btn.click();
            return "OK";
        })()"#.to_string(),
        "seek" => {
            let target_sec = value.unwrap_or(0.0).max(0.0);
            format!(
                r#"(() => {{
                    const targetSec = {target_sec:.3};
                    const dur = (window.__amLightSpotifyPos && window.__amLightSpotifyPos.duration > 0)
                        ? window.__amLightSpotifyPos.duration
                        : 0;
                    const input = document.querySelector('[data-testid="playback-progressbar"] input[type="range"]');
                    if (input) {{
                        const maxVal = Number(input.max || dur || 1);
                        const v = maxVal > 1000 ? targetSec * 1000 : targetSec;
                        const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value')?.set;
                        if (setter) setter.call(input, String(Math.min(maxVal, Math.max(0, v))));
                        else input.value = String(Math.min(maxVal, Math.max(0, v)));
                        input.dispatchEvent(new Event('input', {{ bubbles: true }}));
                        input.dispatchEvent(new Event('change', {{ bubbles: true }}));
                        return "OK";
                    }}
                    const bar = document.querySelector('[data-testid="playback-progressbar"] [data-testid="progress-bar"]')
                        || document.querySelector('[data-testid="progress-bar"]');
                    if (bar && dur > 0) {{
                        const rect = bar.getBoundingClientRect();
                        const ratio = Math.min(1, Math.max(0, targetSec / dur));
                        const x = rect.left + rect.width * ratio;
                        const y = rect.top + rect.height / 2;
                        bar.dispatchEvent(new PointerEvent('pointerdown', {{ bubbles: true, clientX: x, clientY: y }}));
                        bar.dispatchEvent(new MouseEvent('mousedown', {{ bubbles: true, clientX: x, clientY: y }}));
                        bar.dispatchEvent(new PointerEvent('pointerup', {{ bubbles: true, clientX: x, clientY: y }}));
                        bar.dispatchEvent(new MouseEvent('mouseup', {{ bubbles: true, clientX: x, clientY: y }}));
                        bar.dispatchEvent(new MouseEvent('click', {{ bubbles: true, clientX: x, clientY: y }}));
                        return "OK";
                    }}
                    return "NO_BAR";
                }})()"#
            )
        }
        "volume" => {
            let v = value.unwrap_or_else(get_saved_volume).clamp(0.0, 1.0);
            format!(
                r#"(() => {{
                    const vol = {v:.3};
                    const input = document.querySelector('[data-testid="volume-bar"] input[type="range"]');
                    if (input) {{
                        const maxVal = Number(input.max || 1);
                        const scaled = maxVal > 1.5 ? Math.round(vol * maxVal) : vol;
                        const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value')?.set;
                        if (setter) setter.call(input, String(scaled));
                        else input.value = String(scaled);
                        input.dispatchEvent(new Event('input', {{ bubbles: true }}));
                        input.dispatchEvent(new Event('change', {{ bubbles: true }}));
                        return "OK";
                    }}
                    const bar = document.querySelector('[data-testid="volume-bar"] [data-testid="progress-bar"]');
                    if (bar) {{
                        const rect = bar.getBoundingClientRect();
                        const x = rect.left + rect.width * vol;
                        const y = rect.top + rect.height / 2;
                        bar.dispatchEvent(new PointerEvent('pointerdown', {{ bubbles: true, clientX: x, clientY: y }}));
                        bar.dispatchEvent(new PointerEvent('pointerup', {{ bubbles: true, clientX: x, clientY: y }}));
                        bar.dispatchEvent(new MouseEvent('click', {{ bubbles: true, clientX: x, clientY: y }}));
                        return "OK";
                    }}
                    return "NO_VOL";
                }})()"#
            )
        }
        _ => "(() => 'OK')()".to_string(),
    };

    let res = cdp_eval_on_port(port, &js, false).await?;
    if res.as_str() == Some("NO_BTN") && matches!(act, "next" | "prev" | "previous") {
        // Fallback to stepping through our local queue if skip button isn't enabled on single-track page.
        let next_step = {
            let Ok(mut g) = RUNTIME.lock() else {
                return Ok(());
            };
            if g.queue.len() > 1 {
                let target_i = if act == "next" {
                    (g.queue_index + 1) % g.queue.len()
                } else if g.queue_index == 0 {
                    g.queue.len() - 1
                } else {
                    g.queue_index - 1
                };
                g.queue_index = target_i;
                let cid = spotify_api::strip_sp_prefix(&g.queue[target_i].id).to_string();
                if !cid.is_empty() { Some(cid) } else { None }
            } else {
                None
            }
        };
        if let Some(cid) = next_step {
            let _ = play_track_via_cdp_fallback(port, &cid).await;
        }
    }
    Ok(())
}

pub async fn control(
    action: &str,
    value: Option<f64>,
    bearer_token: Option<&str>,
) -> Result<SmtcState, String> {
    let act = action.trim().to_ascii_lowercase();
    if act == "volume" {
        if let Some(v) = value {
            set_saved_volume(v);
        }
    }

    let (port, cached_dev_id) = {
        let mut g = RUNTIME.lock().map_err(|_| "Spotify 运行时锁异常".to_string())?;
        if matches!(act.as_str(), "seek" | "next" | "prev" | "previous" | "stop") {
            g.pause_latch.reset();
        }
        (g.cdp_port, g.device_id.clone())
    };
    if port == 0 {
        return Err("Spotify 网页引擎尚未启动".to_string());
    }

    let mut handled_by_connect = false;
    if let Some(tok) = resolve_effective_token(bearer_token) {
        let dev_id = if let Some(id) = cached_dev_id {
            Some(id)
        } else {
            resolve_connect_device(&tok).await.map(|(id, _)| id)
        };
        if spotify_api::connect_control(&tok, dev_id.as_deref(), &act, value)
            .await
            .is_ok()
        {
            handled_by_connect = true;
        }
    }

    if !handled_by_connect {
        control_via_cdp_dom(port, &act, value).await?;
    }

    let wait_ms = if matches!(act.as_str(), "volume" | "seek") {
        80
    } else {
        150
    };
    tokio::time::sleep(Duration::from_millis(wait_ms)).await;
    let st = poll_and_sync_state().await?;
    wake_ui();
    Ok(st)
}

// ============================================================================
// Persistent Reusable RFC 6455 Local WebSocket CDP Client (Zero TIME_WAIT!)
// ============================================================================

async fn find_spotify_tab_ws_url(port: u16) -> Result<String, String> {
    let url = format!("http://127.0.0.1:{port}/json");
    let resp = SPOTIFY_CDP_HTTP
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Spotify CDP 端口不可达: {e}"))?;
    let tabs: Vec<Value> = resp
        .json()
        .await
        .map_err(|e| format!("解析 Spotify CDP 页面列表失败: {e}"))?;

    for tab in &tabs {
        if tab.get("type").and_then(Value::as_str) == Some("page") {
            let turl = tab.get("url").and_then(Value::as_str).unwrap_or_default();
            if turl.contains("open.spotify.com") || turl.contains("accounts.spotify.com") {
                if let Some(ws) = tab.get("webSocketDebuggerUrl").and_then(Value::as_str) {
                    return Ok(ws.to_string());
                }
            }
        }
    }
    for tab in &tabs {
        if tab.get("type").and_then(Value::as_str) == Some("page") {
            if let Some(ws) = tab.get("webSocketDebuggerUrl").and_then(Value::as_str) {
                return Ok(ws.to_string());
            }
        }
    }
    Err("未找到已打开的 Spotify 网页标签".to_string())
}

struct CdpSession {
    port: u16,
    hooks_installed: bool,
    reader: tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: tokio::net::tcp::OwnedWriteHalf,
}

static CDP_SESSION: Lazy<tokio::sync::Mutex<Option<CdpSession>>> =
    Lazy::new(|| tokio::sync::Mutex::new(None));

impl CdpSession {
    async fn connect(port: u16, ws_url: String) -> Result<Self, String> {
        let stripped = ws_url
            .strip_prefix("ws://")
            .ok_or_else(|| format!("不支持的 CDP WebSocket 地址: {ws_url}"))?;
        let (host_port, path) = stripped
            .split_once('/')
            .ok_or_else(|| "无效的 CDP WebSocket 路径".to_string())?;

        let mut stream =
            tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(host_port))
                .await
                .map_err(|_| "连接 Spotify Edge CDP 超时".to_string())?
                .map_err(|e| format!("连接 Spotify Edge CDP 失败: {e}"))?;
        let _ = stream.set_nodelay(true);

        let ws_key = general_purpose::STANDARD.encode(b"amlight-sp-cdp!!");
        let req = format!(
            "GET /{path} HTTP/1.1\r\nHost: {host_port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(req.as_bytes())
            .await
            .map_err(|e| format!("CDP 握手发送失败: {e}"))?;

        let (read_half, writer) = stream.into_split();
        let mut reader = tokio::io::BufReader::with_capacity(2048, read_half);
        let mut hdr_buf = Vec::with_capacity(512);
        loop {
            let mut line = Vec::with_capacity(128);
            let n = tokio::time::timeout(
                Duration::from_secs(3),
                tokio::io::AsyncBufReadExt::read_until(&mut reader, b'\n', &mut line),
            )
            .await
            .map_err(|_| "CDP 握手读取超时".to_string())?
            .map_err(|e| format!("CDP 握手读取失败: {e}"))?;
            if n == 0 {
                break;
            }
            hdr_buf.extend_from_slice(&line);
            if hdr_buf.ends_with(b"\r\n\r\n") || hdr_buf.len() > 8192 {
                break;
            }
        }
        let hdr_str = String::from_utf8_lossy(&hdr_buf);
        if !hdr_str.contains("101") {
            return Err(format!(
                "CDP 握手被拒绝: {}",
                hdr_str.lines().next().unwrap_or("")
            ));
        }

        if let Ok(mut g) = RUNTIME.lock() {
            g.last_ws_url = Some(ws_url);
        }

        Ok(Self {
            port,
            hooks_installed: false,
            reader,
            writer,
        })
    }

    async fn send_command(
        &mut self,
        method: &str,
        params: Value,
        timeout_sec: u64,
    ) -> Result<Value, String> {
        let id = CDP_CMD_ID.fetch_add(1, Ordering::Relaxed);
        let msg = json!({
            "id": id,
            "method": method,
            "params": params
        })
        .to_string();

        ws_write_frame(&mut self.writer, 0x81, msg.as_bytes()).await?;

        let deadline = Instant::now() + Duration::from_secs(timeout_sec);
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(format!("Spotify CDP 命令超时 ({method})"));
            }
            let frame_txt = tokio::time::timeout(
                rem,
                ws_read_text_with_pong(&mut self.reader, &mut self.writer),
            )
            .await
            .map_err(|_| format!("Spotify CDP 响应超时 ({method})"))??;
            let Ok(resp) = serde_json::from_str::<Value>(&frame_txt) else {
                continue;
            };
            if resp.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(err_msg) = resp.pointer("/error/message").and_then(Value::as_str) {
                return Err(format!("Spotify CDP 异常: {err_msg}"));
            }
            return Ok(resp.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn install_hooks_if_needed(&mut self) -> Result<(), String> {
        if self.hooks_installed {
            return Ok(());
        }
        let _ = self.send_command("Page.enable", json!({}), 4).await;
        let _ = self
            .send_command(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": SPOTIFY_HOOK_SCRIPT }),
                4,
            )
            .await;
        let _ = self.eval_raw(SPOTIFY_HOOK_SCRIPT, false).await;
        self.hooks_installed = true;
        Ok(())
    }

    async fn eval_raw(&mut self, expression: &str, await_promise: bool) -> Result<Value, String> {
        let timeout_sec = if await_promise { 8 } else { 4 };
        let res = self
            .send_command(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": await_promise
                }),
                timeout_sec,
            )
            .await?;
        if let Some(ex) = res.pointer("/exceptionDetails/text").and_then(Value::as_str) {
            return Err(format!("Spotify JS 异常: {ex}"));
        }
        Ok(res.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }
}

async fn ensure_hooks_installed(port: u16) -> Result<(), String> {
    let mut guard = CDP_SESSION.lock().await;
    if let Some(ref mut sess) = *guard {
        if sess.port == port {
            if sess.install_hooks_if_needed().await.is_ok() {
                return Ok(());
            }
        }
        *guard = None;
    }
    let ws_url = find_spotify_tab_ws_url(port).await?;
    let mut sess = CdpSession::connect(port, ws_url).await?;
    sess.install_hooks_if_needed().await?;
    *guard = Some(sess);
    Ok(())
}

async fn cdp_send_on_port(
    port: u16,
    method: &str,
    params: Value,
    timeout_sec: u64,
) -> Result<Value, String> {
    let mut guard = CDP_SESSION.lock().await;
    if let Some(ref mut sess) = *guard {
        if sess.port == port {
            let _ = sess.install_hooks_if_needed().await;
            match sess.send_command(method, params.clone(), timeout_sec).await {
                Ok(v) => return Ok(v),
                Err(e) if e.starts_with("Spotify CDP 异常:") => return Err(e),
                Err(_) => *guard = None,
            }
        } else {
            *guard = None;
        }
    }

    let ws_url = find_spotify_tab_ws_url(port).await?;
    let mut sess = CdpSession::connect(port, ws_url).await?;
    let _ = sess.install_hooks_if_needed().await;
    match sess.send_command(method, params, timeout_sec).await {
        Ok(v) => {
            *guard = Some(sess);
            Ok(v)
        }
        Err(e) => {
            if e.starts_with("Spotify CDP 异常:") {
                *guard = Some(sess);
            }
            Err(e)
        }
    }
}

async fn cdp_eval_on_port(
    port: u16,
    expression: &str,
    await_promise: bool,
) -> Result<Value, String> {
    let mut guard = CDP_SESSION.lock().await;
    if let Some(ref mut sess) = *guard {
        if sess.port == port {
            let _ = sess.install_hooks_if_needed().await;
            match sess.eval_raw(expression, await_promise).await {
                Ok(v) => return Ok(v),
                Err(e) if e.starts_with("Spotify JS 异常:") => return Err(e),
                Err(_) => *guard = None,
            }
        } else {
            *guard = None;
        }
    }

    let ws_url = find_spotify_tab_ws_url(port).await?;
    let mut sess = CdpSession::connect(port, ws_url).await?;
    let _ = sess.install_hooks_if_needed().await;
    match sess.eval_raw(expression, await_promise).await {
        Ok(v) => {
            *guard = Some(sess);
            Ok(v)
        }
        Err(e) => {
            if e.starts_with("Spotify JS 异常:") {
                *guard = Some(sess);
            }
            Err(e)
        }
    }
}

/// Builds a masked client-to-server RFC 6455 WebSocket frame.
fn build_masked_ws_frame(first_byte: u8, payload: &[u8]) -> Vec<u8> {
    let mask = [0x37u8, 0xFA, 0x21, 0x9C];
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(first_byte);
    let n = payload.len();
    if n < 126 {
        frame.push(0x80 | (n as u8));
    } else if n < 65536 {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(n as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (i, &b) in payload.iter().enumerate() {
        frame.push(b ^ mask[i & 3]);
    }
    frame
}

async fn ws_write_frame<W: AsyncWriteExt + Unpin>(
    stream: &mut W,
    first_byte: u8,
    payload: &[u8],
) -> Result<(), String> {
    let frame = build_masked_ws_frame(first_byte, payload);
    stream
        .write_all(&frame)
        .await
        .map_err(|e| format!("CDP 发送失败: {e}"))
}

async fn ws_read_text_with_pong<R, W>(reader: &mut R, writer: &mut W) -> Result<String, String>
where
    R: AsyncReadExt + Unpin,
    W: AsyncWriteExt + Unpin,
{
    let mut acc = Vec::new();
    loop {
        let mut hdr = [0u8; 2];
        reader
            .read_exact(&mut hdr)
            .await
            .map_err(|e| format!("CDP 读取帧头失败: {e}"))?;
        let fin = (hdr[0] & 0x80) != 0;
        let opcode = hdr[0] & 0x0F;
        let masked = (hdr[1] & 0x80) != 0;
        let mut len = (hdr[1] & 0x7F) as u64;
        if len == 126 {
            let mut ext = [0u8; 2];
            reader
                .read_exact(&mut ext)
                .await
                .map_err(|e| format!("CDP 长度读取失败: {e}"))?;
            len = u16::from_be_bytes(ext) as u64;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            reader
                .read_exact(&mut ext)
                .await
                .map_err(|e| format!("CDP 长度读取失败: {e}"))?;
            len = u64::from_be_bytes(ext);
        }
        let mut mask_key = [0u8; 4];
        if masked {
            reader
                .read_exact(&mut mask_key)
                .await
                .map_err(|e| format!("CDP 掩码读取失败: {e}"))?;
        }
        let mut buf = vec![0u8; (len as usize).min(4 * 1024 * 1024)];
        if !buf.is_empty() {
            reader
                .read_exact(&mut buf)
                .await
                .map_err(|e| format!("CDP 载荷读取失败: {e}"))?;
        }
        if masked {
            for (i, b) in buf.iter_mut().enumerate() {
                *b ^= mask_key[i & 3];
            }
        }
        match opcode {
            0x8 => return Err("CDP 连接已关闭".to_string()),
            0x9 => {
                let _ = ws_write_frame(writer, 0x8A, &buf).await;
                continue;
            }
            0xA => continue,
            _ => {
                acc.extend_from_slice(&buf);
                if fin {
                    return Ok(String::from_utf8_lossy(&acc).to_string());
                }
            }
        }
    }
}

/// Sends a synchronous, bounded-timeout CDP `Browser.close` over raw local loopback TCP so
/// `shutdown()` cleanly closes Edge regardless of whether a Tokio runtime is active.
fn try_send_cdp_browser_close_sync(port: u16, fallback_ws_url: Option<&str>) {
    let ws_url = fetch_browser_ws_url_sync(port).or_else(|| fallback_ws_url.map(str::to_string));
    let Some(ws) = ws_url else {
        return;
    };
    let Some(stripped) = ws.strip_prefix("ws://") else {
        return;
    };
    let Some((host_port, path)) = stripped.split_once('/') else {
        return;
    };
    let Ok(addr) = host_port.parse::<SocketAddr>() else {
        return;
    };
    let Ok(mut stream) = StdTcpStream::connect_timeout(&addr, Duration::from_millis(300)) else {
        return;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));

    let ws_key = general_purpose::STANDARD.encode(b"amlight-sp-quit!");
    let req = format!(
        "GET /{path} HTTP/1.1\r\nHost: {host_port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return;
    }
    let mut hdr_buf = [0u8; 1024];
    let n = stream.read(&mut hdr_buf).unwrap_or(0);
    if n == 0 || !String::from_utf8_lossy(&hdr_buf[..n]).contains("101") {
        return;
    }
    let close_cmd = r#"{"id":999999,"method":"Browser.close","params":{}}"#;
    let frame = build_masked_ws_frame(0x81, close_cmd.as_bytes());
    let _ = stream.write_all(&frame);
    let _ = stream.flush();
}

fn fetch_browser_ws_url_sync(port: u16) -> Option<String> {
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().ok()?;
    let mut stream = StdTcpStream::connect_timeout(&addr, Duration::from_millis(250)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let req = format!(
        "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut resp = Vec::with_capacity(1024);
    let _ = stream.read_to_end(&mut resp);
    let txt = String::from_utf8_lossy(&resp);
    let (_, body) = txt.split_once("\r\n\r\n")?;
    let val: Value = serde_json::from_str(body).ok()?;
    val.get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .map(str::to_string)
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_launch_args_preserve_widevine_and_isolate_profile() {
        let profile = PathBuf::from(r"C:\Users\Test\AppData\Local\AMLight\spotify_edge_profile");
        let hidden_args = build_edge_launch_args(&profile, 54321, SPOTIFY_WEB_URL, false);
        let visible_args = build_edge_launch_args(&profile, 54321, SPOTIFY_WEB_URL, true);

        // Must preserve Widevine CDM: NEVER pass windowless browser flag or --disable-component-update!
        let forbidden_windowless_flag = concat!("--head", "less");
        for args in [&hidden_args, &visible_args] {
            assert!(!args.iter().any(|a| a.contains(forbidden_windowless_flag)));
            assert!(!args.iter().any(|a| a.contains("--disable-component-update")));
            assert!(args.iter().any(|a| a.contains("spotify_edge_profile")));
            assert!(args.iter().any(|a| a == "--remote-debugging-port=54321"));
            assert!(args.iter().any(|a| a == "--app=https://open.spotify.com"));
            assert!(args
                .iter()
                .any(|a| a == "--autoplay-policy=no-user-gesture-required"));
            assert!(args
                .iter()
                .any(|a| a == &format!("--disk-cache-size={SPOTIFY_DISK_CACHE_BYTES}")));
            assert!(args
                .iter()
                .any(|a| a == &format!("--media-cache-size={SPOTIFY_MEDIA_CACHE_BYTES}")));
        }

        assert!(hidden_args
            .iter()
            .any(|a| a == "--window-position=-2400,-2400"));
        assert!(!visible_args
            .iter()
            .any(|a| a.starts_with("--window-position=")));
    }

    #[test]
    fn hook_script_covers_fetch_xhr_and_mediasession_position() {
        assert!(SPOTIFY_HOOK_SCRIPT.contains("window.fetch"));
        assert!(SPOTIFY_HOOK_SCRIPT.contains("XMLHttpRequest.prototype.setRequestHeader"));
        assert!(SPOTIFY_HOOK_SCRIPT.contains("__amLightSpotifyToken"));
        assert!(SPOTIFY_HOOK_SCRIPT.contains("setPositionState"));
        assert!(SPOTIFY_HOOK_SCRIPT.contains("__amLightSpotifyPos"));
    }

    #[test]
    fn parse_media_session_poll_state_and_extrapolation() {
        let queue = vec![AgentTrackInput {
            id: "sp:4cOdK2wGLETKBW3PvgPWqT".to_string(),
            catalog_id: Some("4cOdK2wGLETKBW3PvgPWqT".to_string()),
            kind: Some("sp-song".to_string()),
            name: "Never Gonna Give You Up".to_string(),
            artist_name: "Rick Astley".to_string(),
            album_name: "Whenever You Need Somebody".to_string(),
            duration_sec: 213.5,
            artwork_url: Some("https://i.scdn.co/image/fallback".to_string()),
            audio_traits: Vec::new(),
        }];

        let tok = "BQD0123456789abcdefghijklmnopqrstuvwxyzABCDEFGH";
        let poll_json = json!({
            "ready": true,
            "loggedIn": true,
            "token": tok,
            "playbackState": "playing",
            "title": "Never Gonna Give You Up",
            "artist": "Rick Astley",
            "album": "",
            "artwork": "https://i.scdn.co/image/live640",
            "trackId": "",
            "pos": 42.0,
            "dur": 213.5,
            "rate": 1.0,
            "posAgeMs": 500.0,
            "domPosText": "0:42",
            "domDurText": "3:33",
            "domPlaying": true,
            "volume": 0.65
        });

        let parsed = parse_media_session_poll_json(&poll_json, &queue, Some("Web Player (Edge)"));
        assert!(parsed.ready);
        assert!(parsed.logged_in);
        assert_eq!(parsed.captured_token.as_deref(), Some(tok));
        assert!(parsed.state.active);
        assert_eq!(parsed.state.status, "Playing");
        assert_eq!(parsed.state.backend_mode, "spotify");
        assert_eq!(parsed.state.app_id, "AMLight.SpotifyWeb");
        // Queue matched by title+artist filled in canonical sp: ID and album!
        assert_eq!(
            parsed.state.adam_id.as_deref(),
            Some("sp:4cOdK2wGLETKBW3PvgPWqT")
        );
        assert_eq!(parsed.state.album, "Whenever You Need Somebody");
        assert_eq!(
            parsed.state.artwork_url.as_deref(),
            Some("https://i.scdn.co/image/live640")
        );
        // Position extrapolated by 500ms * 1.0 = 42.5s
        assert!((parsed.state.position_sec - 42.5).abs() < 0.01);
        assert!((parsed.state.duration_sec - 213.5).abs() < 0.01);
        assert_eq!(parsed.state.volume, Some(0.65));
        assert_eq!(
            parsed.state.audio_quality.as_deref(),
            Some("Spotify Connect · Web Player (Edge)")
        );

        // Fallback to DOM time strings when MediaSession position is absent.
        let dom_only_json = json!({
            "ready": true,
            "loggedIn": false,
            "token": "short",
            "playbackState": "none",
            "title": "Instant Crush",
            "artist": "Daft Punk",
            "album": "RAM",
            "artwork": "",
            "trackId": "2cGxRwrMyEAp8dEbuZaVv6",
            "pos": null,
            "dur": null,
            "domPosText": "1:05",
            "domDurText": "5:37",
            "domPlaying": false,
            "volume": 80
        });
        let parsed2 = parse_media_session_poll_json(&dom_only_json, &[], None);
        assert!(!parsed2.logged_in);
        assert!(parsed2.captured_token.is_none());
        assert_eq!(parsed2.state.status, "Paused");
        assert_eq!(parsed2.state.position_sec, 65.0);
        assert_eq!(parsed2.state.duration_sec, 337.0);
        assert_eq!(parsed2.state.volume, Some(0.8));
        assert_eq!(
            parsed2.state.adam_id.as_deref(),
            Some("sp:2cGxRwrMyEAp8dEbuZaVv6")
        );
    }

    #[test]
    fn parse_clock_time_and_device_preference() {
        assert_eq!(parse_clock_time_sec("0:42"), Some(42.0));
        assert_eq!(parse_clock_time_sec("3:33"), Some(213.0));
        assert_eq!(parse_clock_time_sec("1:02:03"), Some(3723.0));
        assert_eq!(parse_clock_time_sec("invalid"), None);

        let devices = vec![
            ("d1".to_string(), "iPhone".to_string(), true),
            ("d2".to_string(), "Web Player (Edge)".to_string(), false),
        ];
        assert_eq!(
            pick_preferred_connect_device(&devices),
            Some(("d2".to_string(), "Web Player (Edge)".to_string()))
        );
    }

    #[test]
    fn pause_latch_holds_extrapolated_position_and_clears_on_seek_resume_or_track_change() {
        let mut latch = SpotifyPauseLatch::default();
        let make_state = |id: &str, status: &str, pos: f64| SmtcState {
            active: true,
            title: format!("Track {id}"),
            artist: "Artist".to_string(),
            status: status.to_string(),
            position_sec: pos,
            duration_sec: 210.0,
            adam_id: Some(id.to_string()),
            backend_mode: "spotify".to_string(),
            ..SmtcState::default()
        };

        // 1. Playing poll extrapolated to 42.8s (e.g. raw_pos 41.0 + 1800ms age_ms)
        let mut s_play = make_state("sp:aaa", "Playing", 42.8);
        latch.apply(&mut s_play);
        assert!((s_play.position_sec - 42.8).abs() < 1e-9);

        // 2. Playing -> Paused where raw API position dropped age_ms back to 41.0s (lag 1.8s <= 2.5s)
        let mut s_pause1 = make_state("sp:aaa", "Paused", 41.0);
        latch.apply(&mut s_pause1);
        assert!(
            (s_pause1.position_sec - 42.8).abs() < 1e-9,
            "Playing -> Paused with <= 2.5s raw lag must latch 42.8s, got {}",
            s_pause1.position_sec
        );

        // 3. Subsequent paused polls with lagged 41.0s or tiny +0.15s jitter hold 42.8s
        let mut s_pause2 = make_state("sp:aaa", "Paused", 41.0);
        latch.apply(&mut s_pause2);
        assert!((s_pause2.position_sec - 42.8).abs() < 1e-9);

        let mut s_pause_jit = make_state("sp:aaa", "Paused", 42.95);
        latch.apply(&mut s_pause_jit);
        assert!((s_pause_jit.position_sec - 42.8).abs() < 1e-9);

        // 4. Genuine external backward seek (> 2.5s) updates cleanly
        let mut s_seek_back = make_state("sp:aaa", "Paused", 20.0);
        latch.apply(&mut s_seek_back);
        assert!((s_seek_back.position_sec - 20.0).abs() < 1e-9);

        // 5. Genuine forward seek while paused (> 0.25s) updates cleanly
        let mut s_seek_fwd = make_state("sp:aaa", "Paused", 60.0);
        latch.apply(&mut s_seek_fwd);
        assert!((s_seek_fwd.position_sec - 60.0).abs() < 1e-9);

        // 6. Track change clears latch immediately even if new track starts at 0.5s
        let mut s_new_track = make_state("sp:bbb", "Paused", 0.5);
        latch.apply(&mut s_new_track);
        assert!((s_new_track.position_sec - 0.5).abs() < 1e-9);

        // 7. Resume clears latched_paused_pos_sec
        let mut s_resume = make_state("sp:bbb", "Playing", 1.2);
        latch.apply(&mut s_resume);
        assert!((s_resume.position_sec - 1.2).abs() < 1e-9);
        assert!(latch.latched_paused_pos_sec.is_none());
    }
}
