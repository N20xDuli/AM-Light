//! Centralized, isolation-policy-segmented `reqwest::Client` pools for AM-Light.
//!
//! Consolidates all production HTTP client builders into a single module while strictly
//! preserving isolation invariants:
//! - **Zero shared cookie jars**: every pool is stateless (no `.cookie_store(true)`).
//! - **Strict CDN zero-cookie isolation**: [`cdn_media`] is dedicated exclusively to audio/video/artwork
//!   CDN transfers and is never shared with authenticated API pools.
//! - **Localhost CDP isolation**: [`local_cdp`] explicitly sets `.no_proxy()` so system proxies never
//!   intercept `127.0.0.1` Edge/Chrome DevTools RPC calls.
//! - **Manual redirect pools**: [`browser_no_redirect`] and [`listen_together_no_redirect`] disable
//!   automatic redirects for QR-login cookie capture and short-link resolution.

use once_cell::sync::Lazy;
use std::sync::OnceLock;
use std::time::Duration;

pub const CHROME_DESKTOP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
pub const SPOTIFY_EDGE_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36 Edg/141.0.0.0";
const LISTEN_TOGETHER_DESKTOP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 NeteaseMusicDesktop/3.0.18.203152";
const LISTEN_TOGETHER_IOS_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148";

static BROWSER_API_POOL: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(24)
        .tcp_nodelay(true)
        .user_agent(CHROME_DESKTOP_UA)
        .build()
        .expect("browser api http client")
});

static BROWSER_NO_REDIRECT_POOL: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .tcp_nodelay(true)
        .user_agent(CHROME_DESKTOP_UA)
        .build()
        .expect("browser no-redirect http client")
});

static SPOTIFY_API_POOL: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(18))
        .pool_max_idle_per_host(16)
        .tcp_nodelay(true)
        .user_agent(SPOTIFY_EDGE_UA)
        .build()
        .expect("spotify api http client")
});

/// Strictly isolated zero-cookie CDN pool for audio streams, motion artwork HLS/MP4, and media downloads.
static CDN_MEDIA_POOL: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(12)
        .tcp_nodelay(true)
        .user_agent(CHROME_DESKTOP_UA)
        .build()
        .expect("cdn media http client")
});

/// Strictly isolated zero-cookie Spotify CDN media pool (Edge UA, no session cookies).
static SPOTIFY_CDN_MEDIA_POOL: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(8)
        .tcp_nodelay(true)
        .user_agent(SPOTIFY_EDGE_UA)
        .build()
        .expect("spotify cdn http client")
});

static LOCAL_CDP_POOL: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .no_proxy()
        .build()
        .expect("local cdp http client")
});

static LONG_TRANSFER_POOL: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(6)
        .tcp_nodelay(true)
        .user_agent(CHROME_DESKTOP_UA)
        .build()
        .expect("long transfer http client")
});

static LOCAL_NAS_POOL: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(12)
        .tcp_nodelay(true)
        .user_agent(format!(
            "AM-Light/{} (Local-NAS-Client)",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .expect("local nas http client")
});

static LISTEN_TOGETHER_POOL: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(7))
        .pool_max_idle_per_host(12)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_nodelay(true)
        .user_agent(LISTEN_TOGETHER_DESKTOP_UA)
        .build()
        .expect("listen together http client")
});

static LISTEN_TOGETHER_NO_REDIRECT_POOL: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .tcp_nodelay(true)
        .user_agent(LISTEN_TOGETHER_IOS_UA)
        .build()
        .expect("listen together redirect client")
});

static UPDATER_POOL: OnceLock<reqwest::Client> = OnceLock::new();

#[inline]
pub fn browser_api() -> &'static reqwest::Client {
    &BROWSER_API_POOL
}

#[inline]
pub fn browser_no_redirect() -> &'static reqwest::Client {
    &BROWSER_NO_REDIRECT_POOL
}

#[inline]
pub fn spotify_api() -> &'static reqwest::Client {
    &SPOTIFY_API_POOL
}

/// Zero-cookie isolated CDN client for streaming media & motion artwork downloads.
#[inline]
pub fn cdn_media() -> &'static reqwest::Client {
    &CDN_MEDIA_POOL
}

/// Zero-cookie isolated Spotify CDN client for encrypted audio segment downloads.
#[inline]
pub fn spotify_cdn_media() -> &'static reqwest::Client {
    &SPOTIFY_CDN_MEDIA_POOL
}

/// Localhost-only (`.no_proxy()`) client for Edge/Chrome DevTools Protocol RPC.
#[inline]
pub fn local_cdp() -> &'static reqwest::Client {
    &LOCAL_CDP_POOL
}

#[inline]
pub fn long_transfer() -> &'static reqwest::Client {
    &LONG_TRANSFER_POOL
}

#[inline]
pub fn local_nas() -> &'static reqwest::Client {
    &LOCAL_NAS_POOL
}

#[inline]
pub fn listen_together_api() -> &'static reqwest::Client {
    &LISTEN_TOGETHER_POOL
}

#[inline]
pub fn listen_together_no_redirect() -> &'static reqwest::Client {
    &LISTEN_TOGETHER_NO_REDIRECT_POOL
}

pub fn updater_client() -> Result<&'static reqwest::Client, String> {
    if let Some(client) = UPDATER_POOL.get() {
        return Ok(client);
    }
    let built = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(4)
        .user_agent(format!("AM-Light/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;
    Ok(UPDATER_POOL.get_or_init(|| built))
}
