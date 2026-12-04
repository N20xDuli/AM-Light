//! Clean-room Spotify Web Player authentication, DPAPI cookie vault, RFC 6238 TOTP
//! token renewal, `client-token` management, and single-flight user/guest identity cache.

use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SPOTIFY_WEB_ORIGIN: &str = "https://open.spotify.com";
pub const SPOTIFY_LOGIN_URL: &str =
    "https://accounts.spotify.com/login?continue=https%3A%2F%2Fopen.spotify.com%2F";
pub const SPOTIFY_API_TOKEN_URL: &str = "https://open.spotify.com/api/token";
pub const SPOTIFY_SERVER_TIME_URL: &str = "https://open.spotify.com/api/server-time";
pub const SPOTIFY_CLIENT_TOKEN_URL: &str = "https://clienttoken.spotify.com/v1/clienttoken";

pub const SPOTIFY_WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36 Edg/141.0.0.0";
const SPOTIFY_CLIENT_VERSION: &str = "1.3.8.509.g26b6eac7300d";

const RENEW_AHEAD_SECS: u64 = 120;
const HELD_UNTIL_SECS: u64 = 5;
const DPAPI_FILE_MAGIC: &[u8; 6] = b"AMLSP1";

static AUTH_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(12))
        .pool_max_idle_per_host(8)
        .tcp_nodelay(true)
        .user_agent(SPOTIFY_WEB_UA)
        .build()
        .expect("spotify auth http client")
});

static CLIENT_TOKEN_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(4)
        .tcp_nodelay(true)
        .user_agent(SPOTIFY_WEB_UA)
        .build()
        .expect("spotify clienttoken http client")
});

/// Monotonically incremented on every sign-out so an in-flight renewal started
/// before logout can never restore stale credentials.
static COOKIE_EPOCH: AtomicU64 = AtomicU64::new(1);
static TMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);

// ============================================================================
// Public Types
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SpotifyIdentity {
    pub access_token: String,
    pub client_token: String,
    pub expires_at_unix: u64,
    pub is_anonymous: bool,
    pub client_id: String,
}

impl SpotifyIdentity {
    #[inline]
    pub fn is_valid_user(&self) -> bool {
        !self.access_token.is_empty() && !self.is_anonymous
    }

