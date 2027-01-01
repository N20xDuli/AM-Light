//! Native KuGou Music (酷狗音乐) built-in backend client (pure Rust, zero extra crates).
//!
//! Covers:
//! - Standard Android gateway (`https://gateway.kugou.com`) and Web QR signing (`signature`),
//!   reusing `crate::listen_together::md5_hex`, `crate::custom_sources::js_runtime::aes128_*`,
//!   and `crate::bili_danmaku::inflate_raw_deflate` (plus a compact pure-Rust RSA-1024 helper).
//! - Automatic one-time device registration (`/risk/v3/r_register_dev`) with persisted `dfid`/`mid`.
//! - Official QR code login (`login-user.kugou.com/v2/qrcode` & `get_userinfo_qrcode`),
//!   Cookie/token parsing (`token`/`userid` or `kugou.com` `KuGoo=KugooID=...&t=...`), and
//!   account profile + VIP status verification (`/v3/get_my_info`, `/v1/get_union_vip`).
//! - Home recommendations, rankings, curated playlists, new songs/albums, radio FM stations,
//!   4-way catalog search (songs/albums/playlists/artists), container & artist details,
//!   user playlists, followed artists, daily recommendations, play history, and playlist writes.
//! - Plaintext stream resolution (`/v5/url`): tries `IsFreePart=0` down the selected quality
//!   ladder first using the user's own session credentials; only falls back to KuGou's official
//!   `IsFreePart=1` preview clip (marked `is_trial = true`) when VIP/paid-gated. Never bypasses
//!   VIP entitlements, DRM (rejects `.kgm`/`.vpr`/`.kgg`), or SSA/captcha challenges.
//! - KRC word-by-word lyrics decoding (XOR + zlib inflate) and search/download.
//!
//! All HTTP traffic routes through `crate::http_client::browser_api()` (stateless, no cookie jar).

use crate::am_agent::AgentTrackInput;
use crate::backends::{
    HomePageData, HomeSection, HomeSectionLayout, KuGouQuality, LibraryTabKind, NetEaseQrState,
    PlatformCard, PlatformDetail, PlatformReleaseSection, PlayHistoryBundle, PlayHistoryEntry,
    ResolvedAudioStream, ShelfMoreTarget,
};
use crate::lyrics::{self, ParsedLyrics};
use base64::{engine::general_purpose, Engine as _};
use once_cell::sync::Lazy;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use qrcode::{Color as QrColor, QrCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KG_APPID: &str = "1005";
const KG_CLIENTVER: &str = "20489";
const KG_STREAM_CLIENTVER: &str = "11430";
const KG_AUTH_STREAM_CLIENTVER: &str = "11561";
const KG_LITE_APPID: &str = "3116";
const KG_LITE_CLIENTVER: &str = "11440";
const KG_SRCAPPID: &str = "2919";
const KG_QR_APPID: &str = "1001";
const KG_ANDROID_SALT: &str = "OIlwieks28dk2k092lksi2UIkp";
const KG_LITE_ANDROID_SALT: &str = "LnT6xpN3khm36zse0QzvmgTZ3waWdRSA";
const KG_WEB_SALT: &str = "NVPh5oo715z5DIWAeQlhMDsWXXQV4hwt";
const KG_TRACK_KEY_SALT: &str = "57ae12eb6890223e355ccfcb74edf70d";
const KG_LITE_TRACK_KEY_SALT: &str = "185672dd44712f60bb1736df5a377e82";
const KG_USER_AGENT: &str = "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi";
const KG_GATEWAY_BASE: &str = "https://gateway.kugou.com";
const KG_LOGIN_BASE: &str = "https://login-user.kugou.com";
const KG_USER_SERVICE_BASE: &str = "https://userservice.kugou.com";
const KG_LYRICS_BASE: &str = "https://lyrics.kugou.com";
const KG_VIP_BASE: &str = "https://kugouvip.kugou.com";
const KG_OPENAPI_BASE: &str = "https://openapi.kugou.com";
const KG_COVER_SIZE: &str = "400";
const KG_REFERER: &str = "https://www.kugou.com/";
const KG_TRACK_CACHE_CAP: usize = 4096;

/// 1024-bit RSA public key modulus (big-endian hex, `e = 65537`) published for KuGou Android client (`appid=1005`).
const KG_RSA_MODULUS_HEX: &str = concat!(
    "c8006ed03842d2628209bd314984ca5ed6cfe06e30c95f9d4704d9c49791d7a9",
    "35ba950ecb0bc8ebf5f5994f0bac927a7eb151b3c1de343303fa539c83136ecc",
    "fd7d7e511e2dbce18eaa9f784c9b50d443e75865979e0a5e216e46c684066a8d",
    "6b998580bbaa22d73f5790286bb14742e83244e44db6d707ffe162c5c7002d45",
);
/// 1024-bit RSA public key modulus (`publicLiteRasKey`, `e = 65537`) for KuGou Concept Edition (`appid=3116`).
const KG_LITE_RSA_MODULUS_HEX: &str = concat!(
    "c40a2d0da76511f3bb1cc2bbd3afbd8bea83b4d6b05b6c13eb8920c53f1af767",
    "9b32ba0d0edb843240ef1b836efed3ee240734c14c1399fd6594d16af22f5252",
    "5d14d72e0155c6dcc8638d4f7bb94f3a0b1f4c29f991972f2a160a25eb0a9e72",
    "4336be7f69bbd319ffab1c6dd8470b021dc434f3faba89f4a2a01b33bdbdd08b",
);
const KG_RSA_EXPONENT: u32 = 0x10001;

/// 16-byte repeating XOR key for KuGou `.krc` lyrics payloads (after the 4-byte `krc1` magic).
const KRC_XOR_KEY: [u8; 16] = [
    64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105,
];

/// Matches JavaScript `encodeURIComponent` so spaces serialize as `%20` and signatures agree with KuGou.
const URI_COMPONENT_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

static KG_HTTP: Lazy<crate::http_client::ProxyAwareClient> =
    Lazy::new(crate::http_client::ProxyAwareClient::browser_api);

#[derive(Clone, Debug, Default)]
struct KuGouDeviceState {
    guid: String,
    mid: String,
    dfid: String,
    lite_dfid: String,
}

static KG_DEVICE: Lazy<Mutex<KuGouDeviceState>> =
    Lazy::new(|| Mutex::new(KuGouDeviceState::default()));

/// Serializes one-time `/risk/v3/r_register_dev` registration so parallel startup requests share one `dfid`.
static KG_REGISTER_LOCK: Lazy<tokio::sync::Mutex<()>> =
    Lazy::new(|| tokio::sync::Mutex::new(()));

#[derive(Clone, Debug, Default)]
pub struct KuGouTrackMeta {
    pub hash_128: String,
    pub hash_320: String,
    pub hash_flac: String,
    pub hash_high: String,
    pub ogg_128_hash: String,
    pub ogg_320_hash: String,
    pub mixsongid: u64,
    pub album_id: String,
    pub artwork_url: Option<String>,
    pub fileid: u64,
}

static KG_TRACK_CACHE: Lazy<Mutex<HashMap<String, KuGouTrackMeta>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// In-memory per-UID `(vip_type, vip_token)` populated from `/v1/get_union_vip` or pasted cookies.
static KG_VIP_CACHE: Lazy<Mutex<HashMap<u64, (u32, String)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

const KG_ID_CACHE_CAP: usize = 2048;
static KG_ARTIST_ID_CACHE: Lazy<Mutex<HashMap<String, (String, String)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static KG_ALBUM_ID_CACHE: Lazy<Mutex<HashMap<String, (String, String)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

fn kg_cache_insert_id(
    cache: &Mutex<HashMap<String, (String, String)>>,
    key_name: &str,
    id: &str,
    display_name: &str,
) {
    let k = key_name.trim().to_lowercase();
    let id = id.trim();
    if k.is_empty() || id.is_empty() || id == "0" {
        return;
    }
    let disp = display_name.trim();
    let val_name = if disp.is_empty() { key_name.trim() } else { disp };
    if let Ok(mut map) = cache.lock() {
        if map.len() >= KG_ID_CACHE_CAP && !map.contains_key(&k) {
            let drop_keys: Vec<String> = map.keys().take(KG_ID_CACHE_CAP / 2).cloned().collect();
            for dk in drop_keys {
                map.remove(&dk);
            }
        }
        map.insert(k, (id.to_string(), val_name.to_string()));
    }
}

fn kg_cache_lookup_id(
    cache: &Mutex<HashMap<String, (String, String)>>,
    key_name: &str,
) -> Option<(String, String)> {
    let k = key_name.trim().to_lowercase();
    if k.is_empty() {
        return None;
    }
    cache.lock().ok()?.get(&k).cloned()
}

fn cache_artist_id_pair(name: &str, id: &str) {
    kg_cache_insert_id(&KG_ARTIST_ID_CACHE, name, id, name);
}

fn cache_album_id_pair(album_name: &str, artist_name: &str, id: &str) {
    let clean_alb = album_name.trim();
    if clean_alb.is_empty() {
        return;
    }
    let clean_art = artist_name.trim().to_lowercase();
    if !clean_art.is_empty() {
        kg_cache_insert_id(
            &KG_ALBUM_ID_CACHE,
            &format!("{}\0{}", clean_alb.to_lowercase(), clean_art),
            id,
            clean_alb,
        );
    }
    kg_cache_insert_id(&KG_ALBUM_ID_CACHE, clean_alb, id, clean_alb);
}

fn cached_track_album_id(track_id: &str) -> Option<String> {
    let hash = parse_kugou_track_id(track_id)?;
    let key = hash.trim().to_ascii_lowercase();
    KG_TRACK_CACHE
        .lock()
        .ok()?
        .get(&key)
        .map(|m| m.album_id.trim().to_string())
        .filter(|s| !s.is_empty() && s != "0")
}

// ============================================================================
// Public DTOs
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KuGouQrLoginMode {
    /// Standard KuGou Music app (`appid=1005`).
    #[default]
    Standard,
    /// KuGou Concept / Lite app (`appid=3116`, `clientver=11440`).
    Concept,
}

impl KuGouQrLoginMode {
    pub fn appid(self) -> &'static str {
        match self {
            Self::Standard => KG_APPID,
            Self::Concept => KG_LITE_APPID,
        }
    }

    pub fn client_label(self) -> &'static str {
        match self {
            Self::Standard => "酷狗音乐",
            Self::Concept => "酷狗概念版",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct KuGouAccountInfo {
    pub logged_in: bool,
    pub uid: u64,
    pub nickname: String,
    pub avatar_url: String,
    pub is_vip: bool,
    pub vip_label: String,
    pub message: String,
    #[serde(default)]
    pub dfid: String,
    #[serde(default)]
    pub mid: String,
    #[serde(default)]
    pub is_lite: bool,
    /// Optional enriched normalized cookie (with discovered `vip_type` / `vip_token`) for persistence.
    #[serde(skip)]
    pub updated_cookie: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct KuGouQrPollResult {
    /// Raw KuGou status: `0` expired, `1` waiting, `2` scanned/confirming, `4` confirmed.
    pub code: i64,
    pub message: String,
    pub cookie: Option<String>,
    pub uid: u64,
    pub nickname: String,
    pub dfid: String,
    pub mid: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KuGouCookieAuth {
    pub token: String,
    pub userid: u64,
    pub dfid: String,
    pub mid: String,
    pub t1: String,
    pub vip_token: String,
    pub vip_type: u32,
    pub appid: String,
}

impl KuGouCookieAuth {
    pub fn has_auth(&self) -> bool {
        self.userid > 0 && !self.token.trim().is_empty()
    }

    pub fn is_lite(&self) -> bool {
        self.appid.trim() == KG_LITE_APPID
    }

    pub fn to_normalized_cookie(&self) -> String {
        let mut parts = Vec::with_capacity(8);
        if !self.token.trim().is_empty() {
            parts.push(format!("token={}", self.token.trim()));
        }
        if self.userid > 0 {
            parts.push(format!("userid={}", self.userid));
        }
        if !self.dfid.trim().is_empty() && self.dfid.trim() != "-" {
            parts.push(format!("dfid={}", self.dfid.trim()));
        }
        if !self.mid.trim().is_empty() {
            parts.push(format!("mid={}", self.mid.trim()));
        }
        if !self.t1.trim().is_empty() {
            parts.push(format!("t1={}", self.t1.trim()));
        }
        if !self.vip_token.trim().is_empty() {
            parts.push(format!("vip_token={}", self.vip_token.trim()));
        }
        if self.vip_type > 0 {
            parts.push(format!("vip_type={}", self.vip_type));
        }
        let aid = self.appid.trim();
        if !aid.is_empty() && aid != KG_APPID && aid.chars().all(|c| c.is_ascii_digit()) {
            parts.push(format!("appid={aid}"));
        }
        parts.join("; ")
    }
}

#[derive(Clone, Debug, Default)]
pub struct KuGouUserPlaylist {
    pub id: String,
    pub listid: u64,
    pub global_collection_id: String,
    pub name: String,
    pub count: u32,
    pub artwork_url: Option<String>,
    pub is_liked: bool,
    pub is_owned: bool,
}

#[derive(Clone, Debug, Default)]
pub struct KuGouSearchResult {
    pub artists: Vec<PlatformCard>,
    pub albums: Vec<PlatformCard>,
    pub playlists: Vec<PlatformCard>,
    pub songs: Vec<AgentTrackInput>,
}

// ============================================================================
// Helpers: Random, Time, Encoding, Track IDs, Cookie Parsing
// ============================================================================

fn now_unix_sec() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

fn fill_random_bytes(buf: &mut [u8]) {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Security::Cryptography::{
            BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        };
        if unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_ok() {
            return;
        }
    }
    // Non-Windows or unexpected OS RNG failure fallback (only used for ephemeral device GUID/padding).
    let mut seed = now_unix_ms() ^ 0x9e37_79b9_7f4a_7c15;
    for b in buf.iter_mut() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *b = (seed & 0xff) as u8;
    }
}

fn generate_uuid_v4() -> String {
    let mut b = [0u8; 16];
    fill_random_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn random_alnum_lower(len: usize) -> String {
    const CHARS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut raw = vec![0u8; len];
    fill_random_bytes(&mut raw);
    raw.into_iter()
        .map(|b| CHARS[(b as usize) % CHARS.len()] as char)
        .collect()
}

fn encode_uri_component(s: &str) -> String {
    utf8_percent_encode(s, URI_COMPONENT_SET).to_string()
}

fn bytes_to_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_to_bytes_128(hex: &str) -> [u8; 128] {
    let mut out = [0u8; 128];
    let bytes = hex.as_bytes();
    let pairs = (bytes.len() / 2).min(128);
    let val = |c: u8| -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => 0,
        }
    };
    for i in 0..pairs {
        out[i] = (val(bytes[i * 2]) << 4) | val(bytes[i * 2 + 1]);
    }
    out
}

fn is_valid_hex_hash(s: &str) -> bool {
    let t = s.trim();
    t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit())
}

fn md5_hex(s: &str) -> String {
    crate::listen_together::md5_hex(s.as_bytes())
}

/// Computes KuGou's decimal `mid` (`u128` interpretation of `MD5(guid)`).
pub fn calculate_mid(guid: &str) -> String {
    let digest = md5_hex(guid);
    u128::from_str_radix(&digest, 16)
        .map(|v| v.to_string())
        .unwrap_or_else(|_| "0".to_string())
}

/// Takes over the saved device numbers. Each edition of KuGou gives out a `dfid` of its own, and the
/// saved one belongs to the edition `raw_cookie` signs in to.
pub fn seed_device_identity(dfid: &str, mid: &str, raw_cookie: &str) {
    let is_lite = parse_kugou_cookie(raw_cookie).is_lite();
    if let Ok(mut g) = KG_DEVICE.lock() {
        let d = dfid.trim();
        let m = mid.trim();
        if !d.is_empty() && d != "-" {
            let slot = if is_lite { &mut g.lite_dfid } else { &mut g.dfid };
            *slot = d.to_string();
        }
        if !m.is_empty() {
            g.mid = m.to_string();
        }
    }
}

/// Returns the currently cached `(dfid, mid)` pair for persistence in `AppSettings`.
pub fn current_device_identity() -> (String, String) {
    if let Ok(g) = KG_DEVICE.lock() {
        (g.dfid.clone(), g.mid.clone())
    } else {
        (String::new(), String::new())
    }
}

fn ensure_guid_and_mid(cookie_mid: &str) -> (String, String) {
    if let Ok(mut g) = KG_DEVICE.lock() {
        if g.guid.is_empty() {
            g.guid = generate_uuid_v4();
        }
        let cm = cookie_mid.trim();
        if !cm.is_empty() && g.mid.is_empty() {
            g.mid = cm.to_string();
        }
        if g.mid.is_empty() {
            g.mid = calculate_mid(&g.guid);
        }
        let effective_mid = if !cm.is_empty() {
            cm.to_string()
        } else {
            g.mid.clone()
        };
        (g.guid.clone(), effective_mid)
    } else {
        let guid = generate_uuid_v4();
        let mid = if !cookie_mid.trim().is_empty() {
            cookie_mid.trim().to_string()
        } else {
            calculate_mid(&guid)
        };
        (guid, mid)
    }
}

fn cached_dfid_for_mode(cookie_dfid: &str, is_lite: bool) -> String {
    let cd = cookie_dfid.trim();
    if !cd.is_empty() && cd != "-" {
        return cd.to_string();
    }
    if let Ok(g) = KG_DEVICE.lock() {
        let slot = if is_lite { &g.lite_dfid } else { &g.dfid };
        if !slot.is_empty() && slot != "-" {
            return slot.clone();
        }
    }
    "-".to_string()
}

/// Parses a KuGou track ID (`kg:<hash>`, `kg:<hash>:<mix>:<alb>`, or bare 32-char hex) into `(hash_lower, mixsongid, album_id)`.
pub fn parse_kugou_track_id_parts(raw: &str) -> Option<(String, u64, String)> {
    let trimmed = raw
        .trim()
        .strip_prefix("kg-song:")
        .or_else(|| raw.trim().strip_prefix("kg:"))
        .unwrap_or(raw.trim());
    let mut parts = trimmed.split(':');
    let hash = parts.next()?.trim();
    if !is_valid_hex_hash(hash) {
        return None;
    }
    let mix = parts
        .next()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let alb = parts.next().map(|s| s.trim().to_string()).unwrap_or_default();
    Some((hash.to_ascii_lowercase(), mix, alb))
}

/// Extracts the normalized 32-char lowercase hex hash from a KuGou track ID.
pub fn parse_kugou_track_id(raw: &str) -> Option<String> {
    parse_kugou_track_id_parts(raw).map(|(h, _, _)| h)
}

pub fn make_kugou_track_id(hash: &str) -> String {
    format!("kg:{}", hash.trim().to_ascii_lowercase())
}

/// Normalizes a KuGou artwork URL, replacing `{size}` placeholders with `400` and stripping control chars.
pub fn normalize_cover_url(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if !(t.starts_with("http://") || t.starts_with("https://")) {
        return None;
    }
    let replaced = t
        .replace("{size}", KG_COVER_SIZE)
        .replace("%7Bsize%7D", KG_COVER_SIZE)
        .replace("%7bsize%7d", KG_COVER_SIZE);
    let clean: String = replaced.chars().filter(|c| !c.is_control()).collect();
    (!clean.is_empty()).then_some(clean)
}

fn cache_track_meta(primary_hash: &str, meta: KuGouTrackMeta) {
    let key = primary_hash.trim().to_ascii_lowercase();
    if key.is_empty() {
        return;
    }
    if let Ok(mut map) = KG_TRACK_CACHE.lock() {
        if map.len() >= KG_TRACK_CACHE_CAP && !map.contains_key(&key) {
            // Simple half-eviction to stay strictly bounded without extra deps.
            let drop_keys: Vec<String> = map.keys().take(KG_TRACK_CACHE_CAP / 2).cloned().collect();
            for k in drop_keys {
                map.remove(&k);
            }
        }
        let entry = map.entry(key).or_default();
        if !meta.hash_128.is_empty() {
            entry.hash_128 = meta.hash_128;
        }
        if !meta.hash_320.is_empty() {
            entry.hash_320 = meta.hash_320;
        }
        if !meta.hash_flac.is_empty() {
            entry.hash_flac = meta.hash_flac;
        }
        if !meta.hash_high.is_empty() {
            entry.hash_high = meta.hash_high;
        }
        if !meta.ogg_128_hash.is_empty() {
            entry.ogg_128_hash = meta.ogg_128_hash;
        }
        if !meta.ogg_320_hash.is_empty() {
            entry.ogg_320_hash = meta.ogg_320_hash;
        }
        if meta.mixsongid > 0 {
            entry.mixsongid = meta.mixsongid;
        }
        if !meta.album_id.is_empty() && meta.album_id != "0" {
            entry.album_id = meta.album_id;
        }
        if meta.artwork_url.is_some() {
            entry.artwork_url = meta.artwork_url;
        }
        if meta.fileid > 0 {
            entry.fileid = meta.fileid;
        }
    }
}

pub fn lookup_cached_track_meta(hash: &str) -> Option<KuGouTrackMeta> {
    let key = hash.trim().to_ascii_lowercase();
    KG_TRACK_CACHE.lock().ok()?.get(&key).cloned()
}

fn decode_cookie_val_twice(raw: &str) -> String {
    let first = percent_decode_str(raw).decode_utf8_lossy().into_owned();
    if first.contains('%') {
        percent_decode_str(&first).decode_utf8_lossy().into_owned()
    } else {
        first
    }
}

fn apply_kugou_kv(auth: &mut KuGouCookieAuth, token_strong: &mut bool, k: &str, v: &str) {
    let k = k.trim();
    let v = v.trim().trim_matches('"').trim_matches('\'');
    if k.is_empty() || v.is_empty() {
        return;
    }
    if k.eq_ignore_ascii_case("token") || k.eq_ignore_ascii_case("kugou_api_token") {
        auth.token = decode_cookie_val_twice(v);
        *token_strong = true;
    } else if k.eq_ignore_ascii_case("t") && !*token_strong && v.len() >= 16 {
        // Ignore short unrelated analytics `t=` cookies unless no explicit token is present.
        auth.token = decode_cookie_val_twice(v);
    } else if k.eq_ignore_ascii_case("userid")
        || k.eq_ignore_ascii_case("kugooid")
        || (k.eq_ignore_ascii_case("uid") && auth.userid == 0)
    {
        if let Ok(u) = v.parse::<u64>() {
            if u > 0 {
                auth.userid = u;
            }
        }
    } else if k.eq_ignore_ascii_case("dfid")
        || k.eq_ignore_ascii_case("kg_dfid")
        || k.eq_ignore_ascii_case("kugou_api_dfid")
    {
        if v != "-" && auth.dfid.is_empty() {
            auth.dfid = decode_cookie_val_twice(v);
        }
    } else if k.eq_ignore_ascii_case("mid")
        || k.eq_ignore_ascii_case("kugou_api_mid")
        || k.eq_ignore_ascii_case("kg_mid")
        || (k.eq_ignore_ascii_case("kg_mid_temp") && auth.mid.is_empty())
    {
        if v != "-" {
            auth.mid = decode_cookie_val_twice(v);
        }
    } else if k.eq_ignore_ascii_case("t1") {
        auth.t1 = decode_cookie_val_twice(v);
    } else if k.eq_ignore_ascii_case("vip_token") || k.eq_ignore_ascii_case("viptoken") {
        auth.vip_token = decode_cookie_val_twice(v);
    } else if k.eq_ignore_ascii_case("vip_type") || k.eq_ignore_ascii_case("viptype") {
        if let Ok(vt) = v.parse::<u32>() {
            if vt > 0 {
                auth.vip_type = vt;
            }
        }
    } else if k.eq_ignore_ascii_case("appid") || k.eq_ignore_ascii_case("a_id") {
        if v.chars().all(|c| c.is_ascii_digit()) {
            auth.appid = v.to_string();
        }
    } else if k.eq_ignore_ascii_case("kugoo") {
        // Official kugou.com web cookie (often URL-encoded): `KuGoo=KugooID=12345&a_id=1014&t=<token>&...`
        let decoded = decode_cookie_val_twice(v);
        for sub in decoded.split('&') {
            if let Some((sk, sv)) = sub.split_once('=') {
                let sk = sk.trim();
                let sv = sv.trim();
                if sk.eq_ignore_ascii_case("KugooID") && auth.userid == 0 {
                    if let Ok(u) = sv.parse::<u64>() {
                        if u > 0 {
                            auth.userid = u;
                        }
                    }
                } else if sk.eq_ignore_ascii_case("t") && !sv.is_empty() && !*token_strong {
                    auth.token = sv.to_string();
                    *token_strong = true;
                } else if sk.eq_ignore_ascii_case("a_id")
                    && auth.appid.is_empty()
                    && sv.chars().all(|c| c.is_ascii_digit())
                {
                    auth.appid = sv.to_string();
                } else if sk.eq_ignore_ascii_case("vip_type") && auth.vip_type == 0 {
                    if let Ok(vt) = sv.parse::<u32>() {
                        auth.vip_type = vt;
                    }
                }
            }
        }
    }
}

