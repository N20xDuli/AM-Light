//! Pure-Rust streaming WAV / RF64 decoder for local files and loopback Range streams.
//!
//! Handles standard RIFF/WAVE and 64-bit RF64 (`ds64` chunk) files of arbitrary size (600 MB,
//! 2 GB, 20 GB+) using constant memory (~256 KiB read buffer), `u64` chunk walking (skipping
//! arbitrarily large metadata/junk chunks before `fmt ` or `data`), O(1) frame-aligned seeking,
//! and PCM (8/16/24/32-bit LE), IEEE Float (32/64-bit LE), and `WAVE_FORMAT_EXTENSIBLE`.

use crate::backends::AudioClip;
use crate::ogg_decoder::{is_http_url, LoopbackHttpRangeMediaSource, OggReadChunk};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const WAVE_FORMAT_PCM: u16 = 0x0001;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

const KSDATAFORMAT_SUBTYPE_PCM: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b,
    0x71,
];
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: [u8; 16] = [
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b,
    0x71,
];

const MAX_CHUNKS: usize = 2048;
const STREAM_BUF_BYTES: usize = 256 * 1024;
const DECODE_CHUNK_FRAMES: usize = 4096;

/// Trait combining `Read + Seek` for dynamic streaming sources (files, HTTP Range, tests).
pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

/// Sample encoding inside a parsed WAV/RF64 `data` chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavSampleEncoding {
    PcmU8,
    PcmI16,
    PcmI24,
    PcmI32,
    Float32,
    Float64,
}

impl WavSampleEncoding {
    #[inline]
    pub const fn bytes_per_sample(self) -> usize {
        match self {
            Self::PcmU8 => 1,
            Self::PcmI16 => 2,
            Self::PcmI24 => 3,
            Self::PcmI32 | Self::Float32 => 4,
            Self::Float64 => 8,
        }
    }
}

/// Failure category returned when opening a WAV/RF64 stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WavOpenError {
    /// Container is valid WAV/RF64 but uses a compressed/unsupported encoding (e.g. ADPCM);
    /// callers should fall back to Symphonia or Media Foundation.
    UnsupportedFormat(String),
    /// Container could not be opened or parsed.
    Failed(String),
}

impl std::fmt::Display for WavOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedFormat(s) | Self::Failed(s) => f.write_str(s),
        }
    }
}

/// Returns `true` when either `file_ext` or `source_url_or_path` identifies a WAV/RF64 container.
pub fn is_wav_extension_or_ext(source_url_or_path: &str, file_ext: &str) -> bool {
    let ext = file_ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if matches!(ext.as_str(), "wav" | "wave" | "rf64") {
        return true;
    }
    let trimmed = source_url_or_path.trim();
    let clean = if is_http_url(trimmed) {
        trimmed.split(['?', '#']).next().unwrap_or(trimmed)
    } else {
        trimmed
    };
    Path::new(clean)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            e.eq_ignore_ascii_case("wav")
                || e.eq_ignore_ascii_case("wave")
                || e.eq_ignore_ascii_case("rf64")
        })
}

/// Peeks the first 12 bytes of a local file and returns `true` iff it begins with `RIFF....WAVE`
/// or `RF64....WAVE`.
pub fn is_wav_magic_file(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 12];
    f.read_exact(&mut magic).is_ok()
        && (&magic[..4] == b"RIFF" || &magic[..4] == b"RF64")
        && &magic[8..12] == b"WAVE"
}

/// Parses `(sample_rate, channels, valid_bits_per_sample)` by seeking across arbitrary leading
/// chunks in a local WAV/RF64 file (handles metadata/JUNK blocks larger than 4 KiB).
pub fn parse_wav_fmt_from_file(path: &Path) -> Option<(u32, u16, u16)> {
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok().map(|m| m.len());
    let header = parse_wav_header(&mut f, file_len).ok()?;
    Some((
        header.sample_rate,
        header.channels as u16,
        header.valid_bits_per_sample,
    ))
}

#[derive(Clone, Debug)]
struct ParsedWavHeader {
    encoding: WavSampleEncoding,
    sample_rate: u32,
    channels: usize,
    valid_bits_per_sample: u16,
    block_align: u64,
    data_start: u64,
    data_bytes: u64,
    ch_positions: Vec<u32>,
}