    #[inline]
    pub fn secs_remaining(&self, now_unix: u64) -> u64 {
        self.expires_at_unix.saturating_sub(now_unix)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedSpotifyCredential {
    Cookie(String),
    BearerToken(String),
    Invalid,
}

/// Optional async fallback hook registered by `spotify_player` for refreshing
/// cookies/token via brief zero-render Edge execution if Spotify rotates the TOTP
/// scheme before bundle parsing updates.
pub type EdgeRefreshFuture = Pin<Box<dyn Future<Output = Result<(SpotifyIdentity, Option<String>), String>> + Send>>;
pub type EdgeRefreshHook = fn() -> EdgeRefreshFuture;

static EDGE_REFRESH_HOOK: Lazy<RwLock<Option<EdgeRefreshHook>>> = Lazy::new(|| RwLock::new(None));

pub fn register_edge_refresh_hook(hook: EdgeRefreshHook) {
    if let Ok(mut g) = EDGE_REFRESH_HOOK.write() {
        *g = Some(hook);
    }
}

// ============================================================================
// Pure-Rust RFC 3174 SHA-1, RFC 2104 HMAC-SHA1, and RFC 4226 / 6238 TOTP
// ============================================================================

/// Pure-Rust RFC 3174 SHA-1 digest (zero external crates).
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in msg.chunks_exact(64) {
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let off = i * 4;
            *word = u32::from_be_bytes([
                chunk[off],
                chunk[off + 1],
                chunk[off + 2],
                chunk[off + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// Pure-Rust RFC 2104 HMAC-SHA1.
pub fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    let mut block_key = [0u8; 64];
    if key.len() > 64 {
        let digest = sha1(key);
        block_key[..20].copy_from_slice(&digest);
    } else {
        block_key[..key.len()].copy_from_slice(key);
    }

    let mut inner = Vec::with_capacity(64 + message.len());
    for &b in &block_key {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(message);
    let inner_hash = sha1(&inner);

    let mut outer = [0u8; 64 + 20];
    for i in 0..64 {
        outer[i] = block_key[i] ^ 0x5C;
    }
    outer[64..].copy_from_slice(&inner_hash);
    sha1(&outer)
}

/// RFC 4226 6-digit HOTP over HMAC-SHA1.
pub fn hotp_6(key: &[u8], counter: u64) -> String {
    let mac = hmac_sha1(key, &counter.to_be_bytes());
    let offset = (mac[19] & 0x0F) as usize;
    let bin_code = ((mac[offset] as u32 & 0x7F) << 24)
        | ((mac[offset + 1] as u32) << 16)
        | ((mac[offset + 2] as u32) << 8)
        | (mac[offset + 3] as u32);
    format!("{:06}", bin_code % 1_000_000)
}

/// RFC 6238 6-digit TOTP with a 30-second window.
pub fn totp_6(key: &[u8], unix_ms: i64) -> String {
    let step = unix_ms.max(0) as u64 / 30_000;
    hotp_6(key, step)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TotpSecretEntry {
    version: u32,
    secret_bytes: Vec<u8>,
}

/// Derives the Spotify Web Player TOTP HMAC key from a versioned raw secret byte slice
/// using the web player's index-XOR (`b ^ ((i % 33) + 9)`) decimal-string transform.
pub fn derive_spotify_totp_key(raw_secret: &[u8]) -> Vec<u8> {
    let mut digits = String::with_capacity(raw_secret.len() * 3);
    for (idx, &byte) in raw_secret.iter().enumerate() {
        let transformed = (byte as usize) ^ ((idx % 33) + 9);
        digits.push_str(&transformed.to_string());
    }
    digits.into_bytes()
}

fn builtin_totp_secrets() -> Vec<TotpSecretEntry> {
    vec![
        TotpSecretEntry {
            version: 61,
            secret_bytes: b",7/*F(\"rLJ2oxaKL^f+E1xvP@N".to_vec(),
        },
        TotpSecretEntry {
            version: 60,
            secret_bytes: b"OmE{ZA.J^\":0FG\\Uz?[@WW".to_vec(),
        },
        TotpSecretEntry {
            version: 59,
            secret_bytes: b"{iOFn;4}<1PFYKPV?5{%u14]M>/V0hDH".to_vec(),
        },
    ]
}

pub fn build_token_query(
    raw_secret: &[u8],
    version: u32,
    local_unix_ms: i64,
    server_unix_ms: i64,
) -> String {
    let key = derive_spotify_totp_key(raw_secret);
    let local_code = totp_6(&key, local_unix_ms);
    let server_code = totp_6(&key, server_unix_ms);
    format!(
        "reason=init&productType=web_player&totp={local_code}&totpServer={server_code}&totpVer={version}"
    )
}

// ============================================================================
// Locale & Data Directory Helpers
// ============================================================================

pub fn spotify_accept_language() -> &'static str {
    use crate::i18n::ResolvedLang;
    match crate::i18n::active_resolved_language() {
        ResolvedLang::ZhCn => "zh-CN,zh;q=0.9,en;q=0.8",
        ResolvedLang::ZhTw => "zh-TW,zh;q=0.9,en;q=0.8",
        ResolvedLang::Ja => "ja-JP,ja;q=0.9,en;q=0.8",
        ResolvedLang::Ko => "ko-KR,ko;q=0.9,en;q=0.8",
        ResolvedLang::En => "en-US,en;q=0.9",
    }
}

fn spotify_data_dir_readonly() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("AMLight")
}

pub fn spotify_data_dir() -> PathBuf {
    let dir = spotify_data_dir_readonly();
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn cookie_vault_path_readonly() -> PathBuf {
    spotify_data_dir_readonly().join("spotify_cookies.bin")
}

fn cookie_vault_path() -> PathBuf {
    spotify_data_dir().join("spotify_cookies.bin")
}

fn client_token_cache_path() -> PathBuf {
    spotify_data_dir().join("spotify_client_token.json")
}

fn device_id_path() -> PathBuf {
    spotify_data_dir().join("spotify_device_id.txt")
}

fn totp_cache_path() -> PathBuf {
    spotify_data_dir().join("spotify_totp_cache.json")
}

pub fn write_file_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let seq = TMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = target.with_extension(format!("sp.{seq}.tmp"));
    std::fs::write(&tmp, bytes).map_err(|e| format!("写入临时文件失败: {e}"))?;
    if std::fs::rename(&tmp, target).is_err() {
        let _ = std::fs::remove_file(target);
        if let Err(e) = std::fs::rename(&tmp, target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("替换目标文件失败: {e}"));
        }
    }
    Ok(())
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ============================================================================
// Credential Normalization (`sp_dc` Cookie vs Legacy Bearer Token)
// ============================================================================

/// Normalizes a pasted Spotify credential into either an `sp_dc` cookie header
/// (enabling automatic silent token renewal) or a legacy short-lived Bearer token.
pub fn parse_spotify_credential(raw: &str) -> ParsedSpotifyCredential {
    let mut s = raw
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '`' | ';'))
        .trim();
    if s.is_empty() {
        return ParsedSpotifyCredential::Invalid;
    }

    // Strip leading `Cookie:` header prefix if present.
    if s.len() > 7 && s.as_bytes()[..7].eq_ignore_ascii_case(b"cookie:") {
        s = s[7..].trim();
    }

    // Detect `sp_dc=...` inside a full cookie header or standalone pair.
    if s.contains("sp_dc=") {
        let mut pairs: Vec<String> = Vec::new();
        let mut has_sp_dc = false;
        for part in s.split(';') {
            let p = part.trim();
            if let Some((k, v)) = p.split_once('=') {
                let key = k.trim();
                let val = v.trim().trim_matches('"');
                if !key.is_empty()
                    && !val.is_empty()
                    && !val.chars().any(|c| c.is_control() || c.is_whitespace())
                {
                    if key.eq_ignore_ascii_case("sp_dc") && val.len() >= 24 {
                        has_sp_dc = true;
                    }
                    pairs.push(format!("{key}={val}"));
                }
            }
        }
        if has_sp_dc {
            return ParsedSpotifyCredential::Cookie(pairs.join("; "));
        }
        return ParsedSpotifyCredential::Invalid;
    }

    // Strip optional `Authorization:` / `Bearer ` prefix.
    if s.len() > 14 && s.as_bytes()[..14].eq_ignore_ascii_case(b"authorization:") {
        s = s[14..].trim();
    }
    let had_bearer_prefix = if s.len() > 7 && s.as_bytes()[..7].eq_ignore_ascii_case(b"bearer ") {
        s = s[7..].trim();
        true
    } else {
        false
    };
    s = s
        .trim_matches(|c| matches!(c, '"' | '\'' | '`' | ';'))
        .trim();

    if s.len() < 20 || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return ParsedSpotifyCredential::Invalid;
    }

    // Raw Spotify `sp_dc` values begin with `AQ` and exceed 80 chars, while Web Player
    // access tokens begin with `BQ` (or carry explicit `Bearer ` prefix).
    if !had_bearer_prefix && s.starts_with("AQ") && s.len() >= 80 {
        return ParsedSpotifyCredential::Cookie(format!("sp_dc={s}"));
    }

    ParsedSpotifyCredential::BearerToken(s.to_string())
}

// ============================================================================
// Windows DPAPI Cookie Vault
// ============================================================================

#[cfg(target_os = "windows")]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    if plain.is_empty() {
        return Err("待加密 Cookie 数据为空".to_string());
    }
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if let Err(e) = ok {
        return Err(format!("Windows DPAPI 加密失败: {e}"));
    }
    if out_blob.pbData.is_null() {
        return Err("Windows DPAPI 加密返回空缓冲区".to_string());
    }
    let sealed = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let v = slice.to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as *mut c_void)));
        v
    };
    Ok(sealed)
}

#[cfg(target_os = "windows")]
fn dpapi_unprotect(sealed: &[u8]) -> Result<Vec<u8>, String> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    if sealed.is_empty() {
        return Err("DPAPI 密文为空".to_string());
    }
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: sealed.len() as u32,
        pbData: sealed.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if let Err(e) = ok {
        return Err(format!("Windows DPAPI 解密失败: {e}"));
    }
    if out_blob.pbData.is_null() {
        if out_blob.cbData == 0 {
            return Ok(Vec::new());
        }
        return Err("Windows DPAPI 解密返回空缓冲区".to_string());
    }
    let plain = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let v = slice.to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as *mut c_void)));
        v
    };
    Ok(plain)
}

