use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/N20xDuli/AM-Light/releases/latest";
pub const GITHUB_RELEASES_LIST_API: &str =
    "https://api.github.com/repos/N20xDuli/AM-Light/releases?per_page=20";

/// Release channel selected by the user in Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    /// Official GitHub latest non-prerelease release (`vMAJOR.MINOR.PATCH`).
    #[default]
    Stable,
    /// Pre-releases (beta/rc or rolling `dev` builds) and newer stable releases.
    Prerelease,
}

impl UpdateChannel {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Stable => "稳定版",
            Self::Prerelease => "抢鲜体验",
        }
    }

    pub const fn status_fallback(self) -> &'static str {
        match self {
            Self::Stable => "GitHub Releases · 稳定版",
            Self::Prerelease => "GitHub Releases · 抢鲜体验",
        }
    }
}

/// Minimum byte length required for a valid Windows PE installer file (`MZ` header).
pub const MIN_PE_BYTES: u64 = 64;

const PENDING_MANIFEST_FILE: &str = "pending_update.json";
const POST_UPDATE_SUMMARY_FILE: &str = "just_updated_summary.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseUpdateInfo {
    pub version: String,
    pub tag: String,
    pub name: String,
    pub notes: String,
    pub installer_url: String,
    pub installer_name: String,
    #[serde(default)]
    pub expected_sha256: Option<String>,
    #[serde(default)]
    pub release_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUpdateManifest {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub installer_path: String,
    pub installer_name: String,
    #[serde(default)]
    pub expected_sha256: Option<String>,
    #[serde(default)]
    pub downloaded_at_unix: u64,
    /// How often startup has already launched this installer.
    #[serde(default)]
    pub startup_attempts: u32,
}

/// A declined UAC prompt or a broken installer leaves the old version in place. After this many
/// tries startup opens the app instead; updating from the update window still works.
const MAX_STARTUP_UPDATE_ATTEMPTS: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostUpdateSummary {
    pub version: String,
    pub notes: String,
    #[serde(default)]
    pub installed_at: String,
}

// ============================================================================
// Semver & Version Helpers
// ============================================================================

pub const BUILD_CHANNEL: &str = env!("AM_LIGHT_BUILD_CHANNEL");
pub const BUILD_TIME: &str = env!("AM_LIGHT_BUILD_TIME");
pub const BUILD_TAG: &str = env!("AM_LIGHT_BUILD_TAG");
pub const BUILD_NOTES: &str = env!("AM_LIGHT_BUILD_NOTES");

pub fn format_display_version(pkg_version: &str, build_channel: &str, build_time: &str) -> String {
    format_display_version_with_tag(pkg_version, build_channel, build_time, "")
}

pub fn format_display_version_with_tag(
    pkg_version: &str,
    build_channel: &str,
    build_time: &str,
    build_tag: &str,
) -> String {
    let ver = normalize_version(pkg_version);
    let tag = build_tag.trim().trim_start_matches('+').trim();
    let tag_suffix = if tag.is_empty() {
        String::new()
    } else {
        format!("+{tag}")
    };
    if build_channel.trim().eq_ignore_ascii_case("dev") {
        let ts = build_time.trim();
        if ts.is_empty() {
            format!("v{ver}-dev{tag_suffix}")
        } else {
            format!("v{ver}-dev{tag_suffix} ({ts})")
        }
    } else {
        format!("v{ver}{tag_suffix}")
    }
}

pub fn current_display_version() -> String {
    format_display_version_with_tag(
        env!("CARGO_PKG_VERSION"),
        BUILD_CHANNEL,
        BUILD_TIME,
        BUILD_TAG,
    )
}

pub fn current_build_notes() -> &'static str {
    BUILD_NOTES.trim()
}

pub fn current_window_title() -> String {
    let tag = BUILD_TAG.trim();
    let notes = BUILD_NOTES.trim();
    if tag.is_empty() && notes.is_empty() {
        return "AM Light".to_string();
    }
    let ver = current_display_version();
    if notes.is_empty() {
        format!("AM Light {ver}")
    } else {
        format!("AM Light {ver} — {notes}")
    }
}

pub fn normalize_version(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('v')
        .trim_start_matches('V')
        .trim()
        .to_string()
}

pub fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let cleaned = raw
        .trim()
        .trim_start_matches('v')
        .trim_start_matches('V')
        .split('-')
        .next()?
        .split('+')
        .next()?
        .trim();
    if cleaned.is_empty() {
        return None;
    }
    let mut parts = cleaned.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Parses an optional `-beta.N` / `-rc.N` / `-alpha.N` suffix into a comparable rank `(stage, num)`.
fn prerelease_rank(raw: &str) -> Option<(u8, u64)> {
    let trimmed = raw.trim();
    let (_, suffix) = trimmed.split_once('-')?;
    let suffix = suffix.split('+').next()?.split([' ', '(']).next()?.trim();
    if suffix.is_empty() {
        return None;
    }
    let lower = suffix.to_ascii_lowercase();
    let (stage_str, num_str) = match lower.split_once('.') {
        Some((s, n)) => (s, n),
        None => (lower.as_str(), "0"),
    };
    let stage = match stage_str {
        "dev" => 0,
        "alpha" => 1,
        "beta" => 2,
        "rc" => 3,
        _ => 1,
    };
    let num = num_str
        .split('.')
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    Some((stage, num))
}

/// Extracts a lexicographically comparable `YYYY-MM-DD HH:MM` timestamp from a build string or title.
pub fn extract_dev_build_timestamp(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() < 16 {
        return None;
    }
    for i in 0..=bytes.len() - 16 {
        let s = &bytes[i..i + 16];
        let is_ts = s[0..4].iter().all(|b| b.is_ascii_digit())
            && s[4] == b'-'
            && s[5..7].iter().all(|b| b.is_ascii_digit())
            && s[7] == b'-'
            && s[8..10].iter().all(|b| b.is_ascii_digit())
            && (s[10] == b' ' || s[10] == b'T')
            && s[11..13].iter().all(|b| b.is_ascii_digit())
            && s[13] == b':'
            && s[14..16].iter().all(|b| b.is_ascii_digit());
        if is_ts {
            let mut normalized = s.to_vec();
            normalized[10] = b' ';
            return String::from_utf8(normalized).ok();
        }
    }
    None
}

/// Extracts a `vMAJOR.MINOR.PATCH` prefix embedded inside a release title (e.g. `"AM Light v0.4.1-dev (2026-12-27 12:11)"`).
fn extract_embedded_semver(raw: &str) -> Option<(u32, u32, u32)> {
    for tok in raw.split(|c: char| c.is_whitespace() || c == '(' || c == ')') {
        let t = tok.trim();
        if t.starts_with('v') || t.starts_with('V') {
            if let Some(sv) = parse_semver(t) {
                return Some(sv);
            }
        }
    }
    parse_semver(raw)
}