fn mask_to_positions(mask: u32) -> Vec<u32> {
    if mask == 0 {
        return Vec::new();
    }
    (0..32)
        .map(|b| 1u32 << b)
        .filter(|bit| (mask & *bit) != 0)
        .collect()
}

fn parse_wav_fmt_chunk(fmt: &[u8]) -> Result<(WavSampleEncoding, u32, usize, u16, u64, Vec<u32>), WavOpenError> {
    if fmt.len() < 16 {
        return Err(WavOpenError::Failed("WAV fmt 块过短".to_string()));
    }
    let audio_fmt = u16::from_le_bytes([fmt[0], fmt[1]]);
    let channels = u16::from_le_bytes([fmt[2], fmt[3]]) as usize;
    let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    let block_align = u16::from_le_bytes([fmt[12], fmt[13]]) as u64;
    let container_bps = u16::from_le_bytes([fmt[14], fmt[15]]);

    if channels == 0 || sample_rate < 1000 {
        return Err(WavOpenError::Failed(format!(
            "无效的 WAV 参数: sr={sample_rate} ch={channels}"
        )));
    }

    let (is_float, valid_bps, ch_mask) = match audio_fmt {
        WAVE_FORMAT_PCM => (false, container_bps, 0u32),
        WAVE_FORMAT_IEEE_FLOAT => (true, container_bps, 0u32),
        WAVE_FORMAT_EXTENSIBLE if fmt.len() >= 40 => {
            let valid = u16::from_le_bytes([fmt[18], fmt[19]]);
            let ch_mask = u32::from_le_bytes([fmt[20], fmt[21], fmt[22], fmt[23]]);
            let subfmt = &fmt[24..40];
            let is_float = if subfmt == KSDATAFORMAT_SUBTYPE_PCM {
                false
            } else if subfmt == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                true
            } else {
                return Err(WavOpenError::UnsupportedFormat(
                    "不支持的 WAVE_FORMAT_EXTENSIBLE 子格式".to_string(),
                ));
            };
            let eff_bps = if valid > 0 && valid <= container_bps {
                valid
            } else {
                container_bps
            };
            (is_float, eff_bps, ch_mask)
        }
        other => {
            return Err(WavOpenError::UnsupportedFormat(format!(
                "不支持的 WAV 编码标签: 0x{other:04X}"
            )));
        }
    };

    let encoding = match (is_float, container_bps) {
        (false, 8) => WavSampleEncoding::PcmU8,
        (false, 16) => WavSampleEncoding::PcmI16,
        (false, 24) => WavSampleEncoding::PcmI24,
        (false, 32) => WavSampleEncoding::PcmI32,
        (true, 32) => WavSampleEncoding::Float32,
        (true, 64) => WavSampleEncoding::Float64,
        _ => {
            return Err(WavOpenError::UnsupportedFormat(format!(
                "不支持的 WAV 位深: {}bit (float={is_float})",
                container_bps
            )));
        }
    };

    let expected_align = (channels as u64).saturating_mul(encoding.bytes_per_sample() as u64);
    let eff_align = if block_align >= expected_align {
        block_align
    } else {
        expected_align
    };
    if eff_align == 0 {
        return Err(WavOpenError::Failed("WAV block_align 为 0".to_string()));
    }

    Ok((
        encoding,
        sample_rate,
        channels,
        valid_bps.max(8),
        eff_align,
        mask_to_positions(ch_mask),
    ))
}

