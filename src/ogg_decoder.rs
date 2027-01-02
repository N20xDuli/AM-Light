//! Built-in pure-Rust OGG container demuxer & decoder (Vorbis, Opus, FLAC-in-Ogg).
//!
//! Classic Win32 Media Foundation (`MFCreateSourceReaderFromURL`) only discovers `.ogg`
//! containers registered under `HKLM\SOFTWARE\Microsoft\Windows Media Foundation\ByteStreamHandlers\.ogg`.
//! Installing Microsoft Store's MSIX "Web Media Extensions" does NOT register that classic Win32
//! key, causing `MF_E_UNSUPPORTED_BYTESTREAM_TYPE` (`0xC00D36C4`) on Windows 10/11.
//!
//! Decoding OGG/OGA/Opus natively in pure Rust via `symphonia` + `symphonia-opus` eliminates all
//! OS codec / Store / COM registry / Admin elevation requirements while plugging directly into
//! `native_player`'s WASAPI, resampling, SoundCheck, seek alignment, and visualizer
//! pipeline.

use crate::backends::AudioClip;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration as StdDuration;

use symphonia::core::audio::Channels;
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::errors::Error as SymphError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase, Timestamp};
use symphonia_opus::OpusDecoder;

/// Result of a single decode step from [`OggAudioReader::read_interleaved_f32`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OggReadChunk {
    /// Decoded `frames` interleaved `f32` PCM frames (`frames * src_ch` samples in `out`).
    Data {
        frames: usize,
        src_sr: u32,
        src_ch: usize,
        sample_start_sec: f64,
    },
    /// Chained logical OGG bitstream changed audio parameters (`src_sr` or `src_ch`).
    FormatChanged { src_sr: u32, src_ch: usize },
    /// Reached clean end-of-stream.
    EndOfStream,
}

#[inline]
fn starts_with_ignore_ascii_case(s: &str, prefix: &[u8]) -> bool {
    s.as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

#[inline]
pub(crate) fn is_http_url(s: &str) -> bool {
    let t = s.trim_start();
    starts_with_ignore_ascii_case(t, b"http://") || starts_with_ignore_ascii_case(t, b"https://")
}

/// Returns `true` when either the resolved stream's `file_ext` or the source path/URL extension
/// identifies an OGG container (`.ogg`, `.oga`, `.opus`, `.ogv`).
pub fn is_ogg_extension_or_ext(source_url_or_path: &str, file_ext: &str) -> bool {
    let ext = file_ext
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "ogg" | "oga" | "opus" | "ogv") {
        return true;
    }
    let trimmed = source_url_or_path.trim();
    // Only strip `?query` / `#fragment` on HTTP URLs; `#` is a valid Windows directory/file character (e.g. `MC#`).
    let clean = if is_http_url(trimmed) {
        trimmed.split(['?', '#']).next().unwrap_or(trimmed)
    } else {
        trimmed
    };
    Path::new(clean)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            e.eq_ignore_ascii_case("ogg")
                || e.eq_ignore_ascii_case("oga")
                || e.eq_ignore_ascii_case("opus")
                || e.eq_ignore_ascii_case("ogv")
        })
}

/// Peeks the first 4 bytes of a local file and returns `true` iff it begins with the `OggS`
/// capture pattern (`[0x4F, 0x67, 0x67, 0x53]`).
pub fn is_ogg_magic_file(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic).is_ok() && &magic == b"OggS"
}

/// Returns `true` when either the resolved stream's `file_ext` or the source path/URL extension
/// identifies a native FLAC container (`.flac`, `.fla`).
pub fn is_flac_extension_or_ext(source_url_or_path: &str, file_ext: &str) -> bool {
    let ext = file_ext
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "flac" | "fla") {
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
        .is_some_and(|e| e.eq_ignore_ascii_case("flac") || e.eq_ignore_ascii_case("fla"))
}

/// Peeks the header of a local file and returns `true` iff it begins with `fLaC`
/// (either directly at byte 0 or immediately after a prepended ID3v2 tag header).
pub fn is_flac_magic_file(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut head = [0u8; 10];
    if f.read_exact(&mut head).is_err() {
        return false;
    }
    if &head[..4] == b"fLaC" {
        return true;
    }
    if &head[..3] == b"ID3"
        && head[6] < 0x80
        && head[7] < 0x80
        && head[8] < 0x80
        && head[9] < 0x80
    {
        let tag_size = ((head[6] as u64) << 21)
            | ((head[7] as u64) << 14)
            | ((head[8] as u64) << 7)
            | (head[9] as u64);
        let footer = if (head[5] & 0x10) != 0 { 10 } else { 0 };
        let offset = 10u64.saturating_add(tag_size).saturating_add(footer);
        if f.seek(SeekFrom::Start(offset)).is_ok() {
            let mut magic = [0u8; 4];
            return f.read_exact(&mut magic).is_ok() && &magic == b"fLaC";
        }
    }
    false
}

/// Peeks a local file and returns `true` when its top-level ISO-BMFF boxes
/// start with `ftyp` and include a `moof` fragment box (the plaintext layout
/// produced by the native FairPlay decryptor).
pub fn is_fmp4_magic_file(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let Ok(total_len) = f.metadata().map(|m| m.len()) else {
        return false;
    };
    let mut pos = 0u64;
    let mut first = true;
    let mut scanned = 0usize;
    while pos.saturating_add(8) <= total_len && scanned < 64 {
        if f.seek(SeekFrom::Start(pos)).is_err() {
            return false;
        }
        let mut head = [0u8; 16];
        if f.read_exact(&mut head[..8]).is_err() {
            return false;
        }
        let size32 = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let box_type = [head[4], head[5], head[6], head[7]];
        if first {
            if &box_type != b"ftyp" {
                return false;
            }
            first = false;
        }
        let (size, header_len) = if size32 == 1 {
            if pos.saturating_add(16) > total_len || f.read_exact(&mut head[8..16]).is_err() {
                return false;
            }
            (u64::from_be_bytes(head[8..16].try_into().unwrap_or([0; 8])), 16)
        } else if size32 == 0 {
            (total_len.saturating_sub(pos), 8)
        } else {
            (u64::from(size32), 8)
        };
        if size < header_len {
            return false;
        }
        let Some(end) = pos.checked_add(size) else {
            return false;
        };
        if end > total_len || end <= pos {
            return false;
        }
        if &box_type == b"moof" {
            return true;
        }
        pos = end;
        scanned += 1;
    }
    false
}

fn build_ogg_codec_registry() -> CodecRegistry {
    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder_at_tier::<OpusDecoder>(Tier::Fallback);
    codecs
}

/// Speaker of each decoded channel as a WAVE channel mask bit (Symphonia numbers positions the
/// same way), in the order the decoder outputs them: ascending bits, except for the Opus decoder,
/// which keeps the Vorbis order of the file.
fn channel_positions(channels: Option<&Channels>, is_opus: bool) -> Vec<u32> {
    const VORBIS_ORDER: [u32; 9] = [0x1, 0x4, 0x2, 0x200, 0x400, 0x10, 0x20, 0x100, 0x8];
    let Some(Channels::Positioned(pos)) = channels else {
        return Vec::new();
    };
    let Ok(mask) = u32::try_from(pos.bits()) else {
        return Vec::new();
    };
    let mut bits: Vec<u32> = (0..32).map(|b| 1u32 << b).filter(|b| mask & b != 0).collect();
    if is_opus {
        bits.sort_by_key(|b| VORBIS_ORDER.iter().position(|v| v == b).unwrap_or(usize::MAX));
    }
    bits
}

pub(crate) fn extract_audio_meta(
    track: &symphonia::core::formats::Track,
    params: &AudioCodecParameters,
) -> (u32, usize, Option<u16>, f64) {
    let sr = params.sample_rate.unwrap_or(48_000).max(8_000);
    let ch = params
        .channels
        .as_ref()
        .map(|c| c.count())
        .unwrap_or(2)
        .max(1);
    let bps = params
        .bits_per_sample
        .or(params.bits_per_coded_sample)
        .and_then(|b| (8..=64).contains(&b).then_some(b as u16));

    let dur_sec = if let (Some(tb), Some(dur)) = (track.time_base, track.duration) {
        tb.calc_duration(dur)
            .map(|t| (t.as_nanos() as f64) * 1e-9)
            .unwrap_or(0.0)
    } else if let Some(n_frames) = track.num_frames {
        (n_frames as f64) / (sr as f64)
    } else {
        0.0
    };

    (sr, ch, bps, if dur_sec.is_finite() { dur_sec.max(0.0) } else { 0.0 })
}

/// Samples an Opus stream begins with that are not part of the song (RFC 7845); neither the
/// demuxer nor the decoder takes them away.
fn opus_pre_skip(params: &AudioCodecParameters) -> i64 {
    params
        .extra_data
        .as_deref()
        .filter(|head| {
            params.codec == symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS
                && head.starts_with(b"OpusHead")
        })
        .and_then(|head| head.get(10..12))
        .map_or(0, |b| i64::from(u16::from_le_bytes([b[0], b[1]])))
}

