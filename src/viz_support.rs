use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPrefs {
    pub lossless_enabled: bool,
    pub streaming_audio_quality: i64,
    pub download_audio_quality: i64,
    pub dolby_atmos_setting: i64,
    pub download_multichannel_audio: bool,
    pub sound_check_enabled: bool,
    pub crossfade_songs_enabled: bool,
    pub crossfade_songs_seconds: i64,
    pub library_location_url: Option<String>,
}

impl Default for AudioPrefs {
    fn default() -> Self {
        Self {
            lossless_enabled: true,
            streaming_audio_quality: 20,
            download_audio_quality: 20,
            dolby_atmos_setting: 10,
            download_multichannel_audio: false,
            sound_check_enabled: false,
            crossfade_songs_enabled: false,
            crossfade_songs_seconds: 6,
            library_location_url: None,
        }
    }
}

impl AudioPrefs {
    pub fn sanitized(&self) -> Self {
        let norm_tier = |v: i64| -> i64 {
            if v >= 20 {
                20
            } else if v >= 15 {
                15
            } else {
                10
            }
        };
        let norm_atmos = match self.dolby_atmos_setting {
            20 => 20,
            30 => 30,
            _ => 10,
        };
        Self {
            lossless_enabled: self.lossless_enabled,
            streaming_audio_quality: norm_tier(self.streaming_audio_quality),
            download_audio_quality: norm_tier(self.download_audio_quality),
            dolby_atmos_setting: norm_atmos,
            download_multichannel_audio: self.download_multichannel_audio,
            sound_check_enabled: self.sound_check_enabled,
            crossfade_songs_enabled: self.crossfade_songs_enabled,
            crossfade_songs_seconds: self.crossfade_songs_seconds.clamp(1, 12),
            library_location_url: self.library_location_url.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VizTrackMeta {
    pub active: bool,
    pub status: String,
    pub title: String,
    pub artist: String,
    pub position_sec: f64,
    pub duration_sec: f64,
}

#[cfg(feature = "full-app")]
impl From<&crate::smtc::SmtcState> for VizTrackMeta {
    fn from(st: &crate::smtc::SmtcState) -> Self {
        Self {
            active: st.active,
            status: st.status.clone(),
            title: st.title.clone(),
            artist: st.artist.clone(),
            position_sec: st.position_sec,
            duration_sec: st.duration_sec,
        }
    }
}

#[cfg(target_os = "windows")]
mod com_sec {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::Once;

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_coinit: u32) -> i32;
        fn CoUninitialize();
        fn CoInitializeSecurity(
            p_sec_desc: *mut c_void,
            c_auth_svc: i32,
            as_auth_svc: *mut c_void,
            p_reserved1: *mut c_void,
            dw_authn_level: u32,
            dw_imp_level: u32,
            p_auth_list: *mut c_void,
            dw_capabilities: u32,
            p_reserved3: *mut c_void,
        ) -> i32;
    }

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        unsafe fn init_mta() -> Self {
            let hr = CoInitializeEx(null_mut(), 0); // COINIT_MULTITHREADED = 0
            Self {
                should_uninit: hr == 0 || hr == 1,
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    static COM_SEC_ONCE: Once = Once::new();
    static COM_SEC_HR: AtomicI32 = AtomicI32::new(i32::MIN);

    pub fn init_process_com_security() -> i32 {
        unsafe {
            COM_SEC_ONCE.call_once(|| {
                // NULL security descriptor + RPC_C_AUTHN_LEVEL_NONE disables DCOM ACL rejection
                // for reverse callbacks from MSIX AppContainer `AMPLibraryAgent.exe`.
                let mut hr = CoInitializeSecurity(
                    null_mut(),
                    -1,
                    null_mut(),
                    null_mut(),
                    1, // RPC_C_AUTHN_LEVEL_NONE
                    2, // RPC_C_IMP_LEVEL_IDENTIFY
                    null_mut(),
                    0, // EOAC_NONE
                    null_mut(),
                );
                if hr == 0x8004_01F0u32 as i32 {
                    let _com_guard = ComGuard::init_mta();
                    hr = CoInitializeSecurity(
                        null_mut(),
                        -1,
                        null_mut(),
                        null_mut(),
                        1, // RPC_C_AUTHN_LEVEL_NONE
                        2, // RPC_C_IMP_LEVEL_IDENTIFY
                        null_mut(),
                        0,
                        null_mut(),
                    );
                }
                if hr == 0x8001_0119u32 as i32 {
                    hr = 0;
                }
                COM_SEC_HR.store(hr, Ordering::Release);
            });
            COM_SEC_HR.load(Ordering::Acquire)
        }
    }

    pub fn com_security_init_hr() -> i32 {
        COM_SEC_HR.load(Ordering::Acquire)
    }
}

#[cfg(not(target_os = "windows"))]
mod com_sec {
    pub fn init_process_com_security() -> i32 {
        0
    }

    pub fn com_security_init_hr() -> i32 {
        0
    }
}

pub use com_sec::{com_security_init_hr, init_process_com_security};

fn is_mzstatic_size_tail(tail: &str) -> bool {
    let Some((w_str, rest)) = tail.split_once('x') else {
        return false;
    };
    if w_str.is_empty() || w_str.len() > 4 || !w_str.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let h_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if h_len == 0 || h_len > 4 {
        return false;
    }
    let h_str = &rest[..h_len];
    let suffix = &rest[h_len..];
    if suffix.is_empty() || !suffix.contains('.') {
        return false;
    }
    let (Ok(w), Ok(h)) = (w_str.parse::<u32>(), h_str.parse::<u32>()) else {
        return false;
    };
    (16..=8192).contains(&w) && (16..=8192).contains(&h)
}

/// Returns `true` when `base` is hosted on `*.music.126.net` and `query` is strictly a pure
/// NetEase resize parameter `param=<W>y<H>` (or `<W>x<H>`) with dimensions in `16..=8192`
/// and no additional query parameters.
fn is_netease_music126_resize_query(base: &str, query: &str) -> bool {
    let Some(after_scheme) = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = after_scheme.split('/').next().unwrap_or("");
    let host = authority.split(':').next().unwrap_or("");
    let is_music126 = host.eq_ignore_ascii_case("music.126.net")
        || (host.len() > ".music.126.net".len()
            && host
                .get(host.len() - ".music.126.net".len()..)
                .is_some_and(|s| s.eq_ignore_ascii_case(".music.126.net")));
    if !is_music126 {
        return false;
    }
    let Some(dims) = query.strip_prefix("param=") else {
        return false;
    };
    let Some(sep_idx) = dims.find(|c| c == 'y' || c == 'Y' || c == 'x' || c == 'X') else {
        return false;
    };
    let w_str = &dims[..sep_idx];
    let h_str = &dims[sep_idx + 1..];
    if w_str.is_empty()
        || h_str.is_empty()
        || !w_str.bytes().all(|b| b.is_ascii_digit())
        || !h_str.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    let (Ok(w), Ok(h)) = (w_str.parse::<u32>(), h_str.parse::<u32>()) else {
        return false;
    };
    (16..=8192).contains(&w) && (16..=8192).contains(&h)
}

/// Zero-allocation `&str` variant of [`artwork_canonical_stem`]: normalizes an Apple Music / mzstatic
/// artwork URL across sizes (`120x120`, `240x240`, `360x360`, `600x600`) AND NetEase `*.music.126.net`
/// resize-only `?param=<W>y<H>` URLs to a single canonical identity stem with ZERO heap allocation.
/// Strictly preserves `smtc://` keys, signed/generated query URLs (e.g. `.../gen/1200x1200AM.*.jpg?...`),
/// and non-dimension CDN filenames so distinct covers NEVER collide.
pub fn artwork_canonical_stem_ref(url: &str) -> &str {
    let t = url.trim();
    if t.starts_with("smtc://") || (!t.starts_with("http://") && !t.starts_with("https://")) {
        return t;
    }
    // Query-bearing URLs (including Apple's `/gen/1200x1200AM.*.jpg?c1=...&t=...` generated playlist art
    // and signed blobstore URLs) distinguish artwork by query params and must NEVER be collapsed,
    // EXCEPT pure NetEase `*.music.126.net` `?param=<W>y<H>` resize suffixes.
    if let Some(q_idx) = t.find('?') {
        let base = &t[..q_idx];
        let query = &t[q_idx + 1..];
        if is_netease_music126_resize_query(base, query) {
            return base;
        }
        return t;
    }
    if let Some(slash) = t.rfind('/') {
        let tail = &t[slash + 1..];
        if is_mzstatic_size_tail(tail) {
            return &t[..slash];
        }
    }
    t
}

/// Owned `String` wrapper over [`artwork_canonical_stem_ref`] for backwards compatibility.
pub fn artwork_canonical_stem(url: &str) -> String {
    artwork_canonical_stem_ref(url).to_string()
}

/// Returns `true` for Chinese Hanzi / CJK Ideographs, Japanese Hiragana / Katakana,
/// Korean Hangul / Jamo, and Bopomofo characters (which always animate per-`字`).
pub fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x11FF // Hangul Jamo
            | 0x2E80..=0x2FDF // CJK Radicals / Kangxi
            | 0x3005..=0x3007 // Ideographic iteration / zero (`々`, `〆`, `〇`)
            | 0x3040..=0x30FF // Hiragana & Katakana
            | 0x3100..=0x312F // Bopomofo
            | 0x3130..=0x318F // Hangul Compatibility Jamo
            | 0x31F0..=0x31FF // Katakana Phonetic Extensions
            | 0x3400..=0x4DBF // CJK Unified Ideographs Extension A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xA960..=0xA97F // Hangul Jamo Extended-A
            | 0xAC00..=0xD7FF // Hangul Syllables & Extended-B
            | 0xF900..=0xFAFF // CJK Compatibility Ideographs
            | 0xFF65..=0xFF9F // Halfwidth Katakana
            | 0x20000..=0x323AF // CJK Unified Ideographs Extensions B..G
    )
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WasapiGuid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

pub const WASAPI_SUBTYPE_IEEE_FLOAT: WasapiGuid = WasapiGuid {
    data1: 0x0000_0003,
    data2: 0x0000,
    data3: 0x0010,
    data4: [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
};

#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct PackedWaveFormatEx {
    pub w_format_tag: u16,
    pub n_channels: u16,
    pub n_samples_per_sec: u32,
    pub n_avg_bytes_per_sec: u32,
    pub n_block_align: u16,
    pub w_bits_per_sample: u16,
    pub cb_size: u16,
}

#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct PackedWaveFormatExtensible {
    pub format: PackedWaveFormatEx,
    pub w_valid_bits_per_sample: u16,
    pub dw_channel_mask: u32,
    pub sub_format: WasapiGuid,
}

const _: [(); 18] = [(); std::mem::size_of::<PackedWaveFormatEx>()];
const _: [(); 40] = [(); std::mem::size_of::<PackedWaveFormatExtensible>()];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedWasapiWaveFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub valid_bits_per_sample: u16,
    pub bytes_per_sample: usize,
    pub block_align: usize,
    pub channel_mask: u32,
    pub is_float: bool,
}