fn parse_wav_header<R: Read + Seek>(
    reader: &mut R,
    known_file_len: Option<u64>,
) -> Result<ParsedWavHeader, WavOpenError> {
    let file_len = match known_file_len {
        Some(n) => Some(n),
        None => reader.seek(SeekFrom::End(0)).ok(),
    };
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|e| WavOpenError::Failed(format!("定位 WAV 文件头失败: {e}")))?;

    let mut hdr = [0u8; 12];
    reader
        .read_exact(&mut hdr)
        .map_err(|e| WavOpenError::Failed(format!("读取 WAV 文件头失败: {e}")))?;
    let is_rf64 = match &hdr[0..4] {
        b"RIFF" => false,
        b"RF64" => true,
        _ => return Err(WavOpenError::Failed("不是有效的 RIFF/RF64 文件".to_string())),
    };
    if &hdr[8..12] != b"WAVE" {
        return Err(WavOpenError::Failed("不是有效的 WAVE 容器".to_string()));
    }

    let mut ds64_data_size: Option<u64> = None;
    let mut parsed_fmt: Option<(WavSampleEncoding, u32, usize, u16, u64, Vec<u32>)> = None;
    let mut data_info: Option<(u64, u32)> = None;
    let mut pos = 12u64;

    for _ in 0..MAX_CHUNKS {
        if let Some(total) = file_len {
            if pos.saturating_add(8) > total {
                break;
            }
        }
        if reader.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut chdr = [0u8; 8];
        if reader.read_exact(&mut chdr).is_err() {
            break;
        }
        let cid = [chdr[0], chdr[1], chdr[2], chdr[3]];
        let csize_u32 = u32::from_le_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]);
        let payload_pos = pos.saturating_add(8);

        let mut advance_size = csize_u32 as u64;
        match &cid {
            b"ds64" if csize_u32 >= 28 => {
                let mut ds = [0u8; 28];
                if reader.read_exact(&mut ds).is_ok() {
                    let data_sz = u64::from_le_bytes([
                        ds[8], ds[9], ds[10], ds[11], ds[12], ds[13], ds[14], ds[15],
                    ]);
                    ds64_data_size = Some(data_sz);
                }
            }
            b"fmt " if (16..=4096).contains(&csize_u32) => {
                let mut fmt_buf = vec![0u8; csize_u32 as usize];
                reader
                    .read_exact(&mut fmt_buf)
                    .map_err(|e| WavOpenError::Failed(format!("读取 WAV fmt 块失败: {e}")))?;
                parsed_fmt = Some(parse_wav_fmt_chunk(&fmt_buf)?);
            }
            b"data" => {
                data_info = Some((payload_pos, csize_u32));
                if is_rf64 && csize_u32 == u32::MAX {
                    if let Some(ds) = ds64_data_size {
                        advance_size = ds;
                    } else if parsed_fmt.is_some() {
                        break;
                    }
                }
                if parsed_fmt.is_some() {
                    break;
                }
            }
            _ => {}
        }

        let padded = advance_size.saturating_add(advance_size & 1);
        let next_pos = payload_pos.saturating_add(padded);
        if next_pos <= pos {
            break;
        }
        pos = next_pos;
        // Stop early once we have both `fmt ` and `data` (and `ds64` if RF64).
        if parsed_fmt.is_some() && data_info.is_some() && (!is_rf64 || ds64_data_size.is_some()) {
            break;
        }
    }

    let (encoding, sample_rate, channels, valid_bits_per_sample, block_align, ch_positions) =
        parsed_fmt.ok_or_else(|| WavOpenError::Failed("WAV 文件缺少 fmt 块".to_string()))?;
    let (data_start, raw_data_u32) =
        data_info.ok_or_else(|| WavOpenError::Failed("WAV 文件缺少 data 块".to_string()))?;

    let avail_after_data = file_len.map(|total| total.saturating_sub(data_start));
    let mut data_bytes = if is_rf64 && raw_data_u32 == u32::MAX {
        ds64_data_size
            .filter(|&n| n > 0)
            .or(avail_after_data)
            .unwrap_or(0)
    } else if raw_data_u32 == 0 || raw_data_u32 == u32::MAX {
        avail_after_data.unwrap_or(0)
    } else {
        raw_data_u32 as u64
    };
    if let Some(avail) = avail_after_data {
        if data_bytes > avail {
            data_bytes = avail;
        }
    }
    data_bytes -= data_bytes % block_align;
    if data_bytes == 0 {
        return Err(WavOpenError::Failed("WAV data 块为空".to_string()));
    }

    Ok(ParsedWavHeader {
        encoding,
        sample_rate,
        channels,
        valid_bits_per_sample,
        block_align,
        data_start,
        data_bytes,
        ch_positions,
    })
}

