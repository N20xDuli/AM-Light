//! Bit-perfect lossless output ("无损直通") for local files, NAS shares and online streams.
//!
//! When enabled, lossless integer sources (FLAC, ALAC, WAV, AIFF, CAF PCM) skip the shared-mode
//! path of [`super::render_audio_source_loop`] entirely:
//!
//! - decoding is done by `symphonia` straight to integer PCM (no float conversion);
//! - the device is opened in WASAPI **exclusive** mode at the source's own sample rate, channel
//!   count and bit depth (a wider container only ever adds zero LSBs, which keeps every bit);
//! - at 100 % app volume, samples are copied into the device buffer unchanged: no resampling,
//!   no channel folding, no DSP plugins, no dither. Below 100 % the volume is applied as an
//!   integer scale (the status says the output is then no longer bit-perfect) so the slider and
//!   mute keep working and a lossless track never jumps to full scale;
//! - every packed buffer is unpacked again and compared with what was meant to be written, and
//!   FLAC files played from start to end are checked against the MD5 stored in the file.
//!
//! Decoding runs on its own thread so a slow network read never starves the exclusive device
//! (which would otherwise replay its last buffer); a late chunk is covered with digital silence
//! and counted. Lossy or unreadable sources keep the regular path. When the output device cannot
//! take the source format in exclusive mode, playback stops with an error instead of converting.

use super::*;
use crate::backends::AudioClip;
use std::collections::VecDeque;
use symphonia::core::codecs::audio::well_known::*;
use symphonia::core::codecs::audio::{AudioCodecId, AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error as SymphError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase, Timestamp};
use windows::core::HRESULT;
use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::Media::Audio::{
    AUDCLNT_E_BUFFER_ERROR, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_E_BUFFER_TOO_LARGE,
    AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_ENDPOINT_CREATE_FAILED,
    AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED, AUDCLNT_E_SERVICE_NOT_RUNNING,
    AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_NOPERSIST, WAVEFORMATEX, WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::System::Threading::{ResetEvent, WaitForMultipleObjects};

/// `KSDATAFORMAT_SUBTYPE_PCM` (integer PCM).
const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
/// `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT` (32-bit float PCM — lossless for <= 24-bit integer audio).
const FLOAT_SUBTYPE: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const WAVE_FORMAT_PCM_TAG: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const MAX_ALIGNMENT_RETRIES: usize = 3;
/// Some drivers answer `E_INVALIDARG` instead of `AUDCLNT_E_UNSUPPORTED_FORMAT` for a format
/// they cannot take.
const E_INVALIDARG_HR: HRESULT = HRESULT(0x8007_0057_u32 as i32);
/// `AUDCLNT_E_INVALID_DEVICE_PERIOD`: treat as unsupported for the probed format/period.
const AUDCLNT_E_INVALID_DEVICE_PERIOD_HR: HRESULT = HRESULT(0x8889_0020_u32 as i32);
/// Decoded frames kept ahead of the device (seconds).
const QUEUE_AHEAD_SEC: f64 = 3.0;
/// Consecutive undecodable packets tolerated before giving up on the file.
const MAX_CONSECUTIVE_DECODE_ERRORS: usize = 16;
/// The device stopped asking for audio for this long: treat it as lost.
const DEVICE_STALL_LIMIT: Duration = Duration::from_secs(3);

/// Re-checks of the Windows default device while following it (`audio_viz::output_device_epoch`
/// already signals OS default switches immediately; keep periodic COM RPC off the hot path).
const DEFAULT_DEVICE_PROBE: Duration = Duration::from_millis(2500);
/// Reopen attempts after the device disappears before playback gives up.
const MAX_DEVICE_REOPENS: usize = 3;

static ENABLED: AtomicBool = AtomicBool::new(false);
/// Bumped every time the switch changes, so a running track can move to the other path.
static SWITCH_EPOCH: AtomicU64 = AtomicU64::new(0);
/// Bumped whenever the status changes, so the UI can tell without formatting the text.
static STATUS_REV: AtomicU64 = AtomicU64::new(0);
/// `(session generation, status)` of the latest status, so a finishing worker never overwrites
/// the status of the track that replaced it. The status is kept as data and turned into text
/// when read, so it always follows the current UI language.
static STATUS: Lazy<RwLock<(u64, Option<Status>)>> = Lazy::new(|| RwLock::new((0, None)));

/// What the bit-perfect path last did.
#[derive(Clone)]
enum Status {
    NotLossless,
    Unreadable(String),
    Notice(String),
    Playing {
        scaled: bool,
    },
    Finished {
        info: SrcInfo,
        check: OutputCheck,
        skipped_packets: u64,
        checksum: Option<bool>,
    },
    Failed(BpError),
}

impl Status {
    fn text(&self) -> String {
        match self {
            // A lossy track on the regular path is expected, not worth a line.
            Status::NotLossless => String::new(),
            Status::Notice(s) => s.clone(),
            Status::Unreadable(e) => format!(
                "{}{e}",
                l10n(
                    "无法读取此歌曲，已使用常规输出：",
                    [
                        "無法讀取此歌曲，已使用一般輸出：",
                        "Couldn't read this song; using regular output: ",
                        "この曲を読み込めません。通常出力を使用：",
                        "이 노래를 읽을 수 없어 일반 출력을 사용합니다: ",
                    ],
                )
            ),
            // Normal playback needs no line; only a volume below 100% does.
            Status::Playing { scaled: true, .. } => volume_notice(),
            Status::Playing { .. } => String::new(),
            Status::Finished {
                info,
                check,
                skipped_packets,
                checksum,
            } => finished_status(info, check, *skipped_packets, *checksum, false),
            Status::Failed(e) => format!(
                "{}{}",
                l10n(
                    "无损直通失败：",
                    [
                        "無損直通失敗：",
                        "Bit-perfect output failed: ",
                        "ビットパーフェクト出力に失敗：",
                        "비트 퍼펙트 출력 실패: ",
                    ],
                ),
                e.text()
            ),
        }
    }
}

/// Errors that end bit-perfect playback. The common ones are kept as kinds so their text follows
/// the UI language; the rest carry the technical message as produced.
#[derive(Clone, Debug)]
pub(super) enum BpError {
    DeviceBusy,
    ExclusiveNotAllowed,
    /// The device disappeared; the detail says how it was noticed.
    DeviceLost(String),
    FormatUnsupported {
        sr: u32,
        bits: u32,
        ch: usize,
    },
    Other(String),
}

impl From<String> for BpError {
    fn from(s: String) -> Self {
        BpError::Other(s)
    }
}

impl BpError {
    fn should_skip_reopen_retry(&self) -> bool {
        matches!(
            self,
            BpError::DeviceBusy | BpError::ExclusiveNotAllowed | BpError::FormatUnsupported { .. }
        )
    }

    pub(super) fn text(&self) -> String {
        match self {
            BpError::DeviceBusy => msg_device_busy(),
            BpError::ExclusiveNotAllowed => msg_exclusive_not_allowed(),
            BpError::DeviceLost(detail) if detail.is_empty() => msg_device_lost(),
            BpError::DeviceLost(detail) => format!("{}: {detail}", msg_device_lost()),
            BpError::FormatUnsupported { sr, bits, ch } => msg_format_unsupported(*sr, *bits, *ch),
            BpError::Other(s) => s.clone(),
        }
    }
}

/// Turns the bit-perfect path on or off; a playing track switches paths at its current position.
pub fn set_enabled(on: bool) {
    let was = ENABLED.swap(on, Ordering::AcqRel);
    if was != on {
        SWITCH_EPOCH.fetch_add(1, Ordering::AcqRel);
        // A paused bit-perfect stream holds the device exclusively: wake it to release it now.
        notify_player_worker();
    }
    if !on {
        let cleared = match STATUS.write() {
            Ok(mut s) => {
                let had = s.1.is_some();
                *s = (0, None);
                had
            }
            Err(_) => false,
        };
        if cleared {
            STATUS_REV.fetch_add(1, Ordering::AcqRel);
            wake_ui();
        }
    }
}

/// Changes whenever the switch is flipped.
pub(super) fn switch_epoch() -> u64 {
    SWITCH_EPOCH.load(Ordering::Acquire)
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

/// What the bit-perfect path is doing right now, in the current UI language (empty when idle
/// or disabled).
/// Changes whenever the status does.
pub fn bitperfect_status_rev() -> u64 {
    STATUS_REV.load(Ordering::Acquire)
}

pub(super) fn bump_status_rev() {
    STATUS_REV.fetch_add(1, Ordering::AcqRel);
    wake_ui();
}

pub fn bitperfect_status_text() -> String {
    STATUS
        .read()
        .ok()
        .and_then(|s| s.1.as_ref().map(Status::text))
        .unwrap_or_default()
}

fn set_status(gen: u64, status: Status) {
    let written = match STATUS.write() {
        Ok(mut s) if gen >= s.0 || gen == 0 => {
            *s = (gen, Some(status));
            true
        }
        _ => false,
    };
    if written {
        STATUS_REV.fetch_add(1, Ordering::AcqRel);
        wake_ui();
    }
}

/// Clears the status written by session `gen` (playback stopped without a successor).
fn clear_status_of(gen: u64) {
    let cleared = match STATUS.write() {
        Ok(mut s) if s.0 == gen && s.1.is_some() => {
            s.1 = None;
            true
        }
        _ => false,
    };
    if cleared {
        STATUS_REV.fetch_add(1, Ordering::AcqRel);
        wake_ui();
    }
}

/// Picks the text for the active UI language: `zh` for Simplified Chinese, then
/// `[Traditional Chinese, English, Japanese, Korean]`.
pub(super) fn l10n(zh: &str, other: [&str; 4]) -> String {
    use crate::i18n::ResolvedLang;
    match crate::i18n::active_resolved_language() {
        ResolvedLang::ZhCn => zh,
        ResolvedLang::ZhTw => other[0],
        ResolvedLang::En => other[1],
        ResolvedLang::Ja => other[2],
        ResolvedLang::Ko => other[3],
    }
    .to_string()
}

/// Why a track did not take the bit-perfect path.
pub(super) enum Probe {
    Lossless(Box<LosslessSource>),
    NotLossless,
    Unreadable(String),
}

/// Called when a track goes through the regular path while the switch is on.
pub(super) fn note_regular_path(gen: u64, probe: Probe) {
    if !is_enabled() {
        return;
    }
    let status = match probe {
        Probe::Unreadable(e) => Status::Unreadable(e),
        _ => Status::NotLossless,
    };
    set_status(gen, status);
}

/// Publishes a non-error status line from the decoded exclusive path in `native_player.rs`.
pub(super) fn note_decoded_exclusive_status(gen: u64, message: String) {
    if !is_enabled() {
        return;
    }
    set_status(gen, Status::Notice(message));
}

// ---------------------------------------------------------------------------------------------
// Sample packing
// ---------------------------------------------------------------------------------------------

/// Device sample container: bytes per sample, valid bits, and float flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OutFormat {
    pub(super) container_bytes: usize,
    pub(super) valid_bits: u16,
    pub(super) is_float: bool,
}

/// Exclusive formats to try for a source of `bits` bits, best first. Every candidate holds the
/// source losslessly: the container and valid bits are never narrower than the source.
///
/// For 24-bit containers, prefer 4-byte aligned frames (`24-in-32`, `32-bit int` with zero LSB
/// padding — bit-exact for 24-bit) ahead of 3-byte packed `24-in-24` (`nBlockAlign = 6`), which
/// triggers popping/crackling on many Windows `usbaudio2.sys` USB DACs (e.g. CS43131 dongles)
/// and is rejected by HDMI drivers.
/// 32-bit IEEE float has 24 bits of integer precision in its mantissa, so it represents 16/24-bit
/// PCM bit-exact on DACs that only expose float in exclusive mode.
fn format_candidates(bits: u32) -> Vec<OutFormat> {
    let f = |container_bytes, valid_bits, is_float| OutFormat {
        container_bytes,
        valid_bits,
        is_float,
    };
    if bits <= 16 {
        vec![
            f(2, 16, false),
            f(4, 24, false),
            f(4, 32, false),
            f(3, 24, false),
            f(4, 32, true),
        ]
    } else if bits <= 24 {
        vec![
            f(4, 24, false),
            f(4, 32, false),
            f(3, 24, false),
            f(4, 32, true),
        ]
    } else {
        vec![f(4, 32, false), f(4, 32, true)]
    }
}

/// Selects candidate output sample rates matching `AMExclusive::ResamplingPolicy`:
/// native `source_sr` first, then nearest higher rates (preserving full bandwidth),
/// then descending lower rates.
pub(super) fn select_output_sample_rates(source_sr: u32, device_hint_sr: u32) -> Vec<u32> {
    const STANDARD: &[u32] = &[
        192_000, 176_400, 96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000,
    ];
    let mut rates = vec![source_sr.max(8_000)];
    let mut extras = Vec::new();
    let mut push = |r: u32| {
        if r >= 8_000 && r != rates[0] && !extras.contains(&r) {
            extras.push(r);
        }
    };
    push(device_hint_sr);
    for &r in STANDARD {
        push(r);
    }
    extras.sort_by(|&a, &b| {
        let a_hi = a > source_sr;
        let b_hi = b > source_sr;
        if a_hi != b_hi {
            b_hi.cmp(&a_hi)
        } else if a_hi {
            a.cmp(&b)
        } else {
            b.cmp(&a)
        }
    });
    rates.extend(extras);
    rates
}

/// Writes left-justified `i32` samples into a little-endian device buffer.
/// Only the low bits the container drops are discarded; callers guarantee they are zero.
#[cfg(test)]
fn pack_samples(src: &[i32], container_bytes: usize, dst: &mut [u8]) {
    match container_bytes {
        2 => {
            for (s, d) in src.iter().zip(dst.chunks_exact_mut(2)) {
                d.copy_from_slice(&((*s >> 16) as i16).to_le_bytes());
            }
        }
        3 => {
            for (s, d) in src.iter().zip(dst.chunks_exact_mut(3)) {
                let b = s.to_le_bytes();
                d.copy_from_slice(&b[1..4]);
            }
        }
        _ => {
            for (s, d) in src.iter().zip(dst.chunks_exact_mut(4)) {
                d.copy_from_slice(&s.to_le_bytes());
            }
        }
    }
}

/// Packs samples into the device layout while checking the declared low-bit
/// mask and verifying the packed bytes in the same pass. Returns
/// `(samples_beyond_declared_bits, packing_mismatches)`.
fn pack_samples_checked(
    src: &[i32],
    fmt: OutFormat,
    dst: &mut [u8],
    low_mask: i32,
) -> (u64, u64) {
    let mut beyond = 0u64;
    let mut mismatches = 0u64;
    if fmt.is_float {
        const FULL_SCALE: f32 = 2_147_483_648.0;
        for (s, d) in src.iter().zip(dst.chunks_exact_mut(4)) {
            let v = (*s as f32) / FULL_SCALE;
            d.copy_from_slice(&v.to_le_bytes());
            if *s & low_mask != 0 {
                beyond += 1;
            }
        }
        return (beyond, mismatches);
    }
    match fmt.container_bytes {
        2 => {
            for (s, d) in src.iter().zip(dst.chunks_exact_mut(2)) {
                let v = (*s >> 16) as i16;
                *d.first_mut().unwrap() = v as u8;
                *d.get_mut(1).unwrap() = (v >> 8) as u8;
                if (v as i32).wrapping_shl(16) != *s {
                    mismatches += 1;
                }
                if *s & low_mask != 0 {
                    beyond += 1;
                }
            }
        }
        3 => {
            for (s, d) in src.iter().zip(dst.chunks_exact_mut(3)) {
                let b = s.to_le_bytes();
                d[0] = b[1];
                d[1] = b[2];
                d[2] = b[3];
                if i32::from_le_bytes([0, b[1], b[2], b[3]]) != *s {
                    mismatches += 1;
                }
                if *s & low_mask != 0 {
                    beyond += 1;
                }
            }
        }
        _ => {
            let valid_mask = if fmt.valid_bits <= 24 { !0xFF } else { !0 };
            for (s, d) in src.iter().zip(dst.chunks_exact_mut(4)) {
                let v = *s & valid_mask;
                let b = v.to_le_bytes();
                d.copy_from_slice(&b);
                if *s & low_mask != 0 {
                    beyond += 1;
                }
            }
        }
    }
    (beyond, mismatches)
}

/// Reads a device buffer back into left-justified `i32` samples (inverse of [`pack_samples`]).
#[cfg(test)]
fn unpack_sample(src: &[u8], container_bytes: usize) -> i32 {
    match container_bytes {
        2 => (i16::from_le_bytes([src[0], src[1]]) as i32) << 16,
        3 => i32::from_le_bytes([0, src[0], src[1], src[2]]),
        _ => i32::from_le_bytes([src[0], src[1], src[2], src[3]]),
    }
}

/// Mask of the low bits that must be zero in a left-justified sample of `bits` bits.
fn low_bits_mask(bits: u32) -> i32 {
    if bits >= 32 {
        0
    } else {
        ((1u64 << (32 - bits)) - 1) as i32
    }
}

/// WAVE channel mask for the standard layouts used by FLAC, ALAC and WAV.
fn channel_mask(ch: usize) -> u32 {
    match ch {
        1 => 0x4,   // FC
        2 => 0x3,   // FL FR
        3 => 0x7,   // FL FR FC
        4 => 0x33,  // FL FR BL BR
        5 => 0x37,  // FL FR FC BL BR
        6 => 0x3F,  // 5.1
        7 => 0x70F, // 6.1
        8 => 0x63F, // 7.1
        _ => 0,
    }
}

/// Whether the format may also be offered with the plain `WAVE_FORMAT_PCM` header. Not 24-bit in three
/// bytes: NVIDIA HDMI calls that supported, takes it and plays it at 4/3 of the speed.
fn takes_plain_header(fmt: OutFormat) -> bool {
    usize::from(fmt.valid_bits) == fmt.container_bytes * 8 && fmt.container_bytes != 3
}

fn make_wave_format_ex(sr: u32, ch: usize, fmt: OutFormat, decl: u8) -> WAVEFORMATEXTENSIBLE {
    let block_align = (ch * fmt.container_bytes) as u16;
    if decl == 2 && ch <= 2 && takes_plain_header(fmt) {
        let tag = if fmt.is_float {
            WAVE_FORMAT_IEEE_FLOAT_TAG
        } else {
            WAVE_FORMAT_PCM_TAG
        };
        return WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: tag,
                nChannels: ch as u16,
                nSamplesPerSec: sr,
                nAvgBytesPerSec: sr * u32::from(block_align),
                nBlockAlign: block_align,
                wBitsPerSample: (fmt.container_bytes * 8) as u16,
                cbSize: 0,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 0,
            },
            dwChannelMask: 0,
            SubFormat: windows::core::GUID::from_u128(0),
        };
    }
    let mask = if decl == 1 { 0 } else { channel_mask(ch) };
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE_TAG as u16,
            nChannels: ch as u16,
            nSamplesPerSec: sr,
            nAvgBytesPerSec: sr * u32::from(block_align),
            nBlockAlign: block_align,
            wBitsPerSample: (fmt.container_bytes * 8) as u16,
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: fmt.valid_bits,
        },
        dwChannelMask: mask,
        SubFormat: if fmt.is_float {
            FLOAT_SUBTYPE
        } else {
            SUBTYPE_PCM
        },
    }
}