/// Parses a raw WASAPI `WAVEFORMATEX` / `WAVEFORMATEXTENSIBLE` buffer using unaligned packed reads.
pub fn parse_wasapi_waveformat_bytes(raw: &[u8]) -> Option<ParsedWasapiWaveFormat> {
    if raw.len() < std::mem::size_of::<PackedWaveFormatEx>() {
        return None;
    }
    let wf = unsafe { std::ptr::read_unaligned(raw.as_ptr() as *const PackedWaveFormatEx) };
    let sample_rate = wf.n_samples_per_sec;
    let channels = wf.n_channels;
    if sample_rate == 0 || channels == 0 {
        return None;
    }
    let ch_usize = channels as usize;
    let bits_per_sample = wf.w_bits_per_sample;
    let bps_bits = (bits_per_sample as usize) / 8;
    let bps_align = if wf.n_block_align > 0 && (wf.n_block_align as usize) % ch_usize == 0 {
        (wf.n_block_align as usize) / ch_usize
    } else {
        0
    };
    let bytes_per_sample = if (1..=8).contains(&bps_align) {
        bps_align
    } else {
        bps_bits.clamp(1, 8).max(2)
    };
    let block_align = if (wf.n_block_align as usize) >= ch_usize * bytes_per_sample {
        wf.n_block_align as usize
    } else {
        ch_usize * bytes_per_sample
    };

    let mut valid_bits = bits_per_sample;
    let mut channel_mask = 0u32;
    let mut is_float = wf.w_format_tag == 3;
    if wf.w_format_tag == 0xFFFE {
        if wf.cb_size < 22 || raw.len() < std::mem::size_of::<PackedWaveFormatExtensible>() {
            return None;
        }
        let ext =
            unsafe { std::ptr::read_unaligned(raw.as_ptr() as *const PackedWaveFormatExtensible) };
        if ext.w_valid_bits_per_sample > 0 {
            valid_bits = ext.w_valid_bits_per_sample;
        }
        channel_mask = ext.dw_channel_mask;
        let sub = ext.sub_format;
        is_float = sub == WASAPI_SUBTYPE_IEEE_FLOAT;
    }
    Some(ParsedWasapiWaveFormat {
        sample_rate,
        channels,
        bits_per_sample,
        valid_bits_per_sample: valid_bits,
        bytes_per_sample,
        block_align,
        channel_mask,
        is_float,
    })
}