/// Appends the `ch` samples at the start of every `align`-byte frame of `raw` to `out`.
fn decode_frames(
    encoding: WavSampleEncoding,
    raw: &[u8],
    align: usize,
    ch: usize,
    out: &mut Vec<f32>,
) {
    fn each<const N: usize>(
        raw: &[u8],
        align: usize,
        ch: usize,
        out: &mut Vec<f32>,
        sample: impl Fn([u8; N]) -> f32,
    ) {
        for frame in raw.chunks_exact(align) {
            let (samples, _) = frame[..ch * N].as_chunks::<N>();
            out.extend(samples.iter().map(|b| sample(*b)));
        }
    }
    match encoding {
        WavSampleEncoding::PcmU8 => {
            each(raw, align, ch, out, |[b]| (f32::from(b) - 128.0) / 128.0)
        }
        WavSampleEncoding::PcmI16 => {
            each(raw, align, ch, out, |b| f32::from(i16::from_le_bytes(b)) / 32_768.0)
        }
        WavSampleEncoding::PcmI24 => each(raw, align, ch, out, |[a, b, c]| {
            (i32::from_le_bytes([0, a, b, c]) >> 8) as f32 / 8_388_608.0
        }),
        WavSampleEncoding::PcmI32 => {
            each(raw, align, ch, out, |b| i32::from_le_bytes(b) as f32 / 2_147_483_648.0)
        }
        WavSampleEncoding::Float32 => {
            each(raw, align, ch, out, |b| f32::from_le_bytes(b).clamp(-1.0, 1.0))
        }
        WavSampleEncoding::Float64 => {
            each(raw, align, ch, out, |b| f64::from_le_bytes(b).clamp(-1.0, 1.0) as f32)
        }
    }
}

/// Wrapper implementing `Read + Seek` over [`LoopbackHttpRangeMediaSource`].
struct RangeSourceReader {
    inner: LoopbackHttpRangeMediaSource,
}

impl Read for RangeSourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Seek for RangeSourceReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Pure-Rust streaming WAV / RF64 reader compatible with `native_player`'s WASAPI pipeline.
pub struct WavAudioReader {
    reader: Box<dyn ReadSeek>,
    encoding: WavSampleEncoding,
    block_align: u64,
    data_start: u64,
    data_bytes: u64,
    total_frames: u64,
    cursor_frame: u64,
    raw_buf: Vec<u8>,
    pub src_sr: u32,
    pub src_ch: usize,
    pub src_ch_positions: Vec<u32>,
    pub native_sr: u32,
    pub native_ch: u16,
    pub native_bps: Option<u16>,
    pub file_dur_sec: f64,
    clip: Option<AudioClip>,
}

impl WavAudioReader {
    /// Opens a local WAV/RF64 file or loopback HTTP Range stream URL.
    pub fn open(source_url_or_path: &str, _file_ext_hint: &str) -> Result<Self, WavOpenError> {
        let trimmed = source_url_or_path.trim();
        if is_http_url(trimmed) {
            let source = LoopbackHttpRangeMediaSource::open(trimmed)
                .map_err(WavOpenError::Failed)?;
            let total_len = symphonia::core::io::MediaSource::byte_len(&source);
            Self::from_reader(Box::new(RangeSourceReader { inner: source }), total_len)
        } else {
            let file = File::open(trimmed)
                .map_err(|e| WavOpenError::Failed(format!("无法打开 WAV 音频文件 ({trimmed}): {e}")))?;
            let file_len = file.metadata().ok().map(|m| m.len());
            Self::from_reader(Box::new(file), file_len)
        }
    }

    /// Opens a WAV/RF64 stream from any `Read + Seek` source without loading audio into RAM.
    pub fn from_reader(
        mut reader: Box<dyn ReadSeek>,
        known_file_len: Option<u64>,
    ) -> Result<Self, WavOpenError> {
        let hdr = parse_wav_header(&mut reader, known_file_len)?;
        reader
            .seek(SeekFrom::Start(hdr.data_start))
            .map_err(|e| WavOpenError::Failed(format!("定位 WAV data 块失败: {e}")))?;
        let total_frames = hdr.data_bytes / hdr.block_align;
        let file_dur_sec = (total_frames as f64) / (hdr.sample_rate as f64);
        let max_chunk_bytes = (DECODE_CHUNK_FRAMES as u64)
            .saturating_mul(hdr.block_align)
            .min(STREAM_BUF_BYTES as u64) as usize;
        let buf_cap = max_chunk_bytes.max(hdr.block_align as usize);

        Ok(Self {
            reader,
            encoding: hdr.encoding,
            block_align: hdr.block_align,
            data_start: hdr.data_start,
            data_bytes: hdr.data_bytes,
            total_frames,
            cursor_frame: 0,
            raw_buf: vec![0u8; buf_cap],
            src_sr: hdr.sample_rate,
            src_ch: hdr.channels,
            src_ch_positions: hdr.ch_positions,
            native_sr: hdr.sample_rate,
            native_ch: hdr.channels.min(u16::MAX as usize) as u16,
            native_bps: Some(hdr.valid_bits_per_sample),
            file_dur_sec: if file_dur_sec.is_finite() {
                file_dur_sec.max(0.0)
            } else {
                0.0
            },
            clip: None,
        })
    }

