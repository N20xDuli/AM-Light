use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

pub const APPLE_MUSIC_MS_STORE_URI: &str = "ms-windows-store://pdp/?ProductId=9PFHDD62MXS1";
pub const APPLE_MUSIC_MS_STORE_WEB_URL: &str = "https://apps.microsoft.com/detail/9PFHDD62MXS1";
pub const MODERN_CMD_TABLE_MIN_PACKAGE_VERSION: QuadVersion = QuadVersion(1, 1792, 0, 0);
pub const MODERN_11795_MIN_PACKAGE_VERSION: QuadVersion = QuadVersion(1, 1795, 0, 0);
pub const RECOMMENDED_AM_PACKAGE_VERSION: QuadVersion = QuadVersion(1, 1795, 14598, 0);
pub const RECOMMENDED_AGENT_FILE_VERSION: QuadVersion = QuadVersion(1, 7, 3, 57);
pub const MODERN_AGENT_FILE_MIN_VERSION: QuadVersion = QuadVersion(1, 7, 0, 0);
pub const MODERN_11795_AGENT_FILE_MIN_VERSION: QuadVersion = QuadVersion(1, 7, 3, 0);

const PLAYBACK_CMD_BASE_ID: u32 = 5000;
const APPLE_MUSIC_PKG_PREFIX: &str = "AppleInc.AppleMusicWin_";

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct QuadVersion(pub u16, pub u16, pub u16, pub u16);

impl QuadVersion {
    pub fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.trim().split('.');
        let a = parts.next()?.parse::<u16>().ok()?;
        let b = parts.next()?.parse::<u16>().ok()?;
        let c = parts.next()?.parse::<u16>().ok()?;
        let d = parts.next()?.parse::<u16>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self(a, b, c, d))
    }
}

impl fmt::Display for QuadVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}.{}", self.0, self.1, self.2, self.3)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AmpProfileId {
    Modern11795Plus,
    Modern11792Plus,
    LegacyPre11792,
    CustomPeExtracted,
}

impl AmpProfileId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Modern11795Plus => "Modern11795Plus",
            Self::Modern11792Plus => "Modern11792Plus",
            Self::LegacyPre11792 => "LegacyPre11792",
            Self::CustomPeExtracted => "CustomPeExtracted",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandResolutionSource {
    PeStaticTable,
    VersionRegistry,
    LiveProbeFallback,
}

impl CommandResolutionSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PeStaticTable => "PeStaticTable",
            Self::VersionRegistry => "VersionRegistry",
            Self::LiveProbeFallback => "LiveProbeFallback",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackCommandTable {
    pub start_or_queue_playback: u32,
    pub play: u32,
    pub pause: u32,
    pub stop: u32,
    pub skip_previous: u32,
    pub skip_next: u32,
    pub set_shuffle_mode: u32,
    pub set_repeat_mode: u32,
    pub set_position: u32,
    pub set_position_with_confirmation: u32,
    pub set_volume: u32,
    pub get_lyrics: u32,
    pub get_play_queue_state: u32,
    pub play_play_queue_item: u32,
    pub delete_play_queue_items: u32,
    pub clear_play_queue_section: u32,
    pub get_prefs: u32,
    pub set_prefs: u32,
}

impl PlaybackCommandTable {
    pub const LEGACY_PRE_11792: Self = Self {
        start_or_queue_playback: 5000,
        play: 5001,
        pause: 5002,
        stop: 5003,
        skip_previous: 5006,
        skip_next: 5007,
        set_shuffle_mode: 5008,
        set_repeat_mode: 5009,
        set_position: 5010,
        set_position_with_confirmation: 5011,
        set_volume: 5013,
        get_lyrics: 5023,
        get_play_queue_state: 5025,
        play_play_queue_item: 5027,
        delete_play_queue_items: 5029,
        clear_play_queue_section: 5030,
        get_prefs: 5031,
        set_prefs: 5032,
    };

    pub const MODERN_11792_PLUS: Self = Self {
        start_or_queue_playback: 5000,
        play: 5001,
        pause: 5002,
        stop: 5003,
        skip_previous: 5006,
        skip_next: 5007,
        set_shuffle_mode: 5008,
        set_repeat_mode: 5009,
        set_position: 5010,
        set_position_with_confirmation: 5011,
        set_volume: 5013,
        get_lyrics: 5028,
        get_play_queue_state: 5030,
        play_play_queue_item: 5032,
        delete_play_queue_items: 5034,
        clear_play_queue_section: 5035,
        get_prefs: 5036,
        set_prefs: 5037,
    };

    /// Verified against Microsoft Store `AppleInc.AppleMusicWin_1.1795.14598.0` (`AMPLibraryAgent.exe` `1.7.3.57`):
    /// Apple inserted `SeekToDateWithConfirmation (5013)` and `SetTargetPlayRate (5014)`, shifting
    /// `SetVolume` to `5015` and `GetLyrics..SetPrefs` by `+1` (`5029..5038`).
    pub const MODERN_11795_PLUS: Self = Self {
        start_or_queue_playback: 5000,
        play: 5001,
        pause: 5002,
        stop: 5003,
        skip_previous: 5006,
        skip_next: 5007,
        set_shuffle_mode: 5008,
        set_repeat_mode: 5009,
        set_position: 5010,
        set_position_with_confirmation: 5011,
        set_volume: 5015,
        get_lyrics: 5029,
        get_play_queue_state: 5031,
        play_play_queue_item: 5033,
        delete_play_queue_items: 5035,
        clear_play_queue_section: 5036,
        get_prefs: 5037,
        set_prefs: 5038,
    };

    pub fn from_extracted_map(
        commands: &BTreeMap<u32, String>,
        fallback: Self,
    ) -> (Self, usize) {
        let mut table = fallback;
        let mut matched = 0usize;
        for (&id, name) in commands {
            match name.as_str() {
                "StartOrQueuePlayback" => {
                    table.start_or_queue_playback = id;
                    matched += 1;
                }
                "Play" => {
                    table.play = id;
                    matched += 1;
                }
                "Pause" => {
                    table.pause = id;
                    matched += 1;
                }
                "Stop" => {
                    table.stop = id;
                    matched += 1;
                }
                "SkipPrevious" => {
                    table.skip_previous = id;
                    matched += 1;
                }
                "SkipNext" => {
                    table.skip_next = id;
                    matched += 1;
                }
                "SetShuffleMode" => {
                    table.set_shuffle_mode = id;
                    matched += 1;
                }
                "SetRepeatMode" => {
                    table.set_repeat_mode = id;
                    matched += 1;
                }
                "SetPosition" => {
                    table.set_position = id;
                    matched += 1;
                }
                "SetPositionWithConfirmation" => {
                    table.set_position_with_confirmation = id;
                    matched += 1;
                }
                "SetVolume" => {
                    table.set_volume = id;
                    matched += 1;
                }
                "GetLyrics" => {
                    table.get_lyrics = id;
                    matched += 1;
                }
                "GetPlayQueueState" => {
                    table.get_play_queue_state = id;
                    matched += 1;
                }
                "PlayPlayQueueItem" => {
                    table.play_play_queue_item = id;
                    matched += 1;
                }
                "DeletePlayQueueItems" => {
                    table.delete_play_queue_items = id;
                    matched += 1;
                }
                "ClearPlayQueueSection" => {
                    table.clear_play_queue_section = id;
                    matched += 1;
                }
                "GetPrefs" => {
                    table.get_prefs = id;
                    matched += 1;
                }
                "SetPrefs" => {
                    table.set_prefs = id;
                    matched += 1;
                }
                _ => {}
            }
        }
        (table, matched)
    }

