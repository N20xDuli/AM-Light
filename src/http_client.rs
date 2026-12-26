//! Centralized, isolation-policy-segmented `reqwest::Client` pools for AM-Light.
//!
//! Consolidates all production HTTP client builders into a single module while strictly
//! preserving isolation invariants:
//! - **Zero shared cookie jars**: every pool is stateless (no `.cookie_store(true)`).
//! - **Strict CDN zero-cookie isolation**: [`cdn_media`] is dedicated exclusively to audio/video/artwork
//!   CDN transfers and is never shared with authenticated API pools.
//! - **Localhost CDP isolation**: [`local_cdp`] explicitly sets `.no_proxy()` so system proxies never
//!   intercept `127.0.0.1` Edge/Chrome DevTools RPC calls.
//! - **Manual redirect pools**: [`browser_no_redirect`] and [`ProxyAwareClient::listen_together_no_redirect`] disable
//!   automatic redirects for QR-login cookie capture and short-link resolution.

use once_cell::sync::Lazy;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

pub const CHROME_DESKTOP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
pub const SPOTIFY_EDGE_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36 Edg/141.0.0.0";
const LISTEN_TOGETHER_DESKTOP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 NeteaseMusicDesktop/3.0.18.203152";
const LISTEN_TOGETHER_IOS_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148";

/// A dead HTTP/2 connection (sleep/resume, Wi-Fi or VPN switch) otherwise keeps absorbing every
/// request to its host until the request timeouts expire: hyper only drops it once a ping fails.
const H2_PING_INTERVAL: Duration = Duration::from_secs(6);
const H2_PING_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pool {
    BrowserApi,
    BrowserNoRedirect,
    SpotifyApi,
    /// Strictly isolated zero-cookie CDN pool for audio streams, motion artwork HLS/MP4, and media downloads.
    CdnMedia,
    /// Strictly isolated zero-cookie Spotify CDN media pool (Edge UA, no session cookies).
    SpotifyCdnMedia,
    LongTransfer,
    LocalNas,
    ListenTogether,
    ListenTogetherNoRedirect,
    Updater,
}

const POOL_COUNT: usize = Pool::Updater as usize + 1;

impl Pool {
    fn builder(self) -> reqwest::ClientBuilder {
        let b = reqwest::Client::builder()
            .http2_keep_alive_interval(H2_PING_INTERVAL)
            .http2_keep_alive_timeout(H2_PING_TIMEOUT)
            .http2_keep_alive_while_idle(true);
        match self {
            Self::BrowserApi => b
                .connect_timeout(Duration::from_secs(6))
                .timeout(Duration::from_secs(15))
                .pool_max_idle_per_host(24)
                .tcp_nodelay(true)
                .user_agent(CHROME_DESKTOP_UA),
            Self::BrowserNoRedirect => b
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(12))
                .tcp_nodelay(true)
                .user_agent(CHROME_DESKTOP_UA),
            Self::SpotifyApi => b
                .connect_timeout(Duration::from_secs(6))
                .timeout(Duration::from_secs(18))
                .pool_max_idle_per_host(16)
                .tcp_nodelay(true)
                .user_agent(SPOTIFY_EDGE_UA),
            Self::CdnMedia => b
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(Duration::from_secs(20))
                .pool_max_idle_per_host(12)
                .tcp_nodelay(true)
                .user_agent(CHROME_DESKTOP_UA),
            Self::SpotifyCdnMedia => b
                .connect_timeout(Duration::from_secs(6))
                .timeout(Duration::from_secs(20))
                .pool_max_idle_per_host(8)
                .tcp_nodelay(true)
                .user_agent(SPOTIFY_EDGE_UA),
            Self::LongTransfer => b
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(90))
                .pool_max_idle_per_host(6)
                .tcp_nodelay(true)
                .user_agent(CHROME_DESKTOP_UA),
            Self::LocalNas => b
                .connect_timeout(Duration::from_secs(8))
                .timeout(Duration::from_secs(20))
                .pool_max_idle_per_host(12)
                .tcp_nodelay(true)
                .user_agent(format!(
                    "AM-Light/{} (Local-NAS-Client)",
                    env!("CARGO_PKG_VERSION")
                )),
            Self::ListenTogether => b
                .timeout(Duration::from_secs(7))
                .pool_max_idle_per_host(12)
                .pool_idle_timeout(Duration::from_secs(90))
                .tcp_nodelay(true)
                .user_agent(LISTEN_TOGETHER_DESKTOP_UA),
            Self::ListenTogetherNoRedirect => b
                .timeout(Duration::from_secs(5))
                .redirect(reqwest::redirect::Policy::none())
                .tcp_nodelay(true)
                .user_agent(LISTEN_TOGETHER_IOS_UA),
            Self::Updater => b
                .connect_timeout(Duration::from_secs(10))
                .pool_max_idle_per_host(4)
                .user_agent(format!("AM-Light/{}", env!("CARGO_PKG_VERSION"))),
        }
    }

    /// The proxy address configured in Settings for this pool, if that switch is on.
    fn configured_proxy(self) -> Option<String> {
        let settings = NETWORK_PROXY_SETTINGS.read().ok()?;
        match self {
            Self::BrowserApi
            | Self::BrowserNoRedirect
            | Self::SpotifyApi
            | Self::CdnMedia
            | Self::SpotifyCdnMedia => settings
                .playback_enabled
                .then(|| settings.playback_url.clone()),
            Self::Updater => settings.update_enabled.then(|| settings.update_url.clone()),
            Self::LongTransfer
            | Self::LocalNas
            | Self::ListenTogether
            | Self::ListenTogetherNoRedirect => None,
        }
    }
}