/// Channel-aware update comparison supporting stable SemVer releases, `-alpha/-beta/-rc` pre-releases,
/// and rolling `dev` builds distinguished by their `YYYY-MM-DD HH:MM` build timestamp.
pub fn is_newer_version_for_channel(
    current_pkg_version: &str,
    current_build_channel: &str,
    current_build_time: &str,
    candidate_tag: &str,
    candidate_version: &str,
    channel: UpdateChannel,
) -> bool {
    if channel == UpdateChannel::Stable {
        return is_newer_version(current_pkg_version, candidate_tag)
            || is_newer_version(current_pkg_version, candidate_version);
    }
    let cur_is_dev = current_build_channel.trim().eq_ignore_ascii_case("dev");
    let cand_is_dev = candidate_tag.trim().eq_ignore_ascii_case("dev")
        || candidate_version.to_ascii_lowercase().contains("-dev");
    let cur_sv = parse_semver(current_pkg_version);
    let cand_sv = extract_embedded_semver(candidate_version)
        .or_else(|| parse_semver(candidate_tag));

    match (cur_sv, cand_sv) {
        (Some(cur), Some(cand)) => {
            if cand > cur {
                return true;
            }
            if cand < cur {
                return false;
            }
            if cand_is_dev {
                if !cur_is_dev {
                    return true;
                }
                let cur_ts = extract_dev_build_timestamp(current_build_time);
                let cand_ts = extract_dev_build_timestamp(candidate_version);
                return match (cur_ts, cand_ts) {
                    (Some(ct), Some(kt)) => kt > ct,
                    (None, Some(_)) => true,
                    _ => false,
                };
            }
            if cur_is_dev {
                return false;
            }
            match (prerelease_rank(current_pkg_version), prerelease_rank(candidate_version)) {
                (Some(cr), Some(kr)) => kr > cr,
                (Some(_), None) => true,
                (None, None) => false,
                (None, Some(_)) => false,
            }
        }
        _ => false,
    }
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ============================================================================
// Standard AppData / LocalAppData Paths
// ============================================================================

pub fn updates_dir() -> Option<PathBuf> {
    crate::paths::updates_dir()
}

pub fn pending_update_manifest_path() -> Option<PathBuf> {
    updates_dir().map(|d| d.join(PENDING_MANIFEST_FILE))
}

pub fn post_update_summary_path() -> Option<PathBuf> {
    crate::paths::post_update_summary_path(POST_UPDATE_SUMMARY_FILE)
}

pub fn app_settings_paths() -> Vec<PathBuf> {
    crate::paths::settings_v2_paths(false)
}

// ============================================================================
// Zero-Dependency Pure-Rust SHA-256 (FIPS 180-4) & PE Validation
// ============================================================================

struct Sha256Hasher {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Sha256Hasher {
    const H_INIT: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
        0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
        0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
        0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
        0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
        0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
        0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
        0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
        0xc671_78f2,
    ];

    fn new() -> Self {
        Self {
            state: Self::H_INIT,
            buf: [0u8; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    fn compress_block(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            let off = i * 4;
            w[i] = u32::from_be_bytes([
                block[off],
                block[off + 1],
                block[off + 2],
                block[off + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            if data.len() < need {
                self.buf[self.buf_len..self.buf_len + data.len()].copy_from_slice(data);
                self.buf_len += data.len();
                return;
            }
            self.buf[self.buf_len..64].copy_from_slice(&data[..need]);
            let block = self.buf;
            Self::compress_block(&mut self.state, &block);
            self.buf_len = 0;
            data = &data[need..];
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            Self::compress_block(&mut self.state, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            Self::compress_block(&mut self.state, &block);
            self.buf = [0u8; 64];
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        Self::compress_block(&mut self.state, &block);

        let mut out = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{word:08x}");
        }
        out
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256Hasher::new();
    h.update(bytes);
    h.finalize_hex()
}

fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("无法打开文件校验 SHA-256: {e}"))?;
    let mut h = Sha256Hasher::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("读取文件校验 SHA-256 失败: {e}"))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize_hex())
}

pub fn is_valid_pe_bytes(bytes: &[u8]) -> bool {
    (bytes.len() as u64) >= MIN_PE_BYTES && bytes[0] == b'M' && bytes[1] == b'Z'
}

pub fn is_valid_pe_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() < MIN_PE_BYTES {
        return false;
    }
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut hdr = [0u8; 2];
    f.read_exact(&mut hdr).is_ok() && hdr == *b"MZ"
}

fn normalize_sha256_digest(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .strip_prefix("sha256:")
        .or_else(|| raw.trim().strip_prefix("SHA256:"))
        .unwrap_or(raw.trim())
        .trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

pub fn verify_staged_installer(path: &Path, expected_sha256: Option<&str>) -> Result<(), String> {
    if !is_valid_pe_file(path) {
        return Err("安装包文件不存在或不是有效的 Windows 可执行文件 (PE/MZ)".to_string());
    }
    if let Some(exp_raw) = expected_sha256.filter(|s| !s.trim().is_empty()) {
        let exp = normalize_sha256_digest(exp_raw)
            .ok_or_else(|| "期望的 SHA-256 摘要格式无效".to_string())?;
        let actual = sha256_file_hex(path)?;
        if actual != exp {
            return Err(format!(
                "安装包 SHA-256 校验失败 (期望 {}, 实际 {})",
                &exp[..12],
                &actual[..12]
            ));
        }
    }
    Ok(())
}

// ============================================================================
// GitHub Release JSON & Checksum Parsing
// ============================================================================

fn find_hex64_in_str(s: &str) -> Option<String> {
    for tok in s.split(|c: char| !c.is_ascii_alphanumeric()) {
        if tok.len() == 64 && tok.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(tok.to_ascii_lowercase());
        }
    }
    None
}

fn mentions_non_setup_exe(line_lower: &str, installer_lower: &str) -> bool {
    if !installer_lower.is_empty() && line_lower.contains(installer_lower) {
        return false;
    }
    if line_lower.contains("am-light-setup") {
        return false;
    }
    line_lower.contains("am-light.exe")
}

/// Extracts an optional 64-char SHA-256 hex digest associated with the setup installer
/// from GitHub Release markdown notes without confusing it with `AM-Light.exe`.
pub fn extract_installer_sha256_from_body(body: &str, installer_name: &str) -> Option<String> {
    let lines: Vec<&str> = body.lines().collect();
    let inst_low = installer_name.trim().to_ascii_lowercase();

    // Pass 1: Same line mentions the exact installer filename.
    if !inst_low.is_empty() {
        for line in &lines {
            if line.to_ascii_lowercase().contains(&inst_low) {
                if let Some(hex) = find_hex64_in_str(line) {
                    return Some(hex);
                }
            }
        }
        // Pass 2: Line mentions exact installer filename; SHA-256 appears within the next 4 lines.
        for (idx, line) in lines.iter().enumerate() {
            if line.to_ascii_lowercase().contains(&inst_low) {
                for next in lines.iter().skip(idx + 1).take(4) {
                    let nl = next.to_ascii_lowercase();
                    if mentions_non_setup_exe(&nl, &inst_low) {
                        break;
                    }
                    if let Some(hex) = find_hex64_in_str(next) {
                        return Some(hex);
                    }
                }
            }
        }
    }

    // Pass 3: Line mentions `am-light-setup` (same line or within next 4 lines).
    for (idx, line) in lines.iter().enumerate() {
        let ll = line.to_ascii_lowercase();
        if ll.contains("am-light-setup") {
            if let Some(hex) = find_hex64_in_str(line) {
                return Some(hex);
            }
            for next in lines.iter().skip(idx + 1).take(4) {
                let nl = next.to_ascii_lowercase();
                if mentions_non_setup_exe(&nl, &inst_low) {
                    break;
                }
                if let Some(hex) = find_hex64_in_str(next) {
                    return Some(hex);
                }
            }
        }
    }

    // Pass 4: Fallback if body has exactly one SHA-256 line not tied to standalone AM-Light.exe.
    let mut sha_hits: Vec<String> = Vec::new();
    for line in &lines {
        let ll = line.to_ascii_lowercase();
        if (ll.contains("sha-256") || ll.contains("sha256"))
            && !mentions_non_setup_exe(&ll, &inst_low)
        {
            if let Some(hex) = find_hex64_in_str(line) {
                if !sha_hits.contains(&hex) {
                    sha_hits.push(hex);
                }
            }
        }
    }
    if sha_hits.len() == 1 {
        return sha_hits.into_iter().next();
    }
    None
}

pub fn parse_github_release_json(json: &Value) -> Result<ReleaseUpdateInfo, String> {
    parse_github_release_json_with_mode(json, false)
}

pub fn parse_github_release_json_for_channel(
    json: &Value,
    channel: UpdateChannel,
) -> Result<ReleaseUpdateInfo, String> {
    parse_github_release_json_with_mode(json, channel == UpdateChannel::Prerelease)
}

fn parse_github_release_json_with_mode(
    json: &Value,
    allow_prerelease_dev: bool,
) -> Result<ReleaseUpdateInfo, String> {
    let tag = json
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "GitHub Release 响应缺少 tag_name".to_string())?
        .to_string();
    let name = json
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&tag)
        .to_string();
    let is_rolling_dev = allow_prerelease_dev && tag.eq_ignore_ascii_case("dev");
    let version = if parse_semver(&tag).is_some() {
        normalize_version(&tag)
    } else if is_rolling_dev {
        let semver = extract_embedded_semver(&name)
            .map(|(ma, mi, pa)| format!("{ma}.{mi}.{pa}-dev"))
            .unwrap_or_else(|| "0.0.0-dev".to_string());
        let ts = extract_dev_build_timestamp(&name).or_else(|| {
            json.get("assets")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter()
                        .filter_map(|a| a.get("updated_at").and_then(Value::as_str))
                        .filter_map(extract_dev_build_timestamp)
                        .max()
                })
        });
        match ts {
            Some(ts) => format!("{semver} ({ts})"),
            None => semver,
        }
    } else {
        return Err(format!("无效的版本号标签: {tag}"));
    };
    let notes = json
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let release_url = json
        .get("html_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
        .map(str::to_string);

    let mut picked: Option<(u8, String, String, Option<String>)> = None;
    if let Some(assets) = json.get("assets").and_then(Value::as_array) {
        for asset in assets {
            let Some(aname) = asset
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(url) = asset
                .get("browser_download_url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| s.starts_with("https://"))
            else {
                continue;
            };
            let low = aname.to_ascii_lowercase();
            let priority = if low.starts_with("am-light-setup-") && low.ends_with("-x64.exe") {
                3u8
            } else if low.starts_with("am-light-setup") && low.ends_with(".exe") {
                2u8
            } else if low.contains("setup") && low.ends_with(".exe") {
                1u8
            } else {
                0u8
            };
            if priority > 0 && picked.as_ref().is_none_or(|(p, _, _, _)| priority > *p) {
                let asset_digest = asset
                    .get("digest")
                    .and_then(Value::as_str)
                    .and_then(normalize_sha256_digest);
                picked = Some((priority, aname.to_string(), url.to_string(), asset_digest));
            }
        }
    }

    let (installer_name, installer_url, asset_sha) = match picked {
        Some((_, n, u, d)) => (n, u, d),
        None => (String::new(), String::new(), None),
    };
    let expected_sha256 =
        asset_sha.or_else(|| extract_installer_sha256_from_body(&notes, &installer_name));

    Ok(ReleaseUpdateInfo {
        version,
        tag,
        name,
        notes,
        installer_url,
        installer_name,
        expected_sha256,
        release_url,
    })
}

/// A count, since a cancelled download may end after its replacement has started.
static DOWNLOADS_RUNNING: AtomicU64 = AtomicU64::new(0);

struct DownloadInProgressGuard;

impl DownloadInProgressGuard {
    fn acquire() -> Self {
        DOWNLOADS_RUNNING.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for DownloadInProgressGuard {
    fn drop(&mut self) {
        DOWNLOADS_RUNNING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Returns a single process-wide shared `reqwest::Client` reused across all updater HTTP calls.
pub fn shared_http_client() -> Result<std::sync::Arc<reqwest::Client>, String> {
    crate::http_client::updater_client()
}

fn cleanup_stale_updates_on_check_for_channel(info: &ReleaseUpdateInfo, channel: UpdateChannel) {
    if DOWNLOADS_RUNNING.load(Ordering::Acquire) > 0 {
        return;
    }
    let Some(dir) = updates_dir() else {
        return;
    };
    if !dir.is_dir() {
        return;
    }
    if is_newer_version_for_channel(
        env!("CARGO_PKG_VERSION"),
        BUILD_CHANNEL,
        BUILD_TIME,
        &info.tag,
        &info.version,
        channel,
    ) {
        let keep = sanitize_installer_filename(info);
        let _ = cleanup_stale_installers_in_dir(&dir, Some(&keep));
    } else {
        let manifest_path = dir.join(PENDING_MANIFEST_FILE);
        if let Ok(txt) = fs::read_to_string(&manifest_path) {
            if let Ok(manifest) = serde_json::from_str::<PendingUpdateManifest>(&txt) {
                if !is_newer_version_for_channel(
                    env!("CARGO_PKG_VERSION"),
                    BUILD_CHANNEL,
                    BUILD_TIME,
                    &manifest.tag,
                    &manifest.version,
                    channel,
                ) {
                    let _ = fs::remove_file(&manifest_path);
                }
            }
        }
        let _ = cleanup_stale_installers_in_dir(&dir, None);
    }
}

/// Picks the best release candidate from GitHub `/releases` array for the selected channel.
pub fn select_latest_release_from_list(
    json: &Value,
    channel: UpdateChannel,
) -> Result<ReleaseUpdateInfo, String> {
    let arr = json
        .as_array()
        .ok_or_else(|| "GitHub Releases 列表格式无效".to_string())?;
    let mut best: Option<ReleaseUpdateInfo> = None;
    for entry in arr {
        if entry.get("draft").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let is_pre = entry
            .get("prerelease")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if channel == UpdateChannel::Stable && is_pre {
            continue;
        }
        let Ok(cand) = parse_github_release_json_for_channel(entry, channel) else {
            continue;
        };
        let replace = match &best {
            None => true,
            Some(cur) => {
                let cur_is_dev = cur.tag.eq_ignore_ascii_case("dev");
                is_newer_version_for_channel(
                    &cur.version,
                    if cur_is_dev { "dev" } else { "stable" },
                    &cur.version,
                    &cand.tag,
                    &cand.version,
                    channel,
                )
            }
        };
        if replace {
            best = Some(cand);
        }
    }
    best.ok_or_else(|| match channel {
        UpdateChannel::Stable => "未找到可用的稳定版 Release".to_string(),
        UpdateChannel::Prerelease => "未找到可用的抢鲜体验版 Release".to_string(),
    })
}

pub async fn fetch_latest_release_info() -> Result<ReleaseUpdateInfo, String> {
    fetch_latest_release_info_for_channel(UpdateChannel::Stable).await
}

pub async fn fetch_latest_release_info_for_channel(
    channel: UpdateChannel,
) -> Result<ReleaseUpdateInfo, String> {
    let client = shared_http_client()?;
    let url = match channel {
        UpdateChannel::Stable => GITHUB_LATEST_RELEASE_API,
        UpdateChannel::Prerelease => GITHUB_RELEASES_LIST_API,
    };
    let resp = client
        .get(url)
        .timeout(Duration::from_secs(12))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("网络请求失败: {}", e.without_url()))?;
    if !resp.status().is_success() {
        return Err(format!("检查更新失败: HTTP {}", resp.status().as_u16()));
    }
    let body = resp
        .bytes()
        .await
        .map_err(|e| format!("解析更新信息失败: {}", e.without_url()))?;
    crate::perf_monitor::record_net_rx(body.len() as u64);
    let json: Value = serde_json::from_slice(&body)
        .map_err(|e| format!("解析更新信息失败: {e}"))?;
    let info = match channel {
        UpdateChannel::Stable => parse_github_release_json(&json)?,
        UpdateChannel::Prerelease => select_latest_release_from_list(&json, channel)?,
    };
    cleanup_stale_updates_on_check_for_channel(&info, channel);
    Ok(info)
}

// ============================================================================
// Atomic Disk Writes, Staging & Streaming Installer Download
// ============================================================================

fn write_bytes_atomically(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tmpfile");
    let tmp_path = path.with_file_name(format!("{fname}.{}.{seq}.tmp", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("写入临时文件失败: {e}"));
    }
    if fs::rename(&tmp_path, path).is_ok() {
        return Ok(());
    }
    std::thread::sleep(Duration::from_millis(24));
    if fs::rename(&tmp_path, path).is_ok() {
        return Ok(());
    }
    let _ = fs::remove_file(path);
    if fs::rename(&tmp_path, path).is_ok() {
        return Ok(());
    }
    let _ = fs::remove_file(&tmp_path);
    Err(format!("原子替换文件失败: {}", path.display()))
}

fn sanitize_installer_filename(info: &ReleaseUpdateInfo) -> String {
    let raw = info
        .installer_name
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();
    if !raw.is_empty()
        && raw.to_ascii_lowercase().ends_with(".exe")
        && !raw.contains("..")
    {
        raw.to_string()
    } else {
        let ver = normalize_version(&info.version);
        let safe_ver = if ver.is_empty() {
            "latest".to_string()
        } else {
            ver.replace(|c: char| !c.is_ascii_alphanumeric() && c != '.', "_")
        };
        format!("AM-Light-Setup-v{safe_ver}-x64.exe")
    }
}

/// Deletes stale `AM-Light-Setup-*.exe`, leftover `.part`, and `.tmp` files in `dir`,
/// keeping `keep_filename` (if provided), its unfinished download and `pending_update.json`.
/// Returns the number of deleted files.
pub fn cleanup_stale_installers_in_dir(dir: &Path, keep_filename: Option<&str>) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let keep = keep_filename.map(str::trim).filter(|s| !s.is_empty());
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case(PENDING_MANIFEST_FILE) {
            continue;
        }
        if keep.is_some_and(|k| {
            let stem = name.strip_suffix(".part").unwrap_or(&name);
            stem.eq_ignore_ascii_case(k)
        }) {
            continue;
        }
        let low = name.to_ascii_lowercase();
        let is_stale_installer =
            low.starts_with("am-light-setup") && (low.ends_with(".exe") || low.ends_with(".part"));
        let is_leftover_temp = low.ends_with(".part") || low.ends_with(".tmp");
        if (is_stale_installer || is_leftover_temp) && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn write_pending_manifest(dir: &Path, manifest: &PendingUpdateManifest) -> Result<(), String> {
    let body = serde_json::to_string_pretty(manifest)
        .map_err(|e| format!("序列化更新清单失败: {e}"))?;
    write_bytes_atomically(&dir.join(PENDING_MANIFEST_FILE), body.as_bytes())
}

/// Offline-testable staging helper: validates PE `MZ` header and optional SHA-256,
/// atomically writes `<updates_dir>\<installer_name>`, and persists `pending_update.json`.
pub fn stage_installer_bytes_to_dir(
    updates_dir: &Path,
    info: &ReleaseUpdateInfo,
    bytes: &[u8],
) -> Result<PendingUpdateManifest, String> {
    if !is_valid_pe_bytes(bytes) {
        return Err("下载的安装包无效（缺少 Windows PE MZ 文件头）".to_string());
    }
    let computed_sha = sha256_hex(bytes);
    if let Some(exp_raw) = info.expected_sha256.as_deref().filter(|s| !s.trim().is_empty()) {
        let exp = normalize_sha256_digest(exp_raw)
            .ok_or_else(|| "期望的 SHA-256 摘要格式无效".to_string())?;
        if computed_sha != exp {
            return Err(format!(
                "安装包 SHA-256 校验失败 (期望 {}, 实际 {})",
                &exp[..12],
                &computed_sha[..12]
            ));
        }
    }
    fs::create_dir_all(updates_dir).map_err(|e| format!("创建更新目录失败: {e}"))?;
    let installer_name = sanitize_installer_filename(info);
    let final_path = updates_dir.join(&installer_name);
    let part_path = updates_dir.join(format!("{installer_name}.part"));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&part_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&part_path);
        return Err(format!("写入安装包临时文件失败: {e}"));
    }
    if fs::rename(&part_path, &final_path).is_err() {
        let _ = fs::remove_file(&final_path);
        if let Err(e) = fs::rename(&part_path, &final_path) {
            let _ = fs::remove_file(&part_path);
            return Err(format!("替换安装包文件失败: {e}"));
        }
    }
    let manifest = PendingUpdateManifest {
        version: normalize_version(&info.version),
        tag: info.tag.clone(),
        notes: info.notes.clone(),
        installer_path: final_path.to_string_lossy().into_owned(),
        installer_name: installer_name.clone(),
        expected_sha256: Some(computed_sha),
        downloaded_at_unix: current_unix_secs(),
        startup_attempts: 0,
    };
    write_pending_manifest(updates_dir, &manifest)?;
    let _ = cleanup_stale_installers_in_dir(updates_dir, Some(&installer_name));
    Ok(manifest)
}

/// Longest silence of the server before a try counts as failed. The download as a whole has no
/// limit, because a slow line may need many minutes for it.
const DOWNLOAD_STALL: Duration = Duration::from_secs(30);
/// Tries in a row that may fail without receiving anything.
const DOWNLOAD_MAX_IDLE_TRIES: u32 = 3;

enum PartError {
    /// The line failed; what has arrived is good.
    Interrupted(String),
    /// Another try would fail the same way, or the user cancelled.
    Final(String),
}

#[inline]
fn is_download_cancelled(cancel_flag: Option<&AtomicBool>) -> bool {
    cancel_flag.is_some_and(|f| f.load(Ordering::Acquire))
}

/// Downloads `url` into `part_path` and returns the SHA-256 of the complete, checked file. With a
/// published checksum an earlier partial file is continued, and kept when the line fails for good.
async fn fetch_to_part<F>(
    client: &reqwest::Client,
    url: &str,
    part_path: &Path,
    expected_sha256: Option<&str>,
    progress_cb: &mut F,
    cancel_flag: Option<&AtomicBool>,
) -> Result<String, String>
where
    F: FnMut(u64, Option<u64>) + Send,
{
    let expected = match expected_sha256.filter(|s| !s.trim().is_empty()) {
        Some(raw) => Some(
            normalize_sha256_digest(raw).ok_or_else(|| "期望的 SHA-256 摘要格式无效".to_string())?,
        ),
        None => None,
    };
    let part_len = || fs::metadata(part_path).map_or(0, |m| m.len());
    if expected.is_none() {
        let _ = fs::remove_file(part_path);
    }
    let mut idle_tries = 0;
    let mut started_over = false;
    loop {
        if is_download_cancelled(cancel_flag) {
            let _ = fs::remove_file(part_path);
            return Err("cancelled".to_string());
        }
        let had = part_len();
        let actual = match append_to_part(client, url, part_path, progress_cb, cancel_flag).await {
            Ok(sha) => sha,
            Err(PartError::Interrupted(e)) => {
                if is_download_cancelled(cancel_flag) {
                    let _ = fs::remove_file(part_path);
                    return Err("cancelled".to_string());
                }
                if expected.is_none() {
                    let _ = fs::remove_file(part_path);
                    return Err(e);
                }
                idle_tries = if part_len() > had { 0 } else { idle_tries + 1 };
                if idle_tries >= DOWNLOAD_MAX_IDLE_TRIES {
                    return Err(e);
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
                if is_download_cancelled(cancel_flag) {
                    let _ = fs::remove_file(part_path);
                    return Err("cancelled".to_string());
                }
                continue;
            }
            Err(PartError::Final(e)) => {
                let _ = fs::remove_file(part_path);
                return Err(e);
            }
        };
        let problem = if !is_valid_pe_file(part_path) {
            "下载的安装包无效（文件不完整或缺少 PE MZ 头）".to_string()
        } else {
            match &expected {
                Some(exp) if *exp != actual => format!(
                    "安装包 SHA-256 校验失败 (期望 {}, 实际 {})",
                    &exp[..12],
                    &actual[..12]
                ),
                _ => return Ok(actual),
            }
        };
        let _ = fs::remove_file(part_path);
        // The earlier part may have been damaged or belong to a replaced release file.
        if had == 0 || started_over {
            return Err(problem);
        }
        started_over = true;
    }
}

/// One request for the bytes that `part_path` does not hold yet. Returns the SHA-256 of the file.
async fn append_to_part<F>(
    client: &reqwest::Client,
    url: &str,
    part_path: &Path,
    progress_cb: &mut F,
    cancel_flag: Option<&AtomicBool>,
) -> Result<String, PartError>
where
    F: FnMut(u64, Option<u64>) + Send,
{
    let disk_err = |e: std::io::Error| PartError::Final(format!("写入下载数据失败: {e}"));
    let net_err = |e: reqwest::Error| PartError::Interrupted(format!("安装包下载中断: {}", e.without_url()));
    let stalled = |_| PartError::Interrupted("安装包下载中断: 服务器长时间没有响应".to_string());

    if is_download_cancelled(cancel_flag) {
        return Err(PartError::Final("cancelled".to_string()));
    }

    let mut file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(part_path)
        .map_err(|e| PartError::Final(format!("创建下载临时文件失败: {e}")))?;
    let mut hasher = Sha256Hasher::new();
    let mut done = 0u64;
    let mut buf = vec![0u8; 65_536];
    loop {
        if is_download_cancelled(cancel_flag) {
            return Err(PartError::Final("cancelled".to_string()));
        }
        let n = file.read(&mut buf).map_err(disk_err)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        done += n as u64;
    }

    if is_download_cancelled(cancel_flag) {
        return Err(PartError::Final("cancelled".to_string()));
    }
    let mut req = client.get(url).header("Accept", "application/octet-stream");
    if done > 0 {
        req = req.header("Range", format!("bytes={done}-"));
    }
    let mut resp = tokio::time::timeout(DOWNLOAD_STALL, req.send())
        .await
        .map_err(stalled)?
        .map_err(net_err)?;
    if is_download_cancelled(cancel_flag) {
        return Err(PartError::Final("cancelled".to_string()));
    }
    let status = resp.status().as_u16();
    match status {
        206 if done > 0 => {}
        // Nothing is missing: the last run ended between the last byte and the rename.
        416 if done > 0 => return Ok(hasher.finalize_hex()),
        200 => {
            if done > 0 {
                file.set_len(0).map_err(disk_err)?;
                file.rewind().map_err(disk_err)?;
                hasher = Sha256Hasher::new();
                done = 0;
            }
        }
        408 | 429 | 500..=599 => {
            return Err(PartError::Interrupted(format!("下载安装包 HTTP {status}")))
        }
        _ => return Err(PartError::Final(format!("下载安装包 HTTP {status}"))),
    }

    let total_len = resp.content_length().map(|rest| done + rest);
    progress_cb(done, total_len);
    loop {
        if is_download_cancelled(cancel_flag) {
            return Err(PartError::Final("cancelled".to_string()));
        }
        let Some(chunk) = tokio::time::timeout(DOWNLOAD_STALL, resp.chunk())
            .await
            .map_err(stalled)?
            .map_err(net_err)?
        else {
            break;
        };
        if is_download_cancelled(cancel_flag) {
            return Err(PartError::Final("cancelled".to_string()));
        }
        crate::perf_monitor::record_net_rx(chunk.len() as u64);
        file.write_all(&chunk).map_err(disk_err)?;
        hasher.update(&chunk);
        done += chunk.len() as u64;
        progress_cb(done, total_len);
    }
    if is_download_cancelled(cancel_flag) {
        return Err(PartError::Final("cancelled".to_string()));
    }
    file.sync_all().map_err(disk_err)?;
    Ok(hasher.finalize_hex())
}

/// Streams the GitHub release setup executable into `%LOCALAPPDATA%\AMLight\updates\<name>.part`,
/// verifies PE `MZ` header and optional SHA-256, atomically renames to `.exe`, and writes
/// `pending_update.json` atomically.
pub async fn download_installer_for_silent_update<F>(
    info: &ReleaseUpdateInfo,
    mut progress_cb: F,
    cancel_flag: Option<Arc<AtomicBool>>,
) -> Result<PendingUpdateManifest, String>
where
    F: FnMut(u64, Option<u64>) + Send,
{
    let _dl_guard = DownloadInProgressGuard::acquire();

    if !info.installer_url.starts_with("https://") {
        return Err("发布页未提供有效的 HTTPS 安装包下载链接".to_string());
    }
    let dir = updates_dir().ok_or_else(|| "无法定位 LOCALAPPDATA 更新缓存目录".to_string())?;
    fs::create_dir_all(&dir).map_err(|e| format!("创建更新目录失败: {e}"))?;

    let installer_name = sanitize_installer_filename(info);
    let final_path = dir.join(&installer_name);

    // Fast-path: reuse already verified staged installer if identical file is already on disk.
    if verify_staged_installer(&final_path, info.expected_sha256.as_deref()).is_ok() {
        let existing_len = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
        let computed_sha = sha256_file_hex(&final_path).ok();
        let manifest = PendingUpdateManifest {
            version: normalize_version(&info.version),
            tag: info.tag.clone(),
            notes: info.notes.clone(),
            installer_path: final_path.to_string_lossy().into_owned(),
            installer_name: installer_name.clone(),
            expected_sha256: info
                .expected_sha256
                .as_deref()
                .and_then(normalize_sha256_digest)
                .or(computed_sha),
            downloaded_at_unix: current_unix_secs(),
            startup_attempts: 0,
        };
        write_pending_manifest(&dir, &manifest)?;
        let _ = cleanup_stale_installers_in_dir(&dir, Some(&installer_name));
        progress_cb(existing_len, Some(existing_len));
        return Ok(manifest);
    }

    let client = shared_http_client()?;
    let part_path = dir.join(format!("{installer_name}.part"));
    let computed_sha = fetch_to_part(
        &client,
        &info.installer_url,
        &part_path,
        info.expected_sha256.as_deref(),
        &mut progress_cb,
        cancel_flag.as_deref(),
    )
    .await?;

    if fs::rename(&part_path, &final_path).is_err() {
        let _ = fs::remove_file(&final_path);
        if let Err(e) = fs::rename(&part_path, &final_path) {
            let _ = fs::remove_file(&part_path);
            return Err(format!("保存已下载安装包失败: {e}"));
        }
    }

    let manifest = PendingUpdateManifest {
        version: normalize_version(&info.version),
        tag: info.tag.clone(),
        notes: info.notes.clone(),
        installer_path: final_path.to_string_lossy().into_owned(),
        installer_name: installer_name.clone(),
        expected_sha256: Some(computed_sha),
        downloaded_at_unix: current_unix_secs(),
        startup_attempts: 0,
    };
    write_pending_manifest(&dir, &manifest)?;
    let _ = cleanup_stale_installers_in_dir(&dir, Some(&installer_name));
    Ok(manifest)
}

// ============================================================================
// Staged Update Inspection, Settings Merge & Silent Update Launching
// ============================================================================

pub fn find_staged_installer_in_manifest(
    manifest_path: &Path,
    target_version: &str,
) -> Option<PathBuf> {
    let txt = fs::read_to_string(manifest_path).ok()?;
    let manifest: PendingUpdateManifest = serde_json::from_str(&txt).ok()?;
    if normalize_version(&manifest.version) != normalize_version(target_version) {
        return None;
    }
    let path = PathBuf::from(&manifest.installer_path);
    verify_staged_installer(&path, manifest.expected_sha256.as_deref())
        .ok()
        .map(|()| path)
}

pub fn find_staged_installer_for_version(target_version: &str) -> Option<PathBuf> {
    let manifest_path = pending_update_manifest_path()?;
    find_staged_installer_in_manifest(&manifest_path, target_version)
}

pub fn is_skipped_version(skipped_version: &str, version: &str) -> bool {
    !skipped_version.trim().is_empty()
        && normalize_version(skipped_version) == normalize_version(version)
}

pub fn should_trigger_pending_update(
    auto_download_silent_install: bool,
    skipped_version: &str,
    current_version: &str,
    manifest: &PendingUpdateManifest,
) -> bool {
    if !auto_download_silent_install || is_skipped_version(skipped_version, &manifest.version) {
        return false;
    }
    if !is_newer_version(current_version, &manifest.version)
        || manifest.startup_attempts >= MAX_STARTUP_UPDATE_ATTEMPTS
    {
        return false;
    }
    let path = Path::new(&manifest.installer_path);
    verify_staged_installer(path, manifest.expected_sha256.as_deref()).is_ok()
}

/// Reads `auto_download_silent_install` and `skipped_update_version` from the most recently
/// modified valid `settings_v2.json` in `paths` (matching `AppSettings::load_from_paths_raw`
/// recency precedence).
pub fn read_update_settings_from_paths(paths: &[PathBuf]) -> (bool, String) {
    let mut best: Option<(SystemTime, (bool, String))> = None;
    for p in paths {
        let Ok(txt) = fs::read_to_string(p) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&txt) else {
            continue;
        };
        let Some(obj) = val.as_object() else {
            continue;
        };
        let enabled = obj
            .get("auto_download_silent_install")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let skipped = obj
            .get("skipped_update_version")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let mtime = fs::metadata(p)
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);
        if best.as_ref().is_none_or(|(bt, _)| mtime >= *bt) {
            best = Some((mtime, (enabled, skipped.to_string())));
        }
    }
    best.map(|(_, b)| b).unwrap_or_default()
}

pub fn read_update_channel_from_paths(paths: &[PathBuf]) -> UpdateChannel {
    let mut best: Option<(SystemTime, UpdateChannel)> = None;
    for p in paths {
        let Ok(txt) = fs::read_to_string(p) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&txt) else {
            continue;
        };
        let Some(obj) = val.as_object() else {
            continue;
        };
        let channel = obj
            .get("update_channel")
            .and_then(|v| serde_json::from_value::<UpdateChannel>(v.clone()).ok())
            .unwrap_or(UpdateChannel::Stable);
        let mtime = fs::metadata(p)
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);
        if best.as_ref().is_none_or(|(bt, _)| mtime >= *bt) {
            best = Some((mtime, channel));
        }
    }
    best.map(|(_, ch)| ch).unwrap_or(UpdateChannel::Stable)
}