#[cfg(not(target_os = "windows"))]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    Ok(plain.to_vec())
}

#[cfg(not(target_os = "windows"))]
fn dpapi_unprotect(sealed: &[u8]) -> Result<Vec<u8>, String> {
    Ok(sealed.to_vec())
}

static COOKIE_VAULT_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

const SAVED_COOKIES_UNKNOWN: u8 = 0;
const SAVED_COOKIES_ABSENT: u8 = 1;
const SAVED_COOKIES_PRESENT: u8 = 2;

static SAVED_COOKIES_STATE: AtomicU8 = AtomicU8::new(SAVED_COOKIES_UNKNOWN);

pub fn current_cookie_epoch() -> u64 {
    COOKIE_EPOCH.load(Ordering::Acquire)
}

fn save_sealed_cookies_at(
    path: &Path,
    state: &AtomicU8,
    epoch_ref: &AtomicU64,
    epoch: u64,
    cookie_header: &str,
) -> Result<(), String> {
    let trimmed = cookie_header.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let _guard = COOKIE_VAULT_LOCK
        .lock()
        .map_err(|_| "Cookie 保险库锁异常".to_string())?;
    if epoch_ref.load(Ordering::Acquire) != epoch {
        return Ok(());
    }
    let sealed = dpapi_protect(trimmed.as_bytes())?;
    let mut blob = Vec::with_capacity(DPAPI_FILE_MAGIC.len() + sealed.len());
    blob.extend_from_slice(DPAPI_FILE_MAGIC);
    blob.extend_from_slice(&sealed);
    write_file_atomic(path, &blob)?;
    state.store(SAVED_COOKIES_PRESENT, Ordering::Release);
    Ok(())
}

pub fn save_sealed_cookies_for_epoch(epoch: u64, cookie_header: &str) -> Result<(), String> {
    save_sealed_cookies_at(
        &cookie_vault_path(),
        &SAVED_COOKIES_STATE,
        &COOKIE_EPOCH,
        epoch,
        cookie_header,
    )
}

fn load_sealed_cookies_at(path: &Path, state: &AtomicU8) -> Option<String> {
    let _guard = COOKIE_VAULT_LOCK.lock().ok()?;
    let Ok(bytes) = std::fs::read(path) else {
        state.store(SAVED_COOKIES_ABSENT, Ordering::Release);
        return None;
    };
    if bytes.len() <= DPAPI_FILE_MAGIC.len() || &bytes[..DPAPI_FILE_MAGIC.len()] != DPAPI_FILE_MAGIC {
        let _ = std::fs::remove_file(path);
        state.store(SAVED_COOKIES_ABSENT, Ordering::Release);
        return None;
    }
    match dpapi_unprotect(&bytes[DPAPI_FILE_MAGIC.len()..]) {
        Ok(plain) => {
            let valid = String::from_utf8(plain)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Some(s) = valid {
                state.store(SAVED_COOKIES_PRESENT, Ordering::Release);
                Some(s)
            } else {
                let _ = std::fs::remove_file(path);
                state.store(SAVED_COOKIES_ABSENT, Ordering::Release);
                None
            }
        }
        Err(_) => {
            // Sealed on another Windows profile or corrupted: discard cleanly.
            let _ = std::fs::remove_file(path);
            state.store(SAVED_COOKIES_ABSENT, Ordering::Release);
            None
        }
    }
}

pub fn load_sealed_cookies() -> Option<String> {
    load_sealed_cookies_at(&cookie_vault_path_readonly(), &SAVED_COOKIES_STATE)
}

fn clear_sealed_cookies_at(path: &Path, state: &AtomicU8, epoch_ref: &AtomicU64) {
    epoch_ref.fetch_add(1, Ordering::AcqRel);
    state.store(SAVED_COOKIES_ABSENT, Ordering::Release);
    if let Ok(_guard) = COOKIE_VAULT_LOCK.lock() {
        let _ = std::fs::remove_file(path);
        state.store(SAVED_COOKIES_ABSENT, Ordering::Release);
    }
}

pub fn clear_sealed_cookies() {
    clear_sealed_cookies_at(&cookie_vault_path_readonly(), &SAVED_COOKIES_STATE, &COOKIE_EPOCH);
}

fn drop_stale_cookies_at(path: &Path, state: &AtomicU8, stale_cookie: &str) {
    if stale_cookie.trim().is_empty() {
        return;
    }
    if let Ok(_guard) = COOKIE_VAULT_LOCK.lock() {
        if let Ok(bytes) = std::fs::read(path) {
            if bytes.len() > DPAPI_FILE_MAGIC.len()
                && &bytes[..DPAPI_FILE_MAGIC.len()] == DPAPI_FILE_MAGIC
            {
                if let Ok(plain) = dpapi_unprotect(&bytes[DPAPI_FILE_MAGIC.len()..]) {
                    if String::from_utf8(plain)
                        .ok()
                        .is_some_and(|cur| cur.trim() == stale_cookie.trim())
                    {
                        let _ = std::fs::remove_file(path);
                        state.store(SAVED_COOKIES_ABSENT, Ordering::Release);
                    }
                }
            }
        }
    }
}

fn drop_stale_cookies_if_unchanged(stale_cookie: &str) {
    drop_stale_cookies_at(&cookie_vault_path_readonly(), &SAVED_COOKIES_STATE, stale_cookie);
}