#[inline]
fn read_wasapi_channel_sample(frame: &[u8], ch_idx: usize, fmt: &ParsedWasapiWaveFormat) -> f32 {
    let bps = fmt.bytes_per_sample;
    let off = ch_idx * bps;
    if off + bps > frame.len() {
        return 0.0;
    }
    unsafe {
        let p = frame.as_ptr().add(off);
        if fmt.is_float && bps == 4 {
            let v = std::ptr::read_unaligned(p as *const f32);
            if v.is_finite() { v } else { 0.0 }
        } else if fmt.is_float && bps == 8 {
            let v = std::ptr::read_unaligned(p as *const f64) as f32;
            if v.is_finite() { v } else { 0.0 }
        } else if !fmt.is_float && bps == 2 {
            (std::ptr::read_unaligned(p as *const i16) as f32) / 32_768.0
        } else if !fmt.is_float && bps == 3 {
            let b0 = *p as i32;
            let b1 = (*p.add(1) as i32) << 8;
            let b2 = (*p.add(2) as i8 as i32) << 16;
            ((b0 | b1 | b2) as f32) / 8_388_608.0
        } else if !fmt.is_float && bps == 4 {
            (std::ptr::read_unaligned(p as *const i32) as f32) / 2_147_483_648.0
        } else if !fmt.is_float && bps == 1 {
            ((*p as f32) - 128.0) / 128.0
        } else {
            0.0
        }
    }
}