static LOCAL_CDP_POOL: Lazy<Arc<reqwest::Client>> = Lazy::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .no_proxy()
        .build()
        .expect("local cdp http client")
        .into()
});

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkProxySettings {
    pub playback_enabled: bool,
    pub playback_url: String,
    pub update_enabled: bool,
    pub update_url: String,
}

/// How a pooled client reaches the network. A client is rebuilt when its route changes, because
/// `reqwest` reads the Windows proxy settings only once, while building.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Route {
    Configured(String),
    System(Arc<SystemProxy>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SystemProxy {
    enabled: bool,
    server: String,
    bypass: String,
}

struct PooledClient {
    route: Route,
    client: Arc<reqwest::Client>,
}

pub struct ProxyAwareClient(Pool);

impl ProxyAwareClient {
    pub const fn browser_api() -> Self {
        Self(Pool::BrowserApi)
    }

    pub const fn browser_no_redirect() -> Self {
        Self(Pool::BrowserNoRedirect)
    }

    pub const fn spotify_api() -> Self {
        Self(Pool::SpotifyApi)
    }

    pub const fn long_transfer() -> Self {
        Self(Pool::LongTransfer)
    }

    pub const fn local_nas() -> Self {
        Self(Pool::LocalNas)
    }

    pub const fn listen_together_api() -> Self {
        Self(Pool::ListenTogether)
    }

    pub const fn listen_together_no_redirect() -> Self {
        Self(Pool::ListenTogetherNoRedirect)
    }

    fn client(&self) -> Arc<reqwest::Client> {
        client_or_system_route(self.0)
    }

    pub fn get<U: reqwest::IntoUrl>(&self, url: U) -> reqwest::RequestBuilder {
        self.client().get(url)
    }

    pub fn post<U: reqwest::IntoUrl>(&self, url: U) -> reqwest::RequestBuilder {
        self.client().post(url)
    }

    pub fn request<U: reqwest::IntoUrl>(
        &self,
        method: reqwest::Method,
        url: U,
    ) -> reqwest::RequestBuilder {
        self.client().request(method, url)
    }
}

static NETWORK_PROXY_SETTINGS: Lazy<RwLock<NetworkProxySettings>> =
    Lazy::new(|| RwLock::new(NetworkProxySettings::default()));
static POOLS: [RwLock<Option<PooledClient>>; POOL_COUNT] =
    [const { RwLock::new(None) }; POOL_COUNT];

/// Replaces both independently configured routes after validating any enabled proxy address.
pub fn configure_network_proxies(settings: NetworkProxySettings) -> Result<(), String> {
    validate_network_proxies(&settings)?;

    let mut current = NETWORK_PROXY_SETTINGS
        .write()
        .map_err(|_| "网络代理设置锁已损坏".to_string())?;
    *current = settings;
    Ok(())
}

pub fn validate_network_proxies(settings: &NetworkProxySettings) -> Result<(), String> {
    proxy_for(settings.playback_enabled, &settings.playback_url)?;
    proxy_for(settings.update_enabled, &settings.update_url)?;
    Ok(())
}

fn proxy_for(enabled: bool, url: &str) -> Result<Option<reqwest::Proxy>, String> {
    if !enabled {
        return Ok(None);
    }
    let url = url.trim();
    if url.is_empty() {
        return Err(crate::i18n::translate_ui_text("请先填写代理服务器地址").into_owned());
    }
    let parsed = url::Url::parse(url).map_err(|e| {
        crate::i18n::translate_ui_text(&format!("代理服务器地址无效: {e}")).into_owned()
    })?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(
            crate::i18n::translate_ui_text("代理服务器地址仅支持 HTTP 或 HTTPS URL")
                .into_owned(),
        );
    }
    reqwest::Proxy::all(url)
        .map(Some)
        .map_err(|e| format!("代理服务器地址无效: {e}"))
}