    /// Limits playback and seeking to one CUE segment within the WAV file.
    pub fn with_clip(mut self, clip: AudioClip) -> Result<Self, String> {
        self.file_dur_sec = AudioClip {
            file_dur_sec: if self.file_dur_sec > 0.1 {
                self.file_dur_sec
            } else {
                clip.file_dur_sec
            },
            ..clip
        }
        .duration_sec();
        self.clip = Some(clip);
        self.seek_to(0.0)?;
        Ok(self)
    }

    /// O(1) frame-aligned seek using 64-bit byte offsets (safe for multi-GB WAV/RF64 files).
    pub fn seek_to(&mut self, target_sec: f64) -> Result<(), String> {
        let rel = if target_sec.is_finite() {
            target_sec.max(0.0)
        } else {
            0.0
        };
        let abs_sec = rel + self.clip.map_or(0.0, |c| c.start_sec);
        let target_frame = ((abs_sec * self.src_sr as f64).round() as u64).min(self.total_frames);
        let byte_off = target_frame
            .checked_mul(self.block_align)
            .and_then(|d| self.data_start.checked_add(d))
            .ok_or_else(|| "WAV 定位偏移溢出".to_string())?;
        self.reader
            .seek(SeekFrom::Start(byte_off))
            .map_err(|e| format!("WAV 定位失败 ({abs_sec:.2}s): {e}"))?;
        self.cursor_frame = target_frame;
        Ok(())
    }

    /// Streams the next chunk of interleaved `f32` PCM samples into `out`.
    pub fn read_interleaved_f32(&mut self, out: &mut Vec<f32>) -> Result<OggReadChunk, String> {
        let end_frame = match self.clip {
            Some(c) => c
                .end_sec
                .map(|s| ((s * self.src_sr as f64).round() as u64).min(self.total_frames))
                .unwrap_or(self.total_frames),
            None => self.total_frames,
        };
        if self.cursor_frame >= end_frame {
            return Ok(OggReadChunk::EndOfStream);
        }

        let frames_left = end_frame - self.cursor_frame;
        let max_buf_frames = (self.raw_buf.len() as u64) / self.block_align.max(1);
        let want_frames = frames_left.min(max_buf_frames.max(1)) as usize;
        let want_bytes = (want_frames as u64)
            .saturating_mul(self.block_align)
            .min(self.data_bytes.saturating_sub(self.cursor_frame * self.block_align))
            as usize;

        let mut got = 0usize;
        while got < want_bytes {
            match self.reader.read(&mut self.raw_buf[got..want_bytes]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    // Half a frame may be gone: the next read must start at a whole one again.
                    let at = self.data_start + self.cursor_frame * self.block_align;
                    let _ = self.reader.seek(SeekFrom::Start(at));
                    return Err(format!("读取 WAV 音频数据失败: {e}"));
                }
            }
        }
        let align = self.block_align as usize;
        let frames = got / align;
        if frames == 0 {
            self.cursor_frame = end_frame;
            return Ok(OggReadChunk::EndOfStream);
        }

        let start_frame = self.cursor_frame;
        self.cursor_frame = self.cursor_frame.saturating_add(frames as u64);

        let ch = self.src_ch;
        out.clear();
        out.reserve(frames * ch);
        decode_frames(self.encoding, &self.raw_buf[..frames * align], align, ch, out);