#[cfg(test)]
fn make_wave_format(sr: u32, ch: usize, fmt: OutFormat) -> WAVEFORMATEXTENSIBLE {
    make_wave_format_ex(sr, ch, fmt, 0)
}

// ---------------------------------------------------------------------------------------------
// Lossless integer decoding
// ---------------------------------------------------------------------------------------------

fn is_lossless_integer_codec(id: AudioCodecId) -> bool {
    matches!(
        id,
        CODEC_ID_FLAC
            | CODEC_ID_ALAC
            | CODEC_ID_PCM_S32LE
            | CODEC_ID_PCM_S32LE_PLANAR
            | CODEC_ID_PCM_S32BE
            | CODEC_ID_PCM_S32BE_PLANAR
            | CODEC_ID_PCM_S24LE
            | CODEC_ID_PCM_S24LE_PLANAR
            | CODEC_ID_PCM_S24BE
            | CODEC_ID_PCM_S24BE_PLANAR
            | CODEC_ID_PCM_S16LE
            | CODEC_ID_PCM_S16LE_PLANAR
            | CODEC_ID_PCM_S16BE
            | CODEC_ID_PCM_S16BE_PLANAR
            | CODEC_ID_PCM_S8
            | CODEC_ID_PCM_S8_PLANAR
            | CODEC_ID_PCM_U32LE
            | CODEC_ID_PCM_U32LE_PLANAR
            | CODEC_ID_PCM_U32BE
            | CODEC_ID_PCM_U32BE_PLANAR
            | CODEC_ID_PCM_U24LE
            | CODEC_ID_PCM_U24LE_PLANAR
            | CODEC_ID_PCM_U24BE
            | CODEC_ID_PCM_U24BE_PLANAR
            | CODEC_ID_PCM_U16LE
            | CODEC_ID_PCM_U16LE_PLANAR
            | CODEC_ID_PCM_U16BE
            | CODEC_ID_PCM_U16BE_PLANAR
            | CODEC_ID_PCM_U8
            | CODEC_ID_PCM_U8_PLANAR
    )
}

fn codec_label(id: AudioCodecId) -> &'static str {
    match id {
        CODEC_ID_FLAC => "FLAC",
        CODEC_ID_ALAC => "ALAC",
        _ => "PCM",
    }
}

/// Extensions that are never lossless; skipping them saves a probe per track.
fn is_lossy_only_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp3" | "aac" | "ogg" | "oga" | "opus" | "wma" | "mp2" | "mp1" | "ac3" | "eac3" | "dts"
    )
}

/// Extensions of containers that hold lossless audio (or may, like MP4/M4A/M4S with ALAC/FLAC).
fn is_lossless_container_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "flac" | "fla" | "wav" | "wave" | "aif" | "aiff" | "aifc" | "caf" | "m4a" | "m4s" | "mp4" | "alac"
    )
}

/// Bit depth from an `ALACSpecificConfig` cookie (24 bytes: frameLength u32, compatibleVersion u8,
/// bitDepth u8, …), optionally wrapped in its 12-byte `alac` atom header.
fn alac_cookie_bit_depth(cookie: &[u8]) -> Option<u32> {
    let cfg = if cookie.len() >= 36 && &cookie[4..8] == b"alac" {
        &cookie[12..]
    } else {
        cookie
    };
    (cfg.len() >= 24).then(|| u32::from(cfg[5]))
}

static CODECS: Lazy<CodecRegistry> = Lazy::new(|| {
    let mut reg = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut reg);
    reg
});

pub(super) enum DecodedChunk {
    Data,
    EndOfStream,
}

/// A lossless track decoded to left-justified `i32` samples.
pub(super) struct LosslessSource {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    start_ts: i64,
    pub sr: u32,
    pub ch: usize,
    pub bits: u32,
    pub dur_sec: f64,
    pub codec: &'static str,
    /// The file carries a checksum the decoder can verify (FLAC STREAMINFO MD5).
    has_checksum: bool,
    /// Every sample from the first to the last went through the decoder in order.
    checksum_eligible: bool,
    /// After a seek: the exact timestamp the first output sample must have.
    skip_to_ts: Option<i64>,
    /// Packets the decoder could not decode and skipped (their audio is missing).
    skipped_packets: u64,
    /// Only this part of the file is played; positions count from its start.
    clip: Option<AudioClip>,
}

impl LosslessSource {
    /// `known_lossless_ext`: the file name says lossless, so a container that cannot be parsed is
    /// a read failure; otherwise it is just a format this path does not take (e.g. MP3 without an
    /// extension).
    fn from_media_source(
        source: Box<dyn MediaSource>,
        hint: &Hint,
        known_lossless_ext: bool,
    ) -> Result<Option<Self>, String> {
        let mss = MediaSourceStream::new(source, Default::default());
        let format = match symphonia::default::get_probe().probe(
            hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        ) {
            Ok(f) => f,
            Err(_) if !known_lossless_ext => return Ok(None),
            Err(e) => return Err(format!("无法解析音频容器: {e}")),
        };
        let Some(track) = format
            .default_track(TrackType::Audio)
            .or_else(|| {
                format
                    .tracks()
                    .iter()
                    .find(|t| t.codec_params.as_ref().and_then(|p| p.audio()).is_some())
            })
            .cloned()
        else {
            return Ok(None);
        };
        let Some(params) = track.codec_params.as_ref().and_then(|p| p.audio()).cloned() else {
            return Ok(None);
        };
        if !is_lossless_integer_codec(params.codec) {
            return Ok(None);
        }
        let (sr, ch, bps, dur_sec) = crate::ogg_decoder::extract_audio_meta(&track, &params);
        if params.sample_rate.is_none() || params.channels.is_none() {
            return Ok(None);
        }
        let mut opts = AudioDecoderOptions::default();
        opts.verify = true;
        let decoder = CODECS
            .make_audio_decoder(&params, &opts)
            .map_err(|e| format!("无损解码器初始化失败: {e}"))?;
        // MP4/CAF containers leave the ALAC bit depth inside the codec's own config.
        let bits = bps
            .map(u32::from)
            .or(decoder.codec_params().bits_per_sample)
            .or_else(|| {
                (params.codec == CODEC_ID_ALAC)
                    .then(|| alac_cookie_bit_depth(params.extra_data.as_deref()?))
                    .flatten()
            });
        let Some(bits) = bits.filter(|b| (8..=32).contains(b)) else {
            return Ok(None);
        };
        Ok(Some(Self {
            format,
            decoder,
            track_id: track.id,
            time_base: track.time_base,
            start_ts: track.start_ts.get(),
            sr,
            ch,
            bits,
            dur_sec,
            codec: codec_label(params.codec),
            has_checksum: params.verification_check.is_some(),
            checksum_eligible: true,
            skip_to_ts: None,
            skipped_packets: 0,
            clip: None,
        }))
    }

    fn with_clip(mut self, clip: AudioClip) -> Result<Self, String> {
        let file_dur_sec = if self.dur_sec > 0.1 { self.dur_sec } else { clip.file_dur_sec };
        self.dur_sec = AudioClip { file_dur_sec, ..clip }.duration_sec();
        self.clip = Some(clip);
        self.seek_to(0.0)?;
        Ok(self)
    }

    /// Number of frames covered by `ts_delta` time-base units.
    fn ts_to_frames(&self, ts_delta: i64) -> i64 {
        match self.time_base {
            Some(tb) => {
                let n = ts_delta as i128 * tb.numer.get() as i128 * self.sr as i128;
                let d = tb.denom.get() as i128;
                ((n + d / 2) / d) as i64
            }
            None => ts_delta,
        }
    }

    fn ts_to_sec(&self, ts: i64) -> f64 {
        let rel = ts.saturating_sub(self.start_ts).max(0);
        match self.time_base {
            Some(tb) => tb
                .calc_time(Timestamp::new(rel))
                .map(|t| (t.as_nanos() as f64) * 1e-9)
                .unwrap_or(0.0),
            None => rel as f64 / self.sr as f64,
        }
    }

    /// Seeks so that the next decoded sample is exactly the one at `target_sec`.
    /// Returns the position of that sample in seconds.
    fn seek_to(&mut self, target_sec: f64) -> Result<f64, String> {
        let clamped = if target_sec.is_finite() {
            target_sec.max(0.0)
        } else {
            0.0
        };
        let clip_start = self.clip.map_or(0.0, |c| c.start_sec);
        let clamped = clamped + clip_start;
        let time = Time::try_from_secs_f64(clamped).unwrap_or(Time::ZERO);
        let seeked = self
            .format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .or_else(|_| {
                self.format.seek(
                    SeekMode::Coarse,
                    SeekTo::Time {
                        time,
                        track_id: Some(self.track_id),
                    },
                )
            })
            .map_err(|e| format!("无损定位失败 ({clamped:.2}s): {e}"))?;
        self.decoder.reset();
        self.checksum_eligible = false;
        let required = seeked.required_ts.get();
        self.skip_to_ts = Some(required);
        Ok((self.ts_to_sec(required) - clip_start).max(0.0))
    }

    /// Decodes the next packet into `out` (interleaved, left-justified `i32`).
    fn next_chunk(&mut self, out: &mut Vec<i32>) -> Result<DecodedChunk, String> {
        let mut decode_errors = 0usize;
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(DecodedChunk::EndOfStream),
                Err(SymphError::IoError(ref e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(DecodedChunk::EndOfStream)
                }
                Err(SymphError::ResetRequired) => {
                    return Err("音轨参数在播放中改变，无法继续无损直通".to_string())
                }
                Err(e) => return Err(format!("读取无损音频包失败: {e}")),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let pts = packet.pts.get();
            let decoded = match self.decoder.decode(&packet) {
                Ok(buf) => buf,
                Err(SymphError::DecodeError(msg)) => {
                    decode_errors += 1;
                    self.skipped_packets += 1;
                    self.checksum_eligible = false;
                    crate::logger::warn("bitperfect", &format!("跳过无法解码的音频包: {msg}"));
                    if decode_errors >= MAX_CONSECUTIVE_DECODE_ERRORS {
                        return Err(format!("无损音频持续解码失败，文件可能已损坏: {msg}"));
                    }
                    continue;
                }
                Err(SymphError::IoError(ref e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(DecodedChunk::EndOfStream)
                }
                Err(e) => return Err(format!("无损解码错误: {e}")),
            };
            let spec = decoded.spec();
            if spec.rate() != self.sr || spec.channels().count() != self.ch {
                return Err("音频格式在播放中改变，无法继续无损直通".to_string());
            }
            let frames = decoded.frames();
            if frames == 0 {
                continue;
            }
            let total = frames * self.ch;
            if decoded.samples_interleaved() != total {
                decode_errors += 1;
                self.skipped_packets += 1;
                self.checksum_eligible = false;
                crate::logger::warn(
                    "bitperfect",
                    &format!(
                        "解码缓冲通道布局异常（期望 {} 个交错样本，实际 {}）",
                        total,
                        decoded.samples_interleaved()
                    ),
                );
                if decode_errors >= MAX_CONSECUTIVE_DECODE_ERRORS {
                    return Err("无损解码输出格式异常，无法继续无损直通".to_string());
                }
                continue;
            }
            // Avoid zero-filling the whole packet before overwriting it; the
            // interleaved copy below writes every element before `out` is read.
            out.clear();
            out.reserve(total);
            // SAFETY: the interleaved sample count equals `total` and the copy
            // fills all `total` elements before `out` is read (subsequent code
            // only truncates/drains it).
            unsafe { out.set_len(total) };
            decoded.copy_to_slice_interleaved::<i32, _>(&mut out[..]);

            if let Some(required) = self.skip_to_ts {
                let skip = self.ts_to_frames(required - pts).max(0) as usize;
                if skip >= frames {
                    continue;
                }
                out.drain(..skip * self.ch);
                self.skip_to_ts = None;
            }
            if let Some(clip) = self.clip {
                let packet_frame = self.ts_to_frames(pts - self.start_ts);
                let first_frame = packet_frame + (frames - out.len() / self.ch) as i64;
                let left = out.len() / self.ch;
                // Neighbouring clips round the same boundary the same way.
                let frame_at = |sec: f64| {
                    ((sec * self.sr as f64).round() as i64 - first_frame).clamp(0, left as i64)
                        as usize
                };
                let end = clip.end_sec.map_or(left, frame_at);
                if end == 0 {
                    return Ok(DecodedChunk::EndOfStream);
                }
                let first = frame_at(clip.start_sec);
                if first >= end {
                    continue;
                }
                out.truncate(end * self.ch);
                out.drain(..first * self.ch);
            }
            return Ok(DecodedChunk::Data);
        }
    }

    /// Result of the file's own checksum, when the whole file was decoded in one pass.
    fn finish_checksum(&mut self) -> Option<bool> {
        if !self.has_checksum || !self.checksum_eligible {
            return None;
        }
        self.decoder.finalize().verify_ok
    }
}

/// Opens `source_url_or_path` for bit-perfect playback. Lossy, unknown or remote (non-loopback)
/// sources keep the regular playback path.
pub(super) fn open_lossless_source(
    source_url_or_path: &str,
    stream: &ResolvedAudioStream,
) -> Probe {
    let opened = try_open_lossless_source(source_url_or_path, stream).and_then(|src| {
        match (src, stream.clip) {
            (Some(src), Some(clip)) => src.with_clip(clip).map(Some),
            (src, _) => Ok(src),
        }
    });
    match opened {
        Ok(Some(src)) => Probe::Lossless(Box::new(src)),
        Ok(None) => Probe::NotLossless,
        Err(e) => {
            crate::logger::warn(
                "bitperfect",
                &format!("无损直通无法读取此曲目，改走常规路径: {e}"),
            );
            Probe::Unreadable(e)
        }
    }
}

fn try_open_lossless_source(
    source_url_or_path: &str,
    stream: &ResolvedAudioStream,
) -> Result<Option<LosslessSource>, String> {
    let trimmed = source_url_or_path.trim();
    let is_http = is_http_media_url(Path::new(trimmed));
    let path_part = if is_http {
        trimmed.split(['?', '#']).next().unwrap_or(trimmed)
    } else {
        trimmed
    };
    let codec_low = stream.codec.trim().to_ascii_lowercase();
    let codec_is_lossless = matches!(codec_low.as_str(), "flac" | "alac" | "pcm");
    let ext = {
        let hint_ext = stream.file_ext.trim().trim_start_matches('.');
        if hint_ext.is_empty() {
            Path::new(path_part)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_string()
        } else {
            hint_ext.to_string()
        }
    };
    if !codec_is_lossless && is_lossy_only_extension(&ext) {
        return Ok(None);
    }
    let mut hint = Hint::new();
    if !ext.is_empty() {
        hint.with_extension(&ext);
    } else if codec_low == "flac" {
        hint.with_extension("flac");
    } else if codec_low == "alac" {
        hint.with_extension("m4a");
    }
    let known_lossless = codec_is_lossless || is_lossless_container_extension(&ext);

    if is_http {
        // Online and NAS streams are served by AM-Light's own loopback Range proxy.
        let host = url::Url::parse(trimmed)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase));
        if !matches!(host.as_deref(), Some("127.0.0.1" | "localhost" | "[::1]")) {
            return Ok(None);
        }
        let src = crate::ogg_decoder::LoopbackHttpRangeMediaSource::open(trimmed)?;
        LosslessSource::from_media_source(Box::new(src), &hint, known_lossless)
    } else {
        if let Some(source) =
            crate::am_native::store_playback::growing_media_source_for(std::path::Path::new(trimmed))
        {
            return LosslessSource::from_media_source(source, &hint, known_lossless);
        }
        let f = File::open(trimmed).map_err(|e| format!("无法打开音频文件: {e}"))?;
        LosslessSource::from_media_source(Box::new(f), &hint, known_lossless)
    }
}

// ---------------------------------------------------------------------------------------------
// WASAPI exclusive output
// ---------------------------------------------------------------------------------------------

struct ExclusiveSink {
    device_id: String,
    client: IAudioClient,
    render: IAudioRenderClient,
    clock: (IAudioClock, u64),
    /// Set by the device alone, once for every buffer it wants. `None`: timer-driven.
    evt: Option<EventHandleGuard>,
    /// Set by the player for a pause, a seek or a stop.
    wake: EventHandleGuard,
    buf_frames: u32,
    fmt: OutFormat,
    out_sr: u32,
    out_ch: usize,
    block_align: usize,
    _viz_lease: audio_viz::SyntheticModeLease,
    _exclusive_guard: super::ExclusiveClientGuard,
}

impl ExclusiveSink {
    /// Seconds of audio the device has played since the last `Reset`.
    unsafe fn played_sec(&self) -> f64 {
        let mut pos = 0u64;
        if self.clock.0.GetPosition(&mut pos, None).is_err() {
            return 0.0;
        }
        pos as f64 / self.clock.1 as f64
    }