fn has_saved_cookies_with_state<F: FnOnce() -> PathBuf>(state: &AtomicU8, vault_path: F) -> bool {
    match state.load(Ordering::Acquire) {
        SAVED_COOKIES_PRESENT => true,
        SAVED_COOKIES_ABSENT => false,
        _ => {
            let present = vault_path().is_file();
            let next = if present {
                SAVED_COOKIES_PRESENT
            } else {
                SAVED_COOKIES_ABSENT
            };
            let _ = state.compare_exchange(
                SAVED_COOKIES_UNKNOWN,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            state.load(Ordering::Acquire) == SAVED_COOKIES_PRESENT
        }
    }
}

/// Fast lock-free check suitable for Direct2D render loops (single atomic load in steady state;
/// performs at most one read-only `is_file()` check on cold start, zero `create_dir_all` or DPAPI RPC).
pub fn has_saved_cookies() -> bool {
    has_saved_cookies_with_state(&SAVED_COOKIES_STATE, cookie_vault_path_readonly)
}

// ============================================================================
// Persistent Device ID & 14-Day Client-Token Cache
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CachedClientToken {
    token: String,
    expires_at_unix: u64,
    client_id: String,
}

static CLIENT_TOKEN_MEM: Lazy<RwLock<Option<CachedClientToken>>> = Lazy::new(|| RwLock::new(None));

fn generate_random_hex_32() -> String {
    let mut seed = now_unix_ms() as u64 ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9);
    let mut out = String::with_capacity(32);
    for i in 0..4 {
        seed ^= (i as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        out.push_str(&format!("{:08x}", (seed ^ (seed >> 32)) as u32));
    }
    out
}

fn stable_device_id() -> String {
    let path = device_id_path();
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let clean = existing.trim();
        if clean.len() == 32 && clean.bytes().all(|b| b.is_ascii_hexdigit()) {
            return clean.to_string();
        }
    }
    let fresh = generate_random_hex_32();
    let _ = write_file_atomic(&path, fresh.as_bytes());
    fresh
}

pub fn cached_client_token() -> Option<String> {
    let now = now_unix_secs();
    if let Ok(g) = CLIENT_TOKEN_MEM.read() {
        if let Some(ct) = g.as_ref() {
            if !ct.token.is_empty() && ct.expires_at_unix > now + 60 {
                return Some(ct.token.clone());
            }
        }
    }
    let raw = std::fs::read_to_string(client_token_cache_path()).ok()?;
    let parsed: CachedClientToken = serde_json::from_str(&raw).ok()?;
    if parsed.token.is_empty() || parsed.expires_at_unix <= now + 60 {
        return None;
    }
    if let Ok(mut g) = CLIENT_TOKEN_MEM.write() {
        *g = Some(parsed.clone());
    }
    Some(parsed.token)
}

pub fn store_client_token(token: &str, ttl_secs: u64, client_id: &str) {
    let clean = token.trim();
    if clean.is_empty() {
        return;
    }
    let ttl = if ttl_secs > 300 {
        ttl_secs
    } else {
        14 * 24 * 3600
    };
    let entry = CachedClientToken {
        token: clean.to_string(),
        expires_at_unix: now_unix_secs().saturating_add(ttl),
        client_id: client_id.to_string(),
    };
    if let Ok(mut g) = CLIENT_TOKEN_MEM.write() {
        *g = Some(entry.clone());
    }
    if let Ok(serialized) = serde_json::to_vec(&entry) {
        let _ = write_file_atomic(&client_token_cache_path(), &serialized);
    }
}

async fn request_client_token(client_id: &str) -> Result<String, String> {
    if client_id.trim().is_empty() {
        return cached_client_token()
            .ok_or_else(|| "缺少 Spotify client_id，无法申请 client-token".to_string());
    }
    let payload = json!({
        "client_data": {
            "client_version": SPOTIFY_CLIENT_VERSION,
            "client_id": client_id.trim(),
            "js_sdk_data": {
                "device_brand": "unknown",
                "device_model": "unknown",
                "os": "windows",
                "os_version": "NT 10.0",
                "container_version": "unknown",
                "device_id": stable_device_id(),
                "device_type": "computer",
                "platform_identifier": "web_player"
            }
        }
    });

    let resp = CLIENT_TOKEN_HTTP
        .post(SPOTIFY_CLIENT_TOKEN_URL)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("请求 Spotify client-token 失败: {e}"))?;

    let status = resp.status().as_u16();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取 Spotify client-token 响应失败: {e}"))?;

    if status != 200 {
        return Err(format!("Spotify client-token 返回 HTTP {status}"));
    }
    let val: Value =
        serde_json::from_str(&text).map_err(|e| format!("解析 client-token JSON 失败: {e}"))?;
    let tok = val
        .pointer("/granted_token/token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Spotify client-token 响应缺少 token".to_string())?;
    let ttl = val
        .pointer("/granted_token/expires_after_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(14 * 24 * 3600);
    store_client_token(tok, ttl, client_id);
    Ok(tok.to_string())
}

// ============================================================================
// Pure-Rust `/api/server-time` + `/api/token` Acquisition
// ============================================================================