/// Longest time a proxy switched on or off in Windows (or by a proxy app) goes unnoticed.
const SYSTEM_PROXY_TTL: Duration = Duration::from_secs(2);

static SYSTEM_PROXY: Mutex<Option<(Instant, Arc<SystemProxy>)>> = Mutex::new(None);

fn current_system_proxy() -> Arc<SystemProxy> {
    let mut cached = SYSTEM_PROXY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((read_at, proxy)) = cached.as_ref() {
        if read_at.elapsed() < SYSTEM_PROXY_TTL {
            return Arc::clone(proxy);
        }
    }
    let read = read_system_proxy();
    let proxy = match cached.take() {
        Some((_, old)) if *old == read => old,
        _ => Arc::new(read),
    };
    *cached = Some((Instant::now(), Arc::clone(&proxy)));
    proxy
}

/// Reads the values `reqwest` looks at when it resolves the system proxy.
#[cfg(target_os = "windows")]
fn read_system_proxy() -> SystemProxy {
    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const RRF_RT_REG_EXPAND_SZ: u32 = 0x0000_0004;
    const RRF_RT_REG_DWORD: u32 = 0x0000_0010;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            hkey: isize,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            val_type: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> i32;
    }

    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let subkey = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
    let read_string = |name: &str| -> String {
        let name = wide(name);
        let mut buf = vec![0u16; 1024];
        for _ in 0..2 {
            let mut len = (buf.len() * 2) as u32;
            let rc = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    subkey.as_ptr(),
                    name.as_ptr(),
                    RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                    std::ptr::null_mut(),
                    buf.as_mut_ptr().cast(),
                    &mut len,
                )
            };
            match rc {
                0 => {
                    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    return String::from_utf16_lossy(&buf[..end]);
                }
                // ERROR_MORE_DATA
                234 => buf.resize(len as usize / 2 + 1, 0),
                _ => break,
            }
        }
        String::new()
    };

    let mut enabled = 0u32;
    let mut len = 4u32;
    let name = wide("ProxyEnable");
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut enabled as *mut u32).cast(),
            &mut len,
        )
    };
    if rc != 0 || enabled == 0 {
        // The address stays behind when the switch is off; it only matters while it is on.
        return SystemProxy::default();
    }
    SystemProxy {
        enabled: true,
        server: read_string("ProxyServer"),
        bypass: read_string("ProxyOverride"),
    }
}