    pub fn diff_against(&self, baseline: &Self, baseline_name: &str) -> Vec<String> {
        let pairs: [(&str, u32, u32); 18] = [
            (
                "StartOrQueuePlayback",
                self.start_or_queue_playback,
                baseline.start_or_queue_playback,
            ),
            ("Play", self.play, baseline.play),
            ("Pause", self.pause, baseline.pause),
            ("Stop", self.stop, baseline.stop),
            ("SkipPrevious", self.skip_previous, baseline.skip_previous),
            ("SkipNext", self.skip_next, baseline.skip_next),
            (
                "SetShuffleMode",
                self.set_shuffle_mode,
                baseline.set_shuffle_mode,
            ),
            (
                "SetRepeatMode",
                self.set_repeat_mode,
                baseline.set_repeat_mode,
            ),
            ("SetPosition", self.set_position, baseline.set_position),
            (
                "SetPositionWithConfirmation",
                self.set_position_with_confirmation,
                baseline.set_position_with_confirmation,
            ),
            ("SetVolume", self.set_volume, baseline.set_volume),
            ("GetLyrics", self.get_lyrics, baseline.get_lyrics),
            (
                "GetPlayQueueState",
                self.get_play_queue_state,
                baseline.get_play_queue_state,
            ),
            (
                "PlayPlayQueueItem",
                self.play_play_queue_item,
                baseline.play_play_queue_item,
            ),
            (
                "DeletePlayQueueItems",
                self.delete_play_queue_items,
                baseline.delete_play_queue_items,
            ),
            (
                "ClearPlayQueueSection",
                self.clear_play_queue_section,
                baseline.clear_play_queue_section,
            ),
            ("GetPrefs", self.get_prefs, baseline.get_prefs),
            ("SetPrefs", self.set_prefs, baseline.set_prefs),
        ];

        let mut notes = Vec::new();
        for (name, actual, expected) in pairs {
            if actual != expected {
                notes.push(format!("{name}: PE={actual} vs {baseline_name}={expected}"));
            }
        }
        notes
    }

    pub fn matching_known_profile(&self) -> AmpProfileId {
        if *self == Self::MODERN_11795_PLUS {
            AmpProfileId::Modern11795Plus
        } else if *self == Self::MODERN_11792_PLUS {
            AmpProfileId::Modern11792Plus
        } else if *self == Self::LEGACY_PRE_11792 {
            AmpProfileId::LegacyPre11792
        } else {
            AmpProfileId::CustomPeExtracted
        }
    }
}

impl Default for PlaybackCommandTable {
    fn default() -> Self {
        Self::MODERN_11795_PLUS
    }
}

#[derive(Clone, Copy, Debug)]
pub struct KnownAmpProfile {
    pub id: AmpProfileId,
    pub label: &'static str,
    pub min_package_version: QuadVersion,
    pub min_agent_file_version: QuadVersion,
    pub cmd_table: PlaybackCommandTable,
}

/// Explicitly tracked `AMPLibraryAgent` playback command profiles across Microsoft Store releases.
pub const KNOWN_PROFILES: &[KnownAmpProfile] = &[
    KnownAmpProfile {
        id: AmpProfileId::LegacyPre11792,
        label: "Legacy (< 1.1792.0.0)",
        min_package_version: QuadVersion(1, 0, 0, 0),
        min_agent_file_version: QuadVersion(1, 0, 0, 0),
        cmd_table: PlaybackCommandTable::LEGACY_PRE_11792,
    },
    KnownAmpProfile {
        id: AmpProfileId::Modern11792Plus,
        label: "Modern (1.1792.x)",
        min_package_version: MODERN_CMD_TABLE_MIN_PACKAGE_VERSION,
        min_agent_file_version: MODERN_AGENT_FILE_MIN_VERSION,
        cmd_table: PlaybackCommandTable::MODERN_11792_PLUS,
    },
    KnownAmpProfile {
        id: AmpProfileId::Modern11795Plus,
        label: "Modern (>= 1.1795.0.0)",
        min_package_version: MODERN_11795_MIN_PACKAGE_VERSION,
        min_agent_file_version: MODERN_11795_AGENT_FILE_MIN_VERSION,
        cmd_table: PlaybackCommandTable::MODERN_11795_PLUS,
    },
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AmpCompatReport {
    pub installed: bool,
    pub package_version: Option<QuadVersion>,
    pub agent_file_version: Option<QuadVersion>,
    pub exe_path: Option<String>,
    /// Upgrade threshold is the backend command-table branch:
    /// true when `!installed`, OR `package_version < Some(MODERN_CMD_TABLE_MIN_PACKAGE_VERSION)` (`< 1.1792.0.0`),
    /// OR (if package_version is None) `agent_file_version < Some(QuadVersion(1, 7, 0, 0))`.
    pub is_outdated: bool,
    pub profile_id: AmpProfileId,
    pub resolution_source: CommandResolutionSource,
    pub cmd_table: PlaybackCommandTable,
    pub extracted_command_count: usize,
    pub profile_diff_notes: Vec<String>,
    pub live_verified: bool,
    pub live_probe_note: Option<String>,
}

impl Default for AmpCompatReport {
    fn default() -> Self {
        Self {
            installed: false,
            package_version: None,
            agent_file_version: None,
            exe_path: None,
            is_outdated: true,
            profile_id: AmpProfileId::Modern11795Plus,
            resolution_source: CommandResolutionSource::VersionRegistry,
            cmd_table: PlaybackCommandTable::MODERN_11795_PLUS,
            extracted_command_count: 0,
            profile_diff_notes: Vec::new(),
            live_verified: false,
            live_probe_note: None,
        }
    }
}

impl AmpCompatReport {
    pub fn version_display(&self) -> String {
        match (self.package_version, self.agent_file_version) {
            (Some(pv), Some(fv)) => format!("Apple Music {pv} (Agent {fv})"),
            (Some(pv), None) => format!("Apple Music {pv}"),
            (None, Some(fv)) => format!("AMPLibraryAgent {fv}"),
            (None, None) => {
                if self.installed {
                    "Apple Music (版本未知)".to_string()
                } else {
                    "未检测到 Apple Music".to_string()
                }
            }
        }
    }

    pub fn core_cmd_summary(&self) -> String {
        let c = &self.cmd_table;
        format!(
            "Play={} · Skip={}/{} · Lyrics={} · Queue={} · Prefs={}/{}",
            c.start_or_queue_playback,
            c.skip_previous,
            c.skip_next,
            c.get_lyrics,
            c.get_play_queue_state,
            c.get_prefs,
            c.set_prefs
        )
    }
}

pub fn compute_is_outdated(
    installed: bool,
    package_version: Option<QuadVersion>,
    agent_file_version: Option<QuadVersion>,
) -> bool {
    if !installed {
        return true;
    }
    if let Some(pv) = package_version {
        pv < MODERN_CMD_TABLE_MIN_PACKAGE_VERSION
    } else {
        agent_file_version < Some(MODERN_AGENT_FILE_MIN_VERSION)
    }
}

pub fn select_profile_by_version(
    package_version: Option<QuadVersion>,
    agent_file_version: Option<QuadVersion>,
) -> (AmpProfileId, PlaybackCommandTable) {
    if let Some(pv) = package_version {
        let mut chosen = KNOWN_PROFILES[0];
        for prof in KNOWN_PROFILES {
            if pv >= prof.min_package_version {
                chosen = *prof;
            }
        }
        return (chosen.id, chosen.cmd_table);
    }
    if let Some(fv) = agent_file_version {
        let mut chosen = KNOWN_PROFILES[0];
        for prof in KNOWN_PROFILES {
            if fv >= prof.min_agent_file_version {
                chosen = *prof;
            }
        }
        return (chosen.id, chosen.cmd_table);
    }
    (
        AmpProfileId::Modern11795Plus,
        PlaybackCommandTable::MODERN_11795_PLUS,
    )
}

/// Parses `AppleInc.AppleMusicWin_1.1792.39942.0_x64__nzyj5cx40ttqa` -> `Some(QuadVersion(1, 1792, 39942, 0))`.
pub fn parse_apple_music_package_version(package_full_name: &str) -> Option<QuadVersion> {
    let trimmed = package_full_name.trim();
    if trimmed.len() <= APPLE_MUSIC_PKG_PREFIX.len() {
        return None;
    }
    if !trimmed
        .as_bytes()
        .get(..APPLE_MUSIC_PKG_PREFIX.len())
        .is_some_and(|b| b.eq_ignore_ascii_case(APPLE_MUSIC_PKG_PREFIX.as_bytes()))
    {
        return None;
    }
    let rest = &trimmed[APPLE_MUSIC_PKG_PREFIX.len()..];
    let ver_part = rest.split('_').next()?;
    QuadVersion::parse(ver_part)
}

fn extract_package_version_from_path(path: &Path) -> Option<QuadVersion> {
    for comp in path.components() {
        if let Some(seg) = comp.as_os_str().to_str() {
            if let Some(v) = parse_apple_music_package_version(seg) {
                return Some(v);
            }
        }
    }
    None
}

#[derive(Clone, Copy, Debug)]
struct PeSection {
    name: [u8; 8],
    virtual_size: u32,
    virtual_addr: u32,
    raw_size: u32,
    raw_offset: u32,
    characteristics: u32,
}

impl PeSection {
    fn is_executable(&self) -> bool {
        (self.characteristics & 0x2000_0000) != 0 || self.name.starts_with(b".text")
    }

    fn is_rsrc(&self) -> bool {
        self.name.starts_with(b".rsrc")
    }
}

struct PeImage<'a> {
    bytes: &'a [u8],
    sections: Vec<PeSection>,
}

