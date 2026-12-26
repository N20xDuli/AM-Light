use super::*;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentTrackInput {
    pub id: String,
    #[serde(default)]
    pub catalog_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub artist_name: String,
    #[serde(default)]
    pub album_name: String,
    #[serde(default)]
    pub duration_sec: f64,
    #[serde(default)]
    pub artwork_url: Option<String>,
    #[serde(default)]
    pub audio_traits: Vec<String>,
}

impl AgentTrackInput {
    #[inline]
    pub fn effective_adam_id_str(&self) -> &str {
        if let Some(cid) = &self.catalog_id {
            let trimmed = cid.trim();
            if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
                return trimmed;
            }
        }
        self.id.trim()
    }

    pub fn effective_adam_id(&self) -> String {
        self.effective_adam_id_str().to_string()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    pub connected: bool,
    pub agent_pid: Option<u32>,
    pub apple_music_ui_running: bool,
    pub client_id: u32,
    pub state_code: i32,
    pub volume: f64,
}

pub use crate::viz_support::AudioPrefs;

#[derive(Clone, Debug, Default)]
pub struct CachedTrackMeta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_sec: f64,
    pub artwork_url: Option<String>,
    pub audio_quality: Option<String>,
}

pub fn format_audio_traits_badge(traits: &[String]) -> Option<String> {
    let has_hires = traits.iter().any(|t| t == "hi-res-lossless");
    let has_lossless = traits.iter().any(|t| t == "lossless" || t == "hi-res-lossless");
    let has_atmos = traits.iter().any(|t| t == "atmos" || t == "spatial");

    match (has_hires, has_lossless, has_atmos) {
        (true, _, true) => Some("Hi-Res 无损 · 杜比全景声".to_string()),
        (true, _, false) => Some("Hi-Res 无损 ALAC".to_string()),
        (false, true, true) => Some("无损 ALAC · 杜比全景声".to_string()),
        (false, false, true) => Some("杜比全景声".to_string()),
        (false, true, false) => Some("无损 ALAC".to_string()),
        _ => None,
    }
}

pub fn format_artwork_template(template: &str, size: u32) -> String {
    let s = size.to_string();
    template
        .replace("{w}", &s)
        .replace("{h}", &s)
        .replace("{c}", "bb")
        .replace("{f}", "jpg")
}

pub fn parse_track_from_am_json(
    item: &Value,
    fallback_album: Option<&str>,
    fallback_artwork: Option<&str>,
) -> Option<AgentTrackInput> {
    let attrs = item.get("attributes")?;
    let raw_id = item.get("id").and_then(Value::as_str).unwrap_or_default();
    let play_params = attrs.get("playParams");
    let catalog_id = play_params
        .and_then(|p| p.get("catalogId"))
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .or_else(|| {
            item.pointer("/relationships/catalog/data/0/id")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
        })
        .or_else(|| {
            let pid = play_params.and_then(|p| p.get("id")).and_then(Value::as_str)?;
            if pid.chars().all(|c| c.is_ascii_digit()) {
                Some(pid.to_string())
            } else {
                None
            }
        });

    let effective_id = catalog_id
        .clone()
        .or_else(|| {
            play_params
                .and_then(|p| p.get("id"))
                .and_then(Value::as_str)
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| raw_id.to_string());

    if effective_id.is_empty() {
        return None;
    }

    let name = attrs
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("未知曲目")
        .to_string();
    let artist_name = attrs
        .get("artistName")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let album_name = attrs
        .get("albumName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.pointer("/relationships/catalog/data/0/attributes/albumName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| fallback_album.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or_default()
        .to_string();
    let duration_sec = attrs
        .get("durationInMillis")
        .and_then(Value::as_f64)
        .map(|ms| ms / 1000.0)
        .unwrap_or(0.0);

    let artwork_url = attrs
        .pointer("/artwork/url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|u| format_artwork_template(u, 600))
        .or_else(|| {
            item.pointer("/relationships/catalog/data/0/attributes/artwork/url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|u| format_artwork_template(u, 600))
        })
        .or_else(|| {
            item.pointer("/relationships/albums/data/0/attributes/artwork/url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|u| format_artwork_template(u, 600))
        })
        .or_else(|| {
            fallback_artwork
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        });

    let mut audio_traits: Vec<String> = attrs
        .get("audioTraits")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();

    if audio_traits.is_empty() {
        if let Some(cat_traits) =
            item.pointer("/relationships/catalog/data/0/attributes/audioTraits")
                .and_then(Value::as_array)
        {
            audio_traits = cat_traits
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.to_string())
                .collect();
        }
    }

    Some(AgentTrackInput {
        id: effective_id,
        catalog_id,
        kind: Some("song".to_string()),
        name,
        artist_name,
        album_name,
        duration_sec,
        artwork_url,
        audio_traits,
    })
}

/// Validates whether `cur_aid`'s cached metadata/cover may be safely aliased under `resolved_aid`.
/// Allows library IDs (`i.*`) resolving to their catalog `storeAdamID` (unless the incoming title
/// explicitly identifies a different song) or exact title+artist storefront remaps, while strictly
/// preventing Track A's cover art from ever poisoning Track B's cache entry on track transitions.
pub fn should_alias_cached_track_meta(
    cur_aid: &str,
    resolved_aid: &str,
    cur_meta: &CachedTrackMeta,
    incoming_title: Option<&str>,
    incoming_artist: Option<&str>,
) -> bool {
    let ca = cur_aid.trim();
    let ra = resolved_aid.trim();
    if ca.is_empty() || ra.is_empty() || ca == ra {
        return false;
    }
    let inc_title_raw = incoming_title.map(str::trim).filter(|s| !s.is_empty());
    let cur_title_raw = cur_meta.title.trim();
    let inc_title_norm = inc_title_raw
        .map(crate::backends::normalize_match_text)
        .filter(|s| !s.is_empty());
    let cur_title_norm = crate::backends::normalize_match_text(cur_title_raw);

    if let (Some(it_raw), Some(ref it)) = (inc_title_raw, inc_title_norm) {
        if !cur_title_raw.is_empty() {
            // Bidirectional edition-tag parity: studio vs live/Vevo/acoustic/remix/etc. MUST NEVER
            // alias onto each other's cached cover artwork (even during `i.*` -> catalog ID handoff).
            if crate::backends::edition_tag_mask(cur_title_raw)
                != crate::backends::edition_tag_mask(it_raw)
            {
                return false;
            }
            let both_numeric = crate::am_api::is_apple_catalog_numeric_id(ca)
                && crate::am_api::is_apple_catalog_numeric_id(ra);
            if both_numeric {
                // Between two distinct numeric catalog IDs, forbid loose substring aliasing and
                // edition qualifier drift (e.g. `"Love"` vs `"Love Story"`, `"All Too Well"` vs
                // `"All Too Well (10 Minute Version)"`).
                let cur_ed = crate::backends::normalize_edition_preserving_text(cur_title_raw);
                let inc_ed = crate::backends::normalize_edition_preserving_text(it_raw);
                if cur_ed.is_empty() || cur_ed != inc_ed {
                    return false;
                }
            } else if !cur_title_norm.is_empty()
                && it != &cur_title_norm
                && !it.contains(&cur_title_norm)
                && !cur_title_norm.contains(it)
            {
                return false;
            }
        }
        let inc_artist_norm = incoming_artist
            .map(crate::backends::normalize_match_text)
            .filter(|s| !s.is_empty());
        let cur_artist_norm = crate::backends::normalize_match_text(&cur_meta.artist);
        if let Some(ref ia) = inc_artist_norm {
            if !cur_artist_norm.is_empty()
                && ia != &cur_artist_norm
                && !ia.contains(&cur_artist_norm)
                && !cur_artist_norm.contains(ia)
            {
                return false;
            }
        }
        return !cur_title_norm.is_empty() || ca.starts_with("i.");
    }

    // Without an incoming title to confirm track identity, only allow library ID -> catalog ID resolution.
    ca.starts_with("i.")
}

/// Authoritative identity-aware wrapper around `should_alias_cached_track_meta`.
/// When `AMPLibraryAgent` explicitly reports a matching `cloudUniversalLibraryID` or
/// `libraryItemID` for the requested track, allow aliasing regardless of localized title
/// differences (e.g. `人是猫` vs `Humans Are Cats`, or pure uploaded tracks resolving to `DBID:...`).
#[allow(clippy::too_many_arguments)]
pub fn should_alias_cached_track_meta_with_identities(
    cur_aid: &str,
    resolved_aid: &str,
    cur_meta: &CachedTrackMeta,
    incoming_title: Option<&str>,
    incoming_artist: Option<&str>,
    incoming_cloud_id: Option<&str>,
    incoming_library_item_id: Option<&str>,
    expected_requested_id: Option<&str>,
    expected_library_item_id: Option<&str>,
) -> bool {
    let ca = cur_aid.trim();
    let ra = resolved_aid.trim();
    if ca.is_empty() || ra.is_empty() || ca == ra {
        return false;
    }
    let exp_req = expected_requested_id.map(str::trim).filter(|s| !s.is_empty());
    let exp_lid = expected_library_item_id.map(str::trim).filter(|s| !s.is_empty());
    let cloud_match = incoming_cloud_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|cid| cid == ca || exp_req == Some(cid));
    let lib_match = incoming_library_item_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|lid| lid == ca || exp_lid == Some(lid));
    if cloud_match || lib_match {
        return true;
    }
    should_alias_cached_track_meta(cur_aid, resolved_aid, cur_meta, incoming_title, incoming_artist)
}

pub(in crate::am_agent) const CLOUD_TRACK_UNSYNCED_ERROR: &str =
    "该上传曲目尚未同步到本机 Apple Music 资料库缓存，请打开原版 Apple Music 等待资料库更新后再试";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::am_agent) struct TrackDescriptorIdentities {
    pub(in crate::am_agent) primary_id: Option<String>,
    pub(in crate::am_agent) cloud_universal_id: Option<String>,
    pub(in crate::am_agent) library_item_id: Option<String>,
}

impl TrackDescriptorIdentities {
    pub(in crate::am_agent) fn merge_fallback(self, other: Self) -> Self {
        Self {
            primary_id: self.primary_id.or(other.primary_id),
            cloud_universal_id: self.cloud_universal_id.or(other.cloud_universal_id),
            library_item_id: self.library_item_id.or(other.library_item_id),
        }
    }
}

pub(in crate::am_agent) fn parse_descriptor_id_value(v: &PlistValue) -> Option<String> {
    v.as_str()
        .map(|s| s.trim().to_string())
        .or_else(|| v.as_u64().filter(|n| *n > 0).map(|n| n.to_string()))
        .or_else(|| v.as_i64().filter(|n| *n > 0).map(|n| n.to_string()))
        .filter(|s| !s.is_empty() && s != "0")
}

pub(in crate::am_agent) fn extract_track_identities_from_desc(desc: Option<&PlistValue>) -> TrackDescriptorIdentities {
    let Some(d) = desc else {
        return TrackDescriptorIdentities::default();
    };
    let ids = d.get("identifiers");
    let get_field = |key: &str| -> Option<String> {
        ids.and_then(|m| m.get(key))
            .and_then(parse_descriptor_id_value)
            .or_else(|| d.get(key).and_then(parse_descriptor_id_value))
    };

    let store_adam = get_field("storeAdamID")
        .or_else(|| get_field("subscriptionAdamID"))
        .or_else(|| get_field("adamID"));
    let cloud_universal_id = get_field("cloudUniversalLibraryID");
    let store_cloud_id = get_field("storeCloudID");
    let library_item_id = get_field("libraryItemID");

    let primary_id = store_adam
        .or_else(|| cloud_universal_id.clone())
        .or(store_cloud_id)
        .or_else(|| library_item_id.clone());

    TrackDescriptorIdentities {
        primary_id,
        cloud_universal_id,
        library_item_id,
    }
}

pub(in crate::am_agent) fn plist_u64_bits(v: &PlistValue) -> Option<u64> {
    match v {
        PlistValue::UInt(u) => Some(*u),
        // CoreFoundation serializes 64-bit persistent IDs (`persistent-id`, `dbID`, `pid`,
        // `ppid`, `pipid`) as 8-byte bplist int (`0x13`), decoded as signed `i64` even when
        // bit 63 is set; preserve the exact 64-bit pattern via two's-complement cast.
        PlistValue::Int(i) => Some(*i as u64),
        _ => None,
    }
}

pub(in crate::am_agent) fn extract_library_dbid_from_plist(plist: &PlistValue) -> Option<u64> {
    let val = plist
        .get("responseDict")
        .and_then(|d| d.get("persistent-id"))
        .or_else(|| plist.get("persistent-id"))?;
    plist_u64_bits(val).filter(|&u| u != 0)
}

pub(in crate::am_agent) const DB_ITEM_IDENTIFIER_SIZE: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::am_agent) struct DbItemIdentifier {
    pub(in crate::am_agent) dbid: u64,
    pub(in crate::am_agent) pid: u64,
    pub(in crate::am_agent) item_kind: u8,
    #[allow(dead_code)]
    pub(in crate::am_agent) sub_kind: u32,
    pub(in crate::am_agent) ppid: u64,
    pub(in crate::am_agent) pipid: u64,
}