    /// Waits for the device or the player and returns how many frames the device takes now.
    ///
    /// An event-driven exclusive stream has two buffers and is to be given a whole one for each
    /// event. Its padding does not say whether it wants one: some drivers report 0 at that
    /// moment, others (USB Audio Class 2, HDMI) a full buffer, the one that is playing.
    unsafe fn wait_for_room(&self, timeout_ms: u32) -> windows::core::Result<u32> {
        let Some(ref evt) = self.evt else {
            let _ = WaitForSingleObject(self.wake.handle, 8);
            let padding = self.client.GetCurrentPadding()?;
            return Ok(self.buf_frames.saturating_sub(padding));
        };
        let woken_by =
            WaitForMultipleObjects(&[evt.handle, self.wake.handle], false, timeout_ms);
        if woken_by == WAIT_OBJECT_0 {
            return Ok(self.buf_frames);
        }
        // Only to hear of a device that is gone.
        self.client.GetCurrentPadding().map(|_| 0)
    }
}

fn hr_eq(e: &windows::core::Error, hr: HRESULT) -> bool {
    e.code() == hr
}

/// Localized explanation for common WASAPI exclusive HRESULTs.
pub(super) fn audio_hresult_text(hr: HRESULT) -> Option<String> {
    if hr == AUDCLNT_E_DEVICE_IN_USE {
        Some(msg_device_busy())
    } else if hr == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED {
        Some(msg_exclusive_not_allowed())
    } else if hr == AUDCLNT_E_DEVICE_INVALIDATED {
        Some(msg_device_lost())
    } else if hr == AUDCLNT_E_UNSUPPORTED_FORMAT || hr == E_INVALIDARG_HR {
        Some(l10n(
            "输出设备不支持此音频格式或采样率",
            [
                "輸出裝置不支援此音訊格式或取樣率",
                "The output device does not support this audio format or sample rate",
                "出力デバイスはこの音声形式またはサンプルレートに対応していません",
                "출력 장치가 이 오디오 형식 또는 샘플레이트를 지원하지 않습니다",
            ],
        ))
    } else if hr == AUDCLNT_E_SERVICE_NOT_RUNNING {
        Some(l10n(
            "Windows 音频服务未运行",
            [
                "Windows 音訊服務未執行",
                "The Windows audio service is not running",
                "Windows オーディオ サービスが実行されていません",
                "Windows 오디오 서비스가 실행되고 있지 않습니다",
            ],
        ))
    } else if hr == HRESULT(0x8007_0005_u32 as i32) {
        Some(l10n(
            "没有权限访问音频输出设备",
            [
                "沒有權限存取音訊輸出裝置",
                "No permission to access the audio output device",
                "オーディオ出力デバイスへのアクセス権がありません",
                "오디오 출력 장치에 액세스할 권한이 없습니다",
            ],
        ))
    } else {
        None
    }
}

/// A readable message for an HRESULT, never a bare `0x00000000`.
pub(super) fn describe_hresult(hr: HRESULT, fallback_zh: &str, fallback_other: [&str; 4]) -> String {
    let fallback = l10n(fallback_zh, fallback_other);
    if let Some(text) = audio_hresult_text(hr) {
        return text;
    }
    let code = hr.0 as u32;
    if code == 0 {
        fallback
    } else {
        format!("{fallback}（错误码 0x{code:08X}）")
    }
}

fn clean_win_error(e: &windows::core::Error) -> String {
    let text = e.to_string();
    let cleaned = text
        .replace("(0x00000000)", "")
        .trim()
        .trim_end_matches(':')
        .trim()
        .to_string();
    if cleaned.is_empty() || cleaned.eq_ignore_ascii_case("The operation completed successfully.") {
        String::new()
    } else {
        cleaned
    }
}

fn describe_init_error(e: &windows::core::Error) -> BpError {
    if hr_eq(e, AUDCLNT_E_DEVICE_IN_USE) {
        BpError::DeviceBusy
    } else if hr_eq(e, AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED) {
        BpError::ExclusiveNotAllowed
    } else if hr_eq(e, AUDCLNT_E_DEVICE_INVALIDATED) {
        BpError::DeviceLost(String::new())
    } else {
        let fallback = l10n(
            "独占模式初始化失败",
            [
                "獨佔模式初始化失敗",
                "Exclusive-mode initialization failed",
                "排他モードの初期化に失敗しました",
                "단독 모드 초기화에 실패했습니다",
            ],
        );
        if let Some(text) = audio_hresult_text(e.code()) {
            BpError::Other(text)
        } else {
            let detail = clean_win_error(e);
            let code = e.code().0 as u32;
            BpError::Other(if detail.is_empty() {
                if code == 0 {
                    fallback
                } else {
                    format!("{fallback}（错误码 0x{code:08X}）")
                }
            } else if code == 0 {
                format!("{fallback}：{detail}")
            } else {
                format!("{fallback}：{detail}（错误码 0x{code:08X}）")
            })
        }
    }
}


enum InitOutcome {
    Ready(IAudioClient, Option<EventHandleGuard>),
    /// The device refuses this exact format in exclusive mode.
    Unsupported,
    /// Another stream (often the previous track's worker that is still shutting down) holds it.
    Busy,
    Failed(BpError),
}

fn classify_init_error(e: &windows::core::Error) -> InitOutcome {
    if hr_eq(e, AUDCLNT_E_UNSUPPORTED_FORMAT)
        || hr_eq(e, E_INVALIDARG_HR)
        || hr_eq(e, AUDCLNT_E_ENDPOINT_CREATE_FAILED)
        || hr_eq(e, AUDCLNT_E_INVALID_DEVICE_PERIOD_HR)
    {
        InitOutcome::Unsupported
    } else if hr_eq(e, AUDCLNT_E_DEVICE_IN_USE) {
        InitOutcome::Busy
    } else {
        InitOutcome::Failed(describe_init_error(e))
    }
}

/// Exact integer half-divisor rounding from aligned frame count to 100-ns period.
#[inline]
fn aligned_period_hns(frames: u32, sr: u32) -> i64 {
    let rate = u64::from(sr.max(1));
    ((10_000_000u64 * u64::from(frames) + rate / 2) / rate) as i64
}

/// Duplicates every mono sample `[s]` into stereo dual-mono `[s, s]` in place so 1-channel
/// lossless tracks play bit-exact on stereo-only USB/HDMI DACs.
fn expand_mono_to_dual_mono(samples: &mut Vec<i32>) {
    let n = samples.len();
    if n == 0 {
        return;
    }
    samples.resize(n * 2, 0);
    for i in (0..n).rev() {
        let s = samples[i];
        samples[i * 2] = s;
        samples[i * 2 + 1] = s;
    }
}

/// Initializes `dev` in exclusive mode for `wfx`:
/// 1. Queries `IsFormatSupported` once; if `S_OK`, tries event-driven (`EVENTCALLBACK | NOPERSIST`)
///    across `[default, 20ms, min]` with alignment retries, then timer-driven (`NOPERSIST`).
/// 2. If `IsFormatSupported` rejects the format, performs at most ONE quick `Initialize` attempt at
///    the default device period (handling drivers with `IsFormatSupported` quirks without a 13-call
///    probe storm per unsupported format).
/// 3. Never mixes the WASAPI device event handle with the player's wake event; callers create and
///    register their own dedicated `wake` event handle.
unsafe fn init_exclusive_client(
    dev: &IMMDevice,
    wfx: &WAVEFORMATEXTENSIBLE,
    sr: u32,
) -> InitOutcome {
    let wfx_ptr = wfx as *const WAVEFORMATEXTENSIBLE as *const WAVEFORMATEX;
    let probe_client: IAudioClient = match dev.Activate(CLSCTX_ALL, None) {
        Ok(c) => c,
        Err(e) => return InitOutcome::Failed(format!("激活输出设备失败: {e}").into()),
    };
    let hr = probe_client.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, wfx_ptr, None);
    if hr == AUDCLNT_E_DEVICE_IN_USE {
        return InitOutcome::Busy;
    }
    if hr == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED {
        return InitOutcome::Failed(BpError::ExclusiveNotAllowed);
    }
    if hr == AUDCLNT_E_DEVICE_INVALIDATED {
        return InitOutcome::Failed(BpError::DeviceLost(String::new()));
    }
    let mut default_period = 0i64;
    let mut min_period = 0i64;
    let _ = probe_client.GetDevicePeriod(Some(&mut default_period), Some(&mut min_period));
    drop(probe_client);

    // Prefer a 20 ms hardware buffer (`200_000 hns`, matching AMExclusive) ahead of the driver's
    // 10 ms `default_period` so USB Audio 2.0 endpoints have double jitter headroom against pops.
    let mut full_periods = Vec::with_capacity(3);
    let preferred_period = 200_000i64.max(default_period).max(min_period);
    for p in [preferred_period, default_period.max(min_period), min_period] {
        if p > 0 && !full_periods.contains(&p) {
            full_periods.push(p);
        }
    }
    if full_periods.is_empty() {
        full_periods.push(200_000);
    }
    let driver_accepted = hr == HRESULT(0);
    let periods: &[i64] = if driver_accepted {
        &full_periods
    } else {
        &full_periods[..1]
    };

    let mut last_err: Option<InitOutcome> = None;
    for &base_period in periods {
        let mut period = base_period;
        for attempt in 0..=MAX_ALIGNMENT_RETRIES {
            let client: IAudioClient = match dev.Activate(CLSCTX_ALL, None) {
                Ok(c) => c,
                Err(e) => return InitOutcome::Failed(format!("激活输出设备失败: {e}").into()),
            };
            match client.Initialize(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_NOPERSIST,
                period,
                period,
                wfx_ptr,
                None,
            ) {
                Ok(()) => {
                    if let Ok(handle) = CreateEventW(None, false, false, PCWSTR::null()) {
                        let evt = EventHandleGuard { handle };
                        if client.SetEventHandle(evt.handle).is_ok() {
                            return InitOutcome::Ready(client, Some(evt));
                        }
                    }
                    break;
                }
                Err(e) if hr_eq(&e, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED) => {
                    let frames = client.GetBufferSize().unwrap_or(0);
                    drop(client);
                    if frames == 0 || attempt >= MAX_ALIGNMENT_RETRIES {
                        last_err = Some(InitOutcome::Unsupported);
                        break;
                    }
                    period = aligned_period_hns(frames, sr);
                }
                Err(e) if hr_eq(&e, AUDCLNT_E_DEVICE_IN_USE) => return InitOutcome::Busy,
                Err(e) if hr_eq(&e, AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED) => {
                    return InitOutcome::Failed(BpError::ExclusiveNotAllowed);
                }
                Err(e) => {
                    last_err = Some(classify_init_error(&e));
                    break;
                }
            }
        }
    }

    if !driver_accepted {
        return last_err.unwrap_or(InitOutcome::Unsupported);
    }

    // Timer-driven exclusive fallback (`hnsPeriodicity = 0`).
    let timer_client: IAudioClient = match dev.Activate(CLSCTX_ALL, None) {
        Ok(c) => c,
        Err(e) => return InitOutcome::Failed(format!("激活输出设备失败: {e}").into()),
    };
    match timer_client.Initialize(
        AUDCLNT_SHAREMODE_EXCLUSIVE,
        AUDCLNT_STREAMFLAGS_NOPERSIST,
        400_000,
        0,
        wfx_ptr,
        None,
    ) {
        Ok(()) => InitOutcome::Ready(timer_client, None),
        Err(e) if hr_eq(&e, AUDCLNT_E_DEVICE_IN_USE) => InitOutcome::Busy,
        Err(e) if hr_eq(&e, AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED) => {
            InitOutcome::Failed(BpError::ExclusiveNotAllowed)
        }
        Err(e) => last_err.unwrap_or_else(|| classify_init_error(&e)),
    }
}

/// Opens a stereo WASAPI exclusive client for the general decoded playback path in `native_player.rs`.
/// Tries native `src_sr` first, then falls back through `select_output_sample_rates`, and returns
/// `(device_id, client, buf_frames, render, clock, evt_opt, fmt, out_sr, viz_lease)`.
pub(super) unsafe fn open_stereo_exclusive_client(
    enumerator: &IMMDeviceEnumerator,
    chosen_device_id: Option<&str>,
    src_sr: u32,
    gen: u64,
) -> Result<
    (
        String,
        IAudioClient,
        u32,
        IAudioRenderClient,
        Option<(IAudioClock, u64)>,
        Option<EventHandleGuard>,
        OutFormat,
        u32,
        audio_viz::SyntheticModeLease,
    ),
    BpError,
> {
    crate::am_exclusive::wait_until_released(Duration::from_millis(1200));
    let dev = pick_output_endpoint(enumerator, chosen_device_id)?;
    let device_id = read_immdevice_id(&dev);
    let viz_lease = audio_viz::acquire_synthetic_mode_lease_synced(Duration::from_millis(250));
    let hint_sr = dev
        .Activate::<IAudioClient>(CLSCTX_ALL, None)
        .ok()
        .and_then(|c| c.GetMixFormat().ok())
        .map(|ptr| {
            let sr = std::ptr::read_unaligned(ptr).nSamplesPerSec;
            CoTaskMemFree(Some(ptr as *const _));
            sr
        })
        .unwrap_or(48_000);
    let rates = select_output_sample_rates(src_sr, hint_sr);
    let fmts = [
        OutFormat { container_bytes: 4, valid_bits: 32, is_float: true },
        OutFormat { container_bytes: 4, valid_bits: 24, is_float: false },
        OutFormat { container_bytes: 4, valid_bits: 32, is_float: false },
        OutFormat { container_bytes: 3, valid_bits: 24, is_float: false },
        OutFormat { container_bytes: 2, valid_bits: 16, is_float: false },
    ];
    let started = Instant::now();
    let (client, evt, fmt, out_sr) = loop {
        let mut busy = false;
        let mut chosen = None;
        'probe: for &rate in &rates {
            for &fmt in &fmts {
                let decls: &[u8] = if takes_plain_header(fmt) {
                    &[0, 1, 2]
                } else {
                    &[0, 1]
                };
                for &decl in decls {
                    let wfx = make_wave_format_ex(rate, 2, fmt, decl);
                    match init_exclusive_client(&dev, &wfx, rate) {
                        InitOutcome::Ready(c, ev) => {
                            chosen = Some((c, ev, fmt, rate));
                            break 'probe;
                        }
                        InitOutcome::Busy => {
                            busy = true;
                            break 'probe;
                        }
                        InitOutcome::Failed(BpError::ExclusiveNotAllowed) => {
                            return Err(BpError::ExclusiveNotAllowed);
                        }
                        InitOutcome::Failed(BpError::DeviceLost(d)) => {
                            return Err(BpError::DeviceLost(d));
                        }
                        InitOutcome::Unsupported | InitOutcome::Failed(_) => {}
                    }
                }
            }
        }
        if let Some(c) = chosen {
            break c;
        }
        if !busy {
            return Err(BpError::FormatUnsupported {
                sr: src_sr,
                bits: 32,
                ch: 2,
            });
        }
        if started.elapsed() >= DEVICE_BUSY_RETRY || PLAY_SESSION_GEN.load(Ordering::Acquire) != gen {
            return Err(BpError::DeviceBusy);
        }
        thread::sleep(Duration::from_millis(50));
    };
    let buf_frames = client
        .GetBufferSize()
        .map_err(|e| format!("GetBufferSize: {e}"))?;
    let render: IAudioRenderClient = client
        .GetService()
        .map_err(|e| format!("IAudioRenderClient: {e}"))?;
    let clock = client.GetService::<IAudioClock>().ok().and_then(|clk| {
        clk.GetFrequency()
            .ok()
            .filter(|&f| f > 0)
            .map(|freq| (clk, freq))
    });
    Ok((device_id, client, buf_frames, render, clock, evt, fmt, out_sr, viz_lease))
}

/// How long to wait for the previous track's worker to release the device.
const DEVICE_BUSY_RETRY: Duration = Duration::from_millis(2500);