async fn fetch_spotify_server_time_ms() -> Option<i64> {
    let resp = AUTH_HTTP
        .get(SPOTIFY_SERVER_TIME_URL)
        .header("Accept", "application/json")
        .send()
        .await
        .ok()?;
    if resp.status().as_u16() != 200 {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    let secs = val.get("serverTime").and_then(Value::as_i64)?;
    (secs > 1_600_000_000).then_some(secs.saturating_mul(1000))
}

fn load_totp_candidates() -> Vec<TotpSecretEntry> {
    let mut list = Vec::new();
    if let Ok(raw) = std::fs::read_to_string(totp_cache_path()) {
        if let Ok(cached) = serde_json::from_str::<Vec<TotpSecretEntry>>(&raw) {
            for e in cached {
                if !e.secret_bytes.is_empty() && e.version > 0 {
                    list.push(e);
                }
            }
        }
    }
    for builtin in builtin_totp_secrets() {
        if !list.iter().any(|e| e.version == builtin.version) {
            list.push(builtin);
        }
    }
    list.sort_by(|a, b| b.version.cmp(&a.version));
    list
}

/// Attempts to parse newer TOTP `(secret, version)` entries from Spotify's live
/// web-player JS bundle when built-in TOTP versions are rejected.
async fn try_scrape_fresh_totp_secrets() -> Option<Vec<TotpSecretEntry>> {
    let page = AUTH_HTTP
        .get(SPOTIFY_WEB_ORIGIN)
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;

    let script_re = regex::Regex::new(r#"<script[^>]+src="([^"]+/web-player\.[^"]+\.js)""#).ok()?;
    let main_src = script_re
        .captures(&page)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())?;
    let base_url = url::Url::parse(SPOTIFY_WEB_ORIGIN).ok()?;
    let full_url = base_url.join(&main_src).ok()?;

    let js = AUTH_HTTP
        .get(full_url.as_str())
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;

    // Match `{secret:"...",version:NN}` or `{version:NN,secret:"..."}` pairs in bundle.
    let re_sv = regex::Regex::new(r#"secret\s*:\s*["']([^"']{12,64})["']\s*,\s*version\s*:\s*(\d{2,4})"#).ok()?;
    let re_vs = regex::Regex::new(r#"version\s*:\s*(\d{2,4})\s*,\s*secret\s*:\s*["']([^"']{12,64})["']"#).ok()?;

    let mut found: Vec<TotpSecretEntry> = Vec::new();
    for cap in re_sv.captures_iter(&js) {
        if let (Some(sec), Some(ver)) = (cap.get(1), cap.get(2)) {
            if let Ok(v) = ver.as_str().parse::<u32>() {
                if !found.iter().any(|e| e.version == v) {
                    found.push(TotpSecretEntry {
                        version: v,
                        secret_bytes: sec.as_str().as_bytes().to_vec(),
                    });
                }
            }
        }
    }
    for cap in re_vs.captures_iter(&js) {
        if let (Some(ver), Some(sec)) = (cap.get(1), cap.get(2)) {
            if let Ok(v) = ver.as_str().parse::<u32>() {
                if !found.iter().any(|e| e.version == v) {
                    found.push(TotpSecretEntry {
                        version: v,
                        secret_bytes: sec.as_str().as_bytes().to_vec(),
                    });
                }
            }
        }
    }
    if found.is_empty() {
        return None;
    }
    found.sort_by(|a, b| b.version.cmp(&a.version));
    if let Ok(serialized) = serde_json::to_vec(&found) {
        let _ = write_file_atomic(&totp_cache_path(), &serialized);
    }
    Some(found)
}

async fn request_api_token_once(
    cookie_header: Option<&str>,
    entry: &TotpSecretEntry,
    local_ms: i64,
    server_ms: i64,
) -> Result<(SpotifyIdentity, u16), String> {
    let query = build_token_query(&entry.secret_bytes, entry.version, local_ms, server_ms);
    let url = format!("{SPOTIFY_API_TOKEN_URL}?{query}");
    let mut req = AUTH_HTTP
        .get(&url)
        .header("Accept", "application/json")
        .header("Referer", "https://open.spotify.com/");
    if let Some(c) = cookie_header.filter(|s| !s.trim().is_empty()) {
        req = req.header("Cookie", c.trim());
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("请求 Spotify /api/token 失败: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取 Spotify /api/token 响应失败: {e}"))?;

    if status != 200 {
        return Err(format!("HTTP {status}: {}", text.chars().take(120).collect::<String>()));
    }

    let val: Value =
        serde_json::from_str(&text).map_err(|e| format!("解析 /api/token JSON 失败: {e}"))?;
    let access_token = val
        .get("accessToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Spotify /api/token 未返回 accessToken".to_string())?
        .to_string();
    let exp_ms = val
        .get("accessTokenExpirationTimestampMs")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let expires_at_unix = if exp_ms > 1_000_000_000_000 {
        exp_ms / 1000
    } else if exp_ms > 1_000_000_000 {
        exp_ms
    } else {
        now_unix_secs().saturating_add(1800)
    };
    let is_anonymous = val
        .get("isAnonymous")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let client_id = val
        .get("clientId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();

    Ok((
        SpotifyIdentity {
            access_token,
            client_token: String::new(),
            expires_at_unix,
            is_anonymous,
            client_id,
        },
        status,
    ))
}

async fn fetch_web_player_identity(
    cookie_header: Option<&str>,
    require_client_token: bool,
) -> Result<SpotifyIdentity, String> {
    let local_ms = now_unix_ms();
    let server_ms = fetch_spotify_server_time_ms().await.unwrap_or(local_ms);

    let mut candidates = load_totp_candidates();
    let mut last_err = String::new();
    let mut obtained: Option<SpotifyIdentity> = None;

    for entry in candidates.iter().take(3) {
        match request_api_token_once(cookie_header, entry, local_ms, server_ms).await {
            Ok((id, _)) => {
                obtained = Some(id);
                break;
            }
            Err(e) => {
                last_err = e;
            }
        }
    }

    // If all cached/built-in TOTP versions were rejected, scrape the live bundle once.
    if obtained.is_none() {
        if let Some(fresh_entries) = try_scrape_fresh_totp_secrets().await {
            let local_ms2 = now_unix_ms();
            let server_ms2 = fetch_spotify_server_time_ms().await.unwrap_or(local_ms2);
            for entry in fresh_entries.iter().take(2) {
                if candidates.iter().any(|c| c.version == entry.version) {
                    continue;
                }
                match request_api_token_once(cookie_header, entry, local_ms2, server_ms2).await {
                    Ok((id, _)) => {
                        obtained = Some(id);
                        break;
                    }
                    Err(e) => last_err = e,
                }
            }
            candidates.extend(fresh_entries);
            let _ = candidates.len();
        }
    }

    let mut id = obtained.ok_or_else(|| {
        if last_err.is_empty() {
            "获取 Spotify Web Player 令牌失败".to_string()
        } else {
            format!("获取 Spotify Web Player 令牌失败 ({last_err})")
        }
    })?;

    if cookie_header.is_some() && id.is_anonymous {
        return Err("Spotify 登录 Cookie 已失效（返回访客令牌），请重新登录".to_string());
    }

    // Attach or acquire client-token (cached 14 days on disk).
    if let Some(ct) = cached_client_token() {
        id.client_token = ct;
    } else {
        match request_client_token(&id.client_id).await {
            Ok(ct) => id.client_token = ct,
            Err(e) => {
                if require_client_token {
                    return Err(e);
                }
            }
        }
    }

    Ok(id)
}

// ============================================================================
// Single-Flight Identity Store (User + Guest)
// ============================================================================

#[derive(Default)]
struct IdentityStore {
    user: Option<SpotifyIdentity>,
    held_user_token: Option<String>,
    guest: Option<SpotifyIdentity>,
    legacy_bearer: Option<String>,
}

static IDENTITY_STORE: Lazy<RwLock<IdentityStore>> =
    Lazy::new(|| RwLock::new(IdentityStore::default()));
static USER_RENEW_LOCK: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));
static GUEST_RENEW_LOCK: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));