        let abs_sec = (start_frame as f64) / (self.src_sr as f64);
        let rel_sec = (abs_sec - self.clip.map_or(0.0, |c| c.start_sec)).max(0.0);
        Ok(OggReadChunk::Data {
            frames,
            src_sr: self.src_sr,
            src_ch: ch,
            sample_start_sec: rel_sec,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn build_riff_wav(fmt_payload: &[u8], data: &[u8], junk_len: usize) -> Vec<u8> {
        let mut body = Vec::new();
        if junk_len > 0 {
            body.extend_from_slice(b"JUNK");
            body.extend_from_slice(&(junk_len as u32).to_le_bytes());
            body.resize(body.len() + junk_len + (junk_len & 1), 0);
        }
        body.extend_from_slice(b"fmt ");
        body.extend_from_slice(&(fmt_payload.len() as u32).to_le_bytes());
        body.extend_from_slice(fmt_payload);
        if fmt_payload.len() & 1 == 1 {
            body.push(0);
        }
        body.extend_from_slice(b"data");
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(data);
        if data.len() & 1 == 1 {
            body.push(0);
        }
        let mut out = Vec::with_capacity(12 + body.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((4 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(&body);
        out
    }

    fn make_pcm_fmt(tag: u16, sr: u32, ch: u16, bps: u16) -> Vec<u8> {
        let align = ch * (bps / 8);
        let br = sr * align as u32;
        let mut v = Vec::with_capacity(16);
        v.extend_from_slice(&tag.to_le_bytes());
        v.extend_from_slice(&ch.to_le_bytes());
        v.extend_from_slice(&sr.to_le_bytes());
        v.extend_from_slice(&br.to_le_bytes());
        v.extend_from_slice(&align.to_le_bytes());
        v.extend_from_slice(&bps.to_le_bytes());
        v
    }

    /// Fails once after `ok_bytes` bytes, as a stream does whose connection breaks off.
    struct BreaksOnce {
        inner: Cursor<Vec<u8>>,
        ok_bytes: usize,
        broken: bool,
    }

    impl Read for BreaksOnce {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.ok_bytes == 0 && !self.broken {
                self.broken = true;
                return Err(io::Error::other("connection lost"));
            }
            let n = if self.broken { buf.len() } else { buf.len().min(self.ok_bytes) };
            let n = self.inner.read(&mut buf[..n])?;
            self.ok_bytes = self.ok_bytes.saturating_sub(n);
            Ok(n)
        }
    }

    impl Seek for BreaksOnce {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    #[test]
    fn a_read_that_breaks_off_inside_a_frame_is_repeated_from_a_whole_one() {
        let frames = 6000i32;
        let mut data = Vec::new();
        for i in 0..frames * 2 {
            data.extend_from_slice(&(i * 256).to_le_bytes()[..3]);
        }
        let wav = build_riff_wav(&make_pcm_fmt(WAVE_FORMAT_PCM, 96_000, 2, 24), &data, 0);
        let len = wav.len() as u64;
        let source = BreaksOnce { inner: Cursor::new(wav), ok_bytes: 44 + 4096 * 6 + 1000, broken: false };
        let mut reader = WavAudioReader::from_reader(Box::new(source), Some(len)).expect("open");
        let (mut out, mut all, mut errors) = (Vec::new(), Vec::new(), 0);
        loop {
            match reader.read_interleaved_f32(&mut out) {
                Ok(OggReadChunk::Data { sample_start_sec, .. }) => {
                    let at = (sample_start_sec * 96_000.0).round() as usize * 2;
                    assert_eq!(at, all.len());
                    all.extend_from_slice(&out);
                }
                Ok(_) => break,
                Err(_) => errors += 1,
            }
        }
        assert_eq!(errors, 1);
        let want: Vec<f32> = (0..frames * 2).map(|i| (i * 256) as f32 / 8_388_608.0).collect();
        assert_eq!(all, want);
    }

    #[test]
    fn decodes_pcm_24bit_float32_float64_and_extensible_with_large_leading_junk() {
        // 24-bit stereo PCM preceded by 12 KB JUNK chunk (> 4 KB header probe window)
        let mut pcm24 = Vec::new();
        for _ in 0..1024 {
            // +0.5 in 24-bit LE = 0x400000
            pcm24.extend_from_slice(&[0x00, 0x00, 0x40, 0x00, 0x00, 0xC0]);
        }
        let wav = build_riff_wav(&make_pcm_fmt(WAVE_FORMAT_PCM, 96_000, 2, 24), &pcm24, 12_288);
        let mut r = WavAudioReader::from_reader(Box::new(Cursor::new(wav.clone())), Some(wav.len() as u64)).unwrap();
        assert_eq!(r.src_sr, 96_000);
        assert_eq!(r.src_ch, 2);
        assert_eq!(r.native_bps, Some(24));
        let mut out = Vec::new();
        match r.read_interleaved_f32(&mut out).unwrap() {
            OggReadChunk::Data { frames, .. } => {
                assert_eq!(frames, 1024);
                assert!((out[0] - 0.5).abs() < 1e-4, "left={}", out[0]);
                assert!((out[1] + 0.5).abs() < 1e-4, "right={}", out[1]);
            }
            other => panic!("unexpected chunk: {other:?}"),
        }
        assert_eq!(r.read_interleaved_f32(&mut out).unwrap(), OggReadChunk::EndOfStream);

        // 32-bit float
        let mut f32_bytes = Vec::new();
        for _ in 0..64 {
            f32_bytes.extend_from_slice(&0.25f32.to_le_bytes());
            f32_bytes.extend_from_slice(&(-0.75f32).to_le_bytes());
        }
        let w32 = build_riff_wav(&make_pcm_fmt(WAVE_FORMAT_IEEE_FLOAT, 48_000, 2, 32), &f32_bytes, 0);
        let mut r32 = WavAudioReader::from_reader(Box::new(Cursor::new(w32)), None).unwrap();
        assert!(matches!(r32.read_interleaved_f32(&mut out).unwrap(), OggReadChunk::Data { frames: 64, .. }));
        assert!((out[0] - 0.25).abs() < 1e-6 && (out[1] + 0.75).abs() < 1e-6);

        // 64-bit float
        let mut f64_bytes = Vec::new();
        for _ in 0..16 {
            f64_bytes.extend_from_slice(&(-0.5f64).to_le_bytes());
        }
        let w64 = build_riff_wav(&make_pcm_fmt(WAVE_FORMAT_IEEE_FLOAT, 44_100, 1, 64), &f64_bytes, 0);
        let mut r64 = WavAudioReader::from_reader(Box::new(Cursor::new(w64)), None).unwrap();
        assert!(matches!(r64.read_interleaved_f32(&mut out).unwrap(), OggReadChunk::Data { frames: 16, .. }));
        assert!((out[0] + 0.5).abs() < 1e-6);

        // WAVE_FORMAT_EXTENSIBLE 24-bit stereo with FL/FR mask
        let mut ext_fmt = make_pcm_fmt(WAVE_FORMAT_EXTENSIBLE, 192_000, 2, 24);
        ext_fmt.extend_from_slice(&22u16.to_le_bytes()); // cbSize
        ext_fmt.extend_from_slice(&24u16.to_le_bytes()); // wValidBitsPerSample
        ext_fmt.extend_from_slice(&0x3u32.to_le_bytes()); // FL | FR
        ext_fmt.extend_from_slice(&KSDATAFORMAT_SUBTYPE_PCM);
        let wext = build_riff_wav(&ext_fmt, &pcm24, 0);
        let rext = WavAudioReader::from_reader(Box::new(Cursor::new(wext)), None).unwrap();
        assert_eq!(rext.src_sr, 192_000);
        assert_eq!(rext.native_bps, Some(24));
        assert_eq!(rext.src_ch_positions, vec![0x1, 0x2]);
    }

    /// Virtual RF64 WAV source simulating arbitrarily huge (700 MB / 4.5 GB) files with 0 RAM.
    struct VirtualRf64Wav {
        header: Vec<u8>,
        total_len: u64,
        pos: u64,
    }

    impl VirtualRf64Wav {
        fn new(data_size: u64, sr: u32, ch: u16, bps: u16) -> Self {
            let fmt = make_pcm_fmt(WAVE_FORMAT_PCM, sr, ch, bps);
            let mut header = Vec::new();
            header.extend_from_slice(b"RF64");
            header.extend_from_slice(&u32::MAX.to_le_bytes());
            header.extend_from_slice(b"WAVE");
            // ds64 chunk (28 bytes)
            header.extend_from_slice(b"ds64");
            header.extend_from_slice(&28u32.to_le_bytes());
            let riff_sz64 = 4u64 + 36 + (8 + fmt.len() as u64) + 8 + data_size;
            header.extend_from_slice(&riff_sz64.to_le_bytes());
            header.extend_from_slice(&data_size.to_le_bytes());
            let align = (ch * (bps / 8)) as u64;
            header.extend_from_slice(&(data_size / align).to_le_bytes());
            header.extend_from_slice(&0u32.to_le_bytes());
            // fmt chunk
            header.extend_from_slice(b"fmt ");
            header.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
            header.extend_from_slice(&fmt);
            // data chunk header with 0xFFFFFFFF placeholder (size lives in ds64)
            header.extend_from_slice(b"data");
            header.extend_from_slice(&u32::MAX.to_le_bytes());
            let total_len = header.len() as u64 + data_size;
            Self {
                header,
                total_len,
                pos: 0,
            }
        }
    }

    impl Read for VirtualRf64Wav {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.pos >= self.total_len {
                return Ok(0);
            }
            let hlen = self.header.len() as u64;
            let rem = (self.total_len - self.pos).min(buf.len() as u64) as usize;
            if self.pos < hlen {
                let htake = ((hlen - self.pos) as usize).min(rem);
                let start = self.pos as usize;
                buf[..htake].copy_from_slice(&self.header[start..start + htake]);
                self.pos += htake as u64;
                return Ok(htake);
            }
            // Synthesize deterministic 16-bit LE pattern (+16384 = +0.5) inside virtual PCM region.
            let data_off = self.pos - hlen;
            for (i, b) in buf[..rem].iter_mut().enumerate() {
                let idx = (data_off + i as u64) & 1;
                *b = if idx == 0 { 0x00 } else { 0x40 };
            }
            self.pos += rem as u64;
            Ok(rem)
        }
    }

    impl Seek for VirtualRf64Wav {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            let next = match pos {
                SeekFrom::Start(n) => n as i128,
                SeekFrom::Current(d) => self.pos as i128 + d as i128,
                SeekFrom::End(d) => self.total_len as i128 + d as i128,
            };
            if next < 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "negative seek"));
            }
            self.pos = (next as u64).min(self.total_len);
            Ok(self.pos)
        }
    }