#[cfg(not(target_os = "windows"))]
fn read_system_proxy() -> SystemProxy {
    SystemProxy::default()
}

fn client_on_route(pool: Pool, route: Route) -> Result<Arc<reqwest::Client>, String> {
    let slot = &POOLS[pool as usize];
    if let Some(cached) = slot.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if cached.route == route {
            return Ok(Arc::clone(&cached.client));
        }
    }
    let mut slot = slot.write().unwrap_or_else(|e| e.into_inner());
    if let Some(cached) = slot.as_ref() {
        if cached.route == route {
            return Ok(Arc::clone(&cached.client));
        }
    }
    let mut builder = pool.builder();
    if let Route::Configured(url) = &route {
        if let Some(proxy) = proxy_for(true, url)? {
            builder = builder.proxy(proxy);
        }
    }
    let client = Arc::new(
        builder
            .build()
            .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?,
    );
    *slot = Some(PooledClient {
        route,
        client: Arc::clone(&client),
    });
    Ok(client)
}

fn client(pool: Pool) -> Result<Arc<reqwest::Client>, String> {
    let route = match pool.configured_proxy() {
        Some(url) => Route::Configured(url),
        None => Route::System(current_system_proxy()),
    };
    client_on_route(pool, route)
}

fn client_or_system_route(pool: Pool) -> Arc<reqwest::Client> {
    client(pool)
        .or_else(|_| client_on_route(pool, Route::System(current_system_proxy())))
        .expect("http client")
}

#[inline]
pub fn browser_api() -> Arc<reqwest::Client> {
    client_or_system_route(Pool::BrowserApi)
}

#[inline]
pub fn browser_no_redirect() -> Arc<reqwest::Client> {
    client_or_system_route(Pool::BrowserNoRedirect)
}

/// Zero-cookie isolated CDN client for streaming media & motion artwork downloads.
#[inline]
pub fn cdn_media() -> Arc<reqwest::Client> {
    client_or_system_route(Pool::CdnMedia)
}

/// Zero-cookie isolated Spotify CDN client for encrypted audio segment downloads.
#[inline]
pub fn spotify_cdn_media() -> Arc<reqwest::Client> {
    client_or_system_route(Pool::SpotifyCdnMedia)
}

/// Localhost-only (`.no_proxy()`) client for Edge/Chrome DevTools Protocol RPC.
#[inline]
pub fn local_cdp() -> Arc<reqwest::Client> {
    Arc::clone(&LOCAL_CDP_POOL)
}

#[inline]
pub fn long_transfer() -> Arc<reqwest::Client> {
    client_or_system_route(Pool::LongTransfer)
}

pub fn updater_client() -> Result<Arc<reqwest::Client>, String> {
    client(Pool::Updater)
}