pub(in crate::am_agent) fn db_item_kind_to_ikind(kind: u8) -> Option<&'static str> {
    match kind {
        1 => Some("eGenre"),
        2 => Some("eArtist"),
        3 => Some("eComposer"),
        4 => Some("eAlbum"),
        5 => Some("eSong"),
        6 => Some("eMusicVideo"),
        7 => Some("eMovie"),
        8 => Some("eHomeVideo"),
        14 => Some("eAudiobook"),
        _ => None,
    }
}

pub(in crate::am_agent) fn format_library_item_id(
    dbid: u64,
    pid: u64,
    ppid: u64,
    pipid: u64,
    item_kind: u8,
) -> Option<String> {
    if dbid == 0 || pid == 0 {
        return None;
    }
    let ikind = db_item_kind_to_ikind(item_kind)?;
    Some(format!(
        "DBID:0x{dbid:016x}-PID:0x{pid:016x}-PPID:0x{ppid:x}-PIPID:0x{pipid:x}-IKIND:{ikind}"
    ))
}

impl DbItemIdentifier {
    pub(in crate::am_agent) fn from_le_bytes(chunk: &[u8]) -> Option<Self> {
        if chunk.len() < DB_ITEM_IDENTIFIER_SIZE {
            return None;
        }
        let dbid = u64::from_le_bytes(chunk[0x00..0x08].try_into().ok()?);
        let pid = u64::from_le_bytes(chunk[0x08..0x10].try_into().ok()?);
        let item_kind = chunk[0x10];
        let sub_kind = u32::from_le_bytes(chunk[0x14..0x18].try_into().ok()?);
        let ppid = u64::from_le_bytes(chunk[0x18..0x20].try_into().ok()?);
        let pipid = u64::from_le_bytes(chunk[0x20..0x28].try_into().ok()?);
        Some(Self {
            dbid,
            pid,
            item_kind,
            sub_kind,
            ppid,
            pipid,
        })
    }

    pub(in crate::am_agent) fn to_library_item_id(&self) -> Option<String> {
        format_library_item_id(self.dbid, self.pid, self.ppid, self.pipid, self.item_kind)
    }
}

pub(in crate::am_agent) fn validate_db_item_identifiers_shm_bounds(
    item_count: usize,
    buf_size: usize,
) -> Result<usize, String> {
    let required_bytes = item_count
        .checked_mul(DB_ITEM_IDENTIFIER_SIZE)
        .ok_or_else(|| format!("itemCount={item_count} 字节长度溢出"))?;
    if required_bytes == 0 || buf_size < required_bytes || buf_size > isize::MAX as usize {
        return Err(format!(
            "共享内存长度非法 (buf_size={buf_size}, required={required_bytes}, item_count={item_count})"
        ));
    }
    Ok(required_bytes)
}

pub(in crate::am_agent) fn parse_db_item_identifiers_buffer(bytes: &[u8], expected_count: usize) -> Vec<DbItemIdentifier> {
    let max_records = bytes.len() / DB_ITEM_IDENTIFIER_SIZE;
    let count = expected_count.min(max_records);
    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        let start = idx * DB_ITEM_IDENTIFIER_SIZE;
        if let Some(rec) =
            DbItemIdentifier::from_le_bytes(&bytes[start..start + DB_ITEM_IDENTIFIER_SIZE])
        {
            out.push(rec);
        }
    }
    out
}

/// Parses inline `sectionArray[i].resultsArray` returned by `AMPLibraryAgent` when `useSMB == false`
/// (small fetch responses such as single-item `eFindLibraryItems` lookups).
pub(in crate::am_agent) fn parse_fetch_results_array_identifiers(
    results_array: &[PlistValue],
    fallback_dbid: u64,
) -> Vec<DbItemIdentifier> {
    let mut out = Vec::with_capacity(results_array.len());
    for entry in results_array {
        let dbid = entry
            .get("dbID")
            .or_else(|| entry.get("dbid"))
            .and_then(plist_u64_bits)
            .filter(|&d| d != 0)
            .unwrap_or(fallback_dbid);
        let Some(pid) = entry
            .get("pid")
            .and_then(plist_u64_bits)
            .filter(|&p| p != 0)
        else {
            continue;
        };
        let Some(item_kind_u64) = entry.get("itemKind").and_then(PlistValue::as_u64) else {
            continue;
        };
        let Ok(item_kind) = u8::try_from(item_kind_u64) else {
            continue;
        };
        let sub_kind = entry
            .get("subKind")
            .and_then(PlistValue::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0);
        let ppid = entry
            .get("ppid")
            .or_else(|| entry.get("playlistPID"))
            .and_then(plist_u64_bits)
            .unwrap_or(0);
        let pipid = entry
            .get("pipid")
            .or_else(|| entry.get("playlistItemPID"))
            .and_then(plist_u64_bits)
            .unwrap_or(0);
        out.push(DbItemIdentifier {
            dbid,
            pid,
            item_kind,
            sub_kind,
            ppid,
            pipid,
        });
    }
    out
}

pub(in crate::am_agent) fn normalize_library_descriptor_kind(kind: Option<&str>) -> &'static str {
    // Verified against `AMPLibraryAgent.exe!0x14070c38c..0x14070c826`: descriptor `kind` strings
    // are camelCase (`"song"` = 0x19, `"musicVideo"` = 0x12; `"music-video"` fails lookup!).
    match kind.map(str::trim) {
        Some("music-video")
        | Some("musicVideo")
        | Some("music-videos")
        | Some("library-music-videos") => "musicVideo",
        _ => "song",
    }
}

pub(in crate::am_agent) fn build_find_library_items_request_plist(
    dbid: u64,
    fid: u64,
    seqid: u32,
    cloud_id: &str,
    kind: Option<&str>,
) -> PlistValue {
    let desc_kind = normalize_library_descriptor_kind(kind);
    let desc = PlistValue::dict([
        ("kind", PlistValue::String(desc_kind.to_string())),
        (
            "identifiers",
            PlistValue::dict([(
                "cloudUniversalLibraryID",
                PlistValue::String(cloud_id.trim().to_string()),
            )]),
        ),
    ]);
    PlistValue::dict([
        ("dbid", PlistValue::UInt(dbid)),
        ("fid", PlistValue::UInt(fid)),
        ("seqid", PlistValue::UInt(seqid as u64)),
        ("media-domains", PlistValue::UInt(1)),
        ("fetch-kind", PlistValue::UInt(0x6d)),
        ("fetch-options", PlistValue::UInt(0)),
        ("fetch-props-setting", PlistValue::UInt(1)),
        ("range-start", PlistValue::UInt(0)),
        ("range-count", PlistValue::UInt(0)),
        ("scoped-playlist-pid", PlistValue::UInt(0)),
        ("filter-string", PlistValue::String(String::new())),
        ("[scoped-descriptors]", PlistValue::Array(vec![desc])),
    ])
}

pub(in crate::am_agent) fn build_library_item_descriptor(library_item_id: &str, kind: Option<&str>) -> PlistValue {
    let desc_kind = if library_item_id.ends_with("-IKIND:eMusicVideo") {
        "musicVideo"
    } else {
        normalize_library_descriptor_kind(kind)
    };
    PlistValue::dict([
        ("kind", PlistValue::String(desc_kind.to_string())),
        (
            "identifiers",
            PlistValue::dict([(
                "libraryItemID",
                PlistValue::String(library_item_id.to_string()),
            )]),
        ),
    ])
}

/// Builds the exact `StartOrQueuePlayback(5000)` plist payload for library playback, matching
/// `AMP.Services.dll::StartOrQueueLibraryPlaybackAsync` (`0x1802e57b0`) and
/// `AMPLibraryAgent.exe::StartLibraryPlayback` (`0x140a519bc`).
///
/// Unlike `storeParams` (where `StartStorePlayback` receives the top-level dict to read
/// `"action"` / `"queueAfterID"`), `StartLibraryPlayback` ONLY receives the nested
/// `"libraryParams"` dict (`rdx`) and reads `"action"`, `"items"`, `"shuffle"`,
/// `"queueAfterID"`, `"startItem"`, `"metrics"`, and `"sortParams"` from INSIDE `"libraryParams"`.
///
/// Always sends `"shuffle": "off"` because AM Light manages shuffle deterministically in Rust:
/// `AMPLibraryAgent::HandleQueue` inserts `libraryParams` / `queueLater` / `queueNext` items into
/// the `"manual"` section which `SetShuffleMode(5008)` skips without shuffling, and injecting
/// `"shuffle": "tracks"` on `queueNext`/`queueLater` causes inconsistent agent-side state.
pub(in crate::am_agent) fn build_library_playback_params(items: Vec<PlistValue>, action: &str) -> PlistValue {
    PlistValue::dict([(
        "libraryParams",
        PlistValue::dict([
            ("action", PlistValue::String(action.to_string())),
            ("items", PlistValue::Array(items)),
            ("shuffle", PlistValue::String("off".to_string())),
            ("queueAfterID", PlistValue::UInt(0)),
        ]),
    )])
}

/// The qualities Apple Music offers a song in, without the marks AM Light keeps beside them, such
/// as `explicit`, `disc:1` and `am-pending-sync`.
fn apple_audio_traits(t: &AgentTrackInput) -> impl Iterator<Item = &str> {
    t.audio_traits
        .iter()
        .map(String::as_str)
        .filter(|s| *s != "explicit" && !s.contains(':') && !s.starts_with("am-"))
}

