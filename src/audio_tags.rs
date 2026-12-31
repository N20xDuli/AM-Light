//! Pure-Rust embedded audio metadata, cover art, and lyrics writer backed by `lofty`.
//!
//! Supports writing tags into FLAC, MP3, M4A (ALAC/AAC in MP4), OGG Vorbis, Opus, WAV (ID3v2
//! chunk), and AIFF containers without any external binaries (Python/FFmpeg/MusicTag).
//!
//! Design notes:
//! - Always probes by file content (`guess_file_type()`) so `.part` / `.amtag.tmp` staging files
//!   are detected reliably before atomic rename.
//! - Uses `ItemKey::UnsyncLyrics` (USLT) for ID3v2 tags (MP3, WAV, AIFF) because `lofty` 0.26 does
//!   not map `ItemKey::Lyrics` to ID3v2; uses `ItemKey::Lyrics` for VorbisComments (FLAC, OGG,
//!   Opus) and MP4 (`©lyr`).
//! - Uses `TagType::Id3v2` on WAV files because `RIFF INFO` cannot hold cover art or rich UTF-8
//!   lyrics, while AM-Light's own `local_media` parser reads WAV ID3v2 natively.
//! - Skips non-JPEG/PNG artwork on MP4 (`covr`) so text/lyrics tagging still succeeds.

use crate::am_agent::AgentTrackInput;
use crate::lyrics::LyricsSourcePref;
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{ItemKey, Tag, TagType};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const ARTWORK_MIN_BYTES: usize = 128;
const ARTWORK_MAX_BYTES: usize = 8 * 1024 * 1024;
const ENRICH_NETWORK_TIMEOUT: Duration = Duration::from_secs(8);

/// Structured metadata payload to embed into an audio container.
#[derive(Clone, Debug, Default)]
pub struct AudioTagMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<u32>,
    pub lyrics: Option<String>,
    pub cover_bytes: Option<Vec<u8>>,
    pub cover_mime: Option<String>,
}

/// Controls whether existing embedded tag fields/artwork are preserved.
#[derive(Clone, Copy, Debug, Default)]
pub struct TagWriteOptions {
    /// When `true`, only fills missing/empty tag fields and only embeds artwork if none exists.
    pub preserve_existing: bool,
}

/// Summary of what was written to an audio file (and optional sidecar `.lrc`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagWriteOutcome {
    pub format_label: String,
    pub wrote_tags: bool,
    pub wrote_cover: bool,
    pub wrote_lyrics: bool,
    pub wrote_lrc_path: Option<PathBuf>,
}

/// User-configured post-download tagging & lyrics options.
#[derive(Clone, Debug)]
pub struct DownloadTagConfig {
    pub embed_tags: bool,
    pub embed_lyrics: bool,
    pub export_lrc: bool,
    pub lyrics_pref: LyricsSourcePref,
    pub storefront: String,
    pub user_token: Option<String>,
}

impl DownloadTagConfig {
    /// Returns `true` if any embedded tag writing or sidecar `.lrc` export is requested.
    #[inline]
    pub fn needs_any_work(&self) -> bool {
        self.embed_tags || self.export_lrc
    }
}

/// Returns a concise UI badge describing what metadata was written, or `None` if nothing changed.
pub fn format_tag_outcome_badge(outcome: &TagWriteOutcome) -> Option<String> {
    let mut parts: Vec<&str> = Vec::with_capacity(4);
    if outcome.wrote_tags {
        parts.push("标签");
    }
    if outcome.wrote_cover {
        parts.push("封面");
    }
    if outcome.wrote_lyrics {
        parts.push("歌词");
    }
    let mut label = if parts.is_empty() {
        String::new()
    } else {
        format!("已内嵌{}", parts.join("·"))
    };
    if outcome.wrote_lrc_path.is_some() {
        if label.is_empty() {
            label = "已导出 .lrc".to_string();
        } else {
            label.push_str("· .lrc");
        }
    }
    if label.is_empty() {
        None
    } else {
        Some(label)
    }
}

/// Detects common image MIME types from raw header magic bytes.
pub fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some("image/jpeg")
    } else if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        Some("image/png")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        Some("image/bmp")
    } else {
        None
    }
}

fn mime_str_to_lofty(mime: &str) -> MimeType {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => MimeType::Jpeg,
        "image/png" => MimeType::Png,
        "image/gif" => MimeType::Gif,
        "image/bmp" => MimeType::Bmp,
        "image/tiff" => MimeType::Tiff,
        other => MimeType::Unknown(other.to_string()),
    }
}