fn read_fresh_user_identity(force_refresh: bool) -> Option<SpotifyIdentity> {
    if force_refresh {
        return None;
    }
    let now = now_unix_secs();
    let g = IDENTITY_STORE.read().ok()?;
    let id = g.user.as_ref()?;
    if !id.is_valid_user() {
        return None;
    }
    let rem = id.secs_remaining(now);
    let is_held = g.held_user_token.as_deref() == Some(id.access_token.as_str());
    if rem > RENEW_AHEAD_SECS || (is_held && rem > HELD_UNTIL_SECS) {
        return Some(id.clone());
    }
    None
}

fn read_fresh_guest_identity(force_refresh: bool) -> Option<SpotifyIdentity> {
    if force_refresh {
        return None;
    }
    let now = now_unix_secs();
    let g = IDENTITY_STORE.read().ok()?;
    let id = g.guest.as_ref()?;
    if !id.access_token.is_empty() && id.secs_remaining(now) > RENEW_AHEAD_SECS {
        return Some(id.clone());
    }
    None
}

/// Installs an identity captured via interactive/zero-render Edge login or cookie import.
pub fn install_captured_identity(
    mut id: SpotifyIdentity,
    cookies: Option<String>,
    epoch: u64,
) {
    if COOKIE_EPOCH.load(Ordering::Acquire) != epoch {
        return;
    }
    if !id.client_token.is_empty() {
        store_client_token(&id.client_token, 14 * 24 * 3600, &id.client_id);
    } else if let Some(ct) = cached_client_token() {
        id.client_token = ct;
    }
    if let Some(c) = cookies.as_deref().filter(|s| !s.trim().is_empty()) {
        let _ = save_sealed_cookies_for_epoch(epoch, c);
    }
    if !id.is_valid_user() {
        return;
    }
    let now = now_unix_secs();
    if let Ok(mut g) = IDENTITY_STORE.write() {
        if id.secs_remaining(now) <= RENEW_AHEAD_SECS {
            g.held_user_token = Some(id.access_token.clone());
        } else {
            g.held_user_token = None;
        }
        g.user = Some(id);
    }
}

/// Seeds a manually pasted legacy Bearer token (without overriding an active cookie-backed session).
pub fn seed_legacy_bearer_token(raw: &str) {
    if let ParsedSpotifyCredential::BearerToken(tok) = parse_spotify_credential(raw) {
        if let Ok(mut g) = IDENTITY_STORE.write() {
            g.legacy_bearer = Some(tok);
        }
    }
}

/// Imports a pasted `sp_dc` cookie string, immediately validates it against `/api/token`
/// + `clienttoken`, seals it via Windows DPAPI, and installs the live user identity.
pub async fn import_sp_dc_cookie(raw: &str) -> Result<SpotifyIdentity, String> {
    let ParsedSpotifyCredential::Cookie(cookie_hdr) = parse_spotify_credential(raw) else {
        return Err("未检测到有效的 Spotify sp_dc Cookie".to_string());
    };
    let epoch = current_cookie_epoch();
    let id = fetch_web_player_identity(Some(&cookie_hdr), true).await?;
    install_captured_identity(id.clone(), Some(cookie_hdr), epoch);
    Ok(id)
}

/// Clears all in-memory user/guest identities and deletes the DPAPI-sealed cookie vault.
pub fn sign_out() {
    clear_sealed_cookies();
    if let Ok(mut g) = IDENTITY_STORE.write() {
        g.user = None;
        g.held_user_token = None;
        g.legacy_bearer = None;
    }
}

/// Returns true if a signed-in user identity is currently active in memory OR DPAPI cookies exist on disk.
pub fn has_user_session() -> bool {
    if let Ok(g) = IDENTITY_STORE.read() {
        if g.user.as_ref().is_some_and(SpotifyIdentity::is_valid_user) {
            return true;
        }
    }
    has_saved_cookies()
}

/// Returns the current signed-in user's cached access token if available (non-blocking).
pub fn current_user_access_token_snapshot() -> Option<String> {
    IDENTITY_STORE
        .read()
        .ok()
        .and_then(|g| g.user.as_ref().filter(|u| u.is_valid_user()).map(|u| u.access_token.clone()))
}

/// Obtains a fresh, valid signed-in user `SpotifyIdentity` (single-flight coalesced).
///
/// Order of resolution:
/// 1. Cached fresh in-memory user identity (unless `force_refresh`).
/// 2. Explicit `sp_dc` cookie passed by caller (auto-sealed into DPAPI vault).
/// 3. Silent pure-Rust TOTP renewal using DPAPI-sealed `sp_dc` cookies.
/// 4. Registered zero-render Edge cookie-refresh fallback (if Spotify rotated TOTP).
/// 5. Explicit legacy Bearer token (attached with cached `client-token`).
pub async fn get_user_identity(
    force_refresh: bool,
    explicit_cred: Option<&str>,
) -> Result<SpotifyIdentity, String> {
    if let Some(cred) = explicit_cred.map(str::trim).filter(|s| !s.is_empty()) {
        if let ParsedSpotifyCredential::Cookie(_) = parse_spotify_credential(cred) {
            // Only re-import if forced or no fresh user identity yet.
            if let Some(id) = read_fresh_user_identity(force_refresh) {
                return Ok(id);
            }
            return import_sp_dc_cookie(cred).await;
        }
    }

    if let Some(id) = read_fresh_user_identity(force_refresh) {
        return Ok(id);
    }

    let _single_flight = USER_RENEW_LOCK.lock().await;
    if let Some(id) = read_fresh_user_identity(false) {
        if !force_refresh {
            return Ok(id);
        }
    }

    let epoch = current_cookie_epoch();
    let sealed_cookies = load_sealed_cookies();

    if let Some(ref cookies) = sealed_cookies {
        match fetch_web_player_identity(Some(cookies), true).await {
            Ok(id) => {
                install_captured_identity(id.clone(), None, epoch);
                return Ok(id);
            }
            Err(e) if e.contains("访客令牌") => {
                // Cookies are signed out; drop stale vault so we don't spin.
                drop_stale_cookies_if_unchanged(cookies);
                if let Ok(mut g) = IDENTITY_STORE.write() {
                    g.user = None;
                }
                return Err(e);
            }
            Err(primary_err) => {
                // Self-healing fallback: try zero-render Edge profile renewal if registered.
                let hook_opt = EDGE_REFRESH_HOOK.read().ok().and_then(|g| *g);
                if let Some(hook) = hook_opt {
                    if let Ok((fresh_id, fresh_cookies)) = hook().await {
                        if fresh_id.is_valid_user() {
                            install_captured_identity(fresh_id.clone(), fresh_cookies, epoch);
                            return Ok(fresh_id);
                        }
                    }
                }
                // Fall through to check if an explicit legacy Bearer token was provided.
                if let Some(legacy_id) = build_legacy_bearer_identity(explicit_cred) {
                    return Ok(legacy_id);
                }
                return Err(primary_err);
            }
        }
    }

    // No DPAPI cookies: try explicit or stored legacy Bearer token if not forced-expired.
    if !force_refresh {
        if let Some(legacy_id) = build_legacy_bearer_identity(explicit_cred) {
            return Ok(legacy_id);
        }
    }

    // Last resort: check if zero-render Edge profile already has an authenticated Spotify session.
    let hook_opt = EDGE_REFRESH_HOOK.read().ok().and_then(|g| *g);
    if let Some(hook) = hook_opt {
        if let Ok((fresh_id, fresh_cookies)) = hook().await {
            if fresh_id.is_valid_user() {
                install_captured_identity(fresh_id.clone(), fresh_cookies, epoch);
                return Ok(fresh_id);
            }
        }
    }

    Err("未登录 Spotify 账号，请点击「登录 Spotify」或粘贴 sp_dc Cookie".to_string())
}