pub(in crate::am_agent) fn build_store_item_plist(t: &AgentTrackInput) -> PlistValue {
    let aid = t.effective_adam_id();
    let sf = get_active_storefront();
    let kind = t.kind.as_deref().unwrap_or("song");
    let play_params = PlistValue::dict([
        ("id", PlistValue::String(aid.clone())),
        ("kind", PlistValue::String(kind.to_string())),
    ]);

    // AMPLibraryAgent's CreateOptimisticTrackFromResourceDict reads items[i]["attributes"]["audioTraits"]
    // to populate trackInfo->aucp (0x04=lossless, 0x10=hi-res-lossless, 0x01=atmos/spatial).
    // Without attributes.audioTraits, aucp is 0 and AMPLibraryAgent stays on legacy SNPlayer (AAC) instead of CMPlayer!
    let traits_list: Vec<PlistValue> = if apple_audio_traits(t).next().is_none() {
        [
            "hi-res-lossless",
            "lossless",
            "atmos",
            "spatial",
            "lossy-stereo",
        ]
        .into_iter()
        .map(|s| PlistValue::String(s.to_string()))
        .collect()
    } else {
        let mut v: Vec<PlistValue> =
            apple_audio_traits(t).map(|s| PlistValue::String(s.to_string())).collect();
        if !t.audio_traits.iter().any(|s| s == "lossy-stereo") {
            v.push(PlistValue::String("lossy-stereo".to_string()));
        }
        v
    };

    let mut attrs = BTreeMap::new();
    if !t.name.is_empty() {
        attrs.insert("name".to_string(), PlistValue::String(t.name.clone()));
    }
    if !t.artist_name.is_empty() {
        attrs.insert(
            "artistName".to_string(),
            PlistValue::String(t.artist_name.clone()),
        );
    }
    if !t.album_name.is_empty() {
        attrs.insert(
            "albumName".to_string(),
            PlistValue::String(t.album_name.clone()),
        );
    }
    if t.duration_sec > 0.0 {
        attrs.insert(
            "durationInMillis".to_string(),
            PlistValue::Int((t.duration_sec * 1000.0).round() as i64),
        );
    }
    attrs.insert(
        "url".to_string(),
        PlistValue::String(format!("https://music.apple.com/{sf}/song/{aid}")),
    );
    attrs.insert("audioTraits".to_string(), PlistValue::Array(traits_list));
    attrs.insert("playParams".to_string(), play_params.clone());

    let mut item_map = BTreeMap::new();
    item_map.insert("id".to_string(), PlistValue::String(aid));
    item_map.insert("type".to_string(), PlistValue::String("songs".to_string()));
    item_map.insert("kind".to_string(), PlistValue::String(kind.to_string()));
    if !t.name.is_empty() {
        item_map.insert("name".to_string(), PlistValue::String(t.name.clone()));
    }
    if !t.artist_name.is_empty() {
        item_map.insert(
            "artistName".to_string(),
            PlistValue::String(t.artist_name.clone()),
        );
    }
    if !t.album_name.is_empty() {
        item_map.insert(
            "albumName".to_string(),
            PlistValue::String(t.album_name.clone()),
        );
    }
    item_map.insert("attributes".to_string(), PlistValue::Dict(attrs));
    item_map.insert("playParams".to_string(), play_params);
    PlistValue::Dict(item_map)
}

/// Builds the exact `StartOrQueuePlayback(5000)` plist payload for starting store playback.
/// Always sends `storeParams["shuffle"] = false` because AM Light controls shuffle order
/// deterministically in Rust and omitting `"shuffle"` causes `AMPLibraryAgent`'s async
/// `mPreflightHandler` to call `SetShuffleBehavior(ForceOff)` 100–500ms later.
pub(in crate::am_agent) fn build_store_start_params(
    tracks: &[AgentTrackInput],
    selected_index: usize,
    start_action: &str,
) -> PlistValue {
    let items_plist: Vec<PlistValue> = tracks.iter().map(build_store_item_plist).collect();
    PlistValue::dict([
        (
            "storeParams",
            PlistValue::dict([
                ("items", PlistValue::Array(items_plist)),
                ("selectedTrackIndex", PlistValue::Int(selected_index as i64)),
                ("shuffle", PlistValue::Bool(false)),
            ]),
        ),
        ("action", PlistValue::String(start_action.to_string())),
    ])
}

pub(in crate::am_agent) fn build_store_queue_params(tracks: &[AgentTrackInput], queue_action: &str) -> PlistValue {
    let items_plist: Vec<PlistValue> = tracks.iter().map(build_store_item_plist).collect();
    PlistValue::dict([
        (
            "storeParams",
            PlistValue::dict([("items", PlistValue::Array(items_plist))]),
        ),
        ("action", PlistValue::String(queue_action.to_string())),
    ])
}

/// Builds the binary-verified `DeletePlayQueueItems` (`5034` modern / `5029` legacy) command plist:
/// `{ "[pqiID]": [CFNumber(pqiID), ...] }`.
/// (`AMPLibraryAgent.exe!0x1409d5428` reads `"[pqiID]"` as an array of `CFNumber` SInt64 IDs.)
pub(in crate::am_agent) fn build_delete_play_queue_items_params(pqi_ids: &[u64]) -> PlistValue {
    let items: Vec<PlistValue> = pqi_ids
        .iter()
        .copied()
        .filter(|&id| id > 0)
        .map(|id| PlistValue::Int(id as i64))
        .collect();
    PlistValue::dict([("[pqiID]", PlistValue::Array(items))])
}

/// Builds the binary-verified `ClearPlayQueueSection` (`5035` modern / `5030` legacy) command plist:
/// `{ "kind": <sectionKind>, "virtualIndex": <i32> }`.
/// (`AMPLibraryAgent.exe!0x1409d4d00` matches `"history" | "current" | "manual" | "main" | "AutoPlay"`
/// and `virtualIndex`, calling `MusicPlayQueue::ClearSection` without touching `"current"`.)
pub(in crate::am_agent) fn build_clear_play_queue_section_params(
    kind: &str,
    virtual_index: i64,
) -> PlistValue {
    PlistValue::dict([
        ("kind", PlistValue::String(kind.to_string())),
        ("virtualIndex", PlistValue::Int(virtual_index)),
    ])
}

/// Builds the binary-verified `PlayPlayQueueItem` (`5032` modern / `5027` legacy) command plist:
/// `{ "pqiID": <i64> }`. (`AMPLibraryAgent.exe!0x1409d6bdc` asserts `pqiID != 0`.)
#[allow(dead_code)]
pub(in crate::am_agent) fn build_play_play_queue_item_params(pqi_id: u64) -> PlistValue {
    PlistValue::dict([("pqiID", PlistValue::Int(pqi_id as i64))])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::am_agent) struct UpcomingQueueClearTarget {
    pub(in crate::am_agent) kind: String,
    pub(in crate::am_agent) virtual_index: i64,
    pub(in crate::am_agent) pqi_ids: Vec<u64>,
}

/// Extracts all upcoming (`!matches!(kind, "history" | "current")`) queue sections and their
/// non-current item `pqiID`s from a `GetPlayQueueState (5030)` response plist so live shuffle
/// hot-switching can replace ONLY Up Next without ever touching the currently playing item.
pub(in crate::am_agent) fn extract_upcoming_queue_clear_targets(
    resp: &PlistValue,
) -> Vec<UpcomingQueueClearTarget> {
    let Some(sections) = resp
        .get("responseDict")
        .and_then(|d| d.get("Sections"))
        .and_then(PlistValue::as_array)
    else {
        return Vec::new();
    };

    let current_pqi_id = sections
        .iter()
        .find(|s| s.get("kind").and_then(PlistValue::as_str) == Some("current"))
        .and_then(|s| s.get("items"))
        .and_then(PlistValue::as_array)
        .and_then(|items| items.first())
        .and_then(|it| it.get("pqiID"))
        .and_then(PlistValue::as_u64)
        .filter(|&id| id > 0);

    let mut targets = Vec::new();
    for sec in sections {
        let kind = sec
            .get("kind")
            .and_then(PlistValue::as_str)
            .unwrap_or("")
            .trim();
        if kind.is_empty() || matches!(kind, "history" | "current") {
            continue;
        }
        let items = sec
            .get("items")
            .and_then(PlistValue::as_array)
            .unwrap_or(&[]);
        if items.is_empty() {
            continue;
        }
        let virtual_index = sec
            .get("virtualIndex")
            .and_then(PlistValue::as_i64)
            .unwrap_or(0);
        let mut pqi_ids = Vec::with_capacity(items.len());
        for it in items {
            if let Some(pid) = it.get("pqiID").and_then(PlistValue::as_u64) {
                if pid > 0 && Some(pid) != current_pqi_id && !pqi_ids.contains(&pid) {
                    pqi_ids.push(pid);
                }
            }
        }
        targets.push(UpcomingQueueClearTarget {
            kind: kind.to_string(),
            virtual_index,
            pqi_ids,
        });
    }
    targets
}