pub fn read_auto_download_silent_install_from_paths(paths: &[PathBuf]) -> bool {
    read_update_settings_from_paths(paths).0
}

/// Safely merges `"auto_download_silent_install": <enabled>` into an existing `settings_v2.json`
/// object string while preserving 100% of all other keys and nested values.
pub fn merge_auto_download_setting_into_json(existing_json: Option<&str>, enabled: bool) -> String {
    let mut obj = existing_json
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_else(Map::new);
    obj.insert(
        "auto_download_silent_install".to_string(),
        Value::Bool(enabled),
    );
    serde_json::to_string_pretty(&Value::Object(obj)).unwrap_or_else(|_| {
        format!(
            "{{\n  \"auto_download_silent_install\": {}\n}}\n",
            if enabled { "true" } else { "false" }
        )
    })
}

pub fn build_silent_update_args(
    parent_pid: u32,
    target_dir: &Path,
    launch_after: bool,
) -> Vec<String> {
    let mut args = vec!["--silent-update".to_string()];
    if launch_after {
        args.push("--launch-after".to_string());
    }
    args.push("--parent-pid".to_string());
    args.push(parent_pid.to_string());
    args.push("--target-dir".to_string());
    args.push(target_dir.to_string_lossy().into_owned());
    args
}

/// Early startup hook called before window creation, once this is known to be the only running
/// instance: the installer closes a running AM Light.
/// Returns `true` if a staged newer installer was spawned in silent-update mode (caller should exit immediately).
pub fn try_launch_pending_silent_update_on_startup(current_version: &str) -> bool {
    if std::env::args().skip(1).any(|a| {
        a.eq_ignore_ascii_case("--no-auto-update") || a.eq_ignore_ascii_case("--skip-auto-update")
    }) {
        return false;
    }

    let (enabled, skipped) = read_update_settings_from_paths(&app_settings_paths());
    if !enabled {
        return false;
    }

    let Some(manifest_path) = pending_update_manifest_path() else {
        return false;
    };
    let Ok(txt) = fs::read_to_string(&manifest_path) else {
        return false;
    };
    let Ok(mut manifest) = serde_json::from_str::<PendingUpdateManifest>(&txt) else {
        return false;
    };

    let channel = read_update_channel_from_paths(&app_settings_paths());
    // Clean up obsolete pending manifests and old staged installers once current version has caught up or surpassed it.
    if !is_newer_version_for_channel(
        current_version,
        BUILD_CHANNEL,
        BUILD_TIME,
        &manifest.tag,
        &manifest.version,
        channel,
    ) {
        let _ = fs::remove_file(&manifest_path);
        if let Some(dir) = manifest_path.parent() {
            let _ = cleanup_stale_installers_in_dir(dir, None);
        }
        return false;
    }

    if !enabled
        || is_skipped_version(&skipped, &manifest.version)
        || manifest.startup_attempts >= MAX_STARTUP_UPDATE_ATTEMPTS
        || verify_staged_installer(Path::new(&manifest.installer_path), manifest.expected_sha256.as_deref()).is_err()
    {
        return false;
    }
    // Counted before the launch, and no launch without it: otherwise a failing update would
    // start again on every launch.
    manifest.startup_attempts += 1;
    let counted = manifest_path
        .parent()
        .is_some_and(|dir| write_pending_manifest(dir, &manifest).is_ok());
    if !counted {
        return false;
    }

    let Some(target_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    else {
        return false;
    };

    let installer_path = PathBuf::from(&manifest.installer_path);
    let args = build_silent_update_args(std::process::id(), &target_dir, true);

    let mut cmd = std::process::Command::new(&installer_path);
    cmd.args(&args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000 /* CREATE_NO_WINDOW */);
    }

    match cmd.spawn() {
        Ok(_) => {
            crate::logger::info(
                "updater",
                &format!(
                    "Launched staged silent updater {} -> v{} in {}",
                    installer_path.display(),
                    manifest.version,
                    target_dir.display()
                ),
            );
            true
        }
        Err(e) => {
            crate::logger::warn(
                "updater",
                &format!("Failed to spawn staged silent updater: {e}"),
            );
            false
        }
    }
}