unsafe fn open_exclusive_sink(
    enumerator: &IMMDeviceEnumerator,
    chosen_device_id: Option<&str>,
    src: &SrcInfo,
    gen: u64,
) -> Result<ExclusiveSink, BpError> {
    crate::am_exclusive::wait_until_released(Duration::from_millis(1200));
    let dev = pick_output_endpoint(enumerator, chosen_device_id)?;
    let device_id = read_immdevice_id(&dev);
    // Synchronously wait for audio_viz loopback capture to close BEFORE opening exclusive mode so
    // it never triggers spurious `AUDCLNT_E_DEVICE_IN_USE` on strict USB/HDMI/Bluetooth drivers.
    let viz_lease = audio_viz::acquire_synthetic_mode_lease_synced(Duration::from_millis(250));
    let hint_sr = dev
        .Activate::<IAudioClient>(CLSCTX_ALL, None)
        .ok()
        .and_then(|c| c.GetMixFormat().ok())
        .map(|ptr| {
            let sr = std::ptr::read_unaligned(ptr).nSamplesPerSec;
            CoTaskMemFree(Some(ptr as *const _));
            sr
        })
        .unwrap_or(48_000);
    let rates = select_output_sample_rates(src.sr, hint_sr);
    let candidates = format_candidates(src.bits);
    // Stereo-only DACs reject 1-channel exclusive streams; duplicating mono to L/R at the native
    // sample rate stays bit-exact without resampling.
    let ch_candidates: &[usize] = if src.ch == 1 { &[1, 2] } else { &[src.ch] };

    let mut chosen: Option<(IAudioClient, Option<EventHandleGuard>, OutFormat, u32, usize)> = None;
    let started = Instant::now();
    'attempt: loop {
        let mut busy = false;
        'probe: for &rate in &rates {
            for &out_ch in ch_candidates {
                for &fmt in &candidates {
                    let decls: &[u8] = if out_ch <= 2 && takes_plain_header(fmt) {
                        &[0, 1, 2]
                    } else {
                        &[0, 1]
                    };
                    for &decl in decls {
                        let wfx = make_wave_format_ex(rate, out_ch, fmt, decl);
                        match init_exclusive_client(&dev, &wfx, rate) {
                            InitOutcome::Ready(client, evt) => {
                                chosen = Some((client, evt, fmt, rate, out_ch));
                                break 'attempt;
                            }
                            InitOutcome::Unsupported => {}
                            InitOutcome::Busy => {
                                busy = true;
                                break 'probe;
                            }
                            InitOutcome::Failed(msg) => return Err(msg),
                        }
                    }
                }
            }
        }
        if !busy {
            break;
        }
        if started.elapsed() >= DEVICE_BUSY_RETRY || PLAY_SESSION_GEN.load(Ordering::Acquire) != gen
        {
            return Err(BpError::DeviceBusy);
        }
        thread::sleep(Duration::from_millis(50));
    }
    let Some((client, evt, fmt, out_sr, out_ch)) = chosen else {
        return Err(BpError::FormatUnsupported {
            sr: src.sr,
            bits: src.bits,
            ch: src.ch,
        });
    };
    // Apart from the device's own event: a wake-up by the player is no request for audio.
    let handle = CreateEventW(None, false, false, PCWSTR::null())
        .map_err(|e| format!("创建音频事件失败: {e}"))?;
    let wake = EventHandleGuard { handle };
    let _ = register_player_wake_event_for_gen(gen, wake.handle.0 as usize);
    let buf_frames = client
        .GetBufferSize()
        .map_err(|e| format!("GetBufferSize: {e}"))?;
    let render: IAudioRenderClient = client
        .GetService()
        .map_err(|e| format!("IAudioRenderClient: {e}"))?;
    let clk: IAudioClock = client
        .GetService()
        .map_err(|e| format!("IAudioClock: {e}"))?;
    let freq = clk
        .GetFrequency()
        .ok()
        .filter(|&f| f > 0)
        .ok_or_else(|| "IAudioClock 频率无效".to_string())?;
    crate::logger::info(
        "bitperfect",
        &format!(
            "opened exclusive sink: {} {} Hz / {}-in-{} bit {} / {} ch / buf={} frames (event={})",
            src.codec,
            out_sr,
            fmt.valid_bits,
            fmt.container_bytes * 8,
            if fmt.is_float { "float" } else { "pcm" },
            out_ch,
            buf_frames,
            evt.is_some(),
        ),
    );
    Ok(ExclusiveSink {
        device_id,
        client,
        render,
        clock: (clk, freq),
        evt,
        wake,
        buf_frames,
        fmt,
        out_sr,
        out_ch,
        block_align: out_ch * fmt.container_bytes,
        _viz_lease: viz_lease,
        _exclusive_guard: super::ExclusiveClientGuard::acquire(),
    })
}

pub(super) fn msg_device_busy() -> String {
    l10n(
        "输出设备已被其他程序独占",
        [
            "輸出裝置已被其他程式獨佔",
            "The output device is in exclusive use by another application",
            "出力デバイスは他のアプリケーションが排他使用中です",
            "다른 애플리케이션이 출력 장치를 단독 사용 중입니다",
        ],
    )
}

pub(super) fn msg_exclusive_not_allowed() -> String {
    l10n(
        "系统未允许独占此设备。请在“声音设置 → 设备属性 → 其他设备属性 → 高级”中启用“允许应用程序独占控制该设备”",
        [
            "系統未允許獨佔此裝置。請在「音效設定 → 裝置內容 → 其他裝置內容 → 進階」中啟用「允許應用程式取得此裝置的獨佔控制權」",
            "Exclusive mode is not allowed for this device. Enable \"Allow applications to take exclusive control of this device\" under Sound settings → Device properties → Additional device properties → Advanced",
            "このデバイスの排他モードは許可されていません。「サウンド設定 → デバイスのプロパティ → 追加のデバイスのプロパティ → 詳細」で「アプリケーションによりこのデバイスを排他的に制御できるようにする」を有効にしてください",
            "이 장치의 단독 모드가 허용되지 않았습니다. \"소리 설정 → 장치 속성 → 추가 장치 속성 → 고급\"에서 \"응용 프로그램이 이 장치를 단독으로 제어할 수 있음\"을 사용하십시오",
        ],
    )
}

pub(super) fn msg_device_lost() -> String {
    l10n(
        "输出设备已断开或配置已更改",
        [
            "輸出裝置已中斷或設定已變更",
            "The output device was disconnected or reconfigured",
            "出力デバイスが切断されたか、設定が変更されました",
            "출력 장치가 분리되었거나 설정이 변경되었습니다",
        ],
    )
}

fn msg_format_unsupported(sr: u32, bits: u32, ch: usize) -> String {
    let fmt = format!("{} / {bits}-bit / {ch} ch", format_rate(sr));
    l10n(
        "无法以 {} 独占播放：输出设备不支持此采样率、位深或声道数",
        [
            "無法以 {} 獨佔播放：輸出裝置不支援此取樣率、位元深度或聲道數",
            "Cannot play {} in exclusive mode: the output device does not support this sample rate, bit depth, or channel count",
            "{} を排他再生できません：出力デバイスはこのサンプルレート、ビット深度、またはチャンネル数に対応していません",
            "{} 단독 재생을 할 수 없습니다: 출력 장치가 이 샘플레이트, 비트 깊이 또는 채널 수를 지원하지 않습니다",
        ],
    )
    .replace("{}", &fmt)
}
pub(super) fn format_rate(sr: u32) -> String {
    if sr % 1000 == 0 {
        format!("{} kHz", sr / 1000)
    } else {
        format!("{:.1} kHz", sr as f64 / 1000.0)
    }
}

/// Integrity counters for what was handed to the device.
#[derive(Default, Clone)]
struct OutputCheck {
    /// Samples written to the device.
    samples: u64,
    /// Samples whose packed bytes do not unpack to the intended value.
    mismatches: u64,
    /// Samples scaled by a volume below 100 % (not bit-perfect by request).
    scaled: u64,
    /// Samples carrying data below the bit depth the file declares (written unchanged).
    beyond_declared_bits: u64,
    /// Times the decoder was late and digital silence covered the gap.
    underruns: u64,
}

/// Format of the track being played (the decoder itself lives on its own thread).
#[derive(Clone)]
struct SrcInfo {
    sr: u32,
    ch: usize,
    bits: u32,
    dur_sec: f64,
    codec: &'static str,
}

/// Applies `gain` to a left-justified sample and rounds to the device's valid bits.
fn scale_sample(s: i32, gain: f64, valid_bits: u16) -> i32 {
    let step = (1u64 << (32 - u32::from(valid_bits).min(32))) as f64;
    let q = ((s as f64 * gain) / step).round() * step;
    q.clamp(i32::MIN as f64, i32::MAX as f64 - (step - 1.0)) as i32
}

/// Gain for the app volume, using the shared path's curve; `None` at 100 % (bit-perfect).
fn gain_for_volume(vol: f64) -> Option<f64> {
    if !vol.is_finite() || vol >= 0.9999 {
        None
    } else {
        Some(vol.clamp(0.0, 1.0).powf(1.35))
    }
}

// ---------------------------------------------------------------------------------------------
// Decoder thread
// ---------------------------------------------------------------------------------------------

/// Contiguous FIFO of decoded samples. The decoder appends whole packets and
/// the render thread consumes device-sized chunks; a plain contiguous buffer
/// avoids the per-element bookkeeping of `VecDeque` on the audio hot path.
#[derive(Default)]
struct SampleQueue {
    buf: Vec<i32>,
    head: usize,
}

impl SampleQueue {
    fn clear(&mut self) {
        self.buf.clear();
        self.head = 0;
    }

    #[inline]
    fn len(&self) -> usize {
        self.buf.len().saturating_sub(self.head)
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[allow(dead_code)]
    #[inline]
    fn as_slice(&self) -> &[i32] {
        &self.buf[self.head..]
    }

    #[allow(dead_code)]
    fn iter(&self) -> std::slice::Iter<'_, i32> {
        self.as_slice().iter()
    }

    fn ensure_capacity(&mut self, total: usize) {
        if self.head > 0 {
            self.buf.drain(..self.head);
            self.head = 0;
        }
        if self.buf.capacity() < total {
            self.buf.reserve(total - self.buf.len());
        }
    }

    fn extend_from_slice(&mut self, src: &[i32]) {
        if src.is_empty() {
            return;
        }
        if self.head > 0 && self.buf.len() + src.len() > self.buf.capacity() {
            self.buf.drain(..self.head);
            self.head = 0;
        }
        self.buf.extend_from_slice(src);
    }

    fn drain_into(&mut self, dst: &mut Vec<i32>, n: usize) -> usize {
        let n = n.min(self.len());
        if n == 0 {
            return 0;
        }
        let end = self.head + n;
        dst.extend_from_slice(&self.buf[self.head..end]);
        self.head = end;
        if self.head == self.buf.len() {
            self.buf.clear();
            self.head = 0;
        } else if self.head >= 65_536 && self.head * 2 >= self.buf.len() {
            self.buf.drain(..self.head);
            self.head = 0;
        }
        n
    }
}

#[derive(Default)]
struct DecState {
    /// Decoded, interleaved, left-justified samples ready for the device.
    queue: SampleQueue,
    eof: bool,
    error: Option<String>,
    /// Bumped by every seek request; chunks decoded for an older epoch are dropped.
    epoch: u64,
    /// `(epoch, target_sec, fallback_sec)` waiting for the decoder thread.
    seek_req: Option<(u64, f64, f64)>,
    seek_done: Option<(u64, Result<f64, String>)>,
    /// Packets skipped as undecodable so far.
    skipped_packets: u64,
    /// The file's own checksum result once the end was reached in one pass.
    checksum: Option<bool>,
    quit: bool,
    /// The decoder refills once the queue drops below this, in batches rather than one packet
    /// per device period; the render thread wakes it only then.
    refill_below: usize,
}

type DecShared = Arc<(Mutex<DecState>, Condvar)>;

fn lock_dec(dec: &DecShared) -> std::sync::MutexGuard<'_, DecState> {
    dec.0.lock().unwrap_or_else(|e| e.into_inner())
}

fn wait_dec<'a>(
    dec: &'a DecShared,
    g: std::sync::MutexGuard<'a, DecState>,
) -> std::sync::MutexGuard<'a, DecState> {
    dec.1
        .wait_timeout(g, Duration::from_millis(100))
        .map(|r| r.0)
        .unwrap_or_else(|e| e.into_inner().0)
}

/// Seeks `src`; on failure reopens the source once and retries, then falls back to
/// `fallback_sec` (where playback was) instead of ending the track.
fn seek_with_recovery(
    src: &mut LosslessSource,
    url: &str,
    stream: &ResolvedAudioStream,
    target_sec: f64,
    fallback_sec: f64,
) -> Result<f64, String> {
    let growing_io_epoch = crate::am_native::store_playback::current_growing_io_epoch();
    let is_http = url.trim_start().len() >= 4
        && url.trim_start().as_bytes()[..4].eq_ignore_ascii_case(b"http");
    if !is_http {
        let path = std::path::Path::new(url);
        if crate::am_native::store_playback::is_growing_path(path) {
            let mut interrupted = || {
                crate::am_native::store_playback::current_growing_io_epoch() != growing_io_epoch
            };
            match crate::am_native::store_playback::wait_for_growing_media_time(
                path,
                target_sec,
                std::time::Duration::from_secs(30),
                &mut interrupted,
            ) {
                Ok(crate::am_native::store_playback::GrowingWaitOutcome::Ready) => {}
                Ok(crate::am_native::store_playback::GrowingWaitOutcome::Aborted) => {
                    return Err("无损定位已取消".to_string())
                }
                Ok(crate::am_native::store_playback::GrowingWaitOutcome::TimedOut) => {
                    return Ok(fallback_sec.max(0.0))
                }
                Err(error) => return Err(error),
            }
        }
    }
    let interrupted = || {
        crate::am_native::store_playback::current_growing_io_epoch() != growing_io_epoch
    };
    let first_err = match src.seek_to(target_sec) {
        Ok(pos) => return Ok(pos),
        Err(e) => e,
    };
    if interrupted() {
        return Err("无损定位已取消".to_string());
    }
    crate::logger::warn(
        "bitperfect",
        &format!("{first_err}; reopening the source once"),
    );
    if let Ok(Some(mut fresh)) = try_open_lossless_source(url, stream) {
        if interrupted() {
            return Err("无损定位已取消".to_string());
        }
        if (fresh.sr, fresh.ch, fresh.bits) == (src.sr, src.ch, src.bits) {
            if let Ok(pos) = fresh
                .seek_to(target_sec)
                .or_else(|_| fresh.seek_to(fallback_sec))
            {
                fresh.skipped_packets = src.skipped_packets;
                *src = fresh;
                return Ok(pos);
            }
        }
    }
    if interrupted() {
        return Err("无损定位已取消".to_string());
    }
    src.seek_to(fallback_sec).map_err(|_| first_err)
}

fn run_decoder(
    mut src: LosslessSource,
    url: String,
    stream: ResolvedAudioStream,
    dec: DecShared,
    ahead_samples: usize,
) {
    let mut chunk = Vec::new();
    let mut g = lock_dec(&dec);
    g.queue.ensure_capacity(ahead_samples.saturating_add(16_384));
    g.refill_below = ahead_samples / 4 * 3;
    let mut filling = true;
    loop {
        if g.quit {
            return;
        }
        if let Some((epoch, target, fallback)) = g.seek_req.take() {
            drop(g);
            let res = seek_with_recovery(&mut src, &url, &stream, target, fallback);
            g = lock_dec(&dec);
            if g.epoch == epoch {
                g.queue.clear();
                g.eof = false;
                // A failed seek stops the track the same way a decode failure does.
                g.error = res.as_ref().err().cloned();
                g.checksum = None;
                g.seek_done = Some((epoch, res));
            }
            dec.1.notify_all();
            continue;
        }
        if g.queue.len() >= ahead_samples {
            filling = false;
        } else if g.queue.len() < g.refill_below {
            filling = true;
        }
        if g.eof || g.error.is_some() || !filling {
            g = wait_dec(&dec, g);
            continue;
        }
        let epoch = g.epoch;
        drop(g);
        let res = src.next_chunk(&mut chunk);
        g = lock_dec(&dec);
        g.skipped_packets = src.skipped_packets;
        if g.epoch != epoch || g.seek_req.is_some() {
            continue;
        }
        match res {
            Ok(DecodedChunk::Data) => g.queue.extend_from_slice(&chunk),
            Ok(DecodedChunk::EndOfStream) => {
                g.eof = true;
                g.checksum = src.finish_checksum();
            }
            Err(e) => g.error = Some(e),
        }
        dec.1.notify_all();
    }
}

/// Stops the decoder thread when the render loop ends (it exits at its next check; a read that
/// is still waiting on the network finishes on its own).
struct DecoderQuit(DecShared);
impl Drop for DecoderQuit {
    fn drop(&mut self) {
        lock_dec(&self.0).quit = true;
        self.0 .1.notify_all();
        // Wake a decoder blocked reading a still-downloading cache file so a
        // pause/stop/track change does not leave it waiting for the 30 s cap.
        crate::am_native::store_playback::bump_growing_io_epoch();
    }
}

fn is_session_over(stop: &AtomicBool, gen: u64) -> bool {
    stop.load(Ordering::Acquire) || PLAY_SESSION_GEN.load(Ordering::Acquire) != gen
}

/// Asks the decoder thread to seek without waiting for it; returns the request's epoch.
/// Until the result arrives the queue stays empty (a failed seek is reported as a decoder error).
fn begin_seek(dec: &DecShared, target_sec: f64, fallback_sec: f64) -> u64 {
    crate::am_native::store_playback::bump_growing_io_epoch();
    let mut g = lock_dec(dec);
    g.epoch += 1;
    let epoch = g.epoch;
    g.seek_req = Some((epoch, target_sec, fallback_sec));
    g.seek_done = None;
    g.queue.clear();
    g.eof = false;
    g.error = None;
    dec.1.notify_all();
    epoch
}

/// The exact position the seek with `epoch` landed on, once the decoder has done it.
fn take_seek_result(dec: &DecShared, epoch: u64) -> Option<Result<f64, String>> {
    let mut g = lock_dec(dec);
    match g.seek_done.take() {
        Some((e, res)) if e == epoch => Some(res),
        other => {
            g.seek_done = other;
            None
        }
    }
}

/// A pause or seek request is waiting for the render loop.
fn transport_request_pending() -> bool {
    PENDING_SEEK_ARMED.load(Ordering::Acquire) || NATIVE_PAUSED.load(Ordering::Acquire)
}

/// Waits until `min_samples` are decoded, the track ended or decoding failed. Returns `false`
/// as soon as `interrupted` says so (the caller passes the end of the session and pending
/// pause/seek requests),
/// so a stalled network read
/// never holds up the transport controls.
fn wait_for_audio(dec: &DecShared, min_samples: usize, interrupted: impl Fn() -> bool) -> bool {
    let mut g = lock_dec(dec);
    loop {
        if g.queue.len() >= min_samples || g.eof || g.error.is_some() {
            return true;
        }
        if interrupted() {
            return false;
        }
        g = wait_dec(dec, g);
    }
}

// ---------------------------------------------------------------------------------------------
// Writing to the device
// ---------------------------------------------------------------------------------------------

enum WriteError {
    /// The device has no free buffer yet; nothing was taken from the decoder.
    NotReady,
    /// The device stopped working (unplugged, invalidated): reopen it.
    Device(String),
    /// Decoding failed and nothing is left to play.
    Decoder(String),
}

struct Fed {
    /// Frames taken from the track.
    real: u32,
    /// Frames of silence written because the decoder was late.
    gap: u32,
    /// The decoder reached the end and every decoded frame has now been handed over.
    drained: bool,
}

struct CompatResampler {
    src_sr: u32,
    out_sr: u32,
    ch: usize,
    sinc: Option<PolyphaseSincResampler>,
    stereo_q: VecDeque<[f32; 2]>,
    mc_q: Vec<VecDeque<f32>>,
    mc_phase: f64,
}