fn build_legacy_bearer_identity(explicit_cred: Option<&str>) -> Option<SpotifyIdentity> {
    let tok = explicit_cred
        .and_then(|c| match parse_spotify_credential(c) {
            ParsedSpotifyCredential::BearerToken(t) => Some(t),
            _ => None,
        })
        .or_else(|| {
            IDENTITY_STORE
                .read()
                .ok()
                .and_then(|g| g.legacy_bearer.clone())
        })?;
    Some(SpotifyIdentity {
        access_token: tok,
        client_token: cached_client_token().unwrap_or_default(),
        expires_at_unix: now_unix_secs().saturating_add(1800),
        is_anonymous: false,
        client_id: String::new(),
    })
}

/// Obtains a fresh anonymous Guest Identity for browsing, search, charts, details, and lyrics
/// without requiring the user to sign in.
pub async fn get_guest_identity(force_refresh: bool) -> Result<SpotifyIdentity, String> {
    if let Some(id) = read_fresh_guest_identity(force_refresh) {
        return Ok(id);
    }
    let _single_flight = GUEST_RENEW_LOCK.lock().await;
    if !force_refresh {
        if let Some(id) = read_fresh_guest_identity(false) {
            return Ok(id);
        }
    }
    let id = fetch_web_player_identity(None, false).await?;
    if let Ok(mut g) = IDENTITY_STORE.write() {
        g.guest = Some(id.clone());
    }
    Ok(id)
}

/// Obtains the best identity for catalog reads: signed-in user identity when available,
/// transparently falling back to Guest Identity when signed out.
pub async fn get_browse_identity(
    force_refresh: bool,
    explicit_cred: Option<&str>,
) -> Result<(SpotifyIdentity, bool), String> {
    let has_explicit = explicit_cred
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if has_explicit || has_user_session() {
        if let Ok(user_id) = get_user_identity(force_refresh, explicit_cred).await {
            return Ok((user_id, false));
        }
    }
    let guest_id = get_guest_identity(force_refresh).await?;
    Ok((guest_id, true))
}