/// Awaits `futs` concurrently on the current task and returns their outputs in order.
pub async fn join_ordered<F: std::future::Future>(
    futs: impl IntoIterator<Item = F>,
) -> Vec<F::Output> {
    let mut slots: Vec<(std::pin::Pin<Box<F>>, Option<F::Output>)> =
        futs.into_iter().map(|f| (Box::pin(f), None)).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (fut, out) in slots.iter_mut().filter(|(_, out)| out.is_none()) {
            match fut.as_mut().poll(cx) {
                std::task::Poll::Ready(v) => *out = Some(v),
                std::task::Poll::Pending => pending = true,
            }
        }
        if pending {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    slots.into_iter().filter_map(|(_, out)| out).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn serve_proxy_requests(listener: TcpListener, count: usize) -> Vec<String> {
        let mut requests = Vec::with_capacity(count);
        for _ in 0..count {
            let (mut stream, _) = listener.accept().await.expect("proxy accept");
            let mut request = [0u8; 4096];
            let read = stream.read(&mut request).await.expect("proxy request");
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await
                .expect("proxy response");
            requests.push(String::from_utf8_lossy(&request[..read]).to_string());
        }
        requests
    }

    struct ResetProxySettings;

    impl Drop for ResetProxySettings {
        fn drop(&mut self) {
            let _ = configure_network_proxies(NetworkProxySettings::default());
        }
    }

    #[tokio::test]
    async fn playback_and_update_requests_use_their_own_proxy_routes() {
        let _reset = ResetProxySettings;
        let playback_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("playback proxy listener");
        let update_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("update proxy listener");
        let playback_addr = playback_listener.local_addr().expect("playback address");
        let update_addr = update_listener.local_addr().expect("update address");
        let playback_task = tokio::spawn(serve_proxy_requests(playback_listener, 2));
        let update_task = tokio::spawn(serve_proxy_requests(update_listener, 1));

        configure_network_proxies(NetworkProxySettings {
            playback_enabled: true,
            playback_url: format!("http://{playback_addr}"),
            update_enabled: true,
            update_url: format!("http://{update_addr}"),
        })
        .expect("valid independent proxy routes");

        let playback_response = browser_api()
            .get("http://media.invalid/song")
            .send()
            .await
            .expect("playback proxy response");
        assert!(playback_response.status().is_success());
        let audio_response = cdn_media()
            .get("http://audio.invalid/stream")
            .send()
            .await
            .expect("audio proxy response");
        assert!(audio_response.status().is_success());
        let update_response = updater_client()
            .expect("updater client")
            .get("http://updates.invalid/release")
            .send()
            .await
            .expect("update proxy response");
        assert!(update_response.status().is_success());
        let update_client_before_playback_change = updater_client().expect("cached updater client");
        configure_network_proxies(NetworkProxySettings {
            playback_enabled: false,
            playback_url: format!("http://{playback_addr}"),
            update_enabled: true,
            update_url: format!("http://{update_addr}"),
        })
        .expect("disable playback proxy without changing the update route");
        let update_client_after_playback_change =
            updater_client().expect("reused updater client");
        assert!(Arc::ptr_eq(
            &update_client_before_playback_change,
            &update_client_after_playback_change
        ));

        let playback_requests = playback_task.await.expect("playback proxy task");
        let update_requests = update_task.await.expect("update proxy task");
        assert!(playback_requests[0].starts_with("GET http://media.invalid/song "));
        assert!(playback_requests[1].starts_with("GET http://audio.invalid/stream "));
        assert!(update_requests[0].starts_with("GET http://updates.invalid/release "));

        let invalid = NetworkProxySettings {
            playback_enabled: true,
            playback_url: "file:///proxy".to_string(),
            update_enabled: false,
            update_url: String::new(),
        };
        assert!(validate_network_proxies(&invalid).is_err());
    }

    #[test]
    fn switching_the_windows_proxy_rebuilds_only_clients_that_use_it() {
        let off = Route::System(Arc::new(SystemProxy::default()));
        let on = Route::System(Arc::new(SystemProxy {
            enabled: true,
            server: "127.0.0.1:7890".to_string(),
            bypass: "localhost;<local>".to_string(),
        }));
        let same_as_off = Route::System(Arc::new(SystemProxy::default()));

        let first = client_on_route(Pool::LongTransfer, off).expect("direct client");
        let reused = client_on_route(Pool::LongTransfer, same_as_off.clone()).expect("reused");
        assert!(Arc::ptr_eq(&first, &reused));
        let switched = client_on_route(Pool::LongTransfer, on).expect("proxied client");
        assert!(!Arc::ptr_eq(&first, &switched));
        let back = client_on_route(Pool::LongTransfer, same_as_off).expect("direct again");
        assert!(!Arc::ptr_eq(&switched, &back));

        let configured = Route::Configured("http://127.0.0.1:9".to_string());
        let fixed = client_on_route(Pool::SpotifyCdnMedia, configured.clone()).expect("fixed");
        let fixed_again = client_on_route(Pool::SpotifyCdnMedia, configured).expect("fixed");
        assert!(Arc::ptr_eq(&fixed, &fixed_again));
    }
}