impl CompatResampler {
    fn new(src_sr: u32, out_sr: u32, ch: usize) -> Self {
        let sinc = (ch == 2).then(|| PolyphaseSincResampler::new(src_sr, out_sr));
        let mc_q = if ch == 2 {
            Vec::new()
        } else {
            (0..ch).map(|_| VecDeque::new()).collect()
        };
        Self {
            src_sr,
            out_sr,
            ch,
            sinc,
            stereo_q: VecDeque::new(),
            mc_q,
            mc_phase: 0.0,
        }
    }

    fn reset(&mut self) {
        if let Some(ref mut s) = self.sinc {
            s.reset();
        }
        self.stereo_q.clear();
        for q in &mut self.mc_q {
            q.clear();
        }
        self.mc_phase = 0.0;
    }

    /// Pulls up to `out_frames` resampled frames from `dec` into `dst` (interleaved left-justified `i32`).
    fn render(
        &mut self,
        dec: &DecShared,
        out_frames: usize,
        dst: &mut Vec<i32>,
    ) -> Result<(u32, bool), WriteError> {
        const FULL_SCALE: f32 = 2_147_483_648.0;
        let ch = self.ch;
        let want_src = ((out_frames as f64 * self.src_sr as f64 / self.out_sr.max(1) as f64).ceil()
            as usize)
            + 64;
        let queued_frames = if self.ch == 2 {
            self.stereo_q.len()
        } else {
            self.mc_q.first().map_or(0, VecDeque::len)
        };
        let dec_eof;
        if queued_frames < want_src {
            let need_samples = (want_src - queued_frames) * ch;
            let mut raw = Vec::new();
            let mut g = lock_dec(dec);
            if g.queue.is_empty() {
                if let Some(e) = g.error.clone() {
                    return Err(WriteError::Decoder(e));
                }
            }
            g.queue.drain_into(&mut raw, need_samples);
            dec_eof = g.eof && g.queue.is_empty();
            if g.queue.len() < g.refill_below {
                dec.1.notify_all();
            }
            drop(g);
            if self.ch == 2 {
                for f in raw.chunks_exact(2) {
                    self.stereo_q
                        .push_back([f[0] as f32 / FULL_SCALE, f[1] as f32 / FULL_SCALE]);
                }
            } else {
                for f in raw.chunks_exact(ch) {
                    for c in 0..ch {
                        self.mc_q[c].push_back(f[c] as f32 / FULL_SCALE);
                    }
                }
            }
        } else {
            let g = lock_dec(dec);
            dec_eof = g.eof && g.queue.is_empty();
        }

        dst.clear();
        let mut real = 0u32;
        if let Some(ref mut sinc) = self.sinc {
            let mut consumed = 0.0f64;
            for _ in 0..out_frames {
                if self.stereo_q.is_empty() {
                    break;
                }
                let lr = sinc.next_output(&mut self.stereo_q, &mut consumed);
                dst.push((lr[0].clamp(-1.0, 1.0) * (FULL_SCALE - 1.0)).round() as i32);
                dst.push((lr[1].clamp(-1.0, 1.0) * (FULL_SCALE - 1.0)).round() as i32);
                real += 1;
            }
            let drained = dec_eof && self.stereo_q.is_empty();
            Ok((real, drained))
        } else {
            let step = self.src_sr as f64 / self.out_sr.max(1) as f64;
            for _ in 0..out_frames {
                if self.mc_q.first().is_none_or(VecDeque::is_empty) {
                    break;
                }
                let frac = self.mc_phase.clamp(0.0, 1.0) as f32;
                for c in 0..ch {
                    let q = &self.mc_q[c];
                    let a = q[0];
                    let b = if q.len() > 1 { q[1] } else { a };
                    let v = a + (b - a) * frac;
                    dst.push((v.clamp(-1.0, 1.0) * (FULL_SCALE - 1.0)).round() as i32);
                }
                real += 1;
                self.mc_phase += step;
                while self.mc_phase >= 1.0 && !self.mc_q[0].is_empty() {
                    self.mc_phase -= 1.0;
                    for q in &mut self.mc_q {
                        q.pop_front();
                    }
                }
            }
            let drained = dec_eof && self.mc_q.first().is_none_or(VecDeque::is_empty);
            Ok((real, drained))
        }
    }
}

/// Per-frame linear gain ramp used ONLY when app volume is below 100 % (or gliding smoothly
/// to/from 100 %), preventing zipper/step pops when moving the slider while leaving steady
/// 100 % bit-perfect playback completely untouched.
struct BitPerfectGainRamp {
    cur: f64,
    target: f64,
    step: f64,
}

impl BitPerfectGainRamp {
    const RAMP_SEC: f64 = 0.012;

    fn new(initial: Option<f64>) -> Self {
        let g = initial.unwrap_or(1.0);
        Self {
            cur: g,
            target: g,
            step: 0.0,
        }
    }

    fn set_target(&mut self, target: Option<f64>, sr: u32) {
        let t = target.unwrap_or(1.0);
        if (t - self.target).abs() > 1e-9 {
            self.target = t;
            self.step = (t - self.cur) / (f64::from(sr.max(1)) * Self::RAMP_SEC).max(1.0);
        }
    }

    fn is_unity_steady(&self) -> bool {
        (self.cur - 1.0).abs() <= 1e-9 && (self.target - 1.0).abs() <= 1e-9
    }

    #[inline]
    fn next_frame(&mut self) -> f64 {
        if self.step != 0.0 {
            self.cur += self.step;
            if (self.target - self.cur) * self.step <= 0.0 {
                self.cur = self.target;
                self.step = 0.0;
            }
        }
        self.cur
    }
}

/// Fills `frames` device frames from the decoder queue. When `resampler` is `Some`, converts
/// cleanly to the compatible exclusive device rate (`sink.out_sr != info.sr`).
#[allow(clippy::too_many_arguments)]
unsafe fn write_frames(
    sink: &ExclusiveSink,
    dec: &DecShared,
    info: &SrcInfo,
    frames: u32,
    gain_ramp: &mut BitPerfectGainRamp,
    check: &mut OutputCheck,
    scratch: &mut Vec<i32>,
    staging: &mut Vec<u8>,
    resampler: Option<&mut CompatResampler>,
) -> Result<Fed, WriteError> {
    if frames == 0 {
        return Ok(Fed {
            real: 0,
            gap: 0,
            drained: false,
        });
    }
    // Asked for first: samples must not leave the queue for a buffer the device does not give.
    let ptr = match sink.render.GetBuffer(frames) {
        Ok(p) => p,
        Err(e) if hr_eq(&e, AUDCLNT_E_BUFFER_TOO_LARGE) || hr_eq(&e, AUDCLNT_E_BUFFER_ERROR) => {
            return Err(WriteError::NotReady);
        }
        Err(e) => return Err(WriteError::Device(format!("GetBuffer: {e}"))),
    };
    let ch = info.ch;
    scratch.clear();
    let (real, drained) = if let Some(rs) = resampler {
        match rs.render(dec, frames as usize, scratch) {
            Ok((n, dr)) => (n as usize, dr),
            Err(e) => {
                let _ = sink.render.ReleaseBuffer(0, 0);
                return Err(e);
            }
        }
    } else {
        let mut g = lock_dec(dec);
        let n = (g.queue.len() / ch).min(frames as usize);
        if n == 0 {
            if let Some(e) = g.error.clone() {
                let _ = sink.render.ReleaseBuffer(0, 0);
                return Err(WriteError::Decoder(e));
            }
        }
        g.queue.drain_into(scratch, n * ch);
        let drained = g.eof && g.queue.is_empty();
        if g.queue.len() < g.refill_below {
            dec.1.notify_all();
        }
        (n, drained)
    };
    let gap = if drained { 0 } else { frames as usize - real };

    let scaled_this_buf = !gain_ramp.is_unity_steady();
    if scaled_this_buf {
        for frame in scratch.chunks_exact_mut(ch) {
            let g = gain_ramp.next_frame();
            for s in frame {
                *s = scale_sample(*s, g, sink.fmt.valid_bits);
            }
        }
        check.scaled += scratch.len() as u64;
    }

    if info.ch == 1 && sink.out_ch == 2 {
        expand_mono_to_dual_mono(scratch);
    }

    let total_bytes = frames as usize * sink.block_align;
    let real_bytes = real * sink.block_align;
    staging.clear();
    staging.reserve(total_bytes);
    if gap == 0 && total_bytes == real_bytes {
        // SAFETY: `pack_samples_checked` writes every byte of `real_bytes`
        // (= `total_bytes`) immediately below before `staging` is read.
        unsafe { staging.set_len(total_bytes) };
    } else {
        staging.resize(total_bytes, 0);
    }
    // Declared-bit statistics apply only to unscaled, bit-perfect output;
    // volume-scaled samples are rounded to the device's valid bits instead.
    let low_mask = if scaled_this_buf {
        0
    } else {
        low_bits_mask(info.bits)
    };
    let (beyond, mismatches) =
        pack_samples_checked(scratch, sink.fmt, &mut staging[..real_bytes], low_mask);
    check.beyond_declared_bits += beyond;
    check.mismatches += mismatches;
    check.samples += scratch.len() as u64;
    if gap > 0 {
        check.underruns += 1;
    }

    std::ptr::copy_nonoverlapping(staging.as_ptr(), ptr, total_bytes);

    sink.render
        .ReleaseBuffer(frames, 0)
        .map_err(|e| WriteError::Device(format!("ReleaseBuffer: {e}")))?;
    Ok(Fed {
        real: real as u32,
        gap: gap as u32,
        drained,
    })
}

/// How a pause with the device released ended.
enum Released {
    Over,
    Resume(f64),
    SwitchedOff(f64),
}

/// Waits out a pause after the exclusive stream was closed, so other apps can play meanwhile.
/// Seeks made while paused move the resume position (same wake protocol as the regular path).
fn wait_released(gen: u64, stop: &AtomicBool, mut pos: f64, dur_sec: f64) -> Released {
    let (_, cvar) = &*PLAYER_WAKE;
    let mut settle_seq = None;
    loop {
        if is_session_over(stop, gen) {
            return Released::Over;
        }
        if !is_enabled() {
            return Released::SwitchedOff(pos);
        }
        let seen_seq = lock_player_wake().0;
        let (paused, seek) = match PLAYER.lock_timeout(PLAYER_LOCK_TIMEOUT, "bitperfect::released")
        {
            Ok(mut pg) => {
                let sk = pg.pending_seek_sec.take();
                if sk.is_some() {
                    PENDING_SEEK_ARMED.store(false, Ordering::Release);
                }
                (pg.paused, sk)
            }
            // Busy for a moment: keep the pause and look again rather than end the track.
            Err(_) => {
                thread::sleep(Duration::from_millis(20));
                continue;
            }
        };
        if let Some(target) = seek {
            let seq = SEEK_DISPATCH_SEQ.load(Ordering::Acquire);
            if seq > 0 {
                settle_seq = Some(seq);
            }
            pos = clamp_to_duration(target, dur_sec);
            let _ = sync_audible_clock_and_settle_seek(
                gen,
                pos,
                paused,
                true,
                true,
                true,
                &mut settle_seq,
            );
        }
        if !paused {
            return Released::Resume(pos);
        }
        if seek.is_some() {
            continue;
        }
        let wg = lock_player_wake();
        if is_session_over(stop, gen) {
            return Released::Over;
        }
        if wg.0 != seen_seq {
            continue;
        }
        let _wg_after = cvar.wait(wg).unwrap_or_else(|e| {
            if !PLAYER_WAKE_POISON_LOGGED.swap(true, Ordering::AcqRel) {
                crate::logger::error(
                    "bitperfect",
                    "PLAYER_WAKE poisoned across cvar.wait; recovering",
                );
            }
            e.into_inner()
        });
    }
}

fn clamp_to_duration(sec: f64, dur: f64) -> f64 {
    if dur > 0.5 {
        sec.clamp(0.0, (dur - 0.05).max(0.0))
    } else {
        sec.max(0.0)
    }
}

// ---------------------------------------------------------------------------------------------
// Status texts
// ---------------------------------------------------------------------------------------------

fn src_desc(info: &SrcInfo) -> String {
    let ch_word = l10n("声道", ["聲道", "ch", "ch", "채널"]);
    format!(
        "{} {} / {}-bit / {} {ch_word}",
        info.codec,
        format_rate(info.sr),
        info.bits,
        info.ch
    )
}

fn out_desc(fmt: OutFormat) -> String {
    if fmt.is_float {
        "32-bit float".to_string()
    } else if fmt.container_bytes * 8 == fmt.valid_bits as usize {
        format!("{}-bit", fmt.valid_bits)
    } else {
        let c = fmt.container_bytes * 8;
        let wrap = l10n(
            "{}-bit 容器",
            [
                "{}-bit 容器",
                "in {}-bit container",
                "{}-bit コンテナ",
                "{}-bit 컨테이너",
            ],
        );
        format!(
            "{}-bit ({})",
            fmt.valid_bits,
            wrap.replace("{}", &c.to_string())
        )
    }
}

/// Shown only while the app volume keeps the output from being the original data.
fn volume_notice() -> String {
    l10n(
        "音量低于 100%，输出已被调整。调到 100% 可原样输出",
        [
            "音量低於 100%，輸出已被調整。調到 100% 可原樣輸出",
            "Volume is below 100%, so the output is altered. Set it to 100% for bit-perfect output",
            "音量が 100% 未満のため出力が変更されています。100% にするとそのまま出力します",
            "볼륨이 100% 미만이라 출력이 변경됩니다. 100%로 설정하면 원본 그대로 출력됩니다",
        ],
    )
}

/// End-of-track summary. `detailed` (for the log) adds the source and sample counts; the
/// settings page gets the short form, which lists only what went wrong.
fn finished_status(
    info: &SrcInfo,
    check: &OutputCheck,
    skipped_packets: u64,
    checksum: Option<bool>,
    detailed: bool,
) -> String {
    let count = |v: u64, zh: &str, other: [&str; 4]| l10n(zh, other).replace("{}", &v.to_string());
    let mut parts: Vec<String> = Vec::new();
    if check.mismatches > 0 {
        parts.push(count(
            check.mismatches,
            "{} 个样本写入有误",
            [
                "{} 個樣本寫入有誤",
                "{} samples written incorrectly",
                "{} サンプルの書き込み誤り",
                "{}개 샘플 기록 오류",
            ],
        ));
    } else if detailed && check.scaled > 0 {
        parts.push(count(
            check.scaled,
            "{} 个样本经音量缩放",
            [
                "{} 個樣本經音量縮放",
                "{} samples volume-scaled",
                "{} サンプルを音量調整",
                "{}개 샘플 볼륨 조정",
            ],
        ));
    } else if detailed {
        parts.push(count(
            check.samples,
            "{} 个样本原样输出",
            [
                "{} 個樣本原樣輸出",
                "{} samples output unchanged",
                "{} サンプルを無変更で出力",
                "{}개 샘플 원본 그대로 출력",
            ],
        ));
    }
    if check.underruns > 0 {
        parts.push(count(
            check.underruns,
            "解码跟不上 {} 次，以静音填补",
            [
                "解碼跟不上 {} 次，以靜音填補",
                "decoder fell behind {} times, filled with silence",
                "デコード遅延 {} 回（無音で補填）",
                "디코딩 지연 {}회, 무음으로 보충",
            ],
        ));
    }
    if skipped_packets > 0 {
        parts.push(count(
            skipped_packets,
            "{} 个音频包无法解码，该段缺失",
            [
                "{} 個音訊封包無法解碼，該段缺失",
                "{} undecodable packets skipped; that audio is missing",
                "デコード不能なパケット {} 個（該当部分欠落）",
                "디코딩할 수 없는 패킷 {}개, 해당 구간 누락",
            ],
        ));
    }
    if check.beyond_declared_bits > 0 {
        parts.push(count(
            check.beyond_declared_bits,
            "{} 个样本超出声明位深",
            [
                "{} 個樣本超出宣告位元深度",
                "{} samples exceed the declared bit depth",
                "{} サンプルが宣言ビット深度を超過",
                "{}개 샘플이 선언된 비트 깊이 초과",
            ],
        ));
    }
    match checksum {
        Some(true) if detailed => parts.push(l10n(
            "MD5 校验通过",
            [
                "MD5 校驗通過",
                "MD5 verified",
                "MD5 検証一致",
                "MD5 검증 통과",
            ],
        )),
        Some(false) => parts.push(l10n(
            "MD5 校验失败，文件可能已损坏",
            [
                "MD5 校驗失敗，檔案可能已損壞",
                "MD5 mismatch; the file may be corrupt",
                "MD5 不一致（ファイル破損の可能性）",
                "MD5 불일치, 파일 손상 가능",
            ],
        )),
        _ => {}
    }
    // Nothing went wrong: the settings page shows no line at all.
    if !detailed && parts.is_empty() {
        return String::new();
    }
    let head = l10n(
        "上一首：",
        ["上一首：", "Previous track: ", "前の曲：", "이전 곡: "],
    );
    let sep = l10n("，", ["，", ", ", "、", ", "]);
    if detailed {
        let colon = l10n("；", ["；", "; ", "；", "; "]);
        format!("{head}{}{colon}{}", src_desc(info), parts.join(&sep))
    } else {
        format!("{head}{}", parts.join(&sep))
    }
}

// ---------------------------------------------------------------------------------------------
// Render loop
// ---------------------------------------------------------------------------------------------

/// How a bit-perfect pass ended, for the caller.
pub(super) enum BpEnd {
    Done,
    /// The switch was turned off mid-track: continue on the regular path from this position.
    SwitchToRegular(f64),
    /// Paused with the device released and then resumed: play the track again from here.
    Resume(f64),
}

/// How the render loop ended.
enum Exit {
    Natural,
    Stopped,
    Switch(f64),
    Paused(f64),
}