/// Parses KuGou credentials from `token=...; userid=...`, browser `KuGoo=KugooID=...&t=...`
/// (raw or URL-encoded), DevTools tab-separated rows, or JSON cookie exports.
pub fn parse_kugou_cookie(raw: &str) -> KuGouCookieAuth {
    let mut auth = KuGouCookieAuth::default();
    let mut token_strong = false;
    let trimmed_raw = raw.trim();
    if trimmed_raw.is_empty() {
        return auth;
    }

    // JSON object (`{"token":"...","userid":123}`) or array (`[{"name":"KuGoo","value":"..."}]`)
    if (trimmed_raw.starts_with('{') && trimmed_raw.ends_with('}'))
        || (trimmed_raw.starts_with('[') && trimmed_raw.ends_with(']'))
    {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed_raw) {
            match val {
                Value::Object(map) => {
                    for (k, v) in map {
                        let vs = match v {
                            Value::String(s) => s,
                            Value::Number(n) => n.to_string(),
                            _ => continue,
                        };
                        apply_kugou_kv(&mut auth, &mut token_strong, &k, &vs);
                    }
                    if auth.has_auth() {
                        return auth;
                    }
                }
                Value::Array(arr) => {
                    for item in arr {
                        let Some(name) = item.get("name").and_then(Value::as_str) else {
                            continue;
                        };
                        let value = item
                            .get("value")
                            .and_then(|v| match v {
                                Value::String(s) => Some(s.clone()),
                                Value::Number(n) => Some(n.to_string()),
                                _ => None,
                            })
                            .unwrap_or_default();
                        apply_kugou_kv(&mut auth, &mut token_strong, name, &value);
                    }
                    if auth.has_auth() {
                        return auth;
                    }
                }
                _ => {}
            }
        }
    }

    for line in trimmed_raw.lines() {
        let mut l = line.trim();
        if l.is_empty() {
            continue;
        }
        // Strip leading `Cookie:` / `Set-Cookie:` header labels case-insensitively
        for prefix in ["set-cookie:", "cookie:"] {
            if l.get(..prefix.len()).is_some_and(|label| label.eq_ignore_ascii_case(prefix)) {
                l = l[prefix.len()..].trim();
                break;
            }
        }
        // DevTools Application -> Cookies tab-separated row (`name\tvalue\tdomain...`)
        if l.contains('\t') {
            let mut cols = l.split('\t');
            if let (Some(k), Some(v)) = (cols.next(), cols.next()) {
                if !k.contains('=') && !k.contains(';') {
                    apply_kugou_kv(&mut auth, &mut token_strong, k, v);
                    continue;
                }
            }
        }
        for seg in l.split(';') {
            let s = seg.trim();
            if let Some((k_raw, v_raw)) = s.split_once('=') {
                apply_kugou_kv(&mut auth, &mut token_strong, k_raw, v_raw);
            }
        }
    }
    auth
}

/// Normalizes a raw KuGou cookie string if it contains valid `userid` + `token`.
pub fn normalize_kugou_cookie(raw: &str) -> String {
    let auth = parse_kugou_cookie(raw);
    if auth.has_auth() {
        auth.to_normalized_cookie()
    } else {
        String::new()
    }
}

/// Returns `true` if `raw` contains an unambiguous KuGou cookie marker (used for smart Ctrl+V paste).
pub fn looks_like_kugou_cookie(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    let has_marker = lower.contains("kugooid=")
        || lower.contains("kugooid%3d")
        || lower.contains("kugoo=")
        || lower.contains("kugou_api_")
        || lower.contains("kg_dfid=")
        || lower.contains("kg_mid=")
        || lower.contains("kugou.com")
        || (lower.contains("userid=") && lower.contains("token=") && !lower.contains("music_u="));
    has_marker && parse_kugou_cookie(raw).has_auth()
}

// ============================================================================
// Pure-Rust RSA-1024 & KuGou Request Signing / AES Helpers
// ============================================================================

type U1024 = [u64; 16]; // little-endian limbs

fn u1024_from_be_bytes(bytes: &[u8; 128]) -> U1024 {
    let mut limbs = [0u64; 16];
    for i in 0..16 {
        let off = (15 - i) * 8;
        limbs[i] = u64::from_be_bytes([
            bytes[off],
            bytes[off + 1],
            bytes[off + 2],
            bytes[off + 3],
            bytes[off + 4],
            bytes[off + 5],
            bytes[off + 6],
            bytes[off + 7],
        ]);
    }
    limbs
}

fn u1024_to_be_bytes(limbs: &U1024) -> [u8; 128] {
    let mut out = [0u8; 128];
    for i in 0..16 {
        let off = (15 - i) * 8;
        out[off..off + 8].copy_from_slice(&limbs[i].to_be_bytes());
    }
    out
}

fn u1024_ge(a: &U1024, b: &U1024) -> bool {
    for i in (0..16).rev() {
        if a[i] != b[i] {
            return a[i] > b[i];
        }
    }
    true
}

fn u1024_add_assign(a: &mut U1024, b: &U1024) -> bool {
    let mut carry = 0u128;
    for i in 0..16 {
        let sum = (a[i] as u128) + (b[i] as u128) + carry;
        a[i] = sum as u64;
        carry = sum >> 64;
    }
    carry != 0
}

fn u1024_sub_assign(a: &mut U1024, b: &U1024) {
    let mut borrow = 0u128;
    for i in 0..16 {
        let av = a[i] as u128;
        let bv = (b[i] as u128) + borrow;
        if av >= bv {
            a[i] = (av - bv) as u64;
            borrow = 0;
        } else {
            a[i] = ((1u128 << 64) + av - bv) as u64;
            borrow = 1;
        }
    }
}

fn u1024_shl1(a: &mut U1024) -> bool {
    let mut carry = 0u64;
    for limb in a.iter_mut() {
        let next_carry = *limb >> 63;
        *limb = (*limb << 1) | carry;
        carry = next_carry;
    }
    carry != 0
}

fn u1024_mul_mod(a: &U1024, b: &U1024, m: &U1024) -> U1024 {
    let mut acc = [0u64; 16];
    let mut cur = *a;
    while u1024_ge(&cur, m) {
        u1024_sub_assign(&mut cur, m);
    }
    for i in 0..16 {
        let limb = b[i];
        for bit in 0..64 {
            if (limb >> bit) & 1 != 0 {
                let ov = u1024_add_assign(&mut acc, &cur);
                if ov || u1024_ge(&acc, m) {
                    u1024_sub_assign(&mut acc, m);
                }
            }
            let ov = u1024_shl1(&mut cur);
            if ov || u1024_ge(&cur, m) {
                u1024_sub_assign(&mut cur, m);
            }
        }
    }
    acc
}

fn rsa1024_encrypt_block_hex_with_modulus(block: &[u8; 128], modulus_hex: &str) -> String {
    let m_bytes = hex_to_bytes_128(modulus_hex);
    let modulus = u1024_from_be_bytes(&m_bytes);
    let mut base = u1024_from_be_bytes(block);
    while u1024_ge(&base, &modulus) {
        u1024_sub_assign(&mut base, &modulus);
    }
    let mut result = [0u64; 16];
    result[0] = 1;
    let mut exp = KG_RSA_EXPONENT;
    while exp > 0 {
        if exp & 1 != 0 {
            result = u1024_mul_mod(&result, &base, &modulus);
        }
        exp >>= 1;
        if exp > 0 {
            base = u1024_mul_mod(&base, &base, &modulus);
        }
    }
    bytes_to_hex_lower(&u1024_to_be_bytes(&result))
}

/// Raw RSA-1024 encryption with right zero-padding (matches KuGou `cryptoRSAEncrypt`).
pub fn rsa_encrypt_raw_hex_for_lite(data: &[u8], is_lite: bool) -> Result<String, String> {
    if data.len() > 128 {
        return Err("RSA 加密数据超出 128 字节上限".to_string());
    }
    let mut block = [0u8; 128];
    block[..data.len()].copy_from_slice(data);
    let modulus = if is_lite {
        KG_LITE_RSA_MODULUS_HEX
    } else {
        KG_RSA_MODULUS_HEX
    };
    Ok(rsa1024_encrypt_block_hex_with_modulus(&block, modulus))
}

pub fn rsa_encrypt_raw_hex(data: &[u8]) -> Result<String, String> {
    rsa_encrypt_raw_hex_for_lite(data, false)
}

/// Standard PKCS#1 v1.5 RSA-1024 encryption (matches KuGou `rsaEncrypt2`).
fn rsa_encrypt_pkcs1_v15_with_pad_hex(
    data: &[u8],
    fixed_pad: Option<u8>,
    is_lite: bool,
) -> Result<String, String> {
    if data.len() > 117 {
        return Err("RSA PKCS#1 v1.5 加密数据超出 117 字节上限".to_string());
    }
    let mut block = [0u8; 128];
    let pad_len = 128 - 3 - data.len();
    block[0] = 0x00;
    block[1] = 0x02;
    if let Some(p) = fixed_pad {
        let non_zero = if p == 0 { 1 } else { p };
        for b in &mut block[2..2 + pad_len] {
            *b = non_zero;
        }
    } else {
        let mut i = 0;
        let mut tmp = [0u8; 32];
        while i < pad_len {
            fill_random_bytes(&mut tmp);
            for &b in &tmp {
                if b != 0 && i < pad_len {
                    block[2 + i] = b;
                    i += 1;
                }
            }
        }
    }
    block[2 + pad_len] = 0x00;
    block[3 + pad_len..].copy_from_slice(data);
    let modulus = if is_lite {
        KG_LITE_RSA_MODULUS_HEX
    } else {
        KG_RSA_MODULUS_HEX
    };
    Ok(rsa1024_encrypt_block_hex_with_modulus(&block, modulus))
}

pub fn rsa_encrypt_pkcs1_v15_hex_for_lite(data: &[u8], is_lite: bool) -> Result<String, String> {
    rsa_encrypt_pkcs1_v15_with_pad_hex(data, None, is_lite)
}

#[allow(dead_code)]
pub fn rsa_encrypt_pkcs1_v15_hex(data: &[u8]) -> Result<String, String> {
    rsa_encrypt_pkcs1_v15_with_pad_hex(data, None, false)
}

fn signature_android_params_with_salt(params: &[(String, String)], body: &str, salt: &str) -> String {
    let mut sorted: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut buf = String::with_capacity(salt.len() * 2 + body.len() + 256);
    buf.push_str(salt);
    for (k, v) in sorted {
        buf.push_str(k);
        buf.push('=');
        buf.push_str(v);
    }
    buf.push_str(body);
    buf.push_str(salt);
    md5_hex(&buf)
}

/// Android gateway request signature: `MD5(SALT + sorted_by_key("k=v") + body + SALT)`.
pub fn signature_android_params(params: &[(String, String)], body: &str) -> String {
    signature_android_params_with_salt(params, body, KG_ANDROID_SALT)
}

/// Web / QR login request signature: `MD5(WEB_SALT + sorted("k=v") + body + WEB_SALT)`.
pub fn signature_web_params(params: &[(String, String)], body: &str) -> String {
    let mut pairs: Vec<String> = params.iter().map(|(k, v)| format!("{k}={v}")).collect();
    pairs.sort();
    let mut buf = String::with_capacity(KG_WEB_SALT.len() * 2 + body.len() + 256);
    buf.push_str(KG_WEB_SALT);
    for p in pairs {
        buf.push_str(&p);
    }
    buf.push_str(body);
    buf.push_str(KG_WEB_SALT);
    md5_hex(&buf)
}

pub fn sign_params_key(data: &str) -> String {
    sign_params_key_for_lite(data, false)
}

pub fn sign_params_key_for_lite(data: &str, is_lite: bool) -> String {
    if is_lite {
        md5_hex(&format!("{KG_LITE_APPID}{KG_LITE_ANDROID_SALT}{KG_LITE_CLIENTVER}{data}"))
    } else {
        md5_hex(&format!("{KG_APPID}{KG_ANDROID_SALT}{KG_CLIENTVER}{data}"))
    }
}

pub fn sign_track_key(hash: &str, mid: &str, userid: u64) -> String {
    md5_hex(&format!(
        "{hash}{KG_TRACK_KEY_SALT}{KG_APPID}{mid}{userid}"
    ))
}

fn sign_track_key_for_appid(hash: &str, mid: &str, userid: u64, appid: &str) -> String {
    let salt = if appid == KG_LITE_APPID {
        KG_LITE_TRACK_KEY_SALT
    } else {
        KG_TRACK_KEY_SALT
    };
    md5_hex(&format!("{hash}{salt}{appid}{mid}{userid}"))
}

fn playlist_aes_encrypt_with_key(plain: &[u8], key: &str) -> Result<String, String> {
    let digest = md5_hex(key);
    let aes_key = &digest.as_bytes()[..16];
    let aes_iv = &digest.as_bytes()[16..32];
    let enc = crate::custom_sources::js_runtime::aes128_encrypt_bytes(plain, "cbc", aes_key, aes_iv)?;
    Ok(general_purpose::STANDARD.encode(enc))
}

fn playlist_aes_decrypt(cipher_raw: &[u8], key: &str) -> Result<Vec<u8>, String> {
    let digest = md5_hex(key);
    let aes_key = &digest.as_bytes()[..16];
    let aes_iv = &digest.as_bytes()[16..32];
    crate::custom_sources::js_runtime::aes128_decrypt_bytes(cipher_raw, "cbc", aes_key, aes_iv)
}

// ============================================================================
// HTTP Request Engine
// ============================================================================

#[derive(Clone, Copy)]
enum SignMode {
    Android,
    Web,
}

struct KgReqOpts<'a> {
    base: &'a str,
    path: &'a str,
    is_post: bool,
    params: Vec<(String, String)>,
    body: Option<String>,
    content_type: Option<&'a str>,
    extra_headers: Vec<(&'a str, String)>,
    sign_mode: SignMode,
    encrypt_key: bool,
    clear_default_params: bool,
    cookie: Option<&'a str>,
    force_dfid: Option<&'a str>,
}

fn build_query_string(params: &[(String, String)]) -> String {
    let mut out = String::with_capacity(params.len() * 24);
    for (i, (k, v)) in params.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        out.push_str(&encode_uri_component(k));
        out.push('=');
        out.push_str(&encode_uri_component(v));
    }
    out
}

fn set_param(params: &mut Vec<(String, String)>, key: &str, val: impl Into<String>) {
    let v = val.into();
    if let Some(existing) = params.iter_mut().find(|(k, _)| k == key) {
        existing.1 = v;
    } else {
        params.push((key.to_string(), v));
    }
}