/// Scans the tail of a seekable OGG file for the last valid `OggS` page's granule position to
/// estimate total duration when container probing did not populate `track.duration`.
fn estimate_ogg_duration_from_tail<R: Read + Seek>(
    reader: &mut R,
    sample_rate: u32,
    is_opus: bool,
) -> f64 {
    if sample_rate == 0 {
        return 0.0;
    }
    let Ok(len) = reader.seek(SeekFrom::End(0)) else {
        return 0.0;
    };
    let tail_len = len.min(65_536) as usize;
    if tail_len < 27 {
        return 0.0;
    }
    if reader.seek(SeekFrom::End(-(tail_len as i64))).is_err() {
        return 0.0;
    }
    let mut buf = vec![0u8; tail_len];
    if reader.read_exact(&mut buf).is_err() {
        return 0.0;
    }
    let mut max_granule: i64 = -1;
    let mut i = buf.len().saturating_sub(27);
    loop {
        if &buf[i..i + 4] == b"OggS" && buf[i + 4] == 0 {
            let gran = i64::from_le_bytes([
                buf[i + 6],
                buf[i + 7],
                buf[i + 8],
                buf[i + 9],
                buf[i + 10],
                buf[i + 11],
                buf[i + 12],
                buf[i + 13],
            ]);
            if gran > max_granule {
                max_granule = gran;
                break;
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }
    if max_granule <= 0 {
        return 0.0;
    }
    // RFC 7845: Ogg Opus granule positions are ALWAYS expressed at 48,000 Hz regardless of input rate.
    let denom = if is_opus { 48_000.0 } else { sample_rate as f64 };
    (max_granule as f64) / denom
}

/// Lightweight seekable `MediaSource` backed by HTTP/1.1 `Range` requests against AM-Light's local
/// loopback Range proxy (`http://127.0.0.1:<port>/...`), enabling remote WebDAV / Subsonic / NAS
/// `.ogg` / `.oga` / `.opus` streaming without Media Foundation.
pub(crate) struct LoopbackHttpRangeMediaSource {
    host_port: String,
    path_and_query: String,
    pos: u64,
    total_len: Option<u64>,
    buf: Vec<u8>,
    buf_start: u64,
}

impl LoopbackHttpRangeMediaSource {
    const READ_AHEAD_BYTES: u64 = 256 * 1024;
    /// Longer than the proxy keeps retrying a flaky upstream; stopping the track closes the socket.
    const IO_TIMEOUT: StdDuration = StdDuration::from_secs(30);

    pub(crate) fn open(url: &str) -> Result<Self, String> {
        let parsed = url::Url::parse(url).map_err(|e| format!("无效的本地音频流地址: {e}"))?;
        if !matches!(parsed.scheme(), "http") {
            return Err(format!("本地 Range 代理读取仅支持 HTTP URL: {url}"));
        }
        let host = parsed.host_str().unwrap_or("127.0.0.1");
        let port = parsed.port().unwrap_or(80);
        let host_port = format!("{host}:{port}");
        let mut path_and_query = parsed.path().to_string();
        if let Some(q) = parsed.query() {
            path_and_query.push('?');
            path_and_query.push_str(q);
        }
        let mut src = Self {
            host_port,
            path_and_query,
            pos: 0,
            total_len: None,
            buf: Vec::new(),
            buf_start: 0,
        };
        // Prime initial 64 KiB block + discover `total_len` from Content-Range / Content-Length.
        src.fill_buffer(0)
            .map_err(|e| format!("读取本地音频代理流失败: {e}"))?;
        Ok(src)
    }

    fn parse_http_headers(raw: &[u8]) -> io::Result<(u16, Option<u64>, Option<u64>, bool)> {
        let text = std::str::from_utf8(raw)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF8 HTTP headers"))?;
        let mut lines = text.split("\r\n");
        let status_line = lines.next().unwrap_or_default();
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP status"))?;
        let mut content_len: Option<u64> = None;
        let mut total_from_range: Option<u64> = None;
        let mut is_chunked = false;
        for line in lines {
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse::<u64>().ok();
            } else if k.eq_ignore_ascii_case("content-range") {
                // Format: `bytes start-end/total`
                if let Some((_, tot)) = v.trim().rsplit_once('/') {
                    if let Ok(n) = tot.trim().parse::<u64>() {
                        total_from_range = Some(n);
                    }
                }
            } else if k.eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
        }
        Ok((status, content_len, total_from_range, is_chunked))
    }

    fn read_chunked_bounded(
        stream: &mut TcpStream,
        initial: &[u8],
        max_bytes: usize,
    ) -> io::Result<Vec<u8>> {
        let mut pending = initial.to_vec();
        let mut out = Vec::with_capacity(max_bytes.min(Self::READ_AHEAD_BYTES as usize));
        let mut tmp = [0u8; 8192];
        let mut read_more = |buf: &mut Vec<u8>| -> io::Result<usize> {
            let n = stream.read(&mut tmp)?;
            if n > 0 {
                buf.extend_from_slice(&tmp[..n]);
            }
            Ok(n)
        };
        let mut cursor = 0usize;
        loop {
            let size_end = loop {
                if let Some(pos) = pending[cursor..].windows(2).position(|w| w == b"\r\n") {
                    break cursor + pos;
                }
                if pending.len() - cursor > 1024 || read_more(&mut pending)? == 0 {
                    return Ok(out);
                }
            };
            let size_line = std::str::from_utf8(&pending[cursor..size_end]).unwrap_or("0");
            let hex = size_line.split(';').next().unwrap_or("0").trim();
            let chunk_len = usize::from_str_radix(hex, 16).unwrap_or(0);
            cursor = size_end + 2;
            if chunk_len == 0 {
                break;
            }
            let need_end = cursor + chunk_len;
            while pending.len() < need_end {
                if read_more(&mut pending)? == 0 {
                    break;
                }
            }
            let avail_end = need_end.min(pending.len());
            let take = (avail_end - cursor).min(max_bytes.saturating_sub(out.len()));
            out.extend_from_slice(&pending[cursor..cursor + take]);
            if out.len() >= max_bytes {
                break;
            }
            cursor = avail_end;
            while pending.len() < cursor + 2 {
                if read_more(&mut pending)? == 0 {
                    break;
                }
            }
            if pending.len() >= cursor + 2 && &pending[cursor..cursor + 2] == b"\r\n" {
                cursor += 2;
            }
            if cursor >= 32 * 1024 {
                pending.drain(..cursor);
                cursor = 0;
            }
        }
        Ok(out)
    }

    fn fill_buffer_once(&mut self, start: u64) -> io::Result<()> {
        if let Some(tot) = self.total_len {
            if start >= tot {
                self.buf.clear();
                self.buf_start = start;
                return Ok(());
            }
        }
        let end = match self.total_len {
            Some(tot) => (start + Self::READ_AHEAD_BYTES - 1).min(tot.saturating_sub(1)),
            None => start + Self::READ_AHEAD_BYTES - 1,
        };
        let mut stream = TcpStream::connect(&self.host_port)?;
        let _ = stream.set_read_timeout(Some(Self::IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(Self::IO_TIMEOUT));
        let req = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nRange: bytes={}-{}\r\nConnection: close\r\n\r\n",
            self.path_and_query, self.host_port, start, end
        );
        io::Write::write_all(&mut stream, req.as_bytes())?;

        // Header-first bounded read so keep-alive/chunked/full-200 responses never block or buffer
        // an entire multi-hundred-megabyte FLAC file into RAM.
        let mut raw = Vec::with_capacity(8192);
        let mut tmp = [0u8; 8192];
        let hdr_end = loop {
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            if raw.len() >= 64 * 1024 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "HTTP headers exceeded 64 KiB",
                ));
            }
            let n = stream.read(&mut tmp)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated HTTP headers",
                ));
            }
            raw.extend_from_slice(&tmp[..n]);
        };
        let (status, content_len, total_from_range, is_chunked) =
            Self::parse_http_headers(&raw[..hdr_end])?;
        if status == 416 {
            self.buf.clear();
            self.buf_start = start;
            return Ok(());
        }
        if status != 206 && status != 200 {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                format!("HTTP Range proxy returned status {status}"),
            ));
        }
        if let Some(tot) = total_from_range {
            self.total_len = Some(tot);
        } else if status == 200 {
            if let Some(cl) = content_len {
                self.total_len = Some(cl);
            }
        }
        let body_start = hdr_end + 4;
        let max_read = Self::READ_AHEAD_BYTES as usize;
        let body = if is_chunked {
            Self::read_chunked_bounded(&mut stream, &raw[body_start..], max_read)?
        } else if status == 200 && start > 0 {
            // Upstream ignored Range and returned the full body from byte 0: skip forward up to
            // `start` (bounded) then read only one window.
            let mut body = Vec::with_capacity(max_read);
            let mut skip_left = start;
            let initial = &raw[body_start..];
            let init_skip = (initial.len() as u64).min(skip_left) as usize;
            skip_left -= init_skip as u64;
            let keep = &initial[init_skip..];
            let init_keep = keep.len().min(max_read);
            body.extend_from_slice(&keep[..init_keep]);
            let want_total = content_len
                .map(|cl| cl.saturating_sub(start).min(max_read as u64) as usize)
                .unwrap_or(max_read);
            while skip_left > 0 {
                let n = stream.read(&mut tmp)?;
                if n == 0 {
                    break;
                }
                let s = (n as u64).min(skip_left) as usize;
                skip_left -= s as u64;
                if s < n {
                    let take = (n - s).min(want_total.saturating_sub(body.len()));
                    body.extend_from_slice(&tmp[s..s + take]);
                }
            }
            while body.len() < want_total {
                let rem = want_total - body.len();
                let want = tmp.len().min(rem);
                let n = stream.read(&mut tmp[..want])?;
                if n == 0 {
                    break;
                }
                body.extend_from_slice(&tmp[..n]);
            }
            body
        } else {
            let want_total = content_len
                .map(|cl| cl.min(max_read as u64) as usize)
                .unwrap_or(max_read);
            let mut body = Vec::with_capacity(want_total);
            let initial = &raw[body_start..];
            let take = initial.len().min(want_total);
            body.extend_from_slice(&initial[..take]);
            while body.len() < want_total {
                let rem = want_total - body.len();
                let want = tmp.len().min(rem);
                let n = stream.read(&mut tmp[..want])?;
                if n == 0 {
                    break;
                }
                body.extend_from_slice(&tmp[..n]);
            }
            body
        };
        if body.is_empty() && self.total_len.or(total_from_range).is_some_and(|tot| start < tot) {
            // An empty read would pass for the end of the song.
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "HTTP Range proxy closed before sending data",
            ));
        }
        if status == 200 && self.total_len.is_none() && (body.len() as u64) < Self::READ_AHEAD_BYTES {
            self.total_len = Some(start + body.len() as u64);
        }
        self.buf = body;
        self.buf_start = start;
        Ok(())
    }

    fn fill_buffer(&mut self, start: u64) -> io::Result<()> {
        let mut last_err = None;
        for attempt in 0..3 {
            match self.fill_buffer_once(start) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    let retryable = matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::BrokenPipe
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::UnexpectedEof
                    );
                    last_err = Some(e);
                    if !retryable || attempt == 2 {
                        break;
                    }
                    std::thread::sleep(StdDuration::from_millis(25 * (attempt + 1) as u64));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::Other, "range read failed")))
    }
}

impl Read for LoopbackHttpRangeMediaSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if let Some(tot) = self.total_len {
            if self.pos >= tot {
                return Ok(0);
            }
        }
        let buf_end = self.buf_start + (self.buf.len() as u64);
        if self.pos < self.buf_start || self.pos >= buf_end {
            self.fill_buffer(self.pos)?;
        }
        let buf_end = self.buf_start + (self.buf.len() as u64);
        if self.pos < self.buf_start || self.pos >= buf_end {
            return Ok(0);
        }
        let off = (self.pos - self.buf_start) as usize;
        let avail = self.buf.len() - off;
        let n = avail.min(out.len());
        out[..n].copy_from_slice(&self.buf[off..off + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for LoopbackHttpRangeMediaSource {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let next: i128 = match style {
            SeekFrom::Start(p) => p as i128,
            SeekFrom::Current(delta) => (self.pos as i128) + (delta as i128),
            SeekFrom::End(delta) => {
                let Some(tot) = self.total_len else {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "cannot seek from end without known Content-Length",
                    ));
                };
                (tot as i128) + (delta as i128)
            }
        };
        if next < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "negative seek position",
            ));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

impl MediaSource for LoopbackHttpRangeMediaSource {
    fn is_seekable(&self) -> bool {
        self.total_len.is_some()
    }

    fn byte_len(&self) -> Option<u64> {
        self.total_len
    }
}

/// Common interface of the pure-Rust readers that feed `native_player`'s
/// shared WASAPI pipeline (OGG/FLAC demux+decode, and Apple Music Web E-AC-3
/// Dolby binaural decoding).
pub trait BuiltinAudioReader: Send {
    fn seek_to(&mut self, target_sec: f64) -> Result<(), String>;
    fn read_interleaved_f32(&mut self, out: &mut Vec<f32>) -> Result<OggReadChunk, String>;
    /// Non-blocking read used during opportunistic refill on real-time WASAPI exclusive loops.
    /// Asynchronous buffered readers return `None` when no decoded chunk is ready yet so the
    /// hardware render thread never stalls waiting on heavy DSP (e.g. OpenJOC Dolby HRTF) or I/O.
    fn try_read_interleaved_f32(
        &mut self,
        out: &mut Vec<f32>,
    ) -> Option<Result<OggReadChunk, String>> {
        Some(self.read_interleaved_f32(out))
    }
    /// Takes an optional visual-state publication callback produced alongside the most recently
    /// returned audio chunk (used to synchronize Dolby Atmos object telemetry with actual playback
    /// rather than background pre-decode bursts).
    fn take_visual_hook(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
        None
    }
    /// Wave speaker mask of each output channel (empty when unknown).
    fn channel_positions(&self) -> &[u32];
    fn file_duration_sec(&self) -> f64;
}

enum BufferedChunk {
    Data {
        samples: Vec<f32>,
        frames: usize,
        src_sr: u32,
        src_ch: usize,
        sample_start_sec: f64,
        visual_hook: Option<Box<dyn FnOnce() + Send>>,
    },
    FormatChanged {
        src_sr: u32,
        src_ch: usize,
    },
}

struct BufferedDecState {
    chunks: std::collections::VecDeque<BufferedChunk>,
    queued_frames: usize,
    max_frames: usize,
    eof: bool,
    error: Option<String>,
    quit: bool,
    epoch: u64,
    seek_req: Option<(u64, f64)>,
    seek_done: Option<(u64, Result<(), String>)>,
}

/// Asynchronous producer-consumer wrapper around any [`BuiltinAudioReader`].
///
/// Decouples heavy CPU decoding (OpenJOC E-AC-3/JOC + KU100 SOFA HRTF convolution) and
/// growing-file / Range-proxy I/O onto a dedicated background thread so a 20 ms WASAPI
/// Exclusive `"Pro Audio"` render thread only ever pops pre-decoded PCM chunks from memory.
pub struct BufferedBuiltinReader {
    shared: std::sync::Arc<(std::sync::Mutex<BufferedDecState>, std::sync::Condvar)>,
    ch_positions: Vec<u32>,
    file_dur_sec: f64,
    defer_visual_hook: bool,
    last_visual_hook: Option<Box<dyn FnOnce() + Send>>,
}

impl BufferedBuiltinReader {
    pub fn spawn(
        inner: Box<dyn BuiltinAudioReader>,
        max_frames: usize,
        thread_name: &str,
    ) -> Result<Self, String> {
        Self::spawn_inner(inner, max_frames, thread_name, false)
    }

    pub fn spawn_deferred_visual(
        inner: Box<dyn BuiltinAudioReader>,
        max_frames: usize,
        thread_name: &str,
    ) -> Result<Self, String> {
        Self::spawn_inner(inner, max_frames, thread_name, true)
    }

    fn spawn_inner(
        mut inner: Box<dyn BuiltinAudioReader>,
        max_frames: usize,
        thread_name: &str,
        defer_visual_hook: bool,
    ) -> Result<Self, String> {
        let ch_positions = inner.channel_positions().to_vec();
        let file_dur_sec = inner.file_duration_sec();
        let cap = max_frames.max(4096);
        let shared = std::sync::Arc::new((
            std::sync::Mutex::new(BufferedDecState {
                chunks: std::collections::VecDeque::new(),
                queued_frames: 0,
                max_frames: cap,
                eof: false,
                error: None,
                quit: false,
                epoch: 0,
                seek_req: None,
                seek_done: None,
            }),
            std::sync::Condvar::new(),
        ));
        let worker_shared = std::sync::Arc::clone(&shared);
        std::thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(move || {
                #[cfg(windows)]
                let _prio_boost = unsafe {
                    use windows::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
                    };
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                };
                let (lock, cvar) = &*worker_shared;
                let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if g.quit {
                        return;
                    }
                    if let Some((epoch, target_sec)) = g.seek_req.take() {
                        drop(g);
                        let res = inner.seek_to(target_sec);
                        g = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if g.epoch == epoch {
                            g.chunks.clear();
                            g.queued_frames = 0;
                            g.eof = false;
                            g.error = None;
                            g.seek_done = Some((epoch, res));
                        }
                        cvar.notify_all();
                        continue;
                    }
                    if g.eof || g.error.is_some() || g.queued_frames >= g.max_frames {
                        g = cvar.wait(g).unwrap_or_else(|e| e.into_inner());
                        continue;
                    }
                    let epoch = g.epoch;
                    drop(g);
                    let mut samples = Vec::new();
                    let read_res = inner.read_interleaved_f32(&mut samples);
                    let visual_hook = inner.take_visual_hook();
                    g = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if g.quit {
                        return;
                    }
                    if g.epoch != epoch || g.seek_req.is_some() {
                        drop(visual_hook);
                        continue;
                    }
                    match read_res {
                        Ok(OggReadChunk::Data {
                            frames,
                            src_sr,
                            src_ch,
                            sample_start_sec,
                        }) => {
                            if frames > 0 {
                                g.queued_frames = g.queued_frames.saturating_add(frames);
                                g.chunks.push_back(BufferedChunk::Data {
                                    samples,
                                    frames,
                                    src_sr,
                                    src_ch,
                                    sample_start_sec,
                                    visual_hook,
                                });
                            }
                        }
                        Ok(OggReadChunk::FormatChanged { src_sr, src_ch }) => {
                            g.chunks
                                .push_back(BufferedChunk::FormatChanged { src_sr, src_ch });
                        }
                        Ok(OggReadChunk::EndOfStream) => {
                            g.eof = true;
                        }
                        Err(e) => {
                            g.error = Some(e);
                        }
                    }
                    cvar.notify_all();
                }
            })
            .map_err(|e| format!("无法启动后台音频解码线程 ({thread_name}): {e}"))?;

        Ok(Self {
            shared,
            ch_positions,
            file_dur_sec,
            defer_visual_hook,
            last_visual_hook: None,
        })
    }

    fn pop_locked(
        g: &mut BufferedDecState,
        cvar: &std::sync::Condvar,
        out: &mut Vec<f32>,
    ) -> (
        Option<Result<OggReadChunk, String>>,
        Option<Box<dyn FnOnce() + Send>>,
    ) {
        if let Some(chunk) = g.chunks.pop_front() {
            match chunk {
                BufferedChunk::Data {
                    mut samples,
                    frames,
                    src_sr,
                    src_ch,
                    sample_start_sec,
                    visual_hook,
                } => {
                    g.queued_frames = g.queued_frames.saturating_sub(frames);
                    if g.queued_frames < g.max_frames {
                        cvar.notify_all();
                    }
                    std::mem::swap(out, &mut samples);
                    return (
                        Some(Ok(OggReadChunk::Data {
                            frames,
                            src_sr,
                            src_ch,
                            sample_start_sec,
                        })),
                        visual_hook,
                    );
                }
                BufferedChunk::FormatChanged { src_sr, src_ch } => {
                    return (
                        Some(Ok(OggReadChunk::FormatChanged { src_sr, src_ch })),
                        None,
                    );
                }
            }
        }
        if let Some(err) = g.error.take() {
            return (Some(Err(err)), None);
        }
        if g.eof || g.quit {
            return (Some(Ok(OggReadChunk::EndOfStream)), None);
        }
        (None, None)
    }

    fn deliver_visual_hook(&mut self, hook: Option<Box<dyn FnOnce() + Send>>) {
        if self.defer_visual_hook {
            self.last_visual_hook = hook;
        } else if let Some(f) = hook {
            f();
        }
    }
}