#[inline]
fn speaker_bit_stereo_weights(bit: u32) -> (f32, f32) {
    const K_SURR: f32 = 0.707_106_77;
    const K_LFE: f32 = 0.316_227_76;
    const K_TOP_CENTER: f32 = 0.353_553_38;
    match bit {
        0x0001 => (1.0, 0.0),                   // FL
        0x0002 => (0.0, 1.0),                   // FR
        0x0004 => (K_SURR, K_SURR),             // FC
        0x0008 => (K_LFE, K_LFE),               // LFE
        0x0010 => (K_SURR, 0.0),                // BL
        0x0020 => (0.0, K_SURR),                // BR
        0x0040 => (0.85, 0.25),                 // FLC
        0x0080 => (0.25, 0.85),                 // FRC
        0x0100 => (0.5, 0.5),                   // BC
        0x0200 => (K_SURR, 0.0),                // SL
        0x0400 => (0.0, K_SURR),                // SR
        0x0800 | 0x2000 | 0x1_0000 => (K_TOP_CENTER, K_TOP_CENTER), // TC, TFC, TBC
        0x1000 | 0x8000 => (0.5, 0.0),          // TFL, TBL
        0x4000 | 0x2_0000 => (0.0, 0.5),        // TFR, TBR
        _ => (0.0, 0.0),
    }
}