/// Immediately spawns a verified installer executable in silent-update mode so the running app
/// can close cleanly via `WM_CLOSE`, be atomically replaced, and relaunch into the new version.
pub fn launch_installer_silent_now(
    installer_path: &Path,
    target_dir: Option<&Path>,
    info: Option<&ReleaseUpdateInfo>,
) -> Result<(), String> {
    verify_staged_installer(
        installer_path,
        info.and_then(|i| i.expected_sha256.as_deref()),
    )?;

    if let (Some(rel), Some(dir)) = (info, updates_dir()) {
        let startup_attempts = fs::read_to_string(dir.join(PENDING_MANIFEST_FILE))
            .ok()
            .and_then(|txt| serde_json::from_str::<PendingUpdateManifest>(&txt).ok())
            .filter(|m| normalize_version(&m.version) == normalize_version(&rel.version))
            .map_or(0, |m| m.startup_attempts);
        let manifest = PendingUpdateManifest {
            version: normalize_version(&rel.version),
            tag: rel.tag.clone(),
            notes: rel.notes.clone(),
            installer_path: installer_path.to_string_lossy().into_owned(),
            installer_name: sanitize_installer_filename(rel),
            expected_sha256: rel.expected_sha256.clone(),
            downloaded_at_unix: current_unix_secs(),
            startup_attempts,
        };
        let _ = write_pending_manifest(&dir, &manifest);
    }

    let resolved_dir = match target_dir {
        Some(d) => d.to_path_buf(),
        None => std::env::current_exe()
            .map_err(|e| format!("无法获取当前程序路径: {e}"))?
            .parent()
            .ok_or_else(|| "无法获取当前程序目录".to_string())?
            .to_path_buf(),
    };

    let args = build_silent_update_args(std::process::id(), &resolved_dir, true);
    let mut cmd = std::process::Command::new(installer_path);
    cmd.args(&args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000 /* CREATE_NO_WINDOW */);
    }
    cmd.spawn()
        .map_err(|e| format!("启动自动更新安装程序失败: {e}"))?;
    Ok(())
}

// ============================================================================
// Post-Update Summary ("What's New" / 更新概要)
// ============================================================================