fn clean_tag_field(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if trimmed.is_empty() {
        return None;
    }
    match trimmed {
        "未知艺人" | "未知专辑" | "未知曲目" | "单曲" | "未分类专辑" => None,
        _ => Some(trimmed.to_string()),
    }
}

fn file_type_label(ft: FileType) -> &'static str {
    match ft {
        FileType::Flac => "FLAC",
        FileType::Mpeg => "MP3",
        FileType::Mp4 => "M4A",
        FileType::Vorbis => "OGG",
        FileType::Opus => "Opus",
        FileType::Wav => "WAV",
        FileType::Aiff => "AIFF",
        FileType::Ape => "APE",
        FileType::Mpc => "MPC",
        FileType::Speex => "Speex",
        FileType::Aac => "AAC",
        _ => "Audio",
    }
}

/// Downloads cover artwork bytes over the isolated cookie-free CDN pool with an 8s timeout.
pub async fn fetch_artwork_bytes(url: Option<&str>) -> Option<(Vec<u8>, &'static str)> {
    let raw = url?.trim();
    if !(raw.starts_with("http://") || raw.starts_with("https://")) {
        return None;
    }
    let fetch_url = if raw.contains("mzstatic.com") {
        crate::local_media::upscale_itunes_artwork_url(raw)
    } else {
        raw.to_string()
    };
    let req = crate::http_client::cdn_media().get(&fetch_url);
    let resp = tokio::time::timeout(ENRICH_NETWORK_TIMEOUT, req.send())
        .await
        .ok()?
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = tokio::time::timeout(ENRICH_NETWORK_TIMEOUT, resp.bytes())
        .await
        .ok()?
        .ok()?;
    if bytes.len() < ARTWORK_MIN_BYTES || bytes.len() > ARTWORK_MAX_BYTES {
        return None;
    }
    let mime = sniff_image_mime(&bytes)?;
    Some((bytes.to_vec(), mime))
}

fn set_text_field(
    tag: &mut Tag,
    key: ItemKey,
    value: Option<String>,
    preserve_existing: bool,
) -> bool {
    let Some(val) = value else {
        return false;
    };
    if preserve_existing
        && tag
            .get_string(key)
            .is_some_and(|existing| clean_tag_field(Some(existing)).is_some())
    {
        return false;
    }
    tag.remove_key(key);
    tag.insert_text(key, val)
}

/// Reads embedded metadata, lyrics, and front cover artwork (or first picture) from `path`.
///
/// Always probes by file content (`guess_file_type()`) so container format is detected regardless
/// of extension.
pub fn read_audio_tags(path: &Path) -> Result<AudioTagMetadata, String> {
    if !path.is_file() {
        return Err("音频文件不存在".to_string());
    }
    let tagged_file = Probe::open(path)
        .map_err(|e| format!("打开音频文件失败: {e}"))?
        .guess_file_type()
        .map_err(|e| format!("识别音频格式失败: {e}"))?
        .read()
        .map_err(|e| format!("读取音频标签失败: {e}"))?;

    let tag_opt = tagged_file.primary_tag().or_else(|| tagged_file.first_tag());
    let Some(tag) = tag_opt else {
        return Ok(AudioTagMetadata::default());
    };

    let parse_leading_u32 = |key: ItemKey| -> Option<u32> {
        let raw = tag.get_string(key)?.trim();
        let digits: String = raw.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse::<u32>().ok().filter(|&n| n > 0)
    };
    let year = tag
        .get_string(ItemKey::Year)
        .or_else(|| tag.get_string(ItemKey::RecordingDate))
        .and_then(|raw| {
            let digits: String = raw
                .trim()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            digits
                .parse::<u32>()
                .ok()
                .filter(|&y| (1000..=9999).contains(&y))
        });

    let lyrics = tag
        .get_string(ItemKey::Lyrics)
        .or_else(|| tag.get_string(ItemKey::UnsyncLyrics))
        .map(|s| s.trim_matches(|c: char| c == '\0').trim().to_string())
        .filter(|s| !s.is_empty());

    let pic_opt = tag
        .pictures()
        .iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| tag.pictures().first());
    let (cover_bytes, cover_mime) = match pic_opt {
        Some(pic) => {
            let bytes = pic.data().to_vec();
            let mime = pic
                .mime_type()
                .map(|m| m.as_str().to_string())
                .or_else(|| sniff_image_mime(&bytes).map(str::to_string));
            (Some(bytes), mime)
        }
        None => (None, None),
    };

    Ok(AudioTagMetadata {
        title: clean_tag_field(tag.get_string(ItemKey::TrackTitle)),
        artist: clean_tag_field(tag.get_string(ItemKey::TrackArtist)),
        album: clean_tag_field(tag.get_string(ItemKey::AlbumTitle)),
        album_artist: clean_tag_field(tag.get_string(ItemKey::AlbumArtist)),
        track_number: parse_leading_u32(ItemKey::TrackNumber),
        disc_number: parse_leading_u32(ItemKey::DiscNumber),
        year,
        lyrics,
        cover_bytes,
        cover_mime,
    })
}