async fn kg_send_bytes(opts: KgReqOpts<'_>) -> Result<Vec<u8>, String> {
    let auth = opts.cookie.map(parse_kugou_cookie).unwrap_or_default();
    let (_, mid) = ensure_guid_and_mid(&auth.mid);
    let use_lite = auth.is_lite();
    let dfid = opts
        .force_dfid
        .map(str::to_string)
        .unwrap_or_else(|| cached_dfid_for_mode(&auth.dfid, use_lite));
    let ct = now_unix_sec().to_string();
    let eff_default_appid = if use_lite { KG_LITE_APPID } else { KG_APPID };
    let eff_default_ver = if use_lite { KG_LITE_CLIENTVER } else { KG_CLIENTVER };

    let mut params = if opts.clear_default_params {
        Vec::new()
    } else {
        let mut p = vec![
            ("dfid".to_string(), dfid.clone()),
            ("mid".to_string(), mid.clone()),
            ("uuid".to_string(), "-".to_string()),
            ("appid".to_string(), eff_default_appid.to_string()),
            ("clientver".to_string(), eff_default_ver.to_string()),
            ("clienttime".to_string(), ct.clone()),
        ];
        if !auth.token.is_empty() {
            p.push(("token".to_string(), auth.token.clone()));
        }
        if auth.userid > 0 {
            p.push(("userid".to_string(), auth.userid.to_string()));
        }
        p
    };
    for (k, v) in opts.params {
        set_param(&mut params, &k, v);
    }

    let eff_appid = params
        .iter()
        .find(|(k, _)| k == "appid")
        .map(|(_, v)| v.clone())
        .unwrap_or_else(|| eff_default_appid.to_string());

    if opts.encrypt_key {
        let hash = params
            .iter()
            .find(|(k, _)| k == "hash")
            .map(|(_, v)| v.as_str())
            .unwrap_or("");
        let p_mid = params
            .iter()
            .find(|(k, _)| k == "mid")
            .map(|(_, v)| v.as_str())
            .unwrap_or(&mid);
        let p_uid = params
            .iter()
            .find(|(k, _)| k == "userid")
            .and_then(|(_, v)| v.parse::<u64>().ok())
            .unwrap_or(0);
        let track_key = sign_track_key_for_appid(hash, p_mid, p_uid, &eff_appid);
        set_param(&mut params, "key", track_key);
    }

    let body_str = opts.body.unwrap_or_default();
    if !params.iter().any(|(k, _)| k == "signature") {
        match opts.sign_mode {
            SignMode::Android => {
                let salt = if eff_appid == KG_LITE_APPID {
                    KG_LITE_ANDROID_SALT
                } else {
                    KG_ANDROID_SALT
                };
                let sig = signature_android_params_with_salt(&params, &body_str, salt);
                params.push(("signature".to_string(), sig));
            }
            SignMode::Web => {
                let sig = signature_web_params(&params, &body_str);
                params.push(("signature".to_string(), sig));
            }
        }
    }

    let eff_ct = params
        .iter()
        .find(|(k, _)| k == "clienttime")
        .map(|(_, v)| v.clone())
        .unwrap_or(ct);
    let url = format!("{}{}?{}", opts.base, opts.path, build_query_string(&params));

    let mut req = if opts.is_post {
        KG_HTTP.post(&url)
    } else {
        KG_HTTP.get(&url)
    };
    req = req
        .header("User-Agent", KG_USER_AGENT)
        .header("dfid", &dfid)
        .header("mid", &mid)
        .header("clienttime", &eff_ct)
        .header("kg-rc", "1")
        .header("kg-thash", "5d816a0")
        .header("kg-rec", "1")
        .header("kg-rf", "B9EDA08A64250DEFFBCADDEE00F8F25F");

    if opts.is_post {
        if body_str.is_empty() {
            req = req.header("Content-Length", "0");
        } else {
            let ctype = opts
                .content_type
                .unwrap_or("application/json;charset=utf-8");
            req = req.header("Content-Type", ctype).body(body_str);
        }
    }
    for (hk, hv) in opts.extra_headers {
        req = req.header(hk, hv);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("酷狗网络请求失败 ({}): {}", opts.path, e.without_url()))?;
    let ssa = resp
        .headers()
        .get("ssa-code")
        .or_else(|| resp.headers().get("SSA-CODE"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let status = resp.status();
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取酷狗响应失败 ({}): {}", opts.path, e.without_url()))?
        .to_vec();
    crate::perf_monitor::record_net_rx(bytes.len() as u64);
    if let Some(code) = ssa {
        // Never attempt to bypass or spoof SSA/captcha challenges.
        return Err(format!(
            "酷狗服务触发安全验证 (ssa-code={code})，请先在官方酷狗客户端完成验证或稍后重试"
        ));
    }
    if !status.is_success() {
        return Err(format!("酷狗接口返回 HTTP {} ({})", status.as_u16(), opts.path));
    }
    Ok(bytes)
}

async fn kg_send_json(opts: KgReqOpts<'_>) -> Result<Value, String> {
    let path = opts.path.to_string();
    let bytes = kg_send_bytes(opts).await?;
    serde_json::from_slice(&bytes).map_err(|e| format!("解析酷狗 JSON 失败 ({path}): {e}"))
}

fn check_kg_status(json: &Value, context: &str) -> Result<(), String> {
    let status = json.get("status").and_then(Value::as_i64);
    let err_code = json
        .get("error_code")
        .or_else(|| json.get("errcode"))
        .or_else(|| json.get("err_code"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if status == Some(0) || (status != Some(1) && err_code != 0) {
        let msg = json
            .get("error_msg")
            .or_else(|| json.get("errmsg"))
            .or_else(|| json.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("请求被拒绝");
        return Err(format!("{context}: {msg} (code={err_code})"));
    }
    Ok(())
}

/// Ensures a server-issued `dfid` is available (registering once via `/risk/v3/r_register_dev`).
pub async fn ensure_registered_dfid(cookie: Option<&str>) -> Result<(String, String), String> {
    let auth = cookie.map(parse_kugou_cookie).unwrap_or_default();
    let is_lite = auth.is_lite();
    let (guid, mid) = ensure_guid_and_mid(&auth.mid);
    let existing = cached_dfid_for_mode(&auth.dfid, is_lite);
    if existing != "-" {
        return Ok((existing, mid));
    }

    let _guard = KG_REGISTER_LOCK.lock().await;
    let existing2 = cached_dfid_for_mode(&auth.dfid, is_lite);
    if existing2 != "-" {
        return Ok((existing2, mid));
    }

    let aes_key = random_alnum_lower(6);
    let payload = json!({
        "brand": "Redmi",
        "device": "marble",
        "manufacturer": "Xiaomi",
        "imei": guid,
        "uuid": guid,
        "buildSerial": "unknown",
        "batteryLevel": 100,
        "batteryStatus": 3
    });
    let payload_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let enc_b64 = playlist_aes_encrypt_with_key(&payload_bytes, &aes_key)?;
    let p_json_str = json!({
        "aes": aes_key,
        "uid": auth.userid,
        "token": auth.token
    })
    .to_string();
    // Long KuGou tokens (e.g. 96+ hex chars) exceed RSA-1024 PKCS#1 v1.5's 117-byte block limit;
    // register an anonymous device `dfid` in that case instead of failing device setup.
    let p_hex = if p_json_str.len() <= 117 {
        rsa_encrypt_pkcs1_v15_hex_for_lite(p_json_str.as_bytes(), is_lite)?
    } else {
        let anon = json!({ "aes": aes_key, "uid": "", "token": "" }).to_string();
        rsa_encrypt_pkcs1_v15_hex_for_lite(anon.as_bytes(), is_lite)?
    };

    let raw = kg_send_bytes(KgReqOpts {
        base: KG_USER_SERVICE_BASE,
        path: "/risk/v3/r_register_dev",
        is_post: true,
        params: vec![
            ("part".to_string(), "1".to_string()),
            ("platid".to_string(), "1".to_string()),
            ("p".to_string(), p_hex),
        ],
        body: Some(enc_b64),
        content_type: Some("text/plain;charset=utf-8"),
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: Some("-"),
    })
    .await?;

    let dec_bytes = playlist_aes_decrypt(&raw, &aes_key).unwrap_or(raw);
    let json: Value =
        serde_json::from_slice(&dec_bytes).map_err(|e| format!("解析酷狗设备注册响应失败: {e}"))?;
    check_kg_status(&json, "酷狗设备注册失败")?;
    let dfid = json
        .pointer("/data/dfid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "-")
        .ok_or_else(|| "酷狗设备注册未返回有效 dfid".to_string())?
        .to_string();

    if let Ok(mut g) = KG_DEVICE.lock() {
        if is_lite {
            g.lite_dfid = dfid.clone();
        } else {
            g.dfid = dfid.clone();
        }
        if g.mid.is_empty() {
            g.mid = mid.clone();
        }
    }
    Ok((dfid, mid))
}

// ============================================================================
// Authentication: QR Login & Account Verification
// ============================================================================

/// Returns a normalized KuGou cookie with `appid` explicitly overridden (e.g. `3116` for Concept Edition).
pub fn with_cookie_appid(raw_cookie: &str, appid: &str) -> String {
    let mut auth = parse_kugou_cookie(raw_cookie);
    auth.appid = appid.trim().to_string();
    auth.to_normalized_cookie()
}

/// Merges verified `vip_type` / `vip_token` into `raw_cookie` without overwriting `token`, `userid`,
/// `dfid`, `mid`, `t1`, or `appid`. Returns `Some(updated)` only when a new VIP field is added.
pub fn merge_verified_vip_into_cookie(
    raw_cookie: &str,
    vip_type: u32,
    vip_token: &str,
) -> Option<String> {
    let mut auth = parse_kugou_cookie(raw_cookie);
    if !auth.has_auth() {
        return None;
    }
    let mut changed = false;
    if vip_type > auth.vip_type {
        auth.vip_type = vip_type;
        changed = true;
    }
    let vt = vip_token.trim();
    if !vt.is_empty() && auth.vip_token.trim().is_empty() {
        auth.vip_token = vt.to_string();
        changed = true;
    }
    changed.then(|| auth.to_normalized_cookie())
}

/// Generates a KuGou QR code login session rendered natively via `NetEaseQrState` matrix.
pub async fn generate_qr_login() -> Result<NetEaseQrState, String> {
    generate_qr_login_with_mode(KuGouQrLoginMode::Standard).await
}

/// Generates a KuGou QR code login session for either Standard (`1005`) or Concept Edition (`3116`).
pub async fn generate_qr_login_with_mode(mode: KuGouQrLoginMode) -> Result<NetEaseQrState, String> {
    let _ = ensure_registered_dfid(None).await;
    let target_appid = mode.appid();
    let qr_txt = format!("https://h5.kugou.com/apps/loginQRCode/html/index.html?appid={target_appid}&");
    let json = kg_send_json(KgReqOpts {
        base: KG_LOGIN_BASE,
        path: "/v2/qrcode",
        is_post: false,
        params: vec![
            ("appid".to_string(), KG_QR_APPID.to_string()),
            ("type".to_string(), "1".to_string()),
            ("plat".to_string(), "4".to_string()),
            ("qrcode_txt".to_string(), qr_txt),
            ("srcappid".to_string(), KG_SRCAPPID.to_string()),
        ],
        body: None,
        content_type: None,
        extra_headers: Vec::new(),
        sign_mode: SignMode::Web,
        encrypt_key: false,
        clear_default_params: false,
        cookie: None,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗二维码失败")?;
    let key = json
        .pointer("/data/qrcode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "酷狗二维码接口未返回 qrcode".to_string())?
        .to_string();

    let qr_url = format!("https://h5.kugou.com/apps/loginQRCode/html/index.html?qrcode={key}");
    let code = QrCode::new(qr_url.as_bytes()).map_err(|e| format!("生成二维码矩阵失败: {e}"))?;
    let width = code.width();
    let modules: Vec<bool> = code
        .to_colors()
        .into_iter()
        .map(|c| matches!(c, QrColor::Dark))
        .collect();

    let status_text = match mode {
        KuGouQrLoginMode::Standard => "请使用手机「酷狗音乐」扫码登录".to_string(),
        KuGouQrLoginMode::Concept => "请使用手机「酷狗概念版」扫码登录".to_string(),
    };
    Ok(NetEaseQrState {
        unikey: key,
        qr_url,
        qr_width: width,
        qr_modules: modules,
        status_code: 1,
        status_text,
    })
}

/// Polls KuGou QR code scan status (`0` expired, `1` waiting, `2` scanned, `4` confirmed).
pub async fn poll_qr_login(qrcode_key: &str) -> Result<KuGouQrPollResult, String> {
    poll_qr_login_with_mode(qrcode_key, KuGouQrLoginMode::Standard).await
}

/// Polls KuGou QR code scan status for either Standard (`1005`) or Concept Edition (`3116`).
pub async fn poll_qr_login_with_mode(
    qrcode_key: &str,
    mode: KuGouQrLoginMode,
) -> Result<KuGouQrPollResult, String> {
    let key = qrcode_key.trim();
    if key.is_empty() {
        return Err("二维码 key 为空".to_string());
    }
    let (guid, mid) = ensure_guid_and_mid("");
    let dfid = cached_dfid_for_mode("", mode == KuGouQrLoginMode::Concept);
    let mut params = vec![
        ("plat".to_string(), "4".to_string()),
        ("appid".to_string(), mode.appid().to_string()),
        ("srcappid".to_string(), KG_SRCAPPID.to_string()),
        ("qrcode".to_string(), key.to_string()),
        ("dev".to_string(), guid.chars().take(10).collect()),
    ];
    if mode == KuGouQrLoginMode::Concept {
        params.push(("clientver".to_string(), KG_LITE_CLIENTVER.to_string()));
    }
    let json = kg_send_json(KgReqOpts {
        base: KG_LOGIN_BASE,
        path: "/v2/get_userinfo_qrcode",
        is_post: false,
        params,
        body: None,
        content_type: None,
        extra_headers: Vec::new(),
        sign_mode: SignMode::Web,
        encrypt_key: false,
        clear_default_params: false,
        cookie: None,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "查询酷狗扫码状态失败")?;
    let data = json.get("data").unwrap_or(&Value::Null);
    let status = data.get("status").and_then(Value::as_i64).unwrap_or(1);
    match status {
        0 => Ok(KuGouQrPollResult {
            code: 0,
            message: "二维码已过期，请点击「刷新二维码」".to_string(),
            ..Default::default()
        }),
        1 => Ok(KuGouQrPollResult {
            code: 1,
            message: match mode {
                KuGouQrLoginMode::Standard => "等待使用手机「酷狗音乐」扫描二维码…".to_string(),
                KuGouQrLoginMode::Concept => "等待使用手机「酷狗概念版」扫描二维码…".to_string(),
            },
            ..Default::default()
        }),
        2 => {
            let nick = data
                .get("nickname")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let msg = if nick.is_empty() {
                "已扫描，请在手机端确认登录".to_string()
            } else {
                format!("已扫描（{nick}），请在手机端确认登录")
            };
            Ok(KuGouQrPollResult {
                code: 2,
                message: msg,
                ..Default::default()
            })
        }
        4 => {
            let token = data
                .get("token")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let uid = value_as_u64(data.get("userid"));
            let nickname = data
                .get("nickname")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if token.is_empty() || uid == 0 {
                return Ok(KuGouQrPollResult {
                    code: 0,
                    message: "扫码已确认但未返回有效 token / userid".to_string(),
                    ..Default::default()
                });
            }
            let auth = KuGouCookieAuth {
                token,
                userid: uid,
                dfid: if dfid == "-" { String::new() } else { dfid.clone() },
                mid: mid.clone(),
                t1: data
                    .get("t1")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                vip_token: data
                    .get("vip_token")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                vip_type: value_as_u64(data.get("vip_type")) as u32,
                appid: if mode == KuGouQrLoginMode::Concept {
                    KG_LITE_APPID.to_string()
                } else {
                    String::new()
                },
            };
            let ok_msg = match mode {
                KuGouQrLoginMode::Standard => "酷狗扫码登录成功".to_string(),
                KuGouQrLoginMode::Concept => "酷狗概念版扫码登录成功".to_string(),
            };
            Ok(KuGouQrPollResult {
                code: 4,
                message: ok_msg,
                cookie: Some(auth.to_normalized_cookie()),
                uid,
                nickname,
                dfid: auth.dfid,
                mid: auth.mid,
            })
        }
        other => Ok(KuGouQrPollResult {
            code: other,
            message: format!("等待确认 (status={other})"),
            ..Default::default()
        }),
    }
}

fn vip_label_for_product_type(ptype: &str) -> (u8, &'static str, u32) {
    match ptype {
        "suvip" => (3, "超级 VIP", 6),
        "svip" => (2, "豪华 VIP", 6),
        "tvip" => (2, "概念版 VIP", 6),
        _ => (1, "酷狗 VIP", 1),
    }
}

/// Verifies stored KuGou `token`/`userid` credentials and returns nickname + VIP label.
pub async fn verify_account(raw_cookie: &str) -> Result<KuGouAccountInfo, String> {
    let auth = parse_kugou_cookie(raw_cookie);
    if !auth.has_auth() {
        return Ok(KuGouAccountInfo {
            logged_in: false,
            message: "未检测到包含 userid 与 token 的酷狗登录凭证".to_string(),
            ..Default::default()
        });
    }
    let is_lite = auth.is_lite();
    let (dfid, mid) = ensure_registered_dfid(Some(raw_cookie))
        .await
        .unwrap_or_else(|_| (cached_dfid_for_mode(&auth.dfid, is_lite), ensure_guid_and_mid(&auth.mid).1));
    let ct = now_unix_sec();
    let mut nickname = String::new();
    let mut avatar_url = String::new();
    let mut info_ok = false;
    let mut info_err = String::new();

    let pk_json_str = json!({
        "token": auth.token,
        "clienttime": ct,
    })
    .to_string();
    // Raw RSA-1024 caps input at 128 bytes; long tokens (96+ chars) fall back to union_vip / cloudlist probe below.
    if pk_json_str.len() <= 128 {
        if let Ok(pk_raw) = rsa_encrypt_raw_hex_for_lite(pk_json_str.as_bytes(), is_lite) {
            let pk = pk_raw.to_ascii_uppercase();
            let body = json!({
                "visit_time": ct,
                "usertype": 1,
                "p": pk,
                "userid": auth.userid,
            });
            match kg_send_json(KgReqOpts {
                base: KG_GATEWAY_BASE,
                path: "/v3/get_my_info",
                is_post: true,
                params: vec![("plat".to_string(), "1".to_string())],
                body: Some(body.to_string()),
                content_type: Some("application/json;charset=utf-8"),
                extra_headers: vec![("x-router", "usercenter.kugou.com".to_string())],
                sign_mode: SignMode::Android,
                encrypt_key: false,
                clear_default_params: false,
                cookie: Some(raw_cookie),
                force_dfid: Some(&dfid),
            })
            .await
            {
                Ok(json) => match check_kg_status(&json, "酷狗账号验证失败") {
                    Ok(()) => {
                        let data = json.get("data").unwrap_or(&Value::Null);
                        nickname = first_non_empty_str(data, &["nickname", "username", "name"])
                            .unwrap_or_default();
                        avatar_url = first_non_empty_str(data, &["pic", "user_pic", "head_img"])
                            .and_then(|s| normalize_cover_url(&s))
                            .unwrap_or_default();
                        info_ok = true;
                    }
                    Err(e) => info_err = e,
                },
                Err(e) => info_err = e,
            }
        }
    }

    // Best-effort VIP query (also validates sessions when `/v3/get_my_info` cannot encrypt a >128B token)
    let mut is_vip = false;
    let mut vip_tier: u8 = 0;
    let mut vip_type: u32 = auth.vip_type;
    let mut vip_token = auth.vip_token.clone();
    let mut vip_label = String::new();
    let mut vip_call_ok = false;
    if let Ok(vj) = kg_send_json(KgReqOpts {
        base: KG_VIP_BASE,
        path: "/v1/get_union_vip",
        is_post: false,
        params: vec![("busi_type".to_string(), "concept".to_string())],
        body: None,
        content_type: None,
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie: Some(raw_cookie),
        force_dfid: Some(&dfid),
    })
    .await
    {
        if vj.get("status").and_then(Value::as_i64) == Some(1) {
            vip_call_ok = true;
        }
        if vip_token.is_empty() {
            if let Some(vt) = vj.pointer("/data/vip_token").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                vip_token = vt.to_string();
            }
        }
        let top_vtype = value_as_u64(vj.pointer("/data/vip_type")) as u32;
        if top_vtype > 0 && vip_type == 0 {
            vip_type = top_vtype;
        }
        if let Some(busi) = vj.pointer("/data/busi_vip").and_then(Value::as_array) {
            for item in busi {
                let active = item.get("is_vip").and_then(Value::as_i64).unwrap_or(0) == 1
                    || item
                        .get("is_paid_vip")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                        == 1;
                if active {
                    is_vip = true;
                    let ptype = item
                        .get("product_type")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let (tier, label, fallback_vt) = vip_label_for_product_type(ptype);
                    if tier >= vip_tier {
                        vip_tier = tier;
                        vip_label = label.to_string();
                    }
                    let ivt = value_as_u64(item.get("vip_type")) as u32;
                    if ivt > vip_type {
                        vip_type = ivt;
                    } else if vip_type == 0 {
                        vip_type = fallback_vt;
                    }
                    if vip_token.is_empty() {
                        if let Some(vt) = item.get("vip_token").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                            vip_token = vt.to_string();
                        }
                    }
                }
            }
        } else if vj.pointer("/data/is_vip").and_then(Value::as_i64).unwrap_or(0) == 1 {
            is_vip = true;
            vip_label = "酷狗 VIP".to_string();
            if vip_type == 0 {
                vip_type = 6;
            }
        }
    }
    if !info_ok {
        // Fallback validation: if `/v1/get_union_vip` succeeded and returned an account payload, or cloudlist works, accept session.
        let cloud_ok = fetch_user_playlists(raw_cookie).await.is_ok();
        if !cloud_ok && !(vip_call_ok && is_vip) {
            let is_web_cookie = auth.appid == "1014";
            let reason = if is_web_cookie {
                format!(
                    "该 Cookie 来自酷狗网页端 (a_id=1014)，客户端网关校验未通过（{}）；请优先使用「扫码登录」获取完整客户端凭证",
                    if info_err.is_empty() { "令牌无效或仅限网页端" } else { info_err.as_str() }
                )
            } else if !info_err.is_empty() {
                info_err
            } else {
                "酷狗账号验证失败，请确认 Cookie 中的 userid 与 token 未过期，或改用「扫码登录」".to_string()
            };
            return Ok(KuGouAccountInfo {
                logged_in: false,
                uid: auth.userid,
                message: reason,
                dfid,
                mid,
                ..Default::default()
            });
        }
    }
    let updated_cookie = if vip_call_ok {
        merge_verified_vip_into_cookie(raw_cookie, vip_type, &vip_token)
    } else {
        None
    };
    crate::logger::info(
        "kugou",
        &format!(
            "Account verified (is_lite={}, is_vip={}, vip_label={}, vip_type={}, has_vip_token={}, has_dfid={})",
            is_lite,
            is_vip,
            if vip_label.is_empty() { "-" } else { vip_label.as_str() },
            vip_type,
            !vip_token.is_empty(),
            dfid != "-" && !dfid.is_empty()
        ),
    );
    if auth.userid > 0 && (vip_type > 0 || !vip_token.is_empty()) {
        if let Ok(mut map) = KG_VIP_CACHE.lock() {
            map.insert(auth.userid, (vip_type, vip_token));
        }
    }
    if nickname.is_empty() {
        nickname = format!("用户 {}", auth.userid);
    }

    let message = if is_lite {
        if is_vip && !vip_label.is_empty() {
            format!("已登录：{nickname} (概念版 · {vip_label})")
        } else {
            format!("已登录：{nickname} (概念版 · UID {})", auth.userid)
        }
    } else if is_vip && !vip_label.is_empty() {
        format!("已登录：{nickname} ({vip_label})")
    } else {
        format!("已登录：{nickname} (UID {})", auth.userid)
    };

    Ok(KuGouAccountInfo {
        logged_in: true,
        uid: auth.userid,
        nickname,
        avatar_url,
        is_vip,
        vip_label,
        message,
        dfid: if dfid == "-" { String::new() } else { dfid },
        mid,
        is_lite,
        updated_cookie,
    })
}

// ============================================================================
// JSON Extraction Helpers & Unified Track/Card Parsers
// ============================================================================

fn value_as_u64(v: Option<&Value>) -> u64 {
    match v {
        Some(Value::Number(n)) => n.as_u64().or_else(|| n.as_f64().map(|f| f.max(0.0) as u64)).unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<u64>().unwrap_or(0),
        _ => 0,
    }
}

fn value_as_f64(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn value_as_id_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn first_non_empty_str(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(Value::as_str) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn first_valid_hash(candidates: &[Option<&str>]) -> String {
    for c in candidates {
        if let Some(s) = c {
            let t = s.trim();
            if is_valid_hex_hash(t) {
                return t.to_ascii_lowercase();
            }
        }
    }
    String::new()
}

fn split_artist_title(filename: &str) -> (String, String) {
    let t = filename.trim();
    if let Some((ar, ti)) = t.split_once(" - ") {
        (ti.trim().to_string(), ar.trim().to_string())
    } else if let Some((ar, ti)) = t.split_once('-') {
        (ti.trim().to_string(), ar.trim().to_string())
    } else {
        (t.to_string(), String::new())
    }
}

fn strip_em_tags(s: &str) -> String {
    s.replace("<em>", "").replace("</em>", "").trim().to_string()
}

fn join_singer_array(v: Option<&Value>) -> String {
    let Some(arr) = v.and_then(Value::as_array) else {
        return String::new();
    };
    let names: Vec<&str> = arr
        .iter()
        .filter_map(|item| {
            item.get("name")
                .or_else(|| item.get("author_name"))
                .or_else(|| item.get("singername"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .collect();
    names.join(" / ")
}

fn build_track(
    title: String,
    artist: String,
    album: String,
    duration_sec: f64,
    artwork_url: Option<String>,
    meta: KuGouTrackMeta,
) -> Option<AgentTrackInput> {
    let primary = first_valid_hash(&[
        Some(&meta.hash_128),
        Some(&meta.hash_320),
        Some(&meta.hash_flac),
        Some(&meta.hash_high),
    ]);
    if primary.is_empty() {
        return None;
    }
    let clean_title = strip_em_tags(&title);
    if clean_title.is_empty() {
        return None;
    }
    let clean_artist = strip_em_tags(&artist);
    let clean_album = strip_em_tags(&album);
    let mut traits = Vec::new();
    if !meta.hash_high.is_empty() {
        traits.push("hi-res-lossless".to_string());
    }
    if !meta.hash_flac.is_empty() {
        traits.push("lossless".to_string());
    }
    let cat_id = format!("kg:{primary}:{}:{}", meta.mixsongid, meta.album_id);
    let mut cached = meta;
    if cached.artwork_url.is_none() {
        cached.artwork_url = artwork_url.clone();
    }
    cache_track_meta(&primary, cached);

    Some(AgentTrackInput {
        id: make_kugou_track_id(&primary),
        catalog_id: Some(cat_id),
        kind: Some("kg-song".to_string()),
        name: clean_title,
        artist_name: clean_artist,
        album_name: clean_album,
        duration_sec: if duration_sec.is_finite() && duration_sec > 0.0 {
            duration_sec
        } else {
            0.0
        },
        artwork_url,
        audio_traits: traits,
    })
}

fn duration_ms_or_sec(ms_val: Option<&Value>, sec_val: Option<&Value>) -> f64 {
    let ms = value_as_f64(ms_val);
    if ms > 1000.0 {
        return ms / 1000.0;
    }
    let s = value_as_f64(sec_val);
    if s > 0.0 {
        if s > 36000.0 {
            s / 1000.0
        } else {
            s
        }
    } else if ms > 0.0 {
        ms
    } else {
        0.0
    }
}

/// Flexible track parser supporting search, rank audio, album songs, playlist tracks, artist audios, FM songs, and daily recs.
pub fn parse_track_value(item: &Value, fallback_album: Option<&str>, fallback_cover: Option<&str>) -> Option<AgentTrackInput> {
    let base = item.get("base").unwrap_or(item);
    let audio = item.get("audio_info").unwrap_or(item);
    let album_info = item.get("album_info").or_else(|| item.get("albuminfo"));
    let deprecated = item.get("deprecated").unwrap_or(&Value::Null);
    let tp = item.get("trans_param").unwrap_or(&Value::Null);

    let mut hash_128 = first_valid_hash(&[
        audio.get("hash_128").and_then(Value::as_str),
        audio.get("hash").and_then(Value::as_str),
        item.get("FileHash").and_then(Value::as_str),
        item.get("file_hash").and_then(Value::as_str),
        item.get("hash").and_then(Value::as_str),
        deprecated.get("hash").and_then(Value::as_str),
    ]);
    let mut hash_320 = first_valid_hash(&[
        audio.get("hash_320").and_then(Value::as_str),
        item.get("HQFileHash").and_then(Value::as_str),
        item.get("320hash").and_then(Value::as_str),
        item.get("hash_320").and_then(Value::as_str),
    ]);
    let mut hash_flac = first_valid_hash(&[
        audio.get("hash_flac").and_then(Value::as_str),
        item.get("SQFileHash").and_then(Value::as_str),
        item.get("hash_flac").and_then(Value::as_str),
        item.get("hashflac").and_then(Value::as_str),
    ]);
    let mut hash_high = first_valid_hash(&[
        audio.get("hash_high").and_then(Value::as_str),
        item.get("ResFileHash").and_then(Value::as_str),
        item.get("SuperFileHash").and_then(Value::as_str),
        item.get("hash_high").and_then(Value::as_str),
    ]);

    // Playlist tracks (`relate_goods`) provide per-bitrate hashes (`level`: 2=128, 4=320, 5=flac, 6=high).
    if let Some(goods) = item.get("relate_goods").and_then(Value::as_array) {
        for g in goods {
            let Some(h) = g.get("hash").and_then(Value::as_str) else {
                continue;
            };
            if !is_valid_hex_hash(h) {
                continue;
            }
            let hl = h.to_ascii_lowercase();
            let lvl = value_as_u64(g.get("level"));
            let br = value_as_u64(g.get("bitrate"));
            if lvl == 6 || br > 1400 {
                if hash_high.is_empty() {
                    hash_high = hl;
                }
            } else if lvl == 5 || br >= 500 {
                if hash_flac.is_empty() {
                    hash_flac = hl;
                }
            } else if lvl == 4 || br >= 256 {
                if hash_320.is_empty() {
                    hash_320 = hl;
                }
            } else if hash_128.is_empty() {
                hash_128 = hl;
            }
        }
    }

    let mixsongid = [
        item.get("album_audio_id"),
        base.get("album_audio_id"),
        item.get("MixSongID"),
        item.get("mixsongid"),
        audio.get("album_audio_id"),
    ]
    .into_iter()
    .map(value_as_u64)
    .find(|&v| v > 0)
    .unwrap_or(0);

    let album_id = [
        item.get("album_id"),
        base.get("album_id"),
        item.get("AlbumID"),
        album_info.and_then(|a| a.get("id")),
    ]
    .into_iter()
    .map(value_as_id_str)
    .find(|s| !s.is_empty() && s != "0")
    .unwrap_or_default();

    let fileid = value_as_u64(item.get("fileid"));

    let mut title = first_non_empty_str(
        base,
        &["audio_name", "ori_audio_name", "songname", "SongName", "OriSongName"],
    )
    .or_else(|| first_non_empty_str(item, &["songname", "audio_name", "ori_audio_name", "SongName", "OriSongName"]))
    .unwrap_or_default();

    let mut artist = first_non_empty_str(
        base,
        &["author_name", "singername", "SingerName"],
    )
    .or_else(|| first_non_empty_str(item, &["author_name", "singername", "SingerName"]))
    .unwrap_or_default();

    if artist.is_empty() {
        artist = join_singer_array(item.get("Singers"))
            .if_empty_then(|| join_singer_array(item.get("authors")))
            .if_empty_then(|| join_singer_array(item.get("singerinfo")));
    }

    if title.is_empty() {
        if let Some(full) = first_non_empty_str(item, &["name", "FileName", "filename"]) {
            let (t, a) = split_artist_title(&full);
            title = t;
            if artist.is_empty() {
                artist = a;
            }
        }
    }
    if artist.is_empty() {
        if let Some(full) = first_non_empty_str(item, &["name", "FileName", "filename"]) {
            let (_, a) = split_artist_title(&full);
            artist = a;
        }
    }

    let album = album_info
        .and_then(|a| first_non_empty_str(a, &["album_name", "albumname", "name"]))
        .or_else(|| first_non_empty_str(base, &["album_name", "albumname"]))
        .or_else(|| first_non_empty_str(item, &["album_name", "AlbumName", "albumname"]))
        .or_else(|| fallback_album.map(str::to_string))
        .unwrap_or_default();

    // Populate album & artist ID caches from rich live track payloads so click-through resolves instantly.
    if !album_id.is_empty() && !album.trim().is_empty() {
        cache_album_id_pair(&strip_em_tags(&album), &strip_em_tags(&artist), &album_id);
    }
    for (arr_key, id_key, name_key) in [
        ("authors", "author_id", "author_name"),
        ("Singers", "id", "name"),
        ("singerinfo", "id", "name"),
    ] {
        if let Some(arr) = item
            .get(arr_key)
            .or_else(|| base.get(arr_key))
            .and_then(Value::as_array)
        {
            for entry in arr {
                let sid = value_as_id_str(
                    entry
                        .get(id_key)
                        .or_else(|| entry.get("author_id"))
                        .or_else(|| entry.get("singerid")),
                );
                if let Some(sn) =
                    first_non_empty_str(entry, &[name_key, "author_name", "singername", "name"])
                {
                    if !sid.is_empty() && sid != "0" {
                        cache_artist_id_pair(&strip_em_tags(&sn), &sid);
                    }
                }
            }
        }
    }

    let dur = duration_ms_or_sec(
        audio
            .get("duration")
            .or_else(|| audio.get("duration_128"))
            .or_else(|| item.get("timelen"))
            .or_else(|| item.get("timelength"))
            .or_else(|| item.get("time"))
            .or_else(|| deprecated.get("duration")),
        item.get("Duration").or_else(|| item.get("duration")),
    );

    let artwork_url = [
        first_non_empty_str(tp, &["union_cover", "sizable_cover"]),
        album_info.and_then(|a| first_non_empty_str(a, &["sizable_cover", "cover", "img"])),
        first_non_empty_str(item, &["album_sizable_cover", "sizable_cover", "cover", "Image", "AlbumImage", "img", "pic"]),
        fallback_cover.map(str::to_string),
    ]
    .into_iter()
    .flatten()
    .find_map(|s| normalize_cover_url(&s));

    build_track(
        title,
        artist,
        album,
        dur,
        artwork_url,
        KuGouTrackMeta {
            hash_128,
            hash_320,
            hash_flac,
            hash_high,
            ogg_128_hash: String::new(),
            ogg_320_hash: String::new(),
            mixsongid,
            album_id,
            artwork_url: None,
            fileid,
        },
    )
}

trait StrFallbackExt {
    fn if_empty_then(self, f: impl FnOnce() -> String) -> String;
}

impl StrFallbackExt for String {
    fn if_empty_then(self, f: impl FnOnce() -> String) -> String {
        if self.trim().is_empty() {
            f()
        } else {
            self
        }
    }
}

pub fn track_to_card(t: AgentTrackInput) -> PlatformCard {
    PlatformCard {
        id: t.id.clone(),
        kind: "kg-song".to_string(),
        title: t.name.clone(),
        subtitle: t.artist_name.clone(),
        description: t.album_name.clone(),
        artwork_url: t.artwork_url.clone(),
        badge: None,
        track_input: Some(t),
        play_count: None,
        item_count: None,
        motion_video_url: None,
        motion_tall_video_url: None,
    }
}

fn parse_playlist_card(item: &Value) -> Option<PlatformCard> {
    let gcid = first_non_empty_str(
        item,
        &["global_collection_id", "gid", "list_create_gid"],
    );
    let specialid = value_as_id_str(item.get("specialid"));
    let id = gcid
        .filter(|s| !s.is_empty())
        .or_else(|| (!specialid.is_empty() && specialid != "0").then_some(specialid))?;
    let title = first_non_empty_str(item, &["specialname", "name", "title"])?;
    let subtitle = first_non_empty_str(item, &["nickname", "username", "show", "intro"])
        .unwrap_or_else(|| "酷狗歌单".to_string());
    let artwork_url = [
        first_non_empty_str(item, &["flexible_cover", "imgurl", "pic", "img", "cover"]),
    ]
    .into_iter()
    .flatten()
    .find_map(|s| normalize_cover_url(&s));
    let count = value_as_u64(item.get("song_count").or_else(|| item.get("songcount")).or_else(|| item.get("count")));
    let play_count = value_as_u64(item.get("play_count").or_else(|| item.get("playcount")));

    Some(PlatformCard {
        id,
        kind: "kg-playlist".to_string(),
        title: strip_em_tags(&title),
        subtitle: strip_em_tags(&subtitle),
        description: first_non_empty_str(item, &["intro"]).unwrap_or_default(),
        artwork_url,
        badge: None,
        track_input: None,
        play_count: (play_count > 0).then_some(play_count),
        item_count: (count > 0).then_some(count as u32),
        motion_video_url: None,
        motion_tall_video_url: None,
    })
}

fn parse_rank_card(item: &Value) -> Option<PlatformCard> {
    let rankid = value_as_u64(item.get("rankid"));
    if rankid == 0 {
        return None;
    }
    let title = first_non_empty_str(item, &["rankname", "name"])?;
    let freq = first_non_empty_str(item, &["update_frequency"]).unwrap_or_default();
    let artwork_url = first_non_empty_str(item, &["img_cover", "imgurl", "img_9", "album_img_9", "banner_9"])
        .and_then(|s| normalize_cover_url(&s));
    let play_count = value_as_u64(item.get("play_times"));
    Some(PlatformCard {
        id: rankid.to_string(),
        kind: "kg-rank".to_string(),
        title,
        subtitle: if freq.is_empty() {
            "酷狗榜单".to_string()
        } else {
            format!("{freq}更新")
        },
        description: first_non_empty_str(item, &["intro"]).unwrap_or_default(),
        artwork_url,
        badge: (!freq.is_empty()).then_some(freq),
        track_input: None,
        play_count: (play_count > 0).then_some(play_count),
        item_count: None,
        motion_video_url: None,
        motion_tall_video_url: None,
    })
}

fn parse_album_card(item: &Value) -> Option<PlatformCard> {
    let id = value_as_id_str(item.get("albumid").or_else(|| item.get("album_id")));
    if id.is_empty() || id == "0" {
        return None;
    }
    let title = first_non_empty_str(item, &["albumname", "album_name", "name"])?;
    let subtitle = first_non_empty_str(item, &["singername", "author_name", "singer"])
        .unwrap_or_default();
    let artwork_url = first_non_empty_str(item, &["sizable_cover", "imgurl", "img", "cover"])
        .and_then(|s| normalize_cover_url(&s));
    let clean_title = strip_em_tags(&title);
    let clean_subtitle = strip_em_tags(&subtitle);
    cache_album_id_pair(&clean_title, &clean_subtitle, &id);
    let count = value_as_u64(item.get("songcount").or_else(|| item.get("song_count")));
    Some(PlatformCard {
        id,
        kind: "kg-album".to_string(),
        title: clean_title,
        subtitle: clean_subtitle,
        description: first_non_empty_str(item, &["intro"]).unwrap_or_default(),
        artwork_url,
        badge: None,
        track_input: None,
        play_count: None,
        item_count: (count > 0).then_some(count as u32),
        motion_video_url: None,
        motion_tall_video_url: None,
    })
}

fn parse_artist_card(item: &Value) -> Option<PlatformCard> {
    // Never fall back to `item.get("id")`, which on `/v4/follow_list` can be account `userid`.
    let id = value_as_id_str(
        item.get("AuthorId")
            .or_else(|| item.get("author_id"))
            .or_else(|| item.get("singerid"))
            .or_else(|| item.get("SingerId")),
    );
    if id.is_empty() || id == "0" {
        return None;
    }
    let title = first_non_empty_str(
        item,
        &["AuthorName", "author_name", "singername", "nickname", "name"],
    )?;
    let fans = value_as_u64(
        item.get("FansNum")
            .or_else(|| item.get("fansnums"))
            .or_else(|| item.get("fanscount")),
    );
    let subtitle = if fans >= 10_000 {
        format!("{:.1} 万粉丝", fans as f64 / 10_000.0)
    } else if fans > 0 {
        format!("{fans} 粉丝")
    } else {
        "酷狗歌手".to_string()
    };
    let artwork_url = first_non_empty_str(
        item,
        &[
            "sizable_avatar",
            "Avatar",
            "avatar",
            "k_pic",
            "pic",
            "imgurl",
        ],
    )
    .or_else(|| {
        item.pointer("/dycover/first_frame_image")
            .and_then(Value::as_str)
            .map(str::to_string)
    })
    .and_then(|s| normalize_cover_url(&s));
    let clean_title = strip_em_tags(&title);
    cache_artist_id_pair(&clean_title, &id);
    Some(PlatformCard {
        id,
        kind: "kg-artist".to_string(),
        title: clean_title,
        subtitle,
        description: String::new(),
        artwork_url,
        badge: None,
        track_input: None,
        play_count: None,
        item_count: None,
        motion_video_url: None,
        motion_tall_video_url: None,
    })
}

fn parse_fm_card(item: &Value) -> Option<PlatformCard> {
    let fmid = value_as_id_str(item.get("fmid"));
    if fmid.is_empty() || fmid == "0" {
        return None;
    }
    let fmtype = value_as_u64(item.get("fmtype")).max(2);
    let title = first_non_empty_str(item, &["fmname", "name"])?;
    let subtitle = first_non_empty_str(item, &["classname", "description"])
        .unwrap_or_else(|| "酷狗电台".to_string());
    let artwork_url = first_non_empty_str(item, &["imgurl", "banner"])
        .and_then(|s| normalize_cover_url(&s));
    Some(PlatformCard {
        id: format!("{fmid}:{fmtype}"),
        kind: "kg-fm".to_string(),
        title,
        subtitle,
        description: first_non_empty_str(item, &["description"]).unwrap_or_default(),
        artwork_url,
        badge: Some("FM".to_string()),
        track_input: None,
        play_count: None,
        item_count: None,
        motion_video_url: None,
        motion_tall_video_url: None,
    })
}

// ============================================================================
// Home, Browse, Radio, Search & Detail APIs
// ============================================================================

async fn fetch_recommended_playlists(
    category_id: u64,
    pagesize: usize,
    cookie: Option<&str>,
) -> Result<Vec<PlatformCard>, String> {
    let auth = cookie.map(parse_kugou_cookie).unwrap_or_default();
    let (_, mid) = ensure_guid_and_mid(&auth.mid);
    let is_lite = auth.is_lite();
    let appid = if is_lite { KG_LITE_APPID } else { KG_APPID };
    let clientver = if is_lite { KG_LITE_CLIENTVER } else { KG_CLIENTVER };
    let ct = now_unix_sec().to_string();
    let body = json!({
        "appid": appid,
        "mid": mid,
        "clientver": clientver,
        "platform": "android",
        "clienttime": ct,
        "userid": auth.userid,
        "module_id": 1,
        "page": 1,
        "pagesize": pagesize,
        "key": sign_params_key_for_lite(&ct, is_lite),
        "special_recommend": {
            "withtag": 1,
            "withsong": 0,
            "sort": 1,
            "ugc": 1,
            "is_selected": 0,
            "withrecommend": 1,
            "area_code": 1,
            "categoryid": category_id,
        },
        "req_multi": 1,
        "retrun_min": 5,
        "return_special_falg": 1,
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v2/special_recommend",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: vec![("x-router", "specialrec.service.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗推荐歌单失败")?;
    let list = json
        .pointer("/data/special_list")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_playlist_card).collect())
        .unwrap_or_default();
    Ok(list)
}

async fn fetch_rank_list(cookie: Option<&str>) -> Result<Vec<PlatformCard>, String> {
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/ocean/v6/rank/list",
        is_post: false,
        params: vec![
            ("plat".to_string(), "2".to_string()),
            ("withsong".to_string(), "1".to_string()),
            ("parentid".to_string(), "0".to_string()),
        ],
        body: None,
        content_type: None,
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗排行榜失败")?;
    let list = json
        .pointer("/data/info")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_rank_card).take(20).collect())
        .unwrap_or_default();
    Ok(list)
}

async fn fetch_new_songs(pagesize: usize, cookie: Option<&str>) -> Result<Vec<AgentTrackInput>, String> {
    let auth = cookie.map(parse_kugou_cookie).unwrap_or_default();
    let body = json!({
        "show_video": 0,
        "filter_original_remarks": 1,
        "user_id": auth.userid,
        "page": 1,
        "pagesize": pagesize,
        "rank_id": 0,
        "area_code": "1",
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/musicadservice/container/v1/newsong_publish",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗新歌速递失败")?;
    let tracks = json
        .get("data")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|v| parse_track_value(v, None, None)).collect())
        .unwrap_or_default();
    Ok(tracks)
}

async fn fetch_new_albums(pagesize: usize, cookie: Option<&str>) -> Result<Vec<PlatformCard>, String> {
    let auth = cookie.map(parse_kugou_cookie).unwrap_or_default();
    let body = json!({
        "apiver": 20,
        "token": auth.token,
        "page": 1,
        "pagesize": pagesize,
        "withpriv": 1,
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/musicadservice/v1/mobile_newalbum_sp",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗新碟上架失败")?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for region in ["chn", "eur", "jpn", "kor"] {
        if let Some(arr) = json.pointer(&format!("/data/{region}")).and_then(Value::as_array) {
            for item in arr.iter().take(6) {
                if let Some(card) = parse_album_card(item) {
                    if seen.insert(card.id.clone()) {
                        out.push(card);
                    }
                }
            }
        }
    }
    Ok(out)
}

pub async fn fetch_radio_stations(cookie: Option<&str>) -> Result<Vec<PlatformCard>, String> {
    let auth = cookie.map(parse_kugou_cookie).unwrap_or_default();
    let (_, mid) = ensure_guid_and_mid(&auth.mid);
    let is_lite = auth.is_lite();
    let appid = if is_lite { KG_LITE_APPID } else { KG_APPID };
    let clientver = if is_lite { KG_LITE_CLIENTVER } else { KG_CLIENTVER };
    let ms = now_unix_ms();
    let body = json!({
        "appid": appid,
        "clientver": clientver,
        "clienttime": ms,
        "mid": mid,
        "key": sign_params_key_for_lite(&ms.to_string(), is_lite),
        "rcmdsongcount": 0,
        "level": 0,
        "area_code": 1,
        "get_tracker": 0,
        "uid": auth.userid,
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v1/rcmd_list",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: vec![("x-router", "fm.service.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗电台失败")?;
    let list = json
        .get("data")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_fm_card).take(24).collect())
        .unwrap_or_default();
    Ok(list)
}

/// Fetches unified Home & Browse shelves for KuGou Music.
pub async fn fetch_home_page_data(cookie: Option<&str>) -> Result<HomePageData, String> {
    let _ = ensure_registered_dfid(cookie).await;
    let is_authed = cookie.map(parse_kugou_cookie).is_some_and(|a| a.has_auth());
    let (pl_res, hires_pl_res, rank_res, song_res, alb_res, fm_res, daily_res) = tokio::join!(
        fetch_recommended_playlists(0, 18, cookie),
        fetch_recommended_playlists(11292, 12, cookie),
        fetch_rank_list(cookie),
        fetch_new_songs(24, cookie),
        fetch_new_albums(12, cookie),
        fetch_radio_stations(cookie),
        async {
            if is_authed {
                fetch_daily_recommendations(cookie.unwrap_or("")).await.ok()
            } else {
                None
            }
        }
    );

    if let (Err(e), Err(_), Err(_)) = (&pl_res, &alb_res, &song_res) {
        return Err(e.clone());
    }
    let playlists = pl_res.unwrap_or_default();
    let hires_playlists = hires_pl_res.unwrap_or_default();
    let ranks = rank_res.unwrap_or_default();
    let new_songs = song_res.unwrap_or_default();
    let new_albums = alb_res.unwrap_or_default();
    let fms = fm_res.unwrap_or_default();

    if playlists.is_empty() && ranks.is_empty() && new_songs.is_empty() {
        return Err("未能获取酷狗音乐主页内容，请检查网络连接".to_string());
    }

    let mut home_sections = Vec::new();
    if let Some(daily) = daily_res.filter(|v| !v.is_empty()) {
        let items: Vec<PlatformCard> = daily.iter().take(12).cloned().map(track_to_card).collect();
        home_sections.push(HomeSection {
            id: "kg_daily".to_string(),
            title: "每日推荐".to_string(),
            subtitle: "根据你的酷狗听歌口味每日更新".to_string(),
            layout: HomeSectionLayout::TrackGrid,
            items,
            tracks: daily.into_iter().take(12).collect(),
            more: ShelfMoreTarget::OpenRoute(LibraryTabKind::ForYou),
        });
    }
    if !playlists.is_empty() {
        home_sections.push(HomeSection {
            id: "kg_rec_playlists".to_string(),
            title: "精选推荐歌单".to_string(),
            subtitle: "热门主题与口碑歌单".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: playlists.clone(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !ranks.is_empty() {
        home_sections.push(HomeSection {
            id: "kg_ranks".to_string(),
            title: "酷狗排行榜".to_string(),
            subtitle: "TOP500、飙升榜与新歌榜".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: ranks.iter().take(12).cloned().collect(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !new_songs.is_empty() {
        let items: Vec<PlatformCard> = new_songs.iter().take(16).cloned().map(track_to_card).collect();
        home_sections.push(HomeSection {
            id: "kg_new_songs".to_string(),
            title: "新歌速递".to_string(),
            subtitle: "近期发行热门单曲".to_string(),
            layout: HomeSectionLayout::TrackGrid,
            items,
            tracks: new_songs.clone(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !fms.is_empty() {
        home_sections.push(HomeSection {
            id: "kg_fm".to_string(),
            title: "随心听电台".to_string(),
            subtitle: "点击立即播放对应主题电台".to_string(),
            layout: HomeSectionLayout::RadioStationRow,
            items: fms.iter().take(12).cloned().collect(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::None,
        });
    }

    let mut browse_sections = Vec::new();
    if !new_albums.is_empty() {
        browse_sections.push(HomeSection {
            id: "kg_new_albums".to_string(),
            title: "新碟上架".to_string(),
            subtitle: "华语、欧美与日韩最新专辑".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: new_albums.clone(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !hires_playlists.is_empty() {
        browse_sections.push(HomeSection {
            id: "kg_hires_playlists".to_string(),
            title: "Hi-Res 品质歌单".to_string(),
            subtitle: "高解析度精选合集".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: hires_playlists,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !ranks.is_empty() {
        browse_sections.push(HomeSection {
            id: "kg_browse_ranks".to_string(),
            title: "全部官方榜单".to_string(),
            subtitle: String::new(),
            layout: HomeSectionLayout::SquareShelf,
            items: ranks,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    Ok(HomePageData {
        home_sections,
        browse_sections,
        albums: new_albums,
        playlists,
        songs: new_songs,
    })
}

pub async fn search_songs_only(
    query: &str,
    pagesize: usize,
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let kw = query.trim();
    if kw.is_empty() {
        return Ok(Vec::new());
    }
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v2/search/song",
        is_post: false,
        params: vec![
            ("keyword".to_string(), kw.to_string()),
            ("page".to_string(), "1".to_string()),
            ("pagesize".to_string(), pagesize.to_string()),
            ("platform".to_string(), "AndroidFilter".to_string()),
            ("iscorrection".to_string(), "1".to_string()),
            ("privilegefilter".to_string(), "0".to_string()),
            ("area_code".to_string(), "1".to_string()),
            ("dopicfull".to_string(), "1".to_string()),
        ],
        body: None,
        content_type: None,
        extra_headers: vec![("x-router", "complexsearch.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "搜索酷狗歌曲失败")?;
    Ok(json
        .pointer("/data/lists")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|v| parse_track_value(v, None, None)).collect())
        .unwrap_or_default())
}

async fn search_category(
    kind: &str,
    query: &str,
    pagesize: usize,
    cookie: Option<&str>,
) -> Vec<Value> {
    let kw = query.trim();
    if kw.is_empty() {
        return Vec::new();
    }
    let (path, params) = if kind == "album" {
        (
            "/v1/search/album".to_string(),
            vec![
                ("keyword".to_string(), kw.to_string()),
                ("page".to_string(), "1".to_string()),
                ("pagesize".to_string(), pagesize.to_string()),
                ("platform".to_string(), "AndroidFilter".to_string()),
                ("iscorrection".to_string(), "1".to_string()),
                ("category".to_string(), "1".to_string()),
                ("sorttype".to_string(), "0".to_string()),
                ("searchsong".to_string(), "0".to_string()),
            ],
        )
    } else {
        (
            format!("/v1/search/{kind}"),
            vec![
                ("keyword".to_string(), kw.to_string()),
                ("page".to_string(), "1".to_string()),
                ("pagesize".to_string(), pagesize.to_string()),
                ("platform".to_string(), "AndroidFilter".to_string()),
                ("iscorrection".to_string(), "1".to_string()),
                ("albumhide".to_string(), "0".to_string()),
                ("nocollect".to_string(), "0".to_string()),
            ],
        )
    };
    kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: &path,
        is_post: false,
        params,
        body: None,
        content_type: None,
        extra_headers: vec![("x-router", "complexsearch.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await
    .ok()
    .and_then(|j| j.pointer("/data/lists").and_then(Value::as_array).cloned())
    .unwrap_or_default()
}

pub async fn search_catalog(query: &str, cookie: Option<&str>) -> Result<KuGouSearchResult, String> {
    let (songs_res, albums_raw, playlists_raw, artists_raw) = tokio::join!(
        search_songs_only(query, 30, cookie),
        search_category("album", query, 12, cookie),
        search_category("special", query, 12, cookie),
        search_category("author", query, 10, cookie),
    );
    let songs = songs_res?;
    Ok(KuGouSearchResult {
        artists: artists_raw.iter().filter_map(parse_artist_card).collect(),
        albums: albums_raw.iter().filter_map(parse_album_card).collect(),
        playlists: playlists_raw.iter().filter_map(parse_playlist_card).collect(),
        songs,
    })
}

fn score_name_match(candidate: &str, target: &str) -> i32 {
    let c = strip_em_tags(candidate).trim().to_lowercase();
    let t = target.trim().to_lowercase();
    if c.is_empty() || t.is_empty() {
        return 0;
    }
    if c == t {
        100
    } else if c.starts_with(&t) || t.starts_with(&c) {
        70
    } else if c.contains(&t) || t.contains(&c) {
        45
    } else {
        10
    }
}

pub async fn resolve_album_by_name(
    album_name: &str,
    artist_name: &str,
    current_track_id: Option<&str>,
    cookie: Option<&str>,
) -> Option<(String, String)> {
    let clean_alb = album_name.trim();
    if clean_alb.is_empty() {
        return None;
    }
    if let Some(tid) = current_track_id {
        if let Some(aid) = cached_track_album_id(tid) {
            cache_album_id_pair(clean_alb, artist_name, &aid);
            return Some((aid, clean_alb.to_string()));
        }
    }
    let clean_art = artist_name.trim();
    if !clean_art.is_empty() {
        let pair_key = format!("{}\0{}", clean_alb.to_lowercase(), clean_art.to_lowercase());
        if let Some(hit) = kg_cache_lookup_id(&KG_ALBUM_ID_CACHE, &pair_key) {
            return Some(hit);
        }
    }
    if let Some(hit) = kg_cache_lookup_id(&KG_ALBUM_ID_CACHE, clean_alb) {
        return Some(hit);
    }
    let query = if clean_art.is_empty() {
        clean_alb.to_string()
    } else {
        format!("{clean_alb} {clean_art}")
    };
    let mut best: Option<(i32, String, String)> = None;
    for raw in search_category("album", &query, 15, cookie).await {
        if let Some(card) = parse_album_card(&raw) {
            let mut score = score_name_match(&card.title, clean_alb);
            if !clean_art.is_empty() {
                let art_low = clean_art.to_lowercase();
                let sub_low = card.subtitle.to_lowercase();
                if sub_low == art_low {
                    score += 50;
                } else if sub_low.contains(&art_low) || art_low.contains(&sub_low) {
                    score += 25;
                }
            }
            if best.as_ref().is_none_or(|b| score > b.0) {
                best = Some((score, card.id, card.title));
            }
        }
    }
    if let Some((_, id, title)) = best {
        cache_album_id_pair(clean_alb, clean_art, &id);
        return Some((id, title));
    }
    // Fallback: search songs to populate album_id cache from track metadata.
    for tr in search_songs_only(&query, 10, cookie).await.unwrap_or_default() {
        if let Some(aid) = cached_track_album_id(&tr.id) {
            if score_name_match(&tr.album_name, clean_alb) >= 45 {
                let nm = if tr.album_name.trim().is_empty() {
                    clean_alb.to_string()
                } else {
                    tr.album_name.clone()
                };
                cache_album_id_pair(&nm, &tr.artist_name, &aid);
                return Some((aid, nm));
            }
        }
    }
    None
}

pub async fn resolve_artist_by_name(
    artist_name: &str,
    cookie: Option<&str>,
) -> Option<(String, String)> {
    let clean = artist_name.trim();
    if clean.is_empty() {
        return None;
    }
    if let Some(hit) = kg_cache_lookup_id(&KG_ARTIST_ID_CACHE, clean) {
        return Some(hit);
    }
    let mut best: Option<(i32, String, String)> = None;
    for raw in search_category("author", clean, 12, cookie).await {
        if let Some(card) = parse_artist_card(&raw) {
            let score = score_name_match(&card.title, clean);
            if best.as_ref().is_none_or(|b| score > b.0) {
                best = Some((score, card.id, card.title));
            }
        }
    }
    if let Some((_, id, title)) = best {
        cache_artist_id_pair(&title, &id);
        return Some((id, title));
    }
    // Fallback: song search populates `KG_ARTIST_ID_CACHE` from `authors`/`Singers`/`singerinfo`.
    let _ = search_songs_only(clean, 10, cookie).await;
    kg_cache_lookup_id(&KG_ARTIST_ID_CACHE, clean)
}

pub async fn fetch_popular_artists(pagesize: usize, cookie: Option<&str>) -> Result<Vec<PlatformCard>, String> {
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/ocean/v6/singer/list",
        is_post: false,
        params: vec![
            ("showtype".to_string(), "2".to_string()),
            ("sextype".to_string(), "0".to_string()),
            ("sort".to_string(), "1".to_string()),
            ("type".to_string(), "0".to_string()),
            ("musician".to_string(), "0".to_string()),
            ("hotsize".to_string(), pagesize.to_string()),
            ("pagesize".to_string(), pagesize.to_string()),
            ("page".to_string(), "1".to_string()),
        ],
        body: None,
        content_type: None,
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗热门歌手失败")?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if let Some(groups) = json.pointer("/data/info").and_then(Value::as_array) {
        for g in groups {
            if let Some(singers) = g.get("singer").and_then(Value::as_array) {
                for s in singers {
                    if let Some(card) = parse_artist_card(s) {
                        if seen.insert(card.id.clone()) {
                            out.push(card);
                        }
                    }
                }
            } else if let Some(card) = parse_artist_card(g) {
                if seen.insert(card.id.clone()) {
                    out.push(card);
                }
            }
        }
    }
    Ok(out)
}

pub async fn fetch_library_albums(cookie: Option<&str>) -> Result<Vec<PlatformCard>, String> {
    let primary = fetch_new_albums(30, cookie).await.unwrap_or_default();
    if !primary.is_empty() {
        return Ok(primary);
    }
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/ocean/v6/album/list",
        is_post: false,
        params: vec![
            ("type".to_string(), "1".to_string()),
            ("page".to_string(), "1".to_string()),
            ("pagesize".to_string(), "30".to_string()),
        ],
        body: None,
        content_type: None,
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗专辑列表失败")?;
    let list = json
        .pointer("/data/info")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_album_card).collect())
        .unwrap_or_default();
    Ok(list)
}

pub async fn fetch_fm_songs(
    fm_spec: &str,
    size: usize,
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let (fmid, fmtype) = match fm_spec.trim().split_once(':') {
        Some((id, ty)) => (id.trim(), ty.trim().parse::<u64>().unwrap_or(2)),
        None => (fm_spec.trim(), 2),
    };
    let fmid = if fmid.is_empty() { "1" } else { fmid };
    let auth = cookie.map(parse_kugou_cookie).unwrap_or_default();
    let (_, mid) = ensure_guid_and_mid(&auth.mid);
    let ms = now_unix_ms();
    let body = json!({
        "appid": KG_APPID,
        "area_code": 1,
        "clienttime": ms,
        "clientver": KG_CLIENTVER,
        "data": [{
            "fmid": fmid,
            "fmtype": fmtype,
            "offset": -1,
            "size": size.clamp(1, 50),
            "singername": "",
        }],
        "get_tracker": 1,
        "key": sign_params_key(&ms.to_string()),
        "mid": mid,
        "uid": auth.userid,
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v1/app_song_list_offset",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: vec![("x-router", "fm.service.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗电台歌曲失败")?;
    let songs = json
        .pointer("/data/0/songs")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|v| parse_track_value(v, None, None)).collect())
        .unwrap_or_default();
    Ok(songs)
}

pub async fn fetch_platform_detail(
    kind: &str,
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<PlatformDetail, String> {
    let _ = ensure_registered_dfid(cookie).await;
    match kind {
        "kg-rank" => fetch_rank_detail(id, title_hint, cookie).await,
        "kg-album" => fetch_album_detail(id, title_hint, cookie).await,
        "kg-artist" => fetch_artist_detail(id, title_hint, cookie).await,
        "kg-fm" => {
            let tracks = fetch_fm_songs(id, 30, cookie).await?;
            Ok(PlatformDetail {
                id: id.to_string(),
                kind: "kg-fm".to_string(),
                title: if title_hint.is_empty() {
                    "酷狗电台".to_string()
                } else {
                    title_hint.to_string()
                },
                subtitle: "酷狗音乐电台".to_string(),
                artwork_url: tracks.first().and_then(|t| t.artwork_url.clone()),
                tracks,
                ..Default::default()
            })
        }
        "kg-daily" => {
            let ck = cookie.unwrap_or("");
            if !parse_kugou_cookie(ck).has_auth() {
                return Err("请先在设置中登录酷狗账号后再查看每日推荐".to_string());
            }
            let tracks = fetch_daily_recommendations(ck).await?;
            Ok(PlatformDetail {
                id: "daily".to_string(),
                kind: "kg-daily".to_string(),
                title: "每日推荐".to_string(),
                subtitle: "酷狗音乐 · 根据听歌口味生成".to_string(),
                artwork_url: tracks.first().and_then(|t| t.artwork_url.clone()),
                total_track_count: Some(tracks.len()),
                tracks,
                ..Default::default()
            })
        }
        _ => fetch_playlist_detail(id, title_hint, cookie).await,
    }
}

const KG_RANK_PAGE: usize = 100;

async fn fetch_rank_page(
    rank_id: u64,
    cookie: Option<&str>,
    page: usize,
) -> Result<KgTrackPage, String> {
    let body = json!({
        "show_portrait_mv": 1,
        "show_type_total": 1,
        "filter_original_remarks": 1,
        "area_code": 1,
        "pagesize": KG_RANK_PAGE,
        "rank_cid": 0,
        "type": 1,
        "page": page,
        "rank_id": rank_id,
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/openapi/kmr/v2/rank/audio",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: vec![("kg-tid", "369".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗榜单歌曲失败")?;
    Ok(KgTrackPage::parse(&json, &["/data/songlist"], &["/data/total"]))
}

async fn fetch_rank_detail(
    rank_id_str: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<PlatformDetail, String> {
    let rank_id = rank_id_str.trim().parse::<u64>().unwrap_or(8888);
    let page = |p| fetch_rank_page(rank_id, cookie, p);
    let list = collect_kg_pages(page(1).await?, KG_RANK_PAGE, page).await;
    let (tracks, total) = (list.tracks, list.total);
    Ok(PlatformDetail {
        id: rank_id.to_string(),
        kind: "kg-rank".to_string(),
        title: if title_hint.is_empty() {
            format!("酷狗榜单 #{rank_id}")
        } else {
            title_hint.to_string()
        },
        subtitle: format!("酷狗排行榜 · {} 首", total.max(tracks.len())),
        artwork_url: tracks.first().and_then(|t| t.artwork_url.clone()),
        total_track_count: Some(total.max(tracks.len())),
        tracks,
        ..Default::default()
    })
}

const KG_LIST_PAGE: usize = 300;
const KG_LIST_MAX_TRACKS: usize = 5000;
const KG_PAGE_CONCURRENCY: usize = 4;

#[derive(Default)]
struct KgTrackPage {
    tracks: Vec<AgentTrackInput>,
    raw_len: usize,
    total: usize,
}

impl KgTrackPage {
    fn parse(json: &Value, list_keys: &[&str], total_keys: &[&str]) -> Self {
        Self::parse_of_album(json, list_keys, total_keys, None, None)
    }

    /// `album` and `cover` are for songs that name none of their own.
    fn parse_of_album(
        json: &Value,
        list_keys: &[&str],
        total_keys: &[&str],
        album: Option<&str>,
        cover: Option<&str>,
    ) -> Self {
        let items = list_keys
            .iter()
            .find_map(|k| json.pointer(k).and_then(Value::as_array));
        Self {
            tracks: items
                .map(|a| a.iter().filter_map(|v| parse_track_value(v, album, cover)).collect())
                .unwrap_or_default(),
            raw_len: items.map_or(0, Vec::len),
            total: total_keys
                .iter()
                .map(|k| value_as_u64(json.pointer(k)) as usize)
                .find(|&n| n > 0)
                .unwrap_or(0),
        }
    }

    fn ends(&self) -> Option<(&str, &str)> {
        Some((self.tracks.first()?.id.as_str(), self.tracks.last()?.id.as_str()))
    }
}

/// Reads pages 2.. behind `first`, several at a time once the list's total is known. A page that
/// fails twice ends the list, keeping what was read before it.
async fn collect_kg_pages<F, Fut>(first: KgTrackPage, page_size: usize, fetch: F) -> KgTrackPage
where
    F: Fn(usize) -> Fut,
    Fut: std::future::Future<Output = Result<KgTrackPage, String>>,
{
    let mut all = first;
    if all.raw_len < page_size || (all.total > 0 && all.raw_len >= all.total) {
        return all;
    }
    let (last_page, width) = if all.total > 0 {
        (all.total.min(KG_LIST_MAX_TRACKS).div_ceil(page_size), KG_PAGE_CONCURRENCY)
    } else {
        (KG_LIST_MAX_TRACKS.div_ceil(page_size), 1)
    };
    let fetch = |page| {
        let fetch = &fetch;
        async move {
            match fetch(page).await {
                Ok(p) => Ok(p),
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    fetch(page).await
                }
            }
        }
    };
    let mut prev_ends = all.ends().map(|(a, b)| (a.to_string(), b.to_string()));
    let mut next = 2usize;
    while next <= last_page {
        let batch = next..(next + width).min(last_page + 1);
        next = batch.end;
        for page in crate::http_client::join_ordered(batch.map(&fetch)).await {
            let Ok(page) = page else {
                return all;
            };
            let ends = page.ends().map(|(a, b)| (a.to_string(), b.to_string()));
            // An endpoint that ignores the page number answers the same page again.
            if page.raw_len == 0 || (ends.is_some() && ends == prev_ends) {
                return all;
            }
            prev_ends = ends;
            all.tracks.extend(page.tracks);
            all.raw_len += page.raw_len;
            if page.raw_len < page_size {
                return all;
            }
        }
    }
    all
}

/// One page of a playlist in the account's own cloud list, private ones and "我喜欢" included.
async fn fetch_owned_list_page(
    listid: u64,
    auth: &KuGouCookieAuth,
    cookie: Option<&str>,
    page: usize,
) -> Result<KgTrackPage, String> {
    let body = json!({
        "listid": listid,
        "userid": auth.userid,
        "type": 0,
        "page": page,
        "pagesize": KG_LIST_PAGE,
        "area_code": 1,
        "allplatform": 1,
        "show_cover": 1,
        "token": auth.token,
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v4/get_list_all_file_v3",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: vec![("x-router", "cloudlist.service.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗个人歌单失败")?;
    Ok(KgTrackPage::parse(&json, &["/data/songs", "/data/info"], &["/data/count", "/data/total"]))
}

/// One page of a public collection, with the list's own metadata when the answer carries it.
async fn fetch_public_list_page(
    gcid: &str,
    cookie: Option<&str>,
    page: usize,
) -> Result<(KgTrackPage, Option<Value>), String> {
    let begin_idx = (page - 1) * KG_LIST_PAGE;
    let mut json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/pubsongs/v2/get_other_list_file_nofilt",
        is_post: false,
        params: vec![
            ("area_code".to_string(), "1".to_string()),
            ("begin_idx".to_string(), begin_idx.to_string()),
            ("plat".to_string(), "1".to_string()),
            ("type".to_string(), "1".to_string()),
            ("mode".to_string(), "1".to_string()),
            ("personal_switch".to_string(), "1".to_string()),
            ("pagesize".to_string(), KG_LIST_PAGE.to_string()),
            ("global_collection_id".to_string(), gcid.to_string()),
        ],
        body: None,
        content_type: None,
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗歌单失败")?;
    let parsed = KgTrackPage::parse(&json, &["/data/songs", "/data/info"], &["/data/count"]);
    Ok((parsed, json.pointer_mut("/data/list_info").map(Value::take)))
}

async fn fetch_public_list_meta(
    gcid: &str,
    auth: &KuGouCookieAuth,
    cookie: Option<&str>,
) -> Option<Value> {
    let body = json!({
        "data": [{ "global_collection_id": gcid }],
        "userid": auth.userid,
        "token": auth.token,
    });
    let mut json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v3/get_list_info",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: vec![("x-router", "pubsongs.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await
    .ok()?;
    json.pointer_mut("/data/0").map(Value::take)
}

async fn fetch_playlist_detail(
    raw_id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<PlatformDetail, String> {
    let trimmed = raw_id.trim();
    let (listid_opt, gcid_opt) = if let Some(rest) = trimmed.strip_prefix("listid:") {
        match rest.split_once('|') {
            Some((lid, gc)) => (
                lid.parse::<u64>().ok().filter(|&v| v > 0),
                (!gc.trim().is_empty()).then(|| gc.trim().to_string()),
            ),
            None => (rest.parse::<u64>().ok().filter(|&v| v > 0), None),
        }
    } else {
        (None, (!trimmed.is_empty()).then(|| trimmed.to_string()))
    };
    let auth = cookie.map(parse_kugou_cookie).unwrap_or_default();

    let meta_fut = async {
        match gcid_opt.as_deref() {
            Some(gcid) => fetch_public_list_meta(gcid, &auth, cookie).await,
            None => None,
        }
    };
    let tracks_fut = async {
        let mut owned: Result<KgTrackPage, String> = Ok(KgTrackPage::default());
        if let Some(listid) = listid_opt.filter(|_| auth.has_auth()) {
            let page = |p| fetch_owned_list_page(listid, &auth, cookie, p);
            owned = match page(1).await {
                Ok(first) => Ok(collect_kg_pages(first, KG_LIST_PAGE, page).await),
                Err(e) => Err(e),
            };
        }
        // Public copy of the list, also when the account's own list came back empty.
        let gcid = match gcid_opt.as_deref() {
            Some(gcid) if !owned.as_ref().is_ok_and(|p| !p.tracks.is_empty()) => gcid,
            _ => return owned.map(|p| (p, None)),
        };
        match fetch_public_list_page(gcid, cookie, 1).await {
            Ok((first, info)) => {
                let page = |p| async move {
                    fetch_public_list_page(gcid, cookie, p).await.map(|(page, _)| page)
                };
                Ok((collect_kg_pages(first, KG_LIST_PAGE, page).await, info))
            }
            Err(e) => match owned {
                Ok(own) if listid_opt.is_some() && auth.has_auth() => Ok((own, None)),
                _ => Err(e),
            },
        }
    };
    let (meta, tracks_res) = tokio::join!(meta_fut, tracks_fut);
    let (list, list_info) = tracks_res?;

    let mut title = title_hint.to_string();
    let mut description = String::new();
    let mut artwork_url = None;
    let mut creator_name = None;
    let mut total_count = list.total;
    let tracks = list.tracks;
    if let Some(meta) = &meta {
        if let Some(n) = first_non_empty_str(meta, &["name", "specialname"]) {
            title = n;
        }
        description = first_non_empty_str(meta, &["intro"]).unwrap_or_default();
        artwork_url = first_non_empty_str(meta, &["pic", "imgurl"])
            .and_then(|s| normalize_cover_url(&s));
        creator_name = first_non_empty_str(meta, &["list_create_username", "nickname"]);
        if total_count == 0 {
            total_count = value_as_u64(meta.get("count")) as usize;
        }
    }
    if let Some(info) = &list_info {
        if title.is_empty() {
            title = first_non_empty_str(info, &["name"]).unwrap_or_default();
        }
        if artwork_url.is_none() {
            artwork_url = first_non_empty_str(info, &["pic", "imgurl"])
                .and_then(|s| normalize_cover_url(&s));
        }
        if description.is_empty() {
            description = first_non_empty_str(info, &["intro"]).unwrap_or_default();
        }
    }

    if title.is_empty() {
        title = "酷狗歌单".to_string();
    }
    if artwork_url.is_none() {
        artwork_url = tracks.first().and_then(|t| t.artwork_url.clone());
    }
    let subtitle = match &creator_name {
        Some(c) if !c.is_empty() => format!("{c} · {} 首", total_count.max(tracks.len())),
        _ => format!("酷狗歌单 · {} 首", total_count.max(tracks.len())),
    };
    Ok(PlatformDetail {
        id: trimmed.to_string(),
        kind: "kg-playlist".to_string(),
        title,
        subtitle,
        description,
        artwork_url,
        creator_name,
        total_track_count: Some(total_count.max(tracks.len())),
        tracks,
        ..Default::default()
    })
}

const KG_ALBUM_PAGE: usize = 100;

async fn fetch_album_songs_json(
    album_id: &str,
    cookie: Option<&str>,
    page: usize,
) -> Result<Value, String> {
    let album_id_val = album_id
        .trim()
        .parse::<u64>()
        .map(Value::from)
        .unwrap_or_else(|_| Value::from(album_id.trim()));
    let body = json!({
        "album_id": album_id_val,
        "is_buy": "",
        "page": page,
        "pagesize": KG_ALBUM_PAGE,
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v1/album_audio/lite",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: vec![
            ("x-router", "openapi.kugou.com".to_string()),
            ("kg-tid", "255".to_string()),
        ],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗专辑曲目失败")?;
    Ok(json)
}

async fn fetch_album_detail(
    album_id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<PlatformDetail, String> {
    let aid = album_id.trim();
    let info_body = json!({
        "data": [{ "album_id": aid }],
        "is_buy": 0,
        "fields": "album_id,album_name,publish_date,sizable_cover,intro,language,author_name,authors",
    });
    let (info_res, songs_res) = tokio::join!(
        kg_send_json(KgReqOpts {
            base: KG_GATEWAY_BASE,
            path: "/kmr/v2/albums",
            is_post: true,
            params: Vec::new(),
            body: Some(info_body.to_string()),
            content_type: Some("application/json;charset=utf-8"),
            extra_headers: vec![
                ("x-router", "openapi.kugou.com".to_string()),
                ("kg-tid", "255".to_string()),
            ],
            sign_mode: SignMode::Android,
            encrypt_key: false,
            clear_default_params: false,
            cookie,
            force_dfid: None,
        }),
        fetch_album_songs_json(aid, cookie, 1),
    );

    let meta = info_res
        .ok()
        .and_then(|j| j.pointer("/data/0").cloned())
        .unwrap_or(Value::Null);
    let title = first_non_empty_str(&meta, &["album_name", "albumname"])
        .unwrap_or_else(|| title_hint.to_string());
    let artist = first_non_empty_str(&meta, &["author_name", "singername"])
        .unwrap_or_else(|| join_singer_array(meta.get("authors")));
    let pub_date = first_non_empty_str(&meta, &["publish_date"]).unwrap_or_default();
    let description = first_non_empty_str(&meta, &["intro"]).unwrap_or_default();
    let artwork_url = first_non_empty_str(&meta, &["sizable_cover", "imgurl", "cover"])
        .and_then(|s| normalize_cover_url(&s));
    let authors_arr = meta.get("authors").and_then(Value::as_array);
    let creator_id = authors_arr
        .filter(|arr| arr.len() == 1)
        .and_then(|arr| arr.first())
        .and_then(|a| a.get("author_id"))
        .map(|v| value_as_id_str(Some(v)))
        .filter(|s| !s.is_empty() && s != "0");
    if let Some(arr) = authors_arr {
        for a in arr {
            let sid = value_as_id_str(a.get("author_id"));
            if let Some(sn) = first_non_empty_str(a, &["author_name", "name"]) {
                cache_artist_id_pair(&strip_em_tags(&sn), &sid);
            }
        }
    }
    cache_album_id_pair(&title, &artist, aid);

    let parse = &|json: &Value| {
        let cover = artwork_url.as_deref();
        KgTrackPage::parse_of_album(
            json,
            &["/data/songs", "/data/list", "/data/info"],
            &["/data/total", "/data/count"],
            Some(&title),
            cover,
        )
    };
    let (tracks, total) = match songs_res {
        Ok(ref first_json) => {
            let page = |p| async move { fetch_album_songs_json(aid, cookie, p).await.map(|j| parse(&j)) };
            let list = collect_kg_pages(parse(first_json), KG_ALBUM_PAGE, page).await;
            (list.tracks, list.total)
        }
        Err(e) if meta.is_null() => return Err(e),
        Err(_) => (Vec::new(), 0),
    };
    let subtitle = match (artist.is_empty(), pub_date.is_empty()) {
        (false, false) => format!("{artist} · {pub_date}"),
        (false, true) => artist.clone(),
        (true, false) => pub_date,
        (true, true) => "酷狗专辑".to_string(),
    };
    Ok(PlatformDetail {
        id: aid.to_string(),
        kind: "kg-album".to_string(),
        title,
        subtitle,
        description,
        artwork_url: artwork_url.or_else(|| tracks.first().and_then(|t| t.artwork_url.clone())),
        creator_name: (!artist.is_empty()).then_some(artist),
        creator_id,
        creator_kind: Some("kg-artist".to_string()),
        total_track_count: Some(total.max(tracks.len())),
        tracks,
        ..Default::default()
    })
}

const KG_ARTIST_ALBUM_PAGE: usize = 30;
const KG_ARTIST_ALBUM_MAX_PAGES: usize = 5;

async fn fetch_artist_album_page(
    author_id: &str,
    cookie: Option<&str>,
    page: usize,
) -> Result<Vec<Value>, String> {
    let body = json!({
        "author_id": author_id,
        "pagesize": KG_ARTIST_ALBUM_PAGE,
        "page": page,
        "sort": 3,
        "category": 1,
        "area_code": "all",
    });
    let mut json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/kmr/v1/author/albums",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: vec![
            ("x-router", "openapi.kugou.com".to_string()),
            ("kg-tid", "36".to_string()),
        ],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: None,
    })
    .await?;
    match json.get_mut("data").map(Value::take) {
        Some(Value::Array(items)) => Ok(items),
        _ => Ok(Vec::new()),
    }
}

/// The pages of albums still to ask for after a first page of `first_len`.
fn more_artist_album_pages(first_len: usize, total: usize) -> std::ops::RangeInclusive<usize> {
    let pages = if first_len < KG_ARTIST_ALBUM_PAGE {
        1
    } else {
        total.div_ceil(KG_ARTIST_ALBUM_PAGE).min(KG_ARTIST_ALBUM_MAX_PAGES)
    };
    2..=pages
}

async fn fetch_artist_detail(
    author_id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<PlatformDetail, String> {
    let aid = author_id.trim();
    let auth = cookie.map(parse_kugou_cookie).unwrap_or_default();
    let (_, mid) = ensure_guid_and_mid(&auth.mid);
    let ct = now_unix_sec();

    let is_lite = auth.is_lite();
    let appid = if is_lite { KG_LITE_APPID } else { KG_APPID };
    let clientver = if is_lite { KG_LITE_CLIENTVER } else { KG_CLIENTVER };
    let info_body = json!({ "author_id": aid });
    let songs_body = json!({
        "appid": appid,
        "clientver": clientver,
        "mid": mid,
        "clienttime": ct,
        "key": sign_params_key_for_lite(&ct.to_string(), is_lite),
        "author_id": aid,
        "pagesize": 50,
        "page": 1,
        "sort": 1,
        "area_code": "all",
    });
    let (info_res, songs_res, albums_res) = tokio::join!(
        kg_send_json(KgReqOpts {
            base: KG_GATEWAY_BASE,
            path: "/kmr/v3/author",
            is_post: true,
            params: Vec::new(),
            body: Some(info_body.to_string()),
            content_type: Some("application/json;charset=utf-8"),
            extra_headers: vec![
                ("x-router", "openapi.kugou.com".to_string()),
                ("kg-tid", "36".to_string()),
            ],
            sign_mode: SignMode::Android,
            encrypt_key: false,
            clear_default_params: false,
            cookie,
            force_dfid: None,
        }),
        kg_send_json(KgReqOpts {
            base: KG_OPENAPI_BASE,
            path: "/kmr/v1/audio_group/author",
            is_post: true,
            params: Vec::new(),
            body: Some(songs_body.to_string()),
            content_type: Some("application/json;charset=utf-8"),
            extra_headers: vec![
                ("x-router", "openapi.kugou.com".to_string()),
                ("kg-tid", "220".to_string()),
            ],
            sign_mode: SignMode::Android,
            encrypt_key: false,
            clear_default_params: false,
            cookie,
            force_dfid: None,
        }),
        fetch_artist_album_page(aid, cookie, 1),
    );

    let data = info_res
        .ok()
        .and_then(|j| match j.get("data") {
            Some(Value::Array(arr)) => arr.first().cloned(),
            Some(v) => Some(v.clone()),
            None => None,
        })
        .unwrap_or(Value::Null);
    let title = first_non_empty_str(&data, &["author_name", "singername"])
        .unwrap_or_else(|| title_hint.to_string());
    cache_artist_id_pair(&title, aid);
    let artwork_url = first_non_empty_str(&data, &["sizable_avatar", "avatar"])
        .and_then(|s| normalize_cover_url(&s));
    let description = data
        .pointer("/long_intro/0/content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| first_non_empty_str(&data, &["intro"]))
        .unwrap_or_default();
    let fans = value_as_u64(data.get("fansnums").or_else(|| data.get("fanscount")));
    let album_cnt = value_as_u64(data.get("album_count").or_else(|| data.get("albumcount")));
    let subtitle = if fans >= 10_000 {
        format!("{:.1} 万粉丝 · {} 张专辑", fans as f64 / 10_000.0, album_cnt)
    } else if album_cnt > 0 {
        format!("酷狗歌手 · {album_cnt} 张专辑")
    } else {
        "酷狗歌手".to_string()
    };

    let mut tracks: Vec<AgentTrackInput> = songs_res
        .ok()
        .and_then(|j| j.get("data").and_then(Value::as_array).cloned())
        .map(|arr| arr.iter().filter_map(|v| parse_track_value(v, None, None)).collect())
        .unwrap_or_default();
    if tracks.is_empty() {
        // Retry via gateway host before falling back to song search.
        if let Ok(gw) = kg_send_json(KgReqOpts {
            base: KG_GATEWAY_BASE,
            path: "/kmr/v1/audio_group/author",
            is_post: true,
            params: Vec::new(),
            body: Some(songs_body.to_string()),
            content_type: Some("application/json;charset=utf-8"),
            extra_headers: vec![
                ("x-router", "openapi.kugou.com".to_string()),
                ("kg-tid", "220".to_string()),
            ],
            sign_mode: SignMode::Android,
            encrypt_key: false,
            clear_default_params: false,
            cookie,
            force_dfid: None,
        })
        .await
        {
            if let Some(arr) = gw.get("data").and_then(Value::as_array) {
                tracks = arr.iter().filter_map(|v| parse_track_value(v, None, None)).collect();
            }
        }
    }
    if tracks.is_empty() && !title.trim().is_empty() {
        if let Ok(found) = search_songs_only(&title, 20, cookie).await {
            let low = title.trim().to_lowercase();
            tracks = found
                .into_iter()
                .filter(|t| t.artist_name.to_lowercase().contains(&low))
                .collect();
        }
    }

    let first_albums = albums_res.unwrap_or_default();
    let more = more_artist_album_pages(first_albums.len(), album_cnt as usize);
    let mut albums: Vec<PlatformCard> = first_albums.iter().filter_map(parse_album_card).collect();
    let rest = more.map(|page| fetch_artist_album_page(aid, cookie, page));
    for page in crate::http_client::join_ordered(rest).await {
        for card in page.unwrap_or_default().iter().filter_map(parse_album_card) {
            if !albums.iter().any(|a| a.id == card.id) {
                albums.push(card);
            }
        }
    }

    let mut release_sections = Vec::new();
    if !albums.is_empty() {
        release_sections.push(PlatformReleaseSection {
            key: "albums".to_string(),
            title: "热门专辑".to_string(),
            items: albums.clone(),
        });
    }

    Ok(PlatformDetail {
        id: aid.to_string(),
        kind: "kg-artist".to_string(),
        title,
        subtitle,
        description,
        artwork_url,
        related_cards: albums,
        release_sections,
        total_track_count: Some(tracks.len()),
        tracks,
        ..Default::default()
    })
}

// ============================================================================
// User Library, History, Daily Recs & Playlist Writes
// ============================================================================

pub async fn fetch_user_playlists(raw_cookie: &str) -> Result<Vec<KuGouUserPlaylist>, String> {
    let auth = parse_kugou_cookie(raw_cookie);
    if !auth.has_auth() {
        return Ok(Vec::new());
    }
    let _ = ensure_registered_dfid(Some(raw_cookie)).await;
    const PAGE: usize = 100;
    const MAX_PAGES: usize = 10;
    let fetch = |page: usize| {
        let auth = &auth;
        async move {
            let body = json!({
                "userid": auth.userid,
                "token": auth.token,
                "total_ver": 979,
                "type": 2,
                "page": page,
                "pagesize": PAGE,
            });
            let mut json = kg_send_json(KgReqOpts {
                base: KG_GATEWAY_BASE,
                path: "/v7/get_all_list",
                is_post: true,
                params: vec![
                    ("plat".to_string(), "1".to_string()),
                    ("userid".to_string(), auth.userid.to_string()),
                    ("token".to_string(), auth.token.clone()),
                ],
                body: Some(body.to_string()),
                content_type: Some("application/json;charset=utf-8"),
                extra_headers: vec![("x-router", "cloudlist.service.kugou.com".to_string())],
                sign_mode: SignMode::Android,
                encrypt_key: false,
                clear_default_params: false,
                cookie: Some(raw_cookie),
                force_dfid: None,
            })
            .await?;
            check_kg_status(&json, "获取酷狗个人歌单失败")?;
            Ok::<Vec<Value>, String>(match json.pointer_mut("/data/info").map(Value::take) {
                Some(Value::Array(items)) => items,
                _ => Vec::new(),
            })
        }
    };
    let mut items = fetch(1).await?;
    let mut full = items.len() >= PAGE;
    for page in 2..=MAX_PAGES {
        if !full {
            break;
        }
        let Ok(more) = fetch(page).await else {
            break;
        };
        full = more.len() >= PAGE;
        items.extend(more);
    }
    let mut out: Vec<KuGouUserPlaylist> = Vec::new();
    let mut seen = HashSet::new();
    for item in &items {
        if value_as_u64(item.get("is_del")) == 1 || value_as_u64(item.get("is_drop")) == 1 {
            continue;
        }
        let Some(name) = first_non_empty_str(item, &["name"]) else {
            continue;
        };
        // Skip built-in empty history/default system buckets with type == 1 & name "默认收藏"? Keep user playlists + "我喜欢".
        let listid = value_as_u64(item.get("listid"));
        let gcid = first_non_empty_str(item, &["global_collection_id", "list_create_gid"])
            .unwrap_or_default();
        let count = value_as_u64(item.get("count")) as u32;
        let is_def = value_as_u64(item.get("is_def"));
        let is_liked = listid == 2 || is_def == 2 || name == "我喜欢";
        let create_uid = value_as_u64(item.get("list_create_userid"));
        let is_owned = create_uid == 0 || create_uid == auth.userid;
        let id = if listid > 0 && is_owned {
            if gcid.is_empty() {
                format!("listid:{listid}")
            } else {
                format!("listid:{listid}|{gcid}")
            }
        } else if !gcid.is_empty() {
            gcid.clone()
        } else if listid > 0 {
            format!("listid:{listid}")
        } else {
            continue;
        };
        // A server that ignores the page number sends the same lists again.
        if !seen.insert(id.clone()) {
            continue;
        }
        let artwork_url = first_non_empty_str(item, &["pic", "imgurl", "create_user_pic"])
            .and_then(|s| normalize_cover_url(&s));
        out.push(KuGouUserPlaylist {
            id,
            listid,
            global_collection_id: gcid,
            name,
            count,
            artwork_url,
            is_liked,
            is_owned,
        });
    }
    Ok(out)
}

pub async fn fetch_user_followed_artists(raw_cookie: &str) -> Result<Vec<PlatformCard>, String> {
    let auth = parse_kugou_cookie(raw_cookie);
    if !auth.has_auth() {
        return Ok(Vec::new());
    }
    let ct = now_unix_sec();
    let pk_payload = json!({ "clienttime": ct, "token": auth.token }).to_string();
    if pk_payload.len() > 128 {
        return Ok(Vec::new());
    }
    let pk = rsa_encrypt_raw_hex_for_lite(pk_payload.as_bytes(), auth.is_lite())?
        .to_ascii_uppercase();
    let body = json!({
        "merge": 2,
        "need_iden_type": 1,
        "ext_params": "k_pic,jumptype,singerid,score",
        "userid": auth.userid,
        "type": 0,
        "id_type": 0,
        "p": pk,
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v4/follow_list",
        is_post: true,
        params: vec![("plat".to_string(), "1".to_string())],
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: vec![("x-router", "relationuser.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie: Some(raw_cookie),
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗关注歌手失败")?;
    let list = json
        .pointer("/data/lists")
        .or_else(|| json.pointer("/data/list"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_artist_card).collect())
        .unwrap_or_default();
    Ok(list)
}

fn parse_daily_song_list(json: &Value) -> Vec<AgentTrackInput> {
    ["/data/song_list", "/data/songs", "/data/songlist", "/data/list", "/data/info"]
        .iter()
        .find_map(|ptr| json.pointer(ptr).and_then(Value::as_array))
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_track_value(v, None, None))
                .collect()
        })
        .unwrap_or_default()
}

pub async fn fetch_daily_recommendations(raw_cookie: &str) -> Result<Vec<AgentTrackInput>, String> {
    let auth = parse_kugou_cookie(raw_cookie);
    if !auth.has_auth() {
        return Ok(Vec::new());
    }
    let _ = ensure_registered_dfid(Some(raw_cookie)).await;
    // Match `everyday_song_recommend` contract: empty POST body (NOT `"{}"`) so signature matches.
    let mut last_err: Option<String> = None;
    for platform in ["ios", "android"] {
        match kg_send_json(KgReqOpts {
            base: KG_GATEWAY_BASE,
            path: "/everyday_song_recommend",
            is_post: true,
            params: vec![("platform".to_string(), platform.to_string())],
            body: None,
            content_type: None,
            extra_headers: vec![("x-router", "everydayrec.service.kugou.com".to_string())],
            sign_mode: SignMode::Android,
            encrypt_key: false,
            clear_default_params: false,
            cookie: Some(raw_cookie),
            force_dfid: None,
        })
        .await
        {
            Ok(json) => match check_kg_status(&json, "获取酷狗每日推荐失败") {
                Ok(()) => {
                    let list = parse_daily_song_list(&json);
                    if !list.is_empty() {
                        return Ok(list);
                    }
                }
                Err(e) => last_err = Some(e),
            },
            Err(e) => last_err = Some(e),
        }
    }
    // Secondary fallback endpoint (`/everydayrec.service/everyday_style_recommend`)
    if let Ok(json) = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/everydayrec.service/everyday_style_recommend",
        is_post: true,
        params: vec![("tagids".to_string(), String::new())],
        body: Some("{}".to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie: Some(raw_cookie),
        force_dfid: None,
    })
    .await
    {
        if check_kg_status(&json, "获取酷狗每日推荐失败").is_ok() {
            let list = parse_daily_song_list(&json);
            if !list.is_empty() {
                return Ok(list);
            }
        }
    }
    if let Some(err) = last_err {
        crate::logger::warn("kugou", &format!("fetch_daily_recommendations failed: {err}"));
        Err(err)
    } else {
        Ok(Vec::new())
    }
}

pub async fn fetch_recent_plays(
    cookie: Option<&str>,
    limit: usize,
) -> Result<PlayHistoryBundle, String> {
    let Some(raw) = cookie else {
        return Ok(PlayHistoryBundle {
            supports_cloud_history: true,
            note: Some("登录酷狗账号后可同步云端最近播放记录".to_string()),
            ..Default::default()
        });
    };
    let auth = parse_kugou_cookie(raw);
    if !auth.has_auth() {
        return Ok(PlayHistoryBundle {
            supports_cloud_history: true,
            note: Some("登录酷狗账号后可同步云端最近播放记录".to_string()),
            ..Default::default()
        });
    }
    let body = json!({
        "token": auth.token,
        "userid": auth.userid,
        "source_classify": "app",
        "to_subdivide_sr": 1,
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/playhistory/v1/get_songs",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie: Some(raw),
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "获取酷狗播放历史失败")?;
    let mut entries = Vec::new();
    let cap = limit.max(1);
    if let Some(arr) = json.pointer("/data/songs").and_then(Value::as_array) {
        for item in arr.iter().take(cap) {
            let info = item.get("info").unwrap_or(item);
            if let Some(track) = parse_track_value(info, None, None) {
                let ts = value_as_u64(item.get("pt").or_else(|| item.get("play_time")));
                entries.push(PlayHistoryEntry::from_track(track, ts));
            }
        }
    }
    Ok(PlayHistoryBundle {
        recent_tracks: entries,
        supports_cloud_history: true,
        ..Default::default()
    })
}

pub async fn add_track_to_playlist(
    listid: u64,
    track: &AgentTrackInput,
    raw_cookie: &str,
) -> Result<(), String> {
    let auth = parse_kugou_cookie(raw_cookie);
    if !auth.has_auth() {
        return Err("请先登录酷狗账号".to_string());
    }
    let (hash, mut mix, mut alb) = parse_kugou_track_id_parts(&track.id)
        .or_else(|| track.catalog_id.as_deref().and_then(parse_kugou_track_id_parts))
        .ok_or_else(|| "无法识别酷狗曲目 hash".to_string())?;
    if let Some(meta) = lookup_cached_track_meta(&hash) {
        if mix == 0 {
            mix = meta.mixsongid;
        }
        if alb.is_empty() {
            alb = meta.album_id;
        }
    }
    let full_name = if track.artist_name.trim().is_empty() {
        track.name.clone()
    } else {
        format!("{} - {}", track.artist_name.trim(), track.name.trim())
    };
    let ct = now_unix_sec().to_string();
    let body = json!({
        "userid": auth.userid,
        "token": auth.token,
        "listid": listid,
        "list_ver": 0,
        "type": 0,
        "slow_upload": 1,
        "scene": "false;null",
        "data": [{
            "number": 1,
            "name": full_name,
            "hash": hash,
            "size": 0,
            "sort": 0,
            "timelen": (track.duration_sec * 1000.0).round() as u64,
            "bitrate": 0,
            "album_id": alb.parse::<u64>().unwrap_or(0),
            "mixsongid": mix,
        }],
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/cloudlist.service/v6/add_song",
        is_post: true,
        params: vec![
            ("last_time".to_string(), ct),
            ("last_area".to_string(), "gztx".to_string()),
            ("userid".to_string(), auth.userid.to_string()),
            ("token".to_string(), auth.token.clone()),
        ],
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie: Some(raw_cookie),
        force_dfid: None,
    })
    .await?;
    check_kg_status(&json, "添加到酷狗歌单失败")
}

/// Extracts numeric `listid` from a user playlist ID (`listid:2|...` or `2`).
pub fn extract_playlist_listid(raw_id: &str) -> Option<u64> {
    let t = raw_id.trim();
    if let Some(rest) = t.strip_prefix("listid:") {
        rest.split('|').next()?.trim().parse::<u64>().ok().filter(|&v| v > 0)
    } else {
        t.parse::<u64>().ok().filter(|&v| v > 0)
    }
}

// ============================================================================
// Plaintext Audio Stream Resolution (`/v5/url`)
// ============================================================================

fn is_plaintext_audio_ext(ext: &str, url: &str) -> bool {
    let e = ext.trim().to_ascii_lowercase();
    let u = url.to_ascii_lowercase();
    if matches!(e.as_str(), "kgm" | "kgma" | "vpr" | "kgg" | "ncm" | "mflac" | "mgg")
        || u.contains(".kgm")
        || u.contains(".vpr")
        || u.contains(".kgg")
    {
        return false;
    }
    true
}

/// Parses a `/v5/url` JSON response into a [`ResolvedAudioStream`], rejecting encrypted formats.
pub fn parse_stream_url_response(
    json: &Value,
    requested_label: &str,
    nominal_kbps: u32,
    fell_back_to_free_part: bool,
) -> Option<ResolvedAudioStream> {
    if json.get("status").and_then(Value::as_i64) != Some(1) {
        return None;
    }
    let ext_raw = json
        .get("extName")
        .and_then(Value::as_str)
        .unwrap_or("mp3")
        .trim()
        .to_ascii_lowercase();
    let mut urls = Vec::new();
    for key in ["url", "backupUrl"] {
        if let Some(arr) = json.get(key).and_then(Value::as_array) {
            for v in arr {
                if let Some(u) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    if is_plaintext_audio_ext(&ext_raw, u) && !urls.iter().any(|x| x == u) {
                        urls.push(u.to_string());
                    }
                }
            }
        }
    }
    if urls.is_empty() {
        return None;
    }
    let primary_url = urls.remove(0);
    let bit_rate_bps = value_as_u64(json.get("bitRate"));
    let kbps = if bit_rate_bps >= 1000 {
        (bit_rate_bps / 1000) as u32
    } else if bit_rate_bps > 0 {
        bit_rate_bps as u32
    } else {
        nominal_kbps
    };
    let ho = json
        .get("hash_offset")
        .or_else(|| json.pointer("/trans_param/hash_offset"));
    let ho_file_type = ho.and_then(|o| o.get("file_type")).and_then(Value::as_i64);
    let ho_start = ho.and_then(|o| o.get("start_ms")).and_then(Value::as_u64);
    let ho_end = ho.and_then(|o| o.get("end_ms")).and_then(Value::as_u64);
    let is_trial = fell_back_to_free_part
        || value_as_u64(json.get("is_free_part")) == 1
        || value_as_u64(json.get("free_part")) == 1
        || primary_url.contains("/yp/p_")
        || (ho_file_type == Some(0) && ho_end.unwrap_or(0) > 0);
    let file_ext = if ext_raw.is_empty() {
        "mp3".to_string()
    } else {
        ext_raw
    };
    let quality_label = if is_trial {
        format!("试听 {kbps}k {}", file_ext.to_ascii_uppercase())
    } else {
        requested_label.to_string()
    };

    Some(ResolvedAudioStream {
        url: primary_url,
        referer: KG_REFERER.to_string(),
        cookie: None,
        file_ext: file_ext.clone(),
        quality_label,
        nominal_bitrate_kbps: kbps,
        is_trial,
        codec: file_ext,
        extra_headers: Vec::new(),
        fallback_urls: urls,
        local_path: None,
        use_range_stream: true,
        loudness_lufs: None,
        gain_db: None,
        peak: None,
        expires_at_unix: Some(now_unix_sec().saturating_add(1800)),
        trial_start_ms: if is_trial { ho_start } else { None },
        trial_end_ms: if is_trial { ho_end } else { None },
        clip: None,
    })
}

async fn fetch_track_privilege_meta(
    primary_hash: &str,
    album_id: &str,
    cookie: Option<&str>,
    dfid: &str,
) -> Option<KuGouTrackMeta> {
    let auth = cookie.map(parse_kugou_cookie).unwrap_or_default();
    let appid = if auth.is_lite() { KG_LITE_APPID } else { KG_APPID };
    let clientver = if auth.is_lite() { KG_LITE_CLIENTVER } else { KG_CLIENTVER };
    let body = json!({
        "appid": appid.parse::<u64>().unwrap_or(1005),
        "area_code": 1,
        "behavior": "play",
        "clientver": clientver.parse::<u64>().unwrap_or(20489),
        "need_hash_offset": 1,
        "relate": 1,
        "support_verify": 1,
        "resource": [{
            "type": "audio",
            "page_id": 0,
            "hash": primary_hash.to_ascii_lowercase(),
            "album_id": album_id.parse::<u64>().unwrap_or(0),
        }],
        "qualities": ["128", "320", "flac", "high"],
    });
    let json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v2/get_res_privilege/lite",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json"),
        extra_headers: vec![("x-router", "media.store.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: Some(dfid),
    })
    .await
    .ok()?;
    let item = json.pointer("/data/0")?;
    let mut meta = KuGouTrackMeta::default();
    meta.album_id = value_as_id_str(item.get("album_id").or_else(|| item.get("albumid")));
    if meta.album_id == "0" {
        meta.album_id.clear();
    }
    meta.mixsongid = value_as_u64(
        item.get("album_audio_id")
            .or_else(|| item.pointer("/trans_param/album_audio_id"))
            .or_else(|| item.get("mixsongid")),
    );
    if let Some(goods) = item.get("relate_goods").and_then(Value::as_array) {
        for g in goods {
            let Some(h) = g.get("hash").and_then(Value::as_str) else {
                continue;
            };
            if !is_valid_hex_hash(h) {
                continue;
            }
            let hl = h.to_ascii_lowercase();
            let q = g.get("quality").and_then(Value::as_str).unwrap_or("");
            let lvl = value_as_u64(g.get("level"));
            if q == "high" || lvl == 6 {
                if meta.hash_high.is_empty() {
                    meta.hash_high = hl;
                }
            } else if q == "flac" || lvl == 5 {
                if meta.hash_flac.is_empty() {
                    meta.hash_flac = hl;
                }
            } else if q == "320" || lvl == 4 {
                if meta.hash_320.is_empty() {
                    meta.hash_320 = hl;
                }
            } else if q == "128" || lvl == 2 || lvl == 1 {
                if meta.hash_128.is_empty() || lvl == 2 {
                    meta.hash_128 = hl;
                }
            }
        }
    }
    if let Some(tp) = item.get("trans_param") {
        if let Some(oh) = tp.get("ogg_128_hash").and_then(Value::as_str).filter(|h| is_valid_hex_hash(h)) {
            meta.ogg_128_hash = oh.to_ascii_lowercase();
        }
        if let Some(oh) = tp.get("ogg_320_hash").and_then(Value::as_str).filter(|h| is_valid_hex_hash(h)) {
            meta.ogg_320_hash = oh.to_ascii_lowercase();
        }
    }
    cache_track_meta(primary_hash, meta.clone());
    Some(meta)
}

/// Returns `(page_id, ppage_id, pid, stream_clientver)` matching Standard (`1005`) or Concept Edition (`3116`).
/// Note: upstream `KuGouMusicApi/module/song_url.js` sends `version=11430, clientver=11430` on `/v5/url` for both.
fn stream_params_for_lite(is_lite: bool) -> (&'static str, &'static str, &'static str, &'static str) {
    if is_lite {
        (
            "967177915",
            "356753938,823673182,967485191",
            "411",
            KG_STREAM_CLIENTVER,
        )
    } else {
        (
            "151369488",
            "463467626,350369493,788954147",
            "2",
            KG_STREAM_CLIENTVER,
        )
    }
}

async fn request_v5_url(
    hash: &str,
    quality: &str,
    album_id: &str,
    mixsongid: u64,
    free_part: bool,
    cookie: Option<&str>,
    dfid: &str,
) -> Result<Value, String> {
    let is_lite = cookie.map(parse_kugou_cookie).is_some_and(|a| a.is_lite());
    let (page_id, ppage_id, pid, stream_ver) = stream_params_for_lite(is_lite);
    let mut params = vec![
        ("album_id".to_string(), album_id.parse::<u64>().unwrap_or(0).to_string()),
        ("area_code".to_string(), "1".to_string()),
        ("hash".to_string(), hash.to_ascii_lowercase()),
        ("ssa_flag".to_string(), "is_fromtrack".to_string()),
        ("version".to_string(), stream_ver.to_string()),
        ("clientver".to_string(), stream_ver.to_string()),
        ("page_id".to_string(), page_id.to_string()),
        ("quality".to_string(), quality.to_string()),
        ("album_audio_id".to_string(), mixsongid.to_string()),
        ("behavior".to_string(), "play".to_string()),
        ("pid".to_string(), pid.to_string()),
        ("cmd".to_string(), "26".to_string()),
        ("pidversion".to_string(), "3001".to_string()),
        ("IsFreePart".to_string(), if free_part { "1" } else { "0" }.to_string()),
        ("ppage_id".to_string(), ppage_id.to_string()),
        ("cdnBackup".to_string(), "1".to_string()),
        ("module".to_string(), String::new()),
    ];
    if is_lite {
        params.push(("need_ogg".to_string(), "1".to_string()));
    }
    kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v5/url",
        is_post: false,
        params,
        body: None,
        content_type: None,
        extra_headers: vec![("x-router", "trackercdn.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: true,
        clear_default_params: false,
        cookie,
        force_dfid: Some(dfid),
    })
    .await
}

/// Calls `/v1/authorization` then `/tracker/v5/url` (`KuGouMusicApi/module/song_url_auth_merge.js`),
/// which Concept Edition (`appid=3116`) uses for `need_ogg=1` full stream authorization.
async fn request_song_auth_and_tracker_v5_url(
    hash: &str,
    quality: &str,
    album_id: &str,
    mixsongid: u64,
    cookie: Option<&str>,
    dfid: &str,
) -> Result<Value, String> {
    let is_lite = cookie.map(parse_kugou_cookie).is_some_and(|a| a.is_lite());
    let (page_id, ppage_id, pid, _) = stream_params_for_lite(is_lite);
    let hash_lower = hash.to_ascii_lowercase();
    let auth_json = kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v1/authorization",
        is_post: false,
        params: vec![
            ("authorization".to_string(), String::new()),
            ("module_id".to_string(), "51".to_string()),
            ("album_audio_id".to_string(), mixsongid.to_string()),
            ("clientver".to_string(), KG_AUTH_STREAM_CLIENTVER.to_string()),
            ("hash".to_string(), hash_lower.clone()),
        ],
        body: None,
        content_type: None,
        extra_headers: vec![("x-router", "trackercdngz.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: Some(dfid),
    })
    .await?;
    let auth_tok = auth_json
        .pointer("/data/auth")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let open_time = auth_json
        .pointer("/data/open_time")
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => "0".to_string(),
        })
        .unwrap_or_else(|| "0".to_string());
    if auth_tok.is_empty() && open_time == "0" {
        return Err("授权接口未返回 auth / open_time".to_string());
    }
    kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/tracker/v5/url",
        is_post: false,
        params: vec![
            ("album_id".to_string(), album_id.parse::<u64>().unwrap_or(0).to_string()),
            ("area_code".to_string(), "1".to_string()),
            ("module".to_string(), String::new()),
            ("hash".to_string(), hash_lower),
            ("need_m".to_string(), "0".to_string()),
            ("ssa_flag".to_string(), "is_fromtrack".to_string()),
            ("version".to_string(), KG_STREAM_CLIENTVER.to_string()),
            ("open_time".to_string(), open_time),
            ("ptype".to_string(), "0".to_string()),
            ("need_ogg".to_string(), "1".to_string()),
            ("page_id".to_string(), page_id.to_string()),
            ("auth".to_string(), auth_tok),
            ("mtype".to_string(), "0".to_string()),
            ("quality".to_string(), quality.to_string()),
            ("album_audio_id".to_string(), mixsongid.to_string()),
            ("behavior".to_string(), "play".to_string()),
            ("pid".to_string(), pid.to_string()),
            ("module_id".to_string(), "51".to_string()),
            ("cmd".to_string(), "26".to_string()),
            ("ppage_id".to_string(), ppage_id.to_string()),
            ("clientver".to_string(), KG_AUTH_STREAM_CLIENTVER.to_string()),
            ("pidversion".to_string(), "3001".to_string()),
            ("cdnBackup".to_string(), "1".to_string()),
        ],
        body: None,
        content_type: None,
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: true,
        clear_default_params: false,
        cookie,
        force_dfid: Some(dfid),
    })
    .await
}

/// Parses a `/v6/priv_url` multi-quality response into plaintext streams keyed by lowercase quality code.
pub fn parse_v6_priv_url_streams(
    json: &Value,
    quality: KuGouQuality,
) -> (Option<ResolvedAudioStream>, Option<ResolvedAudioStream>) {
    let entries = json
        .pointer("/data/0/info")
        .or_else(|| json.pointer("/data/info"))
        .or_else(|| json.get("data"))
        .and_then(Value::as_array);
    let Some(entries) = entries else {
        return (None, None);
    };
    let mut best_trial: Option<ResolvedAudioStream> = None;
    for &(q_code, q_label, kbps) in quality.fallback_chain() {
        for item in entries {
            let iq = item
                .get("quality")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if !iq.is_empty() && iq != q_code {
                continue;
            }
            let mut normalized = item.clone();
            if let Some(obj) = normalized.as_object_mut() {
                if !obj.contains_key("status") {
                    obj.insert("status".to_string(), Value::from(1));
                }
                if !obj.contains_key("url") {
                    if let Some(tu) = obj.get("tracker_url").cloned() {
                        obj.insert("url".to_string(), tu);
                    }
                }
                if !obj.contains_key("extName") {
                    if let Some(en) = obj.get("extname").cloned() {
                        obj.insert("extName".to_string(), en);
                    }
                }
                if !obj.contains_key("bitRate") {
                    if let Some(br) = obj.get("bitrate").cloned() {
                        obj.insert("bitRate".to_string(), br);
                    }
                }
            }
            let is_fp = value_as_u64(item.get("is_free_part")) == 1
                || value_as_u64(item.get("free_part")) == 1;
            if let Some(stream) = parse_stream_url_response(&normalized, q_label, kbps, is_fp) {
                if !stream.is_trial {
                    return (Some(stream), best_trial);
                }
                if best_trial.is_none() {
                    best_trial = Some(stream);
                }
            }
        }
    }
    (None, best_trial)
}

async fn request_v6_priv_url(
    hash: &str,
    mixsongid: u64,
    cookie: Option<&str>,
    dfid: &str,
) -> Result<Value, String> {
    let auth = cookie.map(parse_kugou_cookie).unwrap_or_default();
    let (_, mid) = ensure_guid_and_mid(&auth.mid);
    let (cached_vt, cached_vtok) = KG_VIP_CACHE
        .lock()
        .ok()
        .and_then(|m| m.get(&auth.userid).cloned())
        .unwrap_or((0, String::new()));
    let vip_type = if auth.vip_type > 0 { auth.vip_type } else { cached_vt };
    let vip_token = if !auth.vip_token.is_empty() {
        auth.vip_token.clone()
    } else {
        cached_vtok
    };
    let appid = if auth.is_lite() { KG_LITE_APPID } else { KG_APPID };
    let hash_lower = hash.to_ascii_lowercase();
    // Upstream `KuGouMusicApi/module/song_url_new.js` (commit 86408e6) always signs `/v6/priv_url`
    // with the Lite track-key salt and `pid = "411"` even for Standard `1005`.
    let key = md5_hex(&format!(
        "{hash_lower}{KG_LITE_TRACK_KEY_SALT}{appid}{mid}{}",
        auth.userid
    ));
    let body = json!({
        "area_code": "1",
        "behavior": "play",
        "qualities": ["128", "320", "flac", "high"],
        "resource": {
            "album_audio_id": mixsongid,
            "collect_list_id": "3",
            "collect_time": now_unix_ms(),
            "hash": hash_lower,
            "id": 0,
            "page_id": 1,
            "type": "audio",
        },
        "token": auth.token,
        "tracker_param": {
            "all_m": 1,
            "auth": "",
            "is_free_part": 0,
            "key": key,
            "module_id": 0,
            "need_climax": 1,
            "need_xcdn": 1,
            "open_time": "",
            "pid": "411",
            "pidversion": "3001",
            "priv_vip_type": if vip_type > 0 { vip_type.to_string() } else { "6".to_string() },
            "viptoken": vip_token,
        },
        "userid": auth.userid.to_string(),
        "vip": vip_type,
    });
    kg_send_json(KgReqOpts {
        base: KG_GATEWAY_BASE,
        path: "/v6/priv_url",
        is_post: true,
        params: Vec::new(),
        body: Some(body.to_string()),
        content_type: Some("application/json;charset=utf-8"),
        extra_headers: vec![("x-router", "tracker.kugou.com".to_string())],
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: false,
        cookie,
        force_dfid: Some(dfid),
    })
    .await
}

struct StreamProbeOutcome {
    full: Option<ResolvedAudioStream>,
    best_trial: Option<ResolvedAudioStream>,
    saw_vip_gate: bool,
    saw_encrypted: bool,
    last_err: Option<String>,
}

async fn try_resolve_stream_with_cookie(
    primary_hash: &str,
    meta: &KuGouTrackMeta,
    album_id: &str,
    mixsongid: u64,
    quality: KuGouQuality,
    cookie: Option<&str>,
    dfid: &str,
) -> StreamProbeOutcome {
    let mut out = StreamProbeOutcome {
        full: None,
        best_trial: None,
        saw_vip_gate: false,
        saw_encrypted: false,
        last_err: None,
    };

    let is_lite_probe = cookie.map(parse_kugou_cookie).is_some_and(|a| a.is_lite());
    for &(q_code, q_label, kbps) in quality.fallback_chain() {
        let candidate_hash = match q_code {
            "high" => {
                if meta.hash_high.is_empty() {
                    continue;
                }
                meta.hash_high.as_str()
            }
            "flac" => {
                if meta.hash_flac.is_empty() {
                    continue;
                }
                meta.hash_flac.as_str()
            }
            "320" => {
                if meta.hash_320.is_empty() {
                    continue;
                }
                meta.hash_320.as_str()
            }
            _ => {
                if meta.hash_128.is_empty() {
                    primary_hash
                } else {
                    meta.hash_128.as_str()
                }
            }
        };

        let mut hash_attempts: Vec<(&str, &str)> = vec![(candidate_hash, q_label)];
        if is_lite_probe {
            let ogg_alt = match q_code {
                "320" if !meta.ogg_320_hash.is_empty() => Some((meta.ogg_320_hash.as_str(), "高品质 320k OGG")),
                "128" if !meta.ogg_128_hash.is_empty() => Some((meta.ogg_128_hash.as_str(), "标准 128k OGG")),
                _ => None,
            };
            if let Some((oh, ol)) = ogg_alt {
                if oh != candidate_hash {
                    hash_attempts.push((oh, ol));
                }
            }
        }

        for (attempt_hash, attempt_label) in hash_attempts {
            match request_v5_url(attempt_hash, q_code, album_id, mixsongid, false, cookie, dfid).await {
                Ok(json) => {
                    let ext = json.get("extName").and_then(Value::as_str).unwrap_or("");
                    if !ext.is_empty() && !is_plaintext_audio_ext(ext, "") {
                        out.saw_encrypted = true;
                    }
                    if let Some(stream) = parse_stream_url_response(&json, attempt_label, kbps, false) {
                        if !stream.is_trial {
                            out.full = Some(stream);
                            return out;
                        }
                        crate::logger::info(
                            "kugou",
                            &format!(
                                "v5/url trial (q={q_code}, is_lite={is_lite_probe}, ext={ext}, timelen={}, fail={:?})",
                                value_as_u64(json.get("timeLength")),
                                json.get("fail_process")
                            ),
                        );
                        // Keep searching lower qualities / OGG / auth tracker instead of settling on 60s preview.
                        if out.best_trial.is_none() {
                            out.best_trial = Some(stream);
                        }
                        out.saw_vip_gate = true;
                        continue;
                    }
                    let st = json.get("status").and_then(Value::as_i64);
                    if st == Some(2) || json.get("fail_process").is_some() {
                        out.saw_vip_gate = true;
                    }
                    crate::logger::info(
                        "kugou",
                        &format!(
                            "v5/url no stream (q={q_code}, is_lite={is_lite_probe}, status={st:?}, err={}, fail={:?})",
                            value_as_u64(json.get("error_code").or_else(|| json.get("errcode"))),
                            json.get("fail_process")
                        ),
                    );
                }
                Err(e) => {
                    out.last_err = Some(e);
                }
            }
        }
    }

    // Secondary Concept/Tracker flow (`/v1/authorization` -> `/tracker/v5/url` with `need_ogg=1`).
    let mut auth_attempts: Vec<(&str, &str, &str, u32)> = Vec::new();
    for &(q_code, q_label, kbps) in quality.fallback_chain() {
        let h = match q_code {
            "high" if !meta.hash_high.is_empty() => meta.hash_high.as_str(),
            "flac" if !meta.hash_flac.is_empty() => meta.hash_flac.as_str(),
            "320" if is_lite_probe && !meta.ogg_320_hash.is_empty() => meta.ogg_320_hash.as_str(),
            "320" if !meta.hash_320.is_empty() => meta.hash_320.as_str(),
            "128" if is_lite_probe && !meta.ogg_128_hash.is_empty() => meta.ogg_128_hash.as_str(),
            "128" if !meta.hash_128.is_empty() => meta.hash_128.as_str(),
            "128" => primary_hash,
            _ => continue,
        };
        auth_attempts.push((h, q_code, q_label, kbps));
    }
    for (ah, aq, al, akbps) in auth_attempts.into_iter().take(3) {
        if let Ok(aj) =
            request_song_auth_and_tracker_v5_url(ah, aq, album_id, mixsongid, cookie, dfid).await
        {
            if let Some(stream) = parse_stream_url_response(&aj, al, akbps, false) {
                if !stream.is_trial {
                    crate::logger::info(
                        "kugou",
                        &format!("Resolved full stream via /tracker/v5/url auth flow (q={aq}, is_lite={is_lite_probe})"),
                    );
                    out.full = Some(stream);
                    return out;
                }
                if out.best_trial.is_none() {
                    out.best_trial = Some(stream);
                }
                out.saw_vip_gate = true;
            }
        }
    }

    // Tertiary official endpoint (`/v6/priv_url`) with the user's own session token & cached VIP metadata.
    let v6_hash = if !meta.hash_128.is_empty() {
        meta.hash_128.as_str()
    } else {
        primary_hash
    };
    if let Ok(v6_json) = request_v6_priv_url(v6_hash, mixsongid, cookie, dfid).await {
        let (full, trial) = parse_v6_priv_url_streams(&v6_json, quality);
        if let Some(stream) = full {
            out.full = Some(stream);
            return out;
        }
        if out.best_trial.is_none() {
            out.best_trial = trial;
        }
    }

    out
}

/// Resolves a direct-playable plaintext KuGou audio stream for `track_id`.
pub async fn resolve_song_stream(
    track_id: &str,
    catalog_id: Option<&str>,
    quality: KuGouQuality,
    cookie: Option<&str>,
) -> Result<ResolvedAudioStream, String> {
    let (primary_hash, mut mixsongid, mut album_id) = parse_kugou_track_id_parts(track_id)
        .or_else(|| catalog_id.and_then(parse_kugou_track_id_parts))
        .ok_or_else(|| format!("无效的酷狗曲目 ID: {track_id}"))?;
    if let Some((_, cmix, calb)) = catalog_id.and_then(parse_kugou_track_id_parts) {
        if mixsongid == 0 {
            mixsongid = cmix;
        }
        if album_id.is_empty() {
            album_id = calb;
        }
    }
    let mut meta = lookup_cached_track_meta(&primary_hash).unwrap_or_default();
    if mixsongid == 0 {
        mixsongid = meta.mixsongid;
    }
    if album_id.is_empty() {
        album_id = meta.album_id.clone();
    }

    let (dfid, _) = ensure_registered_dfid(cookie).await?;
    // Populate missing per-quality hashes / album_id / mixsongid (e.g. after restart or saved queue).
    if mixsongid == 0 || album_id.is_empty() || (meta.hash_320.is_empty() && meta.hash_flac.is_empty()) {
        if let Some(fetched) = fetch_track_privilege_meta(&primary_hash, &album_id, cookie, &dfid).await {
            if mixsongid == 0 && fetched.mixsongid > 0 {
                mixsongid = fetched.mixsongid;
            }
            if album_id.is_empty() && !fetched.album_id.is_empty() {
                album_id = fetched.album_id.clone();
            }
            meta = lookup_cached_track_meta(&primary_hash).unwrap_or(fetched);
        }
    }

    let primary = try_resolve_stream_with_cookie(
        &primary_hash,
        &meta,
        &album_id,
        mixsongid,
        quality,
        cookie,
        &dfid,
    )
    .await;
    if let Some(stream) = primary.full {
        return Ok(stream);
    }

    let mut saw_vip_gate = primary.saw_vip_gate;
    let mut saw_encrypted = primary.saw_encrypted;
    let mut best_trial = primary.best_trial;
    let mut last_err = primary.last_err;

    let auth = cookie.map(parse_kugou_cookie).unwrap_or_default();
    let authed = auth.has_auth();
    let is_lite = auth.is_lite();

    // KuGou Concept Edition VIP entitlements are scoped to appid=3116 / clientver=11440 / pid=411.
    // When a logged-in standard session only receives a 60s preview or VIP gate, retry once under appid=3116.
    if authed && !is_lite && (best_trial.is_some() || saw_vip_gate) {
        if let Some(raw_ck) = cookie {
            let lite_ck = with_cookie_appid(raw_ck, KG_LITE_APPID);
            let lite_dfid = ensure_registered_dfid(Some(&lite_ck))
                .await
                .map(|x| x.0)
                .unwrap_or_else(|_| dfid.clone());
            let lite = try_resolve_stream_with_cookie(
                &primary_hash,
                &meta,
                &album_id,
                mixsongid,
                quality,
                Some(&lite_ck),
                &lite_dfid,
            )
            .await;
            if let Some(stream) = lite.full {
                crate::logger::info(
                    "kugou",
                    &format!("Resolved full stream for {} via Concept Edition (appid=3116) retry", primary_hash),
                );
                return Ok(stream);
            }
            saw_vip_gate |= lite.saw_vip_gate;
            saw_encrypted |= lite.saw_encrypted;
            if best_trial.is_none() {
                best_trial = lite.best_trial;
            }
            if last_err.is_none() {
                last_err = lite.last_err;
            }
        }
    }

    crate::logger::warn(
        "kugou",
        &format!(
            "No full plaintext stream for {} (authed={}, is_lite={}, vip_gate={}, encrypted={}, has_trial={}, quality={:?})",
            primary_hash,
            authed,
            is_lite,
            saw_vip_gate,
            saw_encrypted,
            best_trial.is_some(),
            quality
        ),
    );

    if let Some(stream) = best_trial {
        return Ok(stream);
    }

    // Official preview fallback (strictly marked `is_trial = true`) when VIP/paid-gated.
    let preview_hash = if meta.hash_128.is_empty() {
        primary_hash.as_str()
    } else {
        meta.hash_128.as_str()
    };
    if let Ok(json) = request_v5_url(preview_hash, "128", &album_id, mixsongid, true, cookie, &dfid).await {
        if let Some(stream) = parse_stream_url_response(&json, "试听 128k MP3", 128, true) {
            return Ok(stream);
        }
    }

    if let Some(e) = last_err {
        Err(e)
    } else if saw_vip_gate {
        Err("该曲目需要酷狗 VIP 或单曲权益，请在设置中登录已开通对应权益的酷狗账号".to_string())
    } else {
        Err("未获取到该酷狗曲目的可用音频流".to_string())
    }
}

// ============================================================================
// KRC Lyrics Decoding & Fetch
// ============================================================================

/// Decodes raw (or base64-encoded) KuGou `.krc` bytes (`krc1` + XOR + zlib) into UTF-8 KRC text.
pub fn decode_krc_bytes(raw: &[u8]) -> Option<String> {
    if raw.len() <= 6 {
        return None;
    }
    let body = &raw[4..];
    let mut xored = Vec::with_capacity(body.len());
    for (i, &b) in body.iter().enumerate() {
        xored.push(b ^ KRC_XOR_KEY[i % KRC_XOR_KEY.len()]);
    }
    if xored.len() < 3 {
        return None;
    }
    // Strip standard 2-byte zlib header (plus optional 4-byte FDICT) and 4-byte trailing Adler-32.
    let cmf = xored[0];
    let flg = xored[1];
    let deflate_slice = if (cmf & 0x0f) == 8 && (((cmf as u16) * 256 + (flg as u16)) % 31 == 0) {
        let hdr_len = if (flg & 0x20) != 0 { 6 } else { 2 };
        if xored.len() <= hdr_len + 4 {
            return None;
        }
        &xored[hdr_len..xored.len() - 4]
    } else {
        &xored[..]
    };
    let inflated = crate::bili_danmaku::inflate_raw_deflate(deflate_slice).ok()?;
    let txt = String::from_utf8_lossy(&inflated).into_owned();
    (!txt.trim().is_empty()).then_some(txt)
}

pub fn decode_krc_base64(b64: &str) -> Option<String> {
    let raw = general_purpose::STANDARD.decode(b64.trim()).ok()?;
    decode_krc_bytes(&raw)
}

/// The candidates of a search by name that are this song, best first. The service always answers with
/// something, also when it does not have the song. The singer may be unsure: `video_title` is given
/// when `artist` only uploaded a video, and other names are written in another script here. Then the
/// singer has to stand in the title of the video, or title and length have to be the very same.
fn matching_lyric_candidates<'a>(
    cands: &'a [Value],
    title: &str,
    artist: &str,
    video_title: Option<&str>,
    duration_sec: f64,
) -> Vec<&'a Value> {
    const MAX_DURATION_DIFF_SEC: f64 = 6.0;
    const SAME_DURATION_DIFF_SEC: f64 = 2.0;
    let has_cjk = |s: &str| s.chars().any(lyrics::is_cjk_char);
    let mut fits: Vec<(f64, &Value)> = cands
        .iter()
        .filter_map(|cand| {
            let song = first_non_empty_str(cand, &["song"])?;
            let singer = first_non_empty_str(cand, &["singer"]).unwrap_or_default();
            let ms = cand.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
            let sec = ms / 1000.0;
            let lengths_known = duration_sec > 5.0 && sec > 5.0;
            let score_of = |title: &str, artist: &str, max_diff_sec: f64| {
                lyrics::strict_catalog_match_score_with_tol(
                    title,
                    artist,
                    duration_sec,
                    &song,
                    &singer,
                    sec,
                    max_diff_sec,
                )
            };
            let score_by = |artist: &str| {
                score_of(title, artist, MAX_DURATION_DIFF_SEC).or_else(|| {
                    (lengths_known && lyrics::is_same_title_of_an_edition(title, &song))
                        .then(|| score_of(&song, artist, SAME_DURATION_DIFF_SEC))?
                })
            };
            let score = score_by(artist)
                .or_else(|| {
                    video_title
                        .is_some_and(|t| lyrics::names_an_artist(t, &singer))
                        .then(|| score_by(&singer))?
                })
                .or_else(|| {
                    let unsure = video_title.is_some() || has_cjk(artist) != has_cjk(&singer);
                    (unsure && lengths_known && lyrics::is_same_title(title, &song))
                        .then(|| score_of(title, "", SAME_DURATION_DIFF_SEC))?
                })?;
            Some((score, cand))
        })
        .collect();
    fits.sort_by(|a, b| b.0.total_cmp(&a.0));
    fits.into_iter().map(|(_, cand)| cand).collect()
}

/// Fetches word-by-word KRC (with translation & romaji) or LRC lyrics from `lyrics.kugou.com`.
pub async fn fetch_lyrics(
    raw_track_id: Option<&str>,
    title: &str,
    artist: &str,
    video_title: Option<&str>,
    duration_sec: f64,
) -> Option<ParsedLyrics> {
    let (hash, mut mix) = raw_track_id
        .and_then(parse_kugou_track_id_parts)
        .map(|(h, m, _)| (h, m))
        .unwrap_or_default();
    if !hash.is_empty() && mix == 0 {
        if let Some(meta) = lookup_cached_track_meta(&hash) {
            mix = meta.mixsongid;
        }
    }
    let keyword = match (artist.trim().is_empty(), title.trim().is_empty()) {
        (false, false) => format!("{} - {}", artist.trim(), title.trim()),
        (true, false) => title.trim().to_string(),
        _ => String::new(),
    };
    if hash.is_empty() && keyword.is_empty() {
        return None;
    }
    let dur_ms = if duration_sec.is_finite() && duration_sec > 0.0 {
        (duration_sec * 1000.0).round() as u64
    } else {
        0
    };

    let search_j = kg_send_json(KgReqOpts {
        base: KG_LYRICS_BASE,
        path: "/v1/search",
        is_post: false,
        params: vec![
            ("album_audio_id".to_string(), mix.to_string()),
            ("appid".to_string(), KG_APPID.to_string()),
            ("clientver".to_string(), KG_CLIENTVER.to_string()),
            ("duration".to_string(), dur_ms.to_string()),
            ("hash".to_string(), hash.clone()),
            ("keyword".to_string(), keyword),
            ("lrctxt".to_string(), "1".to_string()),
            ("man".to_string(), "no".to_string()),
        ],
        body: None,
        content_type: None,
        extra_headers: Vec::new(),
        sign_mode: SignMode::Android,
        encrypt_key: false,
        clear_default_params: true,
        cookie: None,
        force_dfid: None,
    })
    .await
    .ok()?;

    let cands = search_j.get("candidates").and_then(Value::as_array)?;
    let cands = if hash.is_empty() {
        matching_lyric_candidates(cands, title, artist, video_title, duration_sec)
    } else {
        cands.iter().collect()
    };
    for cand in cands.into_iter().take(3) {
        let Some(id) = first_non_empty_str(cand, &["id"]) else {
            continue;
        };
        let Some(accesskey) = first_non_empty_str(cand, &["accesskey"]) else {
            continue;
        };
        let Ok(dl_j) = kg_send_json(KgReqOpts {
            base: KG_LYRICS_BASE,
            path: "/download",
            is_post: false,
            params: vec![
                ("ver".to_string(), "1".to_string()),
                ("client".to_string(), "android".to_string()),
                ("id".to_string(), id),
                ("accesskey".to_string(), accesskey),
                ("fmt".to_string(), "krc".to_string()),
                ("charset".to_string(), "utf8".to_string()),
            ],
            body: None,
            content_type: None,
            extra_headers: Vec::new(),
            sign_mode: SignMode::Android,
            encrypt_key: false,
            clear_default_params: false,
            cookie: None,
            force_dfid: None,
        })
        .await
        else {
            continue;
        };
        let Some(content_b64) = dl_j.get("content").and_then(Value::as_str) else {
            continue;
        };
        let content_type = dl_j.get("contenttype").and_then(Value::as_i64).unwrap_or(0);
        if content_type == 0 {
            if let Some(krc_txt) = decode_krc_base64(content_b64) {
                if let Some(mut parsed) = lyrics::parse_krc_lyrics(&krc_txt) {
                    parsed.source_name = "酷狗逐字 (KRC)".to_string();
                    return Some(parsed);
                }
            }
        } else if let Ok(raw) = general_purpose::STANDARD.decode(content_b64.trim()) {
            let lrc_txt = String::from_utf8_lossy(&raw);
            if let Some(parsed) = lyrics::parse_lrc_lyrics(&lrc_txt, None, "酷狗歌词 (LRC)") {
                return Some(parsed);
            }
        }
    }
    None
}

// ============================================================================
// Offline Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lyrics_searched_by_name_are_those_of_the_song() {
        let cands = [
            json!({"id": "1", "song": "Other Song", "singer": "Some Band", "duration": 200_000}),
            json!({"id": "2", "song": "Hello", "singer": "Some Band", "duration": 203_000}),
            json!({"id": "3", "song": "Hello", "singer": "Someone Else", "duration": 200_000}),
            json!({"id": "4", "song": "Hello (Live)", "singer": "Some Band", "duration": 200_000}),
            json!({"id": "5", "song": "Hello", "singer": "Some Band", "duration": 200_400}),
            json!({"id": "6", "song": "Hello", "singer": "Some Band", "duration": 260_000}),
            json!({"id": "7"}),
        ];
        let ids = |title: &str, artist: &str| -> Vec<&str> {
            matching_lyric_candidates(&cands, title, artist, None, 200.0)
                .into_iter()
                .map(|c| c["id"].as_str().unwrap())
                .collect()
        };
        assert_eq!(ids("Hello", "Some Band"), ["5", "2"]);
        assert!(ids("Unheard", "Nobody").is_empty());
    }

    #[test]
    fn lyrics_are_found_under_other_spellings_of_the_song() {
        let fits = |title: &str, artist: &str, video: Option<&str>, song: &str, singer: &str, sec: f64| {
            let cand = [json!({"id": "1", "song": song, "singer": singer, "duration": sec * 1000.0})];
            !matching_lyric_candidates(&cand, title, artist, video, 200.0).is_empty()
        };
        // Names in another script, editions in other words.
        for (title, artist, song, singer) in [
            ("Hello", "Lin Xiaoyu", "Hello", "林小雨"),
            ("聽風的歌", "林小雨", "听风的歌", "林小雨、Some Band"),
            ("Hello (feat. Someone)", "Some Band", "Hello", "Some Band、Someone"),
            ("Hello (Live at the Park)", "Some Band", "Hello (Live)", "Some Band"),
            ("听风的歌 (Live)", "林小雨", "听风的歌 (2013演唱会现场)", "林小雨"),
            ("Hello - Live / 2013", "Some Band", "Hello (Live)", "Some Band"),
            ("Hello (Album Version)", "Some Band", "Hello", "Some Band"),
            ("Hello - 2009 Remaster", "Some Band", "Hello", "Some Band"),
        ] {
            assert!(fits(title, artist, None, song, singer, 201.0), "{title} / {song}");
        }
        for (title, artist, song, singer) in [
            ("Hello", "Some Band", "Hello", "Someone Else"),
            ("Hello (Live)", "Some Band", "Hello", "Some Band"),
            ("Hello (Instrumental)", "Some Band", "Hello", "Some Band"),
            ("Hello Again", "Lin Xiaoyu", "Hello", "林小雨"),
        ] {
            assert!(!fits(title, artist, None, song, singer, 200.0), "{title} / {song}");
        }
        assert!(!fits("Hello", "Lin Xiaoyu", None, "Hello", "林小雨", 204.0));

        // A video belongs to who uploaded it.
        let video = Some("【4K】林小雨《听风的歌》官方MV");
        assert!(fits("听风的歌", "音乐搬运工", video, "听风的歌", "林小雨", 204.0));
        assert!(fits("听风的歌 - 林小雨", "音乐搬运工", video, "听风的歌", "林小雨", 204.0));
        assert!(!fits("听风的歌", "音乐搬运工", video, "听风的歌", "Someone Else", 204.0));
        assert!(fits("听风的歌", "音乐搬运工", video, "听风的歌", "Someone Else", 201.0));
        assert!(!fits("我的一天", "音乐搬运工", Some("我的一天"), "听风的歌", "林小雨", 200.0));
    }

    #[test]
    fn rsa1024_matches_node_bigint_golden_vectors() {
        let raw_msg = br#"{"token":"abc","clienttime":1700000000}"#;
        let raw_hex = rsa_encrypt_raw_hex(raw_msg).expect("raw rsa");
        assert_ne!(
            raw_hex,
            rsa_encrypt_raw_hex_for_lite(raw_msg, true).expect("lite raw rsa"),
            "Concept Edition RSA modulus must differ from Standard"
        );
        assert_eq!(
            raw_hex,
            concat!(
                "6bc928fa835c5cd99cbe4ba97a59f469873874d25fb2c1ca2efcc0c59316261c",
                "bede2fe04d648c2628f6aabd492f0401c9d4c7a180d0f1e2dfe55aee7186bf8e",
                "18a270f1edb8d7f4db2f7a856aae5fa6375186dbf4ffffcf3b162eb9029a8e67",
                "d26754689c5f215bbcf9695141300a6feb56ab862fff1786a4d11aac095b5269",
            )
        );

        let pk_msg = br#"{"aes":"abc123","uid":0,"token":""}"#;
        let pk_hex = rsa_encrypt_pkcs1_v15_with_pad_hex(pk_msg, Some(0x42), false).expect("pkcs1 rsa");
        assert_eq!(
            pk_hex,
            concat!(
                "0302cce3a62cd2990c345121ca38979716e25903d8bed2e16b55355174e8d4b91",
                "cb32fb5b65067663b1c9cabbbc881958554e7f9c6a723c7d82d58142c1bb5ba0",
                "af7d036b01fcdef53a397c7824bb637e2d6bb523792c1c4a433faea70a909d1d",
                "37448b3e3aaa799a5bdf5dc17134543a635e1d7579b51ec49f71beaf463687a",
            )
        );
    }

    #[test]
    fn mid_signing_and_playlist_aes_round_trip() {
        assert_eq!(
            calculate_mid("550e8400-e29b-41d4-a716-446655440000"),
            "308741372901437977228425563242293240765"
        );
        let p = vec![
            ("b".to_string(), "2".to_string()),
            ("a".to_string(), "1".to_string()),
        ];
        assert_eq!(
            signature_android_params(&p, "{}"),
            md5_hex(&format!("{KG_ANDROID_SALT}a=1b=2{{}}{KG_ANDROID_SALT}"))
        );
        assert_eq!(
            signature_web_params(&p, ""),
            md5_hex(&format!("{KG_WEB_SALT}a=1b=2{KG_WEB_SALT}"))
        );

        let b64 = playlist_aes_encrypt_with_key(br#"{"hello":"kugou"}"#, "abc123").expect("enc");
        let raw = general_purpose::STANDARD.decode(&b64).expect("b64");
        let dec = playlist_aes_decrypt(&raw, "abc123").expect("dec");
        assert_eq!(dec, br#"{"hello":"kugou"}"#);
    }

    #[test]
    fn an_artist_with_many_albums_gets_every_page() {
        assert_eq!(more_artist_album_pages(30, 71).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(more_artist_album_pages(30, 30).count(), 0);
        assert_eq!(more_artist_album_pages(12, 71).count(), 0, "the server has no more to give");
        assert_eq!(more_artist_album_pages(30, 10_000).count(), 4);
        assert_eq!(more_artist_album_pages(0, 0).count(), 0);
    }

    #[test]
    fn cookie_parser_supports_api_and_web_formats() {
        let a = parse_kugou_cookie("Cookie: token=TOK_1; userid=123456; dfid=DF1; mid=999");
        assert!(a.has_auth());
        assert_eq!(a.userid, 123456);
        assert_eq!(a.token, "TOK_1");
        assert_eq!(a.dfid, "DF1");
        assert_eq!(a.mid, "999");
        assert!(looks_like_kugou_cookie("token=TOK_1; userid=123456"));
        assert!(!looks_like_kugou_cookie("MUSIC_U=abc; token=x; userid=1"));

        let b = parse_kugou_cookie("kg_mid=777; KuGoo=KugooID=888999&a_id=1014&t=WEB_TOK");
        assert!(b.has_auth());
        assert_eq!(b.userid, 888999);
        assert_eq!(b.token, "WEB_TOK");
        assert_eq!(b.mid, "777");
        assert_eq!(b.appid, "1014");
        assert!(looks_like_kugou_cookie("KuGoo=KugooID=888999&t=WEB_TOK"));

        // URL-encoded browser KuGoo cookie + short unrelated `t=` tracker cookie
        let c = parse_kugou_cookie("t=123; KuGoo=KugooID%3D556677%26a_id%3D3116%26t%3DENC_REAL_TOKEN_99; kg_dfid=DF9; vip_token=VT1; vip_type=6");
        assert!(c.has_auth());
        assert_eq!(c.userid, 556677);
        assert_eq!(c.token, "ENC_REAL_TOKEN_99");
        assert!(c.is_lite());
        assert_eq!(c.vip_token, "VT1");
        assert_eq!(c.vip_type, 6);
        assert!(looks_like_kugou_cookie("KuGoo=KugooID%3D556677%26t%3DENC_REAL_TOKEN_99"));

        // Whatever is on the clipboard: the label ends in the middle of a letter here.
        assert!(!parse_kugou_cookie("刚刚复制的一段中文").has_auth());

        // DevTools tab-separated rows & JSON export
        let tsv = "KuGoo\tKugooID=4242&t=TSV_TOKEN_123456\t.kugou.com\t/";
        let d = parse_kugou_cookie(tsv);
        assert_eq!(d.userid, 4242);
        assert_eq!(d.token, "TSV_TOKEN_123456");

        let js = r#"[{"name":"userid","value":"7788"},{"name":"token","value":"JSON_TOK_99"}]"#;
        let e = parse_kugou_cookie(js);
        assert_eq!(e.userid, 7788);
        assert_eq!(e.token, "JSON_TOK_99");

        // v6/priv_url skips trial 320/flac and picks full lower-quality stream when available
        let v6 = json!({
            "data": [{
                "info": [
                    { "quality": "flac", "extname": "flac", "bitrate": 900000, "tracker_url": ["http://cdn/yp/p_1/a.flac"] },
                    { "quality": "320", "extname": "mp3", "bitrate": 320000, "tracker_url": ["http://cdn/yp/full/a.mp3"] }
                ]
            }]
        });
        let (full, trial) = parse_v6_priv_url_streams(&v6, KuGouQuality::Flac);
        assert!(trial.is_some());
        let full = full.expect("must pick full 320 instead of stopping at trial flac");
        assert!(!full.is_trial);
        assert_eq!(full.nominal_bitrate_kbps, 320);

        // Daily recommendations parser accepts song_list / songlist / ori_audio_name
        let daily = json!({
            "status": 1,
            "data": {
                "songlist": [{
                    "file_hash": "B3A52A7A958BF0AED0EBFBA2E9A818B7",
                    "ori_audio_name": "夜曲",
                    "author_name": "周杰伦"
                }]
            }
        });
        let dl = parse_daily_song_list(&daily);
        assert_eq!(dl.len(), 1);
        assert_eq!(dl[0].name, "夜曲");
    }

    fn track_page(ids: std::ops::Range<usize>, total: usize) -> KgTrackPage {
        KgTrackPage {
            raw_len: ids.len(),
            tracks: ids
                .map(|i| AgentTrackInput { id: format!("kg:{i}"), ..Default::default() })
                .collect(),
            total,
        }
    }

    #[tokio::test]
    async fn long_kugou_lists_are_read_to_the_end_in_order() {
        let calls = std::sync::Mutex::new(Vec::new());
        let fetch = |p: usize| {
            calls.lock().unwrap().push(p);
            // Page 3 fails once.
            let fail = p == 3 && calls.lock().unwrap().iter().filter(|&&c| c == 3).count() == 1;
            async move {
                if fail {
                    return Err("reset".to_string());
                }
                Ok(track_page((p - 1) * 300..(p * 300).min(2000), 2000))
            }
        };
        let all = collect_kg_pages(track_page(0..300, 2000), 300, fetch).await;
        assert_eq!(all.tracks.len(), 2000);
        assert!(all.tracks.iter().enumerate().all(|(i, t)| t.id == format!("kg:{i}")));
        assert_eq!(*calls.lock().unwrap(), [2, 3, 4, 5, 3, 6, 7]);

        // Unknown total: one page at a time until a short one.
        let fetch = |p: usize| async move { Ok(track_page((p - 1) * 300..(p * 300).min(650), 0)) };
        let all = collect_kg_pages(track_page(0..300, 0), 300, fetch).await;
        assert_eq!(all.tracks.len(), 650);

        // The server ignores the page number.
        let fetch = |_| async { Ok(track_page(0..300, 900)) };
        let all = collect_kg_pages(track_page(0..300, 900), 300, fetch).await;
        assert_eq!(all.tracks.len(), 300);
    }

    #[test]
    fn decode_krc_and_parse_track_variants_and_stream_urls() {
        let krc_b64 = "a3JjMTjbFLyTOPYHRXbQkIEDbdH4ZG3WFrn2K9d+++Xno4+JDQEP+bptyjqFnHzmvTKlE1Pb0JwtFdfl+LCT7861NwLPhEySftgipH035LeKvzGSzasxvqg48xZmEePgHxa6AnFj3/oNKGceezPsolcs9G4vwvg7T18zBv2KbrVR6XdqQNAYdyc6WkAhV4Ru7GlmVvG7775gmwCZBGsPKQ==";
        let txt = decode_krc_base64(krc_b64).expect("decode krc");
        assert!(txt.contains("[1000,1200]<0,500,0>Hello <500,700,0>world"));

        let parsed = lyrics::parse_krc_lyrics(&txt).expect("parse krc");
        assert!(parsed.is_syllable_synced);
        assert_eq!(parsed.lines.len(), 1);
        assert_eq!(parsed.lines[0].text, "Hello world");
        assert_eq!(parsed.lines[0].syllables.len(), 2);
        assert!((parsed.lines[0].syllables[0].start_sec - 1.0).abs() < 1e-3);
        assert!((parsed.lines[0].syllables[1].start_sec - 1.5).abs() < 1e-3);
        assert_eq!(parsed.lines[0].translation.as_deref(), Some("你好"));
        assert_eq!(parsed.lines[0].romaji.as_deref(), Some("nihao"));

        let search_item = json!({
            "SongName": "<em>晴天</em>",
            "SingerName": "周杰伦",
            "AlbumName": "叶惠美",
            "AlbumID": "966846",
            "MixSongID": "32100650",
            "FileHash": "B3A52A7A958BF0AED0EBFBA2E9A818B7",
            "SQFileHash": "E63B59090D2073CF359B4C502B13B0DA",
            "Duration": 269,
            "Image": "http://imge.kugou.com/stdmusic/{size}/a.jpg"
        });
        let tr = parse_track_value(&search_item, None, None).expect("parse search track");
        assert_eq!(tr.id, "kg:b3a52a7a958bf0aed0ebfba2e9a818b7");
        assert_eq!(tr.name, "晴天");
        assert_eq!(tr.duration_sec, 269.0);
        assert_eq!(
            tr.artwork_url.as_deref(),
            Some("http://imge.kugou.com/stdmusic/400/a.jpg")
        );
        assert!(tr.audio_traits.contains(&"lossless".to_string()));

        // Encrypted .kgm URL must be rejected
        let enc_resp = json!({
            "status": 1,
            "extName": "kgm",
            "url": ["http://cdn.kugou.com/a.kgm"]
        });
        assert!(parse_stream_url_response(&enc_resp, "SQ", 960, false).is_none());

        // Full FLAC accepted
        let flac_resp = json!({
            "status": 1,
            "extName": "flac",
            "bitRate": 789624,
            "url": ["http://cdn.kugou.com/yp/full/a.flac", "http://b.kugou.com/a.flac"]
        });
        let st = parse_stream_url_response(&flac_resp, "SQ 无损 FLAC", 960, false).expect("flac");
        assert!(!st.is_trial);
        assert_eq!(st.file_ext, "flac");
        assert_eq!(st.nominal_bitrate_kbps, 789);
        assert_eq!(st.fallback_urls.len(), 1);

        // Preview clip flagged `is_trial = true`
        let trial_resp = json!({
            "status": 1,
            "extName": "mp3",
            "bitRate": 128000,
            "url": ["http://cdn.kugou.com/yp/p_0_960115/a.mp3"],
            "hash_offset": { "file_type": 0, "start_ms": 0, "end_ms": 60000 }
        });
        let tst = parse_stream_url_response(&trial_resp, "试听 128k MP3", 128, true).expect("trial");
        assert!(tst.is_trial);
        assert_eq!(tst.trial_end_ms, Some(60000));
    }

    #[test]
    fn concept_edition_cookie_vip_merge_and_stream_params() {
        assert_eq!(KuGouQrLoginMode::Standard.appid(), "1005");
        assert_eq!(KuGouQrLoginMode::Concept.appid(), "3116");

        let std_ck = "token=TOK_ABC; userid=12345; dfid=DF1; mid=999";
        let lite_ck = with_cookie_appid(std_ck, KG_LITE_APPID);
        let parsed = parse_kugou_cookie(&lite_ck);
        assert!(parsed.is_lite());
        assert_eq!(parsed.appid, "3116");
        assert_eq!(parsed.token, "TOK_ABC");
        assert_eq!(parsed.userid, 12345);

        let merged = merge_verified_vip_into_cookie(&lite_ck, 6, "VIP_TOK_99").expect("merged");
        let mp = parse_kugou_cookie(&merged);
        assert!(mp.is_lite(), "VIP merge must preserve appid=3116");
        assert_eq!(mp.vip_type, 6);
        assert_eq!(mp.vip_token, "VIP_TOK_99");
        assert!(
            merge_verified_vip_into_cookie(&merged, 6, "VIP_TOK_99").is_none(),
            "re-merging identical VIP fields must be a no-op"
        );

        let (lite_page, _, lite_pid, lite_ver) = stream_params_for_lite(true);
        assert_eq!(lite_page, "967177915");
        assert_eq!(lite_pid, "411");
        assert_eq!(lite_ver, KG_STREAM_CLIENTVER);

        let (std_page, _, std_pid, std_ver) = stream_params_for_lite(false);
        assert_eq!(std_page, "151369488");
        assert_eq!(std_pid, "2");
        assert_eq!(std_ver, KG_STREAM_CLIENTVER);

        assert_eq!(vip_label_for_product_type("suvip").1, "超级 VIP");
        assert_eq!(vip_label_for_product_type("tvip").1, "概念版 VIP");

        let fp_json = json!({
            "status": 1,
            "extName": "mp3",
            "bitRate": 128000,
            "is_free_part": 1,
            "url": ["http://cdn.kugou.com/track/a.mp3"]
        });
        assert!(parse_stream_url_response(&fp_json, "标准 128k MP3", 128, false).unwrap().is_trial);

        let k_std = sign_track_key_for_appid("deadbeef", "111", 42, KG_APPID);
        let k_lite = sign_track_key_for_appid("deadbeef", "111", 42, KG_LITE_APPID);
        assert_ne!(k_std, k_lite, "Concept Edition must sign with Lite track key salt");
    }

    #[test]
    fn album_artist_caches_lite_key_artist_card_and_rsa_guard() {
        let p_std = sign_params_key_for_lite("1700000000", false);
        let p_lite = sign_params_key_for_lite("1700000000", true);
        assert_ne!(p_std, p_lite);
        assert_eq!(p_std, sign_params_key("1700000000"));

        let tr_json = json!({
            "hash": "0123456789abcdef0123456789abcdef",
            "album_id": 98765432,
            "base": {
                "audio_name": "Test Song",
                "author_name": "Test Artist KG",
                "album_name": "Test Album KG"
            },
            "album_sizable_cover": "http://imge.kugou.com/stdmusic/{size}/20250101/cover.jpg",
            "authors": [{ "author_id": 445566, "author_name": "Test Artist KG" }]
        });
        let tr = parse_track_value(&tr_json, None, None).expect("parsed track");
        assert_eq!(tr.album_name, "Test Album KG");
        assert!(tr.artwork_url.as_deref().is_some_and(|u| u.contains("/400/")));
        assert_eq!(cached_track_album_id(&tr.id).as_deref(), Some("98765432"));
        assert_eq!(
            kg_cache_lookup_id(&KG_ARTIST_ID_CACHE, "Test Artist KG").map(|x| x.0),
            Some("445566".to_string())
        );

        let follow_item = json!({ "id": 999999, "nickname": "Wrong Account Id" });
        assert!(parse_artist_card(&follow_item).is_none(), "must ignore account id on follow_list");

        let singer_item = json!({
            "singerid": 778899,
            "singername": "Popular KG Singer",
            "fanscount": 250000,
            "dycover": { "first_frame_image": "http://img.kugou.com/s/{size}/a.jpg" }
        });
        let card = parse_artist_card(&singer_item).expect("popular singer card");
        assert_eq!(card.id, "778899");
        assert!(card.subtitle.contains("25.0 万粉丝"));
        assert!(card.artwork_url.as_deref().is_some_and(|u| u.contains("/400/")));

        let long_payload = json!({ "clienttime": 1700000000u64, "token": "a".repeat(140) }).to_string();
        assert!(rsa_encrypt_raw_hex_for_lite(long_payload.as_bytes(), true).is_err());
    }
}
