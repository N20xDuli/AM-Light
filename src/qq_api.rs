use crate::am_agent::AgentTrackInput;
use crate::am_api::{EditorialItem, EditorialShelf, EditorialShelfKind};
use crate::backends::{
    edition_tag_mask, HomePageData, HomeSection, HomeSectionLayout, LibraryTabKind, PlatformCard,
    PlatformDetail, PlatformReleaseSection, PlayHistoryBundle, PlayHistoryEntry, QQQuality,
    ResolvedAudioStream, ShelfMoreTarget, EDITION_TAG_CONCERT, EDITION_TAG_EP, EDITION_TAG_LIVE,
    EDITION_TAG_OST, EDITION_TAG_SINGLE, EDITION_TAG_SOUNDTRACK,
};
use crate::lyrics::{self, ParsedLyrics};
use base64::{engine::general_purpose, Engine as _};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::RwLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const QQ_REFERER: &str = "https://y.qq.com/";
const QQ_ORIGIN: &str = "https://y.qq.com";
const QQ_MUSICU_URL: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";
const QQ_PLACEHOLDER_ALBUM_MID: &str = "000MkMni19ClKG";
const QQ_DEFAULT_STREAM_SIP: &str = "https://ws.stream.qqmusic.qq.com/";

/// Safe upper cap on tracks hydrated for a single QQ Music playlist (aligned with NetEase's 5,000 cap).
pub const QQ_PLAYLIST_MAX_TRACKS: usize = 5000;
/// Page size requested per `uniform_get_Dissinfo` / `CgiGetDiss` `song_begin` batch.
pub const QQ_PLAYLIST_PAGE_SIZE: usize = 100;
/// Safe upper cap on tracks hydrated for an album detail page.
const QQ_ALBUM_MAX_TRACKS: usize = 500;
/// Safe upper cap on tracks hydrated for a toplist detail page.
const QQ_TOPLIST_MAX_TRACKS: usize = 300;
/// Safe upper cap on albums hydrated for an artist discography page.
const QQ_ARTIST_MAX_ALBUMS: usize = 120;

static QQ_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .pool_max_idle_per_host(16)
        .tcp_nodelay(true)
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
        .expect("qq music http client")
});

/// Dedicated no-redirect HTTP client for QQ / WeChat QR login so every redirect host is validated
/// against official Tencent auth domains and every `Set-Cookie` header is captured cleanly.
static QQ_QR_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .tcp_nodelay(true)
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
        .expect("qq music qr http client")
});

/// Per-process pseudo-random 10-digit numeric GUID used by `musicu.fcg` stream & search requests.
static QQ_SESSION_GUID: Lazy<String> = Lazy::new(|| {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5A3C_91D7);
    let pid = std::process::id() as u64;
    let mixed = nanos
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(pid.wrapping_mul(1_442_695_040_888_963_407));
    let num = 1_000_000_000u64 + (mixed % 8_999_999_999u64);
    num.to_string()
});

// ============================================================================
// Public Types (Backwards-Compatible + Unified DTO Bridges)
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QQAccountInfo {
    pub logged_in: bool,
    pub uin: String,
    pub nickname: String,
    pub message: String,
}

/// Extended QQ Music account profile including VIP entitlement, avatar, and encrypted UIN.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct QQAccountProfile {
    pub logged_in: bool,
    pub uin: String,
    pub encrypt_uin: String,
    pub nickname: String,
    pub avatar_url: Option<String>,
    pub is_vip: bool,
    pub vip_level: i64,
    pub vip_label: String,
    /// `1` = WeChat, `2` = QQ, `0` = unknown.
    pub login_type: u8,
    pub message: String,
}

impl QQAccountProfile {
    pub fn into_account_info(self) -> QQAccountInfo {
        QQAccountInfo {
            logged_in: self.logged_in,
            uin: self.uin,
            nickname: self.nickname,
            message: self.message,
        }
    }
}

/// Parsed QQ Music cookie credentials extracted from any supported pasted cookie format.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QQCookieAuth {
    pub uin: String,
    pub keyst: String,
    pub encrypt_uin: String,
    pub p_skey: String,
    pub g_tk: u64,
    /// `1` = WeChat (`wxuin`/`wxopenid`), `2` = QQ (`uin`/`p_uin`), `0` = unknown.
    pub login_type: u8,
    pub normalized_cookie: String,
}

impl QQCookieAuth {
    #[inline]
    pub fn has_auth(&self) -> bool {
        !self.uin.is_empty() && !self.keyst.is_empty()
    }
}

/// Lightweight diagnostic summary of a pasted QQ Music cookie string (used by UI to warn when
/// `document.cookie` omitted HttpOnly `qm_keyst` / `qqmusic_key`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QQCookieDiag {
    pub has_uin: bool,
    pub has_keyst: bool,
    pub is_wechat: bool,
}

/// Supported QR code login providers for QQ Music.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum QQQrLoginMode {
    #[default]
    QQ,
    WeChat,
}

/// State of an active QQ Music QR code login session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum QQQrStatus {
    #[default]
    Waiting,
    Scanned,
    Confirmed,
    Expired,
    Error,
}

/// Active QR code login session returned by [`create_qq_qr_session`].
/// `qr_png_bytes` contains raw WIC-decodable QR image bytes (PNG for QQ, JPEG for WeChat) suitable
/// for direct upload via `D2DRenderer::insert_artwork_bytes`.
#[derive(Clone, Debug, Default)]
pub struct QQQrSession {
    /// `qrsig` cookie token for QQ QR login, or WeChat QR `uuid` for WeChat QR login.
    pub qrsig: String,
    pub qr_png_bytes: Vec<u8>,
    pub mode: QQQrLoginMode,
    pub status: QQQrStatus,
    pub status_text: String,
    /// Last WeChat long-poll status code (e.g. `Some(404)` after scan) forwarded via `&last=...`.
    pub last_code: Option<i64>,
}

impl QQQrSession {
    /// Applies a [`QQQrPollResult`] to update local session status and long-poll cursor.
    pub fn apply_poll_result(&mut self, res: &QQQrPollResult) {
        self.status = res.status;
        self.status_text = res.message.clone();
        if res.next_last_code.is_some() {
            self.last_code = res.next_last_code;
        }
    }
}

/// Result of a single [`poll_qq_qr_session`] check.
#[derive(Clone, Debug, Default)]
pub struct QQQrPollResult {
    pub status: QQQrStatus,
    pub message: String,
    pub cookie: Option<String>,
    pub nickname: Option<String>,
    pub next_last_code: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct QQCard {
    pub id: String,
    pub kind: String, // "qq-playlist", "qq-toplist", "qq-album", "qq-artist", "qq-radio", "qq-daily", "qq-liked", "qq-radar", "qq-recent"
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub badge: Option<String>,
    pub track_input: Option<AgentTrackInput>,
    pub play_count: Option<u64>,
    pub item_count: Option<u32>,
}

impl QQCard {
    pub fn into_platform_card(self) -> PlatformCard {
        PlatformCard {
            id: self.id,
            kind: self.kind,
            title: self.title,
            subtitle: self.subtitle,
            description: self.description,
            artwork_url: self.artwork_url,
            badge: self.badge,
            track_input: self.track_input,
            play_count: self.play_count,
            item_count: self.item_count,
            motion_video_url: None,
            motion_tall_video_url: None,
        }
    }