/// Prepares `(active_queue, original_queue, active_start_idx, shuffle_active)` for `play_tracks`:
/// - Always preserves the full unshuffled `original_queue`.
/// - When `shuffle_enabled && tracks.len() > 1`, places the chosen track at index `0` and shuffles
///   ALL other tracks (`tracks[..safe_idx] + tracks[safe_idx+1..]`) into `1..`, so even clicking
///   the last track populates Up Next with every other track while keeping `selectedTrackIndex = 0`.
pub(in crate::am_agent) fn prepare_play_tracks_queue(
    tracks: Vec<AgentTrackInput>,
    start_index: usize,
    shuffle_enabled: bool,
    seed: u64,
) -> (Vec<AgentTrackInput>, Vec<AgentTrackInput>, usize, bool) {
    if tracks.is_empty() {
        return (Vec::new(), Vec::new(), 0, false);
    }
    let safe_idx = start_index.min(tracks.len() - 1);
    if shuffle_enabled && tracks.len() > 1 {
        let mut active = tracks;
        let mut orig = Vec::new();
        let active_idx = crate::backends::hot_enable_shuffle(&mut active, &mut orig, safe_idx, seed);
        (active, orig, active_idx, true)
    } else {
        let orig = tracks.clone();
        (tracks, orig, safe_idx, false)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::am_agent) struct LiveShuffleTransition {
    pub(in crate::am_agent) changed: bool,
    pub(in crate::am_agent) new_full_pos: usize,
    pub(in crate::am_agent) window: Vec<AgentTrackInput>,
    pub(in crate::am_agent) rel_pos: usize,
    pub(in crate::am_agent) loaded_prefix_offset: usize,
    pub(in crate::am_agent) loaded_initial_end_offset: usize,
    pub(in crate::am_agent) upcoming_runs: Vec<PlannedPlaybackSegment>,
}

/// Applies live shuffle hot-switching in Rust on `full_queue` + `original_queue` without
/// interrupting the currently playing track at `cur_pos`.
/// - Turning ON saves `original_queue`, moves the current track to index `0`, shuffles all other
///   tracks into `1..`, and resets `loaded_prefix_offset = 0`.
/// - Turning OFF restores `original_queue`, locates the current track's true original index
///   `new_full_pos`, and resets `loaded_prefix_offset = rel_pos` so seamless Prev works across
///   the restored prefix.
pub(in crate::am_agent) fn apply_live_shuffle_toggle(
    enabled: bool,
    shuffle_active: &mut bool,
    full_queue: &mut Vec<AgentTrackInput>,
    original_queue: &mut Vec<AgentTrackInput>,
    cur_pos: usize,
    seed: u64,
    repeat_mode: RepeatMode,
) -> LiveShuffleTransition {
    if full_queue.is_empty() {
        *shuffle_active = enabled;
        return LiveShuffleTransition {
            changed: false,
            new_full_pos: 0,
            window: Vec::new(),
            rel_pos: 0,
            loaded_prefix_offset: 0,
            loaded_initial_end_offset: 0,
            upcoming_runs: Vec::new(),
        };
    }

    let clamped_cur = cur_pos.min(full_queue.len() - 1);
    let was = *shuffle_active;
    if full_queue.len() <= 1 || (was == enabled && (!enabled || !original_queue.is_empty())) {
        *shuffle_active = enabled;
        if !enabled && original_queue.is_empty() {
            *original_queue = full_queue.clone();
        }
        let (win, rel) = slice_playback_window(full_queue, clamped_cur);
        return LiveShuffleTransition {
            changed: false,
            new_full_pos: clamped_cur,
            window: win.to_vec(),
            rel_pos: rel,
            loaded_prefix_offset: rel,
            loaded_initial_end_offset: rel,
            upcoming_runs: Vec::new(),
        };
    }

    let new_full_pos = if enabled {
        if !was || original_queue.is_empty() {
            *original_queue = full_queue.clone();
        }
        let pos = crate::backends::hot_enable_shuffle(full_queue, original_queue, clamped_cur, seed);
        *shuffle_active = true;
        pos
    } else {
        let pos = crate::backends::hot_disable_shuffle(
            full_queue,
            original_queue,
            clamped_cur,
            queue_track_matches_entry,
        );
        *original_queue = full_queue.clone();
        *shuffle_active = false;
        pos
    };

    let (win_slice, rel_pos) = slice_playback_window(full_queue, new_full_pos);
    let tail = &win_slice[rel_pos + 1..];
    let wrap_prefix = if repeat_mode == RepeatMode::All && rel_pos > 0 {
        &win_slice[..rel_pos]
    } else {
        &[]
    };
    let upcoming_runs = if tail.is_empty() && wrap_prefix.is_empty() {
        Vec::new()
    } else if wrap_prefix.is_empty() {
        split_contiguous_playback_runs(tail)
    } else if tail.is_empty() {
        split_contiguous_playback_runs(wrap_prefix)
    } else {
        let mut combined = Vec::with_capacity(tail.len() + wrap_prefix.len());
        combined.extend_from_slice(tail);
        combined.extend_from_slice(wrap_prefix);
        split_contiguous_playback_runs(&combined)
    };

    LiveShuffleTransition {
        changed: true,
        new_full_pos,
        window: win_slice.to_vec(),
        rel_pos,
        loaded_prefix_offset: rel_pos,
        loaded_initial_end_offset: rel_pos,
        upcoming_runs,
    }
}

/// Deferred upcoming-queue replacement armed when live shuffle is toggled while the primary track
/// for `cmd_epoch` is still preflighting (`!is_primary_play_settled_for_epoch`), so we never
/// preempt `AMPLibraryAgent`'s single `mPreflightHandler` slot.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::am_agent) struct PendingUpcomingQueueReplace {
    pub(in crate::am_agent) cmd_epoch: u64,
    pub(in crate::am_agent) runs: Vec<PlannedPlaybackSegment>,
    pub(in crate::am_agent) armed_at: Instant,
}

impl PendingUpcomingQueueReplace {
    pub(in crate::am_agent) fn evaluate(
        &self,
        snap: &SharedSnapshot,
        now: Instant,
    ) -> PendingQueueLaterAction {
        if !snap.active
            || snap.status == "Stopped"
            || snap.cmd_epoch != self.cmd_epoch
            || now.saturating_duration_since(self.armed_at) >= PENDING_QUEUE_LATER_MAX_AGE
        {
            return PendingQueueLaterAction::Discard;
        }
        if !snap.is_playback_settled_for_queue_next() {
            return PendingQueueLaterAction::Wait;
        }
        PendingQueueLaterAction::DispatchNext
    }
}

#[inline]
pub(in crate::am_agent) fn track_uses_store_catalog_id(t: &AgentTrackInput) -> bool {
    crate::am_api::is_apple_catalog_numeric_id(t.effective_adam_id_str())
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::am_agent) enum PlannedPlaybackSegment {
    Store {
        tracks: Vec<AgentTrackInput>,
        selected_index: usize,
    },
    Library {
        tracks: Vec<AgentTrackInput>,
    },
}

pub(in crate::am_agent) fn build_queue_next_segment(track: &AgentTrackInput) -> PlannedPlaybackSegment {
    if track_uses_store_catalog_id(track) {
        PlannedPlaybackSegment::Store {
            tracks: vec![track.clone()],
            selected_index: 0,
        }
    } else {
        PlannedPlaybackSegment::Library {
            tracks: vec![track.clone()],
        }
    }
}