pub fn embedded_changelog_summary(version: &str) -> String {
    let ver = normalize_version(version);
    match ver.as_str() {
        "0.2.13" => format!(
            "AM Light v{ver} 更新概要 / What's New:\n\
             • 新增极简模式（侧栏宽度正方形窗口、发现/资料库/播放列表分组下钻与底部播放栏，Ctrl+M 切换）\n\
             • 歌词上浮距离支持三档调节（轻柔 / 适中 / 明显），重构 TTML 原生多音节强调与英文长词微飘动效\n\
             • 优化中/日/韩歌词字重、字号与抗锯齿，中文波浪动效更克制；歌词页失焦保持动态封面，长曲名边缘渐变滚动\n\
             • 新增自适应性能策略（硬件负载与内存压力分级保护）及 D2D 离屏脏区稳定性修复\n\
             • 跨平台歌单迁移升级 6 路并发加速匹配（支持即时中止），QQ 音乐歌单分页同步上限提升至 5,000 首\n\
             • 新增启动自动检查更新、后台静默更新安装及更新概要提示"
        ),
        "0.2.14" => format!(
            "AM Light v{ver} 更新概要 / What's New:\n\
             【已修复 Bug】\n\
             • 修复 Live 曲目动态封面串为正式专辑动态封面的问题（Issue #2）\n\
             • 歌手主页补全 5 大官方发行视图（专辑 / EP 与单曲 / 现场专辑 / 合辑 / 精选集）\n\
             • 全面适配新版 AMPLibraryAgent 1.1792+ 命令表兼容与启动/错播检测\n\
             • 修复自传 iCloud 曲目播放、混合歌单双向切歌及云端上传检测多项问题\n\
             • 修复网易云音乐私人 FM 仅 3 首限制，支持自动无限续播\n\
             【新增功能】\n\
             • 新增本地硬盘与 NAS 原生播放器（支持 SMB 共享 / WebDAV / Subsonic / Navidrome）\n\
             • 新增 B 站纯音频流播放器与定时关闭功能，适合 ASMR / 白噪音 / 故事电台\n\
             • 新增 Windows 系统托盘图标与首次关闭窗口询问（最小化到托盘或直接退出）\n\
             • 音频输出设备升级为悬浮选择窗，新增「跟随系统默认」动态切换\n\
             • 网易云音乐新增「心动模式」一键开启，顶部「一起听」双人图标优化并在歌词页自动隐藏\n\
             【实验性 / 测试功能说明】\n\
             • 「多源上传资料库 / 虚拟歌单」与「Spotify 播放引擎（内置 Edge Widevine）」目前均为测试/实验性功能，可能存在较多 Bug，欢迎提交 Issue 反馈！"
        ),
        "0.2.15" => format!(
            "AM Light v{ver} 更新概要 / What's New:\n\
             【已修复 Bug】\n\
             • 修复本地音乐含中文及 # 路径（如 MC#）播放时切片崩溃卡死、点击「下一首」偶发无声与 .ogg 缺解码器错误提示\n\
             • 修复播放中点击暂停导致进度条倒退与歌词抽搐（覆盖全播放后端与歌词时钟）\n\
             • 修复全屏/歌词页切换后左上角「编辑」按钮弹簧震荡抽搐，以及歌词页顶部右侧点击不可见歌词误跳转\n\
             • 修复多声部（x-bg）歌词模糊异常、点击关闭按钮未最小化到系统托盘、Apple Music 艺人头像无法显示与详情页连续返回数据错位\n\
             【新增与优化】\n\
             • 歌词页新增封面/动态封面清晰度三档设置（自动 / 开启压缩 / 关闭压缩），2K/4K 屏自动开启高清动态与静态封面\n\
             • 歌词页加载态升级为呼吸三点动效与匹配成功模糊渐入过渡；底部新增永久自动隐藏的 iPadOS 风格小白条\n\
             • 精简播放准备期加载态（移除封面转圈遮罩，仅保留播放控件加载动画）；重构返回导航并支持滚动位置恢复、鼠标侧键与 Alt+←\n\
             • Apple Music 原生「下一首播放」支持即时插入待播清单；多艺人曲目支持自由选择前往任意一位艺人主页；杜比全景声标注搁置说明"
        ),
        "0.2.16" => format!(
            "AM Light v{ver} 更新概要 / What's New:\n\
             【已修复 Bug】\n\
             • 修复本地音乐含中文及 # 路径（如 MC#）播放时切片崩溃卡死、点击「下一首」偶发无声与 .ogg 缺解码器错误提示\n\
             • 修复播放中点击暂停导致进度条倒退与歌词抽搐（覆盖全播放后端与歌词时钟）\n\
             • 修复全屏/歌词页切换后左上角「编辑」按钮弹簧震荡抽搐，以及歌词页顶部右侧点击不可见歌词误跳转\n\
             • 修复多声部（x-bg）歌词模糊异常、点击关闭按钮未最小化到系统托盘、Apple Music 艺人头像无法显示与详情页连续返回数据错位\n\
             【新增与优化】\n\
             • 歌词页新增封面/动态封面清晰度三档设置（自动 / 开启压缩 / 关闭压缩），2K/4K 屏自动开启高清动态与静态封面\n\
             • 歌词页加载态升级为呼吸三点动效与匹配成功模糊渐入过渡；底部新增永久自动隐藏的 iPadOS 风格小白条\n\
             • 精简播放准备期加载态（移除封面转圈遮罩，仅保留播放控件加载动画）；重构返回导航并支持滚动位置恢复、鼠标侧键与 Alt+←\n\
             • Apple Music 原生「下一首播放」支持即时插入待播清单；多艺人曲目支持自由选择前往任意一位艺人主页；杜比全景声标注搁置说明\n\
             • Apple Music 网页版升级为静默后台零渲染引擎，支持登录后自动隐藏窗口与 Edge 配置文件锁残留自愈（不推荐，优先建议原生无损后端）\n\
             【实验性 / 说明】\n\
             • 「多源上传资料库 / 虚拟歌单」与「Spotify 网页引擎」仍为实验性功能；「Apple Music 网页版」因音质上限为 AAC 256kbps 且依赖本机 Edge 进程，已标注为不推荐，建议优先使用 Apple Music 原生无损后端"
        ),
        "0.2.17" => format!(
            "AM Light v{ver} 更新概要 / What's New:\n\
             【新增内容】\n\
             • 新增界面无响应诊断与报错弹窗，异常卡顿时自动保存卡死日志并支持重试或退出\n\
             • 新增播放控制与切歌超时保护，超时自动恢复界面并显示错误提示\n\
             • 启动时检测到上次异常崩溃或卡死日志，自动弹出横幅提醒查看\n\
             【Bug 修复】\n\
             • 修复未播放歌曲时点击下一首或上一首，随后点歌导致程序卡死的问题\n\
             • 修复未播放或到达队列边界时点击切歌，播放按钮持续转圈加载的问题\n\
             • 修复系统文件选择框、打开外部链接及本地/NAS 离线文件导致的界面假死\n\
             • 修复多播放后端切换、空间音频与动态封面释放及系统媒体控制偶发卡顿\n\
             • 修复关闭程序时后台引擎清理耗时过长导致退出卡住的问题"
        ),
        "0.3.0" => format!(
            "AM Light v{ver} 更新概要 / What's New:\n\
             【新增内容】\n\
             • 升级网易云、QQ 音乐、B 站音频与 Spotify 的主页、听歌记录、详情与歌词能力（新增 B 站 Hi-Res 专区）\n\
             • 新增全音乐源侧边栏常驻「本地音乐」入口，支持启动自动识别歌词库、目录实时更新及内嵌/外置/GBK 歌词\n\
             • 升级本地歌曲封面与歌词匹配，支持单图兜底、并发在线补全、滚动按需加载、QQ 音乐词源与手动重新匹配\n\
             • 新增 QQ 音乐扫码登录（支持 QQ 扫码与微信扫码）与通用歌单 JSON 导出\n\
             • 重构液态玻璃效果并支持风格、折射与色散调节，新增自定义背景（纯色/静图/动图/SVG/视频）与歌词字体自定义\n\
             • 新增「繁体歌词自动隐藏翻译」开关（默认开启，支持单曲临时展开）与专辑/歌单封面回退动画\n\
             【Bug 修复】\n\
             • 修复高采样率输出下，网易云与 QQ 音乐音源在 32k/64k 频段出现频谱镜像复制的问题\n\
             • 修复外置 SMTC 模式无法控制 QQ 音乐等外部播放器的问题\n\
             • 修复 QQ 音乐源播放一段时间后点击歌词跳转出现音画不同步的问题\n\
             • 修复拖动进度条或点击上一首/下一首时偶发无声的问题\n\
             • 修复暂停并恢复播放后，进度条与歌词出现延时或偏快的问题\n\
             • 修复设置 QQ 音乐 Cookie 后部分直链曲目仍提示无版权的问题，并细化失败原因提示\n\
             • 修复艺人主页过渡回弹、封面展开背景受侧栏限制、液态玻璃浮窗黑底与关闭回弹偏移问题\n\
             【其他改动】\n\
             • 优化万级曲库滚动、冷扫描与快滚封面加载，优化界面无响应诊断时机减少启动误报\n\
             • 优化歌词页流光背景渲染精度并加入抖动处理，改善暗部渐变色彩断层（支持切换轻量兼容模式）\n\
             • 已知性能说明：本版本的歌词流光背景与液态玻璃存在较大性能开销，GPU 占用可能达到之前版本的两倍左右（实测单次高精度流光烘焙 GPU 耗时较 v0.2.17 上升约 36%），将在后续版本优化\n\
             • 维护节奏说明：当前代码库正在进行工程化整理与模块拆分（单文件已近 6 万行），下次更新可能需要较长时间"
        ),
        "0.3.1" => format!(
            "AM Light v{ver} 更新概要 / What's New:\n\
             【新增内容】\n\
             • 新增浅色模式（支持深色/浅色/跟随系统）、毛玻璃光影侧边栏、连续曲率圆角与新应用图标\n\
             • 新增设置页概览卡片、顶部胶囊导航、分组折叠与 Apple Music 原生后端配置引导\n\
             • 新增 Apple Music 原生 WASAPI 独占输出（绕过 SRC，可在播控栏与歌词菜单开关）\n\
             • 新增独立系统全局播放/暂停/切歌快捷键（默认关闭）\n\
             • 新增可视化 AudioLink 多模式、曲面舞台、内置节拍/KIAI 检测与歌词/可视化全屏模式\n\
             • 新增视觉渲染高/中/低三档切换（默认低档）、歌词强调分开调节与本地音乐分栏视图\n\
             【Bug 修复】\n\
             • 修复 Apple Music 原生后端单曲循环点歌错播上一首及下一首无响应问题（#4）\n\
             • 修复随机播放无法热切换、本地音乐进度卡 00:00、暂停进度倒退与逐字歌词错位问题\n\
             • 修复设置页开关动画冲突导致的按钮抖动与高 CPU 占用，以及播放时待播列表缺少动画的问题\n\
             • 修复跨后端侧栏歌单串扰、AudioLink 无法点击控件与拖动窗口、最小化到托盘失效及空闲封面图标越界\n\
             【其他改动】\n\
             • 优化液态玻璃、侧栏反射、音频重采样、曲库缓存与 AudioLink 按需启停，降低运行与空闲资源占用\n\
             • 优化安装器压缩与内置资源体积，减小安装包大小\n\
             • 调整详情页切换动效、浅色模式液态玻璃阴影与歌词动效解耦，并在关于页补充 AMExclusive 开源致谢"
        ),
        "0.4.0" => format!(
            "AM Light v{ver} 更新概要 / What's New:\n\
             【新增内容】\n\
             • 新增桌面悬浮歌词，支持自由拖动、穿透锁定、逐字上浮发光、多声部与置顶任务栏上方\n\
             • 支持液态玻璃、毛玻璃与 Solid 三种表面材质，毛玻璃支持不透明度、精细度与四组合单层描边开关\n\
             • 新增自定义主题 4 角色配色、纯色渐变背景与自定义液态玻璃底色\n\
             • 新增自定义音源支持（.js 沙盒在线或本地导入）与歌曲下载管理\n\
             • 新增多平台歌曲评论弹窗（网易云音乐、QQ 音乐、酷狗）、设置页二级分类导航与三步登录指引\n\
             • 支持 B 站视频播放、弹幕、评论、搜索翻页与「百万录音棚」内容\n\
             • 新增歌单手动刷新与清理缓存（内置 3 秒防风控间隔，#10）及双击所有播放列表/收藏夹进 Cover Flow\n\
             • 新增页面右侧进度条、资料库 A–Z 首字母索引与专辑/艺人简介滚动淡出\n\
             【Bug 修复】\n\
             • 修复部分本地 OGG 音频无法播放或闪退问题（内置 Vorbis/Opus/FLAC 解码，#9）及含 #/中文路径异常\n\
             • 修复视频背景不显示、歌词底部边缘断层及低配设备卡顿后歌词抽搐不同步问题\n\
             • 修复老旧设备与 Windows 10/7 下托盘图标和全局快捷键注册失败问题\n\
             • 修复部分旧显卡进入 AudioLink 闪退、偶发掉帧增多及专辑悬停播放按钮消失不即时问题\n\
             • 修复专辑曲目封面闪黑、专辑切换动画期间侧栏反射消失、Cover Flow 倒影异常及 B 站电台封面错配\n\
             【其他改动】\n\
             • 调整 B 站主页与新发现（HiRes录音室、专注音频与白噪音、ASMR助眠、博客杂谈、听书）及资料库 4 项\n\
             • 将 B 站侧栏播放列表改为收藏夹，并新增独立可折叠「订阅的合集」（至少 2 集视频）\n\
             • 调整网易云心动模式至右上顶栏一起听左侧，迷你模式改为环形进度悬浮胶囊，统一 Hi-Res 单色标\n\
             • 调整本地音乐排序与液态玻璃控件、歌单详情播放居中与静默刷新动效，并移除 Cover Flow 彩蛋通知"
        ),
        "0.4.1" => format!(
            "AM Light v{ver} 更新概要 / What's New:\n\
             【新增内容】\n\
             • 新增酷狗音乐原生后端，支持扫码与 Cookie 登录、每日推荐、VIP 流回退与 KRC 逐字歌词\n\
             • 新增插件系统与插件中心，支持 QuickJS 扩展、主题与歌词预设包、.amviz 着色器、自定义歌词舞台（Direct2D Canvas 与按需 WebView2）、伴侣网关与 AutoEQ/CLAP DSP\n\
             • 新增独立无边框设置窗口，支持预热与隐藏复用、打开淡入过渡、分类切换过渡与惯性滚动\n\
             • 新增歌词页右下角翻译浮窗，提供开关翻译、开关发音与前往设置三项快捷操作\n\
             • 新增可选歌词音质标识（默认关闭），支持编码/规格/码率开关、图标样式、金色或单色图标与可选边框填充\n\
             • 新增按语言自定义歌词字体与详情页排序及浮层式级联子菜单\n\
             • 新增无损直通（WASAPI 独占输出，暂停自动释放设备）（贡献者：@ShiomiMio）\n\
             • 新增网易云音乐与 QQ 音乐更高音质档位（超清母带、臻品母带等）与 dev 构建时间戳\n\
             • 重做设置结构并新增本地 CUE 分轨、本地歌单、播放队列跨重启恢复与输入法/快捷键支持（贡献者：@ShiomiMio）\n\
             【Bug 修复】\n\
             • 修复独立设置窗口在 Windows 11 下的圆角异常与打开白边闪烁问题\n\
             • 修复侧栏毛玻璃竖条纹（FP16 + 空间抖动）、宽窄切换与近方形窗口封面过小问题\n\
             • 修复本地搜索、评论性能、托盘图标注册与 DIB 兼容应用图标显示问题\n\
             • 修复 Spotify 重复 EME 授权初始化导致的切歌中断，完善 429 限流保护（贡献者：@JayJiang511）\n\
             • 修复 B 站视频长 GOP 跳转、竖屏清晰度、静音标记与弹幕密度问题（贡献者：@ShiomiMio）\n\
             • 修复多声道混合、输出设备断开暂停、曲目结尾截断与队列边界行为（贡献者：@ShiomiMio）\n\
             • 修复设置容错解析、下载移入回收站、跳过更新与卸载残留问题（贡献者：@ShiomiMio）\n\
             • 修复网易云无会员歌曲误报为无版权的问题\n\
             【其他改动】\n\
             • 统一歌词页宽模式与窄模式的顶栏和右下角扁平图标样式，移除多余玻璃边框与填充\n\
             • 重构逐字上浮缩放为无裁剪 DrawGlyphRun，统一全局液态玻璃方向性高光与三点浮窗展开节奏\n\
             • 降低播放时的 CPU 与 GPU 占用，支持静止态局部重绘（贡献者：@ShiomiMio）"
        ),
        "0.5.0" => format!(
            "AM Light v{ver} 更新概要 / What's New:\n\
             【新增内容】\n\
             • 新增网易云新版推荐、精选与播客页布局，含特征卡、播放量角标与分类标签\n\
             • 新增网易云侧栏「创建的歌单 / 收藏的歌单」分组及新建歌单入口\n\
             • 新增网易云私信、评论、@我 与通知浮窗，支持回复及快捷加入一起听\n\
             • 新增 B 站视频模式、多编码硬解/软解、弹幕、竖屏/1:1/4:3 适配、广告跳过与屏蔽词（贡献者：@ShiomiMio）\n\
             • 新增无损 WASAPI 独占输出并在非 AM 平台播放栏提供开关（贡献者：@ShiomiMio）\n\
             • 新增毛玻璃表面材质、Windows 高对比度主题与连续圆角适配（贡献者：@ShiomiMio）\n\
             • 新增设置重构、内嵌/独立切换、动画速度滑块、默认主题包与实时支持者列表（贡献者：@ShiomiMio）\n\
             • 新增本地音乐表格/CUE/歌单/A–Z 索引、跨重启队列恢复与输出设备菜单（贡献者：@ShiomiMio）\n\
             • 新增日语歌词假名注音显示（贡献者：@ShiomiMio）\n\
             • 新增网易云与 QQ 音乐更高音质档位、更新通道切换及 Apple Music 土区支持\n\
             • 新增播放栏时间开关、可折叠音量浮窗、键盘焦点导航、自定义 JS 音源及新版安装程序（贡献者：@ShiomiMio）\n\
             • 等多项改进\n\
             【Bug 修复】\n\
             • 修复网易云「一起听」同步循环、进度回跳及异常断连问题\n\
             • 修复歌词页字体清晰度回退、图片表情消失、翻译错位与结尾制作人分割问题（贡献者：@ShiomiMio）\n\
             • 修复 B 站先有声后出画、音画不同步、低不透明度弹幕灰影、长 GOP 跳转与卡顿问题（贡献者：@ShiomiMio）\n\
             • 修复多显示器高 DPI 设置模糊错位与鼠标穿透播放栏误触悬停问题（贡献者：@ShiomiMio）\n\
             • 修复网易云无会员误报无版权并补全上报与云盘信息；修复 QQ 与酷狗分页重试（贡献者：@ShiomiMio）\n\
             • 修复 Spotify 授权冷却与反复初始化问题（贡献者：@JayJiang511）\n\
             • 修复 Spotify 续期、AM 重复曲目、自定义音源起播与网页版恢复问题（贡献者：@ShiomiMio）\n\
             • 修复本地扫描、FLAC 解码、多声道下混、暂停释放独占与无间隙切歌问题（贡献者：@ShiomiMio）\n\
             • 修复原子保存、断点续传、日志脱敏、代理热切换及安装升级问题（贡献者：@ShiomiMio）\n\
             • 等多项改进\n\
             【其他改动】\n\
             • 同步上游 AMExclusive 至 1.93（Nocturne）并重新构建钩子库\n\
             • 调整「一起听」、更新日志与跨平台复制弹窗为纯色简洁样式（移除液态玻璃）\n\
             • 调整液态玻璃色散默认值为 0，移除浅色阴影并统一浮窗动画、图标与五语翻译（贡献者：@ShiomiMio）\n\
             • 调整桌面歌词动效对齐歌词页逐字上浮，优化 Apple Music 新发现页 2026 分类（贡献者：@ShiomiMio）\n\
             • 优化局部重绘、后台停绘、VSync 节流、预解码及重采样性能（贡献者：@ShiomiMio）\n\
             • 等多项改进"
        ),
        "0.5.1" | _ => format!(
            "AM Light v{ver} 更新概要 / What's New:\n\
             【新增内容】\n\
             • 新增杜比全景声「耳机空间直通」模式，支持系统空间音频与双耳渲染自动回退\n\
             • 新增「使用星标替代红心收藏」外观开关（默认关闭）与 Apple Music 歌曲收藏状态同步\n\
             • 新增多源无损下载解析与 1 MiB 分片断点续传，支持 4 并发下载\n\
             • 新增侧边栏「本地音乐」下载动态箭头图标与右侧整体下载进度圆环\n\
             • 新增「设置 > 关于」更新日志历史浏览（v0.4.1 之后按版本倒序展示）\n\
             • 新增本地音频元数据编辑器（支持封面与可选重匹配封面/歌词）\n\
             • 新增「Apple 播客」官方公开音源（榜单、搜索、RSS 订阅与下载）\n\
             • 新增歌词页 AudioLink 背景样式（丝绸流光、隐现像素）与音频律动开关\n\
             • 新增纯 Rust 流式 WAV/RF64 解码器，支持 600MB 以上及 4GB 以上大体积音频播放\n\
             • 新增高级设置「性能监视窗口」（独立置顶可拖动窗口），实时展示本进程帧耗时、CPU/GPU、内存/显存与磁盘/网络图表\n\
             • 新增下载时内嵌元数据、封面与同步歌词，优化系统托盘菜单与快捷键录制\n\
             • 新增设置关于页「更新通道」切换，与常规设置保持同步\n\
             • 新增歌词页弹簧上浮、重音波动、回声与已唱高光动效选项\n\
             • 合入纯 Rust Apple Music 网页后端、杜比全景声 / 7.1.4 / 直通输出及声场可视化\n\
             【Bug 修复】\n\
             • 修复本地搜索标题、曲库扫描排序、离线盘保留与标签原子写入（贡献者：@ShiomiMio）\n\
             • 修复 B 站播放、编码回退、弹幕释放与弱网恢复（贡献者：@ShiomiMio）\n\
             • 修复自定义音源插件、定时器、音质解析与并发保存（贡献者：@ShiomiMio）\n\
             • 修复可视化着色器缓存、帧率节奏与设备跟随采集（贡献者：@ShiomiMio）\n\
             • 修复歌词多编码解析、匹配、偏移持久化与 D3D11 背景连续性（贡献者：@ShiomiMio）\n\
             • 修复播放队列、睡眠定时、Opus 无间隙、过期链接续播与重采样（贡献者：@ShiomiMio）\n\
             • 修复多平台登录轮询、私信与一起听同步、分页及令牌脱敏（贡献者：@ShiomiMio）\n\
             • 修复杜比全景声与直通输出在部分设备上的强制检测拦截与兼容性问题\n\
             • 修复网易云、QQ、酷狗、本地、B 站及自定义音源在 WASAPI 独占输出下的兼容与重采样问题\n\
             • 修复 144Hz 显示器垂直同步未阻塞时帧率突破 200 FPS 的问题\n\
             • 修复「本地与 NAS」后端将本地与 WebDAV 目录卡混入播放列表及搜索结果的问题\n\
             • 修复网易云音乐音频流偶发连接失败问题，新增兼容连接重试、HTTP 回退与链接重解析\n\
             • 修复内嵌设置窗口打开时顶部错误提示重叠显示的问题\n\
             • 修复歌词页关闭「显示发音」后桌面悬浮歌词仍显示发音的问题\n\
             • 修复歌词页切换背景后无法切回封面流光的问题\n\
             • 修复歌词页悬浮菜单点击切换背景或显示选项后被意外关闭的问题\n\
             • 修复歌词页开启背景律动时未接入实时音频频谱的问题\n\
             • 修复纯黑封面加载帧导致背景闪烁的问题，优化歌词背景切换渐变与亮度\n\
             【其他改动】\n\
             • 调整歌词背景取色与过渡节奏以贴近 Apple Music macOS 风格（贡献者：@ShiomiMio）\n\
             • 调整上一首切歌回溯阈值为 3 秒（贡献者：@ShiomiMio）\n\
             • 将侧栏「已下载」合并至「本地音乐」的「已下载」分页，并集中展示下载队列与文件列表\n\
             • 将网易云与 Apple Music 曲目行快捷按钮调整为喜欢 / 收藏，下载入口保留在更多菜单中\n\
             • 调整 dev 预发布构建自动提取 README 开发版更新要点，更新后弹窗仅展示当前版本\n\
             • 精简歌词页三点菜单：合并「添加到…」、折叠「歌词」子菜单（含歌词偏移）并支持展开具体歌词来源\n\
             • 移除歌词页「夏日波纹」背景、示例舞台条目及「前往艺人」菜单项\n\
             • 调整歌词页显示菜单为轮换切换背景样式\n\
             • 将新版歌词动效与发光渲染恢复至首次合入 LyricsBlossom 时的状态"
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangelogCategory {
    NewFeatures,
    BugFixes,
    OtherChanges,
    Experimental,
}

impl ChangelogCategory {
    pub const ORDER: [Self; 4] = [
        Self::NewFeatures,
        Self::BugFixes,
        Self::OtherChanges,
        Self::Experimental,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::NewFeatures => "新增内容",
            Self::BugFixes => "Bug 修复",
            Self::OtherChanges => "其他改动",
            Self::Experimental => "实验性 / 说明",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangelogEntry {
    pub text: String,
    pub contributor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangelogSection {
    pub category: ChangelogCategory,
    pub entries: Vec<ChangelogEntry>,
}

/// One version's categorized changelog block used by the scrollable post-v0.4.1 history modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangelogVersionBlock {
    pub version: String,
    pub sections: Vec<ChangelogSection>,
}

/// Returns built-in changelog blocks strictly newer than `v0.4.1`, ordered newest first.
pub fn embedded_changelog_history_after_041(current_version: &str) -> Vec<ChangelogVersionBlock> {
    const FLOOR: (u32, u32, u32) = (0, 4, 1);
    let mut versions: Vec<String> = vec!["0.5.1".to_string(), "0.5.0".to_string()];
    let cur = normalize_version(current_version);
    if let Some(cur_sv) = parse_semver(&cur) {
        if cur_sv > FLOOR && !versions.iter().any(|v| parse_semver(v) == Some(cur_sv)) {
            versions.push(cur);
        }
    }
    versions.retain(|v| parse_semver(v).is_some_and(|sv| sv > FLOOR));
    versions.sort_by(|a, b| parse_semver(b).cmp(&parse_semver(a)));
    versions
        .into_iter()
        .filter_map(|ver| {
            let notes = embedded_changelog_summary(&ver);
            let sections = parse_structured_changelog(&notes);
            (!sections.is_empty()).then_some(ChangelogVersionBlock {
                version: ver,
                sections,
            })
        })
        .collect()
}

fn is_valid_github_handle(raw: &str) -> bool {
    let h = raw.trim().trim_start_matches('@');
    !h.is_empty()
        && h.len() <= 39
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_external_contributor(raw_handle: &str) -> Option<String> {
    let clean = raw_handle.trim().trim_start_matches('@');
    if !is_valid_github_handle(clean) || clean.eq_ignore_ascii_case("N20xDuli") {
        return None;
    }
    Some(format!("@{clean}"))
}

fn classify_changelog_heading(heading: &str) -> Option<ChangelogCategory> {
    let low = heading.to_ascii_lowercase();
    if low.contains("new contributor") || heading.contains("新贡献者") {
        return None;
    }
    if heading.contains("实验")
        || heading.contains("说明")
        || heading.contains("注意")
        || low.contains("experimental")
        || low.contains("known")
        || low.contains("warning")
    {
        Some(ChangelogCategory::Experimental)
    } else if heading.contains("修复") || low.contains("bug") || low.contains("fix") {
        Some(ChangelogCategory::BugFixes)
    } else if heading.contains("新增")
        || heading.contains("新功能")
        || low.contains("new feature")
        || low.contains("features")
        || low.contains("added")
        || low.contains("what's new")
    {
        Some(ChangelogCategory::NewFeatures)
    } else if heading.contains("其他")
        || heading.contains("优化")
        || heading.contains("调整")
        || low.contains("other")
        || low.contains("improvement")
        || low.contains("changed")
        || low.contains("performance")
    {
        Some(ChangelogCategory::OtherChanges)
    } else {
        None
    }
}

fn classify_changelog_entry_fallback(text: &str) -> ChangelogCategory {
    let low = text.to_ascii_lowercase();
    if text.contains("实验")
        || text.contains("已知")
        || text.contains("不推荐")
        || low.contains("experimental")
    {
        ChangelogCategory::Experimental
    } else if text.starts_with("修复")
        || text.starts_with("修正")
        || low.starts_with("fix")
    {
        ChangelogCategory::BugFixes
    } else if text.starts_with("新增")
        || text.starts_with("支持")
        || low.starts_with("feat")
        || low.starts_with("add")
    {
        ChangelogCategory::NewFeatures
    } else {
        ChangelogCategory::OtherChanges
    }
}

fn extract_contributor_from_entry(raw: &str) -> (String, Option<String>) {
    let mut text = raw.trim().to_string();
    let mut contributor: Option<String> = None;

    // 1. GitHub auto-generated release notes: "... by @handle in https://.../pull/123" or "... in #123"
    if let Some(pos) = text.rfind(" by @") {
        let after = &text[pos + 5..];
        let handle_end = after
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .unwrap_or(after.len());
        let handle = &after[..handle_end];
        let rest = after[handle_end..].trim();
        if is_valid_github_handle(handle)
            && (rest.is_empty() || rest.starts_with("in "))
        {
            contributor = is_external_contributor(handle);
            let mut prefix = text[..pos].trim_end().to_string();
            if let Some(in_rest) = rest.strip_prefix("in ") {
                let loc = in_rest.trim();
                if let Some(pr_num) = loc
                    .rsplit("/pull/")
                    .next()
                    .filter(|s| loc.contains("/pull/") && s.bytes().all(|b| b.is_ascii_digit()))
                {
                    if !prefix.contains(&format!("#{pr_num}")) {
                        prefix.push_str(&format!(" (#{pr_num})"));
                    }
                } else if loc.starts_with('#')
                    && loc[1..].bytes().all(|b| b.is_ascii_digit())
                    && !prefix.contains(loc)
                {
                    prefix.push_str(&format!(" ({loc})"));
                }
            }
            text = prefix;
        }
    }

    // 2. Trailing parenthetical forms: （贡献者：@handle） / (by @handle) / （@handle 贡献） / (@handle)
    if contributor.is_none() {
        let pair = text
            .strip_suffix('）')
            .and_then(|s| s.rsplit_once('（'))
            .or_else(|| text.strip_suffix(')').and_then(|s| s.rsplit_once('(')));
        if let Some((before, inner_raw)) = pair {
            let inner = inner_raw.trim();
            let candidate = inner
                .strip_prefix("贡献者：")
                .or_else(|| inner.strip_prefix("贡献者:"))
                .or_else(|| inner.strip_prefix("贡献："))
                .or_else(|| inner.strip_prefix("贡献:"))
                .or_else(|| inner.strip_prefix("by "))
                .or_else(|| inner.strip_prefix("BY "))
                .or_else(|| inner.strip_suffix("贡献"))
                .unwrap_or(inner)
                .trim();
            if candidate.starts_with('@') && is_valid_github_handle(candidate) {
                contributor = is_external_contributor(candidate);
                text = before.trim_end().to_string();
            }
        }
    }

    (text, contributor)
}

/// Parses raw GitHub Release notes or built-in changelog text into categorized sections
/// while stripping checksum noise and extracting external contributor handles.
pub fn parse_structured_changelog(notes: &str) -> Vec<ChangelogSection> {
    use std::collections::HashMap;
    let mut buckets: HashMap<ChangelogCategory, Vec<ChangelogEntry>> = HashMap::new();
    let mut current_cat: Option<ChangelogCategory> = None;
    let mut skip_section = false;

    for raw in notes.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with("---")
            || line.starts_with("```")
            || line.starts_with("| ")
            || line.starts_with("|---")
        {
            continue;
        }
        let low = line.to_ascii_lowercase();
        if low.contains("sha256")
            || low.contains("sha-256")
            || low.contains("checksum")
            || low.starts_with("full changelog:")
            || (line.starts_with("AM Light v") && (line.contains("更新概要") || low.contains("what's new")))
        {
            continue;
        }

        // Heading detection: Markdown `##` / `###` or bracketed `【...】`
        let bracket_heading = line
            .strip_prefix('【')
            .and_then(|s| s.strip_suffix('】'))
            .map(str::trim);
        let md_heading = line
            .starts_with('#')
            .then(|| line.trim_start_matches('#').trim());
        if let Some(heading) = bracket_heading.or(md_heading) {
            if heading.to_ascii_lowercase().contains("new contributor")
                || heading.contains("新贡献者")
            {
                skip_section = true;
                current_cat = None;
                continue;
            }
            if let Some(cat) = classify_changelog_heading(heading) {
                skip_section = false;
                current_cat = Some(cat);
                continue;
            }
            // Unknown markdown heading (e.g. "What's Changed") keeps parsing without skipping.
            skip_section = false;
            continue;
        }

        if skip_section || low.contains("made their first contribution") {
            continue;
        }

        let cleaned = line
            .trim_start_matches("- ")
            .trim_start_matches("* ")
            .trim_start_matches("• ")
            .replace("**", "")
            .replace('`', "");
        let cleaned = cleaned.trim();
        if cleaned.is_empty() {
            continue;
        }
        let (entry_text, contributor) = extract_contributor_from_entry(cleaned);
        if entry_text.is_empty() {
            continue;
        }
        let cat = current_cat.unwrap_or_else(|| classify_changelog_entry_fallback(&entry_text));
        buckets
            .entry(cat)
            .or_default()
            .push(ChangelogEntry {
                text: entry_text,
                contributor,
            });
    }

    let mut sections = Vec::new();
    for cat in ChangelogCategory::ORDER {
        if let Some(entries) = buckets.remove(&cat) {
            if !entries.is_empty() {
                sections.push(ChangelogSection {
                    category: cat,
                    entries,
                });
            }
        }
    }
    if sections.is_empty() {
        sections.push(ChangelogSection {
            category: ChangelogCategory::OtherChanges,
            entries: vec![ChangelogEntry {
                text: "体验优化与问题修复".to_string(),
                contributor: None,
            }],
        });
    }
    sections
}

/// Consumes `just_updated_summary.json` if present (and matching or newer than `current_version`),
/// or falls back to the built-in summary when `last_seen_version` is non-empty and differs from
/// `current_version`. Purely path-parameterized so unit tests never touch live AppData.
pub fn load_and_consume_post_update_summary_from(
    summary_path: &Path,
    current_version: &str,
    last_seen_version: &str,
) -> Option<PostUpdateSummary> {
    let cur_norm = normalize_version(current_version);
    if summary_path.is_file() {
        let parsed = fs::read_to_string(summary_path)
            .ok()
            .and_then(|txt| serde_json::from_str::<PostUpdateSummary>(&txt).ok());
        // Always consume once so stale/invalid marker files never loop forever.
        let _ = fs::remove_file(summary_path);

        if let Some(mut summary) = parsed {
            let sum_norm = normalize_version(&summary.version);
            let version_ok = sum_norm.is_empty()
                || sum_norm == cur_norm
                || match (parse_semver(&cur_norm), parse_semver(&sum_norm)) {
                    (Some(cur), Some(sum)) => sum >= cur,
                    _ => true,
                };
            if version_ok {
                if sum_norm.is_empty() {
                    summary.version = cur_norm.clone();
                } else {
                    summary.version = sum_norm;
                }
                if summary.notes.trim().is_empty() {
                    summary.notes = embedded_changelog_summary(&summary.version);
                }
                return Some(summary);
            }
        }
    }

    let seen_norm = normalize_version(last_seen_version);
    if !seen_norm.is_empty() && seen_norm != cur_norm {
        return Some(PostUpdateSummary {
            version: cur_norm.clone(),
            notes: embedded_changelog_summary(&cur_norm),
            installed_at: String::new(),
        });
    }

    None
}

pub fn load_and_consume_post_update_summary(
    current_version: &str,
    last_seen_version: &str,
) -> Option<PostUpdateSummary> {
    if let Some(path) = post_update_summary_path() {
        load_and_consume_post_update_summary_from(&path, current_version, last_seen_version)
    } else {
        let cur_norm = normalize_version(current_version);
        let seen_norm = normalize_version(last_seen_version);
        if !seen_norm.is_empty() && seen_norm != cur_norm {
            Some(PostUpdateSummary {
                version: cur_norm.clone(),
                notes: embedded_changelog_summary(&cur_norm),
                installed_at: String::new(),
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_changelog_summary_v0214_covers_key_features() {
        let s14 = embedded_changelog_summary("v0.2.14");
        assert!(s14.contains("v0.2.14"));
        assert!(s14.contains("已修复 Bug"));
        assert!(s14.contains("Issue #2"));
        assert!(s14.contains("系统托盘"));
        assert!(s14.contains("跟随系统默认"));
        assert!(s14.contains("心动模式"));
        assert!(s14.contains("私人 FM"));
        assert!(s14.contains("一起听"));
        assert!(s14.contains("AMPLibraryAgent"));
        assert!(s14.contains("NAS"));
        assert!(s14.contains("多源上传资料库"));
        assert!(s14.contains("Spotify"));
        assert!(s14.contains("实验性"));
        assert!(s14.contains("Bug"));

        let s13 = embedded_changelog_summary("0.2.13");
        assert!(s13.contains("v0.2.13"));
        assert!(s13.contains("极简模式"));
    }

    #[test]
    fn embedded_changelog_summary_v0215_covers_key_features() {
        let s15 = embedded_changelog_summary("v0.2.15");
        assert!(s15.contains("v0.2.15"));
        assert!(s15.contains("已修复 Bug"));
        assert!(s15.contains("新增与优化"));
        assert!(s15.contains("MC#"));
        assert!(s15.contains(".ogg"));
        assert!(s15.contains("进度条倒退"));
        assert!(s15.contains("弹簧震荡"));
        assert!(s15.contains("x-bg"));
        assert!(s15.contains("系统托盘"));
        assert!(s15.contains("艺人头像"));
        assert!(s15.contains("清晰度三档设置"));
        assert!(s15.contains("呼吸三点"));
        assert!(s15.contains("小白条"));
        assert!(s15.contains("Alt+←"));
        assert!(s15.contains("下一首播放"));
        assert!(s15.contains("多艺人"));
        assert!(s15.contains("杜比全景声"));
    }

    #[test]
    fn embedded_changelog_summary_v0216_covers_key_features() {
        let s16 = embedded_changelog_summary("v0.2.16");
        assert!(s16.contains("v0.2.16"));
        assert!(s16.contains("已修复 Bug"));
        assert!(s16.contains("新增与优化"));
        assert!(s16.contains("实验性 / 说明"));
        assert!(s16.contains("MC#"));
        assert!(s16.contains(".ogg"));
        assert!(s16.contains("进度条倒退"));
        assert!(s16.contains("弹簧震荡"));
        assert!(s16.contains("x-bg"));
        assert!(s16.contains("系统托盘"));
        assert!(s16.contains("艺人头像"));
        assert!(s16.contains("清晰度三档设置"));
        assert!(s16.contains("呼吸三点"));
        assert!(s16.contains("小白条"));
        assert!(s16.contains("Alt+←"));
        assert!(s16.contains("下一首播放"));
        assert!(s16.contains("多艺人"));
        assert!(s16.contains("杜比全景声"));
        assert!(s16.contains("后台零渲染引擎"));
        assert!(s16.contains("锁残留自愈"));
        assert!(s16.contains("不推荐"));
        assert!(s16.contains("AAC 256kbps"));
        assert!(s16.contains("Spotify"));
    }

    #[test]
    fn embedded_changelog_summary_v0217_covers_key_features() {
        let s17 = embedded_changelog_summary("v0.2.17");
        assert!(s17.contains("v0.2.17"));
        assert!(s17.contains("新增内容"));
        assert!(s17.contains("Bug 修复"));
        assert!(s17.contains("界面无响应诊断"));
        assert!(s17.contains("卡死日志"));
        assert!(s17.contains("超时保护"));
        assert!(s17.contains("横幅提醒"));
        assert!(s17.contains("未播放歌曲时点击下一首或上一首"));
        assert!(s17.contains("持续转圈加载"));
        assert!(s17.contains("本地/NAS 离线文件"));
        assert!(s17.contains("动态封面释放"));
        assert!(s17.contains("退出卡住"));
    }

    #[test]
    fn embedded_changelog_summary_v030_covers_key_features() {
        let s30 = embedded_changelog_summary("v0.3.0");
        assert!(s30.contains("v0.3.0"));
        assert!(s30.contains("新增内容"));
        assert!(s30.contains("Bug 修复"));
        assert!(s30.contains("其他改动"));
        assert!(s30.contains("本地音乐"));
        assert!(s30.contains("QQ 音乐扫码登录"));
        assert!(s30.contains("繁体歌词自动隐藏翻译"));
        assert!(s30.contains("拖动进度条"));
        assert!(s30.contains("延时或偏快"));
        assert!(s30.contains("色彩断层"));
    }

    #[test]
    fn embedded_changelog_summary_v031_covers_key_features() {
        let s31 = embedded_changelog_summary("v0.3.1");
        assert!(s31.contains("v0.3.1"));
        assert!(s31.contains("新增内容"));
        assert!(s31.contains("Bug 修复"));
        assert!(s31.contains("其他改动"));
        assert!(s31.contains("浅色模式"));
        assert!(s31.contains("WASAPI 独占输出"));
        assert!(s31.contains("全局播放/暂停/切歌快捷键"));
        assert!(s31.contains("AudioLink"));
        assert!(s31.contains("按钮抖动"));
        assert!(s31.contains("AMExclusive"));
    }

    #[test]
    fn embedded_changelog_summary_v040_covers_key_features() {
        let s40 = embedded_changelog_summary("v0.4.0");
        assert!(s40.contains("v0.4.0"));
        assert!(s40.contains("新增内容"));
        assert!(s40.contains("Bug 修复"));
        assert!(s40.contains("其他改动"));
        assert!(s40.contains("桌面悬浮歌词"));
        assert!(s40.contains("单层描边开关"));
        assert!(s40.contains("自定义音源"));
        assert!(s40.contains("OGG"));
        assert!(s40.contains("订阅的合集"));
        assert!(s40.contains("Cover Flow"));
    }

    #[test]
    fn embedded_changelog_summary_v041_covers_key_features() {
        let s41 = embedded_changelog_summary("v0.4.1");
        assert!(s41.contains("v0.4.1"));
        assert!(s41.contains("新增内容"));
        assert!(s41.contains("Bug 修复"));
        assert!(s41.contains("其他改动"));
        assert!(s41.contains("酷狗音乐"));
        assert!(s41.contains("插件系统"));
        assert!(s41.contains("独立无边框设置窗口"));
        assert!(s41.contains("翻译浮窗"));
        assert!(s41.contains("默认关闭"));
    }

    #[test]
    fn embedded_changelog_history_after_041_excludes_041_and_orders_newest_first() {
        let blocks = embedded_changelog_history_after_041("0.5.1");
        let versions: Vec<&str> = blocks.iter().map(|b| b.version.as_str()).collect();
        assert_eq!(versions, vec!["0.5.1", "0.5.0"]);
        for b in &blocks {
            assert!(parse_semver(&b.version).unwrap() > (0, 4, 1));
            assert!(b.sections.len() >= 3, "expected 3 sections in {}", b.version);
        }
        let newer = embedded_changelog_history_after_041("0.5.2");
        assert_eq!(newer[0].version, "0.5.2");
        assert_eq!(newer[1].version, "0.5.1");
        assert_eq!(newer[2].version, "0.5.0");
    }

    /// Answers each connection with the next script entry: the bytes to send for a request that
    /// starts at `offset`, and closes. Returns the address and the offsets that were asked for.
    fn serve(
        answers: Vec<Box<dyn Fn(usize) -> Vec<u8> + Send>>,
    ) -> (String, std::thread::JoinHandle<Vec<usize>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/setup.exe", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut offsets = Vec::new();
            for answer in answers {
                let (mut conn, _) = listener.accept().unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    conn.read_exact(&mut byte).unwrap();
                    head.push(byte[0]);
                }
                let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
                let offset = head
                    .split_once("bytes=")
                    .and_then(|(_, r)| r.split_once('-'))
                    .map_or(0, |(n, _)| n.parse().unwrap());
                offsets.push(offset);
                conn.write_all(&answer(offset)).unwrap();
            }
            offsets
        });
        (url, handle)
    }

    fn installer_bytes() -> Vec<u8> {
        let mut v = b"MZ".to_vec();
        v.extend((0..40_000u32).map(|i| (i % 251) as u8));
        v
    }

    fn partial(body: &[u8], offset: usize, sent: usize) -> Vec<u8> {
        let status = if offset > 0 { "206 Partial Content" } else { "200 OK" };
        let mut v = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len() - offset
        )
        .into_bytes();
        v.extend_from_slice(&body[offset..(offset + sent).min(body.len())]);
        v
    }

    fn run_fetch(url: &str, part: &Path, sha: Option<&str>) -> Result<String, String> {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
            .block_on(fetch_to_part(&client, url, part, sha, &mut |_, _| {}, None))
    }

    #[test]
    fn a_broken_download_goes_on_where_it_stopped() {
        let dir = crate::paths::ScopedTestDataDir::temp_unique("update_resume");
        let part = dir.root().join("setup.exe.part");
        let body = installer_bytes();
        let sha = sha256_hex(&body);
        let (b1, b2) = (body.clone(), body.clone());
        let (url, server) = serve(vec![
            Box::new(move |o| partial(&b1, o, 10_000)),
            Box::new(move |o| partial(&b2, o, usize::MAX >> 1)),
        ]);
        assert_eq!(run_fetch(&url, &part, Some(&sha)), Ok(sha));
        assert_eq!(server.join().unwrap(), [0, 10_000]);
        assert_eq!(fs::read(&part).unwrap(), body);
    }

    #[test]
    fn a_part_of_another_file_is_downloaded_again() {
        let dir = crate::paths::ScopedTestDataDir::temp_unique("update_stale_part");
        let part = dir.root().join("setup.exe.part");
        fs::write(&part, vec![7u8; 500]).unwrap();
        let body = installer_bytes();
        let sha = sha256_hex(&body);
        let (b1, b2) = (body.clone(), body.clone());
        let (url, server) = serve(vec![
            Box::new(move |o| partial(&b1, o, usize::MAX >> 1)),
            Box::new(move |o| partial(&b2, o, usize::MAX >> 1)),
        ]);
        assert_eq!(run_fetch(&url, &part, Some(&sha)), Ok(sha));
        assert_eq!(server.join().unwrap(), [500, 0]);
        assert_eq!(fs::read(&part).unwrap(), body);
    }

    #[test]
    fn a_file_that_never_fits_its_checksum_ends_the_download() {
        let dir = crate::paths::ScopedTestDataDir::temp_unique("update_wrong_sum");
        let part = dir.root().join("setup.exe.part");
        let body = installer_bytes();
        let wrong = sha256_hex(b"another file");
        let answer = |sent: usize| -> Box<dyn Fn(usize) -> Vec<u8> + Send> {
            let body = body.clone();
            Box::new(move |o| partial(&body, o, sent))
        };
        // The line breaks every time, so no try starts at the beginning and ends at the end.
        let all = usize::MAX >> 1;
        let (url, server) = serve(vec![answer(10_000), answer(all), answer(10_000), answer(all)]);
        assert!(run_fetch(&url, &part, Some(&wrong)).is_err());
        assert_eq!(server.join().unwrap(), [0, 10_000, 0, 10_000]);
        assert!(!part.exists());
    }

    #[test]
    fn without_a_checksum_nothing_is_continued() {
        let dir = crate::paths::ScopedTestDataDir::temp_unique("update_no_sum");
        let part = dir.root().join("setup.exe.part");
        fs::write(&part, vec![7u8; 500]).unwrap();
        let body = installer_bytes();
        let (url, server) = serve(vec![Box::new(move |o| partial(&body, o, 10_000))]);
        assert!(run_fetch(&url, &part, None).is_err());
        assert_eq!(server.join().unwrap(), [0]);
        assert!(!part.exists());
    }

    #[test]
    fn format_display_version_handles_release_and_dev_timestamp() {
        assert_eq!(format_display_version("0.4.1", "release", ""), "v0.4.1");
        assert_eq!(format_display_version("v0.4.1", "", "2026-12-22 22:30"), "v0.4.1");
        assert_eq!(format_display_version("0.4.1", "dev", ""), "v0.4.1-dev");
        assert_eq!(
            format_display_version("0.4.1", "dev", "2026-12-22 22:30"),
            "v0.4.1-dev (2026-12-22 22:30)"
        );
        // Pure SemVer parsing still ignores `-dev` suffix
        assert_eq!(parse_semver("0.4.1-dev"), Some((0, 4, 1)));
        assert!(is_newer_version("0.4.1", "v0.4.2"));
        assert!(!is_newer_version("0.4.1", "v0.4.1-dev"));
    }

    #[test]
    fn parse_structured_changelog_categorizes_and_extracts_contributors() {
        let md = "\
AM Light v0.4.1 更新概要 / What's New:
### 新增内容
- 新增无损直通独占输出（贡献者：@ShiomiMio）
- 新增独立设置窗口（贡献者：@N20xDuli）
### Bug 修复
- 修复 Spotify 授权中断 by @JayJiang511 in https://github.com/N20xDuli/AM-Light/pull/14
- 修复 B 站竖屏清晰度 by @ShiomiMio in #17
### 其他改动
- 优化播放时 CPU 占用 (@ShiomiMio)
## New Contributors
- @ShiomiMio made their first contribution in https://github.com/N20xDuli/AM-Light/pull/12
**Windows x64 安装包校验（SHA-256）**
- `AM-Light-Setup-v0.4.1-x64.exe`: `0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef`
**Full Changelog**: https://github.com/N20xDuli/AM-Light/compare/v0.4.0...v0.4.1";

        let secs = parse_structured_changelog(md);
        assert_eq!(secs.len(), 3);
        assert_eq!(secs[0].category, ChangelogCategory::NewFeatures);
        assert_eq!(secs[0].entries[0].text, "新增无损直通独占输出");
        assert_eq!(secs[0].entries[0].contributor.as_deref(), Some("@ShiomiMio"));
        assert_eq!(secs[0].entries[1].text, "新增独立设置窗口");
        assert_eq!(secs[0].entries[1].contributor, None, "repo owner excluded");

        assert_eq!(secs[1].category, ChangelogCategory::BugFixes);
        assert_eq!(secs[1].entries[0].contributor.as_deref(), Some("@JayJiang511"));
        assert!(secs[1].entries[0].text.contains("(#14)"));
        assert!(!secs[1].entries[0].text.contains("https://"));
        assert_eq!(secs[1].entries[1].contributor.as_deref(), Some("@ShiomiMio"));
        assert!(secs[1].entries[1].text.contains("(#17)"));

        assert_eq!(secs[2].category, ChangelogCategory::OtherChanges);
        assert_eq!(secs[2].entries[0].contributor.as_deref(), Some("@ShiomiMio"));
        assert_eq!(secs[2].entries[0].text, "优化播放时 CPU 占用");

        // Auto-classification when headings are omitted
        let plain = "- 新增某功能\n- 修复某崩溃\n- 实验性功能提示\n- 调整间距";
        let auto = parse_structured_changelog(plain);
        assert_eq!(auto.len(), 4);
        assert_eq!(auto[0].category, ChangelogCategory::NewFeatures);
        assert_eq!(auto[1].category, ChangelogCategory::BugFixes);
        assert_eq!(auto[2].category, ChangelogCategory::OtherChanges);
        assert_eq!(auto[3].category, ChangelogCategory::Experimental);
    }

    #[test]
    fn update_channel_serde_and_file_reader_default_to_stable() {
        #[derive(Deserialize)]
        struct Wrapper {
            #[serde(default)]
            update_channel: UpdateChannel,
        }
        let missing: Wrapper = serde_json::from_str("{}").unwrap();
        assert_eq!(missing.update_channel, UpdateChannel::Stable);
        let pre: Wrapper = serde_json::from_str(r#"{"update_channel":"prerelease"}"#).unwrap();
        assert_eq!(pre.update_channel, UpdateChannel::Prerelease);
        assert_eq!(
            serde_json::to_string(&UpdateChannel::Prerelease).unwrap(),
            r#""prerelease""#
        );

        let dir = crate::paths::ScopedTestDataDir::temp_unique("update_channel_read");
        let p = dir.root().join("settings.json");
        fs::write(&p, r#"{"update_channel":"prerelease"}"#).unwrap();
        assert_eq!(read_update_channel_from_paths(&[p.clone()]), UpdateChannel::Prerelease);
        fs::write(&p, r#"{}"#).unwrap();
        assert_eq!(read_update_channel_from_paths(&[p]), UpdateChannel::Stable);
    }

    #[test]
    fn prerelease_channel_parses_and_ranks_rolling_dev_and_semver() {
        let dev_json = serde_json::json!({
            "tag_name": "dev",
            "name": "AM Light v0.4.1-dev (2026-12-27 12:11)",
            "prerelease": true,
            "draft": false,
            "body": "dev notes",
            "html_url": "https://github.com/N20xDuli/AM-Light/releases/tag/dev",
            "assets": [{
                "name": "AM-Light-Setup-dev-x64.exe",
                "browser_download_url": "https://example.com/AM-Light-Setup-dev-x64.exe",
                "updated_at": "2026-12-27T04:22:09Z"
            }]
        });
        assert!(parse_github_release_json_for_channel(&dev_json, UpdateChannel::Stable).is_err());
        let dev = parse_github_release_json_for_channel(&dev_json, UpdateChannel::Prerelease).unwrap();
        assert_eq!(dev.tag, "dev");
        assert_eq!(dev.version, "0.4.1-dev (2026-12-27 12:11)");

        let dev_asset_ts = serde_json::json!({
            "tag_name": "dev",
            "name": "AM Light Dev",
            "prerelease": true,
            "draft": false,
            "assets": [{
                "name": "AM-Light-Setup-dev-x64.exe",
                "browser_download_url": "https://example.com/AM-Light-Setup-dev-x64.exe",
                "updated_at": "2026-12-27T04:22:09Z"
            }]
        });
        let dev_fb =
            parse_github_release_json_for_channel(&dev_asset_ts, UpdateChannel::Prerelease).unwrap();
        assert_eq!(dev_fb.version, "0.0.0-dev (2026-12-27 04:22)");

        let stable_041 = serde_json::json!({
            "tag_name": "v0.4.1",
            "name": "AM Light v0.4.1",
            "prerelease": false,
            "draft": false,
            "assets": [{
                "name": "AM-Light-Setup-v0.4.1-x64.exe",
                "browser_download_url": "https://example.com/AM-Light-Setup-v0.4.1-x64.exe"
            }]
        });
        let draft_050 = serde_json::json!({
            "tag_name": "v0.5.0",
            "name": "AM Light v0.5.0",
            "prerelease": false,
            "draft": true,
            "assets": [{
                "name": "AM-Light-Setup-v0.5.0-x64.exe",
                "browser_download_url": "https://example.com/AM-Light-Setup-v0.5.0-x64.exe"
            }]
        });
        let beta_1 = serde_json::json!({
            "tag_name": "v0.4.2-beta.1",
            "name": "AM Light v0.4.2-beta.1",
            "prerelease": true,
            "draft": false,
            "assets": [{
                "name": "AM-Light-Setup-v0.4.2-beta.1-x64.exe",
                "browser_download_url": "https://example.com/AM-Light-Setup-v0.4.2-beta.1-x64.exe"
            }]
        });
        let beta_2 = serde_json::json!({
            "tag_name": "v0.4.2-beta.2",
            "name": "AM Light v0.4.2-beta.2",
            "prerelease": true,
            "draft": false,
            "assets": [{
                "name": "AM-Light-Setup-v0.4.2-beta.2-x64.exe",
                "browser_download_url": "https://example.com/AM-Light-Setup-v0.4.2-beta.2-x64.exe"
            }]
        });

        let list = serde_json::json!([draft_050, dev_json, stable_041]);
        assert_eq!(
            select_latest_release_from_list(&list, UpdateChannel::Stable).unwrap().tag,
            "v0.4.1"
        );
        assert_eq!(
            select_latest_release_from_list(&list, UpdateChannel::Prerelease).unwrap().tag,
            "dev"
        );
        let list_reversed = serde_json::json!([stable_041, dev_json]);
        assert_eq!(
            select_latest_release_from_list(&list_reversed, UpdateChannel::Prerelease)
                .unwrap()
                .tag,
            "dev"
        );
        let list_with_betas = serde_json::json!([stable_041, dev_json, beta_1, beta_2]);
        assert_eq!(
            select_latest_release_from_list(&list_with_betas, UpdateChannel::Prerelease)
                .unwrap()
                .tag,
            "v0.4.2-beta.2"
        );

        assert!(is_newer_version_for_channel(
            "0.4.1", "release", "", "dev", "0.4.1-dev (2026-12-27 12:11)", UpdateChannel::Prerelease
        ));
        assert!(!is_newer_version_for_channel(
            "0.4.1", "release", "", "dev", "0.4.1-dev (2026-12-27 12:11)", UpdateChannel::Stable
        ));
        assert!(is_newer_version_for_channel(
            "0.4.1", "dev", "2026-12-27 12:11", "dev", "0.4.1-dev (2026-12-27 14:00)", UpdateChannel::Prerelease
        ));
        assert!(!is_newer_version_for_channel(
            "0.4.1", "dev", "2026-12-27 12:11", "dev", "0.4.1-dev (2026-12-27 12:11)", UpdateChannel::Prerelease
        ));
        assert!(!is_newer_version_for_channel(
            "0.4.1", "dev", "2026-12-27 12:11", "v0.4.1", "0.4.1", UpdateChannel::Prerelease
        ));
        assert!(is_newer_version_for_channel(
            "0.4.2-beta.1", "release", "", "v0.4.2-beta.2", "0.4.2-beta.2", UpdateChannel::Prerelease
        ));
        assert!(is_newer_version_for_channel(
            "0.4.2-beta.2", "release", "", "v0.4.2", "0.4.2", UpdateChannel::Prerelease
        ));
    }

    #[test]
    fn build_tag_formats_display_version_and_preserves_semver_and_rank() {
        assert_eq!(
            format_display_version_with_tag("0.4.1", "release", "", "glow-v3"),
            "v0.4.1+glow-v3"
        );
        assert_eq!(
            format_display_version_with_tag("0.4.1", "dev", "2027-01-02 15:00", "glow-v3"),
            "v0.4.1-dev+glow-v3 (2027-01-02 15:00)"
        );
        assert_eq!(
            format_display_version_with_tag("0.4.1", "dev", "", "glow-v3"),
            "v0.4.1-dev+glow-v3"
        );
        assert_eq!(
            format_display_version_with_tag("0.4.1", "release", "", "  "),
            "v0.4.1"
        );
        assert_eq!(parse_semver("v0.4.1+glow-v3"), Some((0, 4, 1)));
        assert_eq!(
            parse_semver("v0.4.1-dev+glow-v3 (2027-01-02 15:00)"),
            Some((0, 4, 1))
        );
        assert_eq!(
            prerelease_rank("v0.4.1-dev+glow-v3 (2027-01-02 15:00)"),
            Some((0, 0))
        );
        assert_eq!(
            extract_dev_build_timestamp("v0.4.1-dev+glow-v3 (2027-01-02 15:00)"),
            Some("2027-01-02 15:00".to_string())
        );
    }
}