impl Drop for BufferedBuiltinReader {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.quit = true;
        cvar.notify_all();
        drop(g);
        crate::am_native::store_playback::bump_growing_io_epoch();
    }
}

impl BuiltinAudioReader for BufferedBuiltinReader {
    fn seek_to(&mut self, target_sec: f64) -> Result<(), String> {
        self.last_visual_hook = None;
        crate::am_native::store_playback::bump_growing_io_epoch();
        let (lock, cvar) = &*self.shared;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.epoch = g.epoch.saturating_add(1);
        let epoch = g.epoch;
        g.chunks.clear();
        g.queued_frames = 0;
        g.eof = false;
        g.error = None;
        g.seek_done = None;
        g.seek_req = Some((epoch, target_sec));
        cvar.notify_all();
        loop {
            if let Some((done_epoch, res)) = g.seek_done.take() {
                if done_epoch == epoch {
                    return res;
                }
            }
            if g.quit {
                return Err("音频解码线程已停止".to_string());
            }
            g = cvar.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn read_interleaved_f32(&mut self, out: &mut Vec<f32>) -> Result<OggReadChunk, String> {
        let (res, hook) = {
            let (lock, cvar) = &*self.shared;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                let (opt, hook) = Self::pop_locked(&mut g, cvar, out);
                if let Some(res) = opt {
                    break (res, hook);
                }
                g = cvar.wait(g).unwrap_or_else(|e| e.into_inner());
            }
        };
        self.deliver_visual_hook(hook);
        res
    }

    fn try_read_interleaved_f32(
        &mut self,
        out: &mut Vec<f32>,
    ) -> Option<Result<OggReadChunk, String>> {
        let (opt, hook) = {
            let (lock, cvar) = &*self.shared;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            Self::pop_locked(&mut g, cvar, out)
        };
        if opt.is_some() {
            self.deliver_visual_hook(hook);
        }
        opt
    }

    fn take_visual_hook(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
        self.last_visual_hook.take()
    }

    fn channel_positions(&self) -> &[u32] {
        &self.ch_positions
    }

    fn file_duration_sec(&self) -> f64 {
        self.file_dur_sec
    }
}

/// Built-in pure-Rust OGG (Vorbis / Opus / FLAC-in-Ogg) reader feeding interleaved `f32` PCM
/// directly into `native_player`'s WASAPI render pipeline.
pub struct OggAudioReader {
    format: Box<dyn FormatReader>,
    codecs: CodecRegistry,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    start_ts: Timestamp,
    pub src_sr: u32,
    pub src_ch: usize,
    /// WAVE speaker bit of each interleaved channel, empty when the stream names no positions.
    pub src_ch_positions: Vec<u32>,
    is_opus: bool,
    /// See [`opus_pre_skip`]; in frames at 48 kHz, which is also what Opus timestamps count.
    pre_skip: i64,
    pub native_sr: u32,
    pub native_ch: u16,
    pub native_bps: Option<u16>,
    pub file_dur_sec: f64,
    /// Running frame counter fallback when packets omit timestamps.
    decoded_frames_since_seek: u64,
    last_seek_sec: f64,
    /// Positions given to and returned by this reader count from the clip's start.
    clip: Option<AudioClip>,
}

impl OggAudioReader {
    /// Opens a local `.ogg` / `.oga` / `.opus` / `.flac` file or loopback Range-proxy URL.
    pub fn open(source_url_or_path: &str, file_ext_hint: &str) -> Result<Self, String> {
        let trimmed = source_url_or_path.trim();
        let is_http = is_http_url(trimmed);
        let label = if is_flac_extension_or_ext(trimmed, file_ext_hint) {
            "FLAC"
        } else {
            "OGG"
        };

        let mut hint = Hint::new();
        let ext = file_ext_hint.trim().trim_start_matches('.');
        if !ext.is_empty() {
            hint.with_extension(ext);
        } else {
            let ext_src = if is_http {
                trimmed.split(['?', '#']).next().unwrap_or(trimmed)
            } else {
                trimmed
            };
            if let Some(path_ext) = Path::new(ext_src).extension().and_then(|e| e.to_str()) {
                hint.with_extension(path_ext);
            }
        }

        if is_http {
            let source = LoopbackHttpRangeMediaSource::open(trimmed)?;
            Self::from_media_source(Box::new(source), &hint, None)
        } else {
            if let Some(source) =
                crate::am_native::store_playback::growing_media_source_for(Path::new(trimmed))
            {
                return Self::from_media_source(source, &hint, Some(Path::new(trimmed)));
            }
            let file = File::open(trimmed)
                .map_err(|e| format!("无法打开 {label} 音频文件 ({trimmed}): {e}"))?;
            Self::from_media_source(Box::new(file), &hint, Some(Path::new(trimmed)))
        }
    }

    /// Opens an OGG or FLAC stream from any `MediaSource` (used by both file/HTTP paths and unit tests).
    pub fn from_media_source(
        source: Box<dyn MediaSource>,
        hint: &Hint,
        local_path_for_dur: Option<&Path>,
    ) -> Result<Self, String> {
        let label = if local_path_for_dur
            .and_then(|p| p.to_str())
            .is_some_and(|p| is_flac_extension_or_ext(p, ""))
        {
            "FLAC"
        } else {
            "OGG"
        };
        let codecs = build_ogg_codec_registry();
        let mss = MediaSourceStream::new(
            source,
            MediaSourceStreamOptions {
                buffer_len: 256 * 1024,
            },
        );
        let format_opts = FormatOptions::default();
        let format = symphonia::default::get_probe()
            .probe(hint, mss, format_opts, MetadataOptions::default())
            .map_err(|e| format!("内置 {label} 解封装失败: {e}"))?;

        let track = format
            .default_track(TrackType::Audio)
            .or_else(|| {
                format
                    .tracks()
                    .iter()
                    .find(|t| t.codec_params.as_ref().and_then(|p| p.audio()).is_some())
            })
            .ok_or_else(|| format!("{label} 文件中未找到可播放的音频轨"))?
            .clone();

        let audio_params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| format!("{label} 音频轨缺少编码参数"))?
            .clone();

        let decoder = codecs
            .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
            .map_err(|e| format!("内置 {label} 音频解码器初始化失败: {e}"))?;

        let (src_sr, src_ch, native_bps, mut file_dur_sec) =
            extract_audio_meta(&track, &audio_params);

        let is_opus =
            audio_params.codec == symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
        if file_dur_sec <= 0.1 {
            if let Some(p) = local_path_for_dur {
                if let Ok(mut f) = File::open(p) {
                    let est = estimate_ogg_duration_from_tail(&mut f, src_sr, is_opus);
                    if est.is_finite() && est > 0.1 {
                        file_dur_sec = est;
                    }
                }
            }
        }

        let pre_skip = opus_pre_skip(&audio_params);
        let file_dur_sec = (file_dur_sec - pre_skip as f64 / 48_000.0).max(0.0);

        Ok(Self {
            format,
            codecs,
            decoder,
            track_id: track.id,
            time_base: track.time_base,
            start_ts: track.start_ts,
            src_sr,
            src_ch,
            src_ch_positions: channel_positions(audio_params.channels.as_ref(), is_opus),
            is_opus,
            pre_skip,
            native_sr: src_sr,
            native_ch: src_ch.min(u16::MAX as usize) as u16,
            native_bps,
            file_dur_sec,
            decoded_frames_since_seek: 0,
            last_seek_sec: 0.0,
            clip: None,
        })
    }

    /// Limits the reader to one part of the file.
    pub fn with_clip(mut self, clip: AudioClip) -> Result<Self, String> {
        self.file_dur_sec = AudioClip {
            file_dur_sec: if self.file_dur_sec > 0.1 { self.file_dur_sec } else { clip.file_dur_sec },
            ..clip
        }
        .duration_sec();
        self.clip = Some(clip);
        self.seek_to(0.0)?;
        Ok(self)
    }