    pub fn to_editorial_item(&self) -> EditorialItem {
        EditorialItem {
            id: self.id.clone(),
            kind: self.kind.clone(),
            play_kind: self.kind.clone(),
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            badge: self.badge.clone().unwrap_or_default(),
            artwork_url: self.artwork_url.clone().unwrap_or_default(),
            motion_video_url: None,
            motion_tall_video_url: None,
            storefront: "qq".to_string(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct QQDetail {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub tracks: Vec<AgentTrackInput>,
    pub related_albums: Vec<QQCard>,
    pub release_sections: Vec<PlatformReleaseSection>,
    pub similar_artists: Vec<QQCard>,
    pub creator_name: Option<String>,
    pub creator_id: Option<String>,
    pub extra_tags: Vec<String>,
    pub total_track_count: Option<usize>,
}

impl QQDetail {
    pub fn into_platform_detail(self) -> PlatformDetail {
        let mut related_cards: Vec<PlatformCard> = self
            .related_albums
            .into_iter()
            .map(QQCard::into_platform_card)
            .collect();
        for sim in self.similar_artists {
            related_cards.push(sim.into_platform_card());
        }
        let creator_kind = self.creator_id.as_ref().map(|_| "qq-artist".to_string());
        PlatformDetail {
            id: self.id,
            kind: self.kind,
            title: self.title,
            subtitle: self.subtitle,
            description: self.description,
            artwork_url: self.artwork_url,
            motion_video_url: None,
            tracks: self.tracks,
            related_cards,
            release_sections: self.release_sections,
            creator_name: self.creator_name,
            creator_id: self.creator_id,
            creator_kind,
            extra_tags: self.extra_tags,
            initial_track_index: None,
            total_track_count: self.total_track_count,
            is_subscribed: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct QQHomeBundle {
    pub shelves: Vec<EditorialShelf>,
    pub browse_shelves: Vec<EditorialShelf>,
    pub home_sections: Vec<HomeSection>,
    pub browse_sections: Vec<HomeSection>,
    pub playlists: Vec<QQCard>,
    pub albums: Vec<QQCard>,
    pub artists: Vec<QQCard>,
    pub songs: Vec<AgentTrackInput>,
    pub recent_tracks: Vec<PlayHistoryEntry>,
}

impl QQHomeBundle {
    pub fn into_home_page_data(self) -> HomePageData {
        HomePageData {
            home_sections: self.home_sections,
            browse_sections: self.browse_sections,
            albums: self
                .albums
                .into_iter()
                .map(QQCard::into_platform_card)
                .collect(),
            playlists: self
                .playlists
                .into_iter()
                .map(QQCard::into_platform_card)
                .collect(),
            songs: self.songs,
        }
    }
}

/// Detailed metadata for a single QQ Music song hydrated via `get_song_detail_yqq`.
#[derive(Clone, Debug, Default)]
pub struct QQSongMeta {
    pub track: AgentTrackInput,
    pub song_id: u64,
    pub song_type: i64,
    pub media_mid: String,
    pub album_mid: String,
    pub singer_mids: Vec<String>,
    pub is_vip: bool,
    pub has_hires: bool,
    pub has_flac: bool,
    pub has_320: bool,
    pub has_128: bool,
    pub publish_date: String,
    pub genre: String,
    pub company: String,
}

/// Hot search keyword entry from QQ Music's Hotkey service.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QQSearchHotkey {
    pub query: String,
    pub title: String,
    pub description: String,
    pub score: u64,
    pub artwork_url: Option<String>,
}

// ============================================================================
// IDs, Covers, Text Sanitization & Cookie Normalization
// ============================================================================

pub fn strip_qq_id(raw: &str) -> String {
    raw.trim()
        .strip_prefix("qq:")
        .or_else(|| raw.trim().strip_prefix("qq-song:"))
        .unwrap_or(raw.trim())
        .trim()
        .to_string()
}

/// Computes QQ Music's standard hash33 `g_tk` token from `qm_keyst`, `p_skey`, or `skey`.
pub fn compute_qq_gtk(key: &str) -> u64 {
    let mut h: u64 = 5381;
    for &b in key.as_bytes() {
        h = h.wrapping_add(h << 5).wrapping_add(b as u64);
    }
    h & 0x7fff_ffff
}

/// Computes both legacy (`g_tk`, preferring `p_skey`/`skey` then `qm_keyst`) and modern
/// (`g_tk_new_20200303`, preferring `qm_keyst`/`qqmusic_key` then `p_skey`/`skey`) CSRF tokens.
/// WeChat and QR logins frequently omit `p_skey`; in that case both tokens derive from `keyst`.
pub fn compute_qq_gtk_pair(auth: &QQCookieAuth) -> (u64, u64) {
    let new_seed = if !auth.keyst.is_empty() {
        auth.keyst.as_str()
    } else if !auth.p_skey.is_empty() {
        auth.p_skey.as_str()
    } else {
        ""
    };
    let new_gtk = if new_seed.is_empty() {
        5381
    } else {
        compute_qq_gtk(new_seed)
    };
    let legacy_gtk = if !auth.p_skey.is_empty() {
        compute_qq_gtk(&auth.p_skey)
    } else {
        new_gtk
    };
    (legacy_gtk, new_gtk)
}

/// Computes QQ ptlogin2 `ptqrtoken` using hash33 seeded at `0` from the `qrsig` cookie value.
pub fn compute_qq_ptqrtoken(qrsig: &str) -> u64 {
    let mut e: u64 = 0;
    for &b in qrsig.as_bytes() {
        e = e.wrapping_add(e << 5).wrapping_add(b as u64);
    }
    e & 0x7fff_ffff
}

fn sanitize_uin_digits(raw: &str) -> String {
    let stripped = raw
        .trim()
        .trim_matches('"')
        .trim_start_matches(['o', 'O'])
        .trim_start_matches('0');
    if !stripped.is_empty() && stripped.bytes().all(|b| b.is_ascii_digit()) {
        stripped.to_string()
    } else {
        String::new()
    }
}

#[inline]
fn is_usable_qq_keyst(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return false;
    }
    !matches!(
        t.to_ascii_lowercase().as_str(),
        "null" | "undefined" | "none" | "deleted" | "0" | "false"
    )
}

#[inline]
fn is_prefixed_qq_keyst(raw: &str) -> bool {
    raw.starts_with("Q_H_L_") || raw.starts_with("W_X_")
}

/// Parses any pasted QQ Music cookie format (browser cookie string, `Cookie:`/`Set-Cookie:` header,
/// DevTools tab-separated rows, or `key: value` lines) into structured auth credentials.
pub fn parse_qq_cookie_auth(raw_cookie: &str) -> QQCookieAuth {
    let trimmed = raw_cookie
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim();
    if trimmed.is_empty() {
        return QQCookieAuth::default();
    }

    let mut pairs: Vec<(String, String)> = Vec::new();

    for line in trimmed.lines() {
        let mut l = line.trim();
        if l.is_empty() {
            continue;
        }
        let low = l.to_ascii_lowercase();
        if low.starts_with("set-cookie:") {
            l = l[11..].trim();
        } else if low.starts_with("cookie:") {
            l = l[7..].trim();
        }

        // DevTools Application -> Cookies table copy (`name\tvalue\tdomain...`)
        if l.contains('\t') {
            let cols: Vec<&str> = l
                .split('\t')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if cols.len() >= 2 && !cols[0].contains(' ') {
                pairs.push((
                    cols[0].to_string(),
                    cols[1].trim_matches('"').trim().to_string(),
                ));
                continue;
            }
        }

        // Single-line `key: value` format when no `=` precedes `:`
        if !l.contains(';') && !l.contains('=') {
            if let Some((k, v)) = l.split_once(':') {
                let kt = k.trim();
                let vt = v.trim().trim_matches('"').trim();
                if !kt.is_empty() && !vt.is_empty() && !kt.contains(' ') {
                    pairs.push((kt.to_string(), vt.to_string()));
                    continue;
                }
            }
        }

        for seg in l.split(';') {
            let mut s = seg.trim();
            let slow = s.to_ascii_lowercase();
            if slow.starts_with("set-cookie:") {
                s = s[11..].trim();
            } else if slow.starts_with("cookie:") {
                s = s[7..].trim();
            }
            if let Some((k, v)) = s.split_once('=') {
                let kt = k.trim();
                let vt = v.trim().trim_matches('"').trim();
                if !kt.is_empty() && !vt.is_empty() {
                    pairs.push((kt.to_string(), vt.to_string()));
                }
            }
        }
    }

    let mut uin_direct = String::new();
    let mut qqmusic_uin = String::new();
    let mut musicid = String::new();
    let mut str_musicid = String::new();
    let mut p_uin = String::new();
    let mut o_cookie_uin = String::new();
    let mut wxuin = String::new();
    let mut qm_keyst_val = String::new();
    let mut qqmusic_key_val = String::new();
    let mut musickey_val = String::new();
    let mut last_any_keyst = String::new();
    let mut encrypt_uin = String::new();
    let mut p_skey = String::new();
    let mut skey = String::new();
    let mut explicit_login_type: Option<u8> = None;
    let mut saw_wx_marker = false;
    let mut saw_qq_marker = false;
    let mut norm_parts: Vec<String> = Vec::with_capacity(pairs.len() + 4);
    let mut key_index: HashMap<String, usize> = HashMap::with_capacity(pairs.len() + 4);

    for (k, v) in pairs {
        if k.bytes()
            .any(|b| b <= 0x20 || b == 0x7f || b == b';' || b == b'=')
            || v.bytes().any(|b| b < 0x20 || b == 0x7f || b == b';')
        {
            continue;
        }
        let kl = k.to_ascii_lowercase();
        match kl.as_str() {
            "uin" => {
                let d = sanitize_uin_digits(&v);
                if !d.is_empty() {
                    uin_direct = d;
                }
            }
            "qqmusic_uin" => {
                let d = sanitize_uin_digits(&v);
                if !d.is_empty() {
                    qqmusic_uin = d;
                }
            }
            "musicid" => {
                let d = sanitize_uin_digits(&v);
                if !d.is_empty() {
                    musicid = d;
                }
            }
            "str_musicid" => {
                let d = sanitize_uin_digits(&v);
                if !d.is_empty() {
                    str_musicid = d;
                }
            }
            "p_uin" => {
                let d = sanitize_uin_digits(&v);
                if !d.is_empty() {
                    p_uin = d;
                }
            }
            "o_cookie" => {
                let d = sanitize_uin_digits(&v);
                if !d.is_empty() {
                    o_cookie_uin = d;
                }
            }
            "wxuin" => {
                saw_wx_marker = true;
                let d = sanitize_uin_digits(&v);
                if !d.is_empty() {
                    wxuin = d;
                }
            }
            "wxopenid" | "wxrefresh_token" | "wxunionid" => {
                saw_wx_marker = true;
            }
            "psrf_qqaccess_token" | "psrf_qqopenid" | "psrf_qqrefresh_token" => {
                saw_qq_marker = true;
            }
            "qm_keyst" => {
                if is_usable_qq_keyst(&v) {
                    qm_keyst_val = v.clone();
                    last_any_keyst = v.clone();
                }
            }
            "qqmusic_key" => {
                if is_usable_qq_keyst(&v) {
                    qqmusic_key_val = v.clone();
                    last_any_keyst = v.clone();
                }
            }
            "musickey" => {
                if is_usable_qq_keyst(&v) {
                    musickey_val = v.clone();
                    last_any_keyst = v.clone();
                }
            }
            "euin" | "encrypt_uin" => {
                let ev = v.trim();
                if !ev.is_empty() && ev != "0" {
                    encrypt_uin = ev.to_string();
                }
            }
            "p_skey" => {
                if is_usable_qq_keyst(&v) {
                    p_skey = v.clone();
                }
            }
            "skey" => {
                if is_usable_qq_keyst(&v) {
                    skey = v.clone();
                }
            }
            "login_type" | "tmelogintype" => {
                if let Ok(n) = v.parse::<u8>() {
                    if n == 1 || n == 2 {
                        explicit_login_type = Some(n);
                    }
                }
            }
            _ => {}
        }
        // Skip Set-Cookie attribute tokens when assembling canonical Cookie header
        if matches!(
            kl.as_str(),
            "path" | "domain" | "expires" | "max-age" | "samesite" | "secure" | "httponly"
        ) {
            continue;
        }
        // Consistent last-wins deduplication matching `auth.keyst` and other extracted fields
        if let Some(&idx) = key_index.get(&kl) {
            norm_parts[idx] = format!("{k}={v}");
        } else {
            key_index.insert(kl, norm_parts.len());
            norm_parts.push(format!("{k}={v}"));
        }
    }

    // Prefer active prefixed keys (`Q_H_L_` / `W_X_`) over stale/unprefixed keys across
    // `qm_keyst`, `qqmusic_key`, and `musickey`, falling back to last usable non-empty key.
    let keyst = if is_prefixed_qq_keyst(&qm_keyst_val) {
        qm_keyst_val
    } else if is_prefixed_qq_keyst(&qqmusic_key_val) {
        qqmusic_key_val
    } else if is_prefixed_qq_keyst(&musickey_val) {
        musickey_val
    } else {
        last_any_keyst
    };

    // Explicit token prefix ALWAYS beats stale browser cookies (`wxuin`/`wxopenid`/stale `login_type`).
    let forced_login_type = if keyst.starts_with("Q_H_L_") {
        Some(2u8)
    } else if keyst.starts_with("W_X_") {
        Some(1u8)
    } else {
        None
    };

    let is_wechat_login = match forced_login_type {
        Some(1) => true,
        Some(2) => false,
        _ => {
            explicit_login_type == Some(1)
                || (explicit_login_type.is_none()
                    && saw_wx_marker
                    && (!saw_qq_marker || !wxuin.is_empty()))
        }
    };

    // Preserve non-digit `euin` fallback when numeric UIN fields are absent instead of wiping to "".
    let final_uin = if is_wechat_login {
        [
            &wxuin,
            &musicid,
            &str_musicid,
            &qqmusic_uin,
            &uin_direct,
            &p_uin,
            &o_cookie_uin,
            &encrypt_uin,
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_default()
    } else {
        [
            &uin_direct,
            &qqmusic_uin,
            &musicid,
            &str_musicid,
            &p_uin,
            &o_cookie_uin,
            &wxuin,
            &encrypt_uin,
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_default()
    };

    let effective_skey = if !p_skey.is_empty() { p_skey } else { skey };
    let gtk_seed = if !keyst.is_empty() {
        keyst.as_str()
    } else if !effective_skey.is_empty() {
        effective_skey.as_str()
    } else {
        ""
    };
    let g_tk = if gtk_seed.is_empty() {
        5381
    } else {
        compute_qq_gtk(gtk_seed)
    };
    let login_type = forced_login_type.unwrap_or_else(|| {
        explicit_login_type.unwrap_or_else(|| {
            if is_wechat_login {
                1
            } else if !final_uin.is_empty() || !keyst.is_empty() {
                2
            } else {
                0
            }
        })
    });

    // Mirror active key into both `qm_keyst` and `qqmusic_key`, ensure canonical `uin`/`wxuin`,
    // and keep `login_type`/`tmeLoginType` consistent when overridden by token prefix.
    fn upsert_norm(
        norm_parts: &mut Vec<String>,
        key_index: &mut HashMap<String, usize>,
        canonical_key: &str,
        value: &str,
    ) {
        if value.is_empty() {
            return;
        }
        let kl = canonical_key.to_ascii_lowercase();
        let entry = format!("{canonical_key}={value}");
        if let Some(&idx) = key_index.get(&kl) {
            norm_parts[idx] = entry;
        } else {
            key_index.insert(kl, norm_parts.len());
            norm_parts.push(entry);
        }
    }
    if !keyst.is_empty() {
        upsert_norm(&mut norm_parts, &mut key_index, "qm_keyst", &keyst);
        upsert_norm(&mut norm_parts, &mut key_index, "qqmusic_key", &keyst);
    }
    if !final_uin.is_empty() && final_uin.bytes().all(|b| b.is_ascii_digit()) {
        if is_wechat_login {
            if !key_index.contains_key("wxuin") {
                upsert_norm(&mut norm_parts, &mut key_index, "wxuin", &final_uin);
            }
            if !key_index.contains_key("uin") {
                upsert_norm(&mut norm_parts, &mut key_index, "uin", &final_uin);
            }
        } else if !key_index.contains_key("uin") {
            upsert_norm(&mut norm_parts, &mut key_index, "uin", &final_uin);
        }
    }
    if forced_login_type.is_some() {
        let lt_str = login_type.to_string();
        if key_index.contains_key("tmelogintype") {
            upsert_norm(&mut norm_parts, &mut key_index, "tmeLoginType", &lt_str);
        }
        if key_index.contains_key("login_type") {
            upsert_norm(&mut norm_parts, &mut key_index, "login_type", &lt_str);
        }
    }

    QQCookieAuth {
        uin: final_uin,
        keyst,
        encrypt_uin,
        p_skey: effective_skey,
        g_tk,
        login_type,
        normalized_cookie: norm_parts.join("; "),
    }
}

/// Inspects a raw QQ Music cookie string to report whether account identity (`uin`/`euin`),
/// HttpOnly auth key (`qm_keyst`/`qqmusic_key`/`musickey`), and WeChat login mode are present.
pub fn inspect_qq_cookie(raw: &str) -> QQCookieDiag {
    let auth = parse_qq_cookie_auth(raw);
    QQCookieDiag {
        has_uin: !auth.uin.is_empty(),
        has_keyst: !auth.keyst.is_empty(),
        is_wechat: auth.login_type == 1,
    }
}

/// Normalizes any pasted QQ Music cookie string into a canonical `k=v; ...` Cookie header.
/// Returns an empty string if neither `uin` nor `qm_keyst`/`qqmusic_key` is present.
pub fn normalize_qq_cookie(raw_cookie: &str) -> String {
    let auth = parse_qq_cookie_auth(raw_cookie);
    if auth.uin.is_empty() && auth.keyst.is_empty() {
        String::new()
    } else {
        auth.normalized_cookie
    }
}

pub fn parse_qq_cookie_fields(raw_cookie: &str) -> (String, String) {
    let auth = parse_qq_cookie_auth(raw_cookie);
    (auth.uin, auth.keyst)
}

/// Normalizes any raw/multi-line QQ Music cookie into a single-line HTTP-header-safe `Cookie` value.
fn safe_qq_cookie_header(raw_cookie: Option<&str>) -> Option<String> {
    let raw = raw_cookie?.trim();
    if raw.is_empty() {
        return None;
    }
    let norm = parse_qq_cookie_auth(raw).normalized_cookie;
    if norm.is_empty() || norm.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    Some(norm)
}

/// Builds a clean HTTPS 500×500 QQ Music album cover URL, sanitizing `_N` revision suffixes on
/// `pmid` values and rejecting QQ's generic disc placeholder (`000MkMni19ClKG`).
pub fn qq_album_cover(album_mid: &str) -> Option<String> {
    let raw = album_mid.trim();
    if raw.is_empty() {
        return None;
    }
    let base = raw.split('_').next().unwrap_or(raw).trim();
    if base.is_empty() || base == QQ_PLACEHOLDER_ALBUM_MID {
        None
    } else {
        Some(format!(
            "https://y.gtimg.cn/music/photo_new/T002R500x500M000{base}.jpg"
        ))
    }
}

/// Builds a stock-WIC-compatible HTTPS artist avatar URL (`.jpg`, never `.webp`).
pub fn qq_artist_avatar(singer_mid: &str, raw_pic: Option<&str>) -> Option<String> {
    if let Some(pic) = raw_pic.map(str::trim).filter(|s| !s.is_empty()) {
        let mut https = upgrade_https(pic);
        if let Some(trimmed) = https.strip_suffix(".webp") {
            https = format!("{trimmed}.jpg");
        }
        if !https.is_empty() && !https.contains(QQ_PLACEHOLDER_ALBUM_MID) {
            return Some(https);
        }
    }
    let base = singer_mid
        .trim()
        .split('_')
        .next()
        .unwrap_or("")
        .trim();
    if base.is_empty() {
        None
    } else {
        Some(format!(
            "https://y.gtimg.cn/music/photo_new/T001R500x500M000{base}.jpg"
        ))
    }
}

fn non_placeholder_qq_fallback(fallback_art: Option<&str>) -> Option<String> {
    let u = fallback_art?.trim();
    if u.is_empty() || u.contains(QQ_PLACEHOLDER_ALBUM_MID) {
        None
    } else {
        let mut https = upgrade_https(u);
        if let Some(trimmed) = https.strip_suffix(".webp") {
            https = format!("{trimmed}.jpg");
        }
        Some(https)
    }
}

fn upgrade_https(url: &str) -> String {
    let u = url.trim();
    if let Some(rest) = u.strip_prefix("http://") {
        format!("https://{rest}")
    } else if let Some(rest) = u.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        u.to_string()
    }
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&quot;", "\"")
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Strips QQ Music search highlight tags (`<em>...</em>`, `<br/>`, simple HTML tags) BEFORE
/// decoding HTML entities so literal angle-bracketed titles (`&lt;你的名字。&gt;`) survive intact.
pub fn strip_html_em_tags(s: &str) -> String {
    let has_raw_lt = s.contains('<');
    let stripped = if !has_raw_lt {
        s.to_string()
    } else {
        let mut out = String::with_capacity(s.len());
        let mut in_tag = false;
        let mut tag_buf = String::new();
        for ch in s.chars() {
            if in_tag {
                if ch == '>' {
                    let trimmed_tag = tag_buf.trim();
                    let first_b = trimmed_tag.as_bytes().first().copied();
                    let looks_like_html_tag = matches!(
                        first_b,
                        Some(b) if b.is_ascii_alphabetic() || b == b'/' || b == b'!'
                    );
                    if looks_like_html_tag {
                        let tl = trimmed_tag.to_ascii_lowercase();
                        if tl.starts_with("br") {
                            out.push(' ');
                        }
                    } else {
                        out.push('<');
                        out.push_str(&tag_buf);
                        out.push('>');
                    }
                    tag_buf.clear();
                    in_tag = false;
                } else {
                    tag_buf.push(ch);
                }
            } else if ch == '<' {
                in_tag = true;
                tag_buf.clear();
            } else {
                out.push(ch);
            }
        }
        if in_tag {
            out.push('<');
            out.push_str(&tag_buf);
        }
        out
    };
    let decoded = decode_html_entities(&stripped);
    if has_raw_lt {
        decoded.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        decoded.trim().to_string()
    }
}

fn format_compact_count(count: u64) -> String {
    if count >= 100_000_000 {
        format!("{:.1}亿", count as f64 / 100_000_000.0)
    } else if count >= 10_000 {
        format!("{:.1}万", count as f64 / 10_000.0)
    } else {
        count.to_string()
    }
}

fn json_u64(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_i64().filter(|&n| n >= 0).map(|n| n as u64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn json_string_id(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "0")
        .map(str::to_string)
        .or_else(|| v.as_u64().filter(|&n| n > 0).map(|n| n.to_string()))
        .or_else(|| v.as_i64().filter(|&n| n > 0).map(|n| n.to_string()))
}

// ============================================================================
// Song Parsing & `musicu.fcg` Transport
// ============================================================================

pub fn parse_qq_song_modern(v: &Value, fallback_art: Option<&str>) -> Option<AgentTrackInput> {
    let mid = v
        .get("mid")
        .or_else(|| v.get("songmid"))
        .or_else(|| v.get("song_mid"))
        .and_then(Value::as_str)?
        .trim()
        .to_string();
    if mid.is_empty() {
        return None;
    }
    let raw_name = v
        .get("name")
        .or_else(|| v.get("title"))
        .or_else(|| v.get("songname"))
        .and_then(Value::as_str)?
        .trim();
    let name = strip_html_em_tags(raw_name);
    if name.is_empty() {
        return None;
    }

    let artist_name = v
        .get("singer")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    s.get("name")
                        .or_else(|| s.get("title"))
                        .and_then(Value::as_str)
                        .map(strip_html_em_tags)
                        .filter(|nm| !nm.is_empty())
                })
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();

    let album_name = v
        .pointer("/album/name")
        .or_else(|| v.pointer("/album/title"))
        .or_else(|| v.get("albumname"))
        .and_then(Value::as_str)
        .map(strip_html_em_tags)
        .unwrap_or_default();

    let artwork_url = v
        .pointer("/album/mid")
        .and_then(Value::as_str)
        .and_then(qq_album_cover)
        .or_else(|| {
            v.pointer("/album/pmid")
                .and_then(Value::as_str)
                .and_then(qq_album_cover)
        })
        .or_else(|| {
            v.get("albummid")
                .and_then(Value::as_str)
                .and_then(qq_album_cover)
        })
        .or_else(|| {
            v.get("albumpmid")
                .and_then(Value::as_str)
                .and_then(qq_album_cover)
        })
        .or_else(|| non_placeholder_qq_fallback(fallback_art));

    let media_mid = v
        .pointer("/file/media_mid")
        .or_else(|| v.get("strMediaMid"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&mid)
        .to_string();

    let duration_sec = v
        .get("interval")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);

    let mut audio_traits = Vec::new();
    let has_master_new = v
        .pointer("/file/size_new")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().take(2).any(|x| json_u64(x).unwrap_or(0) > 0));
    if v.pointer("/file/size_hires").and_then(json_u64).unwrap_or(0) > 0 || has_master_new {
        audio_traits.push("hi-res-lossless".to_string());
    } else if v.pointer("/file/size_flac").and_then(json_u64).unwrap_or(0) > 0
        || v.get("sizeflac").and_then(json_u64).unwrap_or(0) > 0
    {
        audio_traits.push("lossless".to_string());
    }
    if v.pointer("/pay/pay_play").and_then(Value::as_i64).unwrap_or(0) == 1
        || v.pointer("/pay/payplay").and_then(Value::as_i64).unwrap_or(0) == 1
    {
        audio_traits.push("vip".to_string());
    }

    Some(AgentTrackInput {
        id: format!("qq:{mid}"),
        catalog_id: Some(media_mid),
        kind: Some("qq-song".to_string()),
        name,
        artist_name,
        album_name,
        duration_sec,
        artwork_url,
        audio_traits,
    })
}

/// Constructs a unified Web `y.qq.com` `comm` payload shared by `verify_account_profile`,
/// `request_vkey_batch`, and Stage 4 of `resolve_song_stream` (no Android Lite `qqmusiclight` fields).
fn build_qq_web_comm(auth: &QQCookieAuth, ct: u32, guid: &str) -> Value {
    let uin_str = if auth.uin.is_empty() {
        "0"
    } else {
        auth.uin.as_str()
    };
    let mut comm = json!({
        "ct": ct,
        "cv": 0,
        "format": "json",
        "platform": "yqq",
        "tmeAppID": "qqmusic",
        "guid": guid,
        "g_tk": auth.g_tk,
        "g_tk_new_20200303": auth.g_tk,
        "uin": uin_str,
        "qq": uin_str
    });
    if !auth.keyst.is_empty() {
        comm["authst"] = Value::String(auth.keyst.clone());
    }
    if auth.login_type > 0 {
        comm["tmeLoginType"] = json!(auth.login_type);
    }
    comm
}

async fn qq_musicu_with_exact_comm(
    mut body: Value,
    cookie: Option<&str>,
    comm: Value,
) -> Result<Value, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    if let Some(obj) = body.as_object_mut() {
        obj.insert("comm".to_string(), comm);
    }
    let mut req = QQ_HTTP
        .post(QQ_MUSICU_URL)
        .header("Referer", QQ_REFERER)
        .header("Origin", QQ_ORIGIN)
        .header("Content-Type", "application/json")
        .json(&body);
    if !auth.normalized_cookie.is_empty()
        && !auth.normalized_cookie.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        req = req.header("Cookie", auth.normalized_cookie.as_str());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("QQ 音乐接口请求失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("QQ 音乐接口 HTTP {}", resp.status().as_u16()));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("QQ 音乐响应解析失败: {e}"))
}

fn build_qq_musicu_write_url(auth: &QQCookieAuth, g_tk: u64, g_tk_new: u64) -> String {
    let login_uin = if !auth.uin.is_empty() && auth.uin.bytes().all(|b| b.is_ascii_digit()) {
        auth.uin.as_str()
    } else {
        "0"
    };
    format!(
        "{QQ_MUSICU_URL}?g_tk={g_tk}&g_tk_new_20200303={g_tk_new}&loginUin={login_uin}&hostUin=0&format=json&inCharset=utf8&outCharset=utf-8&notice=0&platform=yqq.json&needNewCode=0"
    )
}

async fn qq_musicu_web_write(
    mut body: Value,
    auth: &QQCookieAuth,
    ct: u32,
    g_tk: u64,
    g_tk_new: u64,
) -> Result<Value, String> {
    let mut comm = build_qq_web_comm(auth, ct, &QQ_SESSION_GUID);
    comm["g_tk"] = json!(g_tk);
    comm["g_tk_new_20200303"] = json!(g_tk_new);
    if let Some(obj) = body.as_object_mut() {
        obj.insert("comm".to_string(), comm);
    }
    let url = build_qq_musicu_write_url(auth, g_tk, g_tk_new);
    let mut req = QQ_HTTP
        .post(&url)
        .header("Referer", QQ_REFERER)
        .header("Origin", QQ_ORIGIN)
        .header("Content-Type", "application/json; charset=UTF-8")
        .json(&body);
    if !auth.normalized_cookie.is_empty()
        && !auth.normalized_cookie.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        req = req.header("Cookie", auth.normalized_cookie.as_str());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("QQ 音乐写接口请求失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("QQ 音乐写接口 HTTP {}", resp.status().as_u16()));
    }
    let text = resp
        .text()
        .await
        .map_err(|e| format!("QQ 音乐写接口读取响应失败: {e}"))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("QQ 音乐写接口返回空响应体".to_string());
    }
    serde_json::from_str::<Value>(trimmed)
        .or_else(|_| {
            extract_json_object_from_jsonp(trimmed)
                .ok_or_else(|| "响应不含有效 JSON 对象".to_string())
                .and_then(|s| serde_json::from_str::<Value>(s).map_err(|e| e.to_string()))
        })
        .map_err(|e| format!("QQ 音乐写接口响应解析失败: {e}"))
}

async fn qq_musicu_with_comm(
    mut body: Value,
    cookie: Option<&str>,
    comm_overrides: Option<Value>,
) -> Result<Value, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();

    let mut comm = json!({
        "ct": 11,
        "cv": 1003006,
        "v": 1003006,
        "os_ver": "12",
        "phonetype": "0",
        "devicelevel": "31",
        "tmeAppID": "qqmusiclight",
        "g_tk": auth.g_tk,
        "g_tk_new_20200303": auth.g_tk
    });
    if !auth.uin.is_empty() {
        comm["uin"] = Value::String(auth.uin.clone());
    }
    if !auth.keyst.is_empty() {
        comm["authst"] = Value::String(auth.keyst.clone());
    }
    if auth.login_type > 0 {
        comm["tmeLoginType"] = json!(auth.login_type);
    }
    if let (Some(base_obj), Some(Value::Object(ov))) = (comm.as_object_mut(), comm_overrides) {
        for (k, v) in ov {
            base_obj.insert(k, v);
        }
    }
    if let Some(obj) = body.as_object_mut() {
        obj.insert("comm".to_string(), comm);
    }

    let mut req = QQ_HTTP
        .post(QQ_MUSICU_URL)
        .header("Referer", QQ_REFERER)
        .header("Origin", QQ_ORIGIN)
        .header("Content-Type", "application/json")
        .json(&body);
    if !auth.normalized_cookie.is_empty()
        && !auth.normalized_cookie.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        req = req.header("Cookie", auth.normalized_cookie.as_str());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("QQ 音乐接口请求失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("QQ 音乐接口 HTTP {}", resp.status().as_u16()));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("QQ 音乐响应解析失败: {e}"))
}

async fn qq_musicu(body: Value, cookie: Option<&str>) -> Result<Value, String> {
    qq_musicu_with_comm(body, cookie, None).await
}

// ============================================================================
// Account Verification, VIP Status & Personal Playlists
// ============================================================================

fn parse_vip_summary(vip_v2: &Value, vip_login: &Value, uin: &str) -> (bool, i64, String) {
    // 1. `userInfo.VipQueryServer` / `SRFVipQuery_V2` (`data.v_vip_info[]` or map keyed by uin)
    let entry = vip_v2
        .pointer("/data/v_vip_info")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .or_else(|| {
            if !uin.is_empty() {
                vip_v2.pointer(&format!("/data/map_vip_info/{uin}"))
            } else {
                None
            }
        })
        .or_else(|| vip_v2.pointer("/data"));

    if let Some(node) = entry {
        let svip_flag = node
            .get("super_vip")
            .or_else(|| node.get("svip"))
            .or_else(|| node.pointer("/svip_info/flag"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let green_flag = node
            .get("vip")
            .or_else(|| node.get("green_vip"))
            .or_else(|| node.get("year_flag"))
            .or_else(|| node.pointer("/green_vip_info/flag"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let level = node
            .get("vip_level")
            .or_else(|| node.get("level"))
            .or_else(|| node.pointer("/green_vip_info/level"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if svip_flag > 0 {
            let lbl = if level > 0 {
                format!("超级会员 SVIP Lv.{level}")
            } else {
                "超级会员 SVIP".to_string()
            };
            return (true, level, lbl);
        }
        if green_flag > 0 {
            let lbl = if level > 0 {
                format!("绿钻豪华版 Lv.{level}")
            } else {
                "绿钻会员 VIP".to_string()
            };
            return (true, level, lbl);
        }
    }

    // 2. Fallback: `VipLogin.VipLoginInter` / `vip_login_base`
    if let Some(node) = vip_login.pointer("/data") {
        let svip = node.get("svip").and_then(Value::as_i64).unwrap_or(0);
        let vip = node
            .get("vip")
            .or_else(|| node.get("music_vip"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let level = node.get("level").and_then(Value::as_i64).unwrap_or(0);
        if svip > 0 {
            return (true, level, "超级会员 SVIP".to_string());
        }
        if vip > 0 {
            return (true, level, "绿钻会员 VIP".to_string());
        }
    }

    (false, 0, String::new())
}

fn evaluate_qq_account_profile(
    auth: &QQCookieAuth,
    musicu_res: Result<Value, String>,
    legacy_res: Result<Value, String>,
) -> Result<QQAccountProfile, String> {
    let has_key = auth.has_auth();

    let (musicu_json, legacy_json) = match (musicu_res, legacy_res) {
        (Err(me), Err(_)) => return Err(me),
        (Err(me), Ok(leg)) => {
            let leg_code = leg.get("code").and_then(Value::as_i64);
            if has_key {
                if leg_code.is_some_and(|c| c == 1000 || c == 2000 || c == 4000) {
                    return Ok(QQAccountProfile {
                        logged_in: false,
                        uin: auth.uin.clone(),
                        encrypt_uin: auth.encrypt_uin.clone(),
                        nickname: auth.uin.clone(),
                        login_type: auth.login_type,
                        message: "QQ 音乐登录态已失效或 Cookie 无效，请重新从 y.qq.com 复制完整 Cookie"
                            .to_string(),
                        ..Default::default()
                    });
                }
                return Err(me);
            }
            (Value::Null, leg)
        }
        (Ok(mj), leg_res) => (mj, leg_res.unwrap_or(Value::Null)),
    };

    let header_base = musicu_json
        .pointer("/header/data/Info/BaseInfo")
        .or_else(|| musicu_json.pointer("/header/data/base_info"))
        .unwrap_or(&Value::Null);

    let encrypt_uin = header_base
        .get("EncryptedUin")
        .or_else(|| header_base.get("encrypt_uin"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| (!auth.encrypt_uin.is_empty()).then(|| auth.encrypt_uin.clone()))
        .or_else(|| {
            legacy_json
                .pointer("/data/creator/encrypt_uin")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default();

    let nick = header_base
        .get("Name")
        .or_else(|| header_base.get("nick"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            legacy_json
                .pointer("/data/creator/nick")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or(&auth.uin)
        .to_string();

    let avatar_url = header_base
        .get("Avatar")
        .and_then(Value::as_str)
        .or_else(|| {
            legacy_json
                .pointer("/data/creator/headpic")
                .and_then(Value::as_str)
        })
        .map(upgrade_https)
        .filter(|s| !s.is_empty());

    let (parsed_is_vip, parsed_vip_level, parsed_vip_label) = parse_vip_summary(
        musicu_json.get("vip_v2").unwrap_or(&Value::Null),
        musicu_json.get("vip_login").unwrap_or(&Value::Null),
        &auth.uin,
    );

    let logged_in = if !has_key {
        false
    } else {
        let musicu_code = musicu_json.get("code").and_then(Value::as_i64).unwrap_or(-1);
        let vip_login_code = musicu_json.pointer("/vip_login/code").and_then(Value::as_i64);
        let vip_login_data = musicu_json
            .pointer("/vip_login/data")
            .and_then(Value::as_object);
        let vip_login_zero_uin = vip_login_data.and_then(|o| o.get("uin")).is_some_and(|u| {
            u.as_i64() == Some(0)
                || u.as_str().map(str::trim) == Some("")
                || u.as_str().map(str::trim) == Some("0")
        });
        let vip_login_rejected = vip_login_code.is_some_and(|c| c != 0)
            || vip_login_data
                .and_then(|o| o.get("ret"))
                .and_then(Value::as_i64)
                .is_some_and(|r| r != 0)
            || vip_login_zero_uin;
        let vip_login_ok = vip_login_code == Some(0)
            && !vip_login_rejected
            && vip_login_data.is_some_and(|o| !o.is_empty());

        let vip_v2_code = musicu_json.pointer("/vip_v2/code").and_then(Value::as_i64);
        let vip_v2_ok = vip_v2_code == Some(0)
            && (parsed_is_vip
                || musicu_json
                    .pointer("/vip_v2/data/v_vip_info")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty())
                || musicu_json
                    .pointer("/vip_v2/data/map_vip_info")
                    .and_then(Value::as_object)
                    .is_some_and(|m| !m.is_empty()));

        let header_code = musicu_json.pointer("/header/code").and_then(Value::as_i64);
        let header_ok = header_code == Some(0)
            && (header_base
                .get("Name")
                .or_else(|| header_base.get("nick"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
                || header_base
                    .get("EncryptedUin")
                    .or_else(|| header_base.get("encrypt_uin"))
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty()));

        let legacy_code = legacy_json.get("code").and_then(Value::as_i64);
        let legacy_rejected = legacy_code.is_some_and(|c| c == 1000 || c == 2000 || c == 4000);
        let legacy_authed = legacy_code == Some(0)
            && legacy_json
                .pointer("/data/creator/nick")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            && legacy_json
                .pointer("/data/mymusic")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty());

        musicu_code == 0
            && !vip_login_rejected
            && (vip_login_ok
                || (vip_login_code.is_none()
                    && !legacy_rejected
                    && ((header_ok && vip_v2_ok) || legacy_authed)))
    };

    let (is_vip, vip_level, vip_label) = if logged_in {
        (parsed_is_vip, parsed_vip_level, parsed_vip_label)
    } else {
        (false, 0, String::new())
    };

    let acct_tag = if auth.login_type == 1 { "微信" } else { "QQ" };
    let status = if logged_in && is_vip && !vip_label.is_empty() {
        format!("已连接：{nick} ({acct_tag} {} · {vip_label})", auth.uin)
    } else if logged_in {
        format!("已连接：{nick} ({acct_tag} {} · 已携带鉴权 Key)", auth.uin)
    } else if has_key {
        "QQ 音乐登录态已失效或 Cookie 无效，请重新扫码登录或从 y.qq.com 复制完整 Cookie".to_string()
    } else {
        format!(
            "已识别账号：{nick} ({acct_tag} {} · 缺少 qm_keyst/qqmusic_key，请使用扫码登录或复制 Network 完整请求 Cookie)",
            auth.uin
        )
    };

    Ok(QQAccountProfile {
        logged_in,
        uin: auth.uin.clone(),
        encrypt_uin,
        nickname: nick,
        avatar_url,
        is_vip,
        vip_level,
        vip_label,
        login_type: auth.login_type,
        message: status,
    })
}

fn build_user_playlists_initial(
    auth: &QQCookieAuth,
    musicu_json: &Value,
    legacy_json: &Value,
) -> (Vec<QQCard>, HashSet<String>) {
    let mut out = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    // 1. Liked Songs (`mymusic[0]` with non-zero id, or virtual `qq-liked` dirid=201 whenever `auth.has_auth()`)
    let mut added_liked = false;
    if let Some(fav) = legacy_json.pointer("/data/mymusic/0") {
        if let Some(id) = json_u64(fav.get("id").unwrap_or(&Value::Null)).filter(|&x| x > 0) {
            let id_s = id.to_string();
            let num = fav.get("num0").and_then(json_u64).unwrap_or(0);
            let pic = fav
                .get("laypic")
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty());
            seen_ids.insert(id_s.clone());
            out.push(QQCard {
                id: id_s,
                kind: "qq-playlist".to_string(),
                title: "我喜欢 (QQ音乐)".to_string(),
                subtitle: format!("{num} 首喜爱歌曲"),
                description: String::new(),
                artwork_url: pic,
                badge: Some("我喜欢".to_string()),
                item_count: u32::try_from(num).ok(),
                ..Default::default()
            });
            added_liked = true;
        }
    }
    if !added_liked && auth.has_auth() {
        let num = legacy_json
            .pointer("/data/mymusic/0/num0")
            .and_then(json_u64)
            .unwrap_or(0);
        let pic = legacy_json
            .pointer("/data/mymusic/0/laypic")
            .and_then(Value::as_str)
            .map(upgrade_https)
            .filter(|s| !s.is_empty());
        out.push(QQCard {
            id: "201".to_string(),
            kind: "qq-liked".to_string(),
            title: "我喜欢 (QQ音乐)".to_string(),
            subtitle: if num > 0 {
                format!("{num} 首喜爱歌曲")
            } else {
                "红心喜爱歌曲".to_string()
            },
            description: String::new(),
            artwork_url: pic,
            badge: Some("我喜欢".to_string()),
            item_count: (num > 0).then(|| u32::try_from(num).ok()).flatten(),
            ..Default::default()
        });
    }

    // 2. Created playlists from modern `GetPlaylistByUin`
    if let Some(arr) = musicu_json
        .pointer("/created/data/v_playlist")
        .or_else(|| musicu_json.pointer("/created/data/list"))
        .and_then(Value::as_array)
    {
        for item in arr {
            let dir_id = item.get("dirId").and_then(json_u64).unwrap_or(0);
            if dir_id == 201 || dir_id == 202 {
                continue;
            }
            let Some(id) = item
                .get("tid")
                .or_else(|| item.get("dissid"))
                .and_then(json_string_id)
            else {
                continue;
            };
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let title = strip_html_em_tags(
                item.get("dirName")
                    .or_else(|| item.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("QQ 自建歌单"),
            );
            let cnt = item
                .get("songNum")
                .or_else(|| item.get("songnum"))
                .and_then(json_u64)
                .unwrap_or(0);
            let sub = if cnt > 0 {
                format!("自建歌单 · {cnt} 首")
            } else {
                "自建歌单".to_string()
            };
            let pic = item
                .get("picUrl")
                .or_else(|| item.get("picurl"))
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty());
            out.push(QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: String::new(),
                artwork_url: pic,
                badge: Some("自建歌单".to_string()),
                item_count: u32::try_from(cnt).ok(),
                ..Default::default()
            });
        }
    }

    (out, seen_ids)
}

pub async fn verify_account_profile(raw_cookie: &str) -> Result<QQAccountProfile, String> {
    let trimmed = raw_cookie.trim();
    if trimmed.is_empty() {
        return Ok(QQAccountProfile {
            logged_in: false,
            message: "未配置 QQ 音乐账号（游客模式可浏览全站巅峰榜/歌单；可在设置扫码登录或粘贴完整 Cookie）"
                .to_string(),
            ..Default::default()
        });
    }
    let auth = parse_qq_cookie_auth(trimmed);
    if auth.uin.is_empty() {
        return Ok(QQAccountProfile {
            logged_in: false,
            message: "未从 Cookie 中解析到 uin / euin 字段，请使用扫码登录或从 y.qq.com 复制完整 Cookie"
                .to_string(),
            ..Default::default()
        });
    }
    if auth.keyst.is_empty() {
        return Ok(QQAccountProfile {
            logged_in: false,
            uin: auth.uin.clone(),
            encrypt_uin: auth.encrypt_uin.clone(),
            nickname: auth.uin.clone(),
            login_type: auth.login_type,
            message: "Cookie 缺少关键鉴权字段 qm_keyst / qqmusic_key（document.cookie 会省略 HttpOnly Cookie），请使用扫码登录或在开发者工具 Network 请求头中复制完整 Cookie"
                .to_string(),
            ..Default::default()
        });
    }

    let host_uin = if !auth.encrypt_uin.is_empty() {
        auth.encrypt_uin.clone()
    } else {
        auth.uin.clone()
    };

    // Run modern musicu.fcg VIP + HomepageHeader batch alongside legacy profile endpoint concurrently.
    let musicu_payload = json!({
        "header": {
            "module": "music.UnifiedHomepage.UnifiedHomepageSrv",
            "method": "GetHomepageHeader",
            "param": {"uin": host_uin, "IsQueryTabDetail": 1}
        },
        "vip_v2": {
            "module": "userInfo.VipQueryServer",
            "method": "SRFVipQuery_V2",
            "param": {"uin_list": [auth.uin]}
        },
        "vip_login": {
            "module": "VipLogin.VipLoginInter",
            "method": "vip_login_base",
            "param": {}
        }
    });
    let web_comm = build_qq_web_comm(&auth, 24, &QQ_SESSION_GUID);
    let safe_ck = safe_qq_cookie_header(Some(trimmed));
    let numeric_uin = auth.uin.bytes().all(|b| b.is_ascii_digit());
    let legacy_url = format!(
        "https://c.y.qq.com/rsc/fcgi-bin/fcg_get_profile_homepage.fcg?cid=205360838&userid={}&reqfrom=1&format=json",
        auth.uin
    );

    let musicu_fut = qq_musicu_with_exact_comm(musicu_payload, safe_ck.as_deref(), web_comm);
    let legacy_fut = async {
        if !numeric_uin {
            return Err("non-numeric euin skipped legacy endpoint".to_string());
        }
        let mut req = QQ_HTTP.get(&legacy_url).header("Referer", QQ_REFERER);
        if let Some(ck) = safe_ck.as_deref() {
            req = req.header("Cookie", ck);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("验证 QQ 音乐账号失败: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("验证 QQ 音乐账号 HTTP {}", resp.status().as_u16()));
        }
        resp.json::<Value>()
            .await
            .map_err(|e| format!("解析 QQ 主页信息失败: {e}"))
    };
    let (musicu_res, legacy_res) = tokio::join!(musicu_fut, legacy_fut);
    evaluate_qq_account_profile(&auth, musicu_res, legacy_res)
}

pub async fn verify_account(raw_cookie: &str) -> Result<QQAccountInfo, String> {
    verify_account_profile(raw_cookie)
        .await
        .map(QQAccountProfile::into_account_info)
}

/// Fetches the user's QQ Music playlists combining Liked Songs (`dirid=201`), Created playlists
/// (`PlaylistBaseRead.GetPlaylistByUin`), and Collected/Favorited playlists
/// (`PlaylistFavRead.CgiGetPlaylistFavInfo`), with legacy `fcg_get_profile_homepage.fcg` fallback.
pub async fn fetch_user_playlists(raw_cookie: &str) -> Result<Vec<QQCard>, String> {
    let auth = parse_qq_cookie_auth(raw_cookie);
    if auth.uin.is_empty() {
        return Ok(Vec::new());
    }
    let safe_ck = safe_qq_cookie_header(Some(raw_cookie));

    let fav_uin = if !auth.encrypt_uin.is_empty() {
        auth.encrypt_uin.clone()
    } else {
        auth.uin.clone()
    };

    let musicu_payload = json!({
        "created": {
            "module": "music.musicasset.PlaylistBaseRead",
            "method": "GetPlaylistByUin",
            "param": {"uin": auth.uin}
        },
        "faved": {
            "module": "music.musicasset.PlaylistFavRead",
            "method": "CgiGetPlaylistFavInfo",
            "param": {"uin": fav_uin, "offset": 0, "size": 100}
        }
    });
    let legacy_url = format!(
        "https://c.y.qq.com/rsc/fcgi-bin/fcg_get_profile_homepage.fcg?cid=205360838&userid={}&reqfrom=1&format=json",
        auth.uin
    );

    let web_comm = build_qq_web_comm(&auth, 24, &QQ_SESSION_GUID);
    let musicu_fut = qq_musicu_with_exact_comm(musicu_payload, safe_ck.as_deref(), web_comm);
    let legacy_fut = async {
        let mut req = QQ_HTTP.get(&legacy_url).header("Referer", QQ_REFERER);
        if let Some(ck) = safe_ck.as_deref() {
            req = req.header("Cookie", ck);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("获取 QQ 个人歌单失败: {e}"))?;
        resp.json::<Value>()
            .await
            .map_err(|e| format!("解析歌单失败: {e}"))
    };
    let (musicu_res, legacy_res) = tokio::join!(musicu_fut, legacy_fut);
    let musicu_json = musicu_res.unwrap_or(Value::Null);
    let legacy_json = legacy_res.unwrap_or(Value::Null);

    record_user_playlist_dir_mappings(&auth.uin, &musicu_json, &legacy_json);

    let (mut out, mut seen_ids) = build_user_playlists_initial(&auth, &musicu_json, &legacy_json);

    // 3. Legacy `mydiss/list` supplement (deduped)
    if let Some(arr) = legacy_json
        .pointer("/data/mydiss/list")
        .and_then(Value::as_array)
    {
        for item in arr {
            let Some(id) = item.get("dissid").and_then(json_string_id) else {
                continue;
            };
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let title = strip_html_em_tags(
                item.get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("QQ 歌单"),
            );
            let sub = item
                .get("subtitle")
                .and_then(Value::as_str)
                .unwrap_or("自建歌单")
                .to_string();
            let pic = item
                .get("picurl")
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty());
            out.push(QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: String::new(),
                artwork_url: pic,
                badge: Some("自建歌单".to_string()),
                ..Default::default()
            });
        }
    }

    // 4. Collected / Favorited playlists from `CgiGetPlaylistFavInfo`
    //    If cookie lacked `euin` and legacy endpoint gave `encrypt_uin`, retry fav list once!
    let mut fav_arr_opt = musicu_json
        .pointer("/faved/data/v_list")
        .or_else(|| musicu_json.pointer("/faved/data/list"))
        .and_then(Value::as_array)
        .cloned();
    if fav_arr_opt.as_ref().is_none_or(Vec::is_empty) && auth.encrypt_uin.is_empty() {
        if let Some(euin) = legacy_json
            .pointer("/data/creator/encrypt_uin")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let fav_payload = json!({
                "faved": {
                    "module": "music.musicasset.PlaylistFavRead",
                    "method": "CgiGetPlaylistFavInfo",
                    "param": {"uin": euin, "offset": 0, "size": 100}
                }
            });
                if let Ok(fj) = qq_musicu_with_exact_comm(
                    fav_payload,
                    safe_ck.as_deref(),
                    build_qq_web_comm(&auth, 24, &QQ_SESSION_GUID),
                )
                .await
                {
                    record_user_playlist_dir_mappings(&auth.uin, &fj, &Value::Null);
                    fav_arr_opt = fj
                        .pointer("/faved/data/v_list")
                        .or_else(|| fj.pointer("/faved/data/list"))
                        .and_then(Value::as_array)
                        .cloned();
                }
        }
    }

    if let Some(arr) = fav_arr_opt {
        for item in arr {
            let Some(id) = item
                .get("tid")
                .or_else(|| item.get("dissid"))
                .or_else(|| item.get("id"))
                .and_then(json_string_id)
            else {
                continue;
            };
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let title = strip_html_em_tags(
                item.get("name")
                    .or_else(|| item.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("收藏歌单"),
            );
            let cnt = item
                .get("songnum")
                .or_else(|| item.get("songNum"))
                .and_then(json_u64)
                .unwrap_or(0);
            let creator = item
                .get("nickname")
                .or_else(|| item.pointer("/creator/nick"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let sub = match (!creator.is_empty(), cnt > 0) {
                (true, true) => format!("{creator} · {cnt} 首"),
                (true, false) => format!("by {creator}"),
                (false, true) => format!("收藏歌单 · {cnt} 首"),
                (false, false) => "收藏歌单".to_string(),
            };
            let pic = item
                .get("logo")
                .or_else(|| item.get("picurl"))
                .or_else(|| item.get("picUrl"))
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty());
            out.push(QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: String::new(),
                artwork_url: pic,
                badge: Some("收藏歌单".to_string()),
                item_count: u32::try_from(cnt).ok(),
                ..Default::default()
            });
        }
    }

    Ok(out)
}

// ============================================================================
// Listening History (Cloud Recent Play) & Personalized Collections
// ============================================================================

/// Pure parser for `music.musicasset.PlayRecentlyRead` / `GetPlayRecentlyInfo` responses.
pub fn parse_qq_recent_plays_response(json: &Value, limit: usize) -> Vec<PlayHistoryEntry> {
    let data = json
        .pointer("/recent/data")
        .or_else(|| json.pointer("/recent_play/data"))
        .or_else(|| json.get("data"))
        .unwrap_or(json);

    let list_opt = data
        .get("songList")
        .or_else(|| data.get("songlist"))
        .or_else(|| data.get("tracks"))
        .or_else(|| data.get("list"))
        .or_else(|| data.get("v_list"))
        .and_then(Value::as_array);

    let Some(arr) = list_opt else {
        return Vec::new();
    };

    let cap = limit.max(1);
    let mut out = Vec::with_capacity(arr.len().min(cap));
    let mut seen: HashSet<String> = HashSet::with_capacity(arr.len().min(cap));

    for item in arr {
        if out.len() >= cap {
            break;
        }
        let song_node = item
            .get("songInfo")
            .or_else(|| item.get("song_info"))
            .or_else(|| item.get("track_info"))
            .or_else(|| item.get("song"))
            .unwrap_or(item);
        let Some(track) = parse_qq_song_modern(song_node, None) else {
            continue;
        };
        if !seen.insert(track.id.clone()) {
            continue;
        }

        let raw_ts = item
            .get("playTime")
            .or_else(|| item.get("play_time"))
            .or_else(|| item.get("lastPlayTime"))
            .or_else(|| item.get("last_play_time"))
            .or_else(|| item.get("time"))
            .or_else(|| item.get("timestamp"))
            .and_then(json_u64);

        let (played_at_unix, played_at_ms) = match raw_ts {
            Some(ts) if ts >= 1_000_000_000_000 => (Some(ts / 1000), Some(ts as i64)),
            Some(ts) if ts > 0 => (Some(ts), Some((ts as i64).saturating_mul(1000))),
            _ => (None, None),
        };

        let play_count = item
            .get("playCount")
            .or_else(|| item.get("play_count"))
            .or_else(|| item.get("cnt"))
            .and_then(json_u64)
            .filter(|&n| n > 0);

        let subtitle_badge = play_count.map(|c| format!("播放 {c} 次"));

        out.push(PlayHistoryEntry {
            track,
            played_at_unix,
            played_at_ms,
            progress_sec: None,
            play_count,
            score: None,
            reason: None,
            subtitle_badge,
            context_kind: None,
            context_id: None,
            context_title: None,
        });
    }

    out
}

/// Fetches the logged-in user's cloud recent plays (`music.musicasset.PlayRecentlyRead.GetPlayRecentlyInfo`).
/// Gracefully returns an empty bundle with a friendly note in guest mode so `arch-ui` can merge local history.
pub async fn fetch_recent_plays(
    cookie: Option<&str>,
    limit: usize,
) -> Result<PlayHistoryBundle, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    if !auth.has_auth() {
        return Ok(PlayHistoryBundle {
            recent_tracks: Vec::new(),
            recent_containers: Vec::new(),
            top_week: Vec::new(),
            top_all_time: Vec::new(),
            supports_cloud_history: true,
            supports_top_rank: false,
            note: Some(
                "粘贴 QQ 音乐登录 Cookie 可同步云端最近播放，当前仅显示本机听歌记录".to_string(),
            ),
        });
    }

    let payload = json!({
        "recent": {
            "module": "music.musicasset.PlayRecentlyRead",
            "method": "GetPlayRecentlyInfo",
            "param": {}
        }
    });
    let web_comm = json!({ "ct": 24, "cv": 0 });
    let json = qq_musicu_with_comm(payload, cookie, Some(web_comm)).await?;
    let recent_code = json
        .pointer("/recent/code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let recent_tracks = parse_qq_recent_plays_response(&json, limit.clamp(1, 500));

    let note = if recent_code == 1000 {
        Some("QQ 音乐登录态已过期，请重新粘贴 Cookie 以同步云端最近播放".to_string())
    } else if recent_tracks.is_empty() {
        Some("云端暂无最近播放记录，将与本机听歌记录合并展示".to_string())
    } else {
        None
    };

    Ok(PlayHistoryBundle {
        recent_tracks,
        recent_containers: Vec::new(),
        top_week: Vec::new(),
        top_all_time: Vec::new(),
        supports_cloud_history: true,
        supports_top_rank: false,
        note,
    })
}

/// Fetches QQ Music's personalized "Daily 30" (`dirid=202` via `music.srfDissInfo.DissInfo.CgiGetDiss`).
pub async fn fetch_daily_30(cookie: Option<&str>) -> Result<QQDetail, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    if !auth.has_auth() {
        return Err("每日 30 首需要登录 QQ 音乐账号（请在设置粘贴 Cookie）".to_string());
    }

    let mut param = json!({
        "disstid": 0,
        "dirid": 202,
        "tag": true,
        "song_begin": 0,
        "song_num": 50,
        "userinfo": true,
        "orderlist": true
    });
    if !auth.encrypt_uin.is_empty() {
        param["enc_host_uin"] = Value::String(auth.encrypt_uin.clone());
    }

    let payload = json!({
        "pl": {
            "module": "music.srfDissInfo.DissInfo",
            "method": "CgiGetDiss",
            "param": param
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let page = parse_qq_playlist_page(&json);
    if page.tracks.is_empty() {
        return Err(
            "未获取到每日 30 首（请确认 QQ 音乐 Cookie 包含有效 qm_keyst 且未过期）".to_string(),
        );
    }

    let dir = json.pointer("/pl/data/dirinfo").unwrap_or(&Value::Null);
    let desc = strip_html_em_tags(
        dir.get("desc")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("每日依据你的听歌口味智能定制 30 首好歌"),
    );
    let art = dir
        .get("picurl")
        .and_then(Value::as_str)
        .map(upgrade_https)
        .filter(|s| !s.is_empty())
        .or_else(|| page.tracks.first().and_then(|t| t.artwork_url.clone()));
    let total = page.tracks.len();

    Ok(QQDetail {
        id: "202".to_string(),
        kind: "qq-daily".to_string(),
        title: "每日 30 首".to_string(),
        subtitle: format!("QQ 音乐 · {total} 首专属推荐"),
        description: desc,
        artwork_url: art,
        tracks: page.tracks,
        total_track_count: Some(total),
        ..Default::default()
    })
}

/// Fetches the user's "Liked Songs" (`dirid=201`) with full 5,000-track pagination.
pub async fn fetch_liked_songs(cookie: &str) -> Result<QQDetail, String> {
    let auth = parse_qq_cookie_auth(cookie);
    if !auth.has_auth() {
        return Err("查看「我喜欢」需要登录 QQ 音乐账号（请在设置粘贴 Cookie）".to_string());
    }

    let ck_owned = if !auth.normalized_cookie.is_empty() {
        auth.normalized_cookie.clone()
    } else {
        cookie.trim().to_string()
    };
    let euin = auth.encrypt_uin.clone();

    let make_diss_payload = |song_begin: usize, song_num: usize, include_meta: bool| {
        let mut p = json!({
            "disstid": 0,
            "dirid": 201,
            "tag": include_meta,
            "song_begin": song_begin,
            "song_num": song_num,
            "userinfo": include_meta,
            "orderlist": true
        });
        if !euin.is_empty() {
            p["enc_host_uin"] = Value::String(euin.clone());
        }
        json!({
            "pl": {
                "module": "music.srfDissInfo.DissInfo",
                "method": "CgiGetDiss",
                "param": p
            }
        })
    };

    let first_json = qq_musicu(make_diss_payload(0, QQ_PLAYLIST_PAGE_SIZE, true), Some(&ck_owned)).await?;
    let first_page = parse_qq_playlist_page(&first_json);

    if first_page.tracks.is_empty() {
        // Fallback: resolve numeric liked playlist ID via `fetch_user_playlists` and paginate via `uniform_get_Dissinfo`
        if let Ok(pls) = fetch_user_playlists(&ck_owned).await {
            if let Some(liked) = pls
                .into_iter()
                .find(|p| p.kind == "qq-playlist" && p.badge.as_deref() == Some("我喜欢"))
            {
                let mut det =
                    fetch_playlist_detail_by_id(&liked.id, "我喜欢 (QQ音乐)", Some(&ck_owned))
                        .await?;
                det.kind = "qq-liked".to_string();
                return Ok(det);
            }
        }
        return Err("未获取到 QQ 音乐「我喜欢」曲目（请检查 Cookie 是否有效）".to_string());
    }

    let dir = first_json
        .pointer("/pl/data/dirinfo")
        .unwrap_or(&Value::Null);
    let art = dir
        .get("picurl")
        .and_then(Value::as_str)
        .map(upgrade_https)
        .filter(|s| !s.is_empty())
        .or_else(|| first_page.tracks.first().and_then(|t| t.artwork_url.clone()));
    let total_hint = first_page.total_song_num;

    let ck_for_pages = ck_owned.clone();
    let euin_for_pages = auth.encrypt_uin.clone();
    let tracks = paginate_qq_playlist_pages_with_fetcher(
        first_page,
        QQ_PLAYLIST_PAGE_SIZE,
        QQ_PLAYLIST_MAX_TRACKS,
        move |song_begin, song_num| {
            let ck = ck_for_pages.clone();
            let eu = euin_for_pages.clone();
            async move {
                let mut p = json!({
                    "disstid": 0,
                    "dirid": 201,
                    "tag": false,
                    "song_begin": song_begin,
                    "song_num": song_num,
                    "userinfo": false,
                    "orderlist": true
                });
                if !eu.is_empty() {
                    p["enc_host_uin"] = Value::String(eu);
                }
                let page_payload = json!({
                    "pl": {
                        "module": "music.srfDissInfo.DissInfo",
                        "method": "CgiGetDiss",
                        "param": p
                    }
                });
                let page_json = match qq_musicu(page_payload.clone(), Some(&ck)).await {
                    Ok(v) => v,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        qq_musicu(page_payload, Some(&ck)).await?
                    }
                };
                Ok(parse_qq_playlist_page(&page_json))
            }
        },
    )
    .await;

    let count = tracks.len();
    Ok(QQDetail {
        id: "201".to_string(),
        kind: "qq-liked".to_string(),
        title: "我喜欢 (QQ音乐)".to_string(),
        subtitle: format!("QQ 音乐 · {count} 首喜爱歌曲"),
        description: "你的 QQ 音乐红心喜爱曲库".to_string(),
        artwork_url: art,
        tracks,
        total_track_count: total_hint.or(Some(count)),
        ..Default::default()
    })
}

/// Fetches personalized "Guess You Like" radar tracks (`music.radioProxy.MbTrackRadioSvr.get_radio_track`,
/// `id=99`) across `rounds` deduplicated batches, falling back to public radio `199` when unauthenticated.
pub async fn fetch_guess_radar_tracks(
    cookie: Option<&str>,
    rounds: usize,
) -> Result<Vec<AgentTrackInput>, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    if !auth.has_auth() {
        return fetch_legacy_radio_tracks("199", cookie).await;
    }

    let n_rounds = rounds.clamp(1, 5);
    let mut tracks = Vec::with_capacity(n_rounds * 5);
    let mut seen_mids: HashSet<String> = HashSet::new();
    let mut seen_numeric_ids: Vec<u64> = Vec::new();

    for _ in 0..n_rounds {
        let payload = json!({
            "guess": {
                "module": "music.radioProxy.MbTrackRadioSvr",
                "method": "get_radio_track",
                "param": {
                    "id": 99,
                    "num": 5,
                    "from": 0,
                    "scene": 0,
                    "song_ids": seen_numeric_ids
                }
            }
        });
        let Ok(json) = qq_musicu(payload, cookie).await else {
            break;
        };
        let code = json
            .pointer("/guess/code")
            .and_then(Value::as_i64)
            .unwrap_or(-1);
        if code != 0 {
            break;
        }
        let Some(arr) = json
            .pointer("/guess/data/tracks")
            .and_then(Value::as_array)
        else {
            break;
        };
        let mut added = 0usize;
        for v in arr {
            if let Some(num_id) = v.get("id").and_then(json_u64).filter(|&x| x > 0) {
                if !seen_numeric_ids.contains(&num_id) {
                    seen_numeric_ids.push(num_id);
                }
            }
            if let Some(tr) = parse_qq_song_modern(v, None) {
                if seen_mids.insert(tr.id.clone()) {
                    tracks.push(tr);
                    added += 1;
                }
            }
        }
        if added == 0 {
            break;
        }
    }

    if tracks.is_empty() {
        return fetch_legacy_radio_tracks("199", cookie).await;
    }
    Ok(tracks)
}

// ============================================================================
// Playlist & Favorite Write Helpers (Web `musicu.fcg` + Legacy CGI Dual-Path)
// ============================================================================

const QQ_LEGACY_ADD2SONGDIR_URL: &str =
    "https://c.y.qq.com/splcloud/fcgi-bin/fcg_music_add2songdir.fcg";
const QQ_LEGACY_DELBATCHSONG_URL: &str =
    "https://c.y.qq.com/qzone/fcg-bin/fcg_music_delbatchsong.fcg";

#[derive(Clone, Debug, Default)]
struct UserPlaylistDirCache {
    /// `(uin, tid) -> dir_id` for user-owned playlists (including Liked Songs `dir_id = 201`).
    tid_to_dir: HashMap<(String, u64), u64>,
    /// `(uin, dir_id) -> tid` for user-owned playlists.
    dir_to_tid: HashMap<(String, u64), u64>,
    /// `(uin, tid)` for read-only collected/favorited playlists created by other users.
    faved_tids: HashSet<(String, u64)>,
}

static QQ_USER_PLAYLIST_DIRS: Lazy<RwLock<UserPlaylistDirCache>> =
    Lazy::new(|| RwLock::new(UserPlaylistDirCache::default()));

/// Extracts `(dir_id, tid)` pairs for user-owned playlists and `tid`s for read-only collected
/// playlists from `GetPlaylistByUin`, `CgiGetPlaylistFavInfo`, and `fcg_get_profile_homepage.fcg`.
fn extract_user_playlist_dir_mappings(
    musicu_json: &Value,
    legacy_json: &Value,
) -> (Vec<(u64, u64)>, HashSet<u64>) {
    let mut owned: Vec<(u64, u64)> = Vec::new();
    let mut faved: HashSet<u64> = HashSet::new();

    if let Some(arr) = musicu_json
        .pointer("/created/data/v_playlist")
        .or_else(|| musicu_json.pointer("/created/data/list"))
        .and_then(Value::as_array)
    {
        for item in arr {
            let dir_id = item
                .get("dirId")
                .or_else(|| item.get("dirid"))
                .and_then(json_u64)
                .unwrap_or(0);
            let tid = item
                .get("tid")
                .or_else(|| item.get("dissid"))
                .and_then(json_u64)
                .unwrap_or(0);
            if dir_id > 0 && tid > 0 {
                owned.push((dir_id, tid));
            }
        }
    }

    if let Some(liked_tid) = legacy_json
        .pointer("/data/mymusic/0/id")
        .and_then(json_u64)
        .filter(|&id| id > 0)
    {
        owned.push((201, liked_tid));
    }

    if let Some(arr) = legacy_json
        .pointer("/data/mydiss/list")
        .and_then(Value::as_array)
    {
        for item in arr {
            let dir_id = item
                .get("dirid")
                .or_else(|| item.get("dirId"))
                .and_then(json_u64)
                .unwrap_or(0);
            let tid = item
                .get("dissid")
                .or_else(|| item.get("tid"))
                .and_then(json_u64)
                .unwrap_or(0);
            if dir_id > 0 && tid > 0 {
                owned.push((dir_id, tid));
            }
        }
    }

    if let Some(arr) = musicu_json
        .pointer("/faved/data/v_list")
        .or_else(|| musicu_json.pointer("/faved/data/list"))
        .and_then(Value::as_array)
    {
        for item in arr {
            if let Some(tid) = item
                .get("tid")
                .or_else(|| item.get("dissid"))
                .or_else(|| item.get("id"))
                .and_then(json_u64)
                .filter(|&id| id > 0)
            {
                faved.insert(tid);
            }
        }
    }

    (owned, faved)
}

fn record_user_playlist_dir_mappings(uin: &str, musicu_json: &Value, legacy_json: &Value) {
    let clean_uin = uin.trim();
    if clean_uin.is_empty() {
        return;
    }
    let (owned, faved) = extract_user_playlist_dir_mappings(musicu_json, legacy_json);
    if owned.is_empty() && faved.is_empty() {
        return;
    }
    if let Ok(mut guard) = QQ_USER_PLAYLIST_DIRS.write() {
        let uin_owned = clean_uin.to_string();
        for (dir_id, tid) in owned {
            guard.tid_to_dir.insert((uin_owned.clone(), tid), dir_id);
            guard.dir_to_tid.insert((uin_owned.clone(), dir_id), tid);
            guard.faved_tids.remove(&(uin_owned.clone(), tid));
        }
        for tid in faved {
            if !guard.tid_to_dir.contains_key(&(uin_owned.clone(), tid)) {
                guard.faved_tids.insert((uin_owned.clone(), tid));
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct QQWriteSongRef {
    song_id: u64,
    song_mid: String,
    song_type: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum QQWriteOutcome {
    Success,
    AlreadyExists,
    AuthExpired {
        code: i64,
        msg: String,
    },
    Rejected {
        code: i64,
        data_code: i64,
        subcode: i64,
        msg: String,
    },
}

#[inline]
fn normalize_qq_write_song_type(read_type: i64) -> i64 {
    match read_type {
        0 | 1 | 13 => 0,
        5 | 111 | 112 | 113 => read_type,
        _ => 1,
    }
}

/// Extracts the outermost balanced `{ ... }` JSON object from raw JSON, JSONP (`callback({...})`),
/// or legacy HTML `<script>frameElement.callback({...});</script>` responses.
fn extract_json_object_from_jsonp(raw: &str) -> Option<&str> {
    let bytes = raw.as_bytes();
    let start = bytes.iter().position(|&b| b == b'{')?;
    let mut depth: i32 = 0;
    let mut in_str = false;
    let mut escaped = false;
    for (idx, &b) in bytes[start..].iter().enumerate() {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return raw.get(start..start + idx + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn is_qq_auth_expired_code_or_msg(code: i64, subcode: i64, msg: &str) -> bool {
    if matches!(
        code,
        1000 | 1001 | 2000 | 4000 | -1000 | 104003 | 100001
    ) || matches!(subcode, 1000 | 1001 | 2000 | 4000 | -1000)
    {
        return true;
    }
    let low = msg.to_ascii_lowercase();
    low.contains("login")
        || low.contains("cookie")
        || low.contains("not auth")
        || low.contains("unauth")
        || low.contains("expired")
        || msg.contains("未登录")
        || msg.contains("重新登录")
        || msg.contains("登录态")
        || msg.contains("登录已过期")
        || msg.contains("请先登录")
}

fn is_qq_duplicate_track_code_or_msg(code: i64, data_code: i64, subcode: i64, msg: &str) -> bool {
    if matches!(code, 80092 | 200105)
        || matches!(data_code, 80092 | 200105)
        || matches!(subcode, 80092 | 200105)
    {
        return true;
    }
    let low = msg.to_ascii_lowercase();
    low.contains("already exist")
        || low.contains("duplicate")
        || msg.contains("已存在")
        || msg.contains("已经存在")
        || msg.contains("已添加")
        || msg.contains("重复添加")
}

fn build_qq_playlist_write_musicu_payload(
    dir_id: u64,
    tid: u64,
    refs: &[QQWriteSongRef],
    add: bool,
) -> Value {
    let v_song_info: Vec<Value> = refs
        .iter()
        .filter(|r| r.song_id > 0)
        .map(|r| {
            let mut item = json!({
                "songId": r.song_id,
                "songType": normalize_qq_write_song_type(r.song_type)
            });
            if !r.song_mid.is_empty() {
                item["songMid"] = Value::String(r.song_mid.clone());
            }
            item
        })
        .collect();
    let method = if add { "AddSonglist" } else { "DelSonglist" };
    json!({
        "op": {
            "module": "music.musicasset.PlaylistDetailWrite",
            "method": method,
            "param": {
                "dirId": dir_id,
                "tid": tid,
                "bFmtUtf8": true,
                "v_songInfo": v_song_info
            }
        }
    })
}

fn parse_qq_playlist_write_musicu_response(res: &Value, add: bool) -> QQWriteOutcome {
    let top_code = res.get("code").and_then(Value::as_i64).unwrap_or(0);
    let op_node = res.get("op").unwrap_or(&Value::Null);
    let op_code = op_node
        .get("code")
        .and_then(Value::as_i64)
        .unwrap_or(if top_code != 0 { top_code } else { -1 });
    let subcode = op_node
        .get("subcode")
        .or_else(|| op_node.pointer("/data/subcode"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let data_code = op_node
        .pointer("/data/code")
        .or_else(|| op_node.pointer("/data/retCode"))
        .or_else(|| op_node.pointer("/data/ret"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let msg = op_node
        .pointer("/data/msg")
        .or_else(|| op_node.pointer("/data/errtip"))
        .or_else(|| op_node.pointer("/data/errMsg"))
        .or_else(|| op_node.get("msg"))
        .or_else(|| res.get("msg"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();

    if add && is_qq_duplicate_track_code_or_msg(op_code, data_code, subcode, &msg) {
        return QQWriteOutcome::AlreadyExists;
    }

    let failed_list_non_empty = op_node
        .pointer("/data/v_failedSongInfo")
        .or_else(|| op_node.pointer("/data/v_failSongInfo"))
        .and_then(Value::as_array)
        .is_some_and(|arr| !arr.is_empty());

    if top_code == 0 && op_code == 0 && data_code == 0 && !failed_list_non_empty {
        return QQWriteOutcome::Success;
    }

    let primary_code = if top_code != 0 {
        top_code
    } else if op_code != 0 {
        op_code
    } else {
        data_code
    };
    if is_qq_auth_expired_code_or_msg(primary_code, subcode, &msg)
        || is_qq_auth_expired_code_or_msg(data_code, subcode, &msg)
    {
        return QQWriteOutcome::AuthExpired {
            code: primary_code,
            msg,
        };
    }

    QQWriteOutcome::Rejected {
        code: if top_code != 0 { top_code } else { op_code },
        data_code,
        subcode,
        msg,
    }
}

fn build_qq_add2songdir_form(
    auth: &QQCookieAuth,
    dir_id: u64,
    refs: &[QQWriteSongRef],
    g_tk: u64,
    g_tk_new: u64,
) -> Option<Vec<(&'static str, String)>> {
    let mids: Vec<&str> = refs
        .iter()
        .map(|r| r.song_mid.trim())
        .filter(|m| !m.is_empty() && !m.bytes().all(|b| b.is_ascii_digit()))
        .collect();
    if mids.is_empty() {
        return None;
    }
    let typelist = vec!["13"; mids.len()].join(",");
    let midlist = mids.join(",");
    let uin = if !auth.uin.is_empty() && auth.uin.bytes().all(|b| b.is_ascii_digit()) {
        auth.uin.clone()
    } else {
        "0".to_string()
    };
    Some(vec![
        ("loginUin", uin.clone()),
        ("hostUin", "0".to_string()),
        ("format", "json".to_string()),
        ("inCharset", "utf8".to_string()),
        ("outCharset", "utf-8".to_string()),
        ("notice", "0".to_string()),
        ("platform", "yqq.post".to_string()),
        ("needNewCode", "0".to_string()),
        ("uin", uin),
        ("midlist", midlist),
        ("typelist", typelist),
        ("dirid", dir_id.to_string()),
        ("addtype", String::new()),
        ("formsender", "4".to_string()),
        ("source", "153".to_string()),
        ("r2", "0".to_string()),
        ("r3", "1".to_string()),
        ("utf8", "1".to_string()),
        ("g_tk", g_tk.to_string()),
        ("g_tk_new_20200303", g_tk_new.to_string()),
    ])
}

fn build_qq_delbatchsong_form(
    auth: &QQCookieAuth,
    dir_id: u64,
    refs: &[QQWriteSongRef],
    g_tk: u64,
    g_tk_new: u64,
) -> Option<Vec<(&'static str, String)>> {
    let ids: Vec<String> = refs
        .iter()
        .filter(|r| r.song_id > 0)
        .map(|r| r.song_id.to_string())
        .collect();
    if ids.is_empty() {
        return None;
    }
    let types = vec!["3"; ids.len()].join(",");
    let uin = if !auth.uin.is_empty() && auth.uin.bytes().all(|b| b.is_ascii_digit()) {
        auth.uin.clone()
    } else {
        "0".to_string()
    };
    Some(vec![
        ("loginUin", uin.clone()),
        ("hostUin", "0".to_string()),
        ("format", "json".to_string()),
        ("inCharset", "utf8".to_string()),
        ("outCharset", "utf-8".to_string()),
        ("notice", "0".to_string()),
        ("platform", "yqq.post".to_string()),
        ("needNewCode", "0".to_string()),
        ("uin", uin),
        ("dirid", dir_id.to_string()),
        ("ids", ids.join(",")),
        ("source", "103".to_string()),
        ("types", types),
        ("formsender", "4".to_string()),
        ("flag", "2".to_string()),
        ("from", "3".to_string()),
        ("utf8", "1".to_string()),
        ("g_tk", g_tk.to_string()),
        ("g_tk_new_20200303", g_tk_new.to_string()),
    ])
}

fn parse_qq_legacy_write_response(body: &str, add: bool) -> QQWriteOutcome {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return QQWriteOutcome::Rejected {
            code: -1,
            data_code: 0,
            subcode: 0,
            msg: "空响应体".to_string(),
        };
    }
    let parsed = serde_json::from_str::<Value>(trimmed).or_else(|_| {
        extract_json_object_from_jsonp(trimmed)
            .ok_or_else(|| "非 JSON/JSONP 响应".to_string())
            .and_then(|s| serde_json::from_str::<Value>(s).map_err(|e| e.to_string()))
    });
    let Ok(json) = parsed else {
        return QQWriteOutcome::Rejected {
            code: -1,
            data_code: 0,
            subcode: 0,
            msg: "无法解析 QQ 音乐旧接口响应".to_string(),
        };
    };

    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    let subcode = json.get("subcode").and_then(Value::as_i64).unwrap_or(0);
    let msg = json
        .get("msg")
        .or_else(|| json.get("message"))
        .or_else(|| json.get("tips"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();

    if code == 0 {
        return QQWriteOutcome::Success;
    }
    if add && (code == 2 || is_qq_duplicate_track_code_or_msg(code, 0, subcode, &msg)) {
        return QQWriteOutcome::AlreadyExists;
    }
    if is_qq_auth_expired_code_or_msg(code, subcode, &msg) {
        return QQWriteOutcome::AuthExpired { code, msg };
    }
    QQWriteOutcome::Rejected {
        code,
        data_code: 0,
        subcode,
        msg,
    }
}

fn format_qq_write_error(outcome: &QQWriteOutcome, add: bool) -> String {
    let action = if add {
        "添加歌曲到 QQ 音乐歌单"
    } else {
        "从 QQ 音乐歌单移除歌曲"
    };
    match outcome {
        QQWriteOutcome::Success | QQWriteOutcome::AlreadyExists => String::new(),
        QQWriteOutcome::AuthExpired { code, msg } => {
            if msg.is_empty() {
                format!("{action}失败：QQ 音乐登录态已过期或 Cookie 无效 (code={code})，请重新扫码登录或更新 Cookie")
            } else {
                format!("{action}失败：QQ 音乐登录态已过期或 Cookie 无效 (code={code}: {msg})，请重新扫码登录或更新 Cookie")
            }
        }
        QQWriteOutcome::Rejected {
            code,
            data_code,
            subcode,
            msg,
        } => {
            let mut detail = format!("code={code}");
            if *data_code != 0 {
                detail.push_str(&format!(", data_code={data_code}"));
            }
            if *subcode != 0 {
                detail.push_str(&format!(", subcode={subcode}"));
            }
            if !msg.is_empty() {
                format!("{action}失败 ({detail}): {msg}")
            } else if *code == 80105 || *data_code == 80105 {
                format!("{action}失败 ({detail})：服务端拒绝该写请求（可能需重新扫码登录或刷新 Cookie）")
            } else {
                format!("{action}失败 ({detail})")
            }
        }
    }
}

/// Resolves `(song_id, song_mid, song_type)` refs for a list of song mids or numeric song IDs
/// using Web-`comm` `get_song_detail_yqq` with `UniformRuleCtrl.CgiGetTrackInfo` fallback.
async fn resolve_song_write_refs(
    song_mids: &[String],
    auth: &QQCookieAuth,
) -> Result<Vec<QQWriteSongRef>, String> {
    let mut payload_map = serde_json::Map::new();
    let mut ordered: Vec<(usize, QQWriteSongRef)> = Vec::new();
    let mut mid_queries: Vec<(usize, String, String)> = Vec::new();
    let mut id_queries: Vec<(usize, String, u64)> = Vec::new();

    for (idx, raw) in song_mids.iter().enumerate() {
        let cleaned = strip_qq_id(raw);
        if cleaned.is_empty() {
            continue;
        }
        if cleaned.bytes().all(|b| b.is_ascii_digit()) {
            if let Some(id_num) = cleaned.parse::<u64>().ok().filter(|&n| n > 0) {
                let key = format!("id_{idx}");
                payload_map.insert(
                    key.clone(),
                    json!({
                        "module": "music.pf_song_detail_svr",
                        "method": "get_song_detail_yqq",
                        "param": {"song_id": id_num}
                    }),
                );
                id_queries.push((idx, key, id_num));
                continue;
            }
        }
        let key = format!("s_{idx}");
        payload_map.insert(
            key.clone(),
            json!({
                "module": "music.pf_song_detail_svr",
                "method": "get_song_detail_yqq",
                "param": {"song_mid": cleaned}
            }),
        );
        mid_queries.push((idx, key, cleaned));
    }

    let mut unresolved_mids: Vec<(usize, String)> = Vec::new();

    if !payload_map.is_empty() {
        let (_, new_gtk) = compute_qq_gtk_pair(auth);
        let res = qq_musicu_web_write(Value::Object(payload_map), auth, 24, new_gtk, new_gtk)
            .await
            .or_else(|_| Err(()))
            .ok();

        for (idx, key, id_num) in id_queries {
            let mut mid = String::new();
            let mut st = 0i64;
            if let Some(ti) = res
                .as_ref()
                .and_then(|r| r.pointer(&format!("/{key}/data/track_info")))
            {
                mid = ti
                    .get("mid")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                st = ti.get("type").and_then(Value::as_i64).unwrap_or(0);
            }
            ordered.push((
                idx,
                QQWriteSongRef {
                    song_id: id_num,
                    song_mid: mid,
                    song_type: normalize_qq_write_song_type(st),
                },
            ));
        }

        for (idx, key, orig_mid) in mid_queries {
            if let Some(ti) = res
                .as_ref()
                .and_then(|r| r.pointer(&format!("/{key}/data/track_info")))
            {
                if let Some(sid) = ti.get("id").and_then(json_u64).filter(|&n| n > 0) {
                    let st = ti.get("type").and_then(Value::as_i64).unwrap_or(0);
                    let canonical_mid = ti
                        .get("mid")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&orig_mid)
                        .to_string();
                    ordered.push((
                        idx,
                        QQWriteSongRef {
                            song_id: sid,
                            song_mid: canonical_mid,
                            song_type: normalize_qq_write_song_type(st),
                        },
                    ));
                    continue;
                }
            }
            unresolved_mids.push((idx, orig_mid));
        }
    }

    // Fallback resolution via `music.trackInfo.UniformRuleCtrl / CgiGetTrackInfo`
    if !unresolved_mids.is_empty() {
        let mids_only: Vec<String> = unresolved_mids.iter().map(|(_, m)| m.clone()).collect();
        let types_only: Vec<i64> = vec![0; mids_only.len()];
        let fallback_payload = json!({
            "tracks": {
                "module": "music.trackInfo.UniformRuleCtrl",
                "method": "CgiGetTrackInfo",
                "param": {
                    "types": types_only,
                    "mids": mids_only
                }
            }
        });
        let (_, new_gtk) = compute_qq_gtk_pair(auth);
        let mut resolved_map: HashMap<String, (u64, i64)> = HashMap::new();
        if let Ok(fb) =
            qq_musicu_web_write(fallback_payload, auth, 24, new_gtk, new_gtk).await
        {
            if let Some(arr) = fb.pointer("/tracks/data/tracks").and_then(Value::as_array) {
                for item in arr {
                    let mid = item
                        .get("mid")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    let sid = item.get("id").and_then(json_u64).unwrap_or(0);
                    let st = item.get("type").and_then(Value::as_i64).unwrap_or(0);
                    if !mid.is_empty() && sid > 0 {
                        resolved_map.insert(mid.to_string(), (sid, st));
                    }
                }
            }
        }
        for (idx, orig_mid) in unresolved_mids {
            let (sid, st) = resolved_map.get(&orig_mid).copied().unwrap_or((0, 0));
            ordered.push((
                idx,
                QQWriteSongRef {
                    song_id: sid,
                    song_mid: orig_mid,
                    song_type: normalize_qq_write_song_type(st),
                },
            ));
        }
    }

    ordered.sort_by_key(|(idx, _)| *idx);
    Ok(ordered.into_iter().map(|(_, r)| r).collect())
}

/// Resolves a writable `(dir_id, tid)` pair for `PlaylistDetailWrite` and legacy CGI endpoints.
/// When callers pass `dir_id = 0, tid = <playlist_tid>`, resolves the user's real `dirId` from
/// cache or live `GetPlaylistByUin` + `fcg_get_profile_homepage.fcg`, and rejects read-only
/// collected playlists cleanly.
async fn resolve_writable_playlist_target(
    dir_id: u64,
    tid: u64,
    auth: &QQCookieAuth,
) -> Result<(u64, u64), String> {
    // Normalize `dir_id == 0, tid == 201` (Liked Songs virtual id)
    if dir_id == 201 || (dir_id == 0 && tid == 201) {
        let cached_tid = if tid > 0 && tid != 201 {
            tid
        } else {
            QQ_USER_PLAYLIST_DIRS
                .read()
                .ok()
                .and_then(|g| g.dir_to_tid.get(&(auth.uin.clone(), 201)).copied())
                .unwrap_or(0)
        };
        return Ok((201, cached_tid));
    }

    if dir_id > 0 {
        let resolved_tid = if tid > 0 {
            tid
        } else {
            QQ_USER_PLAYLIST_DIRS
                .read()
                .ok()
                .and_then(|g| g.dir_to_tid.get(&(auth.uin.clone(), dir_id)).copied())
                .unwrap_or(0)
        };
        return Ok((dir_id, resolved_tid));
    }

    if tid == 0 {
        return Err("无效的 QQ 音乐目标歌单 ID（dirId 与 tid 均为 0）".to_string());
    }

    // 1. Check in-memory user playlist mapping cache first
    if let Ok(guard) = QQ_USER_PLAYLIST_DIRS.read() {
        if let Some(&cached_dir) = guard.tid_to_dir.get(&(auth.uin.clone(), tid)) {
            return Ok((cached_dir, tid));
        }
        if guard.faved_tids.contains(&(auth.uin.clone(), tid)) {
            return Err("该歌单是他人创建的收藏歌单（只读），无法直接添加或移除歌曲".to_string());
        }
    }

    // 2. Cache miss -> live-fetch user's created + favorited playlists to resolve `tid -> dirId`
    let fav_uin = if !auth.encrypt_uin.is_empty() {
        auth.encrypt_uin.clone()
    } else {
        auth.uin.clone()
    };
    let musicu_payload = json!({
        "created": {
            "module": "music.musicasset.PlaylistBaseRead",
            "method": "GetPlaylistByUin",
            "param": {"uin": auth.uin}
        },
        "faved": {
            "module": "music.musicasset.PlaylistFavRead",
            "method": "CgiGetPlaylistFavInfo",
            "param": {"uin": fav_uin, "offset": 0, "size": 100}
        }
    });
    let (_, new_gtk) = compute_qq_gtk_pair(auth);
    let musicu_fut = qq_musicu_web_write(musicu_payload, auth, 24, new_gtk, new_gtk);

    let numeric_uin = !auth.uin.is_empty() && auth.uin.bytes().all(|b| b.is_ascii_digit());
    let legacy_fut = async {
        if !numeric_uin {
            return Err("non-numeric uin".to_string());
        }
        let legacy_url = format!(
            "https://c.y.qq.com/rsc/fcgi-bin/fcg_get_profile_homepage.fcg?cid=205360838&userid={}&reqfrom=1&format=json",
            auth.uin
        );
        let mut req = QQ_HTTP.get(&legacy_url).header("Referer", QQ_REFERER);
        if !auth.normalized_cookie.is_empty()
            && !auth.normalized_cookie.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            req = req.header("Cookie", auth.normalized_cookie.as_str());
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        resp.json::<Value>().await.map_err(|e| e.to_string())
    };

    let (musicu_res, legacy_res) = tokio::join!(musicu_fut, legacy_fut);
    let musicu_json = musicu_res.unwrap_or(Value::Null);
    let legacy_json = legacy_res.unwrap_or(Value::Null);

    let created_code = musicu_json
        .pointer("/created/code")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let top_code = musicu_json.get("code").and_then(Value::as_i64).unwrap_or(0);
    let legacy_code = legacy_json.get("code").and_then(Value::as_i64).unwrap_or(0);

    record_user_playlist_dir_mappings(&auth.uin, &musicu_json, &legacy_json);

    if let Ok(guard) = QQ_USER_PLAYLIST_DIRS.read() {
        if let Some(&resolved_dir) = guard.tid_to_dir.get(&(auth.uin.clone(), tid)) {
            return Ok((resolved_dir, tid));
        }
        if guard.faved_tids.contains(&(auth.uin.clone(), tid)) {
            return Err("该歌单是他人创建的收藏歌单（只读），无法直接添加或移除歌曲".to_string());
        }
    }

    if is_qq_auth_expired_code_or_msg(top_code, 0, "")
        || is_qq_auth_expired_code_or_msg(created_code, 0, "")
        || is_qq_auth_expired_code_or_msg(legacy_code, 0, "")
    {
        return Err(
            "QQ 音乐登录态已过期或 Cookie 无效，请重新扫码登录或更新 Cookie 后重试".to_string(),
        );
    }

    Err(format!(
        "未能在当前 QQ 音乐账号的自建歌单中找到目标歌单 (tid={tid})：可能为他人创建的只读歌单、已删除或登录态失效"
    ))
}

async fn post_qq_legacy_playlist_write(
    auth: &QQCookieAuth,
    dir_id: u64,
    tid: u64,
    refs: &[QQWriteSongRef],
    add: bool,
    g_tk: u64,
    g_tk_new: u64,
) -> Result<QQWriteOutcome, String> {
    let (base_url, form) = if add {
        let Some(f) = build_qq_add2songdir_form(auth, dir_id, refs, g_tk, g_tk_new) else {
            return Err("缺少有效 songmid，无法使用旧接口添加歌曲".to_string());
        };
        (QQ_LEGACY_ADD2SONGDIR_URL, f)
    } else {
        let Some(f) = build_qq_delbatchsong_form(auth, dir_id, refs, g_tk, g_tk_new) else {
            return Err("缺少有效数字 songId，无法使用旧接口移除歌曲".to_string());
        };
        (QQ_LEGACY_DELBATCHSONG_URL, f)
    };

    let url = format!("{base_url}?g_tk={g_tk}&g_tk_new_20200303={g_tk_new}");
    let referer = if tid > 0 {
        format!("https://y.qq.com/n/yqq/playlist/{tid}.html")
    } else {
        QQ_REFERER.to_string()
    };
    let mut req = QQ_HTTP
        .post(&url)
        .header("Referer", referer)
        .header("Origin", QQ_ORIGIN)
        .header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8")
        .form(&form);
    if !auth.normalized_cookie.is_empty()
        && !auth.normalized_cookie.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        req = req.header("Cookie", auth.normalized_cookie.as_str());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("QQ 音乐旧歌单写接口请求失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("QQ 音乐旧歌单写接口 HTTP {}", resp.status().as_u16()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取 QQ 音乐旧歌单写接口响应失败: {e}"))?;
    Ok(parse_qq_legacy_write_response(&body, add))
}

/// Returns `true` when `raw` clearly belongs to another playback backend (`ne:`, `local:`, `bili:`,
/// `webdav:`, `subsonic:`, `spotify:`) rather than a QQ Music song MID or numeric ID.
pub fn is_qq_foreign_track_id(raw: &str) -> bool {
    let trimmed = raw.trim();
    if let Some((prefix, _)) = trimmed.split_once(':') {
        let p = prefix.to_ascii_lowercase();
        matches!(
            p.as_str(),
            "ne" | "netease" | "local" | "bili" | "bilibili" | "webdav" | "subsonic" | "spotify" | "am"
        )
    } else {
        false
    }
}

/// Adds or removes tracks in a user's QQ Music playlist using dual-path authenticated write:
/// 1. Rejects foreign non-QQ track IDs cleanly and resolves real `(dirId, tid)` when callers pass
///    `dir_id = 0, tid = <playlist_id>` (also detecting read-only collected playlists cleanly).
/// 2. Primary: Web `musicu.fcg` (`music.musicasset.PlaylistDetailWrite` `AddSonglist`/`DelSonglist`)
///    with proper `yqq` Web `comm`, `g_tk` / `g_tk_new_20200303`, and WeChat/QQ `tmeLoginType`.
/// 3. Fallback: Alternate Web `comm` + `p_skey`-derived `g_tk` when distinct, then legacy
///    `fcg_music_add2songdir.fcg` / `fcg_music_delbatchsong.fcg` with JSON/JSONP parsing.
/// For "Liked Songs", pass `dir_id = 201, tid = 0` (or call `like_or_unlike_song`).
pub async fn add_or_remove_playlist_tracks(
    dir_id: u64,
    tid: u64,
    song_mids: &[String],
    add: bool,
    cookie: &str,
) -> Result<bool, String> {
    let auth = parse_qq_cookie_auth(cookie);
    if !auth.has_auth() {
        return Err("修改 QQ 音乐歌单需要登录账号（请在设置扫码登录或粘贴含 qm_keyst/qqmusic_key 的完整 Cookie）".to_string());
    }
    if song_mids.is_empty() {
        return Ok(false);
    }
    let filtered_mids: Vec<String> = song_mids
        .iter()
        .filter(|m| !is_qq_foreign_track_id(m))
        .cloned()
        .collect();
    if filtered_mids.is_empty() {
        return Err("当前曲目非 QQ 音乐曲源，无法直接写入 QQ 音乐歌单".to_string());
    }

    let (resolved_dir_id, resolved_tid) =
        resolve_writable_playlist_target(dir_id, tid, &auth).await?;
    let refs = resolve_song_write_refs(&filtered_mids, &auth).await?;
    if refs.is_empty() {
        return Err("未能解析有效的 QQ 音乐歌曲 ID".to_string());
    }

    let (legacy_gtk, new_gtk) = compute_qq_gtk_pair(&auth);
    let has_numeric_ids = refs.iter().any(|r| r.song_id > 0);
    let mut last_outcome: Option<QQWriteOutcome> = None;

    // Stage 1: Modern `musicu.fcg` (`PlaylistDetailWrite`) with clean Web `comm` (`ct=24`)
    if has_numeric_ids {
        let payload =
            build_qq_playlist_write_musicu_payload(resolved_dir_id, resolved_tid, &refs, add);
        match qq_musicu_web_write(payload.clone(), &auth, 24, new_gtk, new_gtk).await {
            Ok(res) => {
                let outcome = parse_qq_playlist_write_musicu_response(&res, add);
                match outcome {
                    QQWriteOutcome::Success | QQWriteOutcome::AlreadyExists => return Ok(true),
                    other => {
                        crate::logger::warn(
                            "qq_api",
                            &format!(
                                "PlaylistDetailWrite primary failed (dirId={resolved_dir_id}, tid={resolved_tid}, add={add}): {other:?}"
                            ),
                        );
                        last_outcome = Some(other);
                    }
                }
            }
            Err(e) => {
                crate::logger::warn("qq_api", &format!("PlaylistDetailWrite primary transport err: {e}"));
            }
        }

        // Stage 2: If `p_skey`-derived `legacy_gtk` differs from `new_gtk`, retry Web `ct=20` with `legacy_gtk`
        if legacy_gtk != new_gtk {
            if let Ok(res) =
                qq_musicu_web_write(payload, &auth, 20, legacy_gtk, new_gtk).await
            {
                let outcome = parse_qq_playlist_write_musicu_response(&res, add);
                match outcome {
                    QQWriteOutcome::Success | QQWriteOutcome::AlreadyExists => return Ok(true),
                    other => {
                        last_outcome = Some(other);
                    }
                }
            }
        }
    }

    // Stage 3: Legacy `c.y.qq.com` form-POST fallback (`fcg_music_add2songdir.fcg` / `fcg_music_delbatchsong.fcg`)
    match post_qq_legacy_playlist_write(
        &auth,
        resolved_dir_id,
        resolved_tid,
        &refs,
        add,
        legacy_gtk,
        new_gtk,
    )
    .await
    {
        Ok(QQWriteOutcome::Success | QQWriteOutcome::AlreadyExists) => return Ok(true),
        Ok(legacy_outcome) => {
            crate::logger::warn(
                "qq_api",
                &format!(
                    "Legacy QQ playlist write fallback failed (dirId={resolved_dir_id}, add={add}): {legacy_outcome:?}"
                ),
            );
            // Prefer explicit AuthExpired over generic Rejection, otherwise surface most specific error
            let best = match (&last_outcome, &legacy_outcome) {
                (Some(QQWriteOutcome::AuthExpired { .. }), _) => last_outcome.unwrap(),
                (_, QQWriteOutcome::AuthExpired { .. }) => legacy_outcome,
                (Some(primary), _) if matches!(primary, QQWriteOutcome::Rejected { code, .. } if *code != -1) => {
                    last_outcome.unwrap()
                }
                _ => legacy_outcome,
            };
            return Err(format_qq_write_error(&best, add));
        }
        Err(legacy_err) => {
            if let Some(outcome) = last_outcome {
                return Err(format_qq_write_error(&outcome, add));
            }
            return Err(legacy_err);
        }
    }
}

/// Hearts or unhearts a QQ Music song (`dir_id = 201`).
pub async fn like_or_unlike_song(
    raw_song_mid: &str,
    like: bool,
    cookie: &str,
) -> Result<bool, String> {
    add_or_remove_playlist_tracks(201, 0, &[raw_song_mid.to_string()], like, cookie).await
}

/// Collects (favorites) or uncollects a QQ Music playlist (`music.musicasset.PlaylistFavWrite`).
pub async fn fav_or_unfav_playlist(
    playlist_id: u64,
    fav: bool,
    cookie: &str,
) -> Result<bool, String> {
    let auth = parse_qq_cookie_auth(cookie);
    if !auth.has_auth() {
        return Err("收藏 QQ 音乐歌单需要登录账号（请在设置扫码登录或粘贴含 qm_keyst/qqmusic_key 的完整 Cookie）".to_string());
    }
    let uin_field = if !auth.encrypt_uin.is_empty() {
        auth.encrypt_uin.clone()
    } else {
        auth.uin.clone()
    };
    let method = if fav {
        "FavPlaylist"
    } else {
        "CancelFavPlaylist"
    };
    let payload = json!({
        "op": {
            "module": "music.musicasset.PlaylistFavWrite",
            "method": method,
            "param": {
                "uin": uin_field,
                "v_playlistId": [playlist_id]
            }
        }
    });
    let (legacy_gtk, new_gtk) = compute_qq_gtk_pair(&auth);
    let res = qq_musicu_web_write(payload, &auth, 24, legacy_gtk, new_gtk).await?;
    let top_code = res.get("code").and_then(Value::as_i64).unwrap_or(0);
    let code = res
        .pointer("/op/code")
        .and_then(Value::as_i64)
        .unwrap_or(if top_code != 0 { top_code } else { -1 });
    let data_code = res
        .pointer("/op/data/code")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let msg = res
        .pointer("/op/data/msg")
        .or_else(|| res.pointer("/op/msg"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let failed_empty = res
        .pointer("/op/data/v_failedPlaylistId")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    if top_code == 0 && code == 0 && data_code == 0 && failed_empty {
        Ok(true)
    } else if is_qq_auth_expired_code_or_msg(code, 0, msg)
        || is_qq_auth_expired_code_or_msg(top_code, 0, msg)
    {
        Err(format!(
            "QQ 音乐收藏歌单失败：登录态已过期或 Cookie 无效 (code={code})，请重新扫码登录或更新 Cookie"
        ))
    } else if !msg.is_empty() {
        Err(format!(
            "QQ 音乐收藏歌单操作失败 (code={code}, data_code={data_code}): {msg}"
        ))
    } else {
        Err(format!(
            "QQ 音乐收藏歌单操作失败 (code={code}, data_code={data_code})"
        ))
    }
}

// ============================================================================
// Rich 1-RTT Batched Home / Browse / Popular Artists / Radio
// ============================================================================

fn parse_hot_singers_array(arr: &[Value], limit: usize) -> Vec<QQCard> {
    let mut out = Vec::with_capacity(arr.len().min(limit));
    for item in arr.iter().take(limit) {
        let Some(mid) = item
            .get("singer_mid")
            .or_else(|| item.get("singerMid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = strip_html_em_tags(
            item.get("singer_name")
                .or_else(|| item.get("singerName"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let other = item
            .get("other_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&title))
            .unwrap_or("QQ 音乐人气艺人")
            .to_string();
        let art = qq_artist_avatar(
            mid,
            item.get("singer_pic")
                .or_else(|| item.get("singerPic"))
                .and_then(Value::as_str),
        );
        out.push(QQCard {
            id: mid.to_string(),
            kind: "qq-artist".to_string(),
            title,
            subtitle: other,
            description: String::new(),
            artwork_url: art,
            badge: Some("艺人".to_string()),
            ..Default::default()
        });
    }
    out
}

/// Fetches popular QQ Music artists (`music.musichallSinger.SingerList.GetSingerListIndex`).
/// `area`: `-100` all, `200` Mainland, `2` HK/TW, `5` Western, `4` Japan, `3` Korea.
pub async fn fetch_popular_artists(
    cookie: Option<&str>,
    area: i32,
    limit: usize,
) -> Result<Vec<QQCard>, String> {
    let payload = json!({
        "singers": {
            "module": "music.musichallSinger.SingerList",
            "method": "GetSingerListIndex",
            "param": {
                "area": area,
                "sex": -100,
                "genre": -100,
                "index": -100,
                "sin": 0,
                "cur_page": 1
            }
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let arr = json
        .pointer("/singers/data/singerlist")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    Ok(parse_hot_singers_array(arr, limit.clamp(1, 80)))
}

fn track_to_platform_card(tr: &AgentTrackInput, badge: &str) -> PlatformCard {
    PlatformCard {
        id: tr.id.clone(),
        kind: "qq-song".to_string(),
        title: tr.name.clone(),
        subtitle: tr.artist_name.clone(),
        description: tr.album_name.clone(),
        artwork_url: tr.artwork_url.clone(),
        badge: (!badge.is_empty()).then(|| badge.to_string()),
        track_input: Some(tr.clone()),
        play_count: None,
        item_count: None,
        motion_video_url: None,
        motion_tall_video_url: None,
    }
}

pub async fn fetch_home_and_browse(cookie: Option<&str>) -> Result<QQHomeBundle, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    let caller = if !auth.uin.is_empty() {
        auth.uin.clone()
    } else {
        "0".to_string()
    };

    let mut payload = json!({
        "rec_square": {
            "module": "music.playlist.PlaylistSquare",
            "method": "GetRecommendFeed",
            "param": {"From": 0, "Size": 16}
        },
        "ai_pl": {
            "module": "music.playlist.AiPlCategory",
            "method": "get_ai_category_content",
            "param": {
                "caller": caller,
                "category_id": 9527,
                "size": 12,
                "page": 0,
                "use_page": 1
            }
        },
        "hot_pl": {
            "module": "playlist.HotRecommendServer",
            "method": "get_new_hot_recommend",
            "param": {"cmd": 0, "page": 0, "size": 16}
        },
        "new_songs": {
            "module": "newsong.NewSongServer",
            "method": "get_new_song_info",
            "param": {"type": 5}
        },
        "toplist_all": {
            "module": "musicToplist.ToplistInfoServer",
            "method": "GetAll",
            "param": {}
        },
        "hot_songs": {
            "module": "musicToplist.ToplistInfoServer",
            "method": "GetDetail",
            "param": {"topId": 26, "offset": 0, "num": 20}
        },
        "new_albums": {
            "module": "newalbum.NewAlbumServer",
            "method": "get_new_album_info",
            "param": {"area": 1, "sin": 0, "num": 16}
        },
        "hot_singers": {
            "module": "music.musichallSinger.SingerList",
            "method": "GetSingerListIndex",
            "param": {
                "area": -100,
                "sex": -100,
                "genre": -100,
                "index": -100,
                "sin": 0,
                "cur_page": 1
            }
        }
    });

    if auth.has_auth() {
        if let Some(obj) = payload.as_object_mut() {
            let mut daily_param = json!({
                "disstid": 0,
                "dirid": 202,
                "tag": true,
                "song_begin": 0,
                "song_num": 30,
                "userinfo": true,
                "orderlist": true
            });
            if !auth.encrypt_uin.is_empty() {
                daily_param["enc_host_uin"] = Value::String(auth.encrypt_uin.clone());
            }
            obj.insert(
                "daily_30".to_string(),
                json!({
                    "module": "music.srfDissInfo.DissInfo",
                    "method": "CgiGetDiss",
                    "param": daily_param
                }),
            );
            obj.insert(
                "guess_radar".to_string(),
                json!({
                    "module": "music.radioProxy.MbTrackRadioSvr",
                    "method": "get_radio_track",
                    "param": {"id": 99, "num": 5, "from": 0, "scene": 0, "song_ids": []}
                }),
            );
            obj.insert(
                "recent_play".to_string(),
                json!({
                    "module": "music.musicasset.PlayRecentlyRead",
                    "method": "GetPlayRecentlyInfo",
                    "param": {}
                }),
            );
        }
    }

    let json = qq_musicu(payload, cookie).await?;
    let mut home_sections = Vec::new();
    let mut browse_sections = Vec::new();
    let mut playlists = Vec::new();
    let mut albums = Vec::new();
    let mut songs = Vec::new();

    // Parse personalized preview blocks (only populated when logged in)
    let daily_tracks: Vec<AgentTrackInput> = json
        .pointer("/daily_30/data/songlist")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();
    let daily_cover = daily_tracks
        .first()
        .and_then(|t| t.artwork_url.clone())
        .or_else(|| {
            json.pointer("/daily_30/data/dirinfo/picurl")
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty())
        });

    let radar_tracks: Vec<AgentTrackInput> = json
        .pointer("/guess_radar/data/tracks")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();
    let radar_cover = radar_tracks.first().and_then(|t| t.artwork_url.clone());

    let recent_tracks = parse_qq_recent_plays_response(&json, 20);

    // 1. Recommended Playlists (`rec_square`)
    let mut rec_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/rec_square/data/List")
        .and_then(Value::as_array)
    {
        for entry in arr.iter().take(16) {
            let Some(basic) = entry.pointer("/Playlist/basic") else {
                continue;
            };
            let Some(id) = basic.get("tid").and_then(json_string_id) else {
                continue;
            };
            let title = strip_html_em_tags(
                basic.get("title").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let nick = basic
                .pointer("/creator/nick")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("QQ 音乐达人");
            let play_cnt = basic.get("play_cnt").and_then(json_u64).filter(|&n| n > 0);
            let sub = match play_cnt {
                Some(cnt) => format!("{nick} · {}次播放", format_compact_count(cnt)),
                None => format!("by {nick}"),
            };
            let art = upgrade_https(
                basic
                    .pointer("/cover/default_url")
                    .or_else(|| basic.pointer("/cover/medium_url"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            let card = QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: strip_html_em_tags(
                    basic.get("desc").and_then(Value::as_str).unwrap_or_default(),
                ),
                artwork_url: (!art.is_empty()).then_some(art),
                badge: Some("精选歌单".to_string()),
                play_count: play_cnt,
                item_count: basic
                    .get("song_cnt")
                    .and_then(json_u64)
                    .and_then(|n| u32::try_from(n).ok()),
                ..Default::default()
            };
            playlists.push(card.clone());
            rec_cards.push(card.into_platform_card());
        }
    }

    // 2. AI Personalized Playlists (`ai_pl`, category_id=9527)
    let mut ai_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/ai_pl/data/content/v_item")
        .and_then(Value::as_array)
    {
        for entry in arr.iter().take(12) {
            let Some(basic) = entry.get("basic") else {
                continue;
            };
            let Some(id) = basic.get("tid").and_then(json_string_id) else {
                continue;
            };
            let title = strip_html_em_tags(
                basic.get("title").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let play_cnt = basic.get("play_cnt").and_then(json_u64).filter(|&n| n > 0);
            let song_cnt = basic.get("song_cnt").and_then(json_u64).filter(|&n| n > 0);
            let sub = match (play_cnt, song_cnt) {
                (Some(p), Some(s)) => format!("AI 精选 · {}次播放 · {s} 首", format_compact_count(p)),
                (Some(p), None) => format!("AI 精选 · {}次播放", format_compact_count(p)),
                (None, Some(s)) => format!("AI 精选 · {s} 首"),
                (None, None) => "AI 智能推荐歌单".to_string(),
            };
            let art = upgrade_https(
                basic
                    .pointer("/cover/default_url")
                    .or_else(|| basic.pointer("/cover/big_url"))
                    .or_else(|| basic.pointer("/cover/medium_url"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            let card = QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: strip_html_em_tags(
                    basic.get("desc").and_then(Value::as_str).unwrap_or_default(),
                ),
                artwork_url: (!art.is_empty()).then_some(art),
                badge: Some("AI 歌单".to_string()),
                play_count: play_cnt,
                item_count: song_cnt.and_then(|n| u32::try_from(n).ok()),
                ..Default::default()
            };
            if playlists.len() < 24 {
                playlists.push(card.clone());
            }
            ai_cards.push(card.into_platform_card());
        }
    }

    // 3. New Songs Express (`newsong.NewSongServer.get_new_song_info`, type=5)
    let mut new_song_tracks = Vec::new();
    let mut new_song_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/new_songs/data/songlist")
        .and_then(Value::as_array)
    {
        for v in arr.iter().take(20) {
            if let Some(tr) = parse_qq_song_modern(v, None) {
                new_song_cards.push(track_to_platform_card(&tr, "新歌"));
                new_song_tracks.push(tr);
            }
        }
    }

    // 4. Hot Songs (`topId=26`)
    let mut hot_song_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/hot_songs/data/songInfoList")
        .and_then(Value::as_array)
    {
        for v in arr.iter().take(20) {
            if let Some(tr) = parse_qq_song_modern(v, None) {
                hot_song_cards.push(track_to_platform_card(&tr, "热歌"));
                songs.push(tr);
            }
        }
    }

    // 5. Toplists across ALL groups (`toplist_all`)
    let mut featured_charts = Vec::new();
    let mut all_charts = Vec::new();
    let mut seen_top_ids: HashSet<i64> = HashSet::new();
    if let Some(groups) = json
        .pointer("/toplist_all/data/group")
        .and_then(Value::as_array)
    {
        for (gi, g) in groups.iter().enumerate() {
            let group_name = g
                .get("groupName")
                .and_then(Value::as_str)
                .unwrap_or("巅峰榜");
            let Some(list) = g.get("toplist").and_then(Value::as_array) else {
                continue;
            };
            for item in list {
                let Some(tid) = item.get("topId").and_then(Value::as_i64) else {
                    continue;
                };
                if !seen_top_ids.insert(tid) {
                    continue;
                }
                let title = strip_html_em_tags(
                    item.get("title").and_then(Value::as_str).unwrap_or_default(),
                );
                if title.is_empty() {
                    continue;
                }
                let tips = item
                    .get("updateTips")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        item.get("period")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or(group_name);
                let listen_num = item.get("listenNum").and_then(json_u64).filter(|&n| n > 0);
                let sub = match listen_num {
                    Some(cnt) => format!("{tips} · {}次播放", format_compact_count(cnt)),
                    None => tips.to_string(),
                };
                let art = upgrade_https(
                    item.get("frontPicUrl")
                        .or_else(|| item.get("headPicUrl"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                let card = PlatformCard {
                    id: tid.to_string(),
                    kind: "qq-toplist".to_string(),
                    title,
                    subtitle: sub,
                    description: strip_html_em_tags(
                        item.get("intro").and_then(Value::as_str).unwrap_or_default(),
                    ),
                    artwork_url: (!art.is_empty()).then_some(art),
                    badge: Some(group_name.to_string()),
                    track_input: None,
                    play_count: listen_num,
                    item_count: item
                        .get("totalNum")
                        .and_then(json_u64)
                        .and_then(|n| u32::try_from(n).ok()),
                    motion_video_url: None,
                    motion_tall_video_url: None,
                };
                if gi == 0 || featured_charts.len() < 16 {
                    featured_charts.push(card.clone());
                }
                all_charts.push(card);
            }
        }
    }

    // 6. New Albums (`new_albums`)
    let mut new_alb_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/new_albums/data/albums")
        .and_then(Value::as_array)
    {
        for item in arr.iter().take(16) {
            let Some(mid) = item
                .get("mid")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let title = strip_html_em_tags(
                item.get("name").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let artist = item
                .get("singers")
                .and_then(Value::as_array)
                .map(|s| {
                    s.iter()
                        .filter_map(|x| x.get("name").and_then(Value::as_str))
                        .map(strip_html_em_tags)
                        .filter(|nm| !nm.is_empty())
                        .collect::<Vec<_>>()
                        .join(" / ")
                })
                .unwrap_or_default();
            let art = qq_album_cover(mid);
            let card = QQCard {
                id: mid.to_string(),
                kind: "qq-album".to_string(),
                title,
                subtitle: artist,
                description: String::new(),
                artwork_url: art,
                badge: Some("新碟".to_string()),
                ..Default::default()
            };
            albums.push(card.clone());
            new_alb_cards.push(card.into_platform_card());
        }
    }

    // 7. Hot Community Playlists (`hot_pl`)
    let mut hot_pl_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/hot_pl/data/grids")
        .and_then(Value::as_array)
    {
        for item in arr.iter().take(16) {
            let Some(id) = item.get("id").and_then(json_string_id) else {
                continue;
            };
            let title = strip_html_em_tags(
                item.get("title").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let sub = item
                .pointer("/creator/nick")
                .or_else(|| item.get("rcmdcontent"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("热门推荐")
                .to_string();
            let art = upgrade_https(
                item.get("cover")
                    .or_else(|| item.get("picurl"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            hot_pl_cards.push(PlatformCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: String::new(),
                artwork_url: (!art.is_empty()).then_some(art),
                badge: Some("广场".to_string()),
                track_input: None,
                play_count: item.get("listeners").and_then(json_u64),
                item_count: None,
                motion_video_url: None,
                motion_tall_video_url: None,
            });
        }
    }

    // 8. Popular Artists (`hot_singers`)
    let artists = json
        .pointer("/hot_singers/data/singerlist")
        .and_then(Value::as_array)
        .map(|arr| parse_hot_singers_array(arr, 18))
        .unwrap_or_default();
    let artist_cards: Vec<PlatformCard> = artists
        .iter()
        .cloned()
        .map(QQCard::into_platform_card)
        .collect();

    // ---- Assemble Unified Home Sections ----
    // Quick Actions: Daily 30 / Guess You Like Radar / Liked or Hot Chart / Recent or New Songs
    let fallback_art_1 = songs.first().and_then(|t| t.artwork_url.clone());
    let fallback_art_2 = new_song_tracks.first().and_then(|t| t.artwork_url.clone());
    let quick_items = vec![
        PlatformCard {
            id: "202".to_string(),
            kind: "qq-daily".to_string(),
            title: "每日 30 首".to_string(),
            subtitle: if !daily_tracks.is_empty() {
                format!("今日已定制 {} 首", daily_tracks.len())
            } else if auth.has_auth() {
                "每日按口味为你定制".to_string()
            } else {
                "登录后解锁每日 30 首".to_string()
            },
            description: String::new(),
            artwork_url: daily_cover.or_else(|| fallback_art_1.clone()),
            badge: Some("日推".to_string()),
            ..Default::default()
        },
        PlatformCard {
            id: "99".to_string(),
            kind: "qq-radar".to_string(),
            title: "猜你喜欢 · 无限电台".to_string(),
            subtitle: if let Some(first) = radar_tracks.first() {
                format!("{} · {}", first.name, first.artist_name)
            } else {
                "按你的口味持续发现好歌".to_string()
            },
            description: String::new(),
            artwork_url: radar_cover.or_else(|| fallback_art_2.clone()),
            badge: Some("雷达".to_string()),
            ..Default::default()
        },
        if auth.has_auth() {
            PlatformCard {
                id: "201".to_string(),
                kind: "qq-liked".to_string(),
                title: "我喜欢".to_string(),
                subtitle: "红心喜爱曲库".to_string(),
                description: String::new(),
                artwork_url: fallback_art_1.clone(),
                badge: Some("曲库".to_string()),
                ..Default::default()
            }
        } else {
            PlatformCard {
                id: "26".to_string(),
                kind: "qq-toplist".to_string(),
                title: "巅峰热歌榜".to_string(),
                subtitle: "全站热度实时更新".to_string(),
                description: String::new(),
                artwork_url: fallback_art_1.clone(),
                badge: Some("热歌".to_string()),
                ..Default::default()
            }
        },
        if auth.has_auth() {
            PlatformCard {
                id: "recent".to_string(),
                kind: "qq-recent".to_string(),
                title: "最近播放".to_string(),
                subtitle: if !recent_tracks.is_empty() {
                    format!("云端最近 {} 首", recent_tracks.len())
                } else {
                    "查看云端与本机听歌记录".to_string()
                },
                description: String::new(),
                artwork_url: recent_tracks
                    .first()
                    .and_then(|e| e.track.artwork_url.clone())
                    .or_else(|| fallback_art_2.clone()),
                badge: Some("历史".to_string()),
                ..Default::default()
            }
        } else {
            PlatformCard {
                id: "27".to_string(),
                kind: "qq-toplist".to_string(),
                title: "巅峰新歌榜".to_string(),
                subtitle: "每日速递最新发行".to_string(),
                description: String::new(),
                artwork_url: fallback_art_2.clone(),
                badge: Some("新歌".to_string()),
                ..Default::default()
            }
        },
    ];
    home_sections.push(HomeSection {
        id: "qq-quick-start".to_string(),
        title: "快速开始".to_string(),
        subtitle: "每日 30 首 · 猜你喜欢 · 个人曲库".to_string(),
        layout: HomeSectionLayout::QuickActionGrid,
        items: quick_items,
        tracks: Vec::new(),
        more: ShelfMoreTarget::OpenRoute(LibraryTabKind::ForYou),
    });

    if !recent_tracks.is_empty() {
        let rec_tr: Vec<AgentTrackInput> = recent_tracks
            .iter()
            .take(12)
            .map(|e| e.track.clone())
            .collect();
        let rec_items: Vec<PlatformCard> = rec_tr
            .iter()
            .map(|t| track_to_platform_card(t, "最近"))
            .collect();
        home_sections.push(HomeSection {
            id: "qq-recent-plays".to_string(),
            title: "最近听过".to_string(),
            subtitle: "来自 QQ 音乐云端播放记录".to_string(),
            layout: HomeSectionLayout::TrackGrid,
            items: rec_items,
            tracks: rec_tr,
            more: ShelfMoreTarget::OpenRoute(LibraryTabKind::RecentHistory),
        });
    }

    if !rec_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-rec-playlists".to_string(),
            title: "QQ 音乐 · 为你推荐歌单".to_string(),
            subtitle: "广场高赞精选歌单".to_string(),
            layout: HomeSectionLayout::HomeTopPicks,
            items: rec_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !ai_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-ai-playlists".to_string(),
            title: "AI 歌单".to_string(),
            subtitle: "顺着你的口味智能精选".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: ai_cards.clone(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !new_song_tracks.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-new-songs".to_string(),
            title: "新歌速递".to_string(),
            subtitle: "QQ 音乐最新发行单曲".to_string(),
            layout: HomeSectionLayout::TrackGrid,
            items: new_song_cards.clone(),
            tracks: new_song_tracks.clone(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !featured_charts.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-toplists".to_string(),
            title: "QQ 音乐巅峰榜".to_string(),
            subtitle: "飙升榜 · 热歌榜 · 新歌榜 · 流行指数 · 全球榜".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: featured_charts,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !songs.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-hot-songs".to_string(),
            title: "热歌榜精选单曲".to_string(),
            subtitle: "点击直接解码播放整份榜单".to_string(),
            layout: HomeSectionLayout::RankedTracks,
            items: hot_song_cards,
            tracks: songs.clone(),
            more: ShelfMoreTarget::OpenContainer {
                kind: "qq-toplist".to_string(),
                id: "26".to_string(),
                title: "热歌榜".to_string(),
            },
        });
    }

    if !new_alb_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-new-albums".to_string(),
            title: "新碟首发".to_string(),
            subtitle: "QQ 音乐最新发行专辑".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: new_alb_cards.clone(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !artist_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-popular-artists".to_string(),
            title: "热门歌手".to_string(),
            subtitle: "华语与全球人气艺人".to_string(),
            layout: HomeSectionLayout::CircularArtists,
            items: artist_cards.clone(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::OpenRoute(LibraryTabKind::Artists),
        });
    }

    // ---- Assemble Unified Browse Sections ----
    if !new_alb_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-new-albums".to_string(),
            title: "新碟首发".to_string(),
            subtitle: "QQ 音乐最新发行专辑".to_string(),
            layout: HomeSectionLayout::NewFeatureHero,
            items: new_alb_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !ai_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-ai-playlists".to_string(),
            title: "AI 精选歌单".to_string(),
            subtitle: "官方算法与情绪场景歌单".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: ai_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !hot_pl_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-hot-playlists".to_string(),
            title: "热门分类歌单".to_string(),
            subtitle: "官方编辑与达人精选".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: hot_pl_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !new_song_tracks.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-new-songs".to_string(),
            title: "新歌速递".to_string(),
            subtitle: "QQ 音乐实时新歌发行".to_string(),
            layout: HomeSectionLayout::TrackGrid,
            items: new_song_cards,
            tracks: new_song_tracks,
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !all_charts.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-all-toplists".to_string(),
            title: "全站排行榜单".to_string(),
            subtitle: "巅峰榜 · 地区榜 · 特色榜 · 全球榜".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: all_charts,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !artist_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-artists".to_string(),
            title: "华语与全球热门歌手".to_string(),
            subtitle: "点击查看歌手热门作品与专辑分类".to_string(),
            layout: HomeSectionLayout::CircularArtists,
            items: artist_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::OpenRoute(LibraryTabKind::Artists),
        });
    }

    // Populate backwards-compatible EditorialShelf projections from HomeSection
    let home_shelves: Vec<EditorialShelf> = home_sections
        .iter()
        .map(HomeSection::to_editorial_shelf)
        .collect();
    let browse_shelves: Vec<EditorialShelf> = browse_sections
        .iter()
        .map(HomeSection::to_editorial_shelf)
        .collect();

    Ok(QQHomeBundle {
        shelves: home_shelves,
        browse_shelves,
        home_sections,
        browse_sections,
        playlists,
        albums,
        artists,
        songs,
        recent_tracks,
    })
}

/// Fetches unified `HomePageData` directly for `arch-ui`.
pub async fn fetch_home_page_data(cookie: Option<&str>) -> Result<HomePageData, String> {
    fetch_home_and_browse(cookie)
        .await
        .map(QQHomeBundle::into_home_page_data)
}

pub async fn fetch_radio_shelves(
    cookie: Option<&str>,
) -> Result<(Vec<EditorialShelf>, Vec<QQCard>), String> {
    let payload = json!({
        "radio": {
            "module": "pf.radiosvr",
            "method": "GetRadiolist",
            "param": {"ct": "24"}
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let mut shelves = Vec::new();
    let mut cards = Vec::new();

    if let Some(groups) = json
        .pointer("/radio/data/radio_list")
        .and_then(Value::as_array)
    {
        for (gi, g) in groups.iter().take(4).enumerate() {
            let gtitle = g
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("QQ 音乐电台")
                .to_string();
            let mut items = Vec::new();
            if let Some(list) = g.get("list").and_then(Value::as_array) {
                for r in list.iter().take(12) {
                    let Some(rid) = r.get("id").and_then(Value::as_i64) else {
                        continue;
                    };
                    let title = r
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let sub = r
                        .get("listenDesc")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("QQ 音乐精选电台")
                        .to_string();
                    let art = upgrade_https(
                        r.get("pic_url").and_then(Value::as_str).unwrap_or_default(),
                    );
                    let rkind = if rid == 99 { "qq-radar" } else { "qq-radio" };
                    items.push(EditorialItem {
                        id: rid.to_string(),
                        kind: rkind.to_string(),
                        play_kind: rkind.to_string(),
                        title: title.clone(),
                        subtitle: sub.clone(),
                        badge: "电台".to_string(),
                        artwork_url: art.clone(),
                        motion_video_url: None,
                        motion_tall_video_url: None,
                        storefront: "qq".to_string(),
                    });
                    if cards.len() < 18 {
                        cards.push(QQCard {
                            id: rid.to_string(),
                            kind: rkind.to_string(),
                            title,
                            subtitle: sub,
                            description: String::new(),
                            artwork_url: (!art.is_empty()).then_some(art),
                            badge: Some("电台".to_string()),
                            ..Default::default()
                        });
                    }
                }
            }
            if !items.is_empty() {
                shelves.push(EditorialShelf {
                    title: format!("QQ 电台 · {gtitle}"),
                    subtitle: "点击立即加载电台曲目流并播放".to_string(),
                    kind: if gi == 0 {
                        EditorialShelfKind::RadioStationRow
                    } else {
                        EditorialShelfKind::SquareShelf
                    },
                    items,
                });
            }
        }
    }

    Ok((shelves, cards))
}

async fn fetch_legacy_radio_tracks(
    label_id: &str,
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let trimmed = label_id.trim();
    let lid = if trimmed == "99" { "199" } else { trimmed };
    let encoded_lid =
        percent_encoding::utf8_percent_encode(lid, percent_encoding::NON_ALPHANUMERIC).to_string();
    let url = format!(
        "https://c.y.qq.com/v8/fcg-bin/fcg_v8_radiosonglist.fcg?labelid={encoded_lid}&format=json"
    );
    let mut req = QQ_HTTP.get(&url).header("Referer", QQ_REFERER);
    if let Some(ck) = safe_qq_cookie_header(cookie) {
        req = req.header("Cookie", ck);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("拉取 QQ 电台曲目失败: {e}"))?;
    let json: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 QQ 电台曲目失败: {e}"))?;
    let mut tracks = Vec::new();
    if let Some(arr) = json.get("data").and_then(Value::as_array) {
        for v in arr {
            if let Some(tr) = parse_qq_song_modern(v, None) {
                tracks.push(tr);
            }
        }
    }
    if tracks.is_empty() {
        let det = fetch_toplist_detail("26", "热歌电台", cookie).await?;
        return Ok(det.tracks);
    }
    Ok(tracks)
}

pub async fn fetch_radio_tracks(
    label_id: &str,
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let trimmed = label_id.trim();
    if trimmed == "99" && cookie.map(parse_qq_cookie_auth).is_some_and(|a| a.has_auth()) {
        if let Ok(radar) = fetch_guess_radar_tracks(cookie, 3).await {
            if !radar.is_empty() {
                return Ok(radar);
            }
        }
    }
    fetch_legacy_radio_tracks(trimmed, cookie).await
}

// ============================================================================
// Search (Paginated + Mobile Fallback + `<em>` Stripping + Hotkeys + SmartBox)
// ============================================================================

fn parse_search_artists(arr: &[Value]) -> Vec<QQCard> {
    let mut artists = Vec::new();
    for v in arr {
        let Some(mid) = v
            .get("singerMID")
            .or_else(|| v.get("singerMid"))
            .or_else(|| v.get("singer_mid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = strip_html_em_tags(
            v.get("singerName")
                .or_else(|| v.get("singer_name"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let song_num = v
            .get("songNum")
            .or_else(|| v.get("song_num"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let sub = match song_num {
            Some(n) => format!("QQ 音乐艺人 · {n} 首作品"),
            None => "QQ 音乐艺人".to_string(),
        };
        let art = qq_artist_avatar(
            mid,
            v.get("singerPic")
                .or_else(|| v.get("singer_pic"))
                .and_then(Value::as_str),
        );
        artists.push(QQCard {
            id: mid.to_string(),
            kind: "qq-artist".to_string(),
            title,
            subtitle: sub,
            description: String::new(),
            artwork_url: art,
            badge: Some("艺人".to_string()),
            item_count: song_num.and_then(|n| u32::try_from(n).ok()),
            ..Default::default()
        });
    }
    artists
}

fn parse_search_albums(arr: &[Value]) -> Vec<QQCard> {
    let mut albums = Vec::new();
    for v in arr {
        let Some(mid) = v
            .get("albumMID")
            .or_else(|| v.get("albumMid"))
            .or_else(|| v.get("album_mid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = strip_html_em_tags(
            v.get("albumName")
                .or_else(|| v.get("album_name"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let artist = strip_html_em_tags(
            v.get("singerName")
                .or_else(|| v.get("singer_name"))
                .and_then(Value::as_str)
                .unwrap_or("QQ 音乐专辑"),
        );
        let pdate = v
            .get("publicTime")
            .or_else(|| v.get("publishDate"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let sub = match pdate {
            Some(d) => format!("{artist} · {d}"),
            None => artist,
        };
        let art = v
            .get("albumPic")
            .or_else(|| v.get("album_pic"))
            .and_then(Value::as_str)
            .and_then(|s| non_placeholder_qq_fallback(Some(s)))
            .or_else(|| qq_album_cover(mid));
        albums.push(QQCard {
            id: mid.to_string(),
            kind: "qq-album".to_string(),
            title,
            subtitle: sub,
            description: String::new(),
            artwork_url: art,
            badge: Some("专辑".to_string()),
            ..Default::default()
        });
    }
    albums
}

fn parse_search_playlists(arr: &[Value]) -> Vec<QQCard> {
    let mut playlists = Vec::new();
    for v in arr {
        let Some(id) = v
            .get("dissid")
            .or_else(|| v.get("tid"))
            .and_then(json_string_id)
        else {
            continue;
        };
        let title = strip_html_em_tags(
            v.get("dissname")
                .or_else(|| v.get("title"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let creator = strip_html_em_tags(
            v.pointer("/creator/name")
                .or_else(|| v.pointer("/creator/nick"))
                .and_then(Value::as_str)
                .unwrap_or("QQ 歌单"),
        );
        let song_cnt = v
            .get("song_count")
            .or_else(|| v.get("songnum"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let play_cnt = v.get("listennum").and_then(json_u64).filter(|&n| n > 0);
        let sub = match (song_cnt, play_cnt) {
            (Some(s), Some(p)) => format!("{creator} · {s} 首 · {}次播放", format_compact_count(p)),
            (Some(s), None) => format!("{creator} · {s} 首"),
            (None, Some(p)) => format!("{creator} · {}次播放", format_compact_count(p)),
            (None, None) => creator,
        };
        let art = v
            .get("imgurl")
            .or_else(|| v.get("picurl"))
            .and_then(Value::as_str)
            .map(upgrade_https)
            .filter(|s| !s.is_empty());
        playlists.push(QQCard {
            id,
            kind: "qq-playlist".to_string(),
            title,
            subtitle: sub,
            description: String::new(),
            artwork_url: art,
            badge: Some("歌单".to_string()),
            play_count: play_cnt,
            item_count: song_cnt.and_then(|n| u32::try_from(n).ok()),
            ..Default::default()
        });
    }
    playlists
}

/// Paginated multi-type catalog search (`DoSearchForQQMusicDesktop` with automatic fallback to
/// `DoSearchForQQMusicMobile`) returning `(artists, albums, playlists, songs)`.
pub async fn search_catalog_page(
    query: &str,
    page: usize,
    per_page: usize,
    cookie: Option<&str>,
) -> Result<(Vec<QQCard>, Vec<QQCard>, Vec<QQCard>, Vec<AgentTrackInput>), String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok((Vec::new(), Vec::new(), Vec::new(), Vec::new()));
    }
    let page_num = page.max(1);
    let song_num = per_page.clamp(10, 50);
    let card_num = (per_page / 2).clamp(8, 24);

    let payload = json!({
        "s_song": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 0, "num_per_page": song_num, "page_num": page_num, "grp": 1}
        },
        "s_art": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 1, "num_per_page": card_num, "page_num": page_num}
        },
        "s_alb": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 2, "num_per_page": card_num, "page_num": page_num, "grp": 1}
        },
        "s_pl": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 3, "num_per_page": card_num, "page_num": page_num}
        }
    });

    let json = qq_musicu(payload, cookie).await?;
    let mut songs: Vec<AgentTrackInput> = json
        .pointer("/s_song/data/body/song/list")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();

    let mut artists = json
        .pointer("/s_art/data/body/singer/list")
        .and_then(Value::as_array)
        .map(|a| parse_search_artists(a))
        .unwrap_or_default();

    let mut albums = json
        .pointer("/s_alb/data/body/album/list")
        .and_then(Value::as_array)
        .map(|a| parse_search_albums(a))
        .unwrap_or_default();

    let mut playlists = json
        .pointer("/s_pl/data/body/songlist/list")
        .and_then(Value::as_array)
        .map(|a| parse_search_playlists(a))
        .unwrap_or_default();

    // Fallback to `DoSearchForQQMusicMobile` if desktop search returned empty across all buckets
    if songs.is_empty() && artists.is_empty() && albums.is_empty() && playlists.is_empty() {
        let mob_payload = json!({
            "s_song": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 0, "num_per_page": song_num, "page_num": page_num, "grp": 1}
            },
            "s_art": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 1, "num_per_page": card_num, "page_num": page_num}
            },
            "s_alb": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 2, "num_per_page": card_num, "page_num": page_num, "grp": 1}
            },
            "s_pl": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 3, "num_per_page": card_num, "page_num": page_num}
            }
        });
        if let Ok(mj) = qq_musicu(mob_payload, cookie).await {
            songs = mj
                .pointer("/s_song/data/body/item_song")
                .or_else(|| mj.pointer("/s_song/data/body/song/list"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| parse_qq_song_modern(v, None))
                        .collect()
                })
                .unwrap_or_default();
            artists = mj
                .pointer("/s_art/data/body/singer")
                .or_else(|| mj.pointer("/s_art/data/body/singer/list"))
                .and_then(Value::as_array)
                .map(|a| parse_search_artists(a))
                .unwrap_or_default();
            albums = mj
                .pointer("/s_alb/data/body/item_album")
                .or_else(|| mj.pointer("/s_alb/data/body/album/list"))
                .and_then(Value::as_array)
                .map(|a| parse_search_albums(a))
                .unwrap_or_default();
            playlists = mj
                .pointer("/s_pl/data/body/item_songlist")
                .or_else(|| mj.pointer("/s_pl/data/body/songlist/list"))
                .and_then(Value::as_array)
                .map(|a| parse_search_playlists(a))
                .unwrap_or_default();
        }
    }

    Ok((artists, albums, playlists, songs))
}

pub async fn search_catalog(
    query: &str,
    cookie: Option<&str>,
) -> Result<(Vec<QQCard>, Vec<QQCard>, Vec<QQCard>, Vec<AgentTrackInput>), String> {
    search_catalog_page(query, 1, 24, cookie).await
}

/// Fetches trending QQ Music search keywords (`music.musicsearch.HotkeyService.GetHotkeyForQQMusicMobile`).
pub async fn fetch_search_hotkeys(cookie: Option<&str>) -> Result<Vec<QQSearchHotkey>, String> {
    let payload = json!({
        "hotkey": {
            "module": "music.musicsearch.HotkeyService",
            "method": "GetHotkeyForQQMusicMobile",
            "param": {"search_id": *QQ_SESSION_GUID}
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(arr) = json
        .pointer("/hotkey/data/vec_hotkey")
        .and_then(Value::as_array)
    {
        for item in arr.iter().take(20) {
            let query = strip_html_em_tags(
                item.get("query")
                    .or_else(|| item.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            if query.is_empty() || !seen.insert(query.clone()) {
                continue;
            }
            let title = strip_html_em_tags(
                item.get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&query),
            );
            let description = strip_html_em_tags(
                item.get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            let score = item.get("score").and_then(json_u64).unwrap_or(0);
            let artwork_url = item
                .get("cover_pic_url")
                .or_else(|| item.get("pic_url"))
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty());
            out.push(QQSearchHotkey {
                query,
                title,
                description,
                score,
                artwork_url,
            });
        }
    }
    Ok(out)
}

/// Fetches search autocomplete suggestions (`music.smartboxCgi.SmartBoxCgi.GetSmartBoxResult`
/// with fallback to `c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg`).
pub async fn fetch_search_suggest(
    query: &str,
    cookie: Option<&str>,
) -> Result<Vec<String>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let payload = json!({
        "sb": {
            "module": "music.smartboxCgi.SmartBoxCgi",
            "method": "GetSmartBoxResult",
            "param": {
                "search_id": *QQ_SESSION_GUID,
                "query": q,
                "num_per_page": 10,
                "page_idx": 1
            }
        }
    });
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if let Ok(json) = qq_musicu(payload, cookie).await {
        if let Some(arr) = json.pointer("/sb/data/items").and_then(Value::as_array) {
            for item in arr.iter().take(12) {
                let hint = strip_html_em_tags(
                    item.get("hint")
                        .or_else(|| item.get("hint_hilight"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                if !hint.is_empty() && seen.insert(hint.to_ascii_lowercase()) {
                    out.push(hint);
                }
            }
        }
    }

    if out.is_empty() {
        let encoded =
            percent_encoding::utf8_percent_encode(q, percent_encoding::NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg?key={encoded}&format=json"
        );
        if let Ok(resp) = QQ_HTTP.get(&url).header("Referer", QQ_REFERER).send().await {
            if let Ok(j) = resp.json::<Value>().await {
                for ptr in [
                    "/data/song/itemlist",
                    "/data/singer/itemlist",
                    "/data/album/itemlist",
                ] {
                    if let Some(arr) = j.pointer(ptr).and_then(Value::as_array) {
                        for item in arr.iter().take(4) {
                            let name = strip_html_em_tags(
                                item.get("name").and_then(Value::as_str).unwrap_or_default(),
                            );
                            if !name.is_empty() && seen.insert(name.to_ascii_lowercase()) {
                                out.push(name);
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(out)
}

// ============================================================================
// Playlist Pagination Engine (5,000 Tracks, Deduped & Loop-Guarded)
// ============================================================================

#[derive(Clone, Debug, Default)]
pub struct QqPlaylistPage {
    pub tracks: Vec<AgentTrackInput>,
    pub total_song_num: Option<usize>,
    pub raw_count: usize,
}

fn extract_positive_usize(v: &Value) -> Option<usize> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .or_else(|| {
            v.as_i64()
                .filter(|&n| n > 0)
                .and_then(|n| usize::try_from(n).ok())
        })
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<usize>().ok()))
        .filter(|&n| n > 0)
}

/// Parses one `uniform_get_Dissinfo` / `CgiGetDiss` JSON response page
/// (never stamping the playlist cover onto individual tracks).
pub fn parse_qq_playlist_page(json: &Value) -> QqPlaylistPage {
    let data = json.pointer("/pl/data").unwrap_or(json);
    let total_song_num = data
        .get("total_song_num")
        .and_then(extract_positive_usize)
        .or_else(|| {
            data.pointer("/dirinfo/songnum")
                .and_then(extract_positive_usize)
        })
        .or_else(|| data.get("songnum").and_then(extract_positive_usize));
    let songlist = data.get("songlist").and_then(Value::as_array);
    let raw_count = songlist.map(|a| a.len()).unwrap_or(0);
    let tracks = songlist
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();
    QqPlaylistPage {
        tracks,
        total_song_num,
        raw_count,
    }
}

fn qq_page_fingerprint(tracks: &[AgentTrackInput]) -> Option<(usize, String, String)> {
    let first = tracks.first()?;
    let last = tracks.last()?;
    Some((tracks.len(), first.id.clone(), last.id.clone()))
}

/// Decoupled QQ Music playlist pagination engine over `song_begin` offsets up to `max_tracks`
/// (5,000 in production), deduplicating by track ID and guarding against empty/repeated pages.
pub async fn paginate_qq_playlist_pages_with_fetcher<F, Fut>(
    first_page: QqPlaylistPage,
    page_size: usize,
    max_tracks: usize,
    fetcher: F,
) -> Vec<AgentTrackInput>
where
    F: Fn(usize, usize) -> Fut,
    Fut: std::future::Future<Output = Result<QqPlaylistPage, String>>,
{
    if max_tracks == 0 {
        return Vec::new();
    }
    let step_size = page_size.max(1);
    let mut total_hint = first_page.total_song_num.filter(|&n| n > 0);
    let initial_cap = total_hint
        .unwrap_or(first_page.tracks.len())
        .min(max_tracks);
    let mut out = Vec::with_capacity(initial_cap);
    let mut seen_ids: HashSet<String> = HashSet::with_capacity(initial_cap);
    let mut seen_page_fps: HashSet<(usize, String, String)> = HashSet::new();

    if let Some(fp) = qq_page_fingerprint(&first_page.tracks) {
        seen_page_fps.insert(fp);
    }
    let first_raw_len = first_page.raw_count.max(first_page.tracks.len());
    for tr in first_page.tracks {
        if out.len() >= max_tracks {
            break;
        }
        if seen_ids.insert(tr.id.clone()) {
            out.push(tr);
        }
    }

    if first_raw_len == 0 || out.len() >= max_tracks {
        return out;
    }

    let mut song_begin = first_raw_len;
    if total_hint.is_some_and(|t| song_begin >= t) {
        return out;
    }
    if total_hint.is_none() && first_raw_len < step_size {
        return out;
    }

    let max_extra_pages = max_tracks.saturating_add(16);
    let mut pages_fetched = 0usize;

    while out.len() < max_tracks && pages_fetched < max_extra_pages {
        if total_hint.is_some_and(|t| song_begin >= t) {
            break;
        }
        pages_fetched += 1;
        let page = match fetcher(song_begin, step_size).await {
            Ok(p) => p,
            Err(_) => break,
        };
        if total_hint.is_none() {
            if let Some(t) = page.total_song_num.filter(|&n| n > 0) {
                total_hint = Some(t);
            }
        }
        let raw_len = page.raw_count.max(page.tracks.len());
        if raw_len == 0 || page.tracks.is_empty() {
            break;
        }
        if let Some(fp) = qq_page_fingerprint(&page.tracks) {
            if !seen_page_fps.insert(fp) {
                break;
            }
        }
        let mut added = 0usize;
        for tr in page.tracks {
            if out.len() >= max_tracks {
                break;
            }
            if seen_ids.insert(tr.id.clone()) {
                out.push(tr);
                added += 1;
            }
        }
        if added == 0 {
            break;
        }
        song_begin = song_begin.saturating_add(raw_len);
        if total_hint.is_some_and(|t| song_begin >= t) {
            break;
        }
        if total_hint.is_none() && raw_len < step_size {
            break;
        }
    }

    out
}

fn parse_qq_toplist_page(resp: &Value) -> QqPlaylistPage {
    let total_song_num = resp
        .pointer("/top/data/data/totalNum")
        .and_then(extract_positive_usize);
    let arr = resp
        .pointer("/top/data/songInfoList")
        .and_then(Value::as_array);
    let raw_count = arr.map(|a| a.len()).unwrap_or(0);
    let tracks = arr
        .map(|a| a.iter().filter_map(|v| parse_qq_song_modern(v, None)).collect())
        .unwrap_or_default();
    QqPlaylistPage {
        tracks,
        total_song_num,
        raw_count,
    }
}

fn parse_qq_album_page(resp: &Value, fallback_art: Option<&str>) -> QqPlaylistPage {
    let total_song_num = resp
        .pointer("/songs/data/totalNum")
        .and_then(extract_positive_usize);
    let arr = resp
        .pointer("/songs/data/songList")
        .and_then(Value::as_array);
    let raw_count = arr.map(|a| a.len()).unwrap_or(0);
    let tracks = arr
        .map(|a| {
            a.iter()
                .filter_map(|v| {
                    let s = v.get("songInfo").unwrap_or(v);
                    parse_qq_song_modern(s, fallback_art)
                })
                .collect()
        })
        .unwrap_or_default();
    QqPlaylistPage {
        tracks,
        total_song_num,
        raw_count,
    }
}

/// Offset-based paginator for QQ toplist & album endpoints: always advances `offset += raw_len`
/// (never `added`), and stops only on `raw_len == 0`, `offset >= total`, repeated page
/// fingerprint, `out.len() >= max_tracks`, or `max_pages` reached (never on `added < page_size`).
async fn paginate_qq_offset_pages_with_fetcher<F, Fut>(
    first_page: QqPlaylistPage,
    max_tracks: usize,
    max_pages: usize,
    fetcher: F,
) -> Vec<AgentTrackInput>
where
    F: Fn(usize) -> Fut,
    Fut: std::future::Future<Output = Result<QqPlaylistPage, String>>,
{
    if max_tracks == 0 || max_pages == 0 {
        return Vec::new();
    }
    let mut total_hint = first_page.total_song_num.filter(|&n| n > 0);
    let mut out: Vec<AgentTrackInput> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_page_fps: HashSet<(usize, String, String)> = HashSet::new();

    if let Some(fp) = qq_page_fingerprint(&first_page.tracks) {
        seen_page_fps.insert(fp);
    }
    let first_raw_len = first_page.raw_count.max(first_page.tracks.len());
    for tr in first_page.tracks {
        if out.len() >= max_tracks {
            break;
        }
        if seen_ids.insert(tr.id.clone()) {
            out.push(tr);
        }
    }
    if first_raw_len == 0 || out.len() >= max_tracks {
        return out;
    }

    let mut offset = first_raw_len;
    if total_hint.is_some_and(|t| offset >= t) {
        return out;
    }

    let mut pages_fetched = 1usize;
    while out.len() < max_tracks && pages_fetched < max_pages {
        if total_hint.is_some_and(|t| offset >= t) {
            break;
        }
        pages_fetched += 1;
        let page = match fetcher(offset).await {
            Ok(p) => p,
            Err(_) => break,
        };
        if total_hint.is_none() {
            if let Some(t) = page.total_song_num.filter(|&n| n > 0) {
                total_hint = Some(t);
            }
        }
        let raw_len = page.raw_count.max(page.tracks.len());
        if raw_len == 0 {
            break;
        }
        if let Some(fp) = qq_page_fingerprint(&page.tracks) {
            if !seen_page_fps.insert(fp) {
                break;
            }
        }
        for tr in page.tracks {
            if out.len() >= max_tracks {
                break;
            }
            if seen_ids.insert(tr.id.clone()) {
                out.push(tr);
            }
        }
        offset = offset.saturating_add(raw_len);
        if total_hint.is_some_and(|t| offset >= t) {
            break;
        }
    }

    out
}

// ============================================================================
// Single Song Detail, Artist Discography Categorization & Container Details
// ============================================================================

/// Fetches full metadata for a single QQ Music song (`music.pf_song_detail_svr.get_song_detail_yqq`).
pub async fn fetch_song_detail(
    raw_song_mid: &str,
    cookie: Option<&str>,
) -> Result<QQSongMeta, String> {
    let mid = strip_qq_id(raw_song_mid);
    if mid.is_empty() {
        return Err("无效的 QQ 音乐歌曲 ID".to_string());
    }
    let param = if mid.bytes().all(|b| b.is_ascii_digit()) {
        json!({"song_id": mid.parse::<u64>().unwrap_or(0)})
    } else {
        json!({"song_mid": mid})
    };
    let payload = json!({
        "detail": {
            "module": "music.pf_song_detail_svr",
            "method": "get_song_detail_yqq",
            "param": param
        }
    });
    let web_comm = json!({"ct": 24, "cv": 0});
    let json = qq_musicu_with_comm(payload, cookie, Some(web_comm)).await?;
    let ti = json
        .pointer("/detail/data/track_info")
        .ok_or_else(|| "QQ 音乐歌曲详情响应为空".to_string())?;
    let track = parse_qq_song_modern(ti, None)
        .ok_or_else(|| "解析 QQ 音乐歌曲详情失败".to_string())?;

    let song_id = ti.get("id").and_then(json_u64).unwrap_or(0);
    let song_type = ti.get("type").and_then(Value::as_i64).unwrap_or(0);
    let media_mid = ti
        .pointer("/file/media_mid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| track.catalog_id.clone())
        .unwrap_or_else(|| strip_qq_id(&track.id));
    let album_mid = ti
        .pointer("/album/mid")
        .or_else(|| ti.pointer("/album/pmid"))
        .and_then(Value::as_str)
        .map(|s| s.split('_').next().unwrap_or(s).trim().to_string())
        .unwrap_or_default();
    let singer_mids = ti
        .get("singer")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| s.get("mid").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let is_vip = ti
        .pointer("/pay/pay_play")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        == 1;
    let has_master = ti
        .pointer("/file/size_new")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().take(2).any(|x| json_u64(x).unwrap_or(0) > 0));
    let has_hires =
        ti.pointer("/file/size_hires").and_then(json_u64).unwrap_or(0) > 0 || has_master;
    let has_flac = ti.pointer("/file/size_flac").and_then(json_u64).unwrap_or(0) > 0;
    let has_320 = ti
        .pointer("/file/size_320mp3")
        .and_then(json_u64)
        .unwrap_or(0)
        > 0;
    let has_128 = ti
        .pointer("/file/size_128mp3")
        .and_then(json_u64)
        .unwrap_or(0)
        > 0;

    let info = json.pointer("/detail/data/info").unwrap_or(&Value::Null);
    let extract_info_text = |key: &str| -> String {
        info.pointer(&format!("/{key}/content/0/value"))
            .and_then(Value::as_str)
            .map(strip_html_em_tags)
            .unwrap_or_default()
    };

    Ok(QQSongMeta {
        track,
        song_id,
        song_type,
        media_mid,
        album_mid,
        singer_mids,
        is_vip,
        has_hires,
        has_flac,
        has_320,
        has_128,
        publish_date: extract_info_text("pub_time"),
        genre: extract_info_text("genre"),
        company: extract_info_text("company"),
    })
}

/// Categorizes QQ artist albums into discography sections (`full-albums`, `singles-eps`,
/// `live-albums`, `compilations`) matching AM-Light's tabbed artist detail view.
pub fn categorize_qq_artist_releases(
    albums: &[(QQCard, String)],
) -> Vec<PlatformReleaseSection> {
    let mut full_albums = Vec::new();
    let mut singles_eps = Vec::new();
    let mut live_albums = Vec::new();
    let mut compilations = Vec::new();

    for (card, raw_type) in albums {
        let tl = raw_type.trim().to_ascii_lowercase();
        let tags = edition_tag_mask(&card.title);
        let pcard = card.clone().into_platform_card();

        if tl.contains("live")
            || raw_type.contains("现场")
            || raw_type.contains("演唱会")
            || (tags & (EDITION_TAG_LIVE | EDITION_TAG_CONCERT)) != 0
        {
            live_albums.push(pcard);
        } else if tl.contains("single")
            || tl.contains("ep")
            || raw_type.contains("单曲")
            || (tags & (EDITION_TAG_EP | EDITION_TAG_SINGLE)) != 0
        {
            singles_eps.push(pcard);
        } else if tl.contains("compilation")
            || tl.contains("ost")
            || tl.contains("soundtrack")
            || raw_type.contains("精选")
            || raw_type.contains("合辑")
            || raw_type.contains("原声")
            || (tags & (EDITION_TAG_OST | EDITION_TAG_SOUNDTRACK)) != 0
        {
            compilations.push(pcard);
        } else {
            full_albums.push(pcard);
        }
    }

    let mut sections = Vec::new();
    if !full_albums.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "full-albums".to_string(),
            title: "录音室专辑".to_string(),
            items: full_albums,
        });
    }
    if !singles_eps.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "singles-eps".to_string(),
            title: "单曲与 EP".to_string(),
            items: singles_eps,
        });
    }
    if !live_albums.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "live-albums".to_string(),
            title: "现场专辑".to_string(),
            items: live_albums,
        });
    }
    if !compilations.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "compilations".to_string(),
            title: "原声与合辑".to_string(),
            items: compilations,
        });
    }
    sections
}

fn parse_artist_album_entries(arr: &[Value], fallback_sub: &str) -> Vec<(QQCard, String)> {
    let mut out = Vec::new();
    for a in arr {
        let amid = a
            .get("albumMid")
            .or_else(|| a.get("album_mid"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if amid.is_empty() {
            continue;
        }
        let aname = strip_html_em_tags(
            a.get("albumName")
                .or_else(|| a.get("album_name"))
                .and_then(Value::as_str)
                .unwrap_or("未知专辑"),
        );
        let pdate = a
            .get("publishDate")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_sub);
        let alb_type = a
            .get("albumType")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let sub = if !alb_type.is_empty() && pdate != fallback_sub {
            format!("{pdate} · {alb_type}")
        } else {
            pdate.to_string()
        };
        let pmid = a.get("pmid").and_then(Value::as_str);
        let art = qq_album_cover(amid).or_else(|| pmid.and_then(qq_album_cover));
        out.push((
            QQCard {
                id: amid.to_string(),
                kind: "qq-album".to_string(),
                title: aname,
                subtitle: sub,
                description: String::new(),
                artwork_url: art,
                badge: (!alb_type.is_empty()).then(|| alb_type.clone()),
                ..Default::default()
            },
            alb_type,
        ));
    }
    out
}

async fn fetch_toplist_detail(
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<QQDetail, String> {
    // Supports `"26"` or `"26@2026_12"` for historical period lookup
    let (raw_top_id, period_opt) = match id.split_once('@') {
        Some((tid_s, per)) => (tid_s.trim(), Some(per.trim()).filter(|s| !s.is_empty())),
        None => (id.trim(), None),
    };
    let top_id = raw_top_id.parse::<i64>().unwrap_or(26);
    let page_size = 100usize;
    let build_param = |offset: usize| {
        let mut p = json!({
            "topId": top_id,
            "offset": offset,
            "num": page_size
        });
        if let Some(per) = period_opt {
            p["period"] = Value::String(per.to_string());
        }
        json!({
            "top": {
                "module": "musicToplist.ToplistInfoServer",
                "method": "GetDetail",
                "param": p
            }
        })
    };

    let json = qq_musicu(build_param(0), cookie).await?;
    let meta = json.pointer("/top/data/data").unwrap_or(&Value::Null);
    let title = strip_html_em_tags(
        meta.get("title").and_then(Value::as_str).unwrap_or(title_hint),
    );
    let period = meta.get("period").and_then(Value::as_str).unwrap_or("");
    let update_tips = meta
        .get("updateTips")
        .or_else(|| meta.get("titleDetail"))
        .and_then(Value::as_str)
        .unwrap_or("QQ 音乐巅峰榜");
    let total_num = meta
        .get("totalNum")
        .and_then(extract_positive_usize)
        .unwrap_or(0);
    let listen_num = meta.get("listenNum").and_then(json_u64).filter(|&n| n > 0);
    let description = strip_html_em_tags(
        meta.get("intro").and_then(Value::as_str).unwrap_or_default(),
    );
    let artwork_url = meta
        .get("frontPicUrl")
        .or_else(|| meta.get("headPicUrl"))
        .and_then(Value::as_str)
        .map(upgrade_https)
        .filter(|s| !s.is_empty());

    let first_page = parse_qq_toplist_page(&json);
    let tracks = paginate_qq_offset_pages_with_fetcher(
        first_page,
        QQ_TOPLIST_MAX_TRACKS,
        16,
        |offset| {
            let payload = build_param(offset);
            async move {
                let next_j = qq_musicu(payload, cookie).await?;
                Ok(parse_qq_toplist_page(&next_j))
            }
        },
    )
    .await;

    let mut sub_parts = vec![update_tips.to_string()];
    if !period.is_empty() && !update_tips.contains(period) {
        sub_parts.push(period.to_string());
    }
    if let Some(cnt) = listen_num {
        sub_parts.push(format!("{}次播放", format_compact_count(cnt)));
    }
    sub_parts.push(format!("{} 首", tracks.len()));

    Ok(QQDetail {
        id: id.to_string(),
        kind: "qq-toplist".to_string(),
        title,
        subtitle: sub_parts.join(" · "),
        description,
        artwork_url,
        total_track_count: Some(total_num.max(tracks.len())),
        tracks,
        ..Default::default()
    })
}

async fn fetch_playlist_detail_by_id(
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<QQDetail, String> {
    // Paginate `uniform_get_Dissinfo` up to 5,000 tracks with automatic fallback to
    // `music.srfDissInfo.DissInfo.CgiGetDiss` if empty.
    let disstid = id.parse::<u64>().unwrap_or(0);
    let payload = json!({
        "pl": {
            "module": "music.srfDissInfo.aiDissInfo",
            "method": "uniform_get_Dissinfo",
            "param": {
                "disstid": disstid,
                "userinfo": 1,
                "tag": 1,
                "song_begin": 0,
                "song_num": QQ_PLAYLIST_PAGE_SIZE
            }
        }
    });
    let mut json = qq_musicu(payload, cookie).await?;
    let mut use_cgi_get_diss = false;
    let mut first_page = parse_qq_playlist_page(&json);

    if first_page.tracks.is_empty() && disstid > 0 {
        let fb_payload = json!({
            "pl": {
                "module": "music.srfDissInfo.DissInfo",
                "method": "CgiGetDiss",
                "param": {
                    "disstid": disstid,
                    "dirid": 0,
                    "tag": true,
                    "song_begin": 0,
                    "song_num": QQ_PLAYLIST_PAGE_SIZE,
                    "userinfo": true,
                    "orderlist": true
                }
            }
        });
        if let Ok(fb_json) = qq_musicu(fb_payload, cookie).await {
            let fb_page = parse_qq_playlist_page(&fb_json);
            if !fb_page.tracks.is_empty() {
                json = fb_json;
                first_page = fb_page;
                use_cgi_get_diss = true;
            }
        }
    }

    let dir = json.pointer("/pl/data/dirinfo").unwrap_or(&Value::Null);
    let title = decode_html_entities(
        dir.get("title")
            .and_then(Value::as_str)
            .unwrap_or(title_hint),
    );
    let creator = dir
        .pointer("/creator/nick")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("QQ 音乐歌单")
        .to_string();
    let description = strip_html_em_tags(
        dir.get("desc").and_then(Value::as_str).unwrap_or_default(),
    );
    let artwork_url = dir
        .get("picurl")
        .and_then(Value::as_str)
        .map(upgrade_https)
        .filter(|s| !s.is_empty());
    let visit_num = dir.get("visitnum").and_then(json_u64).filter(|&n| n > 0);
    let extra_tags: Vec<String> = dir
        .get("tag")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("name").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let total_hint = first_page.total_song_num;
    let cookie_owned = cookie.map(str::to_string);
    let tracks = paginate_qq_playlist_pages_with_fetcher(
        first_page,
        QQ_PLAYLIST_PAGE_SIZE,
        QQ_PLAYLIST_MAX_TRACKS,
        move |song_begin, song_num| {
            let ck = cookie_owned.clone();
            async move {
                let page_payload = if use_cgi_get_diss {
                    json!({
                        "pl": {
                            "module": "music.srfDissInfo.DissInfo",
                            "method": "CgiGetDiss",
                            "param": {
                                "disstid": disstid,
                                "dirid": 0,
                                "tag": false,
                                "song_begin": song_begin,
                                "song_num": song_num,
                                "userinfo": false,
                                "orderlist": true
                            }
                        }
                    })
                } else {
                    json!({
                        "pl": {
                            "module": "music.srfDissInfo.aiDissInfo",
                            "method": "uniform_get_Dissinfo",
                            "param": {
                                "disstid": disstid,
                                "userinfo": 0,
                                "tag": 0,
                                "song_begin": song_begin,
                                "song_num": song_num
                            }
                        }
                    })
                };
                let page_json = match qq_musicu(page_payload.clone(), ck.as_deref()).await {
                    Ok(v) => v,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        qq_musicu(page_payload, ck.as_deref()).await?
                    }
                };
                Ok(parse_qq_playlist_page(&page_json))
            }
        },
    )
    .await;

    let sub = match visit_num {
        Some(v) => format!(
            "{creator} · {} 首歌曲 · {}次播放",
            tracks.len(),
            format_compact_count(v)
        ),
        None => format!("{creator} · {} 首歌曲", tracks.len()),
    };

    Ok(QQDetail {
        id: id.to_string(),
        kind: "qq-playlist".to_string(),
        title,
        subtitle: sub,
        description,
        artwork_url,
        total_track_count: total_hint.or(Some(tracks.len())),
        tracks,
        creator_name: Some(creator),
        extra_tags,
        ..Default::default()
    })
}

pub async fn fetch_container_detail(
    kind: &str,
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<QQDetail, String> {
    if kind == "qq-daily" {
        return fetch_daily_30(cookie).await;
    }

    if kind == "qq-liked" {
        return match cookie.map(str::trim).filter(|s| !s.is_empty()) {
            Some(ck) => fetch_liked_songs(ck).await,
            None => Err("查看「我喜欢」需要登录 QQ 音乐账号（请在设置粘贴 Cookie）".to_string()),
        };
    }

    if kind == "qq-radar" {
        let tracks = fetch_guess_radar_tracks(cookie, 3).await?;
        let art = tracks.first().and_then(|t| t.artwork_url.clone());
        let cnt = tracks.len();
        return Ok(QQDetail {
            id: "99".to_string(),
            kind: "qq-radar".to_string(),
            title: if title_hint.is_empty() {
                "猜你喜欢 · 无限电台".to_string()
            } else {
                title_hint.to_string()
            },
            subtitle: format!("QQ 音乐个性雷达 · {cnt} 首推荐"),
            description: "根据你的听歌偏好持续为你发现相似曲目".to_string(),
            artwork_url: art,
            tracks,
            total_track_count: Some(cnt),
            ..Default::default()
        });
    }

    if kind == "qq-recent" {
        let hist = fetch_recent_plays(cookie, 100).await?;
        let tracks: Vec<AgentTrackInput> = hist
            .recent_tracks
            .into_iter()
            .map(|e| e.track)
            .collect();
        let art = tracks.first().and_then(|t| t.artwork_url.clone());
        let cnt = tracks.len();
        return Ok(QQDetail {
            id: "recent".to_string(),
            kind: "qq-recent".to_string(),
            title: "最近播放 (QQ音乐)".to_string(),
            subtitle: format!("QQ 音乐云端播放历史 · {cnt} 首"),
            description: hist.note.unwrap_or_default(),
            artwork_url: art,
            tracks,
            total_track_count: Some(cnt),
            ..Default::default()
        });
    }

    if kind == "qq-toplist" {
        return fetch_toplist_detail(id, title_hint, cookie).await;
    }

    if kind == "qq-album" {
        let alb_page_size = 100usize;
        let payload = json!({
            "info": {
                "module": "music.musichallAlbum.AlbumInfoServer",
                "method": "GetAlbumDetail",
                "param": {"albumMid": id}
            },
            "songs": {
                "module": "music.musichallAlbum.AlbumSongList",
                "method": "GetAlbumSongList",
                "param": {"albumMid": id, "begin": 0, "num": alb_page_size}
            }
        });
        let json = qq_musicu(payload, cookie).await?;
        let basic = json.pointer("/info/data/basicInfo").unwrap_or(&Value::Null);
        let title = strip_html_em_tags(
            basic
                .get("albumName")
                .and_then(Value::as_str)
                .unwrap_or(title_hint),
        );
        let singers_arr = json
            .pointer("/info/data/singer/singerList")
            .and_then(Value::as_array);
        let singer = singers_arr
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| s.get("name").and_then(Value::as_str))
                    .map(strip_html_em_tags)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "QQ 音乐专辑".to_string());
        let first_singer_mid = singers_arr
            .and_then(|arr| arr.first())
            .and_then(|s| s.get("mid").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let pub_date = basic
            .get("publishDate")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let company = json
            .pointer("/info/data/company/name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut sub_parts = vec![singer.clone()];
        if let Some(d) = pub_date {
            sub_parts.push(d.to_string());
        }
        if let Some(c) = company {
            sub_parts.push(c.to_string());
        }

        let mut extra_tags = Vec::new();
        for key in ["albumType", "language", "genre"] {
            if let Some(val) = basic
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !extra_tags.iter().any(|t| t == val) {
                    extra_tags.push(val.to_string());
                }
            }
        }

        let description = decode_html_entities(
            basic
                .get("desc")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let artwork_url = basic
            .get("pmid")
            .and_then(Value::as_str)
            .and_then(qq_album_cover)
            .or_else(|| qq_album_cover(id));

        let total_num = json
            .pointer("/songs/data/totalNum")
            .and_then(extract_positive_usize)
            .unwrap_or(0);

        let first_page = parse_qq_album_page(&json, artwork_url.as_deref());
        let alb_art = artwork_url.clone();
        let tracks = paginate_qq_offset_pages_with_fetcher(
            first_page,
            QQ_ALBUM_MAX_TRACKS,
            24,
            |begin| {
                let page_payload = json!({
                    "songs": {
                        "module": "music.musichallAlbum.AlbumSongList",
                        "method": "GetAlbumSongList",
                        "param": {"albumMid": id, "begin": begin, "num": alb_page_size}
                    }
                });
                let art_ref = alb_art.clone();
                async move {
                    let next_j = qq_musicu(page_payload, cookie).await?;
                    Ok(parse_qq_album_page(&next_j, art_ref.as_deref()))
                }
            },
        )
        .await;

        return Ok(QQDetail {
            id: id.to_string(),
            kind: kind.to_string(),
            title,
            subtitle: sub_parts.join(" · "),
            description,
            artwork_url,
            total_track_count: Some(total_num.max(tracks.len())),
            tracks,
            creator_name: Some(singer),
            creator_id: first_singer_mid,
            extra_tags,
            ..Default::default()
        });
    }

    if kind == "qq-artist" {
        // Single 1-RTT batch for header, bio, hot songs, latest songs, discography, and similar artists!
        let payload = json!({
            "header": {
                "module": "music.UnifiedHomepage.UnifiedHomepageSrv",
                "method": "GetHomepageHeader",
                "param": {"SingerMid": id}
            },
            "desc": {
                "module": "music.musichallSinger.SingerInfoInter",
                "method": "GetSingerDetail",
                "param": {
                    "singer_mids": [id],
                    "group_singer": 1,
                    "wiki_singer": 1,
                    "ex_singer": 1,
                    "pic": 1
                }
            },
            "songs": {
                "module": "musichall.song_list_server",
                "method": "GetSingerSongList",
                "param": {"singerMid": id, "begin": 0, "num": 50, "order": 1}
            },
            "new_songs": {
                "module": "musichall.song_list_server",
                "method": "GetSingerSongList",
                "param": {"singerMid": id, "begin": 0, "num": 20, "order": 2}
            },
            "albums": {
                "module": "music.musichallAlbum.AlbumListServer",
                "method": "GetAlbumList",
                "param": {"singerMid": id, "begin": 0, "num": 60, "order": 0}
            },
            "similar": {
                "module": "music.SimilarSingerSvr",
                "method": "GetSimilarSingerList",
                "param": {"singerMid": id, "number": 12}
            }
        });
        let json = qq_musicu(payload, cookie).await?;

        let hdr_base = json
            .pointer("/header/data/Info/BaseInfo")
            .unwrap_or(&Value::Null);
        let desc_node = json
            .pointer("/desc/data/singer_list/0")
            .unwrap_or(&Value::Null);
        let real_name = hdr_base
            .get("Name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                desc_node
                    .pointer("/basic_info/name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or(title_hint)
            .to_string();

        let artwork_url = qq_artist_avatar(
            id,
            hdr_base
                .get("Avatar")
                .and_then(Value::as_str)
                .or_else(|| hdr_base.get("BackgroundImage").and_then(Value::as_str)),
        );

        let description = decode_html_entities(
            desc_node
                .pointer("/ex_info/desc")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );

        let mut tracks: Vec<AgentTrackInput> = Vec::new();
        let mut seen_tracks: HashSet<String> = HashSet::new();
        if let Some(arr) = json
            .pointer("/songs/data/songList")
            .and_then(Value::as_array)
        {
            for v in arr {
                let s = v.get("songInfo").unwrap_or(v);
                if let Some(tr) = parse_qq_song_modern(s, None) {
                    if seen_tracks.insert(tr.id.clone()) {
                        tracks.push(tr);
                    }
                }
            }
        }
        // Append deduped newest tracks if hot list was short
        if tracks.len() < 30 {
            if let Some(arr) = json
                .pointer("/new_songs/data/songList")
                .and_then(Value::as_array)
            {
                for v in arr {
                    let s = v.get("songInfo").unwrap_or(v);
                    if let Some(tr) = parse_qq_song_modern(s, None) {
                        if seen_tracks.insert(tr.id.clone()) {
                            tracks.push(tr);
                        }
                    }
                }
            }
        }

        let mut album_entries = json
            .pointer("/albums/data/albumList")
            .and_then(Value::as_array)
            .map(|arr| parse_artist_album_entries(arr, &real_name))
            .unwrap_or_default();

        let total_albums = json
            .pointer("/albums/data/total")
            .and_then(extract_positive_usize)
            .unwrap_or(album_entries.len());

        // Fetch page 2 for prolific artists (up to 120 albums)
        if total_albums > album_entries.len() && album_entries.len() < QQ_ARTIST_MAX_ALBUMS {
            let page2_payload = json!({
                "albums": {
                    "module": "music.musichallAlbum.AlbumListServer",
                    "method": "GetAlbumList",
                    "param": {
                        "singerMid": id,
                        "begin": album_entries.len(),
                        "num": (QQ_ARTIST_MAX_ALBUMS - album_entries.len()).min(60),
                        "order": 0
                    }
                }
            });
            if let Ok(p2) = qq_musicu(page2_payload, cookie).await {
                if let Some(arr) = p2
                    .pointer("/albums/data/albumList")
                    .and_then(Value::as_array)
                {
                    let mut seen_alb: HashSet<String> =
                        album_entries.iter().map(|(c, _)| c.id.clone()).collect();
                    for entry in parse_artist_album_entries(arr, &real_name) {
                        if seen_alb.insert(entry.0.id.clone()) {
                            album_entries.push(entry);
                        }
                    }
                }
            }
        }

        let release_sections = categorize_qq_artist_releases(&album_entries);
        let related_albums: Vec<QQCard> = album_entries.into_iter().map(|(c, _)| c).collect();

        let mut similar_artists = Vec::new();
        if let Some(arr) = json
            .pointer("/similar/data/singerlist")
            .and_then(Value::as_array)
        {
            for item in arr.iter().take(12) {
                let Some(smid) = item
                    .get("singerMid")
                    .or_else(|| item.get("singer_mid"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let sname = strip_html_em_tags(
                    item.get("singerName")
                        .or_else(|| item.get("singer_name"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                if sname.is_empty() {
                    continue;
                }
                let art = qq_artist_avatar(
                    smid,
                    item.get("singerPic")
                        .or_else(|| item.get("singer_pic"))
                        .and_then(Value::as_str),
                );
                similar_artists.push(QQCard {
                    id: smid.to_string(),
                    kind: "qq-artist".to_string(),
                    title: sname,
                    subtitle: "相似艺人".to_string(),
                    description: String::new(),
                    artwork_url: art,
                    badge: Some("相似".to_string()),
                    ..Default::default()
                });
            }
        }

        let total_songs = json
            .pointer("/songs/data/totalNum")
            .and_then(extract_positive_usize)
            .unwrap_or(tracks.len());

        return Ok(QQDetail {
            id: id.to_string(),
            kind: kind.to_string(),
            title: real_name,
            subtitle: format!(
                "QQ 音乐 · {} 首作品 · {} 张专辑",
                total_songs,
                total_albums.max(related_albums.len())
            ),
            description,
            artwork_url,
            total_track_count: Some(total_songs),
            tracks,
            related_albums,
            release_sections,
            similar_artists,
            ..Default::default()
        });
    }

    // Default: qq-playlist (`disstid`)
    fetch_playlist_detail_by_id(id, title_hint, cookie).await
}

/// Fetches unified `PlatformDetail` directly for `arch-ui`.
pub async fn fetch_platform_detail(
    kind: &str,
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<PlatformDetail, String> {
    fetch_container_detail(kind, id, title_hint, cookie)
        .await
        .map(QQDetail::into_platform_detail)
}

pub async fn resolve_artist_by_name(name: &str, cookie: Option<&str>) -> Option<(String, String)> {
    let clean = name.trim();
    if clean.is_empty() {
        return None;
    }
    let mut queries = vec![clean.to_string()];
    let parsed = crate::backends::split_artist_names(clean, None);
    if let Some(first) = parsed.first() {
        if !first.eq_ignore_ascii_case(clean) {
            queries.push(first.clone());
        }
    }
    for term in queries {
        let payload = json!({
            "search": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicDesktop",
                "param": {
                    "query": term,
                    "page_num": 1,
                    "num_per_page": 10,
                    "search_type": 1
                }
            }
        });
        let Ok(json) = qq_musicu(payload, cookie).await else {
            continue;
        };
        let Some(arr) = json
            .pointer("/search/data/body/singer/list")
            .and_then(Value::as_array)
        else {
            continue;
        };
        if arr.is_empty() {
            continue;
        }
        let want_ed = crate::backends::normalize_edition_preserving_text(&term);
        let want = crate::backends::normalize_match_text(&term);
        fn singer_name_of(v: &Value) -> Option<String> {
            v.get("singerName")
                .or_else(|| v.get("singer_name"))
                .and_then(Value::as_str)
                .map(strip_html_em_tags)
                .filter(|s| !s.is_empty())
        }
        let best = arr
            .iter()
            .find(|v| {
                singer_name_of(v).is_some_and(|nm| {
                    !want_ed.is_empty()
                        && crate::backends::normalize_edition_preserving_text(&nm) == want_ed
                })
            })
            .or_else(|| {
                arr.iter().find(|v| {
                    singer_name_of(v).is_some_and(|nm| {
                        !want.is_empty() && crate::backends::normalize_match_text(&nm) == want
                    })
                })
            })
            .or_else(|| arr.first());
        let Some(best) = best else {
            continue;
        };
        let Some(mid) = best
            .get("singerMID")
            .or_else(|| best.get("singerMid"))
            .or_else(|| best.get("singer_mid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        let nm = singer_name_of(best).unwrap_or_else(|| term.clone());
        return Some((mid, nm));
    }
    None
}

pub async fn resolve_album_by_name(
    album_name: &str,
    artist_name: &str,
    cookie: Option<&str>,
) -> Option<(String, String)> {
    let alb = album_name.trim();
    if alb.is_empty() {
        return None;
    }
    let q = if artist_name.trim().is_empty() {
        alb.to_string()
    } else {
        format!("{alb} {}", artist_name.trim())
    };
    let payload = json!({
        "search": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {
                "query": q,
                "page_num": 1,
                "num_per_page": 6,
                "search_type": 2
            }
        }
    });
    let json = qq_musicu(payload, cookie).await.ok()?;
    let arr = json
        .pointer("/search/data/body/album/list")
        .and_then(Value::as_array)?;
    let want = crate::backends::normalize_match_text(alb);
    let best = arr
        .iter()
        .find(|v| {
            v.get("albumName")
                .and_then(Value::as_str)
                .map(strip_html_em_tags)
                .is_some_and(|nm| crate::backends::normalize_match_text(&nm) == want)
        })
        .or_else(|| arr.first())?;
    let mid = best
        .get("albumMID")
        .and_then(Value::as_str)?
        .trim()
        .to_string();
    if mid.is_empty() {
        return None;
    }
    let nm = best
        .get("albumName")
        .and_then(Value::as_str)
        .map(strip_html_em_tags)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| alb.to_string());
    Some((mid, nm))
}

/// Searches QQ Music songs and returns up to `limit` parsed `AgentTrackInput` candidates.
/// Distinguishes network/API failure (`Err`) from a clean empty result (`Ok(vec![])`) so callers
/// can avoid negative-caching transient failures and perform multi-candidate cover/lyrics scoring.
pub async fn search_song_candidates_for_match(
    query: &str,
    limit: usize,
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let num = limit.clamp(1, 20);
    let payload = json!({
        "search": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {
                "query": q,
                "page_num": 1,
                "num_per_page": num,
                "search_type": 0
            }
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let Some(arr) = json
        .pointer("/search/data/body/song/list")
        .and_then(Value::as_array)
    else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for node in arr {
        if let Some(tr) = parse_qq_song_modern(node, None) {
            out.push(tr);
        }
    }
    Ok(out)
}

pub async fn search_best_song_match(
    title: &str,
    artist: &str,
    duration_sec: f64,
    cookie: Option<&str>,
) -> Option<AgentTrackInput> {
    let clean_t = title.trim();
    if clean_t.is_empty() {
        return None;
    }
    let primary_artist = artist
        .split(&['/', ',', '&', '、', '，'][..])
        .next()
        .unwrap_or(artist)
        .trim();
    let q = if primary_artist.is_empty() {
        clean_t.to_string()
    } else {
        format!("{clean_t} {primary_artist}")
    };
    let candidates = search_song_candidates_for_match(&q, 8, cookie).await.ok()?;
    let mut best: Option<(f32, AgentTrackInput)> = None;
    for tr in candidates {
        let sc = crate::backends::match_track_score(
            clean_t,
            artist,
            duration_sec,
            &tr.name,
            &tr.artist_name,
            tr.duration_sec,
        );
        if sc >= 0.54 && best.as_ref().is_none_or(|(bs, _)| sc > *bs) {
            best = Some((sc, tr));
        }
    }
    best.map(|(_, tr)| tr)
}

// ============================================================================
// 1-RTT Batched Audio Stream Resolver (`UrlGetVkey` / `CgiGetVkey`)
// ============================================================================

#[inline]
fn is_encrypted_qq_filename(filename_or_purl: &str) -> bool {
    let lower = filename_or_purl.to_ascii_lowercase();
    lower.contains(".mflac")
        || lower.contains(".mgg")
        || lower.contains(".qmc")
        || lower.contains(".mmp4")
        || lower.starts_with("f0m0")
        || lower.starts_with("o6m0")
        || lower.starts_with("o8m0")
        || lower.starts_with("m5m0")
        || lower.starts_with("m8m0")
        || lower.contains("/f0m0")
        || lower.contains("/o6m0")
        || lower.contains("/o8m0")
        || lower.contains("/m5m0")
        || lower.contains("/m8m0")
}

#[inline]
fn codec_for_ext(ext: &str) -> &'static str {
    match ext {
        "flac" => "flac",
        "mp3" => "mp3",
        "m4a" | "mp4" | "aac" => "aac",
        "ogg" => "ogg",
        _ => "",
    }
}

fn is_allowed_qq_cdn_host(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h == "qq.com"
        || h.ends_with(".qq.com")
        || h == "gtimg.cn"
        || h.ends_with(".gtimg.cn")
}

/// Validates and upgrades an official QQ Music CDN URL to HTTPS.
/// Rejects non-HTTP/HTTPS schemes, userinfo, non-standard ports, raw IPv4/IPv6 (loopback/private),
/// and non-official third-party domains.
pub fn sanitize_qq_stream_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let mut parsed = url::Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host_domain = match parsed.host()? {
        url::Host::Domain(d) => d.trim_end_matches('.').to_ascii_lowercase(),
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => return None,
    };
    if !is_allowed_qq_cdn_host(&host_domain) {
        return None;
    }
    match (scheme, parsed.port()) {
        ("http", None | Some(80)) => {
            let _ = parsed.set_port(None);
            let _ = parsed.set_scheme("https");
        }
        ("https", None | Some(443)) => {
            if parsed.port() == Some(443) {
                let _ = parsed.set_port(None);
            }
        }
        _ => return None,
    }
    Some(parsed.to_string())
}

fn sanitize_qq_stream_base_url(raw: &str) -> Option<String> {
    let sanitized = sanitize_qq_stream_url(raw)?;
    let mut parsed = url::Url::parse(&sanitized).ok()?;
    parsed.set_query(None);
    parsed.set_fragment(None);
    let mut out = parsed.to_string();
    if !out.ends_with('/') {
        out.push('/');
    }
    Some(out)
}

fn collect_https_sip_mirrors(data: &Value) -> Vec<String> {
    let mut mirrors: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(arr) = data.get("sip").and_then(Value::as_array) {
        for v in arr {
            if let Some(https) = v.as_str().and_then(sanitize_qq_stream_base_url) {
                if seen.insert(https.clone()) {
                    mirrors.push(https);
                }
            }
        }
    }
    if seen.insert(QQ_DEFAULT_STREAM_SIP.to_string()) {
        mirrors.push(QQ_DEFAULT_STREAM_SIP.to_string());
    }
    mirrors
}

fn build_stream_urls(sip_mirrors: &[String], purl: &str) -> Option<(String, Vec<String>)> {
    let clean_purl = purl.trim();
    if clean_purl.is_empty() || clean_purl.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    if clean_purl.starts_with("http://") || clean_purl.starts_with("https://") {
        let primary = sanitize_qq_stream_url(clean_purl)?;
        return Some((primary, Vec::new()));
    }
    if clean_purl.starts_with("//") {
        let primary = sanitize_qq_stream_url(&format!("https:{clean_purl}"))?;
        return Some((primary, Vec::new()));
    }
    // Reject scheme-prefixed non-HTTP URLs (e.g. `file://...`, `ftp://...`) or backslash tricks
    if clean_purl.contains("://") || clean_purl.contains('\\') {
        return None;
    }
    let rel = clean_purl.trim_start_matches('/');
    let mut all: Vec<String> = sip_mirrors
        .iter()
        .filter_map(|sip| sanitize_qq_stream_url(&format!("{sip}{rel}")))
        .collect();
    if all.is_empty() {
        let fallback = sanitize_qq_stream_url(&format!("{QQ_DEFAULT_STREAM_SIP}{rel}"))?;
        return Some((fallback, Vec::new()));
    }
    let primary = all.remove(0);
    Some((primary, all))
}

/// Derives the actual `(file_ext, quality_label, nominal_bitrate_kbps)` from the returned `purl`
/// path basename/extension/prefix so MP3/M4A downgrades are never cached as `.flac` or mislabeled.
fn infer_qq_stream_format_from_purl(
    purl: &str,
    fallback_ext: &str,
    fallback_qlabel: &str,
    fallback_kbps: u32,
) -> (String, String, u32) {
    let path_part = purl.split(['?', '#']).next().unwrap_or(purl).trim();
    let base = path_part.rsplit('/').next().unwrap_or(path_part).trim();
    let upper = base.to_ascii_uppercase();
    let purl_ext = base
        .rsplit_once('.')
        .map(|(_, e)| e.trim().to_ascii_lowercase())
        .filter(|e| {
            matches!(
                e.as_str(),
                "flac" | "mp3" | "m4a" | "mp4" | "aac" | "ogg" | "wav" | "ape"
            )
        });

    let effective_ext = purl_ext
        .as_deref()
        .unwrap_or(fallback_ext)
        .to_ascii_lowercase();

    // 1. Authoritative prefix directly present in `purl` basename (when consistent with actual ext)
    if upper.starts_with("AI00") && effective_ext == "flac" {
        return ("flac".to_string(), "臻品母带 FLAC".to_string(), 2304);
    }
    if upper.starts_with("Q000") && effective_ext == "flac" {
        return ("flac".to_string(), "Hi-Res FLAC".to_string(), 1920);
    }
    if upper.starts_with("F000") && effective_ext == "flac" {
        return ("flac".to_string(), "SQ 无损 FLAC".to_string(), 960);
    }
    if upper.starts_with("M800") && effective_ext == "mp3" {
        return ("mp3".to_string(), "HQ 320k MP3".to_string(), 320);
    }
    if upper.starts_with("O800") && effective_ext == "ogg" {
        return ("ogg".to_string(), "HQ 320k OGG".to_string(), 320);
    }
    if upper.starts_with("C600") && matches!(effective_ext.as_str(), "m4a" | "mp4" | "aac") {
        return (effective_ext, "M4A 192k".to_string(), 192);
    }
    if upper.starts_with("O600") && effective_ext == "ogg" {
        return ("ogg".to_string(), "标准 192k OGG".to_string(), 192);
    }
    if upper.starts_with("M500") && effective_ext == "mp3" {
        return ("mp3".to_string(), "标准 128k MP3".to_string(), 128);
    }
    if upper.starts_with("C400") && matches!(effective_ext.as_str(), "m4a" | "mp4" | "aac") {
        return (effective_ext, "M4A 96k".to_string(), 96);
    }

    // 2. If `purl` is a trial clip (`RS02`/`RS01`) or its actual extension differs from requested `fallback_ext`,
    //    recompute label & bitrate strictly from the actual extension (never keep a stale FLAC label!).
    let ext_mismatch = purl_ext
        .as_deref()
        .is_some_and(|pe| !pe.eq_ignore_ascii_case(fallback_ext));
    if upper.starts_with("RS02") || upper.starts_with("RS01") || ext_mismatch {
        return match effective_ext.as_str() {
            "flac" => ("flac".to_string(), "SQ 无损 FLAC".to_string(), 960),
            "mp3" => ("mp3".to_string(), "标准 128k MP3".to_string(), 128),
            "m4a" | "mp4" => ("m4a".to_string(), "M4A 标准".to_string(), 96),
            "aac" => ("aac".to_string(), "AAC 标准".to_string(), 128),
            "ogg" => ("ogg".to_string(), "OGG 标准".to_string(), 192),
            other => (other.to_string(), "标准音频".to_string(), 128),
        };
    }

    (
        effective_ext,
        fallback_qlabel.to_string(),
        fallback_kbps,
    )
}

/// Pure parser selecting the highest-priority plaintext stream from a batched `UrlGetVkey` /
/// `CgiGetVkey` response while populating HTTPS CDN `fallback_urls`, `expires_at_unix`, and trial flags.
///
/// Security: validates `sip`/`purl` against official QQ CDN domains and ALWAYS sets `cookie: None`
/// on the returned `ResolvedAudioStream` so session cookies never leak to media CDNs.
pub fn parse_qq_vkey_batch_response(
    json: &Value,
    chain: &[(&'static str, &'static str, &'static str, u32)],
    _cookie: Option<&str>,
    now_unix: u64,
) -> Option<ResolvedAudioStream> {
    let data = json.pointer("/req_0/data").unwrap_or(json);
    let midurlinfo = data.get("midurlinfo").and_then(Value::as_array)?;
    if midurlinfo.is_empty() {
        return None;
    }

    let sip_mirrors = collect_https_sip_mirrors(data);
    let expiration_secs = data.get("expiration").and_then(json_u64).unwrap_or(0);
    let expires_at_unix = (expiration_secs > 0).then(|| now_unix.saturating_add(expiration_secs));

    let make_stream = |entry: &Value,
                       fallback_ext: &str,
                       fallback_qlabel: &str,
                       fallback_kbps: u32|
     -> Option<ResolvedAudioStream> {
        let purl = entry.get("purl").and_then(Value::as_str)?.trim();
        if purl.is_empty() {
            return None;
        }
        let fname = entry
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        // Strictly reject QMC encrypted files (plaintext streams only)
        if is_encrypted_qq_filename(fname) || is_encrypted_qq_filename(purl) {
            return None;
        }

        let (url, fallback_urls) = build_stream_urls(&sip_mirrors, purl)?;
        let (actual_ext, actual_qlabel, actual_kbps) =
            infer_qq_stream_format_from_purl(purl, fallback_ext, fallback_qlabel, fallback_kbps);

        let try_begin = entry
            .get("trybegin")
            .or_else(|| entry.get("try_begin"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let try_end = entry
            .get("tryend")
            .or_else(|| entry.get("try_end"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let lower_fname = fname.to_ascii_lowercase();
        let lower_purl = purl.to_ascii_lowercase();
        let purl_path = lower_purl.split(['?', '#']).next().unwrap_or(&lower_purl);
        let purl_base = purl_path.rsplit('/').next().unwrap_or(purl_path);
        let matches_opi30s = entry
            .get("opi30surl")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|u| !u.is_empty() && u.eq_ignore_ascii_case(purl));
        let explicit_trial_flag = entry
            .get("is_trial")
            .or_else(|| entry.get("istry"))
            .or_else(|| entry.get("is_try"))
            .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n > 0)))
            .unwrap_or(false);
        // Full tracks can carry chorus/preview metadata (`trybegin`/`tryend > 0`), so only classify
        // a stream as trial when the actual filename/purl/flag indicates a preview clip (`RS02`/`RS01`/`opi30s`).
        let is_trial = lower_fname.starts_with("rs02")
            || lower_fname.starts_with("rs01")
            || purl_base.starts_with("rs02")
            || purl_base.starts_with("rs01")
            || lower_purl.contains("opi30s")
            || matches_opi30s
            || explicit_trial_flag;

        Some(ResolvedAudioStream {
            url,
            referer: QQ_REFERER.to_string(),
            cookie: None,
            file_ext: actual_ext.clone(),
            quality_label: if is_trial {
                if actual_qlabel.contains("试听") {
                    actual_qlabel
                } else {
                    format!("{actual_qlabel} (试听)")
                }
            } else {
                actual_qlabel
            },
            nominal_bitrate_kbps: actual_kbps,
            is_trial,
            codec: codec_for_ext(&actual_ext).to_string(),
            fallback_urls,
            expires_at_unix,
            trial_start_ms: if is_trial { try_begin } else { None },
            trial_end_ms: if is_trial { try_end } else { None },
            ..Default::default()
        })
    };

    let mut best_trial: Option<ResolvedAudioStream> = None;

    // Match entries in requested quality priority order (by filename prefix first, then positional
    // ONLY when the entry's filename is absent or matches the expected prefix — preventing mislabeling
    // when upstream omits unavailable quality slots). Always prefer any full non-trial stream over a
    // trial/preview clip already present in the same batch (0 extra RTT).
    for (idx, &(prefix, ext, qlabel, kbps)) in chain.iter().enumerate() {
        let by_prefix = midurlinfo.iter().find(|item| {
            item.get("filename")
                .and_then(Value::as_str)
                .is_some_and(|f| f.starts_with(prefix))
                && item
                    .get("purl")
                    .and_then(Value::as_str)
                    .is_some_and(|p| !p.trim().is_empty())
        });
        let candidate = by_prefix.or_else(|| {
            midurlinfo.get(idx).filter(|item| {
                let f = item
                    .get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim();
                f.is_empty() || f.starts_with(prefix)
            })
        });
        if let Some(entry) = candidate {
            if let Some(stream) = make_stream(entry, ext, qlabel, kbps) {
                if !stream.is_trial {
                    return Some(stream);
                }
                best_trial = Some(pick_better_qq_trial(best_trial, stream));
            }
        }
    }

    // Fallback: inspect any remaining entry with a non-empty plaintext purl (e.g. server auto-selected)
    for entry in midurlinfo {
        let fname = entry
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let (ext, qlabel, kbps) = if fname.starts_with("AI00") {
            ("flac", "臻品母带 FLAC", 2304)
        } else if fname.starts_with("Q000") {
            ("flac", "Hi-Res FLAC", 1920)
        } else if fname.ends_with(".flac") {
            ("flac", "SQ 无损 FLAC", 960)
        } else if fname.starts_with("M800") {
            ("mp3", "HQ 320k MP3", 320)
        } else if fname.starts_with("O800") {
            ("ogg", "HQ 320k OGG", 320)
        } else if fname.starts_with("C600") {
            ("m4a", "M4A 192k", 192)
        } else if fname.starts_with("O600") {
            ("ogg", "标准 192k OGG", 192)
        } else if fname.ends_with(".ogg") {
            ("ogg", "OGG 标准", 192)
        } else if fname.ends_with(".mp3") {
            ("mp3", "标准 128k MP3", 128)
        } else if fname.starts_with("C400") {
            ("m4a", "M4A 96k", 96)
        } else {
            ("m4a", "M4A 标准", 96)
        };
        if let Some(stream) = make_stream(entry, ext, qlabel, kbps) {
            if !stream.is_trial {
                return Some(stream);
            }
            best_trial = Some(pick_better_qq_trial(best_trial, stream));
        }
    }

    best_trial
}

fn pick_better_qq_trial(
    current: Option<ResolvedAudioStream>,
    candidate: ResolvedAudioStream,
) -> ResolvedAudioStream {
    match current {
        None => candidate,
        Some(prev) => {
            if candidate.nominal_bitrate_kbps > prev.nominal_bitrate_kbps {
                candidate
            } else {
                prev
            }
        }
    }
}

/// Accumulated diagnostics across all 4 stages of `resolve_song_stream` so failures are logged
/// truthfully and mapped to actionable user-facing Chinese messages instead of one generic banner.
#[derive(Clone, Debug, Default)]
struct QQVkeyAttemptDiag {
    req_codes: Vec<i64>,
    data_retcodes: Vec<i64>,
    mid_results: Vec<i64>,
    rejected_encrypted: bool,
    saw_auth_expired: bool,
    saw_copyright_or_vip: bool,
    saw_gateway_104009: bool,
    transport_errors: Vec<String>,
}

impl QQVkeyAttemptDiag {
    fn record_transport_error(&mut self, stage: &str, song_mid: &str, err: String) {
        crate::logger::warn(
            "qq_api",
            &format!("vkey stage={stage} song_mid={song_mid} transport_err={err}"),
        );
        self.transport_errors.push(err);
    }

    fn record_vkey_response(&mut self, stage: &str, song_mid: &str, json: &Value) {
        let top_code = json.get("code").and_then(Value::as_i64);
        let req_code = json.pointer("/req_0/code").and_then(Value::as_i64);
        let data = json.pointer("/req_0/data").unwrap_or(json);
        let data_retcode = data.get("retcode").and_then(Value::as_i64);

        if let Some(c) = req_code.or(top_code) {
            self.req_codes.push(c);
            if matches!(c, 1000 | 2000 | 4000) {
                self.saw_auth_expired = true;
            }
            if c == 104009 {
                self.saw_gateway_104009 = true;
            }
        }
        if let Some(rc) = data_retcode {
            self.data_retcodes.push(rc);
            if matches!(rc, 1000 | 2000 | 4000) {
                self.saw_auth_expired = true;
            }
            if rc == 104009 {
                self.saw_gateway_104009 = true;
            }
        }

        let mut stage_results = Vec::new();
        let mut stage_enc_rejected = false;
        let mut non_empty_purls = 0usize;
        if let Some(arr) = data.get("midurlinfo").and_then(Value::as_array) {
            for item in arr {
                if let Some(res) = item.get("result").and_then(Value::as_i64) {
                    if stage_results.len() < 4 {
                        stage_results.push(res);
                    }
                    if self.mid_results.len() < 32 {
                        self.mid_results.push(res);
                    }
                    if res == 104003 {
                        self.saw_copyright_or_vip = true;
                    }
                }
                let fname = item
                    .get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim();
                let purl = item
                    .get("purl")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim();
                if !purl.is_empty() {
                    non_empty_purls += 1;
                    if is_encrypted_qq_filename(fname) || is_encrypted_qq_filename(purl) {
                        self.rejected_encrypted = true;
                        stage_enc_rejected = true;
                    }
                }
            }
        }

        if non_empty_purls == 0 || stage_enc_rejected {
            let msg_hint = data
                .get("msg")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            crate::logger::warn(
                "qq_api",
                &format!(
                    "vkey stage={stage} song_mid={song_mid} req_code={req_code:?} retcode={data_retcode:?} mid_results={stage_results:?} non_empty_purls={non_empty_purls} encrypted_rejected={stage_enc_rejected} msg={msg_hint}"
                ),
            );
        }
    }
}

fn format_qq_stream_failure_message(
    raw_cookie: Option<&str>,
    auth: &QQCookieAuth,
    diag: &QQVkeyAttemptDiag,
) -> String {
    // Pure transport / network failure (server never returned any API response)
    if diag.req_codes.is_empty() && !diag.transport_errors.is_empty() {
        let last_err = diag
            .transport_errors
            .last()
            .map(String::as_str)
            .unwrap_or("网络连接异常");
        return format!("QQ 音乐音频接口网络请求失败（{last_err}），请检查网络后重试");
    }

    let raw_trimmed = raw_cookie.map(str::trim).unwrap_or("");
    if raw_trimmed.is_empty() {
        return "未配置 QQ 音乐登录凭证，无法获取该曲目播放链接（请在设置中使用扫码登录或粘贴完整 Cookie）"
            .to_string();
    }

    if auth.keyst.is_empty() {
        return "当前 QQ 音乐 Cookie 缺少关键鉴权字段 qm_keyst / qqmusic_key（document.cookie 会省略 HttpOnly Cookie），请在设置中使用扫码登录或在开发者工具 Network 请求头中复制完整 Cookie"
            .to_string();
    }

    if auth.uin.is_empty() {
        return "当前 QQ 音乐 Cookie 缺少账号标识 uin / euin，请在设置中重新扫码登录或复制完整 Cookie"
            .to_string();
    }

    if diag.saw_auth_expired {
        return "QQ 音乐登录态已过期或鉴权失效 (code=1000)，请在设置中重新扫码登录或粘贴最新完整 Cookie"
            .to_string();
    }

    if diag.rejected_encrypted {
        return "该曲目在 QQ 音乐仅下发加密格式音频（.mflac/.mgg），当前播放器仅支持官方明文音频流，暂无法播放"
            .to_string();
    }

    if diag.saw_copyright_or_vip {
        return "该曲目需要数字专辑购买、受地区版权限制，或 QQ 音乐强制要求加密格式（result=104003；当前播放器仅支持明文音频流）"
            .to_string();
    }

    if diag.saw_gateway_104009 {
        return "QQ 音乐流媒体网关返回异常 (code=104009)，请检查网络环境后重试或重新扫码登录"
            .to_string();
    }

    if !diag.transport_errors.is_empty() {
        let last_err = diag
            .transport_errors
            .last()
            .map(String::as_str)
            .unwrap_or("接口通信异常");
        return format!("QQ 音乐音频接口异常（{last_err}），请稍后重试");
    }

    "该曲目未返回可用的 QQ 音乐明文播放链接（可能需要数字专辑/版权受限，或仅提供加密格式）"
        .to_string()
}

fn build_vkey_batch_payload(
    module: &str,
    method: &str,
    song_mid: &str,
    media_mid: &str,
    song_type: i64,
    chain: &[(&'static str, &'static str, &'static str, u32)],
    uin_param: &str,
    guid: &str,
) -> Value {
    let filenames: Vec<String> = chain
        .iter()
        .map(|&(prefix, ext, _, _)| format!("{prefix}{media_mid}.{ext}"))
        .collect();
    let songmids: Vec<&str> = vec![song_mid; chain.len()];
    let songtypes: Vec<i64> = vec![song_type; chain.len()];

    json!({
        "req_0": {
            "module": module,
            "method": method,
            "param": {
                "guid": guid,
                "songmid": songmids,
                "songtype": songtypes,
                "uin": uin_param,
                "loginflag": 1,
                "platform": "20",
                "filename": filenames
            }
        }
    })
}

fn build_vkey_default_payload(
    song_mid: &str,
    song_type: i64,
    uin_param: &str,
    guid: &str,
) -> Value {
    json!({
        "req_0": {
            "module": "vkey.GetVkeyServer",
            "method": "CgiGetVkey",
            "param": {
                "guid": guid,
                "songmid": [song_mid],
                "songtype": [song_type],
                "uin": uin_param,
                "loginflag": 1,
                "platform": "20"
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
async fn request_vkey_batch(
    module: &str,
    method: &str,
    song_mid: &str,
    media_mid: &str,
    song_type: i64,
    chain: &[(&'static str, &'static str, &'static str, u32)],
    auth: &QQCookieAuth,
    uin_param: &str,
    ct: u32,
    cookie: Option<&str>,
    stage_label: &str,
    diag: &std::sync::Mutex<QQVkeyAttemptDiag>,
) -> Option<ResolvedAudioStream> {
    let payload = build_vkey_batch_payload(
        module,
        method,
        song_mid,
        media_mid,
        song_type,
        chain,
        uin_param,
        &QQ_SESSION_GUID,
    );
    let comm = build_qq_web_comm(auth, ct, &QQ_SESSION_GUID);
    let vj = match qq_musicu_with_exact_comm(payload, cookie, comm).await {
        Ok(v) => v,
        Err(e) => {
            if let Ok(mut d) = diag.lock() {
                d.record_transport_error(stage_label, song_mid, e);
            }
            return None;
        }
    };
    if let Ok(mut d) = diag.lock() {
        d.record_vkey_response(stage_label, song_mid, &vj);
    }
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    parse_qq_vkey_batch_response(&vj, chain, None, now_unix)
}

/// Orchestrates the 4-stage QQ stream resolution pipeline without short-circuiting on trial clips:
/// any trial returned by an earlier stage is saved in `best_trial_fallback` while subsequent stages
/// (`CgiGetVkey`, `file.media_mid` + `song_type` hydration, default `CgiGetVkey`) still attempt to
/// find a full stream.
async fn resolve_qq_stream_pipeline<F1, Fut1, F2, Fut2, F3, Fut3, F4, Fut4>(
    should_hydrate_detail: bool,
    initial_media_mid: &str,
    probe_url_vkey: F1,
    probe_cgi_vkey: F2,
    hydrate_detail: F3,
    probe_default_cgi: F4,
) -> Option<ResolvedAudioStream>
where
    F1: Fn(String, i64) -> Fut1,
    Fut1: std::future::Future<Output = Option<ResolvedAudioStream>>,
    F2: Fn(String, i64) -> Fut2,
    Fut2: std::future::Future<Output = Option<ResolvedAudioStream>>,
    F3: FnOnce() -> Fut3,
    Fut3: std::future::Future<Output = Option<(String, i64)>>,
    F4: FnOnce(i64) -> Fut4,
    Fut4: std::future::Future<Output = Option<ResolvedAudioStream>>,
{
    let mut best_trial_fallback: Option<ResolvedAudioStream> = None;
    let mut effective_song_type: i64 = 0;

    // 1. Primary 1-RTT batched `music.vkey.GetVkey.UrlGetVkey` (with alternate `comm` retry inside)
    if let Some(stream) = probe_url_vkey(initial_media_mid.to_string(), 0).await {
        if !stream.is_trial {
            return Some(stream);
        }
        best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
    }

    // 2. Fallback 1-RTT batched `vkey.GetVkeyServer.CgiGetVkey`
    if let Some(stream) = probe_cgi_vkey(initial_media_mid.to_string(), 0).await {
        if !stream.is_trial {
            return Some(stream);
        }
        best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
    }

    // 3. Auto-hydrate real `file.media_mid` & `song_type` via `get_song_detail_yqq`
    if should_hydrate_detail {
        if let Some((real_media_mid, real_song_type)) = hydrate_detail().await {
            effective_song_type = real_song_type;
            let eff_media_mid = if real_media_mid.is_empty() {
                initial_media_mid.to_string()
            } else {
                real_media_mid
            };
            if eff_media_mid != initial_media_mid || real_song_type != 0 {
                if let Some(stream) = probe_url_vkey(eff_media_mid.clone(), real_song_type).await {
                    if !stream.is_trial {
                        return Some(stream);
                    }
                    best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
                }
                if let Some(stream) = probe_cgi_vkey(eff_media_mid, real_song_type).await {
                    if !stream.is_trial {
                        return Some(stream);
                    }
                    best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
                }
            }
        }
    }

    // 4. Final default `CgiGetVkey` without explicit filename, forwarding real `song_type`
    if let Some(stream) = probe_default_cgi(effective_song_type).await {
        if !stream.is_trial {
            return Some(stream);
        }
        best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
    }

    best_trial_fallback
}

/// Resolves a direct-playable QQ Music plaintext audio stream in **1 RTT** by batching the full
/// `QQQuality::fallback_chain()` into a single Web `y.qq.com` `music.vkey.GetVkey.UrlGetVkey` call
/// (with alternate `comm` retry, `vkey.GetVkeyServer.CgiGetVkey` fallback, automatic `media_mid` +
/// `song_type` recovery, HTTPS CDN mirrors in `fallback_urls`, and truthful failure diagnostics).
pub async fn resolve_song_stream(
    raw_song_mid: &str,
    media_mid_opt: Option<&str>,
    quality: QQQuality,
    cookie: Option<&str>,
) -> Result<ResolvedAudioStream, String> {
    let song_mid = strip_qq_id(raw_song_mid);
    if song_mid.is_empty() {
        return Err("无效的 QQ 音乐 songmid".to_string());
    }
    let explicit_media_mid = media_mid_opt
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let media_mid = explicit_media_mid.unwrap_or(&song_mid);

    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    let uin_param = if auth.uin.is_empty() {
        "0".to_string()
    } else {
        auth.uin.clone()
    };
    let chain = quality.fallback_chain();
    let diag = std::sync::Arc::new(std::sync::Mutex::new(QQVkeyAttemptDiag::default()));

    let diag_s1 = diag.clone();
    let diag_s2 = diag.clone();
    let diag_s4 = diag.clone();

    let resolved = resolve_qq_stream_pipeline(
        true,
        media_mid,
        |mm, st| {
            let sm = song_mid.clone();
            let uin = uin_param.clone();
            let auth_c = auth.clone();
            let d = diag_s1.clone();
            async move {
                let primary = request_vkey_batch(
                    "music.vkey.GetVkey",
                    "UrlGetVkey",
                    &sm,
                    &mm,
                    st,
                    chain,
                    &auth_c,
                    &uin,
                    24,
                    cookie,
                    "stage1_urlvkey_ct24",
                    &d,
                )
                .await;
                if let Some(ref s) = primary {
                    if !s.is_trial {
                        return primary;
                    }
                }
                // Fallback retry with alternate Web `comm` (`ct: 19`) when Stage 1 returned empty purl or trial-only
                let alt = request_vkey_batch(
                    "music.vkey.GetVkey",
                    "UrlGetVkey",
                    &sm,
                    &mm,
                    st,
                    chain,
                    &auth_c,
                    &uin,
                    19,
                    cookie,
                    "stage1_urlvkey_ct19",
                    &d,
                )
                .await;
                match (primary, alt) {
                    (_, Some(s)) if !s.is_trial => Some(s),
                    (Some(p), Some(a)) => Some(pick_better_qq_trial(Some(p), a)),
                    (Some(p), None) => Some(p),
                    (None, Some(a)) => Some(a),
                    (None, None) => None,
                }
            }
        },
        |mm, st| {
            let sm = song_mid.clone();
            let uin = uin_param.clone();
            let auth_c = auth.clone();
            let d = diag_s2.clone();
            async move {
                request_vkey_batch(
                    "vkey.GetVkeyServer",
                    "CgiGetVkey",
                    &sm,
                    &mm,
                    st,
                    chain,
                    &auth_c,
                    &uin,
                    24,
                    cookie,
                    "stage2_cgivkey_ct24",
                    &d,
                )
                .await
            }
        },
        || {
            let sm = song_mid.clone();
            async move {
                fetch_song_detail(&sm, cookie)
                    .await
                    .ok()
                    .map(|m| (m.media_mid, m.song_type))
            }
        },
        |eff_song_type| {
            let sm = song_mid.clone();
            let uin = uin_param.clone();
            let auth_c = auth.clone();
            let d = diag_s4.clone();
            async move {
                let fallback_payload =
                    build_vkey_default_payload(&sm, eff_song_type, &uin, &QQ_SESSION_GUID);
                let comm = build_qq_web_comm(&auth_c, 24, &QQ_SESSION_GUID);
                let vj = match qq_musicu_with_exact_comm(fallback_payload, cookie, comm).await {
                    Ok(v) => v,
                    Err(e) => {
                        if let Ok(mut g) = d.lock() {
                            g.record_transport_error("stage4_default_cgivkey", &sm, e);
                        }
                        return None;
                    }
                };
                if let Ok(mut g) = d.lock() {
                    g.record_vkey_response("stage4_default_cgivkey", &sm, &vj);
                }
                let now_unix = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|dur| dur.as_secs())
                    .unwrap_or(0);
                parse_qq_vkey_batch_response(&vj, &[], None, now_unix)
            }
        },
    )
    .await;

    resolved.ok_or_else(|| {
        let snap = diag.lock().map(|g| g.clone()).unwrap_or_default();
        let msg = format_qq_stream_failure_message(cookie, &auth, &snap);
        crate::logger::warn(
            "qq_api",
            &format!(
                "resolve_song_stream failed song_mid={song_mid} has_uin={} has_keyst={} login_type={} req_codes={:?} retcodes={:?} mid_results={:?} encrypted_rejected={} transport_errs={}",
                !auth.uin.is_empty(),
                !auth.keyst.is_empty(),
                auth.login_type,
                snap.req_codes,
                snap.data_retcodes,
                snap.mid_results,
                snap.rejected_encrypted,
                snap.transport_errors.len(),
            ),
        );
        msg
    })
}

// ============================================================================
// Direct Lyrics (`GetPlayLyricInfo` Base64 LRC/Trans/Roma + Legacy Fallback)
// ============================================================================

fn decode_maybe_base64_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Already plain LRC text
    if trimmed.starts_with('[') || trimmed.contains("\n[") {
        return decode_html_entities(trimmed);
    }
    // Try standard Base64 decoding (QQ `GetPlayLyricInfo` returns Base64-encoded UTF-8 LRC)
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if let Ok(bytes) = general_purpose::STANDARD.decode(compact.as_bytes()) {
        if let Ok(text) = String::from_utf8(bytes) {
            if text.contains('[') {
                return decode_html_entities(&text);
            }
        }
    }
    decode_html_entities(trimmed)
}

/// Strips QQ Music's empty `//` translation placeholders (e.g. `[00:12.34]//`) so untranslated
/// lines don't render literal slashes underneath lyrics.
fn clean_qq_secondary_lrc(raw: &str) -> Option<String> {
    let mut kept = Vec::new();
    let mut has_real_text = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Inspect text after the last `]` timestamp tag
        if let Some(pos) = trimmed.rfind(']') {
            let body = trimmed[pos + 1..].trim();
            if body == "//" || body == "/" {
                continue;
            }
            if !body.is_empty() {
                has_real_text = true;
            }
        }
        kept.push(trimmed);
    }
    if has_real_text {
        Some(kept.join("\n"))
    } else {
        None
    }
}

/// Pure parser for both `music.musichallSong.PlayLyricInfo.GetPlayLyricInfo` (`crypt=0, qrc=0`)
/// and legacy `fcg_query_lyric_new.fcg` JSON payloads.
pub fn parse_qq_lyric_payload(json: &Value) -> Option<ParsedLyrics> {
    let node = json.pointer("/lyr/data").unwrap_or(json);
    let raw_lrc = node
        .get("lyric")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())?;
    let lrc = decode_maybe_base64_text(raw_lrc);
    if !lrc.contains('[') {
        return None;
    }

    let trans_clean = node
        .get("trans")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(decode_maybe_base64_text)
        .and_then(|s| clean_qq_secondary_lrc(&s));

    let roma_clean = node
        .get("roma")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(decode_maybe_base64_text)
        .and_then(|s| clean_qq_secondary_lrc(&s));

    let (secondary, label) = if trans_clean.is_some() {
        (trans_clean, "QQ 音乐歌词 (LRC + 翻译)")
    } else if roma_clean.is_some() {
        (roma_clean, "QQ 音乐歌词 (LRC + 音译)")
    } else {
        (None, "QQ 音乐歌词 (LRC)")
    };

    lyrics::parse_lrc_lyrics(&lrc, secondary.as_deref(), label)
}

/// Fetches direct QQ Music LRC + translation / romanization by exact `songmid` using modern
/// `music.musichallSong.PlayLyricInfo.GetPlayLyricInfo` (`crypt=0, qrc=0, trans=1, roma=1`)
/// with fallback to `c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg`.
pub async fn fetch_lyrics_by_mid(raw_song_mid: &str, cookie: Option<&str>) -> Option<ParsedLyrics> {
    let mid = strip_qq_id(raw_song_mid);
    if mid.is_empty() {
        return None;
    }

    // 1. Primary: `music.musichallSong.PlayLyricInfo.GetPlayLyricInfo` (supports LRC + trans + roma)
    let param = if mid.bytes().all(|b| b.is_ascii_digit()) {
        json!({
            "crypt": 0,
            "lrc_t": 0,
            "qrc": 0,
            "qrc_t": 0,
            "roma": 1,
            "roma_t": 0,
            "trans": 1,
            "trans_t": 0,
            "type": 0,
            "songId": mid.parse::<u64>().unwrap_or(0)
        })
    } else {
        json!({
            "crypt": 0,
            "lrc_t": 0,
            "qrc": 0,
            "qrc_t": 0,
            "roma": 1,
            "roma_t": 0,
            "trans": 1,
            "trans_t": 0,
            "type": 0,
            "songMid": mid
        })
    };
    let payload = json!({
        "lyr": {
            "module": "music.musichallSong.PlayLyricInfo",
            "method": "GetPlayLyricInfo",
            "param": param
        }
    });
    if let Ok(json) = qq_musicu(payload, cookie).await {
        if let Some(parsed) = parse_qq_lyric_payload(&json) {
            return Some(parsed);
        }
    }

    // 2. Fallback: legacy `fcg_query_lyric_new.fcg` (validate & percent-encode `mid` cleanly)
    if !mid
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    let encoded_mid =
        percent_encoding::utf8_percent_encode(&mid, percent_encoding::NON_ALPHANUMERIC).to_string();
    let url = format!(
        "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={encoded_mid}&format=json&nobase64=1"
    );
    let mut req = QQ_HTTP.get(&url).header("Referer", QQ_REFERER);
    if let Some(ck) = safe_qq_cookie_header(cookie) {
        req = req.header("Cookie", ck);
    }
    let resp = req.send().await.ok()?;
    let json: Value = resp.json().await.ok()?;
    parse_qq_lyric_payload(&json)
}

// ============================================================================
// Official QQ Music QR Code Login (QQ Connect ptlogin2 + WeChat QR Connect)
// ============================================================================

const QQ_QR_APPID: &str = "716027609";
const QQ_QR_DAID: &str = "383";
const QQ_QR_3RD_AID: &str = "100497308";
const QQ_QR_WX_APPID: &str = "wx48db31d50e334801";
const QQ_QR_PTLOGIN_REFERER: &str = "https://xui.ptlogin2.qq.com/";
const QQ_QR_REDIRECT_URI: &str =
    "https://y.qq.com/portal/wx_redirect.html?login_type=1&surl=https://y.qq.com/";
const QQ_QR_WX_CONNECT_URL: &str = "https://open.weixin.qq.com/connect/qrconnect?appid=wx48db31d50e334801&redirect_uri=https%3A%2F%2Fy.qq.com%2Fportal%2Fwx_redirect.html%3Flogin_type%3D2%26surl%3Dhttps%253A%252F%252Fy.qq.com%252F&response_type=code&scope=snsapi_login&state=STATE#wechat_redirect";

static QQ_QR_NONCE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn qq_qr_now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1_700_000_000_000)
}

fn qq_qr_rand_fraction() -> String {
    let seq = QQ_QR_NONCE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(123_456_789);
    let mixed = nanos
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(seq.wrapping_mul(1_442_695_040_888_963_407));
    format!("0.{:016}", mixed % 10_000_000_000_000_000)
}

fn qq_qr_pseudo_uuid() -> String {
    let seq = QQ_QR_NONCE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0xCAFE_BABE);
    let pid = std::process::id() as u64;
    let hi = nanos
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(seq);
    let lo = pid
        .wrapping_mul(1_442_695_040_888_963_407)
        .wrapping_add(nanos.rotate_left(17));
    format!(
        "{:08X}-{:04X}-4{:03X}-{:04X}-{:012X}",
        (hi >> 32) as u32,
        ((hi >> 16) & 0xFFFF) as u16,
        (hi & 0x0FFF) as u16,
        (((lo >> 48) & 0x3FFF) | 0x8000) as u16,
        lo & 0xFFFF_FFFF_FFFF,
    )
}

/// Validates and upgrades a Tencent QR auth / redirect URL to HTTPS so auth cookies are NEVER
/// sent to untrusted third-party domains, raw IPs, or non-standard ports.
fn sanitize_qq_auth_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let mut parsed = url::Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host_domain = match parsed.host()? {
        url::Host::Domain(d) => d.trim_end_matches('.').to_ascii_lowercase(),
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => return None,
    };
    if !(host_domain == "qq.com" || host_domain.ends_with(".qq.com")) {
        return None;
    }
    match (scheme, parsed.port()) {
        ("http", None | Some(80)) => {
            let _ = parsed.set_port(None);
            let _ = parsed.set_scheme("https");
        }
        ("https", None | Some(443)) => {
            if parsed.port() == Some(443) {
                let _ = parsed.set_port(None);
            }
        }
        _ => return None,
    }
    Some(parsed.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PtuiCbResult {
    code: String,
    subcode: String,
    jump_url: String,
    flag: String,
    message: String,
    nickname: String,
}

/// Parses QQ ptlogin2 callback responses of the form:
/// `ptuiCB('66','0','','0','二维码未失效。', '')`
fn parse_ptui_cb(raw: &str) -> Option<PtuiCbResult> {
    let start = raw.find("ptuiCB(")?;
    let rest = &raw[start + "ptuiCB(".len()..];
    let mut args: Vec<String> = Vec::with_capacity(6);
    let mut chars = rest.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            ' ' | '\t' | '\r' | '\n' | ',' => continue,
            ')' => break,
            '\'' | '"' => {
                let quote = ch;
                let mut buf = String::new();
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        if let Some(esc) = chars.next() {
                            buf.push(esc);
                        }
                    } else if c == quote {
                        break;
                    } else {
                        buf.push(c);
                    }
                }
                args.push(buf);
            }
            other => {
                // Unquoted scalar token fallback
                let mut buf = String::new();
                buf.push(other);
                while let Some(&next) = chars.peek() {
                    if next == ',' || next == ')' {
                        break;
                    }
                    buf.push(chars.next().unwrap());
                }
                args.push(buf.trim().to_string());
            }
        }
    }

    if args.len() < 5 {
        return None;
    }
    Some(PtuiCbResult {
        code: args[0].trim().to_string(),
        subcode: args[1].trim().to_string(),
        jump_url: args[2].trim().to_string(),
        flag: args[3].trim().to_string(),
        message: args[4].trim().to_string(),
        nickname: args.get(5).map(|s| s.trim().to_string()).unwrap_or_default(),
    })
}

/// Extracts an OAuth2 authorization `code` from a redirect `Location` URL or HTML/JS response body.
fn extract_qq_oauth_code(location_or_body: &str) -> Option<String> {
    let trimmed = location_or_body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let is_valid_code = |s: &str| {
        let t = s.trim();
        t.len() >= 4
            && t.len() <= 256
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };

    // 1. Direct URL parse (`Location` header)
    if let Ok(parsed) = url::Url::parse(trimmed) {
        for (k, v) in parsed.query_pairs() {
            if k == "code" && is_valid_code(&v) {
                return Some(v.trim().to_string());
            }
        }
        if let Some(frag) = parsed.fragment() {
            for seg in frag.split('&') {
                if let Some((k, v)) = seg.split_once('=') {
                    if k.trim() == "code" && is_valid_code(v) {
                        return Some(v.trim().to_string());
                    }
                }
            }
        }
    }

    // 2. HTML / JS body scan (`?code=...`, `&code=...`, `#code=...`)
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    while i + 6 <= bytes.len() {
        let delim = bytes[i];
        if (delim == b'?' || delim == b'&' || delim == b'#')
            && trimmed[i + 1..].starts_with("code=")
        {
            let val_start = i + 6;
            let val_end = trimmed[val_start..]
                .find(|c: char| {
                    matches!(
                        c,
                        '&' | '#' | '\'' | '"' | '<' | '>' | ';' | ')' | ' ' | '\t' | '\r' | '\n'
                    )
                })
                .map(|off| val_start + off)
                .unwrap_or(trimmed.len());
            let cand = trimmed[val_start..val_end].trim();
            if is_valid_code(cand) {
                return Some(cand.to_string());
            }
        }
        i += 1;
    }
    None
}

/// Extracts the WeChat QR `uuid` from `open.weixin.qq.com/connect/qrconnect` HTML.
fn parse_wx_qrconnect_uuid(html: &str) -> Option<String> {
    let take_token = |rest: &str| -> Option<String> {
        let tok: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if tok.len() >= 8 {
            Some(tok)
        } else {
            None
        }
    };
    if let Some(pos) = html.find("/connect/qrcode/") {
        if let Some(tok) = take_token(&html[pos + "/connect/qrcode/".len()..]) {
            return Some(tok);
        }
    }
    if let Some(pos) = html.find("uuid=") {
        if let Some(tok) = take_token(&html[pos + "uuid=".len()..]) {
            return Some(tok);
        }
    }
    None
}

/// Parses WeChat long-poll JS responses such as `window.wx_errcode=405;window.wx_code='041abc...';`.
fn parse_wx_qr_poll_script(body: &str) -> Option<(i64, String)> {
    let err_pos = body.find("wx_errcode")?;
    let after_err = &body[err_pos + "wx_errcode".len()..];
    let eq_pos = after_err.find('=')?;
    let num_part = after_err[eq_pos + 1..].trim_start();
    let num_str: String = num_part
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    let errcode = num_str.parse::<i64>().ok()?;

    let mut wx_code = String::new();
    if let Some(code_pos) = body.find("wx_code") {
        let after_code = &body[code_pos + "wx_code".len()..];
        if let Some(eq_c) = after_code.find('=') {
            let val_part = after_code[eq_c + 1..].trim_start();
            if let Some(quote) = val_part.chars().next().filter(|&c| c == '\'' || c == '"') {
                let inner = &val_part[quote.len_utf8()..];
                if let Some(end_q) = inner.find(quote) {
                    wx_code = inner[..end_q].trim().to_string();
                }
            }
        }
    }
    Some((errcode, wx_code))
}

fn merge_set_cookie_headers(
    headers: &reqwest::header::HeaderMap,
    jar: &mut HashMap<String, String>,
    raw_lines: &mut Vec<String>,
) {
    for val in headers.get_all(reqwest::header::SET_COOKIE) {
        let Ok(s) = val.to_str() else {
            continue;
        };
        raw_lines.push(format!("Set-Cookie: {s}"));
        let first_pair = s.split(';').next().unwrap_or("").trim();
        if let Some((k, v)) = first_pair.split_once('=') {
            let kt = k.trim();
            let vt = v.trim().trim_matches('"').trim();
            // Skip empty/deleted values so Set-Cookie deletions never overwrite valid tokens.
            if !kt.is_empty() && !vt.is_empty() {
                jar.insert(kt.to_string(), vt.to_string());
            }
        }
    }
}

fn jar_to_cookie_header(jar: &HashMap<String, String>) -> String {
    let mut parts: Vec<String> = jar
        .iter()
        .filter(|(k, v)| {
            !k.is_empty()
                && !v.is_empty()
                && !k.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b';')
                && !v.bytes().any(|b| b < 0x20 || b == 0x7f || b == b';')
        })
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    parts.sort();
    parts.join("; ")
}

fn build_qq_login_cookie_from_exchange(
    mode: QQQrLoginMode,
    set_cookies: &[String],
    req_data: &Value,
) -> (String, Option<String>) {
    let mut lines: Vec<String> = set_cookies.to_vec();
    let is_wechat = mode == QQQrLoginMode::WeChat;

    let musicid_str = req_data
        .get("str_musicid")
        .and_then(json_string_id)
        .or_else(|| req_data.get("musicid").and_then(json_string_id))
        .unwrap_or_default();
    let musickey = req_data
        .get("musickey")
        .or_else(|| req_data.get("qm_keyst"))
        .or_else(|| req_data.get("qqmusic_key"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| is_usable_qq_keyst(s))
        .unwrap_or("")
        .to_string();
    let euin = req_data
        .get("encryptUin")
        .or_else(|| req_data.get("euin"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "0")
        .unwrap_or("")
        .to_string();
    let openid = req_data
        .get("openid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let unionid = req_data
        .get("unionid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let access_token = req_data
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let refresh_token = req_data
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");

    if !musicid_str.is_empty() {
        lines.push(format!("uin={musicid_str}"));
        if is_wechat {
            lines.push(format!("wxuin={musicid_str}"));
        }
    }
    if !euin.is_empty() {
        lines.push(format!("euin={euin}"));
    }
    if !musickey.is_empty() {
        lines.push(format!("qm_keyst={musickey}"));
        lines.push(format!("qqmusic_key={musickey}"));
    }
    if is_wechat {
        lines.push("login_type=1".to_string());
        lines.push("tmeLoginType=1".to_string());
        if !openid.is_empty() {
            lines.push(format!("wxopenid={openid}"));
        }
        if !unionid.is_empty() {
            lines.push(format!("wxunionid={unionid}"));
        }
        if !refresh_token.is_empty() {
            lines.push(format!("wxrefresh_token={refresh_token}"));
        }
    } else {
        lines.push("login_type=2".to_string());
        lines.push("tmeLoginType=2".to_string());
        if !openid.is_empty() {
            lines.push(format!("psrf_qqopenid={openid}"));
        }
        if !unionid.is_empty() {
            lines.push(format!("psrf_qqunionid={unionid}"));
        }
        if !access_token.is_empty() {
            lines.push(format!("psrf_qqaccess_token={access_token}"));
        }
        if !refresh_token.is_empty() {
            lines.push(format!("psrf_qqrefresh_token={refresh_token}"));
        }
    }

    let auth = parse_qq_cookie_auth(&lines.join("\n"));
    let nick = req_data
        .get("nick")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let cookie = if auth.has_auth() {
        auth.normalized_cookie
    } else {
        String::new()
    };
    (cookie, nick)
}

/// Creates a new QQ Music QR code login session (`QQQrLoginMode::QQ` via `ptqrshow`, or
/// `QQQrLoginMode::WeChat` via `open.weixin.qq.com/connect/qrconnect`).
pub async fn create_qq_qr_session(mode: QQQrLoginMode) -> Result<QQQrSession, String> {
    match mode {
        QQQrLoginMode::QQ => {
            let t = qq_qr_rand_fraction();
            let url = format!(
                "https://ssl.ptlogin2.qq.com/ptqrshow?appid={QQ_QR_APPID}&e=2&l=M&s=5&d=72&v=4&t={t}&daid={QQ_QR_DAID}&pt_3rd_aid={QQ_QR_3RD_AID}"
            );
            let resp = QQ_QR_HTTP
                .get(&url)
                .header("Referer", QQ_QR_PTLOGIN_REFERER)
                .send()
                .await
                .map_err(|e| format!("获取 QQ 扫码登录二维码失败: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("获取 QQ 登录二维码 HTTP {}", resp.status().as_u16()));
            }
            let mut jar = HashMap::new();
            let mut raw_cookies = Vec::new();
            merge_set_cookie_headers(resp.headers(), &mut jar, &mut raw_cookies);
            let qrsig = jar
                .get("qrsig")
                .cloned()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "QQ 登录接口未返回 qrsig 凭证".to_string())?;
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| format!("读取 QQ 二维码图像失败: {e}"))?
                .to_vec();
            if bytes.len() < 8 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
                return Err("QQ 登录二维码返回内容不是有效的 PNG 图像".to_string());
            }
            Ok(QQQrSession {
                qrsig,
                qr_png_bytes: bytes,
                mode: QQQrLoginMode::QQ,
                status: QQQrStatus::Waiting,
                status_text: "请使用手机 QQ 扫码登录".to_string(),
                last_code: None,
            })
        }
        QQQrLoginMode::WeChat => {
            let page_resp = QQ_QR_HTTP
                .get(QQ_QR_WX_CONNECT_URL)
                .header("Referer", QQ_REFERER)
                .send()
                .await
                .map_err(|e| format!("获取微信扫码登录页面失败: {e}"))?;
            if !page_resp.status().is_success() {
                return Err(format!(
                    "获取微信登录二维码页面 HTTP {}",
                    page_resp.status().as_u16()
                ));
            }
            let html = page_resp
                .text()
                .await
                .map_err(|e| format!("读取微信扫码登录页面失败: {e}"))?;
            let uuid = parse_wx_qrconnect_uuid(&html)
                .ok_or_else(|| "未能从微信登录页解析二维码 uuid".to_string())?;
            let qr_img_url = format!("https://open.weixin.qq.com/connect/qrcode/{uuid}");
            let img_resp = QQ_QR_HTTP
                .get(&qr_img_url)
                .header("Referer", "https://open.weixin.qq.com/")
                .send()
                .await
                .map_err(|e| format!("下载微信登录二维码图像失败: {e}"))?;
            if !img_resp.status().is_success() {
                return Err(format!(
                    "获取微信登录二维码图像 HTTP {}",
                    img_resp.status().as_u16()
                ));
            }
            let bytes = img_resp
                .bytes()
                .await
                .map_err(|e| format!("读取微信登录二维码图像失败: {e}"))?
                .to_vec();
            let valid_img = (bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n")
                || (bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF);
            if !valid_img {
                return Err("微信登录二维码返回内容不是有效的图像数据".to_string());
            }
            Ok(QQQrSession {
                qrsig: uuid,
                qr_png_bytes: bytes,
                mode: QQQrLoginMode::WeChat,
                status: QQQrStatus::Waiting,
                status_text: "请使用微信扫一扫登录 QQ 音乐".to_string(),
                last_code: None,
            })
        }
    }
}

async fn complete_qq_qr_oauth_exchange(
    jump_url: &str,
    initial_jar: HashMap<String, String>,
    pt_nickname: &str,
) -> Result<QQQrPollResult, String> {
    let mut jar = initial_jar;
    let mut scratch_lines = Vec::new();

    // 1. Follow `check_sig` jump URL safely (no third-party redirects) to collect `p_skey` / `skey`
    let mut current_url = sanitize_qq_auth_url(jump_url)
        .ok_or_else(|| "QQ 登录跳转地址未通过官方域名校验".to_string())?;
    for _hop in 0..3 {
        let cookie_hdr = jar_to_cookie_header(&jar);
        let mut req = QQ_QR_HTTP
            .get(&current_url)
            .header("Referer", QQ_QR_PTLOGIN_REFERER);
        if !cookie_hdr.is_empty() {
            req = req.header("Cookie", cookie_hdr);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("校验 QQ 登录签名失败: {e}"))?;
        merge_set_cookie_headers(resp.headers(), &mut jar, &mut scratch_lines);
        let status = resp.status();
        let next_loc = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        if status.is_redirection() {
            if let Some(loc) = next_loc {
                if let Some(safe_next) = sanitize_qq_auth_url(&loc) {
                    current_url = safe_next;
                    continue;
                }
            }
        }
        break;
    }

    let auth_skey = jar
        .get("p_skey")
        .or_else(|| jar.get("skey"))
        .cloned()
        .unwrap_or_default();
    if auth_skey.is_empty() {
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: "QQ 登录已完成签名校验但未获得 p_skey，请重试或改用粘贴 Cookie".to_string(),
            ..Default::default()
        });
    }

    // 2. Authorize QQ Music OAuth2 (`client_id=100497308`) to obtain temporary `code`
    let g_tk = compute_qq_gtk(&auth_skey);
    let now_ms = qq_qr_now_millis();
    let ui_uuid = qq_qr_pseudo_uuid();
    let form_params = [
        ("response_type", "code".to_string()),
        ("client_id", QQ_QR_3RD_AID.to_string()),
        ("redirect_uri", QQ_QR_REDIRECT_URI.to_string()),
        ("scope", "get_user_info,get_app_friends".to_string()),
        ("state", "state".to_string()),
        ("switch", String::new()),
        ("from_ptlogin", "1".to_string()),
        ("src", "1".to_string()),
        ("update_auth", "1".to_string()),
        ("openapi", "1010_1030".to_string()),
        ("g_tk", g_tk.to_string()),
        ("auth_time", now_ms.to_string()),
        ("ui", ui_uuid),
    ];
    let graph_cookie = jar_to_cookie_header(&jar);
    let auth_resp = QQ_QR_HTTP
        .post("https://graph.qq.com/oauth2.0/authorize")
        .header(
            "Referer",
            "https://graph.qq.com/oauth2.0/show?which=Login&display=pc&response_type=code&client_id=100497308",
        )
        .header("Origin", "https://graph.qq.com")
        .header("Cookie", graph_cookie)
        .form(&form_params)
        .send()
        .await
        .map_err(|e| format!("请求 QQ 互联授权码失败: {e}"))?;

    let loc_opt = auth_resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body_text = auth_resp.text().await.unwrap_or_default();
    let oauth_code = loc_opt
        .as_deref()
        .and_then(extract_qq_oauth_code)
        .or_else(|| extract_qq_oauth_code(&body_text));

    let Some(code) = oauth_code else {
        crate::logger::warn(
            "qq_api",
            "QQ QR authorize did not return an OAuth2 code in Location or body",
        );
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: "QQ 互联授权未返回 code（可能触发二次安全校验），请重试或改用粘贴 Cookie"
                .to_string(),
            ..Default::default()
        });
    };

    // 3. Exchange OAuth `code` at `u.y.qq.com/cgi-bin/musicu.fcg` (`QQConnectLogin.LoginServer.QQLogin`)
    let login_body = json!({
        "comm": {
            "g_tk": g_tk,
            "platform": "yqq",
            "ct": 24,
            "cv": 0,
            "format": "json",
            "tmeAppID": "qqmusic"
        },
        "req": {
            "module": "QQConnectLogin.LoginServer",
            "method": "QQLogin",
            "param": {
                "code": code
            }
        }
    });
    let exchange_resp = QQ_QR_HTTP
        .post(QQ_MUSICU_URL)
        .header("Referer", QQ_REFERER)
        .header("Origin", QQ_ORIGIN)
        .header("Content-Type", "application/json")
        .json(&login_body)
        .send()
        .await
        .map_err(|e| format!("换取 QQ 音乐登录态失败: {e}"))?;

    let mut set_cookies = Vec::new();
    let mut dummy_jar = HashMap::new();
    merge_set_cookie_headers(exchange_resp.headers(), &mut dummy_jar, &mut set_cookies);
    let exchange_json = exchange_resp
        .json::<Value>()
        .await
        .map_err(|e| format!("解析 QQ 音乐登录态响应失败: {e}"))?;

    let req_code = exchange_json
        .pointer("/req/code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let req_data = exchange_json.pointer("/req/data").unwrap_or(&Value::Null);
    if req_code != 0 {
        let err_hint = req_data
            .get("errtip")
            .or_else(|| req_data.get("errMsg"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("换取音乐登录态失败");
        crate::logger::warn(
            "qq_api",
            &format!("QQConnectLogin.QQLogin failed req_code={req_code} hint={err_hint}"),
        );
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: format!("QQ 音乐登录态换取失败 (code={req_code}): {err_hint}"),
            ..Default::default()
        });
    }

    let (cookie, api_nick) =
        build_qq_login_cookie_from_exchange(QQQrLoginMode::QQ, &set_cookies, req_data);
    if cookie.is_empty() {
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: "QQ 登录成功但未下发有效的 qm_keyst，请重试或改用粘贴 Cookie".to_string(),
            ..Default::default()
        });
    }

    let final_nick = api_nick.or_else(|| {
        let trimmed = pt_nickname.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    });
    crate::logger::info("qq_api", "QQ QR code login completed successfully");
    Ok(QQQrPollResult {
        status: QQQrStatus::Confirmed,
        message: "登录成功！正在同步 QQ 音乐账号与歌单...".to_string(),
        cookie: Some(cookie),
        nickname: final_nick,
        next_last_code: None,
    })
}

async fn exchange_wx_code_for_qq_cookie(wx_code: &str) -> Result<QQQrPollResult, String> {
    let login_body = json!({
        "comm": {
            "g_tk": 5381,
            "platform": "yqq",
            "ct": 24,
            "cv": 0,
            "format": "json",
            "tmeAppID": "qqmusic",
            "tmeLoginType": "1"
        },
        "req": {
            "module": "music.login.LoginServer",
            "method": "Login",
            "param": {
                "strAppid": QQ_QR_WX_APPID,
                "code": wx_code
            }
        }
    });
    let resp = QQ_QR_HTTP
        .post(QQ_MUSICU_URL)
        .header("Referer", QQ_REFERER)
        .header("Origin", QQ_ORIGIN)
        .header("Content-Type", "application/json")
        .json(&login_body)
        .send()
        .await
        .map_err(|e| format!("换取微信 QQ 音乐登录态失败: {e}"))?;

    let mut set_cookies = Vec::new();
    let mut dummy_jar = HashMap::new();
    merge_set_cookie_headers(resp.headers(), &mut dummy_jar, &mut set_cookies);
    let json = resp
        .json::<Value>()
        .await
        .map_err(|e| format!("解析微信 QQ 音乐登录响应失败: {e}"))?;

    let req_code = json
        .pointer("/req/code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let req_data = json.pointer("/req/data").unwrap_or(&Value::Null);
    if req_code != 0 {
        let err_hint = req_data
            .get("errtip")
            .or_else(|| req_data.get("errMsg"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("微信登录态换取失败");
        crate::logger::warn(
            "qq_api",
            &format!("WeChat music.login.LoginServer.Login failed req_code={req_code} hint={err_hint}"),
        );
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: format!("微信登录 QQ 音乐失败 (code={req_code}): {err_hint}"),
            ..Default::default()
        });
    }

    let (cookie, nick) =
        build_qq_login_cookie_from_exchange(QQQrLoginMode::WeChat, &set_cookies, req_data);
    if cookie.is_empty() {
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: "微信授权成功但未返回有效 qm_keyst，请重试或改用粘贴 Cookie".to_string(),
            ..Default::default()
        });
    }

    crate::logger::info("qq_api", "WeChat QR code login for QQ Music completed successfully");
    Ok(QQQrPollResult {
        status: QQQrStatus::Confirmed,
        message: "微信扫码登录成功！正在同步 QQ 音乐账号与歌单...".to_string(),
        cookie: Some(cookie),
        nickname: nick,
        next_last_code: None,
    })
}

/// Polls an active [`QQQrSession`] once (bounded `<= 12s`). When the user confirms on mobile,
/// completes the official OAuth2 / `musicu.fcg` login exchange and returns the full normalized
/// QQ Music cookie (`uin`/`wxuin` + `qm_keyst`/`qqmusic_key`).
pub async fn poll_qq_qr_session(session: &QQQrSession) -> Result<QQQrPollResult, String> {
    let qrsig = session.qrsig.trim();
    if qrsig.is_empty() {
        return Err("无效的 QQ 音乐二维码会话凭证".to_string());
    }

    match session.mode {
        QQQrLoginMode::QQ => {
            let ptqrtoken = compute_qq_ptqrtoken(qrsig);
            let now_ms = qq_qr_now_millis();
            let poll_url = format!(
                "https://ssl.ptlogin2.qq.com/ptqrlogin?u1=https%3A%2F%2Fgraph.qq.com%2Foauth2.0%2Flogin_jump&ptqrtoken={ptqrtoken}&ptredirect=0&h=1&t=1&g=1&from_ui=1&ptlang=2052&action=0-0-{now_ms}&js_ver=23111510&js_type=1&login_sig=&pt_uistyle=40&aid={QQ_QR_APPID}&daid={QQ_QR_DAID}&pt_3rd_aid={QQ_QR_3RD_AID}&"
            );
            let resp = QQ_QR_HTTP
                .get(&poll_url)
                .header("Referer", QQ_QR_PTLOGIN_REFERER)
                .header("Cookie", format!("qrsig={qrsig}"))
                .send()
                .await
                .map_err(|e| format!("轮询 QQ 扫码状态失败: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("QQ 扫码轮询 HTTP {}", resp.status().as_u16()));
            }
            let mut initial_jar = HashMap::new();
            let mut raw_lines = Vec::new();
            merge_set_cookie_headers(resp.headers(), &mut initial_jar, &mut raw_lines);
            let text = resp
                .text()
                .await
                .map_err(|e| format!("读取 QQ 扫码轮询响应失败: {e}"))?;
            let parsed = parse_ptui_cb(&text)
                .ok_or_else(|| "无法解析 QQ 扫码轮询响应".to_string())?;

            match parsed.code.as_str() {
                "66" => Ok(QQQrPollResult {
                    status: QQQrStatus::Waiting,
                    message: "请使用手机 QQ 扫码登录".to_string(),
                    ..Default::default()
                }),
                "67" => Ok(QQQrPollResult {
                    status: QQQrStatus::Scanned,
                    message: "已扫码，请在手机 QQ 上确认登录".to_string(),
                    ..Default::default()
                }),
                "65" => Ok(QQQrPollResult {
                    status: QQQrStatus::Expired,
                    message: "二维码已过期，请点击刷新".to_string(),
                    ..Default::default()
                }),
                "68" => Ok(QQQrPollResult {
                    status: QQQrStatus::Expired,
                    message: "已取消本次 QQ 扫码登录，请点击刷新重试".to_string(),
                    ..Default::default()
                }),
                "0" => {
                    if parsed.jump_url.is_empty() {
                        return Ok(QQQrPollResult {
                            status: QQQrStatus::Error,
                            message: "QQ 扫码确认后未返回签名校验链接，请刷新重试".to_string(),
                            ..Default::default()
                        });
                    }
                    complete_qq_qr_oauth_exchange(&parsed.jump_url, initial_jar, &parsed.nickname)
                        .await
                }
                _ => Ok(QQQrPollResult {
                    status: QQQrStatus::Error,
                    message: if !parsed.message.is_empty() {
                        parsed.message
                    } else {
                        format!("QQ 扫码返回未知状态 ({})", parsed.code)
                    },
                    ..Default::default()
                }),
            }
        }
        QQQrLoginMode::WeChat => {
            let encoded_uuid =
                percent_encoding::utf8_percent_encode(qrsig, percent_encoding::NON_ALPHANUMERIC)
                    .to_string();
            let mut poll_url =
                format!("https://lp.open.weixin.qq.com/connect/l/qrconnect?uuid={encoded_uuid}");
            if let Some(last) = session.last_code {
                poll_url.push_str(&format!("&last={last}"));
            }
            let resp = match QQ_QR_HTTP
                .get(&poll_url)
                .header("Referer", "https://open.weixin.qq.com/")
                .timeout(Duration::from_secs(10))
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) if e.is_timeout() => {
                    // Long-poll idle timeout simply means no user action yet.
                    let (status, message) = if session.last_code == Some(404) {
                        (
                            QQQrStatus::Scanned,
                            "已扫码，请在微信手机端确认登录".to_string(),
                        )
                    } else {
                        (
                            QQQrStatus::Waiting,
                            "请使用微信扫一扫登录 QQ 音乐".to_string(),
                        )
                    };
                    return Ok(QQQrPollResult {
                        status,
                        message,
                        next_last_code: session.last_code,
                        ..Default::default()
                    });
                }
                Err(e) => return Err(format!("轮询微信扫码状态失败: {e}")),
            };
            if !resp.status().is_success() {
                return Err(format!("微信扫码轮询 HTTP {}", resp.status().as_u16()));
            }
            let body = resp
                .text()
                .await
                .map_err(|e| format!("读取微信扫码轮询响应失败: {e}"))?;
            let (errcode, wx_code) = parse_wx_qr_poll_script(&body)
                .ok_or_else(|| "无法解析微信扫码轮询响应".to_string())?;
            match errcode {
                408 => Ok(QQQrPollResult {
                    status: QQQrStatus::Waiting,
                    message: "请使用微信扫一扫登录 QQ 音乐".to_string(),
                    next_last_code: None,
                    ..Default::default()
                }),
                404 => Ok(QQQrPollResult {
                    status: QQQrStatus::Scanned,
                    message: "已扫码，请在微信手机端确认登录".to_string(),
                    next_last_code: Some(404),
                    ..Default::default()
                }),
                403 => Ok(QQQrPollResult {
                    status: QQQrStatus::Expired,
                    message: "已取消微信登录授权，请点击刷新重试".to_string(),
                    next_last_code: Some(403),
                    ..Default::default()
                }),
                402 | 500 => Ok(QQQrPollResult {
                    status: QQQrStatus::Expired,
                    message: "微信二维码已过期，请点击刷新".to_string(),
                    next_last_code: None,
                    ..Default::default()
                }),
                405 => {
                    if wx_code.is_empty() {
                        return Ok(QQQrPollResult {
                            status: QQQrStatus::Error,
                            message: "微信确认登录但未返回授权码，请点击刷新重试".to_string(),
                            ..Default::default()
                        });
                    }
                    exchange_wx_code_for_qq_cookie(&wx_code).await
                }
                other => Ok(QQQrPollResult {
                    status: QQQrStatus::Error,
                    message: format!("微信扫码返回未知状态 ({other})"),
                    ..Default::default()
                }),
            }
        }
    }
}

// ============================================================================
// Unit Tests (Offline, Pure-Rust, Zero Network Flakiness)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_qq_cookie_multi_format_and_gtk() {
        // Standard browser cookie with QQ login
        let auth = parse_qq_cookie_auth(
            "Cookie: pgv_pvid=1; uin=o012345678; euin=7eoP7e4koi4qNn**; p_skey=abc123; qm_keyst=Q_H_L_5XYZ999; foo=bar",
        );
        assert_eq!(auth.uin, "12345678");
        assert_eq!(auth.keyst, "Q_H_L_5XYZ999");
        assert_eq!(auth.encrypt_uin, "7eoP7e4koi4qNn**");
        assert_eq!(auth.p_skey, "abc123");
        assert_eq!(auth.login_type, 2);
        assert!(auth.has_auth());
        assert_eq!(auth.g_tk, compute_qq_gtk("Q_H_L_5XYZ999"));
        assert_eq!(compute_qq_gtk(""), 5381);

        // WeChat cookie format (`wxuin` + `qqmusic_key` + DevTools tab format)
        let wx = parse_qq_cookie_auth(
            "wxuin\t1152921504606846976\t.qq.com\nqqmusic_key\tW_X_6ABC888\t.qq.com",
        );
        assert_eq!(wx.uin, "1152921504606846976");
        assert_eq!(wx.keyst, "W_X_6ABC888");
        assert_eq!(wx.login_type, 1);
        assert!(wx.has_auth());

        // Backwards-compatible tuple helper
        let (u, k) = parse_qq_cookie_fields("uin=o0998877; qm_keyst=Q_H_L_DEMO");
        assert_eq!(u, "998877");
        assert_eq!(k, "Q_H_L_DEMO");

        // Reject unrelated text
        assert!(normalize_qq_cookie("hello=world; foo=bar").is_empty());
    }

    #[test]
    fn test_qq_cover_pmid_sanitization_and_html_em_strip() {
        assert_eq!(
            qq_album_cover("003RMaRI1iFoYd_1").as_deref(),
            Some("https://y.gtimg.cn/music/photo_new/T002R500x500M000003RMaRI1iFoYd.jpg")
        );
        assert_eq!(qq_album_cover("000MkMni19ClKG"), None);
        assert_eq!(qq_album_cover("000MkMni19ClKG_2"), None);
        assert_eq!(
            qq_artist_avatar(
                "0025NhlN2yWrP4",
                Some("http://y.gtimg.cn/music/photo_new/T001R300x300M0000025NhlN2yWrP4.webp")
            )
            .as_deref(),
            Some("https://y.gtimg.cn/music/photo_new/T001R300x300M0000025NhlN2yWrP4.jpg")
        );
        assert_eq!(
            strip_html_em_tags("<em>晴天</em> &amp; <em>周杰伦</em>&#39;s Live<br/>2026"),
            "晴天 & 周杰伦's Live 2026"
        );
    }

    #[test]
    fn test_vkey_batch_priority_fallback_mirrors_and_trial() {
        let resp = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "expiration": 80400,
                    "sip": [
                        "http://aqqmusic.tc.qq.com/",
                        "http://ws.stream.qqmusic.qq.com/"
                    ],
                    "midurlinfo": [
                        {"filename": "AI00002Test.flac", "purl": "", "result": 104003},
                        {"filename": "Q000002Test.flac", "purl": "", "result": 104003},
                        {"filename": "F000002Test.flac", "purl": "F000002Test.flac?vkey=AAA", "result": 0},
                        {"filename": "M800002Test.mp3", "purl": "M800002Test.mp3?vkey=BBB", "result": 0}
                    ]
                }
            }
        });
        let stream = parse_qq_vkey_batch_response(
            &resp,
            QQQuality::HiRes.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("should pick highest available F000 FLAC");
        assert_eq!(stream.file_ext, "flac");
        assert_eq!(stream.codec, "flac");
        assert_eq!(stream.nominal_bitrate_kbps, 960);
        assert!(!stream.is_trial);
        assert_eq!(
            stream.url,
            "https://aqqmusic.tc.qq.com/F000002Test.flac?vkey=AAA"
        );
        assert_eq!(
            stream.fallback_urls,
            vec!["https://ws.stream.qqmusic.qq.com/F000002Test.flac?vkey=AAA".to_string()]
        );
        assert_eq!(stream.expires_at_unix, Some(1_700_080_400));

        // Encrypted QMC filename MUST be rejected; RS02 trial MUST be flagged `is_trial = true`
        let enc_and_trial = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["http://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {"filename": "F0M0002Test.mflac", "purl": "F0M0002Test.mflac?vkey=ENC", "result": 0},
                        {"filename": "RS02002Test.mp3", "purl": "RS02002Test.mp3?vkey=TRY", "result": 0, "trybegin": 1000, "tryend": 31000}
                    ]
                }
            }
        });
        let trial_stream = parse_qq_vkey_batch_response(&enc_and_trial, &[], None, 1_700_000_000)
            .expect("should fall through encrypted file to trial");
        assert!(trial_stream.is_trial);
        assert_eq!(trial_stream.trial_start_ms, Some(1000));
        assert_eq!(trial_stream.trial_end_ms, Some(31000));
        assert!(trial_stream.quality_label.contains("试听"));
    }

    #[test]
    fn test_lyric_base64_trans_roma_and_slash_cleanup() {
        let lrc = "[00:01.00]Hello World\n[00:05.00]Second Line\n";
        let trans = "[00:01.00]你好世界\n[00:05.00]//\n";
        let roma = "[00:01.00]he lo wo rld\n[00:05.00]se kond la in\n";

        let payload = json!({
            "lyr": {
                "code": 0,
                "data": {
                    "lyric": general_purpose::STANDARD.encode(lrc),
                    "trans": general_purpose::STANDARD.encode(trans),
                    "roma": general_purpose::STANDARD.encode(roma)
                }
            }
        });
        let parsed = parse_qq_lyric_payload(&payload).expect("parse base64 qq lyric");
        assert_eq!(parsed.source_name, "QQ 音乐歌词 (LRC + 翻译)");
        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.lines[0].translation.as_deref(), Some("你好世界"));
        // Line 2 had `//` placeholder -> stripped cleanly so translation is None
        assert_eq!(parsed.lines[1].translation, None);

        // When `trans` is only `//`, fall back to `roma`
        let roma_only_payload = json!({
            "lyr": {
                "code": 0,
                "data": {
                    "lyric": general_purpose::STANDARD.encode(lrc),
                    "trans": general_purpose::STANDARD.encode("[00:01.00]//\n"),
                    "roma": general_purpose::STANDARD.encode(roma)
                }
            }
        });
        let parsed_roma =
            parse_qq_lyric_payload(&roma_only_payload).expect("parse roma fallback lyric");
        assert_eq!(parsed_roma.source_name, "QQ 音乐歌词 (LRC + 音译)");
        assert_eq!(
            parsed_roma.lines[0].translation.as_deref(),
            Some("he lo wo rld")
        );
    }

    #[test]
    fn test_recent_plays_parser_and_artist_release_categorization() {
        let recent_json = json!({
            "recent": {
                "code": 0,
                "data": {
                    "songList": [
                        {
                            "playTime": 1_710_000_000u64,
                            "playCount": 7,
                            "songInfo": {
                                "mid": "001SongA",
                                "name": "Song A",
                                "singer": [{"name": "Artist A"}],
                                "album": {"mid": "002AlbA", "name": "Album A"},
                                "interval": 210
                            }
                        },
                        {
                            "playTime": 1_710_000_000u64,
                            "songInfo": {
                                "mid": "001SongA",
                                "name": "Song A Duplicate",
                                "singer": [{"name": "Artist A"}],
                                "album": {"mid": "002AlbA", "name": "Album A"},
                                "interval": 210
                            }
                        }
                    ]
                }
            }
        });
        let entries = parse_qq_recent_plays_response(&recent_json, 10);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].track.id, "qq:001SongA");
        assert_eq!(entries[0].played_at_unix, Some(1_710_000_000));
        assert_eq!(entries[0].play_count, Some(7));
        assert_eq!(entries[0].subtitle_badge.as_deref(), Some("播放 7 次"));

        let sample_albums = vec![
            (
                QQCard {
                    id: "a1".into(),
                    kind: "qq-album".into(),
                    title: "床边故事".into(),
                    ..Default::default()
                },
                "录音室专辑".to_string(),
            ),
            (
                QQCard {
                    id: "a2".into(),
                    kind: "qq-album".into(),
                    title: "说好不哭".into(),
                    ..Default::default()
                },
                "Single".to_string(),
            ),
            (
                QQCard {
                    id: "a3".into(),
                    kind: "qq-album".into(),
                    title: "地表最强演唱会 Live".into(),
                    ..Default::default()
                },
                "Live".to_string(),
            ),
            (
                QQCard {
                    id: "a4".into(),
                    kind: "qq-album".into(),
                    title: "不能说的秘密 电影原声带".into(),
                    ..Default::default()
                },
                "原声带".to_string(),
            ),
        ];
        let sections = categorize_qq_artist_releases(&sample_albums);
        assert_eq!(sections.len(), 4);
        assert_eq!(sections[0].key, "full-albums");
        assert_eq!(sections[1].key, "singles-eps");
        assert_eq!(sections[2].key, "live-albums");
        assert_eq!(sections[3].key, "compilations");
    }

    #[test]
    fn test_vkey_batch_never_mislabels_sparse_midurlinfo_and_handles_hires() {
        // Server omitted AI00/Q000/F000 slots and only returned index 0 = M800 MP3
        let sparse = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["http://aqqmusic.tc.qq.com/"],
                    "midurlinfo": [
                        {"filename": "M800002Test.mp3", "purl": "M800002Test.mp3?vkey=MP3OK", "result": 0}
                    ]
                }
            }
        });
        let stream = parse_qq_vkey_batch_response(
            &sparse,
            QQQuality::HiRes.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("should match M800 accurately");
        assert_eq!(stream.file_ext, "mp3");
        assert_eq!(stream.codec, "mp3");
        assert_eq!(stream.nominal_bitrate_kbps, 320);
        assert_eq!(stream.quality_label, "HQ 320k MP3");

        // Hi-Res AI00 plaintext master selected first when available
        let master = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {"filename": "AI00002Test.flac", "purl": "AI00002Test.flac?vkey=MASTER", "result": 0},
                        {"filename": "F000002Test.flac", "purl": "F000002Test.flac?vkey=SQ", "result": 0}
                    ]
                }
            }
        });
        let hi_stream = parse_qq_vkey_batch_response(
            &master,
            QQQuality::HiRes.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("should pick AI00 master");
        assert_eq!(hi_stream.file_ext, "flac");
        assert_eq!(hi_stream.nominal_bitrate_kbps, 2304);
        assert_eq!(hi_stream.quality_label, "臻品母带 FLAC");
    }

    #[test]
    fn test_vip_summary_and_write_song_type_normalization() {
        let svip_v2 = json!({
            "data": {
                "v_vip_info": [{"super_vip": 1, "vip_level": 8}]
            }
        });
        let (is_vip, lvl, lbl) = parse_vip_summary(&svip_v2, &Value::Null, "12345");
        assert!(is_vip);
        assert_eq!(lvl, 8);
        assert_eq!(lbl, "超级会员 SVIP Lv.8");

        let login_fb = json!({"data": {"vip": 1, "level": 3}});
        let (is_vip2, _, lbl2) = parse_vip_summary(&Value::Null, &login_fb, "12345");
        assert!(is_vip2);
        assert_eq!(lbl2, "绿钻会员 VIP");

        let (is_vip3, _, _) = parse_vip_summary(&Value::Null, &Value::Null, "12345");
        assert!(!is_vip3);

        assert_eq!(normalize_qq_write_song_type(0), 0);
        assert_eq!(normalize_qq_write_song_type(1), 0);
        assert_eq!(normalize_qq_write_song_type(5), 5);
        assert_eq!(normalize_qq_write_song_type(111), 111);
        assert_eq!(normalize_qq_write_song_type(99), 1);
    }

    #[test]
    fn test_modern_song_parser_hires_traits_and_em_stripping() {
        let node = json!({
            "mid": "002TestHiRes",
            "name": "<em>夜曲</em>",
            "singer": [{"name": "<em>周杰伦</em>"}],
            "album": {"mid": "003RMaRI1iFoYd", "pmid": "003RMaRI1iFoYd_1", "name": "<em>十一月的萧邦</em>"},
            "file": {"media_mid": "009RealMedia", "size_hires": 0, "size_new": [12345678, 0, 0]},
            "pay": {"pay_play": 1},
            "interval": 226
        });
        let tr = parse_qq_song_modern(&node, None).expect("parse modern song");
        assert_eq!(tr.id, "qq:002TestHiRes");
        assert_eq!(tr.catalog_id.as_deref(), Some("009RealMedia"));
        assert_eq!(tr.name, "夜曲");
        assert_eq!(tr.artist_name, "周杰伦");
        assert_eq!(tr.album_name, "十一月的萧邦");
        assert!(tr.audio_traits.iter().any(|t| t == "hi-res-lossless"));
        assert!(tr.audio_traits.iter().any(|t| t == "vip"));
    }

    #[test]
    fn test_vkey_batch_prefers_full_lower_tier_over_higher_tier_trial() {
        let resp = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {
                            "filename": "F000002Test.flac",
                            "purl": "RS02002Test.mp3?vkey=TRIAL",
                            "result": 0,
                            "trybegin": 0,
                            "tryend": 30000
                        },
                        {
                            "filename": "M500002Test.mp3",
                            "purl": "M500002Test.mp3?vkey=FULL128",
                            "result": 0
                        }
                    ]
                }
            }
        });
        let stream = parse_qq_vkey_batch_response(
            &resp,
            QQQuality::Flac.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("full M500 must beat trial RS02 in same batch");
        assert!(!stream.is_trial);
        assert_eq!(stream.file_ext, "mp3");
        assert_eq!(stream.nominal_bitrate_kbps, 128);
        assert!(stream.url.contains("vkey=FULL128"));

        // When only a trial stream exists across the batch, return `best_trial`
        let trial_only = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {
                            "filename": "RS02002Test.mp3",
                            "purl": "RS02002Test.mp3?vkey=TRIAL_ONLY",
                            "result": 0,
                            "trybegin": 1000,
                            "tryend": 31000
                        }
                    ]
                }
            }
        });
        let fallback_trial = parse_qq_vkey_batch_response(
            &trial_only,
            QQQuality::Flac.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("should return best_trial when no full tier exists");
        assert!(fallback_trial.is_trial);
        assert_eq!(fallback_trial.file_ext, "mp3");
        assert_eq!(fallback_trial.trial_end_ms, Some(31000));
    }

    #[test]
    fn test_stream_cookie_stripped_cdn_allowlisted_and_multiline_cookie_normalized() {
        let multiline = "uin=o0123456\r\nqm_keyst=Q_H_L_SECRET\nfoo=bar";
        let resp = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": [
                        "http://127.0.0.1:8080/",
                        "http://192.168.1.9/",
                        "https://evil.example.com/",
                        "http://aqqmusic.tc.qq.com/"
                    ],
                    "midurlinfo": [
                        {"filename": "M500002Test.mp3", "purl": "M500002Test.mp3?vkey=OK", "result": 0}
                    ]
                }
            }
        });
        let stream = parse_qq_vkey_batch_response(
            &resp,
            QQQuality::Mp3_128.fallback_chain(),
            Some(multiline),
            1_700_000_000,
        )
        .expect("should keep official QQ mirror and strip untrusted SIPs");
        assert_eq!(stream.cookie, None, "QQ stream must never carry session cookie");
        assert_eq!(stream.url, "https://aqqmusic.tc.qq.com/M500002Test.mp3?vkey=OK");
        assert_eq!(
            stream.fallback_urls,
            vec!["https://ws.stream.qqmusic.qq.com/M500002Test.mp3?vkey=OK".to_string()]
        );

        // Untrusted absolute or protocol-relative `purl` must be rejected
        for bad_purl in [
            "http://127.0.0.1/evil.mp3",
            "https://evil.example.com/evil.mp3",
            "//evil.example.com/evil.mp3",
            "file:///C:/Windows/win.ini",
        ] {
            let bad_resp = json!({
                "req_0": {
                    "code": 0,
                    "data": {
                        "sip": ["https://ws.stream.qqmusic.qq.com/"],
                        "midurlinfo": [{"filename": "M500002Test.mp3", "purl": bad_purl, "result": 0}]
                    }
                }
            });
            assert!(
                parse_qq_vkey_batch_response(&bad_resp, &[], None, 0).is_none(),
                "must reject untrusted purl: {bad_purl}"
            );
        }

        // Multi-line pasted cookie normalizes cleanly into a valid single-line HTTP header
        let hdr = safe_qq_cookie_header(Some(multiline)).expect("normalized header");
        assert!(!hdr.contains('\n') && !hdr.contains('\r'));
        assert!(reqwest::header::HeaderValue::from_str(&hdr).is_ok());
    }

    #[test]
    fn test_vkey_purl_derives_actual_ext_codec_and_label_on_downgrade() {
        // Requested F000 FLAC, server downgraded to RS02 MP3 trial clip
        let downgraded_trial = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [{
                        "filename": "F000002Test.flac",
                        "purl": "RS02002Test.mp3?vkey=TRYMP3",
                        "trybegin": 0,
                        "tryend": 30000
                    }]
                }
            }
        });
        let s = parse_qq_vkey_batch_response(
            &downgraded_trial,
            QQQuality::Flac.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("downgraded trial parsed");
        assert!(s.is_trial);
        assert_eq!(s.file_ext, "mp3");
        assert_eq!(s.codec, "mp3");
        assert_eq!(s.nominal_bitrate_kbps, 128);
        assert!(!s.quality_label.contains("FLAC"));
        assert!(s.quality_label.contains("MP3"));

        // Requested AI00 FLAC, server returned C400 M4A
        let downgraded_m4a = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [{
                        "filename": "AI00002Test.flac",
                        "purl": "amobile.music.tc.qq.com/C400002Test.m4a?vkey=M4AOK"
                    }]
                }
            }
        });
        let s2 = parse_qq_vkey_batch_response(
            &downgraded_m4a,
            QQQuality::HiRes.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("downgraded m4a parsed");
        assert!(!s2.is_trial);
        assert_eq!(s2.file_ext, "m4a");
        assert_eq!(s2.codec, "aac");
        assert_eq!(s2.nominal_bitrate_kbps, 96);
        assert!(!s2.quality_label.contains("FLAC"));
    }

    #[test]
    fn test_resolve_qq_stream_pipeline_does_not_short_circuit_on_trial() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");

        let trial_stream = ResolvedAudioStream {
            url: "https://ws.stream.qqmusic.qq.com/RS02001.mp3?vkey=T".to_string(),
            file_ext: "mp3".to_string(),
            nominal_bitrate_kbps: 128,
            is_trial: true,
            ..Default::default()
        };
        let full_stream = ResolvedAudioStream {
            url: "https://ws.stream.qqmusic.qq.com/F000REAL.flac?vkey=F".to_string(),
            file_ext: "flac".to_string(),
            nominal_bitrate_kbps: 960,
            is_trial: false,
            ..Default::default()
        };

        // Step 1 returns trial; Step 3 hydrates real media_mid & song_type and finds full FLAC -> must return full!
        let ts = trial_stream.clone();
        let fs = full_stream.clone();
        let picked = rt
            .block_on(resolve_qq_stream_pipeline(
                true,
                "songMidA",
                move |mm, st| {
                    let t = ts.clone();
                    let f = fs.clone();
                    async move {
                        if mm == "realMediaMidB" && st == 111 {
                            Some(f)
                        } else {
                            Some(t)
                        }
                    }
                },
                |_mm, _st| async { None },
                || async { Some(("realMediaMidB".to_string(), 111)) },
                |_st| async { None },
            ))
            .expect("should resolve full stream after media_mid + song_type hydration");
        assert!(!picked.is_trial);
        assert_eq!(picked.url, full_stream.url);

        // When no step finds a full stream, return `best_trial_fallback`
        let ts2 = trial_stream.clone();
        let fallback = rt
            .block_on(resolve_qq_stream_pipeline(
                true,
                "songMidA",
                move |_mm, _st| {
                    let t = ts2.clone();
                    async move { Some(t) }
                },
                |_mm, _st| async { None },
                || async { None },
                |_st| async { None },
            ))
            .expect("should fall back to trial when no full stream exists");
        assert!(fallback.is_trial);
        assert_eq!(fallback.url, trial_stream.url);
    }

    #[test]
    fn test_qq_cookie_last_wins_and_wechat_wxuin_precedence() {
        let dup = parse_qq_cookie_auth("uin=12345; qm_keyst=OLD_EXPIRED; qm_keyst=NEW_VALID");
        assert_eq!(dup.keyst, "NEW_VALID");
        assert!(dup.normalized_cookie.contains("qm_keyst=NEW_VALID"));
        assert!(!dup.normalized_cookie.contains("OLD_EXPIRED"));

        let wx = parse_qq_cookie_auth(
            "o_cookie=999888777; tmeLoginType=1; wxuin=1152921504606846976; qm_keyst=W_X_TOKEN",
        );
        assert_eq!(wx.uin, "1152921504606846976");
        assert_eq!(wx.login_type, 1);
        assert!(wx.has_auth());
    }

    #[test]
    fn test_verify_account_profile_failures_and_auth_confirmation() {
        let authed = parse_qq_cookie_auth("uin=123456; qm_keyst=Q_H_L_TOKEN");
        let public_only = parse_qq_cookie_auth("uin=123456");

        // Offline / transport failures MUST return Err (never logged_in: true)
        assert!(evaluate_qq_account_profile(
            &authed,
            Err("network timeout".to_string()),
            Err("network timeout".to_string()),
        )
        .is_err());

        // musicu transport error with public legacy response cannot claim logged_in: true
        assert!(evaluate_qq_account_profile(
            &authed,
            Err("dns failure".to_string()),
            Ok(json!({"code": 0, "data": {"creator": {"nick": "PublicUser"}}})),
        )
        .is_err());

        // Public-only uin (no qm_keyst) MUST report logged_in: false
        let pub_prof = evaluate_qq_account_profile(
            &public_only,
            Ok(json!({
                "code": 0,
                "header": {"code": 0, "data": {"Info": {"BaseInfo": {"Name": "PublicNick"}}}}
            })),
            Ok(json!({"code": 0, "data": {"creator": {"nick": "PublicNick"}}})),
        )
        .expect("public profile Ok");
        assert!(!pub_prof.logged_in);

        // Expired/bogus qm_keyst (`vip_login.code == 1000`) MUST report logged_in: false
        let expired_prof = evaluate_qq_account_profile(
            &authed,
            Ok(json!({
                "code": 0,
                "header": {"code": 0, "data": {"Info": {"BaseInfo": {"Name": "Alice"}}}},
                "vip_login": {"code": 1000}
            })),
            Ok(json!({"code": 1000})),
        )
        .expect("expired profile Ok");
        assert!(!expired_prof.logged_in);
        assert!(!expired_prof.is_vip);

        // Confirmed authenticated response reports logged_in: true
        let ok_prof = evaluate_qq_account_profile(
            &authed,
            Ok(json!({
                "code": 0,
                "header": {"code": 0, "data": {"Info": {"BaseInfo": {"Name": "Alice", "EncryptedUin": "e123"}}}},
                "vip_v2": {"code": 0, "data": {"v_vip_info": [{"vip": 1, "vip_level": 6}]}},
                "vip_login": {"code": 0, "data": {"vip": 1, "uin": 123456}}
            })),
            Ok(json!({"code": 0})),
        )
        .expect("confirmed auth Ok");
        assert!(ok_prof.logged_in);
        assert!(ok_prof.is_vip);
        assert_eq!(ok_prof.nickname, "Alice");
    }

    #[test]
    fn test_offset_pagination_advances_by_raw_len_not_added() {
        use std::sync::{Arc, Mutex};

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");

        let make_tr = |idx: usize| AgentTrackInput {
            id: format!("qq:MID{idx:04}"),
            name: format!("Track {idx}"),
            ..Default::default()
        };

        // Page 1: server caps page size at 50 (< 100) and 2 entries were unparseable -> raw_count=50, tracks=48
        let first_page = QqPlaylistPage {
            tracks: (0..48).map(make_tr).collect(),
            total_song_num: Some(120),
            raw_count: 50,
        };
        let requested_offsets: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
        let req_clone = requested_offsets.clone();

        let all = rt.block_on(paginate_qq_offset_pages_with_fetcher(
            first_page,
            300,
            16,
            move |offset| {
                let log = req_clone.clone();
                async move {
                    log.lock().unwrap().push(offset);
                    match offset {
                        50 => Ok(QqPlaylistPage {
                            tracks: (50..100).map(make_tr).collect(),
                            total_song_num: Some(120),
                            raw_count: 50,
                        }),
                        100 => Ok(QqPlaylistPage {
                            tracks: (100..120).map(make_tr).collect(),
                            total_song_num: Some(120),
                            raw_count: 20,
                        }),
                        _ => Ok(QqPlaylistPage::default()),
                    }
                }
            },
        ));

        assert_eq!(*requested_offsets.lock().unwrap(), vec![50, 100]);
        assert_eq!(all.len(), 118);
    }

    #[test]
    fn test_strip_html_em_tags_preserves_angle_bracketed_titles() {
        assert_eq!(strip_html_em_tags("&lt;你的名字。&gt;"), "<你的名字。>");
        assert_eq!(
            strip_html_em_tags("<em>&lt;你的名字。&gt;</em> 主题曲"),
            "<你的名字。> 主题曲"
        );
        assert_eq!(strip_html_em_tags("<你的名字。>"), "<你的名字。>");
        assert_eq!(
            strip_html_em_tags("<em>晴天</em> &amp;lt;Live&amp;gt;"),
            "晴天 &lt;Live&gt;"
        );
    }

    #[test]
    fn test_user_playlists_includes_liked_when_legacy_mymusic_id_is_zero() {
        let auth = parse_qq_cookie_auth("uin=123456; qm_keyst=Q_H_L_TOKEN");
        let legacy = json!({
            "data": {
                "mymusic": [{ "id": 0, "num0": 25 }]
            }
        });
        let musicu = json!({
            "created": {
                "data": {
                    "v_playlist": [
                        { "dirId": 201, "tid": "0", "dirName": "我喜欢" },
                        { "dirId": 1, "tid": "8888", "dirName": "通勤歌单", "songNum": 12 }
                    ]
                }
            }
        });
        let (cards, _) = build_user_playlists_initial(&auth, &musicu, &legacy);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].title, "我喜欢 (QQ音乐)");
        assert_eq!(cards[0].kind, "qq-liked");
        assert_eq!(cards[0].id, "201");
        assert_eq!(cards[0].item_count, Some(25));
        assert_eq!(cards[1].id, "8888");
    }

    #[test]
    fn test_cookie_token_prefix_beats_stale_wechat_markers_and_additional_keys() {
        // Active QQ key (`Q_H_L_`) MUST force QQ login (tmeLoginType=2, QQ uin precedence)
        // even when stale WeChat browser cookies (`wxuin`, `wxopenid`, `wxrefresh_token`, `wxunionid`, `login_type=1`) exist.
        let qq_over_stale_wx = parse_qq_cookie_auth(
            "wxuin=1152921504606846976; wxopenid=ox_stale; wxrefresh_token=rt_stale; wxunionid=un_stale; login_type=1; uin=o088776655; qm_keyst=Q_H_L_ACTIVE_QQ; qqmusic_key=stale_old",
        );
        assert_eq!(qq_over_stale_wx.login_type, 2);
        assert_eq!(qq_over_stale_wx.uin, "88776655");
        assert_eq!(qq_over_stale_wx.keyst, "Q_H_L_ACTIVE_QQ");
        assert!(qq_over_stale_wx
            .normalized_cookie
            .contains("qm_keyst=Q_H_L_ACTIVE_QQ"));
        assert!(qq_over_stale_wx
            .normalized_cookie
            .contains("qqmusic_key=Q_H_L_ACTIVE_QQ"));
        assert!(!qq_over_stale_wx.normalized_cookie.contains("stale_old"));
        assert!(qq_over_stale_wx.normalized_cookie.contains("login_type=2"));

        // Active WeChat key (`W_X_`) MUST force WeChat login (tmeLoginType=1, wxuin precedence)
        let wx_over_stale_qq = parse_qq_cookie_auth(
            "uin=o0123456; login_type=2; wxuin=1152921504606846976; qqmusic_key=W_X_ACTIVE_WX; qm_keyst=",
        );
        assert_eq!(wx_over_stale_qq.login_type, 1);
        assert_eq!(wx_over_stale_qq.uin, "1152921504606846976");
        assert_eq!(wx_over_stale_qq.keyst, "W_X_ACTIVE_WX");
        assert!(wx_over_stale_qq
            .normalized_cookie
            .contains("qm_keyst=W_X_ACTIVE_WX"));
        assert!(wx_over_stale_qq
            .normalized_cookie
            .contains("qqmusic_key=W_X_ACTIVE_WX"));

        // Additional valid keys (`musicid`, `str_musicid`, `qqmusic_uin`, `musickey`, `psrf_qqaccess_token`)
        let from_musicid = parse_qq_cookie_auth(
            "musicid=99887766; musickey=Q_H_L_FROM_LOGIN; psrf_qqaccess_token=TOK123",
        );
        assert_eq!(from_musicid.uin, "99887766");
        assert_eq!(from_musicid.keyst, "Q_H_L_FROM_LOGIN");
        assert_eq!(from_musicid.login_type, 2);
        assert!(from_musicid.has_auth());
        assert!(from_musicid.normalized_cookie.contains("uin=99887766"));
        assert!(from_musicid
            .normalized_cookie
            .contains("psrf_qqaccess_token=TOK123"));

        let from_str_musicid =
            parse_qq_cookie_auth("str_musicid=1152921504606846977; musickey=W_X_FROM_API");
        assert_eq!(from_str_musicid.uin, "1152921504606846977");
        assert_eq!(from_str_musicid.login_type, 1);

        let from_qqmusic_uin =
            parse_qq_cookie_auth("qqmusic_uin=o00776655; qqmusic_key=Q_H_L_KEY2");
        assert_eq!(from_qqmusic_uin.uin, "776655");
        assert_eq!(from_qqmusic_uin.keyst, "Q_H_L_KEY2");

        // Non-digit `euin` fallback preserved instead of wiping `uin` to empty / "0"
        let euin_only = parse_qq_cookie_auth("uin=0; euin=7eoP7e4koi4qNn**; qm_keyst=Q_H_L_EUIN");
        assert_eq!(euin_only.uin, "7eoP7e4koi4qNn**");
        assert_eq!(euin_only.encrypt_uin, "7eoP7e4koi4qNn**");
        assert!(euin_only.has_auth());
    }

    #[test]
    fn test_inspect_qq_cookie_and_verify_rejects_missing_keyst() {
        // Typical `document.cookie` paste: has `uin` & `euin`, missing HttpOnly `qm_keyst`/`qqmusic_key`
        let doc_cookie = "pgv_pvid=123; uin=o012345678; euin=7eoP7e4koi4qNn**; ts_uid=999";
        let diag = inspect_qq_cookie(doc_cookie);
        assert_eq!(
            diag,
            QQCookieDiag {
                has_uin: true,
                has_keyst: false,
                is_wechat: false,
            }
        );

        let wx_full = inspect_qq_cookie("wxuin=1152921504606846976; qm_keyst=W_X_OK");
        assert_eq!(
            wx_full,
            QQCookieDiag {
                has_uin: true,
                has_keyst: true,
                is_wechat: true,
            }
        );

        let empty = inspect_qq_cookie("   ");
        assert_eq!(empty, QQCookieDiag::default());

        // `verify_account_profile` MUST return `logged_in: false` immediately when `qm_keyst` is absent
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let prof = rt
            .block_on(verify_account_profile(doc_cookie))
            .expect("missing keyst returns Ok(logged_in=false)");
        assert!(!prof.logged_in);
        assert!(prof.message.contains("qm_keyst"));
    }

    #[test]
    fn test_web_comm_payload_and_song_type_forwarding() {
        let auth = parse_qq_cookie_auth("uin=12345678; qm_keyst=Q_H_L_WEB");
        let comm = build_qq_web_comm(&auth, 24, "9876543210");
        assert_eq!(comm["ct"], 24);
        assert_eq!(comm["cv"], 0);
        assert_eq!(comm["format"], "json");
        assert_eq!(comm["platform"], "yqq");
        assert_eq!(comm["tmeAppID"], "qqmusic");
        assert_eq!(comm["guid"], "9876543210");
        assert_eq!(comm["uin"], "12345678");
        assert_eq!(comm["qq"], "12345678");
        assert_eq!(comm["authst"], "Q_H_L_WEB");
        assert_eq!(comm["tmeLoginType"], 2);
        // Must NEVER contain Android Lite fields
        assert!(comm.get("os_ver").is_none());
        assert!(comm.get("phonetype").is_none());
        assert_ne!(comm["tmeAppID"], "qqmusiclight");

        let alt_comm = build_qq_web_comm(&auth, 19, "9876543210");
        assert_eq!(alt_comm["ct"], 19);
        assert_eq!(alt_comm["platform"], "yqq");

        // Verify `song_type` forwarding in batched & default Stage 4 payloads
        let chain = QQQuality::Mp3_128.fallback_chain();
        let batch = build_vkey_batch_payload(
            "music.vkey.GetVkey",
            "UrlGetVkey",
            "001SongMid",
            "002MediaMid",
            111,
            chain,
            "12345678",
            "9876543210",
        );
        let songtypes = batch
            .pointer("/req_0/param/songtype")
            .and_then(Value::as_array)
            .expect("songtype array");
        assert_eq!(songtypes.len(), chain.len());
        assert!(songtypes.iter().all(|v| v.as_i64() == Some(111)));

        let stage4 = build_vkey_default_payload("001SongMid", 5, "12345678", "9876543210");
        assert_eq!(stage4.pointer("/req_0/param/songtype/0"), Some(&json!(5)));

        // Verify Stage 4 receives hydrated `song_type` inside `resolve_qq_stream_pipeline`
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let observed_stage4_type = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(-1));
        let obs_clone = observed_stage4_type.clone();
        let _ = rt.block_on(resolve_qq_stream_pipeline(
            true,
            "001SongMid",
            |_mm, _st| async { None },
            |_mm, _st| async { None },
            || async { Some(("001SongMid".to_string(), 5)) },
            move |st| {
                let c = obs_clone.clone();
                async move {
                    c.store(st, std::sync::atomic::Ordering::SeqCst);
                    None
                }
            },
        ));
        assert_eq!(
            observed_stage4_type.load(std::sync::atomic::Ordering::SeqCst),
            5
        );
    }

    #[test]
    fn test_vkey_c600_o600_o800_parsing_and_tryend_semantics() {
        // C600 192k M4A
        let c600_resp = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {"filename": "C600002Test.m4a", "purl": "C600002Test.m4a?vkey=C600OK", "result": 0}
                    ]
                }
            }
        });
        let s_c600 = parse_qq_vkey_batch_response(
            &c600_resp,
            QQQuality::M4a.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("C600 parsed");
        assert_eq!(s_c600.file_ext, "m4a");
        assert_eq!(s_c600.codec, "aac");
        assert_eq!(s_c600.nominal_bitrate_kbps, 192);
        assert_eq!(s_c600.quality_label, "M4A 192k");
        assert!(!s_c600.is_trial);

        // O800 320k OGG
        let o800_resp = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {"filename": "O800002Test.ogg", "purl": "O800002Test.ogg?vkey=O800OK", "result": 0}
                    ]
                }
            }
        });
        let s_o800 = parse_qq_vkey_batch_response(
            &o800_resp,
            QQQuality::Mp3_320.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("O800 parsed");
        assert_eq!(s_o800.file_ext, "ogg");
        assert_eq!(s_o800.codec, "ogg");
        assert_eq!(s_o800.nominal_bitrate_kbps, 320);
        assert_eq!(s_o800.quality_label, "HQ 320k OGG");
        assert!(!s_o800.is_trial);

        // O600 192k OGG
        let o600_resp = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {"filename": "O600002Test.ogg", "purl": "O600002Test.ogg?vkey=O600OK", "result": 0}
                    ]
                }
            }
        });
        let s_o600 = parse_qq_vkey_batch_response(
            &o600_resp,
            QQQuality::Mp3_128.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("O600 parsed");
        assert_eq!(s_o600.file_ext, "ogg");
        assert_eq!(s_o600.codec, "ogg");
        assert_eq!(s_o600.nominal_bitrate_kbps, 192);
        assert_eq!(s_o600.quality_label, "标准 192k OGG");
        assert!(!s_o600.is_trial);

        // Full FLAC track carrying chorus preview metadata (`trybegin`/`tryend > 0`) WITHOUT RS02/trial
        // stream marker MUST NOT be misclassified as a trial clip!
        let full_with_tryend = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {
                            "filename": "F000002Test.flac",
                            "purl": "F000002Test.flac?vkey=FULL_VIP",
                            "result": 0,
                            "trybegin": 45000,
                            "tryend": 75000
                        }
                    ]
                }
            }
        });
        let s_full = parse_qq_vkey_batch_response(
            &full_with_tryend,
            QQQuality::Flac.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("full FLAC with tryend metadata parsed");
        assert!(!s_full.is_trial);
        assert_eq!(s_full.trial_start_ms, None);
        assert_eq!(s_full.trial_end_ms, None);
        assert!(!s_full.quality_label.contains("试听"));
    }

    #[test]
    fn test_stream_failure_diagnostic_messages_are_distinct_and_truthful() {
        let valid_ck = "uin=123456; qm_keyst=Q_H_L_VALID";
        let valid_auth = parse_qq_cookie_auth(valid_ck);
        let no_key_ck = "uin=123456; euin=7eoP**";
        let no_key_auth = parse_qq_cookie_auth(no_key_ck);

        // 1. No cookie configured
        let mut diag_guest = QQVkeyAttemptDiag::default();
        diag_guest.record_vkey_response("s1", "001", &json!({"req_0": {"code": 1000, "data": {"midurlinfo": []}}}));
        let msg_guest = format_qq_stream_failure_message(None, &QQCookieAuth::default(), &diag_guest);
        assert!(msg_guest.contains("扫码登录") && msg_guest.contains("Cookie"));

        // 2. Cookie present but missing qm_keyst (`document.cookie`)
        let msg_missing_key = format_qq_stream_failure_message(Some(no_key_ck), &no_key_auth, &diag_guest);
        assert!(msg_missing_key.contains("document.cookie") && msg_missing_key.contains("qm_keyst"));

        // 3. Expired session (`code == 1000`)
        let mut diag_expired = QQVkeyAttemptDiag::default();
        diag_expired.record_vkey_response("s1", "001", &json!({"req_0": {"code": 1000, "data": {"midurlinfo": []}}}));
        let msg_expired = format_qq_stream_failure_message(Some(valid_ck), &valid_auth, &diag_expired);
        assert!(msg_expired.contains("过期") || msg_expired.contains("失效"));
        assert!(msg_expired.contains("1000"));

        // 4a. Valid cookie, encrypted-only rejected
        let mut diag_enc = QQVkeyAttemptDiag::default();
        diag_enc.record_vkey_response(
            "s1",
            "001",
            &json!({"req_0": {"code": 0, "data": {"midurlinfo": [{"filename": "F0M0001.mflac", "purl": "F0M0001.mflac?vkey=X", "result": 0}]}}}),
        );
        let msg_enc = format_qq_stream_failure_message(Some(valid_ck), &valid_auth, &diag_enc);
        assert!(msg_enc.contains("加密") && msg_enc.contains("明文"));

        // 4b. Valid cookie, `result == 104003`
        let mut diag_104003 = QQVkeyAttemptDiag::default();
        diag_104003.record_vkey_response(
            "s1",
            "001",
            &json!({"req_0": {"code": 0, "data": {"midurlinfo": [{"filename": "F000001.flac", "purl": "", "result": 104003}]}}}),
        );
        let msg_104003 = format_qq_stream_failure_message(Some(valid_ck), &valid_auth, &diag_104003);
        assert!(msg_104003.contains("104003") && msg_104003.contains("明文"));

        // 5a. Gateway `104009`
        let mut diag_gw = QQVkeyAttemptDiag::default();
        diag_gw.record_vkey_response(
            "s1",
            "001",
            &json!({"req_0": {"code": 104009, "data": {"retcode": 104009, "midurlinfo": []}}}),
        );
        let msg_gw = format_qq_stream_failure_message(Some(valid_ck), &valid_auth, &diag_gw);
        assert!(msg_gw.contains("104009") && msg_gw.contains("网关"));

        // 5b. Pure transport failure
        let mut diag_net = QQVkeyAttemptDiag::default();
        diag_net.record_transport_error("s1", "001", "connection timed out".to_string());
        let msg_net = format_qq_stream_failure_message(Some(valid_ck), &valid_auth, &diag_net);
        assert!(msg_net.contains("网络") && msg_net.contains("connection timed out"));

        // Verify all key buckets are distinct
        let unique: HashSet<&str> = [
            msg_guest.as_str(),
            msg_missing_key.as_str(),
            msg_expired.as_str(),
            msg_enc.as_str(),
            msg_104003.as_str(),
            msg_gw.as_str(),
            msg_net.as_str(),
        ]
        .into_iter()
        .collect();
        assert_eq!(unique.len(), 7);
    }

    #[test]
    fn test_qq_qr_ptqrtoken_ptuicb_oauth_code_and_wechat_parsers() {
        // hash33(qrsig) seeded at 0 — hand-checked scalar vector + 128-char hex qrsig vector
        assert_eq!(compute_qq_ptqrtoken(""), 0);
        assert_eq!(compute_qq_ptqrtoken("abc"), ((97u64 * 33 + 98) * 33 + 99) & 0x7fff_ffff);
        assert_eq!(
            compute_qq_ptqrtoken("2ff8f72c970ec75b6bf9f0b472f88a73f3c10b4dbaddc436c035d897e1300943016191883116bb8009cfe386ed8a4d68921b79081095aa8b693ed828b2b829e1"),
            1473292627
        );

        // ptuiCB parsing across all QR login states (66/67/65/68/0)
        let cb66 = parse_ptui_cb("ptuiCB('66','0','','0','二维码未失效。', '')").expect("cb66");
        assert_eq!(cb66.code, "66");
        assert_eq!(cb66.message, "二维码未失效。");

        let cb67 = parse_ptui_cb("ptuiCB('67','0','','0','二维码认证中。', '')").expect("cb67");
        assert_eq!(cb67.code, "67");

        let cb65 = parse_ptui_cb("ptuiCB('65','0','','0','二维码已失效。', '')").expect("cb65");
        assert_eq!(cb65.code, "65");

        let cb0 = parse_ptui_cb(
            "ptuiCB('0','0','https://ssl.ptlogin2.graph.qq.com/check_sig?pttype=1&uin=12345','0','登录成功！', 'Alice, \\'Pro\\'')",
        )
        .expect("cb0");
        assert_eq!(cb0.code, "0");
        assert_eq!(
            cb0.jump_url,
            "https://ssl.ptlogin2.graph.qq.com/check_sig?pttype=1&uin=12345"
        );
        assert_eq!(cb0.nickname, "Alice, 'Pro'");

        // OAuth2 `code` extraction from redirect Location, fragment, and HTML/JS body
        assert_eq!(
            extract_qq_oauth_code(
                "https://y.qq.com/portal/wx_redirect.html?login_type=1&surl=https%3A%2F%2Fy.qq.com%2F&code=A1B2C3D4E5F6&state=state"
            )
            .as_deref(),
            Some("A1B2C3D4E5F6")
        );
        assert_eq!(
            extract_qq_oauth_code(
                "<script>location.href='https://y.qq.com/portal/wx_redirect.html?login_type=1&code=XYZ987654&state=state';</script>"
            )
            .as_deref(),
            Some("XYZ987654")
        );
        assert_eq!(extract_qq_oauth_code("https://y.qq.com/portal/wx_redirect.html?code="), None);

        // Auth redirect allowlist rejects untrusted domains, raw IPs, and non-HTTP schemes
        assert!(sanitize_qq_auth_url("https://ssl.ptlogin2.graph.qq.com/check_sig?a=1").is_some());
        assert!(sanitize_qq_auth_url("http://ptlogin2.graph.qq.com/check_sig?a=1")
            .is_some_and(|u| u.starts_with("https://")));
        assert!(sanitize_qq_auth_url("https://evil.example.com/steal").is_none());
        assert!(sanitize_qq_auth_url("https://127.0.0.1/check_sig").is_none());

        // WeChat QR HTML uuid + long-poll script parser
        let wx_html = r#"<img class="qrcode" src="/connect/qrcode/0313jLg90Q5m1w3L" />"#;
        assert_eq!(
            parse_wx_qrconnect_uuid(wx_html).as_deref(),
            Some("0313jLg90Q5m1w3L")
        );
        assert_eq!(
            parse_wx_qr_poll_script("window.wx_errcode=408;window.wx_code='';"),
            Some((408, String::new()))
        );
        assert_eq!(
            parse_wx_qr_poll_script("window.wx_errcode=404;window.wx_code='';"),
            Some((404, String::new()))
        );
        assert_eq!(
            parse_wx_qr_poll_script("window.wx_errcode=405;window.wx_code='041WxCode999';"),
            Some((405, "041WxCode999".to_string()))
        );

        // Login exchange cookie assembly for QQ & WeChat
        let (qq_ck, qq_nick) = build_qq_login_cookie_from_exchange(
            QQQrLoginMode::QQ,
            &[],
            &json!({
                "str_musicid": "55667788",
                "musickey": "Q_H_L_EXCHANGE_OK",
                "encryptUin": "7eoP7e4k**",
                "nick": "QQUser"
            }),
        );
        assert_eq!(qq_nick.as_deref(), Some("QQUser"));
        let qq_parsed = parse_qq_cookie_auth(&qq_ck);
        assert!(qq_parsed.has_auth());
        assert_eq!(qq_parsed.uin, "55667788");
        assert_eq!(qq_parsed.login_type, 2);
        assert!(qq_ck.contains("qm_keyst=Q_H_L_EXCHANGE_OK"));
        assert!(qq_ck.contains("qqmusic_key=Q_H_L_EXCHANGE_OK"));

        let (wx_ck, wx_nick) = build_qq_login_cookie_from_exchange(
            QQQrLoginMode::WeChat,
            &[],
            &json!({
                "str_musicid": "1152921504606846976",
                "musickey": "W_X_EXCHANGE_OK",
                "encryptUin": "oK6k**",
                "openid": "ox_id",
                "unionid": "un_id",
                "nick": "WeChatUser"
            }),
        );
        assert_eq!(wx_nick.as_deref(), Some("WeChatUser"));
        let wx_parsed = parse_qq_cookie_auth(&wx_ck);
        assert!(wx_parsed.has_auth());
        assert_eq!(wx_parsed.uin, "1152921504606846976");
        assert_eq!(wx_parsed.login_type, 1);
    }

    #[test]
    fn test_qq_gtk_pair_across_qq_wechat_and_skey_cookies() {
        // QQ web cookie carrying BOTH `p_skey` and `qm_keyst`
        let qq_both = parse_qq_cookie_auth(
            "uin=o012345678; p_skey=PSKEY_VAL_1; skey=@SKEY_OLD; qm_keyst=Q_H_L_MODERN_9",
        );
        let (leg_qq, new_qq) = compute_qq_gtk_pair(&qq_both);
        assert_eq!(leg_qq, compute_qq_gtk("PSKEY_VAL_1"));
        assert_eq!(new_qq, compute_qq_gtk("Q_H_L_MODERN_9"));
        assert_ne!(leg_qq, new_qq);

        // WeChat / QR login cookie WITHOUT `p_skey`/`skey`: BOTH tokens must derive from `qqmusic_key`/`qm_keyst`
        let wx_only = parse_qq_cookie_auth(
            "wxuin=o1152921504606846976; qqmusic_key=W_X_QR_TOKEN; p_skey=deleted",
        );
        assert_eq!(wx_only.uin, "1152921504606846976");
        assert!(wx_only.p_skey.is_empty());
        let (leg_wx, new_wx) = compute_qq_gtk_pair(&wx_only);
        assert_eq!(leg_wx, compute_qq_gtk("W_X_QR_TOKEN"));
        assert_eq!(new_wx, compute_qq_gtk("W_X_QR_TOKEN"));

        // Cookie with only `skey` fallback
        let skey_only = parse_qq_cookie_auth("uin=10086; skey=@abcDEF123");
        let (leg_s, new_s) = compute_qq_gtk_pair(&skey_only);
        assert_eq!(leg_s, compute_qq_gtk("@abcDEF123"));
        assert_eq!(new_s, compute_qq_gtk("@abcDEF123"));
    }

    #[test]
    fn test_qq_playlist_write_payloads_and_dir_id_resolution_cache() {
        let qq_auth = parse_qq_cookie_auth(
            "uin=o088776655; p_skey=PSKEY_DEMO; qm_keyst=Q_H_L_DEMO_WRITE",
        );
        let (legacy_gtk, new_gtk) = compute_qq_gtk_pair(&qq_auth);

        // 1. `musicu.fcg` PlaylistDetailWrite payload with numeric songId + songMid + songType
        let refs = vec![
            QQWriteSongRef {
                song_id: 102065756,
                song_mid: "0039MnYb0qxYhV".to_string(),
                song_type: 13,
            },
            QQWriteSongRef {
                song_id: 500001234,
                song_mid: String::new(),
                song_type: 0,
            },
        ];
        let add_payload = build_qq_playlist_write_musicu_payload(12, 8812345678, &refs, true);
        assert_eq!(
            add_payload.pointer("/op/module"),
            Some(&json!("music.musicasset.PlaylistDetailWrite"))
        );
        assert_eq!(add_payload.pointer("/op/method"), Some(&json!("AddSonglist")));
        assert_eq!(add_payload.pointer("/op/param/dirId"), Some(&json!(12)));
        assert_eq!(add_payload.pointer("/op/param/tid"), Some(&json!(8812345678u64)));
        assert_eq!(add_payload.pointer("/op/param/bFmtUtf8"), Some(&json!(true)));
        assert_eq!(
            add_payload.pointer("/op/param/v_songInfo/0/songId"),
            Some(&json!(102065756u64))
        );
        assert_eq!(
            add_payload.pointer("/op/param/v_songInfo/0/songType"),
            Some(&json!(0))
        );
        assert_eq!(
            add_payload.pointer("/op/param/v_songInfo/0/songMid"),
            Some(&json!("0039MnYb0qxYhV"))
        );
        assert_eq!(
            add_payload.pointer("/op/param/v_songInfo/1/songId"),
            Some(&json!(500001234u64))
        );

        let del_payload = build_qq_playlist_write_musicu_payload(201, 0, &refs, false);
        assert_eq!(del_payload.pointer("/op/method"), Some(&json!("DelSonglist")));

        // 2. Legacy `fcg_music_add2songdir.fcg` form payload (songmid + typelist=13 + formsender=4 + utf8=1)
        let add_form = build_qq_add2songdir_form(&qq_auth, 12, &refs, legacy_gtk, new_gtk)
            .expect("add2songdir form");
        let add_map: HashMap<&str, String> = add_form.into_iter().collect();
        assert_eq!(add_map.get("dirid").map(String::as_str), Some("12"));
        assert_eq!(add_map.get("midlist").map(String::as_str), Some("0039MnYb0qxYhV"));
        assert_eq!(add_map.get("typelist").map(String::as_str), Some("13"));
        assert_eq!(add_map.get("formsender").map(String::as_str), Some("4"));
        assert_eq!(add_map.get("utf8").map(String::as_str), Some("1"));
        assert_eq!(add_map.get("g_tk").map(String::as_str), Some(legacy_gtk.to_string().as_str()));
        assert_eq!(
            add_map.get("g_tk_new_20200303").map(String::as_str),
            Some(new_gtk.to_string().as_str())
        );

        // 3. Legacy `fcg_music_delbatchsong.fcg` form payload (numeric songIds + types=3)
        let del_form = build_qq_delbatchsong_form(&qq_auth, 201, &refs, legacy_gtk, new_gtk)
            .expect("delbatchsong form");
        let del_map: HashMap<&str, String> = del_form.into_iter().collect();
        assert_eq!(del_map.get("dirid").map(String::as_str), Some("201"));
        assert_eq!(
            del_map.get("ids").map(String::as_str),
            Some("102065756,500001234")
        );
        assert_eq!(del_map.get("types").map(String::as_str), Some("3,3"));

        // 4. `tid -> dirId` & read-only collected playlist extraction + resolution
        let musicu_pl = json!({
            "created": {
                "data": {
                    "v_playlist": [
                        { "dirId": 201, "tid": "9000000201", "dirName": "我喜欢" },
                        { "dirId": 7, "tid": "9000000777", "dirName": "深夜单曲循环" }
                    ]
                }
            },
            "faved": {
                "data": {
                    "v_list": [
                        { "tid": "9000009999", "name": "别人创建的歌单" }
                    ]
                }
            }
        });
        let legacy_pl = json!({
            "data": {
                "mymusic": [{ "id": 9000000201u64, "num0": 42 }],
                "mydiss": {
                    "list": [{ "dissid": 9000000888u64, "dirid": 9 }]
                }
            }
        });
        record_user_playlist_dir_mappings("88776655", &musicu_pl, &legacy_pl);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        // Calling with `dir_id = 0, tid = 9000000777` (exact app_ui.rs call shape) resolves `dirId = 7`!
        let (d1, t1) = rt
            .block_on(resolve_writable_playlist_target(0, 9000000777, &qq_auth))
            .expect("resolve created playlist dirId");
        assert_eq!((d1, t1), (7, 9000000777));

        // Calling with `dir_id = 0, tid = 9000000201` (Liked Songs tid) resolves `dirId = 201`!
        let (d2, t2) = rt
            .block_on(resolve_writable_playlist_target(0, 9000000201, &qq_auth))
            .expect("resolve liked playlist dirId");
        assert_eq!((d2, t2), (201, 9000000201));

        // Calling with `dir_id = 0, tid = 9000000888` (legacy mydiss) resolves `dirId = 9`!
        let (d3, t3) = rt
            .block_on(resolve_writable_playlist_target(0, 9000000888, &qq_auth))
            .expect("resolve legacy mydiss dirId");
        assert_eq!((d3, t3), (9, 9000000888));

        // Collected (read-only) playlist MUST fail cleanly with an explicit Chinese diagnostic!
        let ro_err = rt
            .block_on(resolve_writable_playlist_target(0, 9000009999, &qq_auth))
            .expect_err("read-only collected playlist must error");
        assert!(ro_err.contains("收藏歌单") && ro_err.contains("只读"));

        // Foreign-backend track IDs MUST be rejected cleanly before any network request
        assert!(is_qq_foreign_track_id("ne:185811"));
        assert!(is_qq_foreign_track_id("local:abc123"));
        assert!(is_qq_foreign_track_id("bili:BV1xx411c7mD"));
        assert!(!is_qq_foreign_track_id("qq:0039MnYb0qxYhV"));
        assert!(!is_qq_foreign_track_id("0039MnYb0qxYhV"));
        let foreign_err = rt
            .block_on(add_or_remove_playlist_tracks(
                201,
                0,
                &["local:deadbeef".to_string()],
                true,
                "uin=88776655; qm_keyst=Q_H_L_DEMO_WRITE",
            ))
            .expect_err("foreign track id must fail fast");
        assert!(foreign_err.contains("非 QQ 音乐曲源"));
    }

    #[test]
    fn test_qq_playlist_write_response_parsers_json_jsonp_duplicate_and_auth_expired() {
        // 1. musicu.fcg success
        assert_eq!(
            parse_qq_playlist_write_musicu_response(
                &json!({"code": 0, "op": {"code": 0, "data": {"code": 0}}}),
                true
            ),
            QQWriteOutcome::Success
        );

        // 2. musicu.fcg duplicate (80092) treated as AlreadyExists on add, Rejected on remove
        assert_eq!(
            parse_qq_playlist_write_musicu_response(
                &json!({"code": 0, "op": {"code": 0, "data": {"code": 80092, "msg": "song already exists"}}}),
                true
            ),
            QQWriteOutcome::AlreadyExists
        );
        assert!(matches!(
            parse_qq_playlist_write_musicu_response(
                &json!({"code": 0, "op": {"code": 0, "data": {"code": 80092}}}),
                false
            ),
            QQWriteOutcome::Rejected { data_code: 80092, .. }
        ));

        // 3. musicu.fcg auth expired (code=1000 / 2000)
        let expired = parse_qq_playlist_write_musicu_response(
            &json!({"code": 0, "op": {"code": 1000, "msg": "not login"}}),
            true,
        );
        assert!(matches!(expired, QQWriteOutcome::AuthExpired { code: 1000, .. }));
        let expired_msg = format_qq_write_error(&expired, true);
        assert!(expired_msg.contains("登录态已过期") && expired_msg.contains("1000"));

        // 4. musicu.fcg 80105 diagnostic clarity
        let rej_80105 = parse_qq_playlist_write_musicu_response(
            &json!({"code": 0, "op": {"code": 0, "data": {"code": 80105}}}),
            true,
        );
        assert!(matches!(
            rej_80105,
            QQWriteOutcome::Rejected { data_code: 80105, .. }
        ));
        let msg_80105 = format_qq_write_error(&rej_80105, true);
        assert!(msg_80105.contains("80105"));

        // 5. Legacy CGI plain JSON, JSONP wrapper, and HTML frameElement callback
        assert_eq!(
            parse_qq_legacy_write_response(r#"{"code":0,"subcode":0,"msg":"成功"}"#, true),
            QQWriteOutcome::Success
        );
        assert_eq!(
            parse_qq_legacy_write_response(
                r#"MusicJsonCallback({"code":2,"subcode":200105,"msg":"该歌曲已存在于歌单中"});"#,
                true
            ),
            QQWriteOutcome::AlreadyExists
        );
        assert_eq!(
            parse_qq_legacy_write_response(
                r#"<html><body><script>document.domain="qq.com";frameElement.callback({"code":0,"msg":"ok"});</script></body></html>"#,
                true
            ),
            QQWriteOutcome::Success
        );
        assert!(matches!(
            parse_qq_legacy_write_response(r#"callback({"code":1000,"msg":"请先登录"})"#, true),
            QQWriteOutcome::AuthExpired { code: 1000, .. }
        ));
        assert!(matches!(
            parse_qq_legacy_write_response("   ", true),
            QQWriteOutcome::Rejected { code: -1, .. }
        ));
    }
}