/// Registers the render thread with the Multimedia Class Scheduler as "Pro Audio", as Windows
/// recommends for event-driven exclusive streams, so other work cannot delay buffer refills.
pub(super) struct MmcssGuard(Option<HANDLE>);

impl MmcssGuard {
    pub(super) fn join_pro_audio() -> Self {
        use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
        let mut task_index = 0u32;
        let handle = unsafe {
            AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &mut task_index)
        };
        Self(handle.ok())
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            unsafe {
                let _ = windows::Win32::System::Threading::AvRevertMmThreadCharacteristics(h);
            }
        }
    }
}

/// Sends a copy of what goes to the device to the visualizer, which cannot hear an exclusive
/// stream through its usual loopback capture. Analysis runs on its own thread; batches are
/// dropped rather than queued if it falls behind, so the device path never waits for it.
pub(super) struct VizFeed {
    tx: Option<std::sync::mpsc::SyncSender<Vec<[f32; 2]>>>,
    lease: Option<audio_viz::SyntheticModeLease>,
}

impl VizFeed {
    fn new(sr: u32, bits: u32) -> Self {
        Self::new_with_label("Bit-perfect", sr, bits)
    }

    pub(super) fn new_with_label(label: &'static str, sr: u32, bits: u32) -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<[f32; 2]>>(16);
        let bits = bits.min(u32::from(u16::MAX)) as u16;
        let spawned = thread::Builder::new()
            .name("am-bitperfect-viz".to_string())
            .spawn(move || {
                let mut reset = true;
                while let Ok(batch) = rx.recv() {
                    audio_viz::push_playback_audio_batch(label, sr, bits, &batch, reset);
                    reset = false;
                }
            })
            .is_ok();
        Self {
            tx: spawned.then_some(tx),
            lease: None,
        }
    }

    /// Feeds the visualizer while audio is running; while paused or stopped the loopback
    /// capture takes over again and shows the silence.
    pub(super) fn set_running(&mut self, on: bool) {
        if self.tx.is_none() {
            return;
        }
        if on && self.lease.is_none() {
            self.lease = Some(audio_viz::acquire_synthetic_mode_lease());
        } else if !on {
            self.lease = None;
        }
    }

    fn push(&self, samples: &[i32], ch: usize) {
        let (Some(tx), true) = (&self.tx, self.lease.is_some()) else {
            return;
        };
        // Nothing reads it while no visualizer or spectrum icon is showing.
        if ch == 0 || samples.is_empty() || !audio_viz::is_viz_subscribed() {
            return;
        }
        const FULL_SCALE: f32 = 2_147_483_648.0;
        let batch: Vec<[f32; 2]> = samples
            .chunks_exact(ch)
            .map(|f| {
                let l = f[0] as f32 / FULL_SCALE;
                let r = f.get(1).map_or(l, |r| *r as f32 / FULL_SCALE);
                [l, r]
            })
            .collect();
        let _ = tx.try_send(batch);
    }

    pub(super) fn push_f32(&self, samples: &[f32], ch: usize) {
        let (Some(tx), true) = (&self.tx, self.lease.is_some()) else {
            return;
        };
        if ch == 0 || samples.is_empty() || !audio_viz::is_viz_subscribed() {
            return;
        }
        let batch: Vec<[f32; 2]> = samples
            .chunks_exact(ch)
            .map(|f| {
                let l = f[0];
                let r = f.get(1).map_or(l, |r| *r);
                [l, r]
            })
            .collect();
        let _ = tx.try_send(batch);
    }
}

impl Drop for VizFeed {
    fn drop(&mut self) {
        self.set_running(false);
    }
}

/// Plays `src` bit-perfectly until the track ends, the session changes or `stop` is raised.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_bitperfect_loop(
    src: Box<LosslessSource>,
    source_url_or_path: &str,
    stream: &ResolvedAudioStream,
    cached_header: &(u64, Vec<u8>, usize),
    proxy_observed: Option<&Arc<Mutex<RangeProxyObserved>>>,
    initial_seek_sec: f64,
    gen: u64,
    stop: &AtomicBool,
) -> Result<BpEnd, WorkerError> {
    let dur_sec = src.dur_sec;
    let res = unsafe {
        render_bitperfect_inner(
            src,
            source_url_or_path,
            stream,
            cached_header,
            proxy_observed,
            initial_seek_sec,
            gen,
            stop,
        )
    };
    match res {
        Ok(Exit::Natural) => Ok(BpEnd::Done),
        Ok(Exit::Stopped) => {
            clear_status_of(gen);
            Ok(BpEnd::Done)
        }
        Ok(Exit::Switch(pos)) => Ok(BpEnd::SwitchToRegular(pos)),
        Ok(Exit::Paused(pos)) => {
            // Device is released and nothing is outputting while paused; clear any active
            // `Status::Playing` notice (e.g. <100% volume warning) so it never stays stale.
            clear_status_of(gen);
            Ok(match wait_released(gen, stop, pos, dur_sec) {
                Released::Over => BpEnd::Done,
                Released::Resume(pos) => BpEnd::Resume(pos),
                Released::SwitchedOff(pos) => BpEnd::SwitchToRegular(pos),
            })
        }
        Err(e) => {
            let err = WorkerError {
                kind: match e {
                    BpError::Other(_) => PlaybackFaultKind::Track,
                    // Exclusive-mode format/busy/policy failures are output-device faults:
                    // keep the specific message visible instead of hiding it behind a
                    // silent quality downgrade/retry.
                    BpError::FormatUnsupported { .. }
                    | BpError::DeviceBusy
                    | BpError::ExclusiveNotAllowed
                    | BpError::DeviceLost(_) => PlaybackFaultKind::Device,
                },
                text: e.text(),
            };
            set_status(gen, Status::Failed(e));
            Err(err)
        }
    }
}

/// Reopens the output after a device loss or switch. The caller restarts decoding at the
/// position playback had reached.
unsafe fn reopen_output(
    old: ExclusiveSink,
    enumerator: &IMMDeviceEnumerator,
    info: &SrcInfo,
    gen: u64,
    stop: &AtomicBool,
) -> Result<ExclusiveSink, BpError> {
    // Keep synthetic mode leased across drop->reopen so audio_viz loopback does not race in
    // between releasing `old` and activating the replacement exclusive endpoint.
    let _bridge_lease = audio_viz::acquire_synthetic_mode_lease();
    let _ = old.client.Stop();
    // Release the old stream first: it may still hold the device exclusively.
    drop(old);
    let mut last_err: Option<BpError> = None;
    for attempt in 0..MAX_DEVICE_REOPENS {
        if is_session_over(stop, gen) {
            break;
        }
        match open_exclusive_sink(enumerator, chosen_output_id().as_deref(), info, gen) {
            Ok(sink) => return Ok(sink),
            Err(e) => {
                crate::logger::warn(
                    "bitperfect",
                    &format!(
                        "reopening the output failed (attempt {}): {}",
                        attempt + 1,
                        e.text()
                    ),
                );
                if e.should_skip_reopen_retry() {
                    return Err(e);
                }
                last_err = Some(e);
                thread::sleep(Duration::from_millis(300));
            }
        }
    }
    Err(last_err.unwrap_or(BpError::DeviceLost(String::new())))
}

/// Where track audio and late-decoder silence sit in the device's frame count since the last
/// `Reset`, so silence is taken off the position only once the device actually plays it.
#[derive(Default)]
struct DeviceTimeline {
    /// Device frames handed over (track audio, late-decoder silence and end padding).
    written: u64,
    /// Track frames handed over.
    real: u64,
    /// `(first device frame, length)` of silence not yet fully played.
    gaps: VecDeque<(u64, u64)>,
    gaps_played: u64,
    gap_total: u64,
}

impl DeviceTimeline {
    fn record(&mut self, frames: u32, fed: &Fed) {
        if fed.gap > 0 {
            let start = self.written + u64::from(fed.real);
            self.gaps.push_back((start, u64::from(fed.gap)));
            self.gap_total += u64::from(fed.gap);
        }
        self.real += u64::from(fed.real);
        self.written += u64::from(frames);
    }

    /// Frames of silence among the first `played` device frames.
    fn silence_within(&mut self, played: u64) -> u64 {
        while let Some(&(start, len)) = self.gaps.front() {
            if played >= start + len {
                self.gaps_played += len;
                self.gaps.pop_front();
            } else {
                break;
            }
        }
        let partial = self
            .gaps
            .front()
            .map_or(0, |&(start, len)| played.saturating_sub(start).min(len));
        self.gaps_played + partial
    }

    /// Device frame right after the last track frame handed over.
    fn content_end(&self) -> u64 {
        self.real + self.gap_total
    }
}