    /// Seeks cleanly to `target_sec` and resets decoder state.
    pub fn seek_to(&mut self, target_sec: f64) -> Result<(), String> {
        let clamped = if target_sec.is_finite() {
            target_sec.max(0.0)
        } else {
            0.0
        } + self.clip.map_or(0.0, |c| c.start_sec)
            + self.pre_skip as f64 / 48_000.0;
        let time = Time::try_from_secs_f64(clamped).unwrap_or(Time::ZERO);
        let seek_res = self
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
            });
        match seek_res {
            Ok(seeked) => {
                self.decoder.reset();
                self.decoded_frames_since_seek = 0;
                self.last_seek_sec = self
                    .time_base
                    .and_then(|tb| tb.calc_time(seeked.actual_ts))
                    .map(|t| (t.as_nanos() as f64) * 1e-9)
                    .unwrap_or(clamped)
                    .max(0.0)
                    - self.pre_skip as f64 / 48_000.0;
                Ok(())
            }
            Err(e) => Err(format!("内置 OGG 定位失败 ({clamped:.2}s): {e}")),
        }
    }

    /// Decodes the next audio packet into `out` as interleaved `f32` PCM samples.
    pub fn read_interleaved_f32(&mut self, out: &mut Vec<f32>) -> Result<OggReadChunk, String> {
        const MAX_CONSECUTIVE_DECODE_ERRORS: usize = 16;
        let mut decode_errors = 0usize;

        loop {
            let packet_opt = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymphError::ResetRequired) => {
                    // Chained OGG logical bitstream: refresh track params & recreate decoder.
                    if let Some(track) = self
                        .format
                        .default_track(TrackType::Audio)
                        .or_else(|| self.format.tracks().iter().find(|t| t.id == self.track_id))
                        .cloned()
                    {
                        if let Some(audio_params) =
                            track.codec_params.as_ref().and_then(|p| p.audio()).cloned()
                        {
                            self.track_id = track.id;
                            self.time_base = track.time_base;
                            self.start_ts = track.start_ts;
                            self.pre_skip = opus_pre_skip(&audio_params);
                            self.decoder = self
                                .codecs
                                .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
                                .map_err(|e| format!("OGG 链式流解码器切换失败: {e}"))?;
                            let (new_sr, new_ch, new_bps, _) =
                                extract_audio_meta(&track, &audio_params);
                            self.native_bps = new_bps;
                            if new_sr != self.src_sr || new_ch != self.src_ch {
                                self.src_sr = new_sr;
                                self.src_ch = new_ch;
                                self.is_opus = audio_params.codec
                                    == symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
                                self.src_ch_positions = channel_positions(
                                    audio_params.channels.as_ref(),
                                    self.is_opus,
                                );
                                return Ok(OggReadChunk::FormatChanged {
                                    src_sr: new_sr,
                                    src_ch: new_ch,
                                });
                            }
                            continue;
                        }
                    }
                    self.decoder.reset();
                    continue;
                }
                Err(SymphError::IoError(ref io_err))
                    if io_err.kind() == io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(OggReadChunk::EndOfStream);
                }
                Err(e) => return Err(format!("读取 OGG 音频包失败: {e}")),
            };

            let Some(packet) = packet_opt else {
                return Ok(OggReadChunk::EndOfStream);
            };
            if packet.track_id != self.track_id {
                continue;
            }

            let decoded = match self.decoder.decode(&packet) {
                Ok(buf) => {
                    decode_errors = 0;
                    buf
                }
                Err(SymphError::DecodeError(msg)) => {
                    decode_errors += 1;
                    if decode_errors >= MAX_CONSECUTIVE_DECODE_ERRORS {
                        return Err(format!("OGG 音频帧持续解码失败: {msg}"));
                    }
                    continue;
                }
                Err(SymphError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(SymphError::IoError(ref io_err))
                    if io_err.kind() == io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(OggReadChunk::EndOfStream);
                }
                Err(e) => return Err(format!("内置 OGG 解码错误: {e}")),
            };

            let mut frames = decoded.frames();
            if frames == 0 {
                continue;
            }
            let spec = decoded.spec();
            let buf_sr = spec.rate().max(8_000);
            let buf_ch = spec.channels().count().max(1);
            if buf_sr != self.src_sr || buf_ch != self.src_ch {
                self.src_sr = buf_sr;
                self.src_ch = buf_ch;
                self.src_ch_positions = channel_positions(Some(spec.channels()), self.is_opus);
            }

            let total_samples = frames
                .checked_mul(buf_ch)
                .ok_or_else(|| "OGG 帧样本数溢出".to_string())?;
            if decoded.samples_interleaved() != total_samples {
                continue;
            }
            out.resize(total_samples, 0.0);
            decoded.copy_to_slice_interleaved::<f32, _>(&mut out[..total_samples]);

            // Frames before zero are not part of the song.
            let origin = self.start_ts.get().max(0) + self.pre_skip;
            let mut rel_ts = packet.pts.get().saturating_sub(origin);
            if self.is_opus && buf_sr == 48_000 {
                let end = frames.saturating_sub(packet.trim_end.get() as usize);
                let first = (-rel_ts).max(0) as usize;
                if first >= end {
                    continue;
                }
                out.truncate(end * buf_ch);
                out.drain(..first * buf_ch);
                frames = end - first;
                rel_ts += first as i64;
            }
            let sample_start_sec = if let Some(tb) = self.time_base {
                tb.calc_time(Timestamp::new(rel_ts.max(0)))
                    .map(|t| (t.as_nanos() as f64) * 1e-9)
                    .unwrap_or_else(|| {
                        self.last_seek_sec
                            + (self.decoded_frames_since_seek as f64) / (buf_sr as f64)
                    })
            } else {
                self.last_seek_sec + (self.decoded_frames_since_seek as f64) / (buf_sr as f64)
            };
            self.decoded_frames_since_seek = self
                .decoded_frames_since_seek
                .saturating_add(frames as u64);

            let Some(clip) = self.clip else {
                return Ok(OggReadChunk::Data {
                    frames,
                    src_sr: buf_sr,
                    src_ch: buf_ch,
                    sample_start_sec,
                });
            };
            // Neighbouring clips round the same boundary the same way: no sample is lost or doubled.
            let frame_at = |sec: f64| {
                ((sec - sample_start_sec) * buf_sr as f64).round().clamp(0.0, frames as f64) as usize
            };
            let first = frame_at(clip.start_sec);
            let end = clip.end_sec.map_or(frames, frame_at);
            if end == 0 {
                return Ok(OggReadChunk::EndOfStream);
            }
            if first >= end {
                continue;
            }
            out.truncate(end * buf_ch);
            out.drain(..first * buf_ch);
            return Ok(OggReadChunk::Data {
                frames: end - first,
                src_sr: buf_sr,
                src_ch: buf_ch,
                sample_start_sec: (sample_start_sec + first as f64 / buf_sr as f64
                    - clip.start_sec)
                    .max(0.0),
            });
        }
    }
}

impl BuiltinAudioReader for OggAudioReader {
    fn seek_to(&mut self, target_sec: f64) -> Result<(), String> {
        OggAudioReader::seek_to(self, target_sec)
    }

    fn read_interleaved_f32(&mut self, out: &mut Vec<f32>) -> Result<OggReadChunk, String> {
        OggAudioReader::read_interleaved_f32(self, out)
    }

    fn channel_positions(&self) -> &[u32] {
        &self.src_ch_positions
    }