#[inline]
fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let slice = bytes.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
fn read_i32_le(bytes: &[u8], off: usize) -> Option<i32> {
    let slice = bytes.get(off..off.checked_add(4)?)?;
    Some(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

impl<'a> PeImage<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" {
            return None;
        }
        let pe_off = read_u32_le(bytes, 0x3C)? as usize;
        if bytes.get(pe_off..pe_off.checked_add(4)?)? != b"PE\0\0" {
            return None;
        }
        let num_sections = read_u16_le(bytes, pe_off.checked_add(6)?)? as usize;
        let opt_hdr_size = read_u16_le(bytes, pe_off.checked_add(20)?)? as usize;
        if num_sections == 0 || num_sections > 128 {
            return None;
        }
        let opt_off = pe_off.checked_add(24)?;
        let magic = read_u16_le(bytes, opt_off)?;
        if magic != 0x020B {
            // Require PE32+ (x64)
            return None;
        }
        let sec_table_off = opt_off.checked_add(opt_hdr_size)?;
        let mut sections = Vec::with_capacity(num_sections);
        for i in 0..num_sections {
            let o = sec_table_off.checked_add(i.checked_mul(40)?)?;
            let hdr = bytes.get(o..o.checked_add(40)?)?;
            let mut name = [0u8; 8];
            name.copy_from_slice(&hdr[0..8]);
            let virtual_size = read_u32_le(hdr, 8)?;
            let virtual_addr = read_u32_le(hdr, 12)?;
            let raw_size = read_u32_le(hdr, 16)?;
            let raw_offset = read_u32_le(hdr, 20)?;
            let characteristics = read_u32_le(hdr, 36)?;
            sections.push(PeSection {
                name,
                virtual_size,
                virtual_addr,
                raw_size,
                raw_offset,
                characteristics,
            });
        }
        Some(Self { bytes, sections })
    }

    fn rva_to_offset(&self, rva: u32) -> Option<usize> {
        for sec in &self.sections {
            let span = sec.virtual_size.max(sec.raw_size);
            if rva >= sec.virtual_addr && rva < sec.virtual_addr.saturating_add(span) {
                let delta = (rva - sec.virtual_addr) as usize;
                if delta < sec.raw_size as usize {
                    let off = (sec.raw_offset as usize).checked_add(delta)?;
                    if off < self.bytes.len() {
                        return Some(off);
                    }
                }
            }
        }
        None
    }

    fn offset_to_rva(&self, off: usize) -> Option<u32> {
        for sec in &self.sections {
            let ro = sec.raw_offset as usize;
            let rs = sec.raw_size as usize;
            if off >= ro && off < ro.saturating_add(rs) {
                let delta = (off - ro) as u32;
                return sec.virtual_addr.checked_add(delta);
            }
        }
        None
    }

    fn read_cstr_ascii_ident(&self, rva: u32) -> Option<String> {
        let off = self.rva_to_offset(rva)?;
        let tail = self.bytes.get(off..)?;
        let max_len = tail.len().min(96);
        let nul_pos = tail[..max_len].iter().position(|&b| b == 0)?;
        if nul_pos < 2 {
            return None;
        }
        let raw = &tail[..nul_pos];
        if !raw[0].is_ascii_alphabetic() {
            return None;
        }
        if !raw
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
        {
            return None;
        }
        std::str::from_utf8(raw).ok().map(|s| s.to_string())
    }

    /// Decodes an x64 switch case stub: `48 8D 05 <disp32> C3` (`lea rax, [rip+disp32]; ret`)
    /// and resolves the NUL-terminated ASCII command name it returns.
    fn decode_lea_rax_ret_str(&self, stub_rva: u32) -> Option<String> {
        let off = self.rva_to_offset(stub_rva)?;
        let stub = self.bytes.get(off..off.checked_add(8)?)?;
        if stub[0] != 0x48 || stub[1] != 0x8D || stub[2] != 0x05 || stub[7] != 0xC3 {
            return None;
        }
        let disp = i32::from_le_bytes([stub[3], stub[4], stub[5], stub[6]]) as i64;
        let target_i64 = (stub_rva as i64).checked_add(7)?.checked_add(disp)?;
        let str_rva = u32::try_from(target_i64).ok()?;
        self.read_cstr_ascii_ident(str_rva)
    }

    fn decode_jump_table(
        &self,
        jt_off: usize,
        max_entries: usize,
        stop_on_invalid: bool,
    ) -> BTreeMap<u32, String> {
        let mut out = BTreeMap::new();
        for i in 0..max_entries {
            let Some(entry_off) = jt_off.checked_add(i.saturating_mul(4)) else {
                break;
            };
            let Some(entry_rva) = read_u32_le(self.bytes, entry_off) else {
                break;
            };
            if let Some(name) = self.decode_lea_rax_ret_str(entry_rva) {
                out.insert(PLAYBACK_CMD_BASE_ID + i as u32, name);
            } else if stop_on_invalid {
                break;
            }
        }
        out
    }

    fn is_valid_playback_command_map(map: &BTreeMap<u32, String>) -> bool {
        if map.len() < 10 {
            return false;
        }
        if map.get(&PLAYBACK_CMD_BASE_ID).map(String::as_str) != Some("StartOrQueuePlayback") {
            return false;
        }
        let has_play = map.values().any(|v| v == "Play");
        let has_pause = map.values().any(|v| v == "Pause");
        let has_stop = map.values().any(|v| v == "Stop");
        let has_vol = map.values().any(|v| v == "SetVolume");
        has_play && has_pause && has_stop && has_vol
    }

    /// Strategy A: Direct switch-prologue pattern match for `PlaybackCommandToString`:
    /// `add ecx, -5000` (`81 C1 78 EC FF FF`) or `sub ecx, 5000` (`81 E9 88 13 00 00`),
    /// followed by `cmp ecx, <max>` (`83 F9 <u8>` / `81 F9 <u32>`) and
    /// `mov <reg>, [<base> + rcx*4 + jt_rva]` (`8B 8C 8A <u32>` or general SIB `*4` load).
    fn extract_via_switch_pattern(&self) -> Option<BTreeMap<u32, String>> {
        const ADD_ECX_NEG_5000: [u8; 6] = [0x81, 0xC1, 0x78, 0xEC, 0xFF, 0xFF];
        const SUB_ECX_5000: [u8; 6] = [0x81, 0xE9, 0x88, 0x13, 0x00, 0x00];

        for sec in &self.sections {
            if !sec.is_executable() {
                continue;
            }
            let start = sec.raw_offset as usize;
            let end = start.saturating_add(sec.raw_size as usize).min(self.bytes.len());
            if end <= start + 16 {
                continue;
            }
            let slice = &self.bytes[start..end];
            let mut rel = 0usize;
            while rel + 6 <= slice.len() {
                if slice[rel..rel + 6] == ADD_ECX_NEG_5000 || slice[rel..rel + 6] == SUB_ECX_5000 {
                    let window_start = rel + 6;
                    let window_end = (window_start + 48).min(slice.len());
                    let win = &slice[window_start..window_end];

                    // Parse `cmp ecx, <max>`
                    let mut max_case: Option<usize> = None;
                    for i in 0..win.len().saturating_sub(2) {
                        if win[i] == 0x83 && win[i + 1] == 0xF9 {
                            let m = win[i + 2] as usize;
                            if (9..=512).contains(&m) {
                                max_case = Some(m);
                                break;
                            }
                        } else if i + 5 < win.len() && win[i] == 0x81 && win[i + 1] == 0xF9 {
                            let m = u32::from_le_bytes([
                                win[i + 2],
                                win[i + 3],
                                win[i + 4],
                                win[i + 5],
                            ]) as usize;
                            if (9..=512).contains(&m) {
                                max_case = Some(m);
                                break;
                            }
                        }
                    }

                    if let Some(max_c) = max_case {
                        // Parse `mov <reg>, [<base> + rcx*4 + jt_rva]`
                        // Exact MSVC x64: `8B 8C 8A <jt_rva>` (`mov ecx, [rdx + rcx*4 + disp32]`)
                        for i in 0..win.len().saturating_sub(6) {
                            let is_exact_mov =
                                win[i] == 0x8B && win[i + 1] == 0x8C && win[i + 2] == 0x8A;
                            let is_sib_rcx4_disp32 = win[i] == 0x8B
                                && (win[i + 1] & 0xC7) == 0x84
                                && (win[i + 2] & 0xF8) == 0x88; // scale=4 (10), index=RCX (001)
                            if is_exact_mov || is_sib_rcx4_disp32 {
                                let jt_rva = u32::from_le_bytes([
                                    win[i + 3],
                                    win[i + 4],
                                    win[i + 5],
                                    win[i + 6],
                                ]);
                                if let Some(jt_off) = self.rva_to_offset(jt_rva) {
                                    let map = self.decode_jump_table(jt_off, max_c + 1, false);
                                    if Self::is_valid_playback_command_map(&map) {
                                        return Some(map);
                                    }
                                }
                            }
                        }
                    }
                }
                rel += 1;
            }
        }
        None
    }

    /// Strategy B: General `jt[0] == case0_rva` scan.
    /// Locates `"StartOrQueuePlayback\0"` -> finds `lea rax, [rip+disp32]; ret` referencing it
    /// -> finds the 32-bit RVA jump table whose first entry equals `case0_rva` and verifies
    /// consecutive `lea rax, [rip+disp32]; ret` entries pointing to ASCII command names.
    fn extract_via_case0_scan(&self) -> Option<BTreeMap<u32, String>> {
        const NEEDLE: &[u8] = b"StartOrQueuePlayback\0";
        let mut str_rvas = Vec::new();
        let mut search_from = 0usize;
        while search_from + NEEDLE.len() <= self.bytes.len() {
            let Some(pos) = find_subslice(&self.bytes[search_from..], NEEDLE) else {
                break;
            };
            let abs = search_from + pos;
            if let Some(rva) = self.offset_to_rva(abs) {
                str_rvas.push(rva);
            }
            search_from = abs + 1;
        }
        if str_rvas.is_empty() {
            return None;
        }

        // Locate all `48 8D 05 <disp32> C3` referencing any `StartOrQueuePlayback` RVA
        let mut case0_rvas = Vec::new();
        for sec in &self.sections {
            if !sec.is_executable() {
                continue;
            }
            let start = sec.raw_offset as usize;
            let end = start.saturating_add(sec.raw_size as usize).min(self.bytes.len());
            if end <= start + 8 {
                continue;
            }
            let slice = &self.bytes[start..end];
            let mut rel = 0usize;
            while rel + 8 <= slice.len() {
                if slice[rel] == 0x48
                    && slice[rel + 1] == 0x8D
                    && slice[rel + 2] == 0x05
                    && slice[rel + 7] == 0xC3
                {
                    let abs = start + rel;
                    if let Some(stub_rva) = self.offset_to_rva(abs) {
                        let disp = read_i32_le(slice, rel + 3).unwrap_or(0) as i64;
                        if let Some(target_i64) = (stub_rva as i64)
                            .checked_add(7)
                            .and_then(|v| v.checked_add(disp))
                        {
                            if let Ok(target_rva) = u32::try_from(target_i64) {
                                if str_rvas.contains(&target_rva) {
                                    case0_rvas.push(stub_rva);
                                }
                            }
                        }
                    }
                }
                rel += 1;
            }
        }
        if case0_rvas.is_empty() {
            return None;
        }

        // Locate 32-bit RVA jump table where `jt[0] == case0_rva`
        for case0_rva in case0_rvas {
            let needle4 = case0_rva.to_le_bytes();
            let mut from = 0usize;
            while from + 4 <= self.bytes.len() {
                let Some(pos) = find_subslice(&self.bytes[from..], &needle4) else {
                    break;
                };
                let jt_off = from + pos;
                let map = self.decode_jump_table(jt_off, 256, true);
                if Self::is_valid_playback_command_map(&map) {
                    return Some(map);
                }
                from = jt_off + 1;
            }
        }

        None
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    let first = needle[0];
    let limit = haystack.len() - needle.len();
    let mut i = 0usize;
    while i <= limit {
        if haystack[i] == first && &haystack[i..i + needle.len()] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Extracts `PlaybackCommandToString` (`5000..`) directly from a PE32+ `AMPLibraryAgent.exe` image.
pub fn extract_playback_commands_from_pe(bytes: &[u8]) -> Option<BTreeMap<u32, String>> {
    let pe = PeImage::parse(bytes)?;
    pe.extract_via_switch_pattern()
        .or_else(|| pe.extract_via_case0_scan())
}

fn scan_vs_fixed_file_info_in_slice(slice: &[u8]) -> Option<QuadVersion> {
    const SIG: [u8; 4] = [0xBD, 0x04, 0xEF, 0xFE]; // 0xFEEF04BD LE
    let mut from = 0usize;
    while from + 52 <= slice.len() {
        let Some(pos) = find_subslice(&slice[from..], &SIG) else {
            break;
        };
        let abs = from + pos;
        if abs + 52 <= slice.len() {
            let struc_ver = read_u32_le(slice, abs + 4).unwrap_or(0);
            let ms = read_u32_le(slice, abs + 8).unwrap_or(0);
            let ls = read_u32_le(slice, abs + 12).unwrap_or(0);
            // Standard VS_FIXEDFILEINFO has dwStrucVersion == 0x00010000
            if struc_ver == 0x0001_0000 && (ms != 0 || ls != 0) {
                return Some(QuadVersion(
                    (ms >> 16) as u16,
                    (ms & 0xFFFF) as u16,
                    (ls >> 16) as u16,
                    (ls & 0xFFFF) as u16,
                ));
            }
        }
        from = abs + 4;
    }
    None
}

/// Parses `VS_FIXEDFILEINFO` (`0xFEEF04BD` LE -> file version MS/LS DWORDs at `+8/+12`) directly
/// from `AMPLibraryAgent.exe` bytes without spawning subprocesses or loading extra DLLs.
pub fn parse_vs_fixed_file_info_version(bytes: &[u8]) -> Option<QuadVersion> {
    if let Some(pe) = PeImage::parse(bytes) {
        for sec in &pe.sections {
            if sec.is_rsrc() {
                let start = sec.raw_offset as usize;
                let end = start.saturating_add(sec.raw_size as usize).min(bytes.len());
                if end > start {
                    if let Some(v) = scan_vs_fixed_file_info_in_slice(&bytes[start..end]) {
                        return Some(v);
                    }
                }
            }
        }
    }
    scan_vs_fixed_file_info_in_slice(bytes)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PeCacheKey {
    exe_path: String,
    file_size: u64,
    mtime_nanos: u128,
}

#[derive(Clone, Debug)]
struct PeCacheEntry {
    key: PeCacheKey,
    agent_file_version: Option<QuadVersion>,
    commands: Option<BTreeMap<u32, String>>,
}

static PE_EXTRACT_CACHE: Lazy<Mutex<Option<PeCacheEntry>>> = Lazy::new(|| Mutex::new(None));

fn inspect_agent_binary_cached(
    exe_path: &Path,
) -> (Option<QuadVersion>, Option<BTreeMap<u32, String>>) {
    let Ok(meta) = fs::metadata(exe_path) else {
        return (None, None);
    };
    let file_size = meta.len();
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key = PeCacheKey {
        exe_path: exe_path.to_string_lossy().into_owned(),
        file_size,
        mtime_nanos,
    };

    if let Ok(guard) = PE_EXTRACT_CACHE.lock() {
        if let Some(entry) = guard.as_ref() {
            if entry.key == key {
                return (entry.agent_file_version, entry.commands.clone());
            }
        }
    }

    let Ok(bytes) = fs::read(exe_path) else {
        return (None, None);
    };
    let agent_file_version = parse_vs_fixed_file_info_version(&bytes);
    let commands = extract_playback_commands_from_pe(&bytes);

    if let Ok(mut guard) = PE_EXTRACT_CACHE.lock() {
        *guard = Some(PeCacheEntry {
            key,
            agent_file_version,
            commands: commands.clone(),
        });
    }

    (agent_file_version, commands)
}

#[derive(Clone, Debug, Default)]
struct InstalledAppleMusicInfo {
    package_version: Option<QuadVersion>,
    exe_path: Option<PathBuf>,
}

#[cfg(target_os = "windows")]
mod win_detect {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::null_mut;

    const HKEY_CURRENT_USER: isize = -0x7FFF_FFFF; // 0x80000001u32 as i32 as isize
    const KEY_READ: u32 = 0x0002_0019;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: isize,
            sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut isize,
        ) -> i32;
        fn RegEnumKeyExW(
            h_key: isize,
            dw_index: u32,
            lp_name: *mut u16,
            lpcch_name: *mut u32,
            lp_reserved: *mut u32,
            lp_class: *mut u16,
            lpcch_class: *mut u32,
            lpft_last_write_time: *mut c_void,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: isize,
            lp_value_name: *const u16,
            lp_reserved: *const u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        fn RegCloseKey(hkey: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            dw_process_id: u32,
        ) -> *mut c_void;
        fn QueryFullProcessImageNameW(
            h_process: *mut c_void,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn reg_read_sz(hkey: isize, value_name: &str) -> Option<String> {
        let name_w = to_wide_nul(value_name);
        let mut val_type: u32 = 0;
        let mut byte_len: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            std::ptr::null(),
            &mut val_type,
            null_mut(),
            &mut byte_len,
        );
        if rc != 0 || byte_len == 0 || (val_type != REG_SZ && val_type != REG_EXPAND_SZ) {
            return None;
        }
        let mut buf = vec![0u8; byte_len as usize];
        let rc2 = RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            std::ptr::null(),
            &mut val_type,
            buf.as_mut_ptr(),
            &mut byte_len,
        );
        if rc2 != 0 {
            return None;
        }
        let u16_count = (byte_len as usize) / 2;
        let mut wide = Vec::with_capacity(u16_count);
        for chunk in buf[..u16_count * 2].chunks_exact(2) {
            wide.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        while wide.last() == Some(&0) {
            wide.pop();
        }
        let s = String::from_utf16_lossy(&wide).trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    pub(super) fn detect_apple_music_from_registry() -> InstalledAppleMusicInfo {
        let subkey_w = to_wide_nul(
            "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\Repository\\Packages",
        );
        let mut root_key: isize = 0;
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                KEY_READ,
                &mut root_key,
            )
        };
        if rc != 0 || root_key == 0 {
            return InstalledAppleMusicInfo::default();
        }

        let mut best: Option<(QuadVersion, bool, Option<PathBuf>)> = None;
        let mut idx: u32 = 0;
        let mut name_buf = [0u16; 512];
        loop {
            let mut name_len = name_buf.len() as u32;
            let enum_rc = unsafe {
                RegEnumKeyExW(
                    root_key,
                    idx,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if enum_rc != 0 {
                break;
            }
            idx += 1;
            let key_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let Some(ver) = parse_apple_music_package_version(&key_name) else {
                continue;
            };

            let mut pkg_key: isize = 0;
            let pkg_w = to_wide_nul(&key_name);
            let mut exe_candidate: Option<PathBuf> = None;
            if unsafe { RegOpenKeyExW(root_key, pkg_w.as_ptr(), 0, KEY_READ, &mut pkg_key) } == 0
                && pkg_key != 0
            {
                if let Some(root_folder) = unsafe { reg_read_sz(pkg_key, "PackageRootFolder") } {
                    exe_candidate = Some(PathBuf::from(root_folder).join("AMPLibraryAgent.exe"));
                }
                unsafe {
                    let _ = RegCloseKey(pkg_key);
                }
            }

            let exists = exe_candidate.as_deref().is_some_and(Path::exists);
            let replace = match &best {
                None => true,
                Some((best_ver, best_exists, _)) => {
                    ver > *best_ver || (ver == *best_ver && exists && !*best_exists)
                }
            };
            if replace {
                best = Some((ver, exists, exe_candidate));
            }
        }

        unsafe {
            let _ = RegCloseKey(root_key);
        }

        match best {
            Some((ver, _, exe_path)) => InstalledAppleMusicInfo {
                package_version: Some(ver),
                exe_path,
            },
            None => InstalledAppleMusicInfo::default(),
        }
    }

    pub(super) fn query_process_image_path(pid: u32) -> Option<PathBuf> {
        if pid == 0 {
            return None;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
            let _ = CloseHandle(h);
            if ok == 0 || len == 0 {
                return None;
            }
            let raw = String::from_utf16_lossy(&buf[..len as usize]);
            let clean = raw.strip_prefix("\\\\?\\").unwrap_or(&raw);
            let path = PathBuf::from(clean);
            path.exists().then_some(path)
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win_detect {
    use super::*;

    pub(super) fn detect_apple_music_from_registry() -> InstalledAppleMusicInfo {
        InstalledAppleMusicInfo::default()
    }

    pub(super) fn query_process_image_path(_pid: u32) -> Option<PathBuf> {
        None
    }
}

/// Builds a full `AmpCompatReport` from pre-discovered metadata and optional PE-extracted command map.
/// Separated as a pure function so every profile branch, diff check, and upgrade threshold can be
/// deterministically unit-tested.
pub fn resolve_compat_report_from_parts(
    installed: bool,
    package_version: Option<QuadVersion>,
    agent_file_version: Option<QuadVersion>,
    exe_path: Option<String>,
    extracted_commands: Option<BTreeMap<u32, String>>,
) -> (AmpCompatReport, Option<BTreeMap<u32, String>>) {
    let (baseline_profile_id, baseline_table) =
        select_profile_by_version(package_version, agent_file_version);
    let is_outdated = compute_is_outdated(installed, package_version, agent_file_version);

    let extracted_count = extracted_commands.as_ref().map_or(0, BTreeMap::len);
    let (profile_id, resolution_source, cmd_table, profile_diff_notes) =
        if let Some(ref cmds) = extracted_commands {
            let (pe_table, matched_core) =
                PlaybackCommandTable::from_extracted_map(cmds, baseline_table);
            if matched_core >= 9 {
                let diff_notes = pe_table.diff_against(&baseline_table, baseline_profile_id.as_str());
                let resolved_profile = pe_table.matching_known_profile();
                (
                    resolved_profile,
                    CommandResolutionSource::PeStaticTable,
                    pe_table,
                    diff_notes,
                )
            } else {
                (
                    baseline_profile_id,
                    CommandResolutionSource::VersionRegistry,
                    baseline_table,
                    vec![format!(
                        "PE 仅匹配到 {matched_core}/18 核心指令，已回退至 {}",
                        baseline_profile_id.as_str()
                    )],
                )
            }
        } else {
            (
                baseline_profile_id,
                CommandResolutionSource::VersionRegistry,
                baseline_table,
                Vec::new(),
            )
        };

    let report = AmpCompatReport {
        installed,
        package_version,
        agent_file_version,
        exe_path,
        is_outdated,
        profile_id,
        resolution_source,
        cmd_table,
        extracted_command_count: extracted_count,
        profile_diff_notes,
        live_verified: false,
        live_probe_note: None,
    };

    (report, extracted_commands)
}

pub fn resolve_compat_report_for_pid(
    agent_pid: Option<u32>,
) -> (AmpCompatReport, Option<BTreeMap<u32, String>>) {
    let reg = win_detect::detect_apple_music_from_registry();
    let live_exe = agent_pid.and_then(win_detect::query_process_image_path).filter(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("AMPLibraryAgent.exe"))
    });

    let chosen_exe = live_exe.or(reg.exe_path);
    let package_version = chosen_exe
        .as_deref()
        .and_then(extract_package_version_from_path)
        .or(reg.package_version);
    let installed = package_version.is_some()
        || chosen_exe.as_deref().is_some_and(Path::exists);

    let (agent_file_version, extracted_commands) = match chosen_exe.as_deref() {
        Some(path) if path.exists() => inspect_agent_binary_cached(path),
        _ => (None, None),
    };

    let exe_path_str = chosen_exe.map(|p| p.to_string_lossy().into_owned());
    resolve_compat_report_from_parts(
        installed,
        package_version,
        agent_file_version,
        exe_path_str,
        extracted_commands,
    )
}

pub fn detect_and_resolve_offline() -> AmpCompatReport {
    resolve_compat_report_for_pid(None).0
}

pub fn dump_command_table_to_log(
    report: &AmpCompatReport,
    full_commands: Option<&BTreeMap<u32, String>>,
) {
    let pkg_str = report
        .package_version
        .map(|v| v.to_string())
        .unwrap_or_else(|| "none".to_string());
    let file_str = report
        .agent_file_version
        .map(|v| v.to_string())
        .unwrap_or_else(|| "none".to_string());
    let exe_str = report.exe_path.as_deref().unwrap_or("<none>");
    let live_note = report.live_probe_note.as_deref().unwrap_or("-");

    crate::logger::info(
        "amp_compat",
        &format!(
            "AM-Light v{} | installed={} pkg={} agent_file={} outdated={} (<{}) | profile={} source={} live_verified={} probe=[{}] | extracted={} | core=[{}] | exe={}",
            env!("CARGO_PKG_VERSION"),
            report.installed,
            pkg_str,
            file_str,
            report.is_outdated,
            MODERN_CMD_TABLE_MIN_PACKAGE_VERSION,
            report.profile_id.as_str(),
            report.resolution_source.as_str(),
            report.live_verified,
            live_note,
            report.extracted_command_count,
            report.core_cmd_summary(),
            exe_str,
        ),
    );

    if !report.profile_diff_notes.is_empty() {
        crate::logger::warn(
            "amp_compat",
            &format!(
                "Profile diff notes ({}): {}",
                report.profile_diff_notes.len(),
                report.profile_diff_notes.join("; ")
            ),
        );
    }

    if let Some(cmds) = full_commands {
        if !cmds.is_empty() {
            let entries: Vec<String> = cmds.iter().map(|(id, name)| format!("{id}={name}")).collect();
            for (idx, chunk) in entries.chunks(10).enumerate() {
                crate::logger::info(
                    "amp_compat",
                    &format!("CommandTable[{idx}]: {}", chunk.join(", ")),
                );
            }
        }
    }
    crate::logger::flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Constructs a valid minimal PE32+ (x64) image in memory containing `.text`, `.rdata`, and `.rsrc`,
    /// with optional switch prologue (`add ecx, -5000; cmp ecx, max; mov ecx, [rdx+rcx*4+jt_rva]`),
    /// `lea rax, [rip+disp32]; ret` stubs, RVA jump table, and `VS_FIXEDFILEINFO`.
    fn build_synthetic_pe(
        commands: &[&str],
        include_switch_prologue: bool,
        file_version: Option<QuadVersion>,
    ) -> Vec<u8> {
        let mut buf = vec![0u8; 0x5000];
        // DOS header
        buf[0..2].copy_from_slice(b"MZ");
        let pe_off: usize = 0x80;
        buf[0x3C..0x40].copy_from_slice(&(pe_off as u32).to_le_bytes());

        // PE signature + COFF header
        buf[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
        buf[pe_off + 4..pe_off + 6].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
        buf[pe_off + 6..pe_off + 8].copy_from_slice(&3u16.to_le_bytes()); // 3 sections
        let opt_size: u16 = 0xF0;
        buf[pe_off + 20..pe_off + 22].copy_from_slice(&opt_size.to_le_bytes());
        // Optional header magic (PE32+)
        buf[pe_off + 24..pe_off + 26].copy_from_slice(&0x020Bu16.to_le_bytes());

        // Section headers at pe_off + 24 + 0xF0 = 0x188
        let sec_off = pe_off + 24 + opt_size as usize;
        let write_sec = |b: &mut [u8],
                         idx: usize,
                         name: &[u8; 8],
                         va: u32,
                         vs: u32,
                         ro: u32,
                         rs: u32,
                         ch: u32| {
            let o = sec_off + idx * 40;
            b[o..o + 8].copy_from_slice(name);
            b[o + 8..o + 12].copy_from_slice(&vs.to_le_bytes());
            b[o + 12..o + 16].copy_from_slice(&va.to_le_bytes());
            b[o + 16..o + 20].copy_from_slice(&rs.to_le_bytes());
            b[o + 20..o + 24].copy_from_slice(&ro.to_le_bytes());
            b[o + 36..o + 40].copy_from_slice(&ch.to_le_bytes());
        };
        // .text:  VA=0x1000, Raw=0x0400, Size=0x1800
        write_sec(
            &mut buf,
            0,
            b".text\0\0\0",
            0x1000,
            0x1800,
            0x0400,
            0x1800,
            0x6000_0020,
        );
        // .rdata: VA=0x3000, Raw=0x1C00, Size=0x1800
        write_sec(
            &mut buf,
            1,
            b".rdata\0\0",
            0x3000,
            0x1800,
            0x1C00,
            0x1800,
            0x4000_0040,
        );
        // .rsrc:  VA=0x5000, Raw=0x3400, Size=0x0800
        write_sec(
            &mut buf,
            2,
            b".rsrc\0\0\0",
            0x5000,
            0x0800,
            0x3400,
            0x0800,
            0x4000_0040,
        );

        // Lay out strings in .rdata (raw 0x1C00 -> VA 0x3000)
        let mut str_cursor_off = 0x1C20usize;
        let mut str_rvas = Vec::with_capacity(commands.len());
        for &cmd in commands {
            let rva = 0x3000u32 + (str_cursor_off - 0x1C00) as u32;
            str_rvas.push(rva);
            let bytes = cmd.as_bytes();
            buf[str_cursor_off..str_cursor_off + bytes.len()].copy_from_slice(bytes);
            buf[str_cursor_off + bytes.len()] = 0;
            str_cursor_off += bytes.len() + 1;
        }

        // Lay out case stubs in .text starting at raw 0x0500 (VA 0x1100)
        let stubs_base_off = 0x0500usize;
        let mut stub_rvas = Vec::with_capacity(commands.len());
        for (i, &str_rva) in str_rvas.iter().enumerate() {
            let stub_off = stubs_base_off + i * 8;
            let stub_rva = 0x1000u32 + (stub_off - 0x0400) as u32;
            stub_rvas.push(stub_rva);
            let disp = (str_rva as i64 - (stub_rva as i64 + 7)) as i32;
            buf[stub_off..stub_off + 3].copy_from_slice(&[0x48, 0x8D, 0x05]);
            buf[stub_off + 3..stub_off + 7].copy_from_slice(&disp.to_le_bytes());
            buf[stub_off + 7] = 0xC3;
        }

        // Lay out RVA jump table in .text at raw 0x1200 (VA 0x1E00)
        let jt_off = 0x1200usize;
        let jt_rva = 0x1000u32 + (jt_off - 0x0400) as u32;
        for (i, &stub_rva) in stub_rvas.iter().enumerate() {
            let o = jt_off + i * 4;
            buf[o..o + 4].copy_from_slice(&stub_rva.to_le_bytes());
        }

        if include_switch_prologue && !commands.is_empty() {
            let p = 0x0420usize;
            // add ecx, -5000
            buf[p..p + 6].copy_from_slice(&[0x81, 0xC1, 0x78, 0xEC, 0xFF, 0xFF]);
            // cmp ecx, (len - 1)
            let max_c = (commands.len() - 1) as u8;
            buf[p + 6..p + 9].copy_from_slice(&[0x83, 0xF9, max_c]);
            // ja default
            buf[p + 9..p + 15].copy_from_slice(&[0x0F, 0x87, 0x10, 0x00, 0x00, 0x00]);
            // mov ecx, [rdx + rcx*4 + jt_rva]
            buf[p + 15..p + 18].copy_from_slice(&[0x8B, 0x8C, 0x8A]);
            buf[p + 18..p + 22].copy_from_slice(&jt_rva.to_le_bytes());
            // add rcx, rdx; jmp rcx
            buf[p + 22..p + 27].copy_from_slice(&[0x48, 0x03, 0xCA, 0xFF, 0xE1]);
        }

        if let Some(fv) = file_version {
            let r = 0x3440usize;
            buf[r..r + 4].copy_from_slice(&0xFEEF_04BDu32.to_le_bytes());
            buf[r + 4..r + 8].copy_from_slice(&0x0001_0000u32.to_le_bytes());
            let ms = ((fv.0 as u32) << 16) | (fv.1 as u32);
            let ls = ((fv.2 as u32) << 16) | (fv.3 as u32);
            buf[r + 8..r + 12].copy_from_slice(&ms.to_le_bytes());
            buf[r + 12..r + 16].copy_from_slice(&ls.to_le_bytes());
        }

        buf
    }

    #[test]
    fn quad_version_parse_order_display_and_package_name() {
        let v1 = QuadVersion::parse("1.1540.23042.0").unwrap();
        let v2 = QuadVersion::parse("1.1792.0.0").unwrap();
        let v3 = QuadVersion::parse("1.1792.39942.0").unwrap();
        assert!(v1 < v2);
        assert!(v2 < v3);
        assert_eq!(v3.to_string(), "1.1792.39942.0");
        assert!(QuadVersion::parse("1.1792.0").is_none());
        assert!(QuadVersion::parse("1.1792.0.0.1").is_none());

        assert_eq!(
            parse_apple_music_package_version(
                "AppleInc.AppleMusicWin_1.1792.39942.0_x64__nzyj5cx40ttqa"
            ),
            Some(QuadVersion(1, 1792, 39942, 0))
        );
        assert_eq!(
            parse_apple_music_package_version("Microsoft.WindowsStore_22401.1401.1.0_x64"),
            None
        );
    }

    #[test]
    fn parse_apple_music_package_version_never_panics_on_cjk_straddling_prefix_len() {
        // 8 CJK chars = 24 bytes: byte 23 (`APPLE_MUSIC_PKG_PREFIX.len()`) falls inside char #8.
        let cjk_dir = "全部媒体测试目录_1.1792.39942.0";
        assert!(cjk_dir.len() > APPLE_MUSIC_PKG_PREFIX.len());
        assert!(!cjk_dir.is_char_boundary(APPLE_MUSIC_PKG_PREFIX.len()));
        assert_eq!(parse_apple_music_package_version(cjk_dir), None);
        assert_eq!(
            extract_package_version_from_path(Path::new(
                r"C:\Program Files\全部媒体测试目录_1.1792.39942.0\AMPLibraryAgent.exe"
            )),
            None
        );
    }

    #[test]
    fn outdated_threshold_and_version_profile_switching() {
        // Not installed -> outdated
        assert!(compute_is_outdated(false, None, None));
        assert!(compute_is_outdated(
            false,
            Some(RECOMMENDED_AM_PACKAGE_VERSION),
            Some(RECOMMENDED_AGENT_FILE_VERSION)
        ));

        // Package version strictly below 1.1792.0.0 -> outdated + LegacyPre11792
        let legacy_pkg = Some(QuadVersion(1, 1791, 65535, 0));
        assert!(compute_is_outdated(true, legacy_pkg, Some(QuadVersion(1, 6, 9, 0))));
        let (pid, tbl) = select_profile_by_version(legacy_pkg, None);
        assert_eq!(pid, AmpProfileId::LegacyPre11792);
        assert_eq!(tbl.get_lyrics, 5023);
        assert_eq!(tbl.get_play_queue_state, 5025);
        assert_eq!(tbl.get_prefs, 5031);
        assert_eq!(tbl.set_prefs, 5032);

        // Package version == 1.1792.0.0 -> NOT outdated + Modern11792Plus
        let boundary_pkg = Some(QuadVersion(1, 1792, 0, 0));
        assert!(!compute_is_outdated(true, boundary_pkg, None));
        let (pid2, tbl2) = select_profile_by_version(boundary_pkg, None);
        assert_eq!(pid2, AmpProfileId::Modern11792Plus);
        assert_eq!(tbl2.set_volume, 5013);
        assert_eq!(tbl2.get_lyrics, 5028);
        assert_eq!(tbl2.get_play_queue_state, 5030);
        assert_eq!(tbl2.get_prefs, 5036);
        assert_eq!(tbl2.set_prefs, 5037);

        // Package version == 1.1795.14598.0 (Agent 1.7.3.57) -> NOT outdated + Modern11795Plus
        let modern_11795_pkg = Some(QuadVersion(1, 1795, 14598, 0));
        assert!(!compute_is_outdated(true, modern_11795_pkg, Some(QuadVersion(1, 7, 3, 57))));
        let (pid3, tbl3) = select_profile_by_version(modern_11795_pkg, None);
        assert_eq!(pid3, AmpProfileId::Modern11795Plus);
        assert_eq!(tbl3.set_volume, 5015);
        assert_eq!(tbl3.get_lyrics, 5029);
        assert_eq!(tbl3.get_play_queue_state, 5031);
        assert_eq!(tbl3.play_play_queue_item, 5033);
        assert_eq!(tbl3.delete_play_queue_items, 5035);
        assert_eq!(tbl3.clear_play_queue_section, 5036);
        assert_eq!(tbl3.get_prefs, 5037);
        assert_eq!(tbl3.set_prefs, 5038);

        // Package version None fallback to agent_file_version
        assert!(compute_is_outdated(true, None, Some(QuadVersion(1, 6, 9, 99))));
        assert!(!compute_is_outdated(true, None, Some(QuadVersion(1, 7, 0, 0))));
        assert_eq!(
            select_profile_by_version(None, Some(QuadVersion(1, 7, 3, 57))).0,
            AmpProfileId::Modern11795Plus
        );
        assert!(compute_is_outdated(true, None, None));
    }

    #[test]
    fn synthetic_pe_extracts_both_switch_pattern_and_general_scan_plus_vs_fixed_file_info() {
        let mut cmds = vec![
            "StartOrQueuePlayback",        // 5000
            "Play",                        // 5001
            "Pause",                       // 5002
            "Stop",                        // 5003
            "Cmd4",                        // 5004
            "Cmd5",                        // 5005
            "SkipPrevious",                // 5006
            "SkipNext",                    // 5007
            "Cmd8",                        // 5008
            "Cmd9",                        // 5009
            "SetPosition",                 // 5010
            "SetPositionWithConfirmation", // 5011
            "Cmd12",                       // 5012
            "SetVolume",                   // 5013
        ];
        while cmds.len() < 28 {
            cmds.push("Placeholder");
        }
        cmds.push("GetLyrics"); // 5028
        cmds.push("ReportLyrics"); // 5029
        cmds.push("GetPlayQueueState"); // 5030
        while cmds.len() < 36 {
            cmds.push("Placeholder");
        }
        cmds.push("GetPrefs"); // 5036
        cmds.push("SetPrefs"); // 5037

        // 1. Direct switch pattern + VS_FIXEDFILEINFO
        let pe_with_switch =
            build_synthetic_pe(&cmds, true, Some(QuadVersion(1, 7, 0, 156)));
        assert_eq!(
            parse_vs_fixed_file_info_version(&pe_with_switch),
            Some(QuadVersion(1, 7, 0, 156))
        );
        let map1 = extract_playback_commands_from_pe(&pe_with_switch).expect("switch extraction");
        assert_eq!(map1.len(), cmds.len());
        assert_eq!(map1.get(&5028).map(String::as_str), Some("GetLyrics"));
        assert_eq!(map1.get(&5030).map(String::as_str), Some("GetPlayQueueState"));
        assert_eq!(map1.get(&5036).map(String::as_str), Some("GetPrefs"));
        assert_eq!(map1.get(&5037).map(String::as_str), Some("SetPrefs"));

        // 2. General case0_rva scan (NO switch prologue!)
        let pe_no_switch = build_synthetic_pe(&cmds, false, None);
        assert_eq!(parse_vs_fixed_file_info_version(&pe_no_switch), None);
        let map2 = extract_playback_commands_from_pe(&pe_no_switch).expect("case0 scan extraction");
        assert_eq!(map2, map1);

        // 3. Future shifted binary -> CustomPeExtracted + populated profile_diff_notes!
        let mut shifted_cmds = cmds.clone();
        shifted_cmds.insert(20, "FutureNewFeatureA");
        shifted_cmds.insert(21, "FutureNewFeatureB");
        let pe_shifted = build_synthetic_pe(&shifted_cmds, true, Some(QuadVersion(1, 8, 0, 1)));
        let map_shifted = extract_playback_commands_from_pe(&pe_shifted).unwrap();
        let (report, _) = resolve_compat_report_from_parts(
            true,
            Some(QuadVersion(1, 1850, 100, 0)),
            Some(QuadVersion(1, 8, 0, 1)),
            Some("C:\\Fake\\AMPLibraryAgent.exe".to_string()),
            Some(map_shifted),
        );
        assert!(!report.is_outdated);
        assert_eq!(report.profile_id, AmpProfileId::CustomPeExtracted);
        assert_eq!(report.resolution_source, CommandResolutionSource::PeStaticTable);
        assert_eq!(report.cmd_table.get_lyrics, 5030);
        assert_eq!(report.cmd_table.get_play_queue_state, 5032);
        assert_eq!(report.cmd_table.get_prefs, 5038);
        assert_eq!(report.cmd_table.set_prefs, 5039);
        assert!(!report.profile_diff_notes.is_empty());
    }

    #[test]
    fn real_local_amp_library_agent_pe_extraction_if_installed() {
        let (report, full_cmds) = resolve_compat_report_for_pid(None);
        if !report.installed {
            // Machine without Microsoft Store Apple Music: verify graceful uninstalled report
            assert!(report.is_outdated);
            return;
        }
        assert!(report.package_version.is_some());
        if let Some(ref exe) = report.exe_path {
            if Path::new(exe).exists() {
                assert!(
                    report.agent_file_version.is_some(),
                    "Should parse VS_FIXEDFILEINFO from real AMPLibraryAgent.exe"
                );
                let cmds = full_cmds.expect("Should extract jump table from real AMPLibraryAgent.exe");
                assert!(
                    cmds.len() >= 55,
                    "Expected >= 55 extracted commands, got {}",
                    cmds.len()
                );
                assert_eq!(
                    cmds.get(&5000).map(String::as_str),
                    Some("StartOrQueuePlayback")
                );
                assert_eq!(report.resolution_source, CommandResolutionSource::PeStaticTable);
                if report.package_version >= Some(MODERN_11795_MIN_PACKAGE_VERSION) {
                    assert!(!report.is_outdated);
                    assert_eq!(report.profile_id, AmpProfileId::Modern11795Plus);
                    assert_eq!(report.cmd_table.set_volume, 5015);
                    assert_eq!(report.cmd_table.get_lyrics, 5029);
                    assert_eq!(report.cmd_table.get_play_queue_state, 5031);
                    assert_eq!(report.cmd_table.play_play_queue_item, 5033);
                    assert_eq!(report.cmd_table.delete_play_queue_items, 5035);
                    assert_eq!(report.cmd_table.clear_play_queue_section, 5036);
                    assert_eq!(report.cmd_table.get_prefs, 5037);
                    assert_eq!(report.cmd_table.set_prefs, 5038);
                } else if report.package_version >= Some(MODERN_CMD_TABLE_MIN_PACKAGE_VERSION) {
                    assert!(!report.is_outdated);
                    assert_eq!(report.profile_id, AmpProfileId::Modern11792Plus);
                    assert_eq!(report.cmd_table.set_volume, 5013);
                    assert_eq!(report.cmd_table.get_lyrics, 5028);
                    assert_eq!(report.cmd_table.get_play_queue_state, 5030);
                    assert_eq!(report.cmd_table.play_play_queue_item, 5032);
                    assert_eq!(report.cmd_table.delete_play_queue_items, 5034);
                    assert_eq!(report.cmd_table.clear_play_queue_section, 5035);
                    assert_eq!(report.cmd_table.get_prefs, 5036);
                    assert_eq!(report.cmd_table.set_prefs, 5037);
                }
                assert!(!report.version_display().is_empty());
                assert!(report.core_cmd_summary().contains("Prefs="));
                dump_command_table_to_log(&report, Some(&cmds));
            }
        }
    }
}