/// Builds the exact `StartOrQueuePlayback(5000)` plist payload for user-initiated `"queueNext"`:
/// - Store/catalog tracks use top-level `"action": "queueNext"` + `"storeParams": { "items": [...] }`.
/// - Uploaded iCloud library tracks (`i.*` without numeric catalog ID) use `"libraryParams"`
///   with `"action": "queueNext"`, `"items"`, `"shuffle": "off"`, and `"queueAfterID": 0` nested inside.
pub(in crate::am_agent) fn build_queue_next_plist(
    track: &AgentTrackInput,
    resolved_library_item_id: Option<&str>,
) -> Result<PlistValue, String> {
    match build_queue_next_segment(track) {
        PlannedPlaybackSegment::Store { tracks, .. } => {
            Ok(build_store_queue_params(&tracks, "queueNext"))
        }
        PlannedPlaybackSegment::Library { .. } => {
            let Some(lib_id) = resolved_library_item_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err(CLOUD_TRACK_UNSYNCED_ERROR.to_string());
            };
            let desc = build_library_item_descriptor(lib_id, track.kind.as_deref());
            Ok(build_library_playback_params(vec![desc], "queueNext"))
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::am_agent) struct PlaybackStartPlan {
    pub(in crate::am_agent) initial: PlannedPlaybackSegment,
    pub(in crate::am_agent) queue_later: Vec<PlannedPlaybackSegment>,
    pub(in crate::am_agent) started_via_library_params: bool,
    pub(in crate::am_agent) loaded_prefix_offset: usize,
    pub(in crate::am_agent) loaded_initial_end_offset: usize,
}

pub(in crate::am_agent) fn split_contiguous_playback_runs(slice: &[AgentTrackInput]) -> Vec<PlannedPlaybackSegment> {
    let mut runs = Vec::new();
    let mut i = 0usize;
    while i < slice.len() {
        let is_store = track_uses_store_catalog_id(&slice[i]);
        let start = i;
        while i < slice.len() && track_uses_store_catalog_id(&slice[i]) == is_store {
            i += 1;
        }
        let seg_tracks = slice[start..i].to_vec();
        if is_store {
            runs.push(PlannedPlaybackSegment::Store {
                tracks: seg_tracks,
                selected_index: 0,
            });
        } else {
            runs.push(PlannedPlaybackSegment::Library { tracks: seg_tracks });
        }
    }
    runs
}

pub(in crate::am_agent) const MAX_PLAYBACK_WINDOW: usize = 120;
pub(in crate::am_agent) const PLAYBACK_WINDOW_PREFIX_LOOKBACK: usize = 25;

/// Slices a bounded playback window of up to `MAX_PLAYBACK_WINDOW` tracks containing
/// `start_index`, returning `(window_slice, rel_selected)`.
/// Keeps the full list whenever `tracks.len() <= MAX_PLAYBACK_WINDOW` so `last_queue`
/// retains every preceding track for seamless Prev and `RepeatAll` wrap-around.
pub(in crate::am_agent) fn slice_playback_window(
    tracks: &[AgentTrackInput],
    start_index: usize,
) -> (&[AgentTrackInput], usize) {
    if tracks.is_empty() {
        return (&[], 0);
    }
    let safe_idx = start_index.min(tracks.len() - 1);
    let win_start = safe_idx
        .saturating_sub(PLAYBACK_WINDOW_PREFIX_LOOKBACK)
        .min(tracks.len().saturating_sub(MAX_PLAYBACK_WINDOW));
    let win_end = (win_start + MAX_PLAYBACK_WINDOW).min(tracks.len());
    (&tracks[win_start..win_end], safe_idx - win_start)
}

/// Plans how a track window around `rel_selected` should be dispatched to `AMPLibraryAgent`:
/// - Always begins COM `StartOrQueuePlayback` at `windowed[rel]` (`selected_index = 0`) so
///   `AMPLibraryAgent` never has a preceding track at `index - 1` that `OnRepeatModeChanged`
///   can rewind onto under `RepeatOne`.
/// - Sets `loaded_prefix_offset = rel`, preserving `windowed[..rel]` in `sess.last_queue`
///   for seamless manual `"prev"` replay.
/// - When `repeat_mode == RepeatMode::All` and `rel > 0`, appends the wrapped prefix
///   `windowed[..rel]` into `queue_later` (never duplicating `rel`) so natural loop-around
///   plays every track in order.
pub(in crate::am_agent) fn plan_window_playback(
    windowed: &[AgentTrackInput],
    rel_selected: usize,
    repeat_mode: RepeatMode,
) -> Option<PlaybackStartPlan> {
    if windowed.is_empty() {
        return None;
    }
    let rel = rel_selected.min(windowed.len() - 1);

    let build_deferred = |tail: &[AgentTrackInput]| -> Vec<PlannedPlaybackSegment> {
        let wrap_prefix = if repeat_mode == RepeatMode::All && rel > 0 {
            &windowed[..rel]
        } else {
            &[]
        };
        if tail.is_empty() && wrap_prefix.is_empty() {
            return Vec::new();
        }
        if wrap_prefix.is_empty() {
            return split_contiguous_playback_runs(tail);
        }
        if tail.is_empty() {
            return split_contiguous_playback_runs(wrap_prefix);
        }
        let mut combined = Vec::with_capacity(tail.len() + wrap_prefix.len());
        combined.extend_from_slice(tail);
        combined.extend_from_slice(wrap_prefix);
        split_contiguous_playback_runs(&combined)
    };

    if !track_uses_store_catalog_id(&windowed[rel]) {
        return Some(PlaybackStartPlan {
            initial: PlannedPlaybackSegment::Library {
                tracks: vec![windowed[rel].clone()],
            },
            queue_later: build_deferred(&windowed[rel + 1..]),
            started_via_library_params: true,
            loaded_prefix_offset: rel,
            loaded_initial_end_offset: rel,
        });
    }

    let mut run_end = rel;
    while run_end + 1 < windowed.len() && track_uses_store_catalog_id(&windowed[run_end + 1]) {
        run_end += 1;
    }

    Some(PlaybackStartPlan {
        initial: PlannedPlaybackSegment::Store {
            tracks: windowed[rel..=run_end].to_vec(),
            selected_index: 0,
        },
        queue_later: build_deferred(&windowed[run_end + 1..]),
        started_via_library_params: false,
        loaded_prefix_offset: rel,
        loaded_initial_end_offset: run_end,
    })
}

/// Returns `true` when `SetRepeatMode` must be sent after `StartOrQueuePlayback`
/// (fresh/reconnected/stopped session or desired mode changed since last applied).
#[inline]
pub(in crate::am_agent) fn should_send_repeat_mode_after_play(
    applied_repeat_mode: Option<RepeatMode>,
    desired_repeat_mode: RepeatMode,
) -> bool {
    applied_repeat_mode != Some(desired_repeat_mode)
}

pub(in crate::am_agent) const PENDING_QUEUE_LATER_MAX_AGE: Duration = Duration::from_secs(10);
pub(in crate::am_agent) const PENDING_QUEUE_LATER_STORE_STEP_WAIT: Duration = Duration::from_millis(1200);
pub(in crate::am_agent) const OUTGOING_PQI_GUARD_MAX_AGE: Duration = Duration::from_millis(2200);

#[derive(Clone, Debug, PartialEq)]
pub(in crate::am_agent) struct PendingQueueLater {
    pub(in crate::am_agent) cmd_epoch: u64,
    /// `"queueLater"` for `storeParams`-started sessions (appends after the loaded catalog run)
    /// or `"queueNext"` for `libraryParams`-started sessions (inserts directly after the single
    /// uploaded track, ahead of AMPLibraryAgent's auto-populated library tail, using reversed run order).
    pub(in crate::am_agent) queue_action: &'static str,
    pub(in crate::am_agent) runs: VecDeque<PlannedPlaybackSegment>,
    pub(in crate::am_agent) armed_at: Instant,
    /// When an async `storeParams` `queueLater`/`queueNext` run was just sent and MORE runs remain
    /// behind it, record `(sent_at, prev_up_next_len)` so we don't cancel its in-flight
    /// `mPreflightHandler` inside `AMPLibraryAgent` (`PlaybackManager::StartPlayback`) before it commits.
    pub(in crate::am_agent) awaiting_store_run_since: Option<(Instant, usize)>,
    /// True only when replacing Up Next live on an externally-started session (`cmd_epoch == 0`).
    pub(in crate::am_agent) allow_external_epoch: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::am_agent) enum PendingQueueLaterAction {
    Discard,
    Wait,
    DispatchNext,
}

impl PendingQueueLater {
    pub(in crate::am_agent) fn new(
        cmd_epoch: u64,
        mut runs: Vec<PlannedPlaybackSegment>,
        started_via_library_params: bool,
        now: Instant,
    ) -> Option<Self> {
        if cmd_epoch == 0 || runs.is_empty() {
            return None;
        }
        let queue_action = if started_via_library_params {
            // `queueNext` prepends each batch immediately after `current`, so dispatch runs
            // in reverse order to preserve exact playlist order at the very front of `up_next`.
            runs.reverse();
            "queueNext"
        } else {
            "queueLater"
        };
        Some(Self {
            cmd_epoch,
            queue_action,
            runs: VecDeque::from(runs),
            armed_at: now,
            awaiting_store_run_since: None,
            allow_external_epoch: false,
        })
    }

    pub(in crate::am_agent) fn new_for_live_replace(
        cmd_epoch: u64,
        mut runs: Vec<PlannedPlaybackSegment>,
        started_via_library_params: bool,
        now: Instant,
    ) -> Option<Self> {
        if runs.is_empty() {
            return None;
        }
        let queue_action = if started_via_library_params {
            runs.reverse();
            "queueNext"
        } else {
            "queueLater"
        };
        Some(Self {
            cmd_epoch,
            queue_action,
            runs: VecDeque::from(runs),
            armed_at: now,
            awaiting_store_run_since: None,
            allow_external_epoch: cmd_epoch == 0,
        })
    }

    pub(in crate::am_agent) fn evaluate(
        &self,
        snap: &SharedSnapshot,
        live_up_next_len: Option<usize>,
        now: Instant,
    ) -> PendingQueueLaterAction {
        if self.runs.is_empty() {
            return PendingQueueLaterAction::Discard;
        }
        if !snap.active
            || snap.status == "Stopped"
            || snap.cmd_epoch != self.cmd_epoch
            || now.saturating_duration_since(self.armed_at) >= PENDING_QUEUE_LATER_MAX_AGE
        {
            return PendingQueueLaterAction::Discard;
        }
        let settled = if self.allow_external_epoch && self.cmd_epoch == 0 {
            snap.is_playback_settled_for_queue_next()
        } else {
            snap.is_primary_play_settled_for_epoch(self.cmd_epoch)
        };
        if !settled {
            return PendingQueueLaterAction::Wait;
        }
        if let Some((sent_at, prev_up_next_len)) = self.awaiting_store_run_since {
            let grew = live_up_next_len.is_some_and(|n| n > prev_up_next_len);
            let timed_out =
                now.saturating_duration_since(sent_at) >= PENDING_QUEUE_LATER_STORE_STEP_WAIT;
            if !grew && !timed_out {
                return PendingQueueLaterAction::Wait;
            }
        }
        PendingQueueLaterAction::DispatchNext
    }

    /// Extracts all remaining deferred upcoming tracks in chronological playback order.
    pub(in crate::am_agent) fn chronological_tracks(&self) -> Vec<AgentTrackInput> {
        let mut out = Vec::new();
        let push_seg = |seg: &PlannedPlaybackSegment, acc: &mut Vec<AgentTrackInput>| match seg {
            PlannedPlaybackSegment::Store { tracks, .. }
            | PlannedPlaybackSegment::Library { tracks } => acc.extend(tracks.iter().cloned()),
        };
        if self.queue_action == "queueNext" {
            for seg in self.runs.iter().rev() {
                push_seg(seg, &mut out);
            }
        } else {
            for seg in &self.runs {
                push_seg(seg, &mut out);
            }
        }
        out
    }
}

/// When the user clicks Next while `pending_queue_later` still holds deferred upcoming tracks that
/// have NOT yet been flushed into `AMPLibraryAgent`, returns `Some((queue, next_idx))` so we play
/// the next track directly instead of cancelling `pending_queue_later` and sending `SkipNext` into
/// an empty up-next queue!
#[allow(clippy::too_many_arguments)]
pub(in crate::am_agent) fn resolve_direct_next_from_pending_queue(
    pending_queue_later: Option<&PendingQueueLater>,
    last_queue: &[AgentTrackInput],
    last_queue_pos: usize,
    shared_queue: &[AgentTrackInput],
    cur_aid: Option<&str>,
    cur_req_id: Option<&str>,
    cur_lib_id: Option<&str>,
    cloud_lib_id_cache: &HashMap<String, String>,
) -> Option<(Vec<AgentTrackInput>, usize)> {
    let pending = pending_queue_later.filter(|p| !p.runs.is_empty())?;
    if !last_queue.is_empty() {
        let cur_idx = find_track_pos_in_queue(
            last_queue,
            cur_aid,
            cur_req_id,
            cur_req_id,
            cur_lib_id,
            cloud_lib_id_cache,
        )
        .or_else(|| (last_queue_pos < last_queue.len()).then_some(last_queue_pos));
        if let Some(idx) = cur_idx {
            if idx + 1 < last_queue.len() {
                return Some((last_queue.to_vec(), idx + 1));
            }
            let upcoming = pending.chronological_tracks();
            if upcoming
                .first()
                .is_some_and(|u| queue_track_matches_entry(&last_queue[0], u))
            {
                return Some((last_queue.to_vec(), 0));
            }
        }
    }
    if !shared_queue.is_empty() {
        if let Some(idx) = find_track_pos_in_queue(
            shared_queue,
            cur_aid,
            cur_req_id,
            cur_req_id,
            cur_lib_id,
            cloud_lib_id_cache,
        ) {
            if idx + 1 < shared_queue.len() {
                return Some((shared_queue.to_vec(), idx + 1));
            }
            let upcoming = pending.chronological_tracks();
            if upcoming
                .first()
                .is_some_and(|u| queue_track_matches_entry(&shared_queue[0], u))
            {
                return Some((shared_queue.to_vec(), 0));
            }
        }
    }
    let upcoming = pending.chronological_tracks();
    (!upcoming.is_empty()).then_some((upcoming, 0))
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::am_agent) enum ManualSkipRoute {
    NativeSkip,
    ExplicitStart {
        window: Vec<AgentTrackInput>,
        rel_selected: usize,
        reason: &'static str,
        adopt_pending_user_queue_next: bool,
    },
}

pub(in crate::am_agent) fn track_matches_current_identity(
    track: &AgentTrackInput,
    adam_id: Option<&str>,
    cloud_id: Option<&str>,
    req_id: Option<&str>,
    lib_item_id: Option<&str>,
    cloud_lib_cache: &HashMap<String, String>,
) -> bool {
    let tid = track.id.trim();
    let eff = track.effective_adam_id_str();
    if let Some(c) = cloud_id.map(str::trim).filter(|s| !s.is_empty()) {
        if tid == c || eff == c {
            return true;
        }
    }
    if let Some(a) = adam_id.map(str::trim).filter(|s| !s.is_empty()) {
        if eff == a || tid == a {
            return true;
        }
    }
    if let Some(l) = lib_item_id.map(str::trim).filter(|s| !s.is_empty()) {
        if cloud_lib_cache.get(tid).map(String::as_str) == Some(l) {
            return true;
        }
    }
    if let Some(r) = req_id.map(str::trim).filter(|s| !s.is_empty()) {
        if tid == r || eff == r {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(in crate::am_agent) fn resolve_current_pos_in_queue(
    queue: &[AgentTrackInput],
    hint_pos: Option<usize>,
    adam_id: Option<&str>,
    cloud_id: Option<&str>,
    req_id: Option<&str>,
    lib_item_id: Option<&str>,
    title: &str,
    artist: &str,
    cloud_lib_cache: &HashMap<String, String>,
) -> Option<usize> {
    if queue.is_empty() {
        return None;
    }
    if let Some(hp) = hint_pos.filter(|&p| p < queue.len()) {
        if track_matches_current_identity(
            &queue[hp],
            adam_id,
            cloud_id,
            req_id,
            lib_item_id,
            cloud_lib_cache,
        ) {
            return Some(hp);
        }
    }
    find_track_pos_in_queue_with_meta_fallback(
        queue,
        adam_id,
        cloud_id,
        req_id,
        lib_item_id,
        title,
        artist,
        cloud_lib_cache,
    )
    .or_else(|| hint_pos.filter(|&p| p < queue.len()))
}

/// Routes manual `"next"` commands:
/// - Under `RepeatMode::One`, bypasses bare `SkipNext (5007)` (whose `GetNextTrack_1` returns
///   `currentTrack` inside `AMPLibraryAgent`) and explicitly starts `(cur_idx + 1) % len`
///   via `start_or_queue_tracks_window`, preserving `RepeatOne` for natural end-of-track and
///   honoring any queued-next tracks already inserted into the queue.
/// - Otherwise preserves direct next from unflushed `pending_queue_later` or native `SkipNext`.
#[allow(clippy::too_many_arguments)]
pub(in crate::am_agent) fn resolve_manual_next_route(
    repeat_mode: RepeatMode,
    pending_queue_later: Option<&PendingQueueLater>,
    has_pending_user_queue_next: bool,
    last_queue: &[AgentTrackInput],
    last_queue_pos: usize,
    shared_queue: &[AgentTrackInput],
    cur_aid: Option<&str>,
    cur_cloud_id: Option<&str>,
    cur_req_id: Option<&str>,
    cur_lib_id: Option<&str>,
    cur_title: &str,
    cur_artist: &str,
    cloud_lib_cache: &HashMap<String, String>,
) -> ManualSkipRoute {
    if repeat_mode == RepeatMode::One {
        let (source_queue, hint_pos) = if !shared_queue.is_empty() {
            (
                shared_queue,
                (shared_queue.len() == last_queue.len()).then_some(last_queue_pos),
            )
        } else if !last_queue.is_empty() {
            (last_queue, Some(last_queue_pos))
        } else {
            if let Some(upcoming) = pending_queue_later
                .filter(|p| !p.runs.is_empty())
                .map(PendingQueueLater::chronological_tracks)
                .filter(|u| !u.is_empty())
            {
                let (win, rel) = slice_playback_window(&upcoming, 0);
                return ManualSkipRoute::ExplicitStart {
                    window: win.to_vec(),
                    rel_selected: rel,
                    reason: "next_repeat_one_pending",
                    adopt_pending_user_queue_next: false,
                };
            }
            return ManualSkipRoute::NativeSkip;
        };

        let cur_idx = resolve_current_pos_in_queue(
            source_queue,
            hint_pos,
            cur_aid,
            cur_cloud_id,
            cur_req_id,
            cur_lib_id,
            cur_title,
            cur_artist,
            cloud_lib_cache,
        )
        .unwrap_or(0);
        let next_idx = (cur_idx + 1) % source_queue.len();
        let (win, rel) = slice_playback_window(source_queue, next_idx);
        return ManualSkipRoute::ExplicitStart {
            window: win.to_vec(),
            rel_selected: rel,
            reason: "next_repeat_one",
            adopt_pending_user_queue_next: has_pending_user_queue_next
                && cur_idx + 1 < source_queue.len(),
        };
    }

    if let Some((queue_clone, next_idx)) = resolve_direct_next_from_pending_queue(
        pending_queue_later,
        last_queue,
        last_queue_pos,
        shared_queue,
        cur_aid,
        cur_req_id,
        cur_lib_id,
        cloud_lib_cache,
    ) {
        let (win, rel) = slice_playback_window(&queue_clone, next_idx);
        return ManualSkipRoute::ExplicitStart {
            window: win.to_vec(),
            rel_selected: rel,
            reason: "next_from_pending_queue",
            adopt_pending_user_queue_next: false,
        };
    }

    ManualSkipRoute::NativeSkip
}

/// Routes manual `"prev"` commands:
/// - When `prev_pos_sec > 3.0`, always uses `NativeSkip` to restart the current track at 0:00.
/// - When `prev_pos_sec <= 3.0` under `RepeatMode::One`, bypasses bare `SkipPrevious (5006)`
///   (whose `GetPreviousTrack` returns `currentTrack`) and explicitly retreats to
///   `if cur_idx == 0 { len - 1 } else { cur_idx - 1 }` via `start_or_queue_tracks_window`.
/// - Otherwise uses seamless `ExplicitStart` whenever the previous track lies outside the
///   active COM feed (`started_via_library_params`, `pos <= loaded_queue_prefix_offset`, or
///   `pos > loaded_queue_initial_end_offset`), including shifting past the left edge of a
///   120-track window in larger playlists.
#[allow(clippy::too_many_arguments)]
pub(in crate::am_agent) fn resolve_manual_prev_route(
    repeat_mode: RepeatMode,
    prev_pos_sec: f64,
    started_via_library_params: bool,
    loaded_queue_prefix_offset: usize,
    loaded_queue_initial_end_offset: usize,
    last_queue: &[AgentTrackInput],
    last_queue_pos: usize,
    shared_queue: &[AgentTrackInput],
    cur_aid: Option<&str>,
    cur_cloud_id: Option<&str>,
    cur_req_id: Option<&str>,
    cur_lib_id: Option<&str>,
    cur_title: &str,
    cur_artist: &str,
    cloud_lib_cache: &HashMap<String, String>,
) -> ManualSkipRoute {
    if prev_pos_sec > 3.0 {
        return ManualSkipRoute::NativeSkip;
    }

    if repeat_mode == RepeatMode::One {
        let (source_queue, hint_pos) = if !shared_queue.is_empty() {
            (
                shared_queue,
                (shared_queue.len() == last_queue.len()).then_some(last_queue_pos),
            )
        } else if !last_queue.is_empty() {
            (last_queue, Some(last_queue_pos))
        } else {
            return ManualSkipRoute::NativeSkip;
        };

        let cur_idx = resolve_current_pos_in_queue(
            source_queue,
            hint_pos,
            cur_aid,
            cur_cloud_id,
            cur_req_id,
            cur_lib_id,
            cur_title,
            cur_artist,
            cloud_lib_cache,
        )
        .unwrap_or(0);
        let prev_idx = if cur_idx == 0 {
            source_queue.len() - 1
        } else {
            cur_idx - 1
        };
        let (win, rel) = slice_playback_window(source_queue, prev_idx);
        return ManualSkipRoute::ExplicitStart {
            window: win.to_vec(),
            rel_selected: rel,
            reason: "prev_repeat_one",
            adopt_pending_user_queue_next: false,
        };
    }

    let pos = resolve_current_pos_in_queue(
        last_queue,
        Some(last_queue_pos),
        cur_aid,
        cur_cloud_id,
        cur_req_id,
        cur_lib_id,
        cur_title,
        cur_artist,
        cloud_lib_cache,
    )
    .unwrap_or(last_queue_pos);

    let needs_seamless_prev_replay = (started_via_library_params
        || pos <= loaded_queue_prefix_offset
        || pos > loaded_queue_initial_end_offset)
        && pos > 0
        && pos <= last_queue.len();
    if needs_seamless_prev_replay {
        return ManualSkipRoute::ExplicitStart {
            window: last_queue.to_vec(),
            rel_selected: pos - 1,
            reason: "prev_seamless_replay",
            adopt_pending_user_queue_next: false,
        };
    }

    if pos == 0 && shared_queue.len() > last_queue.len() {
        if let Some(shared_pos) = resolve_current_pos_in_queue(
            shared_queue,
            None,
            cur_aid,
            cur_cloud_id,
            cur_req_id,
            cur_lib_id,
            cur_title,
            cur_artist,
            cloud_lib_cache,
        ) {
            if shared_pos > 0 {
                let (win, rel) = slice_playback_window(shared_queue, shared_pos - 1);
                return ManualSkipRoute::ExplicitStart {
                    window: win.to_vec(),
                    rel_selected: rel,
                    reason: "prev_seamless_window_shift",
                    adopt_pending_user_queue_next: false,
                };
            }
        }
    }

    ManualSkipRoute::NativeSkip
}

/// Decides whether `Play (5001)` must be explicitly issued after `SkipNext` / `SkipPrevious`.
/// `AMPLibraryAgent` preserves paused transport across `SkipNext`/`SkipPrevious`, so skipping while
/// paused (or settling at `Paused` on the new item) would otherwise leave silence.
#[allow(clippy::too_many_arguments)]
pub(in crate::am_agent) fn should_send_play_after_skip(
    was_paused_before_skip: bool,
    used_start_or_queue_play: bool,
    reconnected_fresh: bool,
    optimistic_pause_active: bool,
    settled_active: bool,
    settled_status: &str,
    settled_play_btn_shows_pause: bool,
    settled_awaiting_onset: bool,
) -> bool {
    if used_start_or_queue_play || reconnected_fresh || optimistic_pause_active {
        return false;
    }
    if was_paused_before_skip {
        return true;
    }
    settled_active
        && settled_status == "Paused"
        && !settled_play_btn_shows_pause
        && !settled_awaiting_onset
}

/// Resolves `(target_adam_id, target_req_id, target_pos_sec)` when a COM reconnect occurs during
/// `"play"`, `"next"`, or `"prev"`, ensuring `"next"` / `"prev"` land on the intended track rather
/// than replaying the old `prev_aid`.
pub(in crate::am_agent) fn resolve_reconnect_target_for_action(
    queue: &[AgentTrackInput],
    action: &str,
    prev_aid: Option<&str>,
    prev_req_id: Option<&str>,
    prev_lib_id: Option<&str>,
    prev_pos: f64,
    cloud_lib_id_cache: &HashMap<String, String>,
) -> (Option<String>, Option<String>, f64) {
    match action {
        "next" => {
            if let Some(cur_idx) = find_track_pos_in_queue(
                queue,
                prev_aid,
                prev_req_id,
                prev_req_id,
                prev_lib_id,
                cloud_lib_id_cache,
            ) {
                if let Some(next_tr) = queue.get(cur_idx + 1) {
                    return (
                        Some(next_tr.effective_adam_id()),
                        Some(next_tr.id.clone()),
                        0.0,
                    );
                }
            }
            (
                prev_aid.map(str::to_string),
                prev_req_id.map(str::to_string),
                0.0,
            )
        }
        "prev" => {
            if prev_pos > 3.0 {
                return (
                    prev_aid.map(str::to_string),
                    prev_req_id.map(str::to_string),
                    0.0,
                );
            }
            if let Some(cur_idx) = find_track_pos_in_queue(
                queue,
                prev_aid,
                prev_req_id,
                prev_req_id,
                prev_lib_id,
                cloud_lib_id_cache,
            ) {
                if let Some(prev_tr) = cur_idx.checked_sub(1).and_then(|pi| queue.get(pi)) {
                    return (
                        Some(prev_tr.effective_adam_id()),
                        Some(prev_tr.id.clone()),
                        0.0,
                    );
                }
            }
            (
                prev_aid.map(str::to_string),
                prev_req_id.map(str::to_string),
                0.0,
            )
        }
        _ => (
            prev_aid.map(str::to_string),
            prev_req_id.map(str::to_string),
            prev_pos,
        ),
    }
}

/// Asymmetric bidirectional soft-PLL for `Playing` `currentTime` callbacks:
/// - During `post_resume_resync_active`, snaps immediately with zero deadband.
/// - Otherwise leaves steady-state `-95ms < err <= +45ms` untouched (absorbing delayed HLS
///   `LoadedTimeRangesChanged` jitter up to ~90ms without pulling backward), nudges
///   `err <= -95ms` or `err > +45ms` (with `|err| < 140ms`) bidirectionally by 25%, and
///   snaps directly once `|err| >= 140ms`.
#[inline]
pub(in crate::am_agent) fn compute_playing_pll_position(
    cur_pos_before: f64,
    effective_t: f64,
    post_resume_resync_active: bool,
) -> Option<f64> {
    if post_resume_resync_active {
        return Some(effective_t.max(0.0));
    }
    let err = effective_t - cur_pos_before;
    if err > -0.095 && err <= 0.045 {
        None
    } else if err.abs() < 0.14 {
        Some((cur_pos_before + 0.25 * err).max(0.0))
    } else {
        Some(effective_t.max(0.0))
    }
}

pub(in crate::am_agent) const PENDING_USER_QUEUE_NEXT_MAX_AGE: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq)]
pub(in crate::am_agent) struct PendingQueueNextEntry {
    pub(in crate::am_agent) track: AgentTrackInput,
    pub(in crate::am_agent) cmd_epoch: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::am_agent) struct PendingUserQueueNext {
    pub(in crate::am_agent) cmd_epoch: u64,
    /// FIFO queue of user `"Play Next"` requests deferred while primary playback is settling,
    /// `pending_queue_later` is draining, or a previous async `storeParams` `"queueNext"` is
    /// in flight. Dispatched oldest-first (`pop_front`) via `"queueNext"`: because
    /// `AMPLibraryAgent` prepends each `"queueNext"` at `upNext[0]`, clicking Play Next on `A`
    /// then `B` dispatches `A` then `B`, producing `[B, A, ...]` at `upNext[0..]` matching
    /// `SHARED.queue_tracks`.
    pub(in crate::am_agent) entries: VecDeque<PendingQueueNextEntry>,
    pub(in crate::am_agent) armed_at: Instant,
    /// When an async `storeParams` queue operation was just dispatched and more user `"queueNext"`
    /// items remain behind it, record `(sent_at, prev_up_next_len)` so we don't cancel its
    /// in-flight `mPreflightHandler` slot inside `AMPLibraryAgent`.
    pub(in crate::am_agent) awaiting_store_run_since: Option<(Instant, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::am_agent) enum PendingUserQueueNextAction {
    Discard,
    Wait,
    DispatchNext,
}

impl PendingUserQueueNext {
    pub(in crate::am_agent) fn new(cmd_epoch: u64, track: AgentTrackInput, now: Instant) -> Self {
        let mut entries = VecDeque::new();
        entries.push_back(PendingQueueNextEntry { track, cmd_epoch });
        Self {
            cmd_epoch,
            entries,
            armed_at: now,
            awaiting_store_run_since: None,
        }
    }

    pub(in crate::am_agent) fn enqueue(&mut self, track: AgentTrackInput, now: Instant) {
        self.entries.push_back(PendingQueueNextEntry {
            track,
            cmd_epoch: self.cmd_epoch,
        });
        self.armed_at = now;
    }

    pub(in crate::am_agent) fn into_undispatched_tracks(self) -> Vec<AgentTrackInput> {
        self.entries.into_iter().map(|e| e.track).collect()
    }

    pub(in crate::am_agent) fn evaluate(
        &self,
        snap: &SharedSnapshot,
        has_pending_queue_later: bool,
        live_up_next_len: Option<usize>,
        now: Instant,
    ) -> PendingUserQueueNextAction {
        if self.entries.is_empty() {
            return PendingUserQueueNextAction::Discard;
        }
        if !snap.active
            || snap.status == "Stopped"
            || snap.cmd_epoch != self.cmd_epoch
            || now.saturating_duration_since(self.armed_at) >= PENDING_USER_QUEUE_NEXT_MAX_AGE
        {
            return PendingUserQueueNextAction::Discard;
        }
        if has_pending_queue_later || !snap.is_playback_settled_for_queue_next() {
            return PendingUserQueueNextAction::Wait;
        }
        if let Some((sent_at, prev_up_next_len)) = self.awaiting_store_run_since {
            let grew = live_up_next_len.is_some_and(|n| n > prev_up_next_len);
            let timed_out =
                now.saturating_duration_since(sent_at) >= PENDING_QUEUE_LATER_STORE_STEP_WAIT;
            if !grew && !timed_out {
                return PendingUserQueueNextAction::Wait;
            }
        }
        PendingUserQueueNextAction::DispatchNext
    }
}

/// Inserts `track` immediately AFTER the currently playing track inside `queue` and returns
/// the insertion index.
/// - Non-empty `queue` with `cur_pos = Some(idx)` (`idx < queue.len()`): inserts at `idx + 1`.
/// - Non-empty `queue` with `cur_pos = None` (or out of bounds): inserts at `1.min(queue.len())`.
/// - Empty `queue`: if `current_fallback` has a non-empty title, pushes `[cur, track]` (returns `1`);
///   otherwise pushes `[track]` (returns `0`).
pub(crate) fn insert_track_after_current_in_queue(
    queue: &mut Vec<AgentTrackInput>,
    track: AgentTrackInput,
    cur_pos: Option<usize>,
    current_fallback: Option<AgentTrackInput>,
) -> usize {
    if queue.is_empty() {
        if let Some(cur) = current_fallback.filter(|c| !c.name.trim().is_empty()) {
            queue.push(cur);
            queue.push(track);
            return 1;
        }
        queue.push(track);
        return 0;
    }
    let insert_idx = match cur_pos {
        Some(idx) if idx < queue.len() => idx + 1,
        _ => 1.min(queue.len()),
    };
    queue.insert(insert_idx, track);
    insert_idx
}

pub(in crate::am_agent) fn queue_track_matches_entry(candidate: &AgentTrackInput, target: &AgentTrackInput) -> bool {
    if candidate == target {
        return true;
    }
    let tid = target.id.trim();
    if !tid.is_empty() && candidate.id.trim() == tid {
        return true;
    }
    let taid = target.effective_adam_id_str();
    if !taid.is_empty() && candidate.effective_adam_id_str() == taid {
        return true;
    }
    if tid.is_empty() && taid.is_empty() {
        let tname = target.name.trim();
        if !tname.is_empty()
            && candidate.name.trim() == tname
            && candidate.artist_name.trim() == target.artist_name.trim()
        {
            return true;
        }
    }
    false
}

pub(in crate::am_agent) fn find_rollback_index(
    queue: &[AgentTrackInput],
    tracked_cur: Option<usize>,
    target: &AgentTrackInput,
) -> Option<usize> {
    let start = tracked_cur.map(|p| p + 1).unwrap_or(0);
    if start < queue.len() {
        if let Some(rel) = queue[start..].iter().position(|cand| cand == target) {
            return Some(start + rel);
        }
        if let Some(rel) = queue[start..]
            .iter()
            .position(|cand| queue_track_matches_entry(cand, target))
        {
            return Some(start + rel);
        }
    }
    let limit = tracked_cur?;
    if let Some(idx) = queue[..limit].iter().rposition(|cand| cand == target) {
        return Some(idx);
    }
    queue[..limit]
        .iter()
        .rposition(|cand| queue_track_matches_entry(cand, target))
}

pub(in crate::am_agent) fn rollback_undispatched_queue_next_entries_with_indices(
    queue: &mut Vec<AgentTrackInput>,
    cur_pos: Option<usize>,
    undispatched: &[AgentTrackInput],
    mut on_removed_idx: impl FnMut(usize),
) -> usize {
    if queue.is_empty() || undispatched.is_empty() {
        return 0;
    }
    let mut tracked_cur = cur_pos.filter(|&p| p < queue.len());
    let mut removed = 0usize;
    for target in undispatched {
        if let Some(idx) = find_rollback_index(queue, tracked_cur, target) {
            queue.remove(idx);
            removed += 1;
            on_removed_idx(idx);
            if let Some(c) = tracked_cur {
                if idx < c {
                    tracked_cur = Some(c - 1);
                }
            }
        }
    }
    removed
}

/// Removes one matching occurrence per undispatched deferred `"queueNext"` track from `queue`,
/// searching from `cur_pos.map(|p| p + 1).unwrap_or(0)` onward first and falling back to indices
/// strictly before `cur_pos` only if playback moved past the optimistically inserted entry.
/// Never removes the currently playing track at `cur_pos`. Returns the number of entries removed.
pub(crate) fn rollback_undispatched_queue_next_entries(
    queue: &mut Vec<AgentTrackInput>,
    cur_pos: Option<usize>,
    undispatched: &[AgentTrackInput],
) -> usize {
    rollback_undispatched_queue_next_entries_with_indices(queue, cur_pos, undispatched, |_| {})
}

pub(in crate::am_agent) fn find_track_pos_in_queue(
    queue: &[AgentTrackInput],
    adam_id: Option<&str>,
    cloud_id: Option<&str>,
    req_id: Option<&str>,
    lib_item_id: Option<&str>,
    cloud_lib_cache: &HashMap<String, String>,
) -> Option<usize> {
    let cid = cloud_id.map(str::trim).filter(|s| !s.is_empty());
    let aid = adam_id.map(str::trim).filter(|s| !s.is_empty());
    let rid = req_id.map(str::trim).filter(|s| !s.is_empty());
    let lid = lib_item_id.map(str::trim).filter(|s| !s.is_empty());

    if let Some(c) = cid {
        if let Some(pos) = queue
            .iter()
            .position(|t| t.id.trim() == c || t.effective_adam_id_str() == c)
        {
            return Some(pos);
        }
    }
    if let Some(a) = aid {
        if let Some(pos) = queue
            .iter()
            .position(|t| t.effective_adam_id_str() == a || t.id.trim() == a)
        {
            return Some(pos);
        }
    }
    // Check live descriptor `libraryItemID` (via `cloud_lib_cache`) BEFORE `req_id`
    // so gapless auto-advance to a pure uploaded track never matches a stale `requested_track_id`.
    if let Some(l) = lid {
        if let Some(pos) = queue
            .iter()
            .position(|t| cloud_lib_cache.get(t.id.trim()).map(String::as_str) == Some(l))
        {
            return Some(pos);
        }
    }
    if let Some(r) = rid {
        if let Some(pos) = queue
            .iter()
            .position(|t| t.id.trim() == r || t.effective_adam_id_str() == r)
        {
            return Some(pos);
        }
    }
    None
}

pub(in crate::am_agent) fn find_track_pos_in_queue_with_meta_fallback(
    queue: &[AgentTrackInput],
    adam_id: Option<&str>,
    cloud_id: Option<&str>,
    req_id: Option<&str>,
    lib_item_id: Option<&str>,
    title: &str,
    artist: &str,
    cloud_lib_cache: &HashMap<String, String>,
) -> Option<usize> {
    if let Some(pos) = find_track_pos_in_queue(
        queue,
        adam_id,
        cloud_id,
        req_id,
        lib_item_id,
        cloud_lib_cache,
    ) {
        return Some(pos);
    }
    let raw_title = title.trim();
    if raw_title.is_empty() || is_transient_playback_placeholder_title(raw_title) {
        return None;
    }
    let title_norm = crate::backends::normalize_match_text(raw_title);
    if title_norm.is_empty() {
        return None;
    }
    let artist_norm = crate::backends::normalize_match_text(artist);
    if !artist_norm.is_empty() {
        if let Some(pos) = queue.iter().position(|t| {
            crate::backends::normalize_match_text(&t.name) == title_norm && {
                let ta = crate::backends::normalize_match_text(&t.artist_name);
                !ta.is_empty()
                    && (ta == artist_norm || ta.contains(&artist_norm) || artist_norm.contains(&ta))
            }
        }) {
            return Some(pos);
        }
        if let Some(pos) = queue.iter().position(|t| {
            crate::backends::normalize_match_text(&t.name) == title_norm
                && crate::backends::normalize_match_text(&t.artist_name).is_empty()
        }) {
            return Some(pos);
        }
        let mut unique_match = None;
        for (idx, t) in queue.iter().enumerate() {
            if crate::backends::normalize_match_text(&t.name) == title_norm {
                if unique_match.is_some() {
                    return None;
                }
                unique_match = Some(idx);
            }
        }
        return unique_match;
    }
    queue
        .iter()
        .position(|t| crate::backends::normalize_match_text(&t.name) == title_norm)
}

pub(in crate::am_agent) fn cache_track_meta_in_snapshot(snap: &mut SharedSnapshot, t: &AgentTrackInput) {
    let meta = CachedTrackMeta {
        title: t.name.clone(),
        artist: t.artist_name.clone(),
        album: t.album_name.clone(),
        duration_sec: t.duration_sec,
        artwork_url: t.artwork_url.clone(),
        audio_quality: format_audio_traits_badge(&t.audio_traits),
    };
    let aid = t.effective_adam_id();
    if !aid.is_empty() {
        if !t.audio_traits.is_empty() {
            snap.track_traits_cache
                .insert(aid.clone(), t.audio_traits.clone());
        }
        snap.track_cache.insert(aid.clone(), meta.clone());
    }
    let raw_id = t.id.trim();
    if !raw_id.is_empty() && raw_id != aid {
        if !t.audio_traits.is_empty() {
            snap.track_traits_cache
                .insert(raw_id.to_string(), t.audio_traits.clone());
        }
        snap.track_cache.insert(raw_id.to_string(), meta);
    }
}

pub(in crate::am_agent) fn snapshot_current_track_fallback(snap: &SharedSnapshot) -> Option<AgentTrackInput> {
    let title = snap.title.trim();
    if title.is_empty() || is_transient_playback_placeholder_title(title) {
        return None;
    }
    let desc_ids = extract_track_identities_from_desc(snap.current_descriptor.as_ref());
    let raw_aid = snap
        .adam_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(desc_ids.primary_id.as_deref());
    let catalog_id = raw_aid
        .filter(|id| crate::am_api::is_apple_catalog_numeric_id(id))
        .map(str::to_string);
    let id = snap
        .requested_track_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(desc_ids.cloud_universal_id.as_deref())
        .or(raw_aid)
        .or(desc_ids.library_item_id.as_deref())
        .unwrap_or_default()
        .to_string();
    let audio_traits = raw_aid
        .and_then(|aid| snap.track_traits_cache.get(aid).cloned())
        .unwrap_or_default();
    let kind = snap
        .current_descriptor
        .as_ref()
        .and_then(|d| d.get("kind"))
        .and_then(PlistValue::as_str)
        .map(str::to_string)
        .or_else(|| Some("song".to_string()));
    Some(AgentTrackInput {
        id,
        catalog_id,
        kind,
        name: title.to_string(),
        artist_name: snap.artist.clone(),
        album_name: snap.album.clone(),
        duration_sec: snap.duration_sec,
        artwork_url: snap.artwork_url.clone(),
        audio_traits,
    })
}

pub(in crate::am_agent) fn parse_queue_item_plist_to_track(
    item: &PlistValue,
    track_cache: &BoundedLruMap<CachedTrackMeta>,
    traits_cache: &BoundedLruMap<Vec<String>>,
) -> Option<AgentTrackInput> {
    let item_desc = item.get("descriptor");
    let ids = extract_track_identities_from_desc(item_desc);
    let line1 = item
        .get("line1")
        .and_then(PlistValue::as_str)
        .unwrap_or_default()
        .trim();
    let line2 = item
        .get("line2")
        .and_then(PlistValue::as_str)
        .unwrap_or_default()
        .trim();
    let dur = item
        .get("duration")
        .and_then(PlistValue::as_f64)
        .unwrap_or(0.0);

    let cached = ids
        .primary_id
        .as_deref()
        .and_then(|id| track_cache.get(id))
        .or_else(|| {
            ids.cloud_universal_id
                .as_deref()
                .and_then(|id| track_cache.get(id))
        })
        .or_else(|| {
            ids.library_item_id
                .as_deref()
                .and_then(|id| track_cache.get(id))
        });

    let title = if let Some(m) = cached.filter(|m| !m.title.trim().is_empty()) {
        m.title.clone()
    } else if !line1.is_empty() && !is_transient_playback_placeholder_title(line1) {
        line1.to_string()
    } else {
        return None;
    };

    let (line2_artist, line2_album) = if let Some((ar, al)) = line2.split_once(" — ") {
        (ar.trim().to_string(), al.trim().to_string())
    } else {
        (line2.to_string(), String::new())
    };

    let artist_name = cached
        .map(|m| m.artist.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(line2_artist);
    let album_name = cached
        .map(|m| m.album.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(line2_album);
    let duration_sec = if dur > 0.0 {
        dur
    } else {
        cached.map(|m| m.duration_sec).unwrap_or(0.0)
    };
    let artwork_url = cached.and_then(|m| m.artwork_url.clone());

    let catalog_id = ids
        .primary_id
        .as_deref()
        .filter(|id| crate::am_api::is_apple_catalog_numeric_id(id))
        .map(str::to_string);
    let id = ids
        .cloud_universal_id
        .clone()
        .or(catalog_id.clone())
        .or(ids.primary_id.clone())
        .or(ids.library_item_id.clone())
        .unwrap_or_default();
    let audio_traits = ids
        .primary_id
        .as_deref()
        .and_then(|k| traits_cache.get(k).cloned())
        .or_else(|| {
            ids.cloud_universal_id
                .as_deref()
                .and_then(|k| traits_cache.get(k).cloned())
        })
        .or_else(|| {
            ids.library_item_id
                .as_deref()
                .and_then(|k| traits_cache.get(k).cloned())
        })
        .unwrap_or_default();
    let kind = item_desc
        .and_then(|d| d.get("kind"))
        .and_then(PlistValue::as_str)
        .map(str::to_string)
        .or_else(|| Some("song".to_string()));

    Some(AgentTrackInput {
        id,
        catalog_id,
        kind,
        name: title,
        artist_name,
        album_name,
        duration_sec,
        artwork_url,
        audio_traits,
    })
}

pub(in crate::am_agent) fn apply_queue_next_to_shared_snapshot(
    snap: &mut SharedSnapshot,
    track: AgentTrackInput,
    cloud_lib_cache: &HashMap<String, String>,
    live_seed: Option<Vec<AgentTrackInput>>,
) -> (usize, SmtcState) {
    cache_track_meta_in_snapshot(snap, &track);
    if snap.queue_tracks.is_empty() {
        if let Some(seed) = live_seed {
            for t in &seed {
                cache_track_meta_in_snapshot(snap, t);
            }
            snap.queue_tracks = seed;
        }
    }
    let desc_ids = extract_track_identities_from_desc(snap.current_descriptor.as_ref());
    let adam_id = snap
        .adam_id
        .as_deref()
        .or(desc_ids.primary_id.as_deref());
    let cloud_id = desc_ids.cloud_universal_id.as_deref();
    let req_id = snap.requested_track_id.as_deref();
    let lib_id = desc_ids
        .library_item_id
        .as_deref()
        .or(snap.requested_library_item_id.as_deref());
    let cur_pos = find_track_pos_in_queue_with_meta_fallback(
        &snap.queue_tracks,
        adam_id,
        cloud_id,
        req_id,
        lib_id,
        &snap.title,
        &snap.artist,
        cloud_lib_cache,
    );
    let current_fallback = snapshot_current_track_fallback(snap);
    let insert_idx = insert_track_after_current_in_queue(
        &mut snap.queue_tracks,
        track,
        cur_pos,
        current_fallback,
    );
    let state = snap.to_smtc_state();
    (insert_idx, state)
}

pub(in crate::am_agent) fn rollback_queue_next_from_shared_snapshot(
    snap: &mut SharedSnapshot,
    expected_cmd_epoch: u64,
    undispatched: &[AgentTrackInput],
    cloud_lib_cache: &HashMap<String, String>,
) -> usize {
    if undispatched.is_empty() || snap.cmd_epoch != expected_cmd_epoch {
        return 0;
    }
    let desc_ids = extract_track_identities_from_desc(snap.current_descriptor.as_ref());
    let adam_id = snap
        .adam_id
        .as_deref()
        .or(desc_ids.primary_id.as_deref());
    let cloud_id = desc_ids.cloud_universal_id.as_deref();
    let req_id = snap.requested_track_id.as_deref();
    let lib_id = desc_ids
        .library_item_id
        .as_deref()
        .or(snap.requested_library_item_id.as_deref());
    let cur_pos = find_track_pos_in_queue_with_meta_fallback(
        &snap.queue_tracks,
        adam_id,
        cloud_id,
        req_id,
        lib_id,
        &snap.title,
        &snap.artist,
        cloud_lib_cache,
    );
    rollback_undispatched_queue_next_entries(&mut snap.queue_tracks, cur_pos, undispatched)
}

pub const TRACK_META_CACHE_MAX_ENTRIES: usize = 4096;
pub const TRACK_TRAITS_CACHE_MAX_ENTRIES: usize = 4096;
pub const HLS_MANIFEST_CACHE_MAX_ENTRIES: usize = 2048;
pub const AGENT_LYRICS_CACHE_MAX_ENTRIES: usize = 32;

/// Amortized-O(1) bounded true-LRU map backed by a `HashMap` + monotonic stamp `VecDeque`.
/// Eliminates both unbounded long-session memory growth and full-`.clear()` cache avalanches.
#[derive(Clone, Debug)]
pub struct BoundedLruMap<V> {
    pub(in crate::am_agent) map: HashMap<String, (V, u64)>,
    pub(in crate::am_agent) order: VecDeque<(String, u64)>,
    pub(in crate::am_agent) tick: u64,
    pub(in crate::am_agent) max_entries: usize,
}

impl<V> BoundedLruMap<V> {
    pub fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(1);
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            tick: 0,
            max_entries: cap,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[inline]
    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    #[inline]
    pub fn contains_key(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    #[inline]
    pub fn get(&self, key: &str) -> Option<&V> {
        self.map.get(key).map(|(v, _)| v)
    }

    pub(in crate::am_agent) fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    pub(in crate::am_agent) fn compact_if_bloated(&mut self) {
        if self.order.len() <= self.max_entries.saturating_mul(4).max(32) {
            return;
        }
        let map = &self.map;
        self.order
            .retain(|(k, stamp)| map.get(k).is_some_and(|(_, cur)| *cur == *stamp));
    }

    pub fn insert(&mut self, key: String, value: V) {
        let stamp = self.next_tick();
        self.map.insert(key.clone(), (value, stamp));
        self.order.push_back((key, stamp));
        while self.map.len() > self.max_entries {
            let Some((old_k, old_stamp)) = self.order.pop_front() else {
                break;
            };
            let is_live = self
                .map
                .get(&old_k)
                .is_some_and(|(_, cur)| *cur == old_stamp);
            if is_live {
                self.map.remove(&old_k);
            }
        }
        self.compact_if_bloated();
    }

    pub fn touch(&mut self, key: &str) {
        if !self.map.contains_key(key) {
            return;
        }
        let stamp = self.next_tick();
        if let Some(entry) = self.map.get_mut(key) {
            entry.1 = stamp;
        }
        self.order.push_back((key.to_string(), stamp));
        self.compact_if_bloated();
    }

    pub fn get_cloned_touch(&mut self, key: &str) -> Option<V>
    where
        V: Clone,
    {
        let val = self.map.get(key).map(|(v, _)| v.clone())?;
        self.touch(key);
        Some(val)
    }
}