/// Writes embedded metadata, cover art, and lyrics into `path` in-place.
///
/// Always probes by file content (`guess_file_type()`) so `.part` / `.amtag.tmp` files work
/// regardless of extension.
pub fn write_audio_tags(
    path: &Path,
    meta: &AudioTagMetadata,
    opts: &TagWriteOptions,
) -> Result<TagWriteOutcome, String> {
    let mut tagged_file = Probe::open(path)
        .map_err(|e| format!("打开音频文件失败: {e}"))?
        .guess_file_type()
        .map_err(|e| format!("识别音频格式失败: {e}"))?
        .read()
        .map_err(|e| format!("读取音频标签失败: {e}"))?;

    let file_type = tagged_file.file_type();
    if file_type == FileType::Aac {
        return Err("原始 ADTS AAC 容器不支持内嵌标签".to_string());
    }
    let format_label = file_type_label(file_type).to_string();

    let target_tag_type = if file_type == FileType::Wav {
        TagType::Id3v2
    } else {
        tagged_file.primary_tag_type()
    };
    if tagged_file.tag(target_tag_type).is_none() {
        tagged_file.insert_tag(Tag::new(target_tag_type));
    }
    let Some(tag) = tagged_file.tag_mut(target_tag_type) else {
        return Err(format!("无法创建 {format_label} 标签容器"));
    };

    let mut wrote_tags = false;
    wrote_tags |= set_text_field(
        tag,
        ItemKey::TrackTitle,
        clean_tag_field(meta.title.as_deref()),
        opts.preserve_existing,
    );
    wrote_tags |= set_text_field(
        tag,
        ItemKey::TrackArtist,
        clean_tag_field(meta.artist.as_deref()),
        opts.preserve_existing,
    );
    wrote_tags |= set_text_field(
        tag,
        ItemKey::AlbumTitle,
        clean_tag_field(meta.album.as_deref()),
        opts.preserve_existing,
    );
    wrote_tags |= set_text_field(
        tag,
        ItemKey::AlbumArtist,
        clean_tag_field(meta.album_artist.as_deref()),
        opts.preserve_existing,
    );
    wrote_tags |= set_text_field(
        tag,
        ItemKey::TrackNumber,
        meta.track_number.filter(|&n| n > 0).map(|n| n.to_string()),
        opts.preserve_existing,
    );
    wrote_tags |= set_text_field(
        tag,
        ItemKey::DiscNumber,
        meta.disc_number.filter(|&n| n > 0).map(|n| n.to_string()),
        opts.preserve_existing,
    );
    wrote_tags |= set_text_field(
        tag,
        ItemKey::RecordingDate,
        meta.year.filter(|&y| (1000..=9999).contains(&y)).map(|y| y.to_string()),
        opts.preserve_existing,
    );

    let mut wrote_lyrics = false;
    if let Some(lyrics_text) = meta
        .lyrics
        .as_deref()
        .map(|s| s.trim_matches(|c: char| c == '\0').trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    {
        let existing_lyrics = tag
            .get_string(ItemKey::Lyrics)
            .or_else(|| tag.get_string(ItemKey::UnsyncLyrics))
            .is_some_and(|s| !s.trim().is_empty());
        if !(opts.preserve_existing && existing_lyrics) {
            // `lofty` 0.26 rejects `ItemKey::Lyrics` for ID3v2 (`USLT` requires `UnsyncLyrics`).
            let lyrics_key = if target_tag_type == TagType::Id3v2 {
                ItemKey::UnsyncLyrics
            } else {
                ItemKey::Lyrics
            };
            tag.remove_key(lyrics_key);
            wrote_lyrics = tag.insert_text(lyrics_key, lyrics_text);
        }
    }

    let mut wrote_cover = false;
    if let Some(ref bytes) = meta.cover_bytes {
        let should_embed = !(opts.preserve_existing && !tag.pictures().is_empty());
        if should_embed && bytes.len() >= ARTWORK_MIN_BYTES {
            let detected_mime = meta
                .cover_mime
                .as_deref()
                .filter(|m| !m.trim().is_empty())
                .or_else(|| sniff_image_mime(bytes));
            if let Some(mime_str) = detected_mime {
                let lofty_mime = mime_str_to_lofty(mime_str);
                let mp4_ok =
                    file_type != FileType::Mp4 || matches!(lofty_mime, MimeType::Jpeg | MimeType::Png);
                if mp4_ok {
                    if !opts.preserve_existing {
                        tag.remove_picture_type(PictureType::CoverFront);
                    }
                    let pic = Picture::unchecked(bytes.clone())
                        .pic_type(PictureType::CoverFront)
                        .mime_type(lofty_mime)
                        .build();
                    tag.push_picture(pic);
                    wrote_cover = true;
                }
            }
        }
    }

    if wrote_tags || wrote_cover || wrote_lyrics {
        tagged_file
            .save_to_path(path, WriteOptions::default())
            .map_err(|e| format!("保存 {format_label} 标签失败: {e}"))?;
    }

    Ok(TagWriteOutcome {
        format_label,
        wrote_tags,
        wrote_cover,
        wrote_lyrics,
        wrote_lrc_path: None,
    })
}

fn is_sharing_violation(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::PermissionDenied || err.raw_os_error() == Some(32)
}

fn sibling_temp_path(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Safely updates tags on an existing user audio file: copy, tag the copy, put it in place at once.
///
/// Leaves the original file untouched if tagging fails or if the file is currently locked by playback.
pub fn write_audio_tags_atomic(
    path: &Path,
    meta: &AudioTagMetadata,
    opts: &TagWriteOptions,
) -> Result<TagWriteOutcome, String> {
    if !path.is_file() {
        return Err("音频文件不存在".to_string());
    }
    let tmp_path = sibling_temp_path(path, ".amtag.tmp");
    let _ = fs::remove_file(&tmp_path);
    let result = tag_copy_and_swap(path, &tmp_path, meta, opts);
    if !matches!(&result, Ok(o) if wrote_anything(o)) {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

fn wrote_anything(outcome: &TagWriteOutcome) -> bool {
    outcome.wrote_tags || outcome.wrote_cover || outcome.wrote_lyrics
}

fn tag_copy_and_swap(
    path: &Path,
    tmp_path: &Path,
    meta: &AudioTagMetadata,
    opts: &TagWriteOptions,
) -> Result<TagWriteOutcome, String> {
    fs::copy(path, tmp_path).map_err(|e| format!("创建临时副本失败: {e}"))?;
    let outcome = write_audio_tags(tmp_path, meta, opts)?;
    if wrote_anything(&outcome) {
        // On disk before it takes the original's place: a power cut must not leave an empty song.
        flush_to_disk(tmp_path).map_err(|e| format!("写入新标签文件失败: {e}"))?;
        fs::rename(tmp_path, path).map_err(|e| {
            if is_sharing_violation(&e) {
                "音频文件正在播放或被占用，请暂停或切歌后再写入标签".to_string()
            } else {
                format!("替换音频文件失败: {e}")
            }
        })?;
    }
    Ok(outcome)
}

fn flush_to_disk(path: &Path) -> std::io::Result<()> {
    fs::OpenOptions::new().write(true).open(path)?.sync_all()
}

/// Atomically writes a UTF-8 sidecar `.lrc` file alongside `audio_path`.
pub fn write_sidecar_lrc(audio_path: &Path, lrc_text: &str) -> Result<PathBuf, String> {
    let trimmed = lrc_text.trim();
    if trimmed.is_empty() {
        return Err("歌词内容为空".to_string());
    }
    let lrc_path = audio_path.with_extension("lrc");
    let part_path = sibling_temp_path(&lrc_path, ".part");
    let written = fs::write(&part_path, trimmed.as_bytes())
        .and_then(|()| flush_to_disk(&part_path))
        .and_then(|()| fs::rename(&part_path, &lrc_path));
    if let Err(e) = written {
        let _ = fs::remove_file(&part_path);
        return Err(format!("保存歌词文件失败: {e}"));
    }
    Ok(lrc_path)
}

/// Fetches cover artwork & lyrics concurrently (bounded by 8s timeout) and writes embedded tags
/// into `staging_path`. Returns `(outcome, sidecar_lrc_text)` so callers can export `.lrc` only
/// after the staged audio file has been atomically renamed to its final path.
pub async fn enrich_staged_audio_file(
    staging_path: &Path,
    track: &AgentTrackInput,
    cfg: &DownloadTagConfig,
    preserve_existing: bool,
) -> Result<(TagWriteOutcome, Option<String>), String> {
    if !cfg.needs_any_work() {
        return Ok((TagWriteOutcome::default(), None));
    }

    let need_cover = cfg.embed_tags;
    let need_lyrics = (cfg.embed_tags && cfg.embed_lyrics) || cfg.export_lrc;

    let cover_fut = async {
        if need_cover {
            fetch_artwork_bytes(track.artwork_url.as_deref()).await
        } else {
            None
        }
    };

    let lyrics_fut = async {
        if !need_lyrics || track.name.trim().is_empty() {
            return None;
        }
        let adam_id = {
            let trimmed = track.id.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        let parsed = tokio::time::timeout(
            ENRICH_NETWORK_TIMEOUT,
            crate::lyrics::fetch_lyrics_with_pref(
                cfg.lyrics_pref,
                adam_id,
                track.name.clone(),
                track.artist_name.clone(),
                track.album_name.clone(),
                track.duration_sec,
                cfg.storefront.clone(),
                cfg.user_token.clone(),
                false,
            ),
        )
        .await
        .ok()??;
        let lrc = parsed.to_lrc_string(true);
        if lrc.trim().is_empty() {
            None
        } else {
            Some(lrc)
        }
    };

    let (cover_opt, lyrics_opt) = tokio::join!(cover_fut, lyrics_fut);
    let sidecar_lrc = if cfg.export_lrc {
        lyrics_opt.clone()
    } else {
        None
    };

    if !cfg.embed_tags {
        return Ok((TagWriteOutcome::default(), sidecar_lrc));
    }

    let (cover_bytes, cover_mime) = match cover_opt {
        Some((bytes, mime)) => (Some(bytes), Some(mime.to_string())),
        None => (None, None),
    };
    let embedded_lyrics = if cfg.embed_lyrics { lyrics_opt } else { None };

    let meta = AudioTagMetadata {
        title: clean_tag_field(Some(&track.name)),
        artist: clean_tag_field(Some(&track.artist_name)),
        album: clean_tag_field(Some(&track.album_name)),
        album_artist: clean_tag_field(Some(&track.artist_name)),
        track_number: None,
        disc_number: None,
        year: None,
        lyrics: embedded_lyrics,
        cover_bytes,
        cover_mime,
    };

    let path_owned = staging_path.to_path_buf();
    let outcome = tokio::task::spawn_blocking(move || {
        write_audio_tags(
            &path_owned,
            &meta,
            &TagWriteOptions { preserve_existing },
        )
    })
    .await
    .map_err(|e| format!("标签写入任务异常: {e}"))??;

    Ok((outcome, sidecar_lrc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_test_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "amlight_audio_tags_{prefix}_{}_{}",
            std::process::id(),
            TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    fn minimal_png_bytes() -> Vec<u8> {
        // Valid 1x1 PNG (>128 bytes using an ancillary padding tEXt chunk so ARTWORK_MIN_BYTES passes).
        let mut png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, // signature
            0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R', // IHDR length + type
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, // 1x1
            0x08, 0x02, 0x00, 0x00, 0x00, // 8-bit RGB
            0x90, 0x77, 0x53, 0xDE, // CRC
        ];
        let mut text_payload = b"Comment\0".to_vec();
        text_payload.extend(std::iter::repeat_n(b'A', 140));
        png.extend_from_slice(&(text_payload.len() as u32).to_be_bytes());
        png.extend_from_slice(b"tEXt");
        png.extend_from_slice(&text_payload);
        png.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // CRC placeholder for test fixture
        png.extend_from_slice(&[
            0x00, 0x00, 0x00, 0x0C, b'I', b'D', b'A', b'T',
            0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00,
            0x18, 0xDD, 0x8D, 0xB0,
            0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
        ]);
        png
    }

    fn minimal_mp3_bytes() -> Vec<u8> {
        // Several valid MPEG1 Layer III 128kbps 44.1kHz stereo frames (417 bytes each).
        let mut out = Vec::new();
        for _ in 0..8 {
            out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
            out.extend(std::iter::repeat_n(0x00u8, 413));
        }
        out
    }

    fn minimal_flac_bytes() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"fLaC");
        // Last-metadata-block flag (0x80) | STREAMINFO (0x00), length = 34
        out.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]);
        // min/max block size (4096)
        out.extend_from_slice(&4096u16.to_be_bytes());
        out.extend_from_slice(&4096u16.to_be_bytes());
        // min/max frame size (0)
        out.extend_from_slice(&[0u8; 6]);
        // 44100 Hz (20 bits), 2 ch - 1 = 1 (3 bits), 16 bps - 1 = 15 (5 bits), total samples = 44100 (36 bits)
        let sr = 44100u64;
        let ch_m1 = 1u64;
        let bps_m1 = 15u64;
        let samples = 44100u64;
        let packed: u64 = (sr << 44) | (ch_m1 << 41) | (bps_m1 << 36) | samples;
        out.extend_from_slice(&packed.to_be_bytes());
        // MD5 signature (16 bytes)
        out.extend_from_slice(&[0u8; 16]);
        out
    }

    fn mp4_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let total = 8u32 + payload.len() as u32;
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(&total.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    fn minimal_m4a_bytes() -> Vec<u8> {
        let mut ftyp_payload = Vec::new();
        ftyp_payload.extend_from_slice(b"M4A ");
        ftyp_payload.extend_from_slice(&0u32.to_be_bytes());
        ftyp_payload.extend_from_slice(b"M4A mp42isom");
        let ftyp = mp4_box(b"ftyp", &ftyp_payload);

        let mut mvhd_payload = vec![0u8; 100]; // version 0, flags 0
        mvhd_payload[12..16].copy_from_slice(&1000u32.to_be_bytes()); // timescale
        mvhd_payload[16..20].copy_from_slice(&5000u32.to_be_bytes()); // duration (5s)
        let mvhd = mp4_box(b"mvhd", &mvhd_payload);

        // Include minimal `trak -> mdia -> (mdhd + hdlr + minf -> stbl -> stsd)` for valid MP4 structure.
        let mut mdhd_payload = vec![0u8; 24];
        mdhd_payload[12..16].copy_from_slice(&44100u32.to_be_bytes());
        mdhd_payload[16..20].copy_from_slice(&220500u32.to_be_bytes());
        let mdhd = mp4_box(b"mdhd", &mdhd_payload);

        let mut hdlr_payload = vec![0u8; 24];
        hdlr_payload[8..12].copy_from_slice(b"soun");
        let hdlr = mp4_box(b"hdlr", &hdlr_payload);

        let mut mp4a_payload = vec![0u8; 28]; // AudioSampleEntry header
        mp4a_payload[16..18].copy_from_slice(&2u16.to_be_bytes()); // 2 channels
        mp4a_payload[18..20].copy_from_slice(&16u16.to_be_bytes()); // 16-bit
        mp4a_payload[24..26].copy_from_slice(&44100u16.to_be_bytes()); // sample rate hi
        let mp4a = mp4_box(b"mp4a", &mp4a_payload);

        let mut stsd_payload = vec![0u8; 8];
        stsd_payload[4..8].copy_from_slice(&1u32.to_be_bytes()); // entry_count = 1
        stsd_payload.extend_from_slice(&mp4a);
        let stsd = mp4_box(b"stsd", &stsd_payload);

        let stbl = mp4_box(b"stbl", &stsd);
        let minf = mp4_box(b"minf", &stbl);
        let mut mdia_payload = Vec::new();
        mdia_payload.extend_from_slice(&mdhd);
        mdia_payload.extend_from_slice(&hdlr);
        mdia_payload.extend_from_slice(&minf);
        let mdia = mp4_box(b"mdia", &mdia_payload);
        let trak = mp4_box(b"trak", &mdia);

        let mut moov_payload = Vec::new();
        moov_payload.extend_from_slice(&mvhd);
        moov_payload.extend_from_slice(&trak);
        let moov = mp4_box(b"moov", &moov_payload);
        let mdat = mp4_box(b"mdat", &[0u8; 16]);

        let mut out = Vec::new();
        out.extend_from_slice(&ftyp);
        out.extend_from_slice(&moov);
        out.extend_from_slice(&mdat);
        out
    }

    fn sample_meta() -> AudioTagMetadata {
        AudioTagMetadata {
            title: Some("晴天".to_string()),
            artist: Some("周杰伦".to_string()),
            album: Some("叶惠美".to_string()),
            album_artist: Some("周杰伦".to_string()),
            track_number: Some(3),
            disc_number: Some(1),
            year: Some(2003),
            lyrics: Some("[00:05.00]故事的小黄花\n[00:09.20]从出生那年就飘着".to_string()),
            cover_bytes: Some(minimal_png_bytes()),
            cover_mime: Some("image/png".to_string()),
        }
    }

    fn assert_roundtrip(path: &Path, expected_format: &str, final_ext: &str) {
        let meta = sample_meta();
        let outcome = write_audio_tags(path, &meta, &TagWriteOptions { preserve_existing: false })
            .expect("write_audio_tags should succeed");
        assert_eq!(outcome.format_label, expected_format);
        assert!(outcome.wrote_tags);
        assert!(outcome.wrote_cover);
        assert!(outcome.wrote_lyrics);

        let tagged = Probe::open(path)
            .expect("probe open")
            .guess_file_type()
            .expect("guess file type")
            .read()
            .expect("read back");
        let tt = if tagged.file_type() == FileType::Wav {
            TagType::Id3v2
        } else {
            tagged.primary_tag_type()
        };
        let tag = tagged.tag(tt).expect("expected tag present");
        assert_eq!(tag.get_string(ItemKey::TrackTitle), Some("晴天"));
        assert_eq!(tag.get_string(ItemKey::TrackArtist), Some("周杰伦"));
        assert_eq!(tag.get_string(ItemKey::AlbumTitle), Some("叶惠美"));
        let lyr = tag
            .get_string(ItemKey::Lyrics)
            .or_else(|| tag.get_string(ItemKey::UnsyncLyrics));
        assert!(
            lyr.is_some_and(|s| s.contains("故事的小黄花")),
            "{expected_format} lyrics mismatch: {lyr:?}"
        );
        assert_eq!(tag.pictures().len(), 1);
        assert_eq!(tag.pictures()[0].data(), meta.cover_bytes.as_deref().unwrap());

        // Rename to real extension and verify AM-Light's own `local_media` reader parses it back.
        let final_path = path.with_extension(final_ext);
        fs::rename(path, &final_path).expect("rename to final ext");
        let read_meta = crate::local_media::read_local_audio_metadata(&final_path);
        assert_eq!(read_meta.title, "晴天", "{expected_format} title via local_media");
        assert_eq!(read_meta.artist, "周杰伦", "{expected_format} artist via local_media");
        assert_eq!(read_meta.album, "叶惠美", "{expected_format} album via local_media");
        let emb_lyr = crate::local_media::extract_embedded_lyrics(&final_path);
        assert!(
            emb_lyr.as_deref().is_some_and(|s| s.contains("故事的小黄花")),
            "{expected_format} embedded lyrics via local_media: {emb_lyr:?}"
        );
    }

    #[test]
    fn roundtrip_mp3_flac_wav_m4a_via_part_extension_and_local_media() {
        let dir = temp_test_dir("roundtrip");

        let mp3_part = dir.join("song.mp3.part");
        fs::write(&mp3_part, minimal_mp3_bytes()).unwrap();
        assert_roundtrip(&mp3_part, "MP3", "mp3");

        let flac_part = dir.join("song.flac.part");
        fs::write(&flac_part, minimal_flac_bytes()).unwrap();
        assert_roundtrip(&flac_part, "FLAC", "flac");

        let wav_part = dir.join("song.wav.part");
        fs::write(&wav_part, crate::local_media::numbered_test_wav()).unwrap();
        assert_roundtrip(&wav_part, "WAV", "wav");

        let m4a_part = dir.join("song.m4a.part");
        fs::write(&m4a_part, minimal_m4a_bytes()).unwrap();
        assert_roundtrip(&m4a_part, "M4A", "m4a");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preserve_existing_keeps_existing_fields_and_fills_missing_ones() {
        let dir = temp_test_dir("preserve");
        let flac = dir.join("existing.flac");
        fs::write(&flac, minimal_flac_bytes()).unwrap();

        let initial = AudioTagMetadata {
            title: Some("原始标题".to_string()),
            artist: Some("原始歌手".to_string()),
            ..Default::default()
        };
        write_audio_tags(&flac, &initial, &TagWriteOptions { preserve_existing: false }).unwrap();

        let incoming = AudioTagMetadata {
            title: Some("新标题".to_string()),
            artist: Some("新歌手".to_string()),
            album: Some("补全专辑".to_string()),
            lyrics: Some("[00:01.00]补全歌词".to_string()),
            cover_bytes: Some(minimal_png_bytes()),
            cover_mime: Some("image/png".to_string()),
            ..Default::default()
        };
        let outcome =
            write_audio_tags(&flac, &incoming, &TagWriteOptions { preserve_existing: true })
                .unwrap();
        assert!(outcome.wrote_tags);
        assert!(outcome.wrote_cover);
        assert!(outcome.wrote_lyrics);

        let tagged = Probe::open(&flac).unwrap().guess_file_type().unwrap().read().unwrap();
        let tag = tagged.primary_tag().unwrap();
        assert_eq!(tag.get_string(ItemKey::TrackTitle), Some("原始标题"));
        assert_eq!(tag.get_string(ItemKey::TrackArtist), Some("原始歌手"));
        assert_eq!(tag.get_string(ItemKey::AlbumTitle), Some("补全专辑"));
        assert_eq!(
            tag.get_string(ItemKey::Lyrics),
            Some("[00:01.00]补全歌词")
        );
        assert_eq!(tag.pictures().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_audio_tags_atomic_cleans_temps_and_preserves_original_on_error() {
        let dir = temp_test_dir("atomic");
        let bad = dir.join("corrupt.mp3");
        let orig_bytes = b"not a valid audio file".to_vec();
        fs::write(&bad, &orig_bytes).unwrap();
        assert!(write_audio_tags_atomic(&bad, &sample_meta(), &TagWriteOptions::default()).is_err());
        assert_eq!(fs::read(&bad).unwrap(), orig_bytes);
        assert!(!sibling_temp_path(&bad, ".amtag.tmp").exists());

        let good = dir.join("good.flac");
        fs::write(&good, minimal_flac_bytes()).unwrap();
        let out = write_audio_tags_atomic(&good, &sample_meta(), &TagWriteOptions::default())
            .expect("atomic write should succeed");
        assert!(out.wrote_tags);
        assert!(!sibling_temp_path(&good, ".amtag.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn a_file_another_program_holds_is_left_as_it_was() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        let dir = temp_test_dir("held");
        let song = dir.join("held.flac");
        fs::write(&song, minimal_flac_bytes()).unwrap();
        let held = fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&song).unwrap();
        assert!(write_audio_tags_atomic(&song, &sample_meta(), &TagWriteOptions::default()).is_err());
        assert_eq!(fs::read(&song).unwrap(), minimal_flac_bytes());
        assert!(!sibling_temp_path(&song, ".amtag.tmp").exists());
        drop(held);
        assert!(write_audio_tags_atomic(&song, &sample_meta(), &TagWriteOptions::default()).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_and_write_audio_tags_round_trip_wav() {
        let dir = temp_test_dir("read_roundtrip_wav");
        let wav = dir.join("editable.wav");
        fs::write(&wav, crate::local_media::numbered_test_wav()).unwrap();

        let cover = minimal_png_bytes();
        let meta = AudioTagMetadata {
            title: Some("编辑后标题".to_string()),
            artist: Some("测试艺人".to_string()),
            album: Some("测试专辑".to_string()),
            album_artist: Some("专辑艺人".to_string()),
            track_number: Some(3),
            disc_number: Some(1),
            year: Some(2026),
            lyrics: Some("[00:01.00]测试歌词".to_string()),
            cover_bytes: Some(cover.clone()),
            cover_mime: Some("image/png".to_string()),
        };

        let out = write_audio_tags_atomic(
            &wav,
            &meta,
            &TagWriteOptions {
                preserve_existing: false,
            },
        )
        .expect("atomic wav write should succeed");
        assert!(out.wrote_tags);
        assert!(out.wrote_cover);
        assert!(out.wrote_lyrics);

        let read_back = read_audio_tags(&wav).expect("read_audio_tags should succeed");
        assert_eq!(read_back.title.as_deref(), Some("编辑后标题"));
        assert_eq!(read_back.artist.as_deref(), Some("测试艺人"));
        assert_eq!(read_back.album.as_deref(), Some("测试专辑"));
        assert_eq!(read_back.album_artist.as_deref(), Some("专辑艺人"));
        assert_eq!(read_back.track_number, Some(3));
        assert_eq!(read_back.disc_number, Some(1));
        assert_eq!(read_back.year, Some(2026));
        assert_eq!(read_back.lyrics.as_deref(), Some("[00:01.00]测试歌词"));
        assert_eq!(read_back.cover_bytes.as_deref(), Some(cover.as_slice()));
        assert_eq!(read_back.cover_mime.as_deref(), Some("image/png"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_sidecar_lrc_roundtrips_through_lyrics_parser() {
        let dir = temp_test_dir("sidecar");
        let audio = dir.join("track.flac");
        fs::write(&audio, minimal_flac_bytes()).unwrap();
        let lrc_text = "[00:03.10]第一句\n[00:03.10]First line\n[00:08.50]第二句";
        let lrc_path = write_sidecar_lrc(&audio, lrc_text).expect("write lrc");
        assert!(lrc_path.is_file());
        assert_eq!(lrc_path.extension().and_then(|e| e.to_str()), Some("lrc"));

        let parsed = crate::lyrics::parse_sidecar_lyrics_for_audio_path(&audio)
            .expect("sidecar lrc must parse");
        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.lines[0].text, "第一句");
        assert_eq!(parsed.lines[0].translation.as_deref(), Some("First line"));
        let _ = fs::remove_dir_all(&dir);
    }
}