/// Invalidates cached guest token (e.g. after a 401 on a guest request).
pub fn invalidate_guest_identity() {
    if let Ok(mut g) = IDENTITY_STORE.write() {
        g.guest = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_hex(bytes: &[u8]) -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }

    #[test]
    fn rfc3174_sha1_vectors() {
        assert_eq!(
            to_hex(&sha1(b"")),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
        assert_eq!(
            to_hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            to_hex(&sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn rfc2202_hmac_sha1_vectors() {
        // Test Case 1: key = 20x 0x0b, data = "Hi There"
        let key1 = [0x0bu8; 20];
        assert_eq!(
            to_hex(&hmac_sha1(&key1, b"Hi There")),
            "b617318655057264e28bc0b6fb378c8ef146be00"
        );
        // Test Case 2: key = "Jefe", data = "what do ya want for nothing?"
        assert_eq!(
            to_hex(&hmac_sha1(b"Jefe", b"what do ya want for nothing?")),
            "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"
        );
        // Test Case 6: key > 64 bytes (80x 0xaa)
        let key6 = [0xaau8; 80];
        assert_eq!(
            to_hex(&hmac_sha1(
                &key6,
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "aa4ae5e15272d00e95705637ce8a3b55ed402112"
        );
    }

    #[test]
    fn rfc4226_hotp_and_rfc6238_totp_vectors() {
        let key = b"12345678901234567890";
        // RFC 4226 Appendix D test values for counters 0..=9
        let expected = [
            "755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583",
            "399871", "520489",
        ];
        for (counter, exp) in expected.iter().enumerate() {
            assert_eq!(hotp_6(key, counter as u64), *exp);
        }

        // RFC 6238 Appendix B (SHA1, 6-digit truncated from 8-digit vectors):
        // T=59s -> step 1 -> 94287082 -> last 6 = 287082
        assert_eq!(totp_6(key, 59_000), "287082");
        // T=1111111109s -> 07081804 -> last 6 = 081804
        assert_eq!(totp_6(key, 1_111_111_109_000), "081804");
        // T=1234567890s -> 89005924 -> last 6 = 005924
        assert_eq!(totp_6(key, 1_234_567_890_000), "005924");
    }

    #[test]
    fn credential_parser_distinguishes_sp_dc_and_bearer() {
        assert_eq!(
            parse_spotify_credential("sp_dc=AQD1234567890abcdefghijklmnopqrstuvwxyz; sp_key=xyz"),
            ParsedSpotifyCredential::Cookie(
                "sp_dc=AQD1234567890abcdefghijklmnopqrstuvwxyz; sp_key=xyz".to_string()
            )
        );
        assert_eq!(
            parse_spotify_credential("Cookie: sp_dc=AQD1234567890abcdefghijklmnopqrstuvwxyz"),
            ParsedSpotifyCredential::Cookie(
                "sp_dc=AQD1234567890abcdefghijklmnopqrstuvwxyz".to_string()
            )
        );
        let raw_sp_dc = format!("AQ{}", "a".repeat(120));
        assert_eq!(
            parse_spotify_credential(&raw_sp_dc),
            ParsedSpotifyCredential::Cookie(format!("sp_dc={raw_sp_dc}"))
        );
        assert_eq!(
            parse_spotify_credential("Authorization: Bearer BQDtestToken1234567890abcdef"),
            ParsedSpotifyCredential::BearerToken("BQDtestToken1234567890abcdef".to_string())
        );
        assert_eq!(parse_spotify_credential("short"), ParsedSpotifyCredential::Invalid);
        assert_eq!(
            parse_spotify_credential("BQDbad\ntoken1234567890abcdef"),
            ParsedSpotifyCredential::Invalid
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn dpapi_roundtrip_seals_and_unseals() {
        let sample = b"sp_dc=AQTestCookieValue1234567890; sp_key=abc";
        let sealed = dpapi_protect(sample).expect("dpapi protect");
        assert_ne!(sealed.as_slice(), sample);
        let plain = dpapi_unprotect(&sealed).expect("dpapi unprotect");
        assert_eq!(plain.as_slice(), sample);
    }

    #[test]
    fn saved_cookies_state_caches_and_tracks_all_vault_transitions() {
        use std::sync::atomic::AtomicUsize;

        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_sp_vault_state_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let vault_path = tmp_dir.join("spotify_cookies.bin");

        let state = AtomicU8::new(SAVED_COOKIES_UNKNOWN);
        let epoch = AtomicU64::new(1);
        let stat_probes = AtomicUsize::new(0);
        let probe_path = || {
            stat_probes.fetch_add(1, Ordering::Relaxed);
            vault_path.clone()
        };

        // 1. Cold start without file: single read-only probe, caches ABSENT (no dir created).
        assert!(!has_saved_cookies_with_state(&state, probe_path));
        assert_eq!(state.load(Ordering::Acquire), SAVED_COOKIES_ABSENT);
        assert_eq!(stat_probes.load(Ordering::Relaxed), 1);
        assert!(!tmp_dir.exists(), "read-only probe must not create directory");

        // Steady-state calls hit atomic fast-path with zero disk probes.
        assert!(!has_saved_cookies_with_state(&state, probe_path));
        assert!(!has_saved_cookies_with_state(&state, probe_path));
        assert_eq!(stat_probes.load(Ordering::Relaxed), 1);

        // 2. Save sealed cookies transitions ABSENT -> PRESENT.
        let sample = "sp_dc=AQTestStateCookie1234567890abcdef";
        save_sealed_cookies_at(&vault_path, &state, &epoch, 1, sample).expect("save vault");
        assert_eq!(state.load(Ordering::Acquire), SAVED_COOKIES_PRESENT);
        assert!(has_saved_cookies_with_state(&state, probe_path));
        assert_eq!(stat_probes.load(Ordering::Relaxed), 1);

        // 3. Cold start with existing file transitions UNKNOWN -> PRESENT in one probe.
        state.store(SAVED_COOKIES_UNKNOWN, Ordering::Release);
        assert!(has_saved_cookies_with_state(&state, probe_path));
        assert_eq!(state.load(Ordering::Acquire), SAVED_COOKIES_PRESENT);
        assert_eq!(stat_probes.load(Ordering::Relaxed), 2);

        // 4. Load reads valid cookie and preserves PRESENT.
        assert_eq!(
            load_sealed_cookies_at(&vault_path, &state).as_deref(),
            Some(sample)
        );
        assert_eq!(state.load(Ordering::Acquire), SAVED_COOKIES_PRESENT);

        // 5. drop_stale with non-matching cookie keeps PRESENT; matching cookie removes & marks ABSENT.
        drop_stale_cookies_at(&vault_path, &state, "sp_dc=OtherCookie");
        assert_eq!(state.load(Ordering::Acquire), SAVED_COOKIES_PRESENT);
        drop_stale_cookies_at(&vault_path, &state, sample);
        assert_eq!(state.load(Ordering::Acquire), SAVED_COOKIES_ABSENT);
        assert!(!has_saved_cookies_with_state(&state, probe_path));
        assert_eq!(stat_probes.load(Ordering::Relaxed), 2);

        // 6. Re-save then clear transitions PRESENT -> ABSENT and rejects stale-epoch save.
        save_sealed_cookies_at(&vault_path, &state, &epoch, 1, sample).expect("re-save vault");
        assert_eq!(state.load(Ordering::Acquire), SAVED_COOKIES_PRESENT);
        clear_sealed_cookies_at(&vault_path, &state, &epoch);
        assert_eq!(state.load(Ordering::Acquire), SAVED_COOKIES_ABSENT);
        save_sealed_cookies_at(&vault_path, &state, &epoch, 1, sample).expect("stale epoch ignored");
        assert_eq!(state.load(Ordering::Acquire), SAVED_COOKIES_ABSENT);

        // 7. Corrupted vault file loaded -> deleted & transitions to ABSENT.
        std::fs::write(&vault_path, b"CORRUPT").expect("write corrupt");
        state.store(SAVED_COOKIES_PRESENT, Ordering::Release);
        assert!(load_sealed_cookies_at(&vault_path, &state).is_none());
        assert_eq!(state.load(Ordering::Acquire), SAVED_COOKIES_ABSENT);
        assert!(!vault_path.exists());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn spotify_totp_query_format_is_deterministic() {
        let q = build_token_query(b"test_secret_bytes", 61, 1_700_000_000_000, 1_700_000_000_000);
        assert!(q.starts_with("reason=init&productType=web_player&totp="));
        assert!(q.contains("&totpServer="));
        assert!(q.ends_with("&totpVer=61"));
    }
}