    fn file_duration_sec(&self) -> f64 {
        self.file_dur_sec
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// Standard OGG CRC-32 (polynomial `0x04C11DB7`, MSB-first, no reflection, zero init/xor).
    fn ogg_crc32(data: &[u8]) -> u32 {
        let mut crc: u32 = 0;
        for &b in data {
            crc ^= (b as u32) << 24;
            for _ in 0..8 {
                if (crc & 0x8000_0000) != 0 {
                    crc = (crc << 1) ^ 0x04C1_1DB7;
                } else {
                    crc <<= 1;
                }
            }
        }
        crc
    }

    /// Builds a valid OGG page wrapping one or more logical packets with valid OggS header & CRC32.
    fn build_ogg_page(
        header_type: u8,
        granule_pos: u64,
        serial: u32,
        seq_no: u32,
        packets: &[&[u8]],
    ) -> Vec<u8> {
        let mut seg_table = Vec::new();
        let mut body = Vec::new();
        for pkt in packets {
            let mut rem = pkt.len();
            while rem >= 255 {
                seg_table.push(255u8);
                rem -= 255;
            }
            seg_table.push(rem as u8);
            body.extend_from_slice(pkt);
        }
        let mut page = Vec::with_capacity(27 + seg_table.len() + body.len());
        page.extend_from_slice(b"OggS");
        page.push(0); // capture version
        page.push(header_type);
        page.extend_from_slice(&granule_pos.to_le_bytes());
        page.extend_from_slice(&serial.to_le_bytes());
        page.extend_from_slice(&seq_no.to_le_bytes());
        page.extend_from_slice(&0u32.to_le_bytes()); // CRC placeholder
        page.push(seg_table.len() as u8);
        page.extend_from_slice(&seg_table);
        page.extend_from_slice(&body);
        let crc = ogg_crc32(&page);
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        page
    }

    /// Builds a valid RFC 7845 Ogg Opus stream with `num_frames` 20ms CELT stereo packets (48 kHz).
    fn synthesize_valid_ogg_opus_bytes(num_frames: usize) -> Vec<u8> {
        let serial = 0x1A2B_3C4D;
        let mut out = Vec::new();

        // Page 0 (BOS): OpusHead (stereo, 48 kHz, pre-skip = 312)
        let opus_head: [u8; 19] = [
            b'O', b'p', b'u', b's', b'H', b'e', b'a', b'd', 1, 2, 0x38, 0x01, 0x80, 0xBB, 0x00,
            0x00, 0x00, 0x00, 0,
        ];
        out.extend_from_slice(&build_ogg_page(0x02, 0, serial, 0, &[&opus_head]));

        // Page 1: OpusTags
        let mut opus_tags = Vec::new();
        opus_tags.extend_from_slice(b"OpusTags");
        let vendor = b"AM-Light-Test";
        opus_tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        opus_tags.extend_from_slice(vendor);
        opus_tags.extend_from_slice(&0u32.to_le_bytes()); // 0 user comments
        out.extend_from_slice(&build_ogg_page(0x00, 0, serial, 1, &[&opus_tags]));

        // Audio pages: 20 ms Fullband stereo CELT packets (960 samples @ 48 kHz each)
        // Use a valid CELT stereo packet (`[0xFC, 0xFF, 0xFE]` = 20ms FB stereo).
        let pkt: [u8; 3] = [0xFC, 0xFF, 0xFE];
        for i in 0..num_frames {
            let is_last = i + 1 == num_frames;
            let hdr_ty = if is_last { 0x04 } else { 0x00 };
            let granule = ((i + 1) as u64) * 960;
            out.extend_from_slice(&build_ogg_page(
                hdr_ty,
                granule,
                serial,
                (i + 2) as u32,
                &[&pkt],
            ));
        }
        out
    }

    #[test]
    fn ogg_extension_and_magic_detection_covers_ogg_oga_opus_and_urls() {
        assert!(is_ogg_extension_or_ext(r"E:\Music\track.ogg", ""));
        assert!(is_ogg_extension_or_ext(r"E:\Music\track.OGG", ""));
        assert!(is_ogg_extension_or_ext(r"E:\Music\track.oga", ""));
        assert!(is_ogg_extension_or_ext(r"E:\Music\track.opus", ""));
        assert!(is_ogg_extension_or_ext("http://127.0.0.1:9999/audio.ogg?token=abc", ""));
        assert!(is_ogg_extension_or_ext(r"E:\Music\no_ext", "ogg"));
        assert!(is_ogg_extension_or_ext(r"E:\Music\no_ext", ".opus"));
        assert!(!is_ogg_extension_or_ext(r"E:\Music\song.flac", "flac"));
        assert!(!is_ogg_extension_or_ext(r"E:\Music\song.mp3", "mp3"));

        let tmp = std::env::temp_dir().join(format!(
            "am_light_ogg_magic_test_{}.bin",
            std::process::id()
        ));
        let bytes = synthesize_valid_ogg_opus_bytes(5);
        std::fs::write(&tmp, &bytes).expect("write ogg magic test file");
        assert!(is_ogg_magic_file(&tmp));
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn opus_songs_have_neither_the_encoders_lead_in_nor_its_padding() {
        // As an encoder writes it: the last page ends 300 frames before its packet does.
        let mut bytes = synthesize_valid_ogg_opus_bytes(10);
        let last = bytes.len() - 31;
        assert_eq!(&bytes[last..last + 4], b"OggS");
        let end = 10 * 960 - 300u64;
        bytes.truncate(last);
        bytes.extend_from_slice(&build_ogg_page(0x04, end, 0x1A2B_3C4D, 11, &[&[0xFC, 0xFF, 0xFE]]));
        let mut hint = Hint::new();
        hint.with_extension("opus");
        let mut reader =
            OggAudioReader::from_media_source(Box::new(Cursor::new(bytes)), &hint, None).unwrap();
        let mut read_all = |from: Option<f64>| {
            if let Some(sec) = from {
                reader.seek_to(sec).unwrap();
            }
            let (mut buf, mut first, mut frames_read) = (Vec::new(), None, 0);
            while let OggReadChunk::Data { frames, sample_start_sec, .. } =
                reader.read_interleaved_f32(&mut buf).unwrap()
            {
                assert_eq!(buf.len(), frames * 2);
                first.get_or_insert(sample_start_sec);
                frames_read += frames;
            }
            (first.unwrap(), frames_read as f64 / 48_000.0)
        };
        let song = (end - 312) as f64 / 48_000.0;
        for from in [None, Some(0.0), Some(0.1)] {
            let (first, length) = read_all(from);
            assert!((first + length - song).abs() < 1e-6, "{first} + {length} != {song}");
            assert!((0.0..=from.unwrap_or(0.0)).contains(&first));
        }
    }

    #[test]
    fn built_in_ogg_reader_decodes_seeks_and_reaches_eof_on_real_ogg_opus_file() {
        let bytes = synthesize_valid_ogg_opus_bytes(40); // 40 * 20ms = 0.80s @ 48 kHz
        let tmp = std::env::temp_dir().join(format!(
            "am_light_issue9_test_{}.ogg",
            std::process::id()
        ));
        std::fs::write(&tmp, &bytes).expect("write test .ogg file");

        let mut reader = OggAudioReader::open(tmp.to_str().unwrap(), "ogg")
            .expect("built-in OggAudioReader must open .ogg without Windows MF");
        assert_eq!(reader.src_sr, 48_000);
        assert_eq!(reader.src_ch, 2);
        assert!(
            reader.file_dur_sec >= 0.70 && reader.file_dur_sec <= 0.90,
            "expected ~0.80s duration, got {}",
            reader.file_dur_sec
        );

        // Decode through EOF and confirm real interleaved stereo f32 PCM frames are emitted
        let mut buf = Vec::new();
        let mut total_frames = 0usize;
        let mut last_ts = -1.0f64;
        loop {
            match reader
                .read_interleaved_f32(&mut buf)
                .expect("decode ogg opus frame")
            {
                OggReadChunk::Data {
                    frames,
                    src_sr,
                    src_ch,
                    sample_start_sec,
                } => {
                    assert_eq!(src_sr, 48_000);
                    assert_eq!(src_ch, 2);
                    assert_eq!(buf.len(), frames * 2);
                    assert!(sample_start_sec >= last_ts - 0.001);
                    last_ts = sample_start_sec;
                    total_frames += frames;
                }
                OggReadChunk::FormatChanged { .. } => {}
                OggReadChunk::EndOfStream => break,
            }
        }
        assert_eq!(total_frames, 40 * 960 - 312, "without the pre-skip");
        assert!((reader.file_dur_sec - total_frames as f64 / 48_000.0).abs() < 1e-6);

        // Seek back to 0.40s and verify resumed playback emits aligned timestamps and finishes cleanly
        reader.seek_to(0.40).expect("seek inside .ogg must succeed");
        let mut post_seek_frames = 0usize;
        let mut first_post_seek_ts = None;
        loop {
            match reader
                .read_interleaved_f32(&mut buf)
                .expect("decode after seek")
            {
                OggReadChunk::Data {
                    frames,
                    sample_start_sec,
                    ..
                } => {
                    if first_post_seek_ts.is_none() {
                        first_post_seek_ts = Some(sample_start_sec);
                    }
                    post_seek_frames += frames;
                }
                OggReadChunk::FormatChanged { .. } => {}
                OggReadChunk::EndOfStream => break,
            }
        }
        assert!(post_seek_frames > 10_000 && post_seek_frames < total_frames);
        let first_ts = first_post_seek_ts.expect("at least one frame after seek");
        assert!(
            first_ts >= 0.25 && first_ts <= 0.50,
            "expected post-seek timestamp near 0.40s, got {first_ts:.3}s"
        );

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn a_stream_that_stops_early_is_an_error_and_not_the_end() {
        use std::io::Write;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/stream.wav", listener.local_addr().unwrap());
        let total = LoopbackHttpRangeMediaSource::READ_AHEAD_BYTES * 2;
        let server = std::thread::spawn(move || {
            for body_len in [LoopbackHttpRangeMediaSource::READ_AHEAD_BYTES as usize, 0] {
                let (mut sock, _) = listener.accept().expect("accept");
                let _ = sock.read(&mut [0u8; 2048]);
                let head = format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-1/{total}\r\n\r\n");
                let _ = sock.write_all(head.as_bytes());
                let _ = sock.write_all(&vec![7u8; body_len]);
            }
        });
        let mut source = LoopbackHttpRangeMediaSource::open(&url).expect("open");
        let mut half = vec![0u8; total as usize / 2];
        source.read_exact(&mut half).expect("first half");
        let err = source.read(&mut half).expect_err("the rest is missing");
        assert_ne!(err.kind(), io::ErrorKind::UnexpectedEof);
        server.join().unwrap();
    }

    #[test]
    fn loopback_http_range_source_streams_and_seeks_ogg_container() {
        use std::io::Write;
        use std::net::TcpListener;

        let data = std::sync::Arc::new(synthesize_valid_ogg_opus_bytes(25));
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback test server");
        let port = listener.local_addr().unwrap().port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_srv = stop.clone();
        let data_srv = data.clone();
        let srv = std::thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            while !stop_srv.load(std::sync::atomic::Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut sock, _)) => {
                        let _ = sock.set_nonblocking(false);
                        let mut req_buf = [0u8; 2048];
                        let n = sock.read(&mut req_buf).unwrap_or(0);
                        let req_str = String::from_utf8_lossy(&req_buf[..n]);
                        let total = data_srv.len();
                        let mut start = 0usize;
                        let mut end = total.saturating_sub(1);
                        for line in req_str.lines() {
                            if let Some(rest) = line
                                .strip_prefix("Range: bytes=")
                                .or_else(|| line.strip_prefix("range: bytes="))
                            {
                                if let Some((a, b)) = rest.trim().split_once('-') {
                                    start = a.parse().unwrap_or(0);
                                    end = b.parse().unwrap_or(total - 1).min(total - 1);
                                }
                            }
                        }
                        if start >= total {
                            let _ = write!(sock, "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n");
                            continue;
                        }
                        let slice = &data_srv[start..=end];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/ogg\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes());
                        let _ = sock.write_all(slice);
                    }
                    Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(StdDuration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let url = format!("http://127.0.0.1:{port}/stream.ogg");
        let mut reader =
            OggAudioReader::open(&url, "ogg").expect("open OGG over loopback Range proxy");
        assert_eq!(reader.src_sr, 48_000);
        assert_eq!(reader.src_ch, 2);

        let mut buf = Vec::new();
        let mut got_frames = 0usize;
        while let Ok(chunk) = reader.read_interleaved_f32(&mut buf) {
            match chunk {
                OggReadChunk::Data { frames, .. } => got_frames += frames,
                OggReadChunk::FormatChanged { .. } => {}
                OggReadChunk::EndOfStream => break,
            }
        }
        assert!(got_frames >= 20_000, "got only {got_frames} frames over HTTP range");

        reader.seek_to(0.20).expect("HTTP range OGG seek");
        let chunk = reader.read_interleaved_f32(&mut buf).expect("decode after HTTP seek");
        assert!(matches!(chunk, OggReadChunk::Data { frames, .. } if frames > 0));

        stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = srv.join();
    }

    #[test]
    fn symphonia_memory_cursor_smoke_handles_invalid_ogg_cleanly() {
        let mut hint = Hint::new();
        hint.with_extension("ogg");
        let err = OggAudioReader::from_media_source(
            Box::new(Cursor::new(b"NOT_AN_OGG_FILE_PAYLOAD".to_vec())),
            &hint,
            None,
        )
        .err()
        .expect("corrupt data must return clean Err");
        assert!(err.contains("OGG"));
    }

    #[test]
    fn multibyte_cjk_and_hash_windows_paths_never_panic_on_open_or_ext_check() {
        // Exact failing shape from crash_latest.log: byte index 7 falls inside '全' (bytes 5..8),
        // and directory `MC#` contains a literal `#`.
        let cjk_hash_path = r"E:\E_全部媒体\OLD_G\G\MC#\osu!\Songs\100\audio.ogg";
        assert!(is_ogg_extension_or_ext(cjk_hash_path, ""));
        assert!(is_ogg_extension_or_ext(r"全媒体.ogg", ""));
        assert!(is_ogg_extension_or_ext(r"E:\音乐#1\歌曲.opus", ""));
        assert!(!is_http_url(cjk_hash_path));
        assert!(!is_http_url("全媒体音乐"));
        assert!(is_http_url("HTTP://127.0.0.1:8080/a.ogg?k=1#frag"));
        assert!(is_http_url("  https://example.com/a.opus"));

        // Opening a non-existent CJK path crossing byte boundary 7/8 must return Err, never panic.
        let open_err = OggAudioReader::open(cjk_hash_path, "")
            .err()
            .expect("non-existent path must return clean Err");
        assert!(open_err.contains("无法打开 OGG 音频文件"));

        // Opening and decoding a REAL file under a directory containing CJK + `#` must succeed.
        let dir = std::env::temp_dir().join(format!("E_全部媒体_MC#_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create CJK + # temp dir");
        let file_path = dir.join("测试音轨.ogg");
        let bytes = synthesize_valid_ogg_opus_bytes(12);
        std::fs::write(&file_path, &bytes).expect("write CJK .ogg file");

        let mut reader = OggAudioReader::open(file_path.to_str().unwrap(), "")
            .expect("must open real .ogg inside CJK + # path");
        let mut pcm = Vec::new();
        let chunk = reader
            .read_interleaved_f32(&mut pcm)
            .expect("must decode real .ogg inside CJK + # path");
        assert!(matches!(chunk, OggReadChunk::Data { frames, .. } if frames > 0));

        let _ = std::fs::remove_file(&file_path);
        let _ = std::fs::remove_dir(&dir);
    }

    fn flac_crc8(data: &[u8]) -> u8 {
        let mut crc: u8 = 0;
        for &b in data {
            crc ^= b;
            for _ in 0..8 {
                if (crc & 0x80) != 0 {
                    crc = (crc << 1) ^ 0x07;
                } else {
                    crc <<= 1;
                }
            }
        }
        crc
    }

    fn flac_crc16(data: &[u8]) -> u16 {
        let mut crc: u16 = 0;
        for &b in data {
            crc ^= (b as u16) << 8;
            for _ in 0..8 {
                if (crc & 0x8000) != 0 {
                    crc = (crc << 1) ^ 0x8005;
                } else {
                    crc <<= 1;
                }
            }
        }
        crc
    }

    fn push_flac_utf8_u64(out: &mut Vec<u8>, val: u64) {
        if val < 0x80 {
            out.push(val as u8);
        } else if val < 0x800 {
            out.push(0xC0 | ((val >> 6) as u8));
            out.push(0x80 | ((val & 0x3F) as u8));
        } else if val < 0x10000 {
            out.push(0xE0 | ((val >> 12) as u8));
            out.push(0x80 | (((val >> 6) & 0x3F) as u8));
            out.push(0x80 | ((val & 0x3F) as u8));
        } else {
            out.push(0xF0 | ((val >> 18) as u8));
            out.push(0x80 | (((val >> 12) & 0x3F) as u8));
            out.push(0x80 | (((val >> 6) & 0x3F) as u8));
            out.push(0x80 | ((val & 0x3F) as u8));
        }
    }

    /// Synthesizes a standards-compliant 16-bit/44.1kHz stereo FLAC WITHOUT any `SEEKTABLE`
    /// metadata block (the exact shape Windows Media Foundation fails to seek and resets to 0:00).
    /// Each frame carries a distinct constant amplitude (`frame_idx`) so post-seek audio identity
    /// is verified to the exact frame.
    fn synthesize_seektableless_flac(num_frames: usize, prepend_id3v2: bool) -> Vec<u8> {
        let block_size: u16 = 4096;
        let sample_rate: u32 = 44_100;
        let total_samples: u64 = (num_frames as u64) * (block_size as u64);

        let mut out = Vec::new();
        if prepend_id3v2 {
            // Minimal valid ID3v2.3 header with 16 bytes of zeroed padding before `fLaC`.
            out.extend_from_slice(b"ID3\x03\x00\x00\x00\x00\x00\x10");
            out.extend_from_slice(&[0u8; 16]);
        }

        out.extend_from_slice(b"fLaC");
        // Last metadata block (bit 7 = 1) + STREAMINFO (type 0), length = 34 bytes (NO SEEKTABLE).
        out.extend_from_slice(&[0x80, 0x00, 0x00, 34]);
        let mut si = [0u8; 34];
        si[0..2].copy_from_slice(&block_size.to_be_bytes());
        si[2..4].copy_from_slice(&block_size.to_be_bytes());
        // sr (20 bits) | (channels-1) (3 bits = 1) | (bps-1) (5 bits = 15) | total_samples (36 bits)
        let packed: u64 = ((sample_rate as u64) << 44)
            | (1u64 << 41)
            | (15u64 << 36)
            | (total_samples & 0x000F_FFFF_FFFF);
        si[10..18].copy_from_slice(&packed.to_be_bytes());
        out.extend_from_slice(&si);

        for idx in 0..num_frames {
            let mut frame = Vec::with_capacity(32);
            // Sync code 0xFFF8 (fixed blocksize), block size code 0xC (4096) | sr code 0x9 (44.1kHz)
            frame.push(0xFF);
            frame.push(0xF8);
            frame.push(0xC9);
            // Channel assignment 0x1 (stereo independent) | sample size 0x4 (16-bit) | reserved 0
            frame.push(0x18);
            push_flac_utf8_u64(&mut frame, idx as u64);
            let crc8 = flac_crc8(&frame);
            frame.push(crc8);

            // Two SUBFRAME_CONSTANT channels (each: 0x00 header byte + 16-bit big-endian sample).
            let amp = (((idx as i32) * 100) + 1000).min(30_000) as i16;
            frame.push(0x00);
            frame.extend_from_slice(&amp.to_be_bytes());
            frame.push(0x00);
            frame.extend_from_slice(&(-amp).to_be_bytes());

            let crc16 = flac_crc16(&frame);
            frame.extend_from_slice(&crc16.to_be_bytes());
            out.extend_from_slice(&frame);
        }
        out
    }

    #[test]
    fn flac_without_seektable_and_id3_seeks_accurately_never_resets_to_zero() {
        for prepend_id3 in [false, true] {
            // 360 frames * 4096 samples / 44100 Hz ~= 33.4 seconds (well past MF's 15s cap!).
            let flac_bytes = synthesize_seektableless_flac(360, prepend_id3);
            let dir = std::env::temp_dir().join(format!(
                "am_light_flac_seek_test_{}_{}",
                std::process::id(),
                prepend_id3 as u8
            ));
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join("no_seektable.flac");
            std::fs::write(&path, &flac_bytes).expect("write synthetic FLAC");

            assert!(is_flac_extension_or_ext(path.to_str().unwrap(), ""));
            assert!(is_flac_magic_file(&path));

            let mut reader = OggAudioReader::open(path.to_str().unwrap(), "flac")
                .expect("Symphonia must open seektable-less FLAC");
            assert_eq!(reader.src_sr, 44_100);
            assert_eq!(reader.src_ch, 2);
            assert_eq!(reader.native_bps, Some(16));
            assert!(reader.file_dur_sec > 30.0);

            let mut pcm = Vec::new();
            // Seek forward past 20s (far beyond MF's 15s preroll cutoff): MUST land near 22.0s, never 0.0s!
            reader.seek_to(22.0).expect("forward seek to 22.0s");
            match reader
                .read_interleaved_f32(&mut pcm)
                .expect("decode after 22s seek")
            {
                OggReadChunk::Data {
                    frames,
                    sample_start_sec,
                    ..
                } => {
                    assert_eq!(frames, 4096);
                    assert!(
                        (sample_start_sec - 22.0).abs() < 0.15,
                        "expected ~22.0s after seek (id3={prepend_id3}), got {sample_start_sec:.3}s"
                    );
                }
                other => panic!("expected Data chunk after 22s seek, got {other:?}"),
            }

            // Seek backward to 8.5s: must also land near 8.5s!
            reader.seek_to(8.5).expect("backward seek to 8.5s");
            match reader
                .read_interleaved_f32(&mut pcm)
                .expect("decode after 8.5s seek")
            {
                OggReadChunk::Data {
                    frames,
                    sample_start_sec,
                    ..
                } => {
                    assert_eq!(frames, 4096);
                    assert!(
                        (sample_start_sec - 8.5).abs() < 0.15,
                        "expected ~8.5s after backward seek (id3={prepend_id3}), got {sample_start_sec:.3}s"
                    );
                }
                other => panic!("expected Data chunk after 8.5s seek, got {other:?}"),
            }

            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_dir(&dir);
        }
    }

    #[test]
    fn neighbouring_clips_join_without_losing_or_repeating_a_sample() {
        let path = std::env::temp_dir().join(format!("amlight_clip_{}.wav", std::process::id()));
        std::fs::write(&path, crate::local_media::numbered_test_wav()).unwrap();
        let read = |clip: Option<AudioClip>, from: f64| {
            let mut reader = OggAudioReader::open(path.to_str().unwrap(), "").unwrap();
            if let Some(clip) = clip {
                reader = reader.with_clip(clip).unwrap();
                assert!((reader.file_dur_sec - clip.duration_sec()).abs() < 1e-6);
            }
            if from > 0.0 {
                reader.seek_to(from).unwrap();
            }
            let (mut all, mut buf, mut first_sec) = (Vec::new(), Vec::new(), None);
            while let OggReadChunk::Data { frames, src_ch, sample_start_sec, .. } =
                reader.read_interleaved_f32(&mut buf).unwrap()
            {
                assert_eq!(buf.len(), frames * src_ch);
                first_sec.get_or_insert(sample_start_sec);
                all.extend_from_slice(&buf);
            }
            (all, first_sec.unwrap_or(-1.0))
        };
        let cuts = [0.0f64, 1.0 + 1.0 / 75.0, 2.0 + 74.0 / 75.0];
        let clip = |i: usize| AudioClip {
            start_sec: cuts[i],
            end_sec: cuts.get(i + 1).copied(),
            file_dur_sec: 3.0,
        };
        let whole = read(None, 0.0).0;
        let mut joined = Vec::new();
        for i in 0..cuts.len() {
            let (part, first_sec) = read(Some(clip(i)), 0.0);
            assert!(first_sec.abs() < 1e-6, "a clip starts at 0, not {first_sec}");
            joined.extend(part);
        }
        assert_eq!(joined.len(), whole.len());
        assert!(joined == whole);

        // Seeking inside a clip stays inside it.
        let (tail, at) = read(Some(clip(1)), 1.0);
        assert!((0.0..=1.0).contains(&at));
        let end = (cuts[2] * 44_100.0).round() as usize * 2;
        assert!(whole[..end].ends_with(&tail));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn buffered_builtin_reader_predecodes_nonblocking_and_discards_stale_chunks_on_seek() {
        struct FakeSlowReader {
            idx: usize,
            delay_ms: u64,
        }
        impl BuiltinAudioReader for FakeSlowReader {
            fn seek_to(&mut self, target_sec: f64) -> Result<(), String> {
                self.idx = (target_sec.round() as usize) * 100;
                Ok(())
            }
            fn read_interleaved_f32(&mut self, out: &mut Vec<f32>) -> Result<OggReadChunk, String> {
                if self.delay_ms > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(self.delay_ms));
                }
                if self.idx >= 1000 {
                    return Ok(OggReadChunk::EndOfStream);
                }
                let tag = self.idx as f32;
                self.idx += 1;
                out.clear();
                out.extend_from_slice(&[tag, tag, tag, tag]);
                Ok(OggReadChunk::Data {
                    frames: 2,
                    src_sr: 48_000,
                    src_ch: 2,
                    sample_start_sec: f64::from(tag) * 0.01,
                })
            }
            fn channel_positions(&self) -> &[u32] {
                &[]
            }
            fn file_duration_sec(&self) -> f64 {
                10.0
            }
        }

        let mut reader = BufferedBuiltinReader::spawn(
            Box::new(FakeSlowReader { idx: 0, delay_ms: 8 }),
            64,
            "am-test-buffered-dec",
        )
        .expect("spawn buffered reader");

        // Immediately after spawn, try_read must return None without stalling if nothing ready yet,
        // then return pre-decoded chunks once the background thread produces them.
        let mut buf = Vec::new();
        let _ = reader.try_read_interleaved_f32(&mut buf);
        std::thread::sleep(std::time::Duration::from_millis(45));
        let first = reader
            .try_read_interleaved_f32(&mut buf)
            .expect("queued chunk ready")
            .expect("chunk ok");
        assert!(matches!(first, OggReadChunk::Data { frames: 2, .. }));
        assert_eq!(buf[0], 0.0);

        // Seek must discard all pre-buffered pre-seek chunks and deliver post-seek tag 500.
        reader.seek_to(5.0).expect("seek ok");
        let after = reader.read_interleaved_f32(&mut buf).expect("post-seek chunk");
        assert!(matches!(after, OggReadChunk::Data { frames: 2, .. }));
        assert_eq!(buf[0], 500.0);
    }

    #[test]
    fn buffered_builtin_reader_refills_smoothly_and_syncs_visual_hooks() {
        use std::sync::{Arc, Mutex};

        struct HookReader {
            idx: usize,
            pending_hook_val: Option<usize>,
        }
        impl BuiltinAudioReader for HookReader {
            fn seek_to(&mut self, target_sec: f64) -> Result<(), String> {
                self.idx = target_sec.round() as usize;
                self.pending_hook_val = None;
                Ok(())
            }
            fn read_interleaved_f32(&mut self, out: &mut Vec<f32>) -> Result<OggReadChunk, String> {
                let id = self.idx;
                self.idx += 1;
                self.pending_hook_val = Some(id);
                out.clear();
                out.resize(1536 * 2, id as f32);
                Ok(OggReadChunk::Data {
                    frames: 1536,
                    src_sr: 48_000,
                    src_ch: 2,
                    sample_start_sec: id as f64 * 0.032,
                })
            }
            fn take_visual_hook(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
                let id = self.pending_hook_val.take()?;
                let log = Arc::clone(&LOG);
                Some(Box::new(move || {
                    log.lock().unwrap().push(id);
                }))
            }
            fn channel_positions(&self) -> &[u32] {
                &[]
            }
            fn file_duration_sec(&self) -> f64 {
                10.0
            }
        }

        static LOG: once_cell::sync::Lazy<Arc<Mutex<Vec<usize>>>> =
            once_cell::sync::Lazy::new(|| Arc::new(Mutex::new(Vec::new())));

        // 1. Immediate mode: hooks fire strictly in order on pop (never during pre-decode fill).
        LOG.lock().unwrap().clear();
        let mut imm = BufferedBuiltinReader::spawn(
            Box::new(HookReader {
                idx: 0,
                pending_hook_val: None,
            }),
            4096, // cap=4096 (3 chunks of 1536 = 4608 >= 4096)
            "am-test-hook-imm",
        )
        .expect("spawn immediate hook reader");
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert!(
            LOG.lock().unwrap().is_empty(),
            "pre-decoding must not invoke visual hooks ahead of consumption"
        );
        let mut buf = Vec::new();
        for expected in 0..5 {
            let chunk = imm.read_interleaved_f32(&mut buf).expect("read imm");
            assert!(matches!(chunk, OggReadChunk::Data { frames: 1536, .. }));
            assert_eq!(buf[0], expected as f32);
            // Smooth 1-for-1 refill: after popping a single chunk, worker immediately wakes and
            // refills back up to `max_frames` without waiting for a 2/3 hysteresis drop.
            std::thread::sleep(std::time::Duration::from_millis(10));
            let queued = imm.shared.0.lock().unwrap().queued_frames;
            assert!(
                queued >= 4096,
                "expected smooth refill back to >=4096 after pop #{expected}, got {queued}"
            );
        }
        assert_eq!(*LOG.lock().unwrap(), vec![0, 1, 2, 3, 4]);

        // 2. Deferred mode: hooks are returned via take_visual_hook() and discarded on seek_to.
        LOG.lock().unwrap().clear();
        let mut def = BufferedBuiltinReader::spawn_deferred_visual(
            Box::new(HookReader {
                idx: 10,
                pending_hook_val: None,
            }),
            4096,
            "am-test-hook-def",
        )
        .expect("spawn deferred hook reader");
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = def.read_interleaved_f32(&mut buf).expect("read def 10");
        assert!(LOG.lock().unwrap().is_empty());
        let h10 = def.take_visual_hook().expect("hook for chunk 10");
        let _ = def.read_interleaved_f32(&mut buf).expect("read def 11");
        def.seek_to(50.0).expect("seek def");
        assert!(def.take_visual_hook().is_none(), "seek must clear pending visual hook");
        h10();
        let _ = def.read_interleaved_f32(&mut buf).expect("read def 50");
        assert_eq!(buf[0], 50.0);
        def.take_visual_hook().expect("hook for chunk 50")();
        assert_eq!(*LOG.lock().unwrap(), vec![10, 50]);
    }
}