/// Returns `Ok(true)` when the track played to its end, `Ok(false)` when it was stopped.
#[allow(clippy::too_many_arguments)]
unsafe fn render_bitperfect_inner(
    src: Box<LosslessSource>,
    source_url_or_path: &str,
    stream: &ResolvedAudioStream,
    cached_header: &(u64, Vec<u8>, usize),
    proxy_observed: Option<&Arc<Mutex<RangeProxyObserved>>>,
    initial_seek_sec: f64,
    gen: u64,
    stop: &AtomicBool,
) -> Result<Exit, BpError> {
    let _prio_guard = super::AudioThreadPriorityGuard::boost();
    let _mmcss = MmcssGuard::join_pro_audio();
    let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    let _com = ComGuard(com_ok);

    let info = SrcInfo {
        sr: src.sr,
        ch: src.ch,
        bits: src.bits,
        dur_sec: src.dur_sec,
        codec: src.codec,
    };
    let ch = info.ch;
    let sr_f = info.sr as f64;

    publish_decoded_specs(
        gen,
        stream,
        cached_header,
        proxy_observed,
        (
            info.sr,
            ch.min(u16::MAX as usize) as u16,
            Some(info.bits as u16),
        ),
        info.dur_sec,
        Some(&l10n(
            "无损直通",
            [
                "無損直通",
                "Bit-perfect",
                "ビットパーフェクト",
                "비트 퍼펙트",
            ],
        )),
    );

    let initial_pos = if initial_seek_sec > 0.05 && initial_seek_sec.is_finite() {
        clamp_to_duration(initial_seek_sec, info.dur_sec)
    } else {
        0.0
    };
    let (initial_paused, need_idle_settle) = PLAYER
        .lock_timeout(PLAYER_LOCK_TIMEOUT, "bitperfect::initial_paused")
        .map(|g| (g.paused, g.paused && g.awaiting_pause_settle))
        .unwrap_or((false, false));
    if initial_paused {
        // Never open an exclusive WASAPI stream or spawn a decoder thread when starting paused:
        // other apps keep audio access until the user actually resumes playback.
        if need_idle_settle {
            let _ = sync_audible_clock_to_player(gen, initial_pos, true, true, true);
        }
        return Ok(Exit::Paused(initial_pos));
    }

    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;
    let mut last_dev_epoch = audio_viz::output_device_epoch();
    // Unplugged between two songs: this one waits, paused, like one that was already playing.
    if pause_if_chosen_output_lost(&enumerator, gen, initial_pos) {
        return Ok(Exit::Paused(initial_pos));
    }
    let mut sink = open_exclusive_sink(&enumerator, chosen_output_id().as_deref(), &info, gen)?;
    let mut compat_resampler: Option<CompatResampler> = (sink.out_sr != info.sr)
        .then(|| CompatResampler::new(info.sr, sink.out_sr, ch));
    let publish_active_status = |gen: u64, sink: &ExclusiveSink, info: &SrcInfo, scaled: bool| {
        if sink.out_sr != info.sr {
            set_status(
                gen,
                Status::Notice(format!(
                    "独占输出 · 兼容采样率 {} → {}",
                    format_rate(info.sr),
                    format_rate(sink.out_sr)
                )),
            );
        } else {
            set_status(gen, Status::Playing { scaled });
        }
    };

    // Decoding runs on its own thread; the render thread only ever takes from its queue.
    let ahead_samples = ((sr_f * QUEUE_AHEAD_SEC) as usize).max(sink.buf_frames as usize * 4) * ch;
    let dec: DecShared = Arc::new((Mutex::new(DecState::default()), Condvar::new()));
    {
        let dec_thread = dec.clone();
        let url = source_url_or_path.to_string();
        let stream_copy = stream.clone();
        thread::Builder::new()
            .name(format!("am-bitperfect-decode-{gen}"))
            .spawn(move || {
                // Other programs that keep every core busy must not hold up the music.
                let _priority = unsafe { super::AudioThreadPriorityGuard::boost() };
                run_decoder(*src, url, stream_copy, dec_thread, ahead_samples)
            })
            .map_err(|e| format!("无法启动解码线程: {e}"))?;
    }
    let _decoder_quit = DecoderQuit(dec.clone());

    // Position of the first frame after the last seek. While a seek is still running on the
    // decoder thread it holds the requested target; the exact sample replaces it on arrival.
    let mut seek_base_sec = 0.0f64;
    let mut pending_seek: Option<u64> = None;
    let mut settle_seq: Option<u64> = None;
    if initial_seek_sec > 0.05 && initial_seek_sec.is_finite() {
        let seq = SEEK_DISPATCH_SEQ.load(Ordering::Acquire);
        if seq > 0 {
            settle_seq = Some(seq);
        }
        seek_base_sec = initial_pos;
        pending_seek = Some(begin_seek(&dec, seek_base_sec, 0.0));
    }

    let read_gain = || gain_for_volume(f64::from_bits(SAVED_VOLUME_BITS.load(Ordering::Acquire)));
    let mut gain = read_gain();
    let mut gain_ramp = BitPerfectGainRamp::new(gain);
    publish_active_status(gen, &sink, &info, gain.is_some());

    let mut scratch: Vec<i32> = Vec::new();
    // Packed bytes are built and checked here, then copied into the device buffer in one go:
    // that memory can be uncached, so it is written once and never read back.
    let mut staging: Vec<u8> = Vec::new();
    let mut check = OutputCheck::default();
    let mut running = false;
    let mut awaiting_onset = true;
    // Device clock reading at the last `Start()`; the position is published once it moves.
    let mut onset_ref_sec = 0.0f64;
    let mut tl = DeviceTimeline::default();
    let mut drained = false;
    let mut last_pos = seek_base_sec;
    let mut last_sync = Instant::now();
    let mut last_feed = Instant::now();
    let mut last_default_probe = Instant::now();
    let mut device_failures = 0usize;
    let mut natural_finished = false;
    let mut next_announced = false;
    // Set when the switch is turned off mid-track: the position the regular path continues from.
    let mut switch_out: Option<f64> = None;
    // Set on pause: the device is released and the track resumes from here.
    let mut pause_out: Option<f64> = None;
    let switch_seen = switch_epoch();
    let mut viz = VizFeed::new(sink.out_sr, info.bits);

    // Audible position: device clock minus the late-decoder silence it has played.
    let audible = |sink: &ExclusiveSink, base: f64, tl: &mut DeviceTimeline| -> f64 {
        let out_sr_f = sink.out_sr.max(1) as f64;
        let played = (sink.played_sec() * out_sr_f).max(0.0) as u64;
        base + played.saturating_sub(tl.silence_within(played)) as f64 / out_sr_f
    };

    let _ = sync_audible_clock_to_player_ex(gen, seek_base_sec, false, true, true, false);

    // Reopens the device and restarts decoding at the current position, or ends playback
    // after repeated failures.
    macro_rules! recover_device {
        ($why:expr) => {{
            viz.set_running(false);
            device_failures += 1;
            crate::logger::warn("bitperfect", &format!("output device lost: {}", $why));
            if device_failures > MAX_DEVICE_REOPENS {
                return Err(BpError::DeviceLost(format!("{}", $why)));
            }
            if pause_if_chosen_output_lost(&enumerator, gen, last_pos) {
                pause_out = Some(last_pos);
                break;
            }
            sink = reopen_output(sink, &enumerator, &info, gen, stop)?;
            compat_resampler = (sink.out_sr != info.sr)
                .then(|| CompatResampler::new(info.sr, sink.out_sr, ch));
            seek_base_sec = clamp_to_duration(last_pos, info.dur_sec);
            pending_seek = Some(begin_seek(&dec, seek_base_sec, seek_base_sec));
            last_pos = seek_base_sec;
            running = false;
            tl = DeviceTimeline::default();
            drained = false;
            awaiting_onset = true;
            last_dev_epoch = audio_viz::output_device_epoch();
            publish_active_status(gen, &sink, &info, gain.is_some());
            continue;
        }};
    }

    while !is_session_over(stop, gen) {
        // 0. The switch was turned off: hand the track to the regular path where it is now.
        if switch_epoch() != switch_seen && !is_enabled() {
            switch_out = Some(if running || tl.written > 0 {
                audible(&sink, seek_base_sec, &mut tl)
            } else {
                last_pos
            });
            break;
        }

        // 1. Pause, seek and volume.
        let (paused, seek_req) = if !PENDING_SEEK_ARMED.load(Ordering::Acquire) {
            (NATIVE_PAUSED.load(Ordering::Acquire), None)
        } else {
            let Ok(mut g) = PLAYER.lock_timeout(PLAYER_LOCK_TIMEOUT, "bitperfect::tick") else {
                break;
            };
            let sk = g.pending_seek_sec.take();
            PENDING_SEEK_ARMED.store(false, Ordering::Release);
            (g.paused, sk)
        };
        let new_gain = read_gain();
        if new_gain.is_some() != gain.is_some() {
            publish_active_status(gen, &sink, &info, new_gain.is_some());
        }
        gain = new_gain;
        gain_ramp.set_target(gain, sink.out_sr);

        if let Some(target) = seek_req {
            let seq = SEEK_DISPATCH_SEQ.load(Ordering::Acquire);
            if seq > 0 {
                settle_seq = Some(seq);
            }
            let here = if running || tl.written > 0 {
                audible(&sink, seek_base_sec, &mut tl)
            } else {
                seek_base_sec
            };
            let _ = sink.client.Stop();
            let _ = sink.client.Reset();
            if let Some(ref mut rs) = compat_resampler {
                rs.reset();
            }
            running = false;
            tl = DeviceTimeline::default();
            drained = false;
            awaiting_onset = true;
            seek_base_sec = clamp_to_duration(target, info.dur_sec);
            pending_seek = Some(begin_seek(&dec, seek_base_sec, here));
            last_pos = seek_base_sec;
            if paused {
                let _ = sync_audible_clock_and_settle_seek(
                    gen,
                    seek_base_sec,
                    true,
                    true,
                    true,
                    true,
                    &mut settle_seq,
                );
            } else {
                let _ =
                    sync_audible_clock_to_player_ex(gen, seek_base_sec, false, true, true, false);
            }
        }

        if paused {
            note_output_playing(None);
            if running {
                let _ = sink.client.Stop();
                last_pos = audible(&sink, seek_base_sec, &mut tl);
                let _ = sync_audible_clock_to_player(gen, last_pos, true, true, true);
            } else {
                let need_idle_settle = PLAYER
                    .lock_timeout(PLAYER_LOCK_TIMEOUT, "bitperfect::pause_settle")
                    .map(|pg| pg.paused && pg.awaiting_pause_settle)
                    .unwrap_or(false);
                if need_idle_settle {
                    let _ = sync_audible_clock_to_player(gen, last_pos, true, true, true);
                }
            }
            viz.set_running(false);
            // An exclusive stream keeps every other app silent, even while stopped: close it
            // for the pause and reopen it on resume.
            pause_out = Some(last_pos);
            break;
        }

        // 2. Output device switched in the app, or the followed Windows default changed.
        //    The same probe notices the chosen device leaving or coming back.
        let epoch_now = audio_viz::output_device_epoch();
        let mut desired: Option<String> = None;
        if epoch_now != last_dev_epoch || last_default_probe.elapsed() >= DEFAULT_DEVICE_PROBE {
            last_dev_epoch = epoch_now;
            last_default_probe = Instant::now();
            desired = wanted_output_id(&enumerator, chosen_output_id().as_deref());
        }
        if let Some(want) = desired {
            if want != sink.device_id {
                if running || tl.written > 0 {
                    last_pos = audible(&sink, seek_base_sec, &mut tl);
                }
                device_failures = 0;
                recover_device!("output device changed");
            }
        }

        // 3. Start: the buffer must be full before `Start()` in exclusive event mode. After a
        //    pause the device still holds what was queued, so only the free part is written.
        //    Waiting on the decoder gives way to pause and seek requests.
        if !running {
            if !wait_for_audio(&dec, sink.buf_frames as usize * ch, || {
                is_session_over(stop, gen) || transport_request_pending()
            }) {
                continue;
            }
            if is_session_over(stop, gen) || transport_request_pending() {
                continue;
            }
            {
                let g = lock_dec(&dec);
                if g.queue.is_empty() {
                    if let Some(e) = g.error.clone() {
                        return Err(e.into());
                    }
                }
            }
            if let Some(epoch) = pending_seek {
                match take_seek_result(&dec, epoch) {
                    Some(Ok(pos)) => {
                        seek_base_sec = pos;
                        last_pos = pos;
                        pending_seek = None;
                    }
                    Some(Err(e)) => return Err(e.into()),
                    None => continue,
                }
            }
            {
                let g = lock_dec(&dec);
                if g.queue.is_empty() && g.eof && tl.real == 0 {
                    natural_finished = true;
                    break;
                }
            }
            let padding = match sink.client.GetCurrentPadding() {
                Ok(p) => p,
                Err(e) => recover_device!(e),
            };
            let free = sink.buf_frames.saturating_sub(padding);
            match write_frames(
                &sink,
                &dec,
                &info,
                free,
                &mut gain_ramp,
                &mut check,
                &mut scratch,
                &mut staging,
                compat_resampler.as_mut(),
            ) {
                Ok(fed) => {
                    tl.record(free, &fed);
                    viz.push(&scratch, sink.out_ch);
                    drained |= fed.drained;
                }
                Err(WriteError::NotReady) => recover_device!("the first buffer was refused"),
                Err(WriteError::Device(e)) => recover_device!(e),
                Err(WriteError::Decoder(e)) => return Err(e.into()),
            }
            onset_ref_sec = sink.played_sec();
            // A request from before a seek is not one of the stream that starts now.
            if let Some(ref evt) = sink.evt {
                let _ = ResetEvent(evt.handle);
            }
            if let Err(e) = sink.client.Start() {
                recover_device!(e);
            }
            running = true;
            viz.set_running(true);
            awaiting_onset = true;
            last_feed = Instant::now();
            continue;
        }

        // 4. Wait for the device to ask for the next buffer.
        let room = sink.wait_for_room(200);
        if is_session_over(stop, gen) {
            break;
        }
        let avail = match room {
            Ok(frames) => frames,
            Err(e) => recover_device!(e),
        };
        if avail == 0 {
            if last_feed.elapsed() > DEVICE_STALL_LIMIT
                && !PENDING_SEEK_ARMED.load(Ordering::Acquire)
            {
                recover_device!("device stopped requesting audio for 3 s");
            }
        } else {
            match write_frames(
                &sink,
                &dec,
                &info,
                avail,
                &mut gain_ramp,
                &mut check,
                &mut scratch,
                &mut staging,
                compat_resampler.as_mut(),
            ) {
                Ok(fed) => {
                    last_feed = Instant::now();
                    tl.record(avail, &fed);
                    viz.push(&scratch, sink.out_ch);
                    drained |= fed.drained;
                    device_failures = 0;
                }
                // Asks again with the next period; the stall limit ends a device that never takes one.
                Err(WriteError::NotReady) => {
                    if last_feed.elapsed() > DEVICE_STALL_LIMIT {
                        recover_device!("device refused every buffer for 3 s");
                    }
                }
                Err(WriteError::Device(e)) => recover_device!(e),
                Err(WriteError::Decoder(e)) => return Err(e.into()),
            }
        }

        // 5. Publish the audible position from the device clock.
        let played = sink.played_sec();
        last_pos = audible(&sink, seek_base_sec, &mut tl);
        handover::announce_when_near_end(gen, last_pos, info.dur_sec, &mut next_announced);
        if awaiting_onset {
            if played > onset_ref_sec + 0.001
                && sync_audible_clock_and_settle_seek(
                    gen,
                    last_pos,
                    false,
                    true,
                    true,
                    true,
                    &mut settle_seq,
                )
            {
                note_output_playing(Some(&sink.device_id));
                awaiting_onset = false;
                last_sync = Instant::now();
            }
        } else if last_sync.elapsed() >= Duration::from_millis(45)
            && sync_audible_clock_and_settle_seek(
                gen,
                last_pos,
                false,
                false,
                false,
                true,
                &mut settle_seq,
            )
        {
            note_output_playing(Some(&sink.device_id));
            last_sync = Instant::now();
        }

        // 6. The track ends once the device has played every frame handed to it before the end.
        if drained && played * sink.out_sr.max(1) as f64 + 0.5 >= tl.content_end() as f64 {
            natural_finished = true;
            break;
        }
    }

    // Release the device and synthetic viz lease before dispatching the next track.
    viz.set_running(false);
    let _ = sink.client.Stop();
    let out_fmt = sink.fmt;
    drop(sink);

    if check.mismatches > 0 {
        crate::logger::error(
            "bitperfect",
            &format!(
                "packed output did not match the samples: {} / {} samples",
                check.mismatches, check.samples
            ),
        );
    }
    if natural_finished {
        let (checksum, skipped) = {
            let g = lock_dec(&dec);
            (g.checksum, g.skipped_packets)
        };
        let summary = finished_status(&info, &check, skipped, checksum, true);
        crate::logger::info("bitperfect", &format!("{summary} → {}", out_desc(out_fmt)));
        set_status(
            gen,
            Status::Finished {
                info: info.clone(),
                check,
                skipped_packets: skipped,
                checksum,
            },
        );
        dispatch_natural_eof(gen, stop);
    }
    Ok(if let Some(pos) = switch_out {
        Exit::Switch(pos)
    } else if let Some(pos) = pause_out {
        Exit::Paused(pos)
    } else if natural_finished {
        Exit::Natural
    } else {
        Exit::Stopped
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_src(path: &str, stream: &ResolvedAudioStream) -> Option<LosslessSource> {
        match open_lossless_source(path, stream) {
            Probe::Lossless(src) => Some(*src),
            _ => None,
        }
    }

    #[test]
    fn overlapping_viz_leases_keep_synthetic_mode_active_across_track_handoff() {
        audio_viz::set_synthetic_mode_active(false);
        assert!(!audio_viz::is_synthetic_mode_active());
        let first = audio_viz::acquire_synthetic_mode_lease();
        assert!(audio_viz::is_synthetic_mode_active());
        let second = audio_viz::acquire_synthetic_mode_lease();
        drop(first);
        assert!(
            audio_viz::is_synthetic_mode_active(),
            "dropping an exiting track's lease must not disable the next track's synthetic viz mode"
        );
        drop(second);
        assert!(!audio_viz::is_synthetic_mode_active());
    }

    #[test]
    fn packed_24_bit_is_never_offered_with_the_plain_header() {
        let fmt = |container_bytes, valid_bits| OutFormat { container_bytes, valid_bits, is_float: false };
        assert!(takes_plain_header(fmt(2, 16)) && takes_plain_header(fmt(4, 32)));
        assert!(!takes_plain_header(fmt(3, 24)) && !takes_plain_header(fmt(4, 24)));
        let tag = make_wave_format_ex(96_000, 2, fmt(3, 24), 2).Format.wFormatTag;
        assert_eq!(u32::from(tag), WAVE_FORMAT_EXTENSIBLE_TAG);
    }

    #[test]
    fn exclusive_error_texts_name_the_failure_and_never_show_bare_hex() {
        let busy = audio_hresult_text(AUDCLNT_E_DEVICE_IN_USE).expect("busy text");
        assert!(busy.contains("独占"), "busy={busy}");
        let unsupported = audio_hresult_text(AUDCLNT_E_UNSUPPORTED_FORMAT).expect("format text");
        assert!(unsupported.contains("采样率"), "unsupported={unsupported}");
        let fmt = msg_format_unsupported(48_000, 24, 2);
        assert!(fmt.contains("48 kHz") && fmt.contains("采样率"), "fmt={fmt}");
        let zero = describe_hresult(HRESULT(0), "独占输出初始化失败", ["x"; 4]);
        assert_eq!(zero, "独占输出初始化失败");
        assert!(!zero.contains("0x"));
        let unknown = describe_hresult(HRESULT(0x8000_4005_u32 as i32), "独占输出初始化失败", ["x"; 4]);
        assert!(unknown.contains("独占输出初始化失败"));
        assert!(unknown.contains("0x80004005"));
        assert_ne!(unknown, "0x80004005");
    }

    #[test]
    fn non_transient_reopen_errors_do_not_retry() {
        assert!(BpError::ExclusiveNotAllowed.should_skip_reopen_retry());
        assert!(BpError::DeviceBusy.should_skip_reopen_retry());
        assert!(BpError::FormatUnsupported {
            sr: 192_000,
            bits: 24,
            ch: 2,
        }
        .should_skip_reopen_retry());
        assert!(!BpError::DeviceLost("unplugged".to_string()).should_skip_reopen_retry());
        assert!(!BpError::Other("transient".to_string()).should_skip_reopen_retry());
    }

    #[test]
    fn full_volume_keeps_samples_and_lower_volume_scales_them() {
        assert_eq!(gain_for_volume(1.0), None);
        assert_eq!(gain_for_volume(f64::NAN), None);
        assert_eq!(gain_for_volume(0.0), Some(0.0));
        let g = gain_for_volume(0.5).unwrap();
        assert!(g > 0.0 && g < 0.5);
        // Mute writes digital silence, never full scale.
        for bits in [16u16, 24, 32] {
            for s in [i32::MAX, i32::MIN, 0x1234_5600, -0x7654_3200] {
                assert_eq!(scale_sample(s, 0.0, bits), 0);
                let scaled = scale_sample(s, g, bits);
                assert!(
                    scaled.unsigned_abs() < s.unsigned_abs(),
                    "{s:#x} at {bits} bits"
                );
                assert_eq!(
                    scaled & low_bits_mask(bits as u32),
                    0,
                    "rounded to {bits} bits"
                );
            }
        }
    }

    #[test]
    fn unparsable_streams_are_unreadable_only_when_named_lossless() {
        let dir = std::env::temp_dir().join(format!("amlight_bp_probe_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let junk: Vec<u8> = (0..8192u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 24) as u8)
            .collect();
        let no_ext = dir.join("stream");
        let flac = dir.join("broken.flac");
        std::fs::write(&no_ext, &junk).unwrap();
        std::fs::write(&flac, &junk).unwrap();
        assert!(matches!(
            open_lossless_source(no_ext.to_str().unwrap(), &test_stream("")),
            Probe::NotLossless
        ));
        assert!(matches!(
            open_lossless_source(flac.to_str().unwrap(), &test_stream("flac")),
            Probe::Unreadable(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn summary_reports_skipped_packets() {
        let info = SrcInfo {
            sr: 44_100,
            ch: 2,
            bits: 16,
            dur_sec: 1.0,
            codec: "FLAC",
        };
        let check = OutputCheck {
            samples: 88_200,
            ..Default::default()
        };
        let with_skip = finished_status(&info, &check, 3, None, true);
        let without = finished_status(&info, &check, 0, None, true);
        assert!(with_skip.starts_with(&without) && with_skip.len() > without.len());
        assert!(with_skip[without.len()..].contains('3'));
    }

    #[test]
    fn settings_line_appears_only_when_something_needs_attention() {
        let info = SrcInfo {
            sr: 44_100,
            ch: 2,
            bits: 16,
            dur_sec: 1.0,
            codec: "FLAC",
        };
        let clean = OutputCheck {
            samples: 88_200,
            ..Default::default()
        };
        assert!(finished_status(&info, &clean, 0, Some(true), false).is_empty());
        let scaled = OutputCheck {
            scaled: 88_200,
            ..clean.clone()
        };
        assert!(finished_status(&info, &scaled, 0, Some(true), false).is_empty());
        assert!(!finished_status(&info, &clean, 2, Some(true), false).is_empty());
        assert!(!finished_status(&info, &clean, 0, Some(false), false).is_empty());
        assert!(Status::NotLossless.text().is_empty());
        assert!(Status::Playing { scaled: false }.text().is_empty());
        assert!(!Status::Playing { scaled: true }.text().is_empty());
    }

    #[test]
    fn wait_released_switches_off_without_epoch_race_and_clamps_paused_seek() {
        let prev_enabled = is_enabled();
        let prev_gen = PLAY_SESSION_GEN.load(Ordering::Acquire);
        let test_gen = prev_gen.saturating_add(777);
        PLAY_SESSION_GEN.store(test_gen, Ordering::Release);
        let stop = AtomicBool::new(false);

        // 1. Turning bit-perfect off BEFORE wait_released is entered must still exit immediately
        //    to the regular path (no race window on switch_epoch).
        set_enabled(false);
        match wait_released(test_gen, &stop, 42.5, 180.0) {
            Released::SwitchedOff(pos) => assert!((pos - 42.5).abs() < 1e-6),
            Released::Over => panic!("expected SwitchedOff, got Over"),
            Released::Resume(_) => panic!("expected SwitchedOff, got Resume"),
        }

        // 2. Paused seek while released clamps to track duration, and clearing status on pause
        //    bumps STATUS_REV and removes stale <100% volume warnings.
        set_enabled(true);
        let rev0 = bitperfect_status_rev();
        set_status(test_gen, Status::Playing { scaled: true });
        assert!(bitperfect_status_rev() > rev0);
        assert!(!bitperfect_status_text().is_empty());
        let rev1 = bitperfect_status_rev();
        clear_status_of(test_gen);
        assert!(bitperfect_status_rev() > rev1);
        assert!(bitperfect_status_text().is_empty());

        let prev_paused = {
            let mut pg = PLAYER
                .lock_timeout(PLAYER_LOCK_TIMEOUT, "bitperfect::test_wait_released")
                .expect("lock PLAYER");
            let old = pg.paused;
            pg.paused = false;
            pg.pending_seek_sec = Some(999.0);
            old
        };
        PENDING_SEEK_ARMED.store(true, Ordering::Release);
        match wait_released(test_gen, &stop, 10.0, 120.0) {
            Released::Resume(pos) => assert!(
                (pos - 119.95).abs() < 1e-3,
                "paused seek must clamp to dur_sec - 0.05, got {pos}"
            ),
            Released::Over => panic!("expected Resume, got Over"),
            Released::SwitchedOff(_) => panic!("expected Resume, got SwitchedOff"),
        }

        if let Ok(mut pg) = PLAYER.lock_timeout(PLAYER_LOCK_TIMEOUT, "bitperfect::test_restore") {
            pg.paused = prev_paused;
            pg.pending_seek_sec = None;
        }
        PENDING_SEEK_ARMED.store(false, Ordering::Release);
        PLAY_SESSION_GEN.store(prev_gen, Ordering::Release);
        set_enabled(prev_enabled);
    }

    #[test]
    fn late_decoder_silence_counts_only_once_played() {
        let mut tl = DeviceTimeline::default();
        // 480 track frames, then a buffer of 480 where only 100 arrived (380 of silence).
        tl.record(
            480,
            &Fed {
                real: 480,
                gap: 0,
                drained: false,
            },
        );
        tl.record(
            480,
            &Fed {
                real: 100,
                gap: 380,
                drained: false,
            },
        );
        assert_eq!(tl.silence_within(500), 0, "silence not reached yet");
        assert_eq!(tl.silence_within(600), 20, "inside the silence");
        assert_eq!(tl.silence_within(960), 380);
        assert_eq!(tl.content_end(), 960);
        // The position never moves backwards while the silence plays.
        let mut tl2 = DeviceTimeline::default();
        tl2.record(
            480,
            &Fed {
                real: 100,
                gap: 380,
                drained: false,
            },
        );
        let mut last = 0;
        for played in 0..=480u64 {
            let pos = played - tl2.silence_within(played);
            assert!(pos >= last);
            last = pos;
        }
        assert_eq!(last, 100);
    }
    #[test]
    fn decoder_thread_feeds_the_queue_and_seeks_after_a_late_start() {
        let dir = std::env::temp_dir().join(format!("amlight_bp_dec_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sr = 44_100u32;
        let mut seed = 7u64;
        let samples: Vec<i32> = (0..sr as usize * 2 * 2)
            .map(|_| lcg(&mut seed) as i32 & !low_bits_mask(16))
            .collect();
        let path = dir.join("dec.wav");
        write_wav(&path, sr, 2, 16, &samples);
        let p = path.to_str().unwrap().to_string();
        let src = open_src(&p, &test_stream("wav")).unwrap();

        let dec: DecShared = Arc::new((Mutex::new(DecState::default()), Condvar::new()));
        let d2 = dec.clone();
        let p2 = p.clone();
        let handle = thread::spawn(move || run_decoder(src, p2, test_stream("wav"), d2, 8192));
        assert!(wait_for_audio(&dec, 8192, || false));
        assert_eq!(
            lock_dec(&dec)
                .queue
                .iter()
                .take(64)
                .copied()
                .collect::<Vec<_>>(),
            samples[..64]
        );

        let epoch = begin_seek(&dec, 1.5, 0.0);
        assert!(wait_for_audio(&dec, 64, || false));
        let pos = take_seek_result(&dec, epoch)
            .expect("seek finished before audio")
            .unwrap();
        assert!((pos - 1.5).abs() < 1.0 / sr as f64);
        let at = (1.5 * sr as f64) as usize * 2;
        assert_eq!(
            lock_dec(&dec)
                .queue
                .iter()
                .take(64)
                .copied()
                .collect::<Vec<_>>(),
            samples[at..at + 64]
        );
        drop(DecoderQuit(dec));
        handle.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn lcg(seed: &mut u64) -> u32 {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (*seed >> 32) as u32
    }

    #[test]
    fn every_candidate_holds_the_source_bits() {
        for bits in [8u32, 16, 20, 24, 32] {
            for c in format_candidates(bits) {
                assert!(c.valid_bits as u32 >= bits);
                assert!(c.container_bytes * 8 >= c.valid_bits as usize);
            }
        }
        assert_eq!(
            format_candidates(16)[0],
            OutFormat {
                container_bytes: 2,
                valid_bits: 16,
                is_float: false,
            }
        );
        assert_eq!(
            format_candidates(24)[0],
            OutFormat {
                container_bytes: 4,
                valid_bits: 24,
                is_float: false,
            }
        );
        assert_eq!(
            format_candidates(24)[1],
            OutFormat {
                container_bytes: 4,
                valid_bits: 32,
                is_float: false,
            }
        );
        assert_eq!(
            format_candidates(24)[2],
            OutFormat {
                container_bytes: 3,
                valid_bits: 24,
                is_float: false,
            }
        );
    }

    #[test]
    fn pack_and_unpack_are_exact_for_every_container() {
        let mut seed = 7u64;
        for (bits, cb) in [(16u32, 2usize), (16, 3), (16, 4), (24, 3), (24, 4), (32, 4)] {
            let mask = !low_bits_mask(bits);
            let src: Vec<i32> = (0..4096)
                .map(|_| lcg(&mut seed) as i32 & mask)
                .chain([i32::MIN & mask, i32::MAX & mask, 0, -1 & mask])
                .collect();
            let mut buf = vec![0u8; src.len() * cb];
            pack_samples(&src, cb, &mut buf);
            for (i, s) in src.iter().enumerate() {
                assert_eq!(
                    unpack_sample(&buf[i * cb..i * cb + cb], cb),
                    *s,
                    "bits {bits} cb {cb}"
                );
            }
        }
    }

    #[test]
    fn checked_packing_matches_reference_and_counts_bits() {
        let mut seed = 17u64;
        for bits in [16u32, 24] {
            let cb = (bits / 8) as usize;
            let mask = !low_bits_mask(bits);
            let src: Vec<i32> = (0..1024)
                .map(|_| lcg(&mut seed) as i32 & mask)
                .collect();
            let mut got = vec![0u8; src.len() * cb];
            let mut want = vec![0u8; src.len() * cb];
            let (beyond, mismatches) =
                pack_samples_checked(
                    &src,
                    OutFormat { container_bytes: cb, valid_bits: bits as u16, is_float: false },
                    &mut got,
                    low_bits_mask(bits),
                );
            pack_samples(&src, cb, &mut want);
            assert_eq!(got, want);
            assert_eq!((beyond, mismatches), (0, 0));
            let mut noisy = src.clone();
            noisy[0] |= 1;
            let mut out = vec![0u8; noisy.len() * cb];
            let (beyond, mismatches) =
                pack_samples_checked(
                    &noisy,
                    OutFormat { container_bytes: cb, valid_bits: bits as u16, is_float: false },
                    &mut out,
                    low_bits_mask(bits),
                );
            assert_eq!(beyond, 1);
            if cb < 4 {
                assert_eq!(mismatches, 1);
            }
        }
    }

    #[test]
    fn packed_bytes_match_the_wave_layout() {
        // 16-bit 0x1234 left-justified -> bytes 34 12
        let mut b = [0u8; 2];
        pack_samples(&[0x1234_0000], 2, &mut b);
        assert_eq!(b, [0x34, 0x12]);
        // 24-bit 0x123456 -> 56 34 12
        let mut b = [0u8; 3];
        pack_samples(&[0x1234_5600], 3, &mut b);
        assert_eq!(b, [0x56, 0x34, 0x12]);
        // 24-bit in a 32-bit container keeps a zero low byte
        let mut b = [0u8; 4];
        pack_samples(&[0x1234_5600], 4, &mut b);
        assert_eq!(b, [0x00, 0x56, 0x34, 0x12]);
    }

    #[test]
    fn wave_format_fields_are_consistent() {
        let w = make_wave_format(
            44_100,
            2,
            OutFormat {
                container_bytes: 4,
                valid_bits: 24,
                is_float: false,
            },
        );
        let f = w.Format;
        assert_eq!({ f.nBlockAlign }, 8);
        assert_eq!({ f.nAvgBytesPerSec }, 44_100 * 8);
        assert_eq!({ f.wBitsPerSample }, 32);
        assert_eq!(unsafe { w.Samples.wValidBitsPerSample }, 24);
        assert_eq!({ w.dwChannelMask }, 0x3);
        assert_eq!(std::mem::size_of::<WAVEFORMATEXTENSIBLE>(), 18 + 22);
    }

    fn write_wav(path: &Path, sr: u32, ch: u16, bits: u16, samples: &[i32]) {
        let bytes_per = (bits / 8) as usize;
        let mut data = Vec::with_capacity(samples.len() * bytes_per);
        for s in samples {
            let le = s.to_le_bytes();
            data.extend_from_slice(&le[4 - bytes_per..]);
        }
        let block = ch as u32 * bytes_per as u32;
        let mut f = File::create(path).unwrap();
        f.write_all(b"RIFF").unwrap();
        f.write_all(&(36 + data.len() as u32).to_le_bytes())
            .unwrap();
        f.write_all(b"WAVEfmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&ch.to_le_bytes()).unwrap();
        f.write_all(&sr.to_le_bytes()).unwrap();
        f.write_all(&(sr * block).to_le_bytes()).unwrap();
        f.write_all(&(block as u16).to_le_bytes()).unwrap();
        f.write_all(&bits.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
        f.write_all(&data).unwrap();
    }

    fn test_stream(ext: &str) -> ResolvedAudioStream {
        ResolvedAudioStream {
            file_ext: ext.to_string(),
            ..Default::default()
        }
    }

    fn decode_all(src: &mut LosslessSource) -> Vec<i32> {
        let mut all = Vec::new();
        let mut chunk = Vec::new();
        while let DecodedChunk::Data = src.next_chunk(&mut chunk).unwrap() {
            all.extend_from_slice(&chunk);
        }
        all
    }

    #[test]
    fn wav_decodes_bit_exact_and_seeks_to_the_exact_sample() {
        let dir = std::env::temp_dir().join(format!("amlight_bitperfect_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (bits, sr) in [(16u16, 44_100u32), (24, 96_000)] {
            let mut seed = 99u64 + bits as u64;
            let frames = sr as usize; // one second
            let mask = !low_bits_mask(bits as u32);
            let samples: Vec<i32> = (0..frames * 2)
                .map(|_| lcg(&mut seed) as i32 & mask)
                .collect();
            let path = dir.join(format!("t{bits}.wav"));
            write_wav(&path, sr, 2, bits, &samples);

            let mut src =
                open_src(path.to_str().unwrap(), &test_stream("wav")).expect("wav is lossless");
            assert_eq!((src.sr, src.ch, src.bits), (sr, 2, bits as u32));
            assert_eq!(
                decode_all(&mut src),
                samples,
                "{bits}-bit decode must be exact"
            );

            let target_frame = sr as usize * 37 / 100; // 0.37 s
            let at = src.seek_to(target_frame as f64 / sr as f64).unwrap();
            assert!((at - target_frame as f64 / sr as f64).abs() < 1.0 / sr as f64 + 1e-9);
            let rest = decode_all(&mut src);
            assert_eq!(rest.len(), samples.len() - target_frame * 2);
            assert_eq!(
                &rest[..],
                &samples[target_frame * 2..],
                "{bits}-bit seek must be sample-exact"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lossy_and_float_sources_keep_the_regular_path() {
        assert!(is_lossy_only_extension("MP3"));
        assert!(!is_lossy_only_extension("flac"));
        assert!(!is_lossless_integer_codec(CODEC_ID_PCM_F32LE));
        assert!(is_lossless_integer_codec(CODEC_ID_FLAC));
        assert!(matches!(
            open_lossless_source("C:/definitely/missing/file.flac", &test_stream("flac")),
            Probe::Unreadable(_)
        ));
        assert!(matches!(
            open_lossless_source("C:/x/a.mp3", &test_stream("mp3")),
            Probe::NotLossless
        ));
        assert!(open_src("https://example.invalid/a.flac", &test_stream("flac")).is_none());
    }

    fn ffmpeg(args: &[&str]) -> Option<Vec<u8>> {
        let out = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(args)
            .output()
            .ok()?;
        out.status.success().then_some(out.stdout)
    }

    /// Encodes noise with ffmpeg, then compares our decode with ffmpeg's own decode sample by
    /// sample. Skipped when ffmpeg is not installed.
    #[test]
    fn real_lossless_files_match_an_independent_decoder() {
        if ffmpeg(&["-version"]).is_none() {
            eprintln!("ffmpeg not found; skipping");
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("amlight_bitperfect_ff_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // (file, sample rate, ffmpeg codec args, expected bits)
        let cases: [(&str, u32, &[&str], u32); 6] = [
            (
                "cd.flac",
                44_100,
                &["-c:a", "flac", "-sample_fmt", "s16"],
                16,
            ),
            (
                "hr96.flac",
                96_000,
                &[
                    "-c:a",
                    "flac",
                    "-sample_fmt",
                    "s32",
                    "-bits_per_raw_sample",
                    "24",
                ],
                24,
            ),
            (
                "hr192.flac",
                192_000,
                &[
                    "-c:a",
                    "flac",
                    "-sample_fmt",
                    "s32",
                    "-bits_per_raw_sample",
                    "24",
                ],
                24,
            ),
            (
                "alac.m4a",
                48_000,
                &[
                    "-c:a",
                    "alac",
                    "-sample_fmt",
                    "s32p",
                    "-bits_per_raw_sample",
                    "24",
                ],
                24,
            ),
            ("pcm.aiff", 88_200, &["-c:a", "pcm_s24be"], 24),
            ("pcm.wav", 176_400, &["-c:a", "pcm_s24le"], 24),
        ];
        for (name, sr, codec, bits) in cases {
            let path = dir.join(name);
            let p = path.to_str().unwrap();
            let src_spec =
                format!("anoisesrc=r={sr}:a=0.9:d=2.5:c=white,aformat=channel_layouts=stereo");
            let mut args = vec!["-f", "lavfi", "-i", src_spec.as_str()];
            args.extend_from_slice(codec);
            args.push(p);
            ffmpeg(&args).unwrap_or_else(|| panic!("ffmpeg failed to encode {name}"));
            let reference: Vec<i32> = ffmpeg(&["-i", p, "-f", "s32le", "-c:a", "pcm_s32le", "-"])
                .expect("ffmpeg reference decode")
                .chunks_exact(4)
                .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect();

            let ext = name.rsplit('.').next().unwrap();
            let mut src = open_src(p, &test_stream(ext))
                .unwrap_or_else(|| panic!("{name} must take the bit-perfect path"));
            assert_eq!((src.sr, src.ch, src.bits), (sr, 2, bits), "{name} format");
            let ours = decode_all(&mut src);
            assert_eq!(ours.len(), reference.len(), "{name} length");
            let first_diff = ours.iter().zip(&reference).position(|(a, b)| a != b);
            assert_eq!(first_diff, None, "{name} differs from ffmpeg");
            assert!(
                ours.iter().all(|s| s & low_bits_mask(bits) == 0),
                "{name} has bits below {bits}"
            );
            if ext == "flac" {
                assert_eq!(
                    src.finish_checksum(),
                    Some(true),
                    "{name} MD5 must match STREAMINFO"
                );
            }

            // Seek to an arbitrary sample and compare the rest.
            let target = sr as usize * 1234 / 1000;
            let mut src = open_src(p, &test_stream(ext)).unwrap();
            src.seek_to(target as f64 / sr as f64).unwrap();
            let rest = decode_all(&mut src);
            assert_eq!(
                rest.len(),
                reference.len() - target * 2,
                "{name} seek length"
            );
            assert!(
                rest == reference[target * 2..],
                "{name} seek must be sample-exact"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn neighbouring_clips_join_bit_perfectly() {
        let path = std::env::temp_dir().join(format!("amlight_bp_clip_{}.wav", std::process::id()));
        std::fs::write(&path, crate::local_media::numbered_test_wav()).unwrap();
        let read = |clip: Option<AudioClip>, from: f64| {
            let stream = ResolvedAudioStream { clip, ..Default::default() };
            let mut src = open_src(path.to_str().unwrap(), &stream).expect("lossless source");
            if let Some(clip) = clip {
                assert!((src.dur_sec - clip.duration_sec()).abs() < 1e-6);
            }
            if from > 0.0 {
                assert!((src.seek_to(from).unwrap() - from).abs() < 1e-4);
            }
            let (mut all, mut buf) = (Vec::new(), Vec::new());
            while let DecodedChunk::Data = src.next_chunk(&mut buf).unwrap() {
                all.extend_from_slice(&buf);
            }
            all
        };
        let cuts = [0.0f64, 1.0 + 1.0 / 75.0, 2.0 + 74.0 / 75.0];
        let clip = |i: usize| AudioClip {
            start_sec: cuts[i],
            end_sec: cuts.get(i + 1).copied(),
            file_dur_sec: 3.0,
        };
        let whole = read(None, 0.0);
        let joined: Vec<i32> = (0..cuts.len()).flat_map(|i| read(Some(clip(i)), 0.0)).collect();
        assert_eq!(joined.len(), whole.len());
        assert!(joined == whole);

        let end = (cuts[2] * 44_100.0).round() as usize * 2;
        let tail = read(Some(clip(1)), 1.0);
        assert!(!tail.is_empty() && whole[..end].ends_with(&tail));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn init_error_classifier_treats_endpoint_create_and_invalid_period_as_unsupported() {
        let ep_err = windows::core::Error::from_hresult(AUDCLNT_E_ENDPOINT_CREATE_FAILED);
        assert!(matches!(classify_init_error(&ep_err), InitOutcome::Unsupported));

        let period_err = windows::core::Error::from_hresult(AUDCLNT_E_INVALID_DEVICE_PERIOD_HR);
        assert!(matches!(
            classify_init_error(&period_err),
            InitOutcome::Unsupported
        ));

        let busy_err = windows::core::Error::from_hresult(AUDCLNT_E_DEVICE_IN_USE);
        assert!(matches!(classify_init_error(&busy_err), InitOutcome::Busy));
    }

    #[test]
    fn mono_to_dual_mono_duplicates_every_sample_bit_identically() {
        let mut samples = vec![0x1234_5600i32, -0x7654_3200i32, 0, i32::MIN];
        expand_mono_to_dual_mono(&mut samples);
        assert_eq!(
            samples,
            vec![
                0x1234_5600,
                0x1234_5600,
                -0x7654_3200,
                -0x7654_3200,
                0,
                0,
                i32::MIN,
                i32::MIN,
            ]
        );
    }

    #[test]
    fn exclusive_client_guard_blocks_until_last_stream_drops() {
        assert!(!super::has_active_exclusive_client());
        let g1 = super::ExclusiveClientGuard::acquire();
        let g2 = super::ExclusiveClientGuard::acquire();
        assert!(super::has_active_exclusive_client());
        assert!(!super::wait_until_exclusive_released(Duration::from_millis(15)));
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(25));
            drop(g1);
            thread::sleep(Duration::from_millis(25));
            drop(g2);
        });
        assert!(super::wait_until_exclusive_released(Duration::from_millis(500)));
        assert!(!super::has_active_exclusive_client());
        handle.join().unwrap();
    }

    #[test]
    fn bitperfect_gain_ramp_is_bypassed_at_unity_and_glides_smoothly() {
        let mut ramp = BitPerfectGainRamp::new(None);
        assert!(ramp.is_unity_steady());

        ramp.set_target(Some(0.25), 48_000);
        assert!(!ramp.is_unity_steady());
        let mut prev = 1.0f64;
        let mut max_step = 0.0f64;
        for _ in 0..700 {
            let cur = ramp.next_frame();
            max_step = max_step.max((cur - prev).abs());
            prev = cur;
        }
        assert!(max_step < 0.002, "max_step={max_step}");
        assert!((prev - 0.25).abs() < 1e-6);

        ramp.set_target(None, 48_000);
        for _ in 0..700 {
            let _ = ramp.next_frame();
        }
        assert!(ramp.is_unity_steady());
    }
}