    #[test]
    fn streams_and_seeks_700mb_and_4_5gb_rf64_wav_with_constant_memory() {
        for data_bytes in [700u64 * 1024 * 1024, 4600u64 * 1024 * 1024] {
            let sr = 192_000u32;
            let ch = 2u16;
            let align = 4u64;
            let aligned_data = data_bytes - (data_bytes % align);
            let src = VirtualRf64Wav::new(aligned_data, sr, ch, 16);
            let total = src.total_len;
            let mut reader = WavAudioReader::from_reader(Box::new(src), Some(total)).unwrap();
            let expected_dur = (aligned_data / align) as f64 / sr as f64;
            assert!((reader.file_dur_sec - expected_dur).abs() < 0.01);

            // Seek well past 650 MB (or >4.2 GB) and verify exact sample value & timestamp.
            let target_sec = expected_dur * 0.94;
            reader.seek_to(target_sec).unwrap();
            let mut out = Vec::new();
            match reader.read_interleaved_f32(&mut out).unwrap() {
                OggReadChunk::Data {
                    frames,
                    sample_start_sec,
                    ..
                } => {
                    assert!(frames > 0);
                    assert!((sample_start_sec - target_sec).abs() < 0.02);
                    assert!((out[0] - 0.5).abs() < 1e-4);
                }
                other => panic!("unexpected chunk: {other:?}"),
            }

            // Seek past end reaches clean EndOfStream.
            reader.seek_to(expected_dur + 10.0).unwrap();
            assert_eq!(reader.read_interleaved_f32(&mut out).unwrap(), OggReadChunk::EndOfStream);
        }
    }

    #[test]
    fn honors_cue_clip_bounds_on_wav() {
        let mut pcm16 = Vec::new();
        for _ in 0..44_100 {
            pcm16.extend_from_slice(&8192i16.to_le_bytes());
        }
        let wav = build_riff_wav(&make_pcm_fmt(WAVE_FORMAT_PCM, 44_100, 1, 16), &pcm16, 0);
        let mut r = WavAudioReader::from_reader(Box::new(Cursor::new(wav)), None)
            .unwrap()
            .with_clip(AudioClip {
                start_sec: 0.25,
                end_sec: Some(0.50),
                file_dur_sec: 1.0,
            })
            .unwrap();
        assert!((r.file_dur_sec - 0.25).abs() < 1e-3);
        let mut total_frames = 0usize;
        let mut out = Vec::new();
        loop {
            match r.read_interleaved_f32(&mut out).unwrap() {
                OggReadChunk::Data { frames, .. } => total_frames += frames,
                OggReadChunk::EndOfStream => break,
                _ => {}
            }
        }
        assert_eq!(total_frames, 11_025);
    }
}