/// Decodes a single interleaved WASAPI frame (`1..=N` channels, float32/64 or 16/24/24-in-32/32-bit PCM)
/// into stereo `[L, R]`, honoring `fmt.channel_mask` in LSB-to-MSB speaker bit order for multichannel
/// layouts while preserving bit-identical `[FL, FR]` on stereo streams or silent surround channels.
#[inline]
pub fn decode_wasapi_frame_to_stereo(frame: &[u8], fmt: &ParsedWasapiWaveFormat) -> [f32; 2] {
    let ch = fmt.channels as usize;
    if ch == 0 || frame.len() < ch * fmt.bytes_per_sample {
        return [0.0, 0.0];
    }
    let c0 = read_wasapi_channel_sample(frame, 0, fmt);
    if ch == 1 {
        return [c0, c0];
    }
    let c1 = read_wasapi_channel_sample(frame, 1, fmt);
    if ch == 2 {
        return [c0, c1];
    }

    let mut mask = if fmt.channel_mask != 0 {
        fmt.channel_mask
    } else {
        match ch {
            3 => 0x0007, // FL | FR | FC
            4 => 0x0033, // FL | FR | BL | BR
            5 => 0x0037, // FL | FR | FC | BL | BR
            _ => 0x063F, // FL | FR | FC | LFE | BL | BR | SL | SR
        }
    };

    let mut fl = 0.0f32;
    let mut fr = 0.0f32;
    let mut add_l = 0.0f32;
    let mut add_r = 0.0f32;

    for ch_idx in 0..ch {
        if mask == 0 {
            break;
        }
        let bit = 1u32 << mask.trailing_zeros();
        mask &= mask - 1;
        let sample = match ch_idx {
            0 => c0,
            1 => c1,
            _ => read_wasapi_channel_sample(frame, ch_idx, fmt),
        };
        if bit == 0x0001 {
            fl = sample;
        } else if bit == 0x0002 {
            fr = sample;
        } else if sample != 0.0 {
            let (wl, wr) = speaker_bit_stereo_weights(bit);
            if wl != 0.0 {
                add_l += wl * sample;
            }
            if wr != 0.0 {
                add_r += wr * sample;
            }
        }
    }

    [
        if add_l == 0.0 { fl } else { fl + add_l },
        if add_r == 0.0 { fr } else { fr + add_r },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_f32_fmt(channels: u16, channel_mask: u32) -> ParsedWasapiWaveFormat {
        ParsedWasapiWaveFormat {
            sample_rate: 48_000,
            channels,
            bits_per_sample: 32,
            valid_bits_per_sample: 32,
            bytes_per_sample: 4,
            block_align: (channels as usize) * 4,
            channel_mask,
            is_float: true,
        }
    }

    fn encode_f32_frame(samples: &[f32]) -> Vec<u8> {
        let mut buf = Vec::with_capacity(samples.len() * 4);
        for &s in samples {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        buf
    }

    fn assert_stereo_approx(got: [f32; 2], expected: [f32; 2], tol: f32) {
        assert!(
            (got[0] - expected[0]).abs() <= tol && (got[1] - expected[1]).abs() <= tol,
            "got {got:?}, expected {expected:?} (tol {tol})"
        );
    }

    #[test]
    fn decode_2_0_stereo_is_bit_identical() {
        let fmt = make_f32_fmt(2, 0x0003);
        let frame = encode_f32_frame(&[0.371_25, -0.812_5]);
        let got = decode_wasapi_frame_to_stereo(&frame, &fmt);
        assert_eq!(got[0].to_bits(), 0.371_25f32.to_bits());
        assert_eq!(got[1].to_bits(), (-0.812_5f32).to_bits());
    }

    #[test]
    fn decode_2_1_channel_mask_uses_lfe_weight_not_center() {
        // 0xB = FL (0x1) | FR (0x2) | LFE (0x8)
        let fmt = make_f32_fmt(3, 0x000B);
        let frame = encode_f32_frame(&[0.2, -0.1, 0.5]);
        let got = decode_wasapi_frame_to_stereo(&frame, &fmt);
        let lfe = 0.316_227_76 * 0.5;
        assert_stereo_approx(got, [0.2 + lfe, -0.1 + lfe], 1e-6);
    }

    #[test]
    fn decode_3_1_channel_mask_maps_fc_and_lfe_not_bl_br() {
        // 0xF = FL (0x1) | FR (0x2) | FC (0x4) | LFE (0x8)
        let fmt = make_f32_fmt(4, 0x000F);
        let frame = encode_f32_frame(&[0.1, -0.2, 0.4, 0.5]);
        let got = decode_wasapi_frame_to_stereo(&frame, &fmt);
        let add = 0.707_106_77 * 0.4 + 0.316_227_76 * 0.5;
        assert_stereo_approx(got, [0.1 + add, -0.2 + add], 1e-6);
    }

    #[test]
    fn decode_5_0_channel_mask_maps_fc_bl_br_without_lfe() {
        // 0x37 = FL (0x1) | FR (0x2) | FC (0x4) | BL (0x10) | BR (0x20)
        let fmt = make_f32_fmt(5, 0x0037);
        let frame = encode_f32_frame(&[0.1, 0.2, 0.3, 0.4, -0.5]);
        let got = decode_wasapi_frame_to_stereo(&frame, &fmt);
        let exp_l = 0.1 + 0.707_106_77 * 0.3 + 0.707_106_77 * 0.4;
        let exp_r = 0.2 + 0.707_106_77 * 0.3 + 0.707_106_77 * -0.5;
        assert_stereo_approx(got, [exp_l, exp_r], 1e-6);
    }

    #[test]
    fn decode_5_1_channel_mask_and_silent_surround_bit_identical_passthrough() {
        // 0x3F = FL | FR | FC | LFE | BL | BR
        let fmt = make_f32_fmt(6, 0x003F);
        let passthrough = encode_f32_frame(&[0.42, -0.73, 0.0, 0.0, 0.0, 0.0]);
        let pt = decode_wasapi_frame_to_stereo(&passthrough, &fmt);
        assert_eq!(pt[0].to_bits(), 0.42f32.to_bits());
        assert_eq!(pt[1].to_bits(), (-0.73f32).to_bits());

        let active = encode_f32_frame(&[0.1, -0.1, 0.2, 0.3, 0.4, -0.2]);
        let got = decode_wasapi_frame_to_stereo(&active, &fmt);
        let exp_l = 0.1 + 0.707_106_77 * 0.2 + 0.316_227_76 * 0.3 + 0.707_106_77 * 0.4;
        let exp_r = -0.1 + 0.707_106_77 * 0.2 + 0.316_227_76 * 0.3 + 0.707_106_77 * -0.2;
        assert_stereo_approx(got, [exp_l, exp_r], 1e-6);
    }

    #[test]
    fn decode_7_1_channel_mask_maps_side_and_back_surround() {
        // 0x63F = FL | FR | FC | LFE | BL | BR | SL | SR
        let fmt = make_f32_fmt(8, 0x063F);
        let frame = encode_f32_frame(&[0.05, -0.05, 0.4, 0.2, 0.2, -0.1, 0.1, 0.3]);
        let got = decode_wasapi_frame_to_stereo(&frame, &fmt);
        let exp_l = 0.05 + 0.707_106_77 * 0.4 + 0.316_227_76 * 0.2 + 0.707_106_77 * 0.2 + 0.707_106_77 * 0.1;
        let exp_r = -0.05 + 0.707_106_77 * 0.4 + 0.316_227_76 * 0.2 + 0.707_106_77 * -0.1 + 0.707_106_77 * 0.3;
        assert_stereo_approx(got, [exp_l, exp_r], 1e-6);
    }

    #[test]
    fn decode_top_channels_zero_mask_fallback_and_trailing_channels() {
        // 5.1.4 style top channels: FL | FR | TFL (0x1000) | TFR (0x4000) | TC (0x0800)
        // LSB-to-MSB order: 0x0001 (FL), 0x0002 (FR), 0x0800 (TC), 0x1000 (TFL), 0x4000 (TFR)
        let fmt_top = make_f32_fmt(5, 0x5803);
        let frame_top = encode_f32_frame(&[0.0, 0.0, 0.4, 0.6, -0.2]);
        let got_top = decode_wasapi_frame_to_stereo(&frame_top, &fmt_top);
        assert_stereo_approx(
            got_top,
            [0.353_553_38 * 0.4 + 0.5 * 0.6, 0.353_553_38 * 0.4 + 0.5 * -0.2],
            1e-6,
        );

        // Trailing channels beyond set mask bits must be ignored safely
        let fmt_short_mask = make_f32_fmt(4, 0x0003);
        let frame_short = encode_f32_frame(&[0.25, -0.5, 0.99, -0.99]);
        let got_short = decode_wasapi_frame_to_stereo(&frame_short, &fmt_short_mask);
        assert_eq!(got_short[0].to_bits(), 0.25f32.to_bits());
        assert_eq!(got_short[1].to_bits(), (-0.5f32).to_bits());

        // Zero channel_mask fallback: 5ch -> FL/FR/FC/BL/BR
        let fmt_zero5 = make_f32_fmt(5, 0);
        let frame_zero5 = encode_f32_frame(&[0.0, 0.0, 0.2, 0.4, -0.4]);
        let got_zero5 = decode_wasapi_frame_to_stereo(&frame_zero5, &fmt_zero5);
        assert_stereo_approx(
            got_zero5,
            [
                0.707_106_77 * 0.2 + 0.707_106_77 * 0.4,
                0.707_106_77 * 0.2 + 0.707_106_77 * -0.4,
            ],
            1e-6,
        );
    }
}
