#![allow(unused_imports)]
use crate::common::{read_module_sources_concat, strip_inline_test_module, walk_rs_files_recursive};
use am_light_lib::am_agent::{format_audio_traits_badge, parse_track_from_am_json};
use am_light_lib::am_api::{convert_to_musics_uri, extract_best_dev_token, normalize_user_token};
use am_light_lib::app_ui::{AppSettings, AppUi, FpsCap};
use am_light_lib::audio_viz::{build_blackman_harris_window, compute_fft_dbfs, compute_spectrum_32, estimate_cutoff_from_bins, parse_enhanced_hls_variants, parse_enhanced_hls_variants_with_endpoint, ForensicAccumulator};
use am_light_lib::bplist::{decode_bplist_hex, empty_dict_hex, encode_bplist_hex, PlistValue};
use am_light_lib::downloads::{decode_file_url_to_path, parse_movpkg_boot_xml};
use am_light_lib::lyrics::{parse_lrc_lyrics, parse_timestamp_str, parse_ttml_lyrics, parse_yrc_lyrics, LyricsAnimator, Spring1D};
use am_light_lib::theme::Theme;
use am_light_lib::visualizers::VizStyle;
use base64::{engine::general_purpose, Engine as _};
use serde_json::json;
use std::f32::consts::PI;

#[test]
fn test_parse_enhanced_hls_variants_all_tiers() {
    let meta_json = r#"{"var_hires":{"SAMPLE-RATE":88200,"BIT-DEPTH":24,"CHANNEL-COUNT":"2"},"var_lossless":{"SAMPLE-RATE":48000,"BIT-DEPTH":24,"CHANNEL-COUNT":"2"}}"#;
    let meta_b64 = general_purpose::STANDARD.encode(meta_json.as_bytes());
    let sample_m3u8 = format!(
        "#EXTM3U\n\
         #EXT-X-VERSION:8\n\
         #EXT-X-SESSION-DATA:DATA-ID=\"com.apple.hls.audioAssetMetadata\",VALUE=\"{meta_b64}\"\n\
         #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-alac-stereo-88200-24\",NAME=\"Main\",CHANNELS=\"2\",SAMPLE-RATE=88200,BIT-DEPTH=24\n\
         #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-alac-stereo-48000-24\",NAME=\"Main\",CHANNELS=\"2\",SAMPLE-RATE=48000,BIT-DEPTH=24\n\
         #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-atmos-2768\",NAME=\"Main\",CHANNELS=\"16/JOC\",SAMPLE-RATE=48000\n\
         #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-stereo-256\",NAME=\"Main\",CHANNELS=\"2\",SAMPLE-RATE=44100\n\
         #EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=2775466,BANDWIDTH=2904120,CODECS=\"alac\",AUDIO=\"audio-alac-stereo-88200-24\",STABLE-VARIANT-ID=\"var_hires\"\n\
         hires.m3u8\n\
         #EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=1776100,BANDWIDTH=1890000,CODECS=\"alac\",AUDIO=\"audio-alac-stereo-48000-24\",STABLE-VARIANT-ID=\"var_lossless\"\n\
         lossless.m3u8\n\
         #EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=770200,BANDWIDTH=812000,CODECS=\"ec-3\",AUDIO=\"audio-atmos-2768\",STABLE-VARIANT-ID=\"var_atmos\"\n\
         atmos.m3u8\n\
         #EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=261800,BANDWIDTH=275000,CODECS=\"mp4a.40.2\",AUDIO=\"audio-stereo-256\",STABLE-VARIANT-ID=\"var_aac\"\n\
         aac256.m3u8\n"
    );

    let hires = parse_enhanced_hls_variants(&sample_m3u8, true, 20, 10).expect("hires specs");
    assert_eq!(hires.codec, "ALAC");
    assert_eq!(hires.sample_rate_hz, 88_200);
    assert_eq!(hires.bit_depth, Some(24));

    let atmos_selected =
        parse_enhanced_hls_variants_with_endpoint(&sample_m3u8, true, 20, 20, false)
            .expect("atmos specs");
    assert_eq!(atmos_selected.codec, "EC-3");
    assert!(atmos_selected.atmos_fallback_reason.is_none());
}

#[test]
fn test_compute_spectrum_32_and_forensic_fft_inspector() {
    let sr = 48_000.0f32;
    let samples_512: Vec<f32> = (0..512)
        .map(|n| 0.85 * (2.0 * PI * 1000.0 * (n as f32) / sr).sin())
        .collect();
    let spec = compute_spectrum_32(&samples_512, sr);
    let (max_idx, &max_val) = spec
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
        .unwrap();
    assert_eq!(max_idx, 15);
    assert!(max_val > 0.75);

    // Verify merged Audio Inspector 4096-pt Blackman-Harris brickwall cutoff detection!
    let mut re = vec![0.0f32; 4096];
    let mut im = vec![0.0f32; 4096];

    // Synthesize multi-tone signal from 1 kHz up to 16.0 kHz (simulating 128 kbps MP3 brickwall at 16 kHz)
    let mut sig_16k = vec![0.0f32; 4096];
    for f_khz in 1..=16 {
        let f = (f_khz as f32) * 1000.0;
        for (n, s) in sig_16k.iter_mut().enumerate() {
            *s += 0.04 * (2.0 * PI * f * (n as f32) / sr).sin();
        }
    }
    let mut acc = ForensicAccumulator::new(48_000);
    for _ in 0..6 {
        acc.process_fft_window(&sig_16k);
    }
    let (tier, _, _, conf, _, cutoff_hz, drop_db, has_cut) = acc.evaluate_verdict();
    assert!(
        (15_800.0..=16_500.0).contains(&cutoff_hz),
        "expected ~16kHz brickwall cutoff, got {cutoff_hz}"
    );
    assert!(has_cut && drop_db > 15.0);
    assert!(conf >= 42);
    assert!(tier.starts_with("lossy"));

    // Verify full-bandwidth lossless signal up to 23.5 kHz is classified as lossless_48k!
    let mut sig_lossless = vec![0.0f32; 4096];
    for k in 1..=47 {
        let f = (k as f32) * 500.0; // 500 Hz .. 23,500 Hz
        for (n, s) in sig_lossless.iter_mut().enumerate() {
            *s += 0.02 * (2.0 * PI * f * (n as f32) / sr + (k as f32) * 0.7).sin();
        }
    }
    let mut acc_ll = ForensicAccumulator::new(48_000);
    for _ in 0..6 {
        acc_ll.process_fft_window(&sig_lossless);
    }
    let (tier_ll, _, _, _, _, cut_ll, _, _) = acc_ll.evaluate_verdict();
    assert_eq!(tier_ll, "lossless_48k", "cut_ll={cut_ll}");
    assert!(cut_ll >= 23_150.0);

    let raw_db = compute_fft_dbfs(&samples_512, &build_blackman_harris_window(512), &mut re[..512], &mut im[..512]);
    assert_eq!(raw_db.len(), 256);
    let _ = estimate_cutoff_from_bins(&raw_db, 24_000.0);
}

#[test]
fn test_parse_movpkg_boot_xml_and_dolby_binaural_init() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
    <HLSMoviePackage><Streams>
      <Stream ID="0-1145626-BBB" NetworkURL="https://aod.itunes.apple.com/P1_audio_en_gr1411_alac.m3u8">
        <Complete>YES</Complete>
      </Stream>
    </Streams></HLSMoviePackage>"#;
    let parsed = parse_movpkg_boot_xml(xml);
    assert!(parsed.complete);
    assert_eq!(parsed.format, "无损 ALAC");

    let p = decode_file_url_to_path(
        "file://localhost/C:/Users/demo/Music/Apple%20Music/Apple%20Music%20Library.musiclibrary/",
    )
    .expect("decoded path");
    assert!(p.to_string_lossy().contains("Apple Music Library.musiclibrary"));

    // New OpenJOC-based Dolby binaural path replaces the removed virtual-cable engine.
    am_light_lib::dolby_binaural::reset_dolby_head_orientation();
    am_light_lib::dolby_binaural::set_dolby_head_orientation(30.0, 10.0);
    let (yaw, pitch) = am_light_lib::dolby_binaural::dolby_head_orientation();
    assert!((yaw - 30.0).abs() < 1.0e-4 && (pitch - 10.0).abs() < 1.0e-4);
    am_light_lib::dolby_binaural::reset_dolby_head_orientation();
}

#[test]
fn test_wasapi_waveformatextensible_packed_layout_and_float_detection() {
    use am_light_lib::viz_support::{
        decode_wasapi_frame_to_stereo, encode_stereo_frame_to_wasapi,
        parse_wasapi_waveformat_bytes, PackedWaveFormatEx, PackedWaveFormatExtensible,
    };

    assert_eq!(std::mem::size_of::<PackedWaveFormatEx>(), 18);
    assert_eq!(std::mem::size_of::<PackedWaveFormatExtensible>(), 40);
    assert_eq!(
        std::mem::offset_of!(PackedWaveFormatExtensible, sub_format),
        24
    );

    // Build exact 40-byte Windows WASAPI shared-mode WAVE_FORMAT_EXTENSIBLE (32-bit IEEE Float @ 48 kHz stereo)
    let mut raw_ext_float = [0u8; 40];
    raw_ext_float[0..2].copy_from_slice(&0xFFFEu16.to_le_bytes()); // wFormatTag = WAVE_FORMAT_EXTENSIBLE
    raw_ext_float[2..4].copy_from_slice(&2u16.to_le_bytes()); // nChannels = 2
    raw_ext_float[4..8].copy_from_slice(&48_000u32.to_le_bytes()); // nSamplesPerSec = 48000
    raw_ext_float[8..12].copy_from_slice(&384_000u32.to_le_bytes()); // nAvgBytesPerSec
    raw_ext_float[12..14].copy_from_slice(&8u16.to_le_bytes()); // nBlockAlign = 8
    raw_ext_float[14..16].copy_from_slice(&32u16.to_le_bytes()); // wBitsPerSample = 32
    raw_ext_float[16..18].copy_from_slice(&22u16.to_le_bytes()); // cbSize = 22
    raw_ext_float[18..20].copy_from_slice(&32u16.to_le_bytes()); // wValidBitsPerSample = 32
    raw_ext_float[20..24].copy_from_slice(&0x0000_0003u32.to_le_bytes()); // dwChannelMask = SPEAKER_FRONT_LEFT | RIGHT
    // SubFormat at exact offset 24..40 = KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {00000003-0000-0010-8000-00AA00389B71}
    raw_ext_float[24..28].copy_from_slice(&0x0000_0003u32.to_le_bytes());
    raw_ext_float[28..30].copy_from_slice(&0x0000u16.to_le_bytes());
    raw_ext_float[30..32].copy_from_slice(&0x0010u16.to_le_bytes());
    raw_ext_float[32..40].copy_from_slice(&[0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71]);

    let parsed = parse_wasapi_waveformat_bytes(&raw_ext_float)
        .expect("should parse 40-byte WAVE_FORMAT_EXTENSIBLE");
    assert!(
        parsed.is_float,
        "WAVE_FORMAT_EXTENSIBLE 32-bit IEEE Float must evaluate is_float == true"
    );
    assert_eq!(parsed.sample_rate, 48_000);
    assert_eq!(parsed.channels, 2);
    assert_eq!(parsed.bytes_per_sample, 4);
    assert_eq!(parsed.valid_bits_per_sample, 32);

    // Verify unaligned buffer address (+1 byte offset) also parses safely without UB
    let mut unaligned_buf = [0u8; 43];
    unaligned_buf[1..41].copy_from_slice(&raw_ext_float);
    let parsed_unaligned =
        parse_wasapi_waveformat_bytes(&unaligned_buf[1..41]).expect("unaligned parse");
    assert!(parsed_unaligned.is_float);

    // Verify WAVE_FORMAT_EXTENSIBLE 24-in-32-bit integer PCM (SubFormat = KSDATAFORMAT_SUBTYPE_PCM = 0x00000001)
    let mut raw_ext_pcm = raw_ext_float;
    raw_ext_pcm[18..20].copy_from_slice(&24u16.to_le_bytes()); // wValidBitsPerSample = 24
    raw_ext_pcm[24..28].copy_from_slice(&0x0000_0001u32.to_le_bytes()); // PCM subtype
    let parsed_pcm = parse_wasapi_waveformat_bytes(&raw_ext_pcm).expect("parse extensible pcm");
    assert!(!parsed_pcm.is_float);
    assert_eq!(parsed_pcm.valid_bits_per_sample, 24);
    assert_eq!(parsed_pcm.bytes_per_sample, 4);

    // Verify classic 18-byte WAVEFORMATEX (tag = 3 IEEE Float & tag = 1 16-bit PCM) + truncated edge cases
    let mut raw_wfx_float = [0u8; 18];
    raw_wfx_float[0..2].copy_from_slice(&3u16.to_le_bytes());
    raw_wfx_float[2..4].copy_from_slice(&2u16.to_le_bytes());
    raw_wfx_float[4..8].copy_from_slice(&44_100u32.to_le_bytes());
    raw_wfx_float[14..16].copy_from_slice(&32u16.to_le_bytes());
    assert!(parse_wasapi_waveformat_bytes(&raw_wfx_float).unwrap().is_float);

    assert!(parse_wasapi_waveformat_bytes(&[]).is_none());
    assert!(parse_wasapi_waveformat_bytes(&raw_wfx_float[..17]).is_none());
    assert!(parse_wasapi_waveformat_bytes(&raw_ext_float[..39]).is_none());

    // Zero channels or zero sample rate must safely return None
    let mut raw_zero_ch = raw_wfx_float;
    raw_zero_ch[2..4].copy_from_slice(&0u16.to_le_bytes());
    assert!(parse_wasapi_waveformat_bytes(&raw_zero_ch).is_none());
    let mut raw_zero_sr = raw_wfx_float;
    raw_zero_sr[4..8].copy_from_slice(&0u32.to_le_bytes());
    assert!(parse_wasapi_waveformat_bytes(&raw_zero_sr).is_none());

    // Verify unaligned encode/decode roundtrip across float32, 16-bit, 24-bit packed (3B), and 24-in-32 PCM
    let mut f32_frame = [0u8; 9];
    encode_stereo_frame_to_wasapi([0.42, -0.73], &parsed, &mut f32_frame[1..9]);
    let dec_f32 = decode_wasapi_frame_to_stereo(&f32_frame[1..9], &parsed);
    assert!((dec_f32[0] - 0.42).abs() < 1e-6 && (dec_f32[1] + 0.73).abs() < 1e-6);

    let mut pcm24in32_frame = [0u8; 8];
    encode_stereo_frame_to_wasapi([0.5, -0.25], &parsed_pcm, &mut pcm24in32_frame);
    // Bottom 8 padding bits must be zero-masked for 24-in-32 MSB-aligned WASAPI containers
    assert_eq!(pcm24in32_frame[0], 0);
    assert_eq!(pcm24in32_frame[4], 0);
    let dec_24in32 = decode_wasapi_frame_to_stereo(&pcm24in32_frame, &parsed_pcm);
    assert!((dec_24in32[0] - 0.5).abs() < 1e-4 && (dec_24in32[1] + 0.25).abs() < 1e-4);

    let mut raw_ext_24pack = raw_ext_pcm;
    raw_ext_24pack[12..14].copy_from_slice(&6u16.to_le_bytes()); // nBlockAlign = 6 (2ch * 3B)
    raw_ext_24pack[14..16].copy_from_slice(&24u16.to_le_bytes()); // wBitsPerSample = 24
    let parsed_24pack = parse_wasapi_waveformat_bytes(&raw_ext_24pack).expect("24-bit packed");
    assert_eq!(parsed_24pack.bytes_per_sample, 3);
    assert_eq!(parsed_24pack.block_align, 6);
    let mut i24_frame = [0u8; 6];
    encode_stereo_frame_to_wasapi([0.375, -0.625], &parsed_24pack, &mut i24_frame);
    let dec_i24 = decode_wasapi_frame_to_stereo(&i24_frame, &parsed_24pack);
    assert!((dec_i24[0] - 0.375).abs() < 1e-5 && (dec_i24[1] + 0.625).abs() < 1e-5);

    // Verify 7.1 (8-channel) WAVE_FORMAT_EXTENSIBLE ITU-R BS.775 downmix when Front L/R are quiet
    // and lead vocal / surround sits in FC (ch 2), BL (ch 4), BR (ch 5), SL (ch 6), SR (ch 7)
    let mut raw_ext_71 = raw_ext_float;
    raw_ext_71[2..4].copy_from_slice(&8u16.to_le_bytes()); // 8 channels
    raw_ext_71[12..14].copy_from_slice(&32u16.to_le_bytes()); // nBlockAlign = 32
    raw_ext_71[20..24].copy_from_slice(&0x0000_063Fu32.to_le_bytes()); // KSAUDIO_SPEAKER_7POINT1_SURROUND
    let parsed_71 = parse_wasapi_waveformat_bytes(&raw_ext_71).expect("7.1 float");
    let ch_71: [f32; 8] = [0.0, 0.0, 0.40, 0.0, 0.20, -0.10, 0.10, 0.30];
    let mut frame_71 = [0u8; 32];
    for (idx, &v) in ch_71.iter().enumerate() {
        frame_71[idx * 4..(idx + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    let downmixed = decode_wasapi_frame_to_stereo(&frame_71, &parsed_71);
    let exp_l = 0.707_106_77 * (0.40 + 0.20 + 0.10);
    let exp_r = 0.707_106_77 * (0.40 - 0.10 + 0.30);
    assert!(
        (downmixed[0] - exp_l).abs() < 1e-5 && (downmixed[1] - exp_r).abs() < 1e-5,
        "7.1 surround/center channels must downmix cleanly into stereo: got {:?}",
        downmixed
    );
}

#[test]
fn test_forensic_acoustic_piano_intro_no_false_lossy_and_header_fit() {
    use am_light_lib::visualizers::{
        format_inspector_detected_header, inspector_detected_header_avail_w,
        INSPECTOR_HEADER_FONT_SIZE,
    };
    use windows::core::HSTRING;
    use windows::Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED,
        DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
        DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
    };

    // 1. Simulate genuine 16-bit / 44.1 kHz ALAC piano/vocal intro (`下一个天亮` style):
    // Harmonics up to ~7.55 kHz with natural gentle rolloff (~9 dB drop, no codec brickwall)
    // quantized to exact 16-bit integer PCM grid (`k / 32768.0`).
    let sr = 44_100.0f32;
    let mut piano_intro = vec![0.0f32; 4096];
    let freqs_amps: &[(f32, f32)] = &[
        (440.0, 0.14),
        (880.0, 0.095),
        (1320.0, 0.065),
        (1760.0, 0.045),
        (2640.0, 0.026),
        (3520.0, 0.015),
        (4400.0, 0.0085),
        (5280.0, 0.0048),
        (6160.0, 0.0026),
        (6820.0, 0.0014),
        (7550.0, 0.00072),
        (8250.0, 0.00026),
        (9020.0, 0.00010),
    ];
    for (n, s) in piano_intro.iter_mut().enumerate() {
        let mut v = 0.0f32;
        for (k, &(f, a)) in freqs_amps.iter().enumerate() {
            v += a * (2.0 * PI * f * (n as f32) / sr + (k as f32) * 0.41).sin();
        }
        // Exact 16-bit lossless ALAC integer PCM quantization
        *s = (v * 32_768.0).round().clamp(-32_767.0, 32_767.0) / 32_768.0;
    }
    let stereo_pcm_16: Vec<[f32; 2]> = piano_intro.iter().map(|&x| [x, x * 1.0]).collect();

    let mut acc_piano = ForensicAccumulator::new(44_100);
    acc_piano.observe_pcm_samples(&stereo_pcm_16);
    assert_eq!(acc_piano.detected_bit_grid_label(), "16-bit PCM");
    for _ in 0..8 {
        acc_piano.process_fft_window(&piano_intro);
    }
    let (tier_p, title_p, _, _, _, cut_p, drop_p, has_bw_p) = acc_piano.evaluate_verdict();
    assert!(
        !tier_p.starts_with("lossy") && !title_p.contains("有损"),
        "16-bit ALAC piano intro must NEVER be flagged as lossy: tier={tier_p}, title={title_p}, cut={cut_p}, drop={drop_p}"
    );
    assert_eq!(tier_p, "lossless_acoustic");
    assert!(!has_bw_p);

    // 2. Same piano intro attenuated by digital volume slider (e.g. 0.73x float gain -> non-integer grid)
    let piano_float: Vec<f32> = piano_intro.iter().map(|&x| x * 0.73).collect();
    let stereo_float: Vec<[f32; 2]> = piano_float.iter().map(|&x| [x, x]).collect();
    let mut acc_float_intro = ForensicAccumulator::new(44_100);
    acc_float_intro.observe_pcm_samples(&stereo_float);
    for _ in 0..8 {
        acc_float_intro.process_fft_window(&piano_float);
    }
    let (tier_fl, title_fl, _, _, _, _, _, _) = acc_float_intro.evaluate_verdict();
    assert!(
        !tier_fl.starts_with("lossy") && !title_fl.contains("低码率有损"),
        "attenuated narrowband acoustic intro must not be flagged lossy: tier={tier_fl}, title={title_fl}"
    );
    assert_eq!(tier_fl, "narrowband_analyzing");

    // 3. Once broadband percussion/cymbals enter on the 44.1 kHz lossless stream, it locks lossless_cd!
    let mut full_cd = vec![0.0f32; 4096];
    for k in 1..=43 {
        let f = (k as f32) * 500.0; // 500 Hz .. 21,500 Hz
        for (n, s) in full_cd.iter_mut().enumerate() {
            *s += 0.018 * (2.0 * PI * f * (n as f32) / sr + (k as f32) * 0.5).sin();
        }
    }
    for _ in 0..6 {
        acc_piano.process_fft_window(&full_cd);
    }
    let (tier_cd, _, _, _, _, cut_cd, _, _) = acc_piano.evaluate_verdict();
    assert_eq!(tier_cd, "lossless_cd", "expected lossless_cd after percussion, cut={cut_cd}");

    // 4. Fake-lossless transcode (128k MP3 hard brickwall at 15.8 kHz re-saved as 16-bit PCM) MUST still be caught as lossy_low!
    let mut fake_ll = vec![0.0f32; 4096];
    for k in 1..=31 {
        let f = (k as f32) * 500.0; // 500 Hz .. 15,500 Hz hard stop
        for (n, s) in fake_ll.iter_mut().enumerate() {
            *s += 0.025 * (2.0 * PI * f * (n as f32) / sr + (k as f32) * 0.3).sin();
        }
    }
    for s in &mut fake_ll {
        *s = (*s * 32_768.0).round() / 32_768.0;
    }
    let fake_stereo: Vec<[f32; 2]> = fake_ll.iter().map(|&x| [x, x]).collect();
    let mut acc_fake = ForensicAccumulator::new(44_100);
    acc_fake.observe_pcm_samples(&fake_stereo);
    for _ in 0..6 {
        acc_fake.process_fft_window(&fake_ll);
    }
    let (tier_fk, _, _, _, _, _, _, has_bw_fk) = acc_fake.evaluate_verdict();
    assert!(has_bw_fk && tier_fk == "lossy_low", "fake 128k transcode must still be caught: {tier_fk}");

    // 4b. Real-world pink-sloped (-6 dB/oct) 128k MP3 transcode (where 500 Hz is ~30 dB louder than 15.5 kHz)
    // MUST also be caught as a genuine codec brickwall!
    let mut pink_mp3 = vec![0.0f32; 4096];
    for k in 1..=31 {
        let f = (k as f32) * 500.0; // 500 Hz .. 15,500 Hz with -6 dB/oct natural musical spectral tilt
        let amp = 0.16 * (500.0 / f);
        for (n, s) in pink_mp3.iter_mut().enumerate() {
            *s += amp * (2.0 * PI * f * (n as f32) / sr + (k as f32) * 0.37).sin();
        }
    }
    for s in &mut pink_mp3 {
        *s = (*s * 32_768.0).round() / 32_768.0;
    }
    let pink_stereo: Vec<[f32; 2]> = pink_mp3.iter().map(|&x| [x, x]).collect();
    let mut acc_pink = ForensicAccumulator::new(44_100);
    acc_pink.observe_pcm_samples(&pink_stereo);
    for _ in 0..6 {
        acc_pink.process_fft_window(&pink_mp3);
    }
    let (tier_pk, _, _, _, _, cut_pk, drop_pk, has_bw_pk) = acc_pink.evaluate_verdict();
    assert!(
        has_bw_pk && tier_pk == "lossy_low",
        "pink-sloped 128k MP3 brickwall must be caught: tier={tier_pk}, cut={cut_pk}, drop={drop_pk}"
    );

    // 4c. Volume-attenuated (0.14x = -17.1 dB) pink-sloped 128k MP3 (including 16-bit PCM fake-lossless!)
    // MUST STILL be caught as lossy_low rather than slipping below hardcoded passband dBFS thresholds!
    let quiet_pink: Vec<f32> = pink_mp3.iter().map(|&x| (x * 0.14 * 32_768.0).round() / 32_768.0).collect();
    let quiet_pink_stereo: Vec<[f32; 2]> = quiet_pink.iter().map(|&x| [x, x]).collect();
    let mut acc_quiet_pink = ForensicAccumulator::new(44_100);
    acc_quiet_pink.observe_pcm_samples(&quiet_pink_stereo);
    for _ in 0..6 {
        acc_quiet_pink.process_fft_window(&quiet_pink);
    }
    let (tier_qp, _, _, _, _, cut_qp, drop_qp, has_bw_qp) = acc_quiet_pink.evaluate_verdict();
    assert!(
        has_bw_qp && tier_qp == "lossy_low",
        "volume-attenuated (-17 dB) pink-sloped 128k MP3 must still be caught: tier={tier_qp}, cut={cut_qp}, drop={drop_qp}"
    );

    // 4d. Loud solo piano (0 dBFS class) with faint -74 dBFS 14 kHz harmonic must NOT trigger brickwall
    let mut loud_piano = vec![0.0f32; 4096];
    let loud_harmonics: &[(f32, f32)] = &[
        (523.25, 0.35),
        (1046.5, 0.22),
        (2093.0, 0.11),
        (4186.0, 0.045),
        (6279.0, 0.018),
        (8372.0, 0.008),
        (10465.0, 0.003),
        (12558.0, 0.0009),
        (14080.0, 0.00020), // ~ -74 dBFS faint overtone
    ];
    for (n, s) in loud_piano.iter_mut().enumerate() {
        let mut v = 0.0f32;
        for (k, &(f, a)) in loud_harmonics.iter().enumerate() {
            v += a * (2.0 * PI * f * (n as f32) / sr + (k as f32) * 0.29).sin();
        }
        *s = (v * 32_768.0).round().clamp(-32_767.0, 32_767.0) / 32_768.0;
    }
    let loud_piano_st: Vec<[f32; 2]> = loud_piano.iter().map(|&x| [x, x]).collect();
    let mut acc_loud_piano = ForensicAccumulator::new(44_100);
    acc_loud_piano.observe_pcm_samples(&loud_piano_st);
    for _ in 0..6 {
        acc_loud_piano.process_fft_window(&loud_piano);
    }
    let (tier_lp, _, _, _, _, cut_lp, drop_lp, has_bw_lp) = acc_loud_piano.evaluate_verdict();
    assert!(
        !has_bw_lp && !tier_lp.starts_with("lossy"),
        "loud solo piano with faint 14kHz overtone must not false-flag lossy: tier={tier_lp}, cut={cut_lp}, drop={drop_lp}"
    );

    // 5. Measure actual DirectWrite glyph width across EVERY window width 780..=1400 DIP (step 5 DIP,
    // plus exact 1185 DIP) in BOTH primary ("Segoe UI Variable Display") and fallback ("Microsoft YaHei UI")
    // fonts at 3-digit confidence (100%), AND confirm 1185 DIP displays the full "实时鉴定" string!
    unsafe {
        let dwrite: IDWriteFactory =
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DWriteCreateFactory");

        let avail_1185 = {
            let body_w = (1185.0f32 - Theme::SIDEBAR_WIDTH) - 64.0;
            let det_card_w = (body_w - 12.0) * 0.5;
            inspector_detected_header_avail_w(det_card_w)
        };
        assert_eq!(
            format_inspector_detected_header(true, 100, avail_1185),
            "实测 · 置信度 100%"
        );

        for family_name in ["Segoe UI Variable Display", "Microsoft YaHei UI"] {
            let fmt = dwrite
                .CreateTextFormat(
                    &HSTRING::from(family_name),
                    None,
                    DWRITE_FONT_WEIGHT(600),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    INSPECTOR_HEADER_FONT_SIZE,
                    &HSTRING::from("zh-CN"),
                )
                .expect("CreateTextFormat");
            fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).unwrap();

            let mut widths: Vec<f32> = (780..=1400).step_by(5).map(|w| w as f32).collect();
            widths.push(1185.0);
            for win_w in widths {
                let sb_w = if win_w >= Theme::SIDEBAR_AUTO_COLLAPSE_WIDTH {
                    Theme::SIDEBAR_WIDTH
                } else {
                    0.0
                };
                let body_w = (win_w - sb_w).max(200.0) - 64.0;
                let det_card_w = (body_w - 12.0) * 0.5;
                let hdr_avail_w = inspector_detected_header_avail_w(det_card_w);
                let hdr_text = format_inspector_detected_header(true, 100, hdr_avail_w);
                let utf16: Vec<u16> = hdr_text.encode_utf16().collect();
                let layout = dwrite
                    .CreateTextLayout(&utf16, &fmt, 2000.0, 24.0)
                    .expect("CreateTextLayout");
                let mut metrics = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut metrics).expect("GetMetrics");
                assert!(
                    metrics.widthIncludingTrailingWhitespace <= hdr_avail_w - 1.5,
                    "font '{}' header '{}' width {:.1}px exceeds available {:.1}px at window width {:.0} DIP!",
                    family_name,
                    hdr_text,
                    metrics.widthIncludingTrailingWhitespace,
                    hdr_avail_w,
                    win_w
                );
            }
        }
    }
}

#[test]
fn test_chernobyl_reactor_rods_moderate_vocal_dynamics_and_silence() {
    use am_light_lib::audio_viz::LiveVisualizerSnapshot;
    use am_light_lib::visualizers::VisualizerState;

    let mut viz = VisualizerState::default();
    viz.style = VizStyle::AudioLink;
    viz.set_audiolink_demo(am_light_lib::viz_audiolink_gpu::AudioLinkDemo::ReactorCore);

    // 1. Silence: rods must stay calmly at 0.0 px
    let silent_snap = LiveVisualizerSnapshot::default();
    for _ in 0..30 {
        viz.step(&silent_snap, 1.0 / 60.0, false);
    }
    let (sil_mean, sil_max, _) = viz.rod_lift_stats();
    assert_eq!(sil_mean, 0.0);
    assert_eq!(sil_max, 0.0);
    assert!(!viz.has_settling_motion());

    // 2. Moderate -21 dBFS vocal/pop playback WITHOUT heavy sub-bass kicks (`beat_triggered = false`)
    let mut vocal_snap = LiveVisualizerSnapshot {
        active_signal: true,
        rms_db: -21.0,
        peak_db_l: -15.5,
        peak_db_r: -15.8,
        bass_energy: 0.03,
        mid_energy: 0.21,
        high_energy: 0.08,
        beat_pulse: 0.0,
        beat_triggered: false,
        ..LiveVisualizerSnapshot::default()
    };
    // Sub-bass nearly empty; vocals & piano fundamentals/harmonics in bands 14..42
    for b in 0..12 {
        vocal_snap.spectrum_64[b] = 0.02;
    }
    for b in 14..42 {
        vocal_snap.spectrum_64[b] = 0.16 + ((b % 5) as f32) * 0.024;
    }

    let mut peak_max_lift = 0.0f32;
    let mut peak_mean_lift = 0.0f32;
    let mut max_std_dev = 0.0f32;
    for f in 0..60 {
        // Slight natural syllable modulation every 12 frames
        let syl = 0.85 + 0.25 * ((f as f32) * 0.35).sin();
        vocal_snap.mid_energy = 0.20 * syl;
        viz.step(&vocal_snap, 1.0 / 60.0, false);
        let (mean_z, max_z, std_z) = viz.rod_lift_stats();
        peak_max_lift = peak_max_lift.max(max_z);
        peak_mean_lift = peak_mean_lift.max(mean_z);
        max_std_dev = max_std_dev.max(std_z);
    }
    assert!(
        peak_max_lift >= 15.0 && peak_mean_lift >= 7.0,
        "reactor rods must exhibit clear vertical lift at -21 dBFS vocal playback: max={peak_max_lift:.1}px, mean={peak_mean_lift:.1}px"
    );
    assert!(
        max_std_dev >= 2.2,
        "reactor rods must clatter differentially rather than moving as a flat sheet: std={max_std_dev:.2}px"
    );

    // 3. Soft -34 dBFS acoustic passage must also visibly oscillate (> 7 px max lift)
    let mut soft_viz = VisualizerState::default();
    let mut soft_snap = vocal_snap.clone();
    soft_snap.rms_db = -34.0;
    soft_snap.peak_db_l = -27.0;
    soft_snap.peak_db_r = -27.0;
    soft_snap.mid_energy = 0.09;
    for v in &mut soft_snap.spectrum_64 {
        *v *= 0.45;
    }
    let mut soft_max = 0.0f32;
    for _ in 0..45 {
        soft_viz.step(&soft_snap, 1.0 / 60.0, false);
        soft_max = soft_max.max(soft_viz.rod_lift_stats().1);
    }
    assert!(
        soft_max >= 8.0,
        "soft -34 dBFS passage must still visibly lift rods: soft_max={soft_max:.1}px"
    );

    // 4. Frame-rate invariance check: 240 Hz vs 60 Hz on vocal crescendo must stay consistent without runaway velocity stacking
    let mut viz_60 = VisualizerState::default();
    let mut viz_240 = VisualizerState::default();
    let mut max_60 = 0.0f32;
    let mut max_240 = 0.0f32;
    for step_ms in 0..60 {
        let env = ((step_ms as f32) / 12.0).clamp(0.0, 1.0);
        let mut cresc = vocal_snap.clone();
        cresc.mid_energy = 0.05 + 0.34 * env;
        viz_60.step(&cresc, 1.0 / 60.0, false);
        max_60 = max_60.max(viz_60.rod_lift_stats().1);
        for _ in 0..4 {
            viz_240.step(&cresc, 1.0 / 240.0, false);
            max_240 = max_240.max(viz_240.rod_lift_stats().1);
        }
    }
    assert!(
        max_240 >= 14.0 && (max_240 - max_60).abs() <= 12.0,
        "240 Hz rod lift ({max_240:.1}px) must stay consistent with 60 Hz ({max_60:.1}px)"
    );

    // 5. Transition back to silence must settle all rods cleanly to 0.0 px
    for _ in 0..45 {
        viz.step(&silent_snap, 1.0 / 60.0, false);
    }
    let (_, settled_max, _) = viz.rod_lift_stats();
    assert!(
        settled_max == 0.0,
        "rods must return to 0.0 px during silence"
    );
    assert!(!viz.has_settling_motion());
}

#[test]
#[ignore]
fn live_verify_amp_agent_callbacks_forensic_and_rods() {
    use am_light_lib::am_agent::{
        com_security_init_hr, control, disconnect_agent, get_playback_state,
        init_process_com_security, play_tracks, playback_event_count,
    };
    use am_light_lib::audio_viz::{sample_live_visualizer, set_viz_subscribed};
    use am_light_lib::visualizers::VisualizerState;
    use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };

    // 1. Reproduce exact run_native_app startup sequence: STA -> init_process_com_security -> WIC -> MMDevice
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let sec_hr = init_process_com_security();
        println!("[LIVE] CoInitializeSecurity HRESULT = 0x{:08X}", sec_hr as u32);
        assert_eq!(sec_hr, 0, "CoInitializeSecurity must be S_OK");
        let _wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .expect("WIC factory");
    }
    let devs = am_light_lib::audio_viz::list_output_devices().expect("list devices");
    println!("[LIVE] Output devices ({}): {:?}", devs.len(), devs.first().map(|d| (&d.name, d.sample_rate, &d.format_tag)));
    assert_eq!(com_security_init_hr(), 0);

    // 2. Search catalog for `下一个天亮` and start live AMPLibraryAgent lossless playback
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let search_json = rt
        .block_on(am_light_lib::am_api::fetch_am_api(
            "v1/catalog/cn/search?term=%E4%B8%8B%E4%B8%80%E4%B8%AA%E5%A4%A9%E4%BA%AE&types=songs&limit=5&extend=audioTraits&l=zh-Hans-CN".to_string(),
            None,
            None,
            Some("cn".to_string()),
        ))
        .expect("catalog search");
    let items = search_json
        .pointer("/results/songs/data")
        .and_then(|v| v.as_array())
        .expect("songs array");
    let track = items
        .iter()
        .find_map(|it| parse_track_from_am_json(it, None, None))
        .expect("parsed track");
    println!(
        "[LIVE] Found track: {} - {} (id={}, traits={:?})",
        track.name, track.artist_name, track.id, track.audio_traits
    );

    let evt_before = playback_event_count();
    let conn_st = am_light_lib::am_agent::ensure_agent_connected().expect("ensure_agent_connected");
    println!(
        "[LIVE CONNECT] pid={:?}, client_id={}, state_code={}, evts_on_connect={}",
        conn_st.agent_pid,
        conn_st.client_id,
        conn_st.state_code,
        playback_event_count() - evt_before
    );

    struct AgentCleanupGuard;
    impl Drop for AgentCleanupGuard {
        fn drop(&mut self) {
            let _ = am_light_lib::am_agent::control("stop", None);
            am_light_lib::audio_viz::set_viz_subscribed(false);
            let _ = am_light_lib::am_agent::disconnect_agent();
        }
    }
    let _cleanup_guard = AgentCleanupGuard;

    set_viz_subscribed(true);
    let init_st = play_tracks(vec![track], 0).expect("play_tracks via AMPLibraryAgent");
    let (hr_pb, hr_pbcb, reg_toks) = am_light_lib::am_agent::playback_reg_diagnostics();
    println!(
        "[LIVE] Initial state after play_tracks: status={}, dur={:.1}s | hr_pb=0x{:08X}, hr_pbcb=0x{:08X}, toks=0x{:016X}",
        init_st.status,
        init_st.duration_sec,
        hr_pb as u32,
        hr_pbcb as u32,
        reg_toks
    );

    let mut viz = VisualizerState::default();
    viz.style = VizStyle::AudioLink;
    viz.set_audiolink_demo(am_light_lib::viz_audiolink_gpu::AudioLinkDemo::ReactorCore);
    let mut max_rod_seen = 0.0f32;
    let mut mean_rod_seen = 0.0f32;

    for sec_idx in 0..420 {
        std::thread::sleep(std::time::Duration::from_millis(16));
        let snap = sample_live_visualizer(0.016);
        viz.step(&snap, 0.016, false);
        let (rm, rx, rs) = viz.rod_lift_stats();
        if snap.active_signal {
            max_rod_seen = max_rod_seen.max(rx);
            mean_rod_seen = mean_rod_seen.max(rm);
        }
        if sec_idx % 60 == 59 {
            let pb = get_playback_state();
            let evts = playback_event_count();
            let apps_dbg: Vec<String> = snap
                .active_apps
                .iter()
                .map(|a| format!("{}:{:.1}dB", a.exe_name, a.peak_db))
                .collect();
            println!(
                "[LIVE t={:.1}s] pb_evts={} status={} pos={:.2}/{:.1}s qual={:?} apps={:?} | rms={:.1}dB tier={} title='{}' cut={:.2}kHz drop={:.1}dB bw={} grid='{}' | rods(mean={:.1}px, max={:.1}px, std={:.1}px)",
                (sec_idx + 1) as f32 * 0.016,
                evts,
                pb.status,
                pb.position_sec,
                pb.duration_sec,
                pb.audio_quality,
                apps_dbg,
                snap.rms_db,
                snap.tier_code,
                snap.verdict_title,
                snap.cutoff_hz / 1000.0,
                snap.brickwall_drop_db,
                snap.has_brickwall_cut,
                snap.detected_bit_grid,
                rm,
                rx,
                rs
            );
            let other_louder_app = snap.active_apps.iter().any(|a| {
                !a.exe_name.eq_ignore_ascii_case("AMPLibraryAgent.exe") && a.peak_db > -45.0
            });
            if !other_louder_app {
                assert!(
                    !snap.tier_code.starts_with("lossy"),
                    "LIVE FALSE POSITIVE DETECTED on 下一个天亮: tier={}, title={}",
                    snap.tier_code,
                    snap.verdict_title
                );
            }
        }
    }

    let evt_after = playback_event_count();
    let final_pb = get_playback_state();

    // 3. Attack Surface 2: Kill AMPLibraryAgent.exe externally mid-song and verify seamless
    // session reconnect + fresh IPlaybackEventDelegate callback delivery on `control("toggle", None)`!
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/IM", "AMPLibraryAgent.exe"])
        .output();
    std::thread::sleep(std::time::Duration::from_millis(350));
    let evt_pre_recover = playback_event_count();
    let recovered_st = control("toggle", None).expect("seamless recovery after AMPLibraryAgent crash");
    assert_eq!(recovered_st.status, "Playing");
    std::thread::sleep(std::time::Duration::from_millis(1200));
    let evt_post_recover = playback_event_count();
    println!(
        "[LIVE CRASH RECOVERY] status={}, pos={:.2}s, new_pb_evts={}",
        recovered_st.status,
        get_playback_state().position_sec,
        evt_post_recover - evt_pre_recover
    );
    assert!(
        evt_post_recover > evt_pre_recover,
        "reconnected AMPLibraryAgent session must deliver fresh IPlaybackEventDelegate callbacks"
    );

    let _ = control("stop", None);
    set_viz_subscribed(false);
    let _ = disconnect_agent();

    println!(
        "[LIVE SUMMARY] pb_events_delta={}, final_pos={:.2}s, max_rod_lift={:.1}px, mean_rod_lift={:.1}px",
        evt_after - evt_before,
        final_pb.position_sec,
        max_rod_seen,
        mean_rod_seen
    );
    assert!(
        evt_after > evt_before,
        "AMPLibraryAgent out-of-proc IPlaybackEventDelegate must deliver >0 events (got 0)"
    );
    assert!(
        final_pb.position_sec > 2.0,
        "Playback timeline must advance during live AMPLibraryAgent playback (got {:.2}s)",
        final_pb.position_sec
    );
    assert!(
        max_rod_seen >= 10.0,
        "Chernobyl reactor rods must lift >=10px on live 下一个天亮 intro (got {:.1}px)",
        max_rod_seen
    );
}

#[test]
fn test_tempo_tracker_comb_autocorr_bpm_accuracy() {
    use am_light_lib::audio_viz::TempoTracker;

    let sr = 48_000u32;
    for &target_bpm in &[96.0f32, 124.0, 148.0] {
        let mut tracker = TempoTracker::new(sr);
        let beat_period = 60.0 / (target_bpm as f64);
        let total_sec = 9.0f64;
        let total_frames = (total_sec * sr as f64) as usize;
        let mut pcm: Vec<[f32; 2]> = Vec::with_capacity(total_frames);

        // Synthesize realistic multi-band drum groove:
        // - Beats 0, 1, 2, 3: 62 Hz sub-bass kick + transient click
        // - Beats 1, 3: 220 Hz + broadband snare burst
        // - Off-beats (0.5, 1.5, ...): 6.5 kHz hi-hat (tests octave/double-time disambiguation!)
        for n in 0..total_frames {
            let t = (n as f64) / (sr as f64);
            let beat_pos = t / beat_period;
            let beat_idx = beat_pos.floor() as u64;
            let within_beat = (beat_pos - beat_pos.floor()) * beat_period;

            // Kick on every quarter-note beat
            let kick_env = (-within_beat * 26.0).exp() as f32;
            let kick_freq = 58.0 + 90.0 * (-within_beat * 55.0).exp();
            let kick = (2.0 * std::f64::consts::PI * kick_freq * within_beat).sin() as f32 * kick_env * 0.65;

            // Snare on backbeats (1, 3)
            let snare = if beat_idx % 2 == 1 {
                let s_env = (-within_beat * 20.0).exp() as f32;
                let noise = (((n as u64).wrapping_mul(6364136223846793005).wrapping_add(1) >> 33) as f32
                    / (u32::MAX as f32 / 2.0))
                    - 1.0;
                let body = (2.0 * std::f64::consts::PI * 210.0 * within_beat).sin() as f32;
                (noise * 0.55 + body * 0.45) * s_env * 0.42
            } else {
                0.0
            };

            // 8th-note hi-hat
            let eighth_within = ((beat_pos * 2.0).fract()) * (beat_period * 0.5);
            let hat_env = (-eighth_within * 65.0).exp() as f32;
            let hat = (2.0 * std::f64::consts::PI * 6800.0 * t).sin() as f32 * hat_env * 0.14;

            let s = (kick + snare + hat).clamp(-0.98, 0.98);
            pcm.push([s, s]);
        }

        // Feed in realistic 480-frame (10ms) WASAPI chunks
        let mut beat_triggers = 0u32;
        let mut prev_seq = 0u64;
        for chunk in pcm.chunks(480) {
            tracker.observe_stereo_pcm(chunk);
            if tracker.beat_seq != prev_seq {
                beat_triggers += 1;
                prev_seq = tracker.beat_seq;
            }
        }

        let err = (tracker.locked_bpm - target_bpm).abs();
        assert!(
            err <= 2.0,
            "TempoTracker failed on {target_bpm} BPM: got {:.2} BPM (err={err:.2}, conf={:.2})",
            tracker.locked_bpm,
            tracker.confidence
        );
        assert!(
            beat_triggers >= 6,
            "TempoTracker PLL must fire beat triggers along {target_bpm} BPM groove (got {beat_triggers})"
        );
    }
}

#[test]
fn test_clock_fixes_onset_soft_pll_alias_epoch_and_smtc() {
    use am_light_lib::am_agent::{
        current_play_cmd_epoch, dispatch_playback_event_plist, get_live_agent_playhead_ext,
        get_playback_state, state_seq, AgentTrackInput,
    };
    use am_light_lib::app_ui::AppUi;
    use am_light_lib::bplist::PlistValue;
    use am_light_lib::lyrics_view::{LyricsHitAction, LyricsViewState};
    use am_light_lib::smtc::SmtcState;
    use std::time::{Duration, Instant};

    // 1. P0-1 & P2-1: zero pause/resume jump in `LyricsViewState::synced_playhead_sec`.

    let mut lv = LyricsViewState::default();
    lv.step(None, false, "test:pause_jump", 42.50, true, 0.0, None, 720.0, 0.016, false, true);
    let ph_playing = lv.synced_playhead_sec;
    lv.step(None, false, "test:pause_jump", 42.50, false, 0.0, None, 720.0, 0.016, false, true);
    let ph_paused = lv.synced_playhead_sec;
    assert!(
        (ph_playing - ph_paused).abs() < 1e-9,
        "synced_playhead_sec must NEVER jump on pause/resume: playing={ph_playing}, paused={ph_paused}"
    );

    // 2. P0-2, P0-3, P1-1 & P1-2:
    //    - Pre-establish Song A (`pqiID = 9400`) so `pqi_switched` triggers cleanly on Song B (`pqiID = 9401`)
    dispatch_playback_event_plist(&PlistValue::dict([
        (
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(9400)),
                (
                    "identifiers",
                    PlistValue::dict([("storeAdamID", PlistValue::UInt(1000001))]),
                ),
                ("line1", PlistValue::String("Prev Track".to_string())),
            ]),
        ),
        (
            "time",
            PlistValue::dict([
                ("scrubberState", PlistValue::String("duration".to_string())),
                ("canBePositioned", PlistValue::Bool(true)),
                ("currentTime", PlistValue::Real(85.0)),
                ("duration", PlistValue::Real(269.0)),
            ]),
        ),
        (
            "controls",
            PlistValue::dict([("playButtonState", PlistValue::String("pause".to_string()))]),
        ),
    ]));

    // Simulate user clicking a library `i.xxxx` track that resolves to numeric `storeAdamID = 1440818842`
    let mut ui = AppUi::new(0);
    let lib_track = AgentTrackInput {
        id: "i.lib_alias_01".to_string(),
        catalog_id: None,
        kind: Some("song".to_string()),
        name: "晴天".to_string(),
        artist_name: "周杰伦".to_string(),
        album_name: "叶惠美".to_string(),
        duration_sec: 269.0,
        artwork_url: None,
        audio_traits: Vec::new(),
    };
    ui.begin_optimistic_playback_loading(Some(&lib_track), None);
    // Align synthetic test epoch with current agent epoch (real `play_tracks` bumps `PLAY_CMD_EPOCH` by +1)
    ui.loading_cmd_epoch = current_play_cmd_epoch();
    assert!(ui.playback_loading);
    assert_eq!(ui.smtc.adam_id.as_deref(), Some("i.lib_alias_01"));

    // P0-3: Song B arrives with `canBePositioned = true` & `scrubberState = "duration"` at `t = 0.0`
    // while `playButtonState = "play"` (FairPlay/ALAC still buffering) — MUST NOT prematurely unlock clock!
    let seq_before = state_seq();
    dispatch_playback_event_plist(&PlistValue::dict([
        (
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(9401)),
                (
                    "identifiers",
                    PlistValue::dict([("storeAdamID", PlistValue::UInt(1440818842))]),
                ),
                ("line1", PlistValue::String("晴天".to_string())),
            ]),
        ),
        (
            "controls",
            PlistValue::dict([
                ("playButtonState", PlistValue::String("play".to_string())),
                ("targetRate", PlistValue::Real(1.0)),
            ]),
        ),
        (
            "time",
            PlistValue::dict([
                ("scrubberState", PlistValue::String("duration".to_string())),
                ("canBePositioned", PlistValue::Bool(true)),
                ("currentTime", PlistValue::Real(0.0)),
                ("duration", PlistValue::Real(269.0)),
            ]),
        ),
    ]));
    assert!(state_seq() > seq_before);
    std::thread::sleep(Duration::from_millis(65));
    assert!(
        get_playback_state().position_sec < 0.005,
        "P0-3: canBePositioned=true at t=0.0 with playButtonState='play' must NOT advance clock during buffering!"
    );

    // Now render clock advances past 20ms (`currentTime = 0.08`, `playButtonState = "pause"`) on resolved `storeAdamID = 1440818842`
    dispatch_playback_event_plist(&PlistValue::dict([
        (
            "controls",
            PlistValue::dict([("playButtonState", PlistValue::String("pause".to_string()))]),
        ),
        (
            "time",
            PlistValue::dict([
                ("scrubberState", PlistValue::String("duration".to_string())),
                ("canBePositioned", PlistValue::Bool(true)),
                ("currentTime", PlistValue::Real(0.08)),
                ("duration", PlistValue::Real(269.0)),
            ]),
        ),
    ]));
    let (_, _, _, _, resolved_ep) = get_live_agent_playhead_ext().expect("live agent ext");
    assert!(resolved_ep >= ui.loading_cmd_epoch);

    // P0-2: `on_playback_state_changed` MUST immediately adopt `1440818842` (zero 5.2s freeze at 0.00s!)
    ui.on_playback_state_changed(get_playback_state());
    assert_eq!(ui.smtc.adam_id.as_deref(), Some("1440818842"));
    assert!(
        !ui.playback_loading,
        "P0-2: playback_loading must clear immediately once resolved storeAdamID starts playing"
    );
    assert!(ui.smtc.position_sec >= 0.08);

    // P1-1: Delayed `LoadedTimeRangesChanged` event arriving 35ms..90ms BEHIND monotonic clock must NEVER snap playhead backward!
    dispatch_playback_event_plist(&PlistValue::dict([
        (
            "controls",
            PlistValue::dict([("playButtonState", PlistValue::String("pause".to_string()))]),
        ),
        (
            "time",
            PlistValue::dict([
                ("scrubberState", PlistValue::String("duration".to_string())),
                ("canBePositioned", PlistValue::Bool(true)),
                ("currentTime", PlistValue::Real(20.00)),
                ("duration", PlistValue::Real(269.0)),
            ]),
        ),
    ]));
    std::thread::sleep(Duration::from_millis(50));
    let pos_before_late_hls = get_playback_state().position_sec;
    // Simulate HLS chunk callback carrying a 60ms-stale `currentTime`
    dispatch_playback_event_plist(&PlistValue::dict([(
        "time",
        PlistValue::dict([
            ("scrubberState", PlistValue::String("duration".to_string())),
            ("canBePositioned", PlistValue::Bool(true)),
            ("currentTime", PlistValue::Real(pos_before_late_hls - 0.075)),
        ]),
    )]));
    let pos_after_late_hls = get_playback_state().position_sec;
    assert!(
        pos_after_late_hls + 1e-4 >= pos_before_late_hls,
        "P1-1: delayed LoadedTimeRangesChanged must NEVER snap playhead backward: before={pos_before_late_hls}, after={pos_after_late_hls}"
    );

    // P1-2 / P0-4: Gapless `pqi_switched` to an uncached track without `duration` must reset `duration_sec` to 0.0 (never keep Song A's 269.0s!)
    dispatch_playback_event_plist(&PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(9402)),
            ("storeAdamID", PlistValue::UInt(987654321)),
            ("line1", PlistValue::String("Uncached Gapless Song".to_string())),
        ]),
    )]));
    assert_eq!(
        get_playback_state().duration_sec,
        0.0,
        "P1-2: pqi_switched must reset duration_sec to 0.0 instead of carrying over previous song's duration!"
    );

    // Shut down active agent state (`currentTime > 0.02` clears onset watch, then `playButtonState = "stop"` -> `snap.active = false`)
    dispatch_playback_event_plist(&PlistValue::dict([
        ("currentTime", PlistValue::Real(0.05)),
        ("isPlaying", PlistValue::Bool(false)),
    ]));
    dispatch_playback_event_plist(&PlistValue::dict([(
        "controls",
        PlistValue::dict([("playButtonState", PlistValue::String("stop".to_string()))]),
    )]));
    assert!(get_live_agent_playhead_ext().is_none());

    // 3. P1-3 & P1-4: External SMTC `sampled_at`, zero-sawtooth `timeline_updated_univ`, seek snapback guard, & stale track-switch clamp!
    let mut smtc_ui = AppUi::new(0);
    {
        let base_smtc = SmtcState {
            active: true,
            app_id: "AppleInc.AppleMusicWin".to_string(),
            title: "Song Alpha".to_string(),
            artist: "Artist One".to_string(),
            album: "Album One".to_string(),
            status: "Playing".to_string(),
            position_sec: 238.2,
            duration_sec: 240.0,
            backend_mode: "smtc".to_string(),
            sampled_at: Some(Instant::now() - Duration::from_millis(80)),
            timeline_updated_univ: 500_001,
            position_is_calibrated: false,
            ..SmtcState::default()
        };
        smtc_ui.on_playback_state_changed(base_smtc.clone());
        assert!(
            smtc_ui.smtc.position_sec >= 238.27,
            "sampled_at age must be compensated on receipt"
        );
        let anchor_1 = smtc_ui.playhead_anchor_snapshot();

        // Same `timeline_updated_univ = 500_001` 40ms later MUST leave `(playhead_anchor_sec, playhead_anchor_inst)` untouched!
        std::thread::sleep(Duration::from_millis(35));
        let mut poll_same_univ = base_smtc.clone();
        poll_same_univ.sampled_at = Some(Instant::now());
        smtc_ui.on_playback_state_changed(poll_same_univ);
        let anchor_2 = smtc_ui.playhead_anchor_snapshot();
        assert_eq!(
            anchor_1, anchor_2,
            "P1-4: identical timeline_updated_univ must NEVER re-blend playhead anchor (zero 420ms sawtooth!)"
        );

        // Optimistic external SMTC seek to `60.0s` MUST suppress pre-seek `238.5s` snapshot!
        smtc_ui.handle_lyrics_action(LyricsHitAction::SeekToSec(60.0));
        let mut stale_pre_seek = base_smtc.clone();
        stale_pre_seek.position_sec = 238.6;
        stale_pre_seek.sampled_at = Some(Instant::now());
        smtc_ui.on_playback_state_changed(stale_pre_seek);
        assert!(
            (smtc_ui.smtc.position_sec - 60.0).abs() < 0.25,
            "P1-3: stale pre-seek SMTC snapshot must be suppressed, got {}",
            smtc_ui.smtc.position_sec
        );

        // Track switch to Song Beta while `timeline_updated_univ` is STILL Song Alpha's `500_001` MUST clamp position & duration to 0.0!
        let mut switch_stale_tl = base_smtc.clone();
        switch_stale_tl.title = "Song Beta".to_string();
        switch_stale_tl.position_sec = 239.4;
        switch_stale_tl.duration_sec = 240.0;
        switch_stale_tl.sampled_at = Some(Instant::now());
        smtc_ui.on_playback_state_changed(switch_stale_tl.clone());
        assert_eq!(smtc_ui.smtc.position_sec, 0.0);
        assert_eq!(smtc_ui.smtc.duration_sec, 0.0);
        assert_eq!(smtc_ui.lyrics_fetched_with_dur, 0.0);

        // Once Song Beta's real TimelineProperties (`timeline_updated_univ = 600_001`, `duration_sec = 198.0`) arrives,
        // P0-4 re-dispatches lyrics fetch with `198.0s`!
        let mut switch_fresh_tl = switch_stale_tl;
        switch_fresh_tl.timeline_updated_univ = 600_001;
        switch_fresh_tl.position_sec = 0.25;
        switch_fresh_tl.duration_sec = 198.0;
        switch_fresh_tl.sampled_at = Some(Instant::now());
        smtc_ui.on_playback_state_changed(switch_fresh_tl);
        assert!((smtc_ui.smtc.duration_sec - 198.0).abs() < 0.01);
        assert!((smtc_ui.lyrics_fetched_with_dur - 198.0).abs() < 0.01);
    }
}

#[test]
fn test_backend_clock_immediate_unlock_visualizer_sub_and_non_emph_lyrics() {
    use am_light_lib::am_agent::{dispatch_playback_event_plist, get_playback_state};
    use am_light_lib::audio_viz::{is_viz_subscribed, set_viz_subscribed};
    use am_light_lib::bplist::PlistValue;
    use am_light_lib::lyrics::{parse_ttml_lyrics, NonEmphasisLyricsEffect};
    use am_light_lib::lyrics_view::build_disjoint_unit_cells;
    use am_light_lib::theme::RectF;
    use std::time::Duration;

    // 1. Authoritative backend clock: NEVER advances on targetRate=1.0 alone, unlocks IMMEDIATELY at 0:00 on pause+duration
    dispatch_playback_event_plist(&PlistValue::dict([(
        "controls",
        PlistValue::dict([("playButtonState", PlistValue::String("stop".to_string()))]),
    )]));
    dispatch_playback_event_plist(&PlistValue::dict([
        (
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(97711)),
                ("storeAdamID", PlistValue::UInt(99001122)),
                ("line1", PlistValue::String("Auth Test".to_string())),
                ("artist", PlistValue::String("Artist".to_string())),
                ("duration", PlistValue::Real(200.0)),
            ]),
        ),
        (
            "controls",
            PlistValue::dict([
                ("playButtonState", PlistValue::String("play".to_string())),
                ("targetRate", PlistValue::Real(1.0)),
            ]),
        ),
        (
            "time",
            PlistValue::dict([("scrubberState", PlistValue::String("indeterminate".to_string()))]),
        ),
    ]));
    dispatch_playback_event_plist(&PlistValue::dict([(
        "controls",
        PlistValue::dict([("targetRate", PlistValue::Real(1.0))]),
    )]));
    std::thread::sleep(Duration::from_millis(60));
    let st_wait = get_playback_state();
    assert_ne!(st_wait.status, "Playing");
    assert!(!st_wait.position_is_calibrated);
    assert!(st_wait.position_sec < 0.001);

    dispatch_playback_event_plist(&PlistValue::dict([
        (
            "nowplaying",
            PlistValue::dict([("pqiID", PlistValue::UInt(97711))]),
        ),
        (
            "controls",
            PlistValue::dict([("playButtonState", PlistValue::String("pause".to_string()))]),
        ),
        (
            "time",
            PlistValue::dict([
                ("scrubberState", PlistValue::String("duration".to_string())),
                ("canBePositioned", PlistValue::Bool(true)),
                ("currentTime", PlistValue::Real(0.0)),
            ]),
        ),
    ]));
    let st_now = get_playback_state();
    assert_eq!(st_now.status, "Playing");
    assert!(st_now.position_is_calibrated, "must calibrate at 0:00 without 320ms delay");
    std::thread::sleep(Duration::from_millis(75));
    assert!(get_playback_state().position_sec >= 0.045);

    // 1b. Regression: `time`-only onset packet (`currentTime > 0.02`, `canBePositioned: true`,
    // with NO `controls` dict) promotes desired playback from `Paused` to `Playing`.
    dispatch_playback_event_plist(&PlistValue::dict([(
        "controls",
        PlistValue::dict([("playButtonState", PlistValue::String("stop".to_string()))]),
    )]));
    dispatch_playback_event_plist(&PlistValue::dict([
        (
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(97712)),
                ("storeAdamID", PlistValue::UInt(99001123)),
                ("line1", PlistValue::String("Time-Only Onset Test".to_string())),
                ("artist", PlistValue::String("Artist".to_string())),
                ("duration", PlistValue::Real(210.0)),
            ]),
        ),
        (
            "controls",
            PlistValue::dict([
                ("playButtonState", PlistValue::String("play".to_string())),
                ("targetRate", PlistValue::Real(1.0)),
            ]),
        ),
        (
            "time",
            PlistValue::dict([
                ("scrubberState", PlistValue::String("indeterminate".to_string())),
                ("currentTime", PlistValue::Real(0.0)),
            ]),
        ),
    ]));
    let st_buf = get_playback_state();
    assert_ne!(st_buf.status, "Playing");
    assert!(st_buf.position_sec < 0.001);

    dispatch_playback_event_plist(&PlistValue::dict([(
        "time",
        PlistValue::dict([
            ("currentTime", PlistValue::Real(0.08)),
            ("canBePositioned", PlistValue::Bool(true)),
        ]),
    )]));
    let st_promoted = get_playback_state();
    assert_eq!(st_promoted.status, "Playing");
    assert!(st_promoted.position_is_calibrated);
    std::thread::sleep(Duration::from_millis(60));
    assert!(get_playback_state().position_sec > 0.11);

    dispatch_playback_event_plist(&PlistValue::dict([(
        "controls",
        PlistValue::dict([("playButtonState", PlistValue::String("stop".to_string()))]),
    )]));

    // 2. WASAPI subscription: gated by Visualizer page OR `live_eq_icon_spectrum` toggle while Playing
    set_viz_subscribed(false);
    let mut ui = am_light_lib::app_ui::AppUi::new(0);
    ui.smtc.status = "Playing".to_string();
    ui.route = am_light_lib::app_ui::PageRoute::Home;
    ui.settings.live_eq_icon_spectrum = false;
    ui.update_viz_subscription();
    assert!(
        !is_viz_subscribed(),
        "Home while Playing with live_eq_icon_spectrum=false must NOT subscribe WASAPI"
    );

    ui.settings.live_eq_icon_spectrum = true;
    ui.update_viz_subscription();
    assert!(
        is_viz_subscribed(),
        "Home while Playing with live_eq_icon_spectrum=true must subscribe lightweight WASAPI"
    );

    ui.smtc.status = "Paused".to_string();
    ui.update_viz_subscription();
    assert!(!is_viz_subscribed(), "Home while Paused must release WASAPI");

    ui.smtc.status = "Playing".to_string();
    ui.route = am_light_lib::app_ui::PageRoute::Visualizer;
    ui.show_lyrics_overlay = false;
    ui.update_viz_subscription();
    assert!(is_viz_subscribed(), "Visualizer page must subscribe WASAPI");

    ui.show_lyrics_overlay = true;
    ui.settings.lyrics_backdrop.audio_reactivity = true;
    ui.settings.reduce_motion = false;
    ui.update_viz_subscription();
    assert!(
        is_viz_subscribed(),
        "Lyrics overlay with AudioLink enabled must keep lightweight WASAPI capture"
    );
    ui.settings.lyrics_backdrop.audio_reactivity = false;
    ui.update_viz_subscription();
    assert!(
        !is_viz_subscribed(),
        "Lyrics overlay with AudioLink disabled must pause WASAPI capture"
    );
    set_viz_subscribed(false);

    // 3. NonEmphasisLyricsEffect default & TTML emphasis vs normal syllable classification
    let def_fx = NonEmphasisLyricsEffect::default();
    assert_eq!(def_fx, NonEmphasisLyricsEffect::None);
    assert!(!def_fx.glow() && !def_fx.scale());
    assert!(NonEmphasisLyricsEffect::GlowOnly.glow() && !NonEmphasisLyricsEffect::GlowOnly.scale());
    assert!(!NonEmphasisLyricsEffect::ScaleOnly.glow() && NonEmphasisLyricsEffect::ScaleOnly.scale());
    assert!(NonEmphasisLyricsEffect::Both.glow() && NonEmphasisLyricsEffect::Both.scale());

    let emph_ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:itunes="http://music.apple.com/lyric-ttml-internal"><body><div>
        <p begin="00:01.000" end="00:03.500">
          <span begin="00:01.000" end="00:01.350" itunes:emphasis="true">Oh</span>
          <span begin="00:01.400" end="00:01.950">world</span>
          <span begin="00:02.000" end="00:03.500">stay</span>
        </p>
    </div></body></tt>"#;
    let parsed = parse_ttml_lyrics(emph_ttml, "TTML").expect("emph ttml");
    let syls = &parsed.lines[0].syllables;
    assert!(syls[0].is_sustained, "explicit TTML emphasis must mark is_sustained");
    assert!(!syls[1].is_sustained, "0.55s normal word must NOT glow/scale by default");
    assert!(syls[2].is_sustained, "1.50s held word (>= 1.45s Plan A threshold) must mark is_sustained");

    // 4. build_disjoint_unit_cells zero horizontal & vertical overlap
    let raw_units = vec![
        vec![RectF::new(10.0, 2.0, 10.5, 36.0)],
        vec![RectF::new(20.1, 2.0, 10.0, 36.0)],
        vec![RectF::new(10.0, 36.5, 15.0, 36.0)],
    ];
    let cells = build_disjoint_unit_cells(&raw_units);
    let c0 = cells[0][0].clip_rect;
    let c1 = cells[1][0].clip_rect;
    let c2 = cells[2][0].clip_rect;
    assert!(c0.right() <= c1.x + 1e-4, "adjacent chars must not overlap horizontally");
    assert!(c0.bottom() <= c2.y + 1e-4, "adjacent wrapped rows must not overlap vertically");
}

#[test]
fn test_soundstage_semicircle_folding() {
    use am_light_lib::visualizers::map_lr_to_semicircle;

    for (l, r, g) in [
        (0.5f32, 0.5f32, 1.5f32),
        (-0.6, -0.6, 1.8),
        (0.9, -0.9, 2.2),
        (-0.8, 0.2, 1.4),
        (0.0, 0.0, 1.0),
    ] {
        let (nx, ny) = map_lr_to_semicircle(l, r, g);
        assert!(ny >= 0.0, "semicircle ny must never drop below 0: {ny}");
        assert!(
            nx * nx + ny * ny <= 1.0 + 1e-4,
            "semicircle magnitude must stay within unit disk: ({nx}, {ny})"
        );
    }

    // Pure mono in both positive & negative half-cycles maps straight up X = 0
    let (mx_pos, my_pos) = map_lr_to_semicircle(0.4, 0.4, 1.2);
    let (mx_neg, my_neg) = map_lr_to_semicircle(-0.4, -0.4, 1.2);
    assert!(mx_pos.abs() < 1e-5 && my_pos > 0.3);
    assert!(mx_neg.abs() < 1e-5 && (my_pos - my_neg).abs() < 1e-5);

    // Mirror stereo panning symmetry
    let (lx, ly) = map_lr_to_semicircle(0.6, 0.0, 1.2);
    let (rx, ry) = map_lr_to_semicircle(0.0, 0.6, 1.2);
    assert!(lx < 0.0 && rx > 0.0);
    assert!((lx + rx).abs() < 1e-5 && (ly - ry).abs() < 1e-5);
}

#[test]
fn test_motion_art_hls_m3u8_parser() {
    use am_light_lib::motion_art::{
        parse_best_avc_variant_from_master, parse_mp4_url_from_variant,
    };

    let master = r#"#EXTM3U
#EXT-X-VERSION:7
#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=90000,CODECS="avc1.64001f",URI="iframe_486.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=2400000,RESOLUTION=1080x1080,CODECS="hvc1.1.6.L120.90"
hevc_1080.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=486x486,CODECS="avc1.64001f"
avc_486.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=3500000,RESOLUTION=2160x2160,CODECS="avc1.64002a"
avc_2160.m3u8
"#;
    let master_url = "https://mvod.itunes.apple.com/itunes-assets/motion/master.m3u8";
    let picked = parse_best_avc_variant_from_master(master, master_url)
        .expect("must pick avc1 486x486 variant");
    assert_eq!(
        picked,
        "https://mvod.itunes.apple.com/itunes-assets/motion/avc_486.m3u8"
    );

    let variant = r#"#EXTM3U
#EXT-X-TARGETDURATION:6
#EXT-X-MAP:URI="video_486x486.mp4"
#EXTINF:5.9,
video_486x486.mp4
#EXT-X-ENDLIST
"#;
    let mp4 = parse_mp4_url_from_variant(variant, &picked).expect("must extract mp4 url");
    assert_eq!(
        mp4,
        "https://mvod.itunes.apple.com/itunes-assets/motion/video_486x486.mp4"
    );
}

#[test]
fn test_v023_mp4_crop_and_blur_downsample_toggle() {
    use am_light_lib::app_ui::{AppUi, UiAction};
    use am_light_lib::motion_art::compute_clean_display_crop;

    // H.264 486x486 padded to 496x496 macroblock coded frame -> crop strips 10px right/bottom padding!
    assert_eq!(
        compute_clean_display_crop(496, 496, Some((0, 0, 486, 486)), 486, 486),
        (0, 0, 486, 486)
    );
    // Even when MF omits aperture after CURRENTMEDIATYPECHANGED, initial display size catches 16px rounding!
    assert_eq!(
        compute_clean_display_crop(496, 496, None, 486, 486),
        (0, 0, 486, 486)
    );
    // Exact multiple of 16 passes through unchanged
    assert_eq!(
        compute_clean_display_crop(544, 544, None, 544, 544),
        (0, 0, 544, 544)
    );

    let mut ui = AppUi::new(0);
    let init_ds = ui.settings.lyrics_blur_downsample;
    ui.execute_action(UiAction::ToggleLyricsBlurDownsample);
    assert_eq!(ui.settings.lyrics_blur_downsample, !init_ds);
    ui.execute_action(UiAction::ToggleLyricsBlurDownsample);
    assert_eq!(ui.settings.lyrics_blur_downsample, init_ds);
}

#[test]
fn test_v024_adaptive_spectrogram_and_hires_specs() {
    use am_light_lib::audio_viz::{
        enrich_stream_specs_with_live_and_traits, parse_enhanced_hls_variants,
    };
    use am_light_lib::visualizers::compute_adaptive_display_max_hz;

    let nyq_192 = 96_000.0f32;
    let mut bins_20k = vec![-110.0f32; 256];
    for b in 0..54 {
        bins_20k[b] = -32.0;
    }
    // Standard 20kHz music on a 192kHz DAC MUST stay at default 24 kHz!
    let c0 = compute_adaptive_display_max_hz(24_000.0, nyq_192, &bins_20k, &bins_20k, 20_000.0, 12);
    assert!((c0 - 24_000.0).abs() < 1.0, "expected 24kHz default, got {c0}");

    // Ultrasonic energy at ~32 kHz (bins 84..88 of 256 across 96 kHz) expands chart to 48 kHz!
    let mut bins_32k = bins_20k.clone();
    for b in 84..89 {
        bins_32k[b] = -58.0;
    }
    let c1 = compute_adaptive_display_max_hz(c0, nyq_192, &bins_32k, &bins_32k, 32_000.0, 14);
    assert!((c1 - 48_000.0).abs() < 1.0, "expected 48kHz expansion, got {c1}");

    // Ultrasonic energy at ~64 kHz (bins 168..173) expands chart to 96 kHz!
    let mut bins_64k = bins_32k.clone();
    for b in 168..174 {
        bins_64k[b] = -60.0;
    }
    let c2 = compute_adaptive_display_max_hz(c1, nyq_192, &bins_64k, &bins_64k, 64_000.0, 16);
    assert!((c2 - 96_000.0).abs() < 1.0, "expected 96kHz expansion, got {c2}");

    // Reset / track change (`analyzed_frames < 2`) snaps back to 24 kHz!
    let c_reset = compute_adaptive_display_max_hz(c2, nyq_192, &bins_20k, &bins_20k, 0.0, 0);
    assert!((c_reset - 24_000.0).abs() < 1.0, "expected reset to 24kHz, got {c_reset}");

    // Hi-Res 192 kHz parsed even when SAMPLE-RATE only appears in GROUP-ID!
    let gid_only_m3u8 = "\
#EXTM3U\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-alac-stereo-192000-24\",CHANNELS=\"2\"\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-alac-stereo-48000-24\",CHANNELS=\"2\"\n\
#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=5235000,BANDWIDTH=5439000,CODECS=\"alac\",AUDIO=\"audio-alac-stereo-192000-24\"\n\
hi192.m3u8\n\
#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=1690000,BANDWIDTH=1798000,CODECS=\"alac\",AUDIO=\"audio-alac-stereo-48000-24\"\n\
lo48.m3u8\n";
    let sp192 = parse_enhanced_hls_variants(gid_only_m3u8, true, 20, 10).expect("192k specs");
    assert_eq!(sp192.sample_rate_hz, 192_000);
    assert_eq!(sp192.bit_depth, Some(24));

    // Capped `_lossless.m3u8` (48kHz only) upgraded by live AMPLibraryAgent 192kHz & hi-res trait!
    let cap_m3u8 = "\
#EXTM3U\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-alac-stereo-48000-24\",CHANNELS=\"2\",SAMPLE-RATE=48000,BIT-DEPTH=24\n\
#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=1690000,BANDWIDTH=1798000,CODECS=\"alac\",AUDIO=\"audio-alac-stereo-48000-24\"\n\
lo48.m3u8\n";
    let base48 = parse_enhanced_hls_variants(cap_m3u8, true, 20, 10);
    let upgraded = enrich_stream_specs_with_live_and_traits(
        base48.clone(),
        Some(192_000),
        Some(24),
        Some("alac"),
        true,
        true,
        20,
        10,
    )
    .expect("upgraded 192k");
    assert_eq!(upgraded.sample_rate_hz, 192_000);
    assert_eq!(upgraded.tier_label, "Hi-Res 无损");

    let trait_only =
        enrich_stream_specs_with_live_and_traits(base48, None, None, None, true, true, 20, 10)
            .expect("trait hires");
    assert!(trait_only.hires_catalog_trait);
    assert_eq!(trait_only.tier_label, "Hi-Res 无损");
}

#[test]
fn test_v024_soundstage_5band_colors_and_rms_agc() {
    use am_light_lib::audio_viz::{split_stereo_5band_soundstage, LiveVisualizerSnapshot};
    use am_light_lib::visualizers::{
        soundstage_band_color, VisualizerState, SOUNDSTAGE_BAND_COLORS,
    };
    use std::f32::consts::TAU;

    // Distinct colors for all 5 frequency bands (Low -> High)
    for i in 0..5 {
        for j in (i + 1)..5 {
            assert_ne!(
                SOUNDSTAGE_BAND_COLORS[i], SOUNDSTAGE_BAND_COLORS[j],
                "band colors {i} and {j} must be distinct"
            );
        }
        assert_eq!(soundstage_band_color(i as u8), SOUNDSTAGE_BAND_COLORS[i]);
    }

    // Synthesize multi-band stereo signal (80 Hz bass, 300 Hz low-mid, 1 kHz mid, 3.5 kHz high-mid, 9 kHz treble)
    let sr = 48_000u32;
    let make_stereo = |amp: f32| -> Vec<[f32; 2]> {
        (0..256)
            .map(|i| {
                let t = (i as f32) / (sr as f32);
                let bass = (TAU * 80.0 * t).sin() * 0.30 * amp;
                let lm = (TAU * 300.0 * t).sin() * 0.25 * amp;
                let mid = (TAU * 1000.0 * t).sin() * 0.22 * amp;
                let hm = (TAU * 3500.0 * t).sin() * 0.20 * amp;
                let tr = (TAU * 9000.0 * t).sin() * 0.18 * amp;
                [bass + lm + mid * 0.9 + hm * 0.5 + tr, bass + lm * 0.8 + mid + hm + tr * 0.4]
            })
            .collect()
    };

    let loud_lr = make_stereo(0.85);
    let band_pts = split_stereo_5band_soundstage(&loud_lr, sr);
    let mut seen = [0usize; 5];
    for &[_, _, bf] in &band_pts {
        seen[(bf.round() as usize).min(4)] += 1;
    }
    assert!(
        seen.iter().all(|&c| c > 0),
        "all 5 frequency bands must emit stereo soundstage points: {seen:?}"
    );

    // Adaptive RMS AGC: quiet (-22 dB) audio must receive substantially higher gain than loud audio!
    let mut viz_loud = VisualizerState::default();
    let mut snap_loud = LiveVisualizerSnapshot::default();
    snap_loud.active_signal = true;
    snap_loud.peak_db_l = -4.0;
    snap_loud.peak_db_r = -4.0;
    snap_loud.rms_db = -10.0;
    snap_loud.soundstage_lr = loud_lr;
    snap_loud.soundstage_band_pts = band_pts;
    for _ in 0..40 {
        viz_loud.step(&snap_loud, 1.0 / 60.0, false);
    }

    let quiet_lr = make_stereo(0.08);
    let mut viz_quiet = VisualizerState::default();
    let mut snap_quiet = LiveVisualizerSnapshot::default();
    snap_quiet.active_signal = true;
    snap_quiet.peak_db_l = -26.0;
    snap_quiet.peak_db_r = -26.0;
    snap_quiet.rms_db = -32.0;
    snap_quiet.soundstage_lr = quiet_lr.clone();
    snap_quiet.soundstage_band_pts = split_stereo_5band_soundstage(&quiet_lr, sr);
    for _ in 0..60 {
        viz_quiet.step(&snap_quiet, 1.0 / 60.0, false);
    }
    assert!(
        viz_quiet.soundstage_gain_value() > viz_loud.soundstage_gain_value() * 3.0,
        "AGC must boost quiet volume gain significantly: quiet={} vs loud={}",
        viz_quiet.soundstage_gain_value(),
        viz_loud.soundstage_gain_value()
    );
    assert!(
        viz_loud.soundstage_band_counts().iter().all(|&c| c > 0),
        "phosphor cloud must contain all 5 frequency bands: {:?}",
        viz_loud.soundstage_band_counts()
    );
}

#[test]
fn test_v026_radio_limit_inspector_copy_soundstage_bpm_and_search_editing() {
    use am_light_lib::am_agent::AudioPrefs;
    use am_light_lib::am_api::{clamp_station_next_tracks_limit, STATION_NEXT_TRACKS_MAX_LIMIT};
    use am_light_lib::app_ui::{AppUi, PageRoute};
    use am_light_lib::audio_viz::{LiveVisualizerSnapshot, StreamAudioSpecs, TempoTracker};
    use am_light_lib::theme::RectF;
    use am_light_lib::visualizers::{
        format_expected_quality_lines, VisualizerState, VizHitAction, VizHitZone, VizStyle,
    };

    // 1. Radio station next-tracks API limit strictly clamped to <= 10 (fixes HTTP 400 Invalid Parameter Value)
    assert_eq!(STATION_NEXT_TRACKS_MAX_LIMIT, 10);
    assert_eq!(clamp_station_next_tracks_limit(15), 10);
    assert_eq!(clamp_station_next_tracks_limit(25), 10);
    assert_eq!(clamp_station_next_tracks_limit(10), 10);
    assert_eq!(clamp_station_next_tracks_limit(0), 1);

    // 2. Restrained 3-line Audio Inspector copy (`正在播放 \n 高解析度无损 \n 24-bit / 192 kHz · ALAC · 5440 kbps`)
    let hires_spec = StreamAudioSpecs {
        codec: "ALAC".to_string(),
        codec_label: "ALAC (Apple Lossless)".to_string(),
        tier_label: "Hi-Res 无损".to_string(),
        sample_rate_hz: 192_000,
        bit_depth: Some(24),
        channels: "2.0 立体声".to_string(),
        bitrate_kbps: 5440,
        peak_bitrate_kbps: 6200,
        uncompressed_pcm_kbps: Some(9216),
        compression_ratio_pct: Some(59.0),
        atmos_fallback_reason: None,
        hires_catalog_trait: true,
        available_variants: Vec::new(),
    };
    let prefs = AudioPrefs::default();
    let snap = LiveVisualizerSnapshot::default();
    let (l1, l2, l3) = format_expected_quality_lines(
        "Playing",
        Some(&hires_spec),
        None,
        &prefs,
        &snap,
    );
    assert_eq!(l1, "正在播放");
    assert_eq!(l2, "高解析度无损");
    assert_eq!(l3, "24-bit / 192 kHz · ALAC · 5440 kbps");

    // Files of other sources keep the name of their own format.
    let local = |codec: &str, label: &str, tier: &str, sr: u32, bits: Option<u16>, kbps: u32| {
        let spec = StreamAudioSpecs {
            codec: codec.to_string(),
            codec_label: label.to_string(),
            tier_label: tier.to_string(),
            sample_rate_hz: sr,
            bit_depth: bits,
            bitrate_kbps: kbps,
            hires_catalog_trait: bits == Some(24),
            ..hires_spec.clone()
        };
        let (_, tier, line) = format_expected_quality_lines("Paused", Some(&spec), None, &prefs, &snap);
        (tier, line)
    };
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(
        local("FLAC", "FLAC 无损", "高解析度无损", 192_000, Some(24), 5658),
        pair("高解析度无损", "24-bit / 192 kHz · FLAC · 5658 kbps")
    );
    assert_eq!(
        local("ALAC", "ALAC 无损", "高解析度无损", 48_000, Some(24), 1600),
        pair("无损", "24-bit / 48 kHz · ALAC · 1600 kbps")
    );
    assert_eq!(
        local("PCM", "WAV 无损", "无损", 44_100, Some(16), 1411),
        pair("无损", "16-bit / 44.1 kHz · PCM · 1411 kbps")
    );
    assert_eq!(
        local("MP3", "MP3", "极高音质", 44_100, None, 320),
        pair("MP3", "44.1 kHz · MP3 · 320 kbps")
    );
    assert_eq!(
        local("EC-3", "杜比音频", "杜比音效", 48_000, None, 640),
        pair("杜比音频", "48 kHz · Dolby Digital Plus · 640 kbps")
    );

    // 3. Soundstage defaults to blue monochrome (`soundstage_multicolor == false`) & toggles via click
    let viz_def = VisualizerState::default();
    assert!(
        !viz_def.soundstage_multicolor,
        "Soundstage must default to monochrome blue dots"
    );
    let mut ui = AppUi::new(0);
    ui.route = PageRoute::Visualizer;
    ui.viz_state.style = VizStyle::AudioInspector;
    assert!(!ui.viz_state.soundstage_multicolor);
    ui.viz_state.hit_zones.push(VizHitZone::control(
        RectF::new(20.0, 420.0, 400.0, 220.0),
        VizHitAction::ToggleSoundstageColorMode,
    ));
    let _ = ui.on_mouse_down(150.0, 500.0);
    assert!(ui.on_mouse_up(150.0, 500.0));
    assert!(
        ui.viz_state.soundstage_multicolor,
        "First click on Soundstage must switch to 5-band colors"
    );
    let _ = ui.on_mouse_down(150.0, 500.0);
    assert!(ui.on_mouse_up(150.0, 500.0));
    assert!(
        !ui.viz_state.soundstage_multicolor,
        "Second click on Soundstage must switch back to blue monochrome"
    );

    // 4. Upgraded SuperFlux + Hybrid Tempogram BPM accuracy on realistic pop backbeats,
    //    192 kHz Hi-Res sample rate, and quiet -28 dBFS audio with vocal vibrato!
    let synth_backbeat = |sr: u32, target_bpm: f32, gain: f32, add_vibrato: bool| -> f32 {
        let mut tracker = TempoTracker::new(sr);
        let beat_period = 60.0 / (target_bpm as f64);
        let total_frames = (11.0 * sr as f64) as usize;
        let mut pcm: Vec<[f32; 2]> = Vec::with_capacity(total_frames);
        for n in 0..total_frames {
            let t = (n as f64) / (sr as f64);
            let beat_pos = t / beat_period;
            let beat_idx = beat_pos.floor() as u64;
            let within_beat = (beat_pos - beat_pos.floor()) * beat_period;

            // Realistic Pop/Rock backbeat: Kick ONLY on beats 0 & 2, Snare ONLY on beats 1 & 3!
            let kick = if beat_idx % 2 == 0 {
                let k_env = (-within_beat * 24.0).exp() as f32;
                let k_freq = 56.0 + 95.0 * (-within_beat * 50.0).exp();
                (2.0 * std::f64::consts::PI * k_freq * within_beat).sin() as f32 * k_env * 0.65
            } else {
                0.0
            };
            let snare = if beat_idx % 2 == 1 {
                let s_env = (-within_beat * 22.0).exp() as f32;
                let noise = (((n as u64)
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1)
                    >> 33) as f32
                    / (u32::MAX as f32 / 2.0))
                    - 1.0;
                let body = (2.0 * std::f64::consts::PI * 220.0 * within_beat).sin() as f32;
                (noise * 0.62 + body * 0.38) * s_env * 0.52
            } else {
                0.0
            };
            // 8th-note light hi-hat
            let eighth = ((beat_pos * 2.0).fract()) * (beat_period * 0.5);
            let hat = (2.0 * std::f64::consts::PI * 7200.0 * t).sin() as f32
                * (-eighth * 70.0).exp() as f32
                * 0.10;
            // Genuine continuous FM vocal/pad vibrato interference (440 ± 18 Hz @ 5.8 Hz)
            let pad = if add_vibrato {
                let phase = 2.0 * std::f64::consts::PI * 440.0 * t
                    + (18.0 / 5.8) * (2.0 * std::f64::consts::PI * 5.8 * t).sin();
                (phase.sin() as f32) * 0.18
            } else {
                0.0
            };
            let s = ((kick + snare + hat + pad) * gain).clamp(-0.98, 0.98);
            pcm.push([s, s]);
        }
        let chunk_sz = (sr as usize / 100).max(441);
        for ch in pcm.chunks(chunk_sz) {
            tracker.observe_stereo_pcm(ch);
        }
        tracker.locked_bpm
    };

    for &(sr, target, gain, vib, desc) in &[
        (48_000u32, 92.0f32, 0.90f32, false, "48k pop backbeat 92 BPM"),
        (48_000, 118.0, 0.90, true, "48k pop backbeat + vibrato 118 BPM"),
        (48_000, 142.0, 0.90, true, "48k rock/jpop backbeat 142 BPM"),
        (48_000, 172.0, 0.90, false, "48k anime/dnb fast backbeat 172 BPM"),
        (192_000, 128.0, 0.90, true, "192k Hi-Res decimated 128 BPM"),
        (48_000, 108.0, 0.04, true, "quiet -28 dBFS AGC + vibrato 108 BPM"),
    ] {
        let est = synth_backbeat(sr, target, gain, vib);
        let err = (est - target).abs();
        assert!(
            err <= 1.8,
            "TempoTracker v0.2.6 failed on {desc}: expected {target} BPM, got {est:.2} BPM (err={err:.2})"
        );
    }

    // 5. Search box full text editing (`Ctrl+A`, `Ctrl+C`, `Ctrl+X`, `Ctrl+V`, arrows, Home/End, Delete, Shift+Select)
    let mut sui = AppUi::new(0);
    sui.search_focused = true;
    for ch in "周杰伦 Jay".chars() {
        assert!(sui.on_char_input(ch));
    }
    assert_eq!(sui.search_query, "周杰伦 Jay");
    assert_eq!(sui.search_cursor, sui.search_query.len());

    // Ctrl+A selects all, Ctrl+C copies full query
    let (ok_a, clip_a) = sui.on_search_key_down(b'A' as u16, true, false);
    assert!(ok_a && clip_a.is_none());
    assert_eq!(sui.search_selection_range(), Some((0, sui.search_query.len())));
    let (ok_c, clip_c) = sui.on_search_key_down(b'C' as u16, true, false);
    assert!(ok_c && clip_c.as_deref() == Some("周杰伦 Jay"));

    // Typing while all-selected replaces entire string cleanly
    assert!(sui.on_char_input('晴'));
    assert!(sui.on_char_input('天'));
    assert_eq!(sui.search_query, "晴天");
    assert_eq!(sui.search_selection_range(), None);

    // Shift+Left selects last CJK character "天", Ctrl+X cuts it
    let (ok_sl, _) = sui.on_search_key_down(0x25 /* VK_LEFT */, false, true);
    assert!(ok_sl);
    assert_eq!(sui.search_selected_text().as_deref(), Some("天"));
    let (ok_x, clip_x) = sui.on_search_key_down(b'X' as u16, true, false);
    assert!(ok_x && clip_x.as_deref() == Some("天"));
    assert_eq!(sui.search_query, "晴");

    // Paste inserts at cursor; Home + Delete removes first character
    assert!(sui.on_paste_text("天 稻香"));
    assert_eq!(sui.search_query, "晴天 稻香");
    let (ok_home, _) = sui.on_search_key_down(0x24 /* VK_HOME */, false, false);
    assert!(ok_home && sui.search_cursor == 0);
    let (ok_del, _) = sui.on_search_key_down(0x2E /* VK_DELETE */, false, false);
    assert!(ok_del);
    assert_eq!(sui.search_query, "天 稻香");

    // End + Ctrl+A + Backspace clears cleanly
    let (ok_end, _) = sui.on_search_key_down(0x23 /* VK_END */, false, false);
    assert!(ok_end && sui.search_cursor == sui.search_query.len());
    let _ = sui.on_search_key_down(b'A' as u16, true, false);
    assert!(sui.on_char_input('\u{08}'));
    assert_eq!(sui.search_query, "");
    assert_eq!(sui.search_cursor, 0);
}

#[test]
fn test_r3_dxva_target_dim_hls_parser_downscaler_and_gpu_fallback() {
    use am_light_lib::app_ui::AppUi;
    use am_light_lib::d2d_renderer::{D2DRenderer, MOTION_TEXTURE_LRU_CAP};
    use am_light_lib::motion_art::{
        bucket_target_dim, compute_scaled_dimensions, downscale_bgra_frame,
        parse_avc_variant_for_target_dim, parse_best_avc_variant_from_master,
        MotionFrameSnapshot,
    };
    use am_light_lib::theme::{Color, RectF};
    use std::sync::Arc;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Direct3D11::{
        ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
        D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, CS_HREDRAW, CS_VREDRAW,
        WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
    };

    // 1. parse_avc_variant_for_target_dim picks smallest AVC >= target_px (ignores HEVC & trickplay)
    let master_url = "https://mvod.itunes.apple.com/motion/master.m3u8";
    let m3u8 = r#"#EXTM3U
#EXT-X-VERSION:7
#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=60000,RESOLUTION=256x256,CODECS="avc1.64001f",URI="iframe_256.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=2600000,RESOLUTION=384x384,CODECS="hvc1.1.6.L90.90"
hevc_384.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=400000,RESOLUTION=240x240,CODECS="avc1.640015"
avc_240.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=650000,RESOLUTION=360x360,CODECS="avc1.64001e"
avc_360.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=950000,RESOLUTION=486x486,CODECS="avc1.64001f"
avc_486.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1800000,RESOLUTION=720x720,CODECS="avc1.64001f"
avc_720.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=3400000,RESOLUTION=1080x1080,CODECS="avc1.640028"
avc_1080.m3u8
"#;
    assert_eq!(
        parse_avc_variant_for_target_dim(master_url, m3u8, 256).as_deref(),
        Some("https://mvod.itunes.apple.com/motion/avc_360.m3u8")
    );
    assert_eq!(
        parse_avc_variant_for_target_dim(master_url, m3u8, 360).as_deref(),
        Some("https://mvod.itunes.apple.com/motion/avc_360.m3u8")
    );
    assert_eq!(
        parse_avc_variant_for_target_dim(master_url, m3u8, 384).as_deref(),
        Some("https://mvod.itunes.apple.com/motion/avc_486.m3u8")
    );
    assert_eq!(
        parse_avc_variant_for_target_dim(master_url, m3u8, 512).as_deref(),
        Some("https://mvod.itunes.apple.com/motion/avc_720.m3u8")
    );
    assert_eq!(
        parse_avc_variant_for_target_dim(master_url, m3u8, 2000).as_deref(),
        Some("https://mvod.itunes.apple.com/motion/avc_1080.m3u8")
    );
    assert_eq!(
        parse_avc_variant_for_target_dim(master_url, m3u8, 0),
        parse_best_avc_variant_from_master(m3u8, master_url)
    );

    // 2. Bucket & aspect-preserving downscale math + box/bilinear CPU resampler
    assert_eq!(bucket_target_dim(0), 384);
    assert_eq!(bucket_target_dim(180), 256);
    assert_eq!(bucket_target_dim(256), 256);
    assert_eq!(bucket_target_dim(280), 320);
    assert_eq!(bucket_target_dim(360), 384);
    assert_eq!(bucket_target_dim(480), 512);
    assert_eq!(compute_scaled_dimensions(486, 486, 256), (256, 256));
    assert_eq!(compute_scaled_dimensions(200, 200, 384), (200, 200));
    assert_eq!(compute_scaled_dimensions(1080, 1920, 384), (216, 384));

    // Box-area downscale (>=2x): 512x512 -> 256x256 solid color exactness
    let mut src_512 = vec![0u8; 512 * 512 * 4];
    for px in src_512.chunks_exact_mut(4) {
        px[0] = 200; // B
        px[1] = 120; // G
        px[2] = 40;  // R
        px[3] = 255;
    }
    let dst_256 = downscale_bgra_frame(&src_512, 512, 512, 256, 256);
    assert_eq!(dst_256.len(), 256 * 256 * 4);
    assert_eq!(&dst_256[0..4], &[200, 120, 40, 255]);
    assert_eq!(&dst_256[dst_256.len() - 4..], &[200, 120, 40, 255]);

    // Bilinear downscale (<2x): 486x486 -> 320x320 solid color exactness
    let mut src_486 = vec![0u8; 486 * 486 * 4];
    for px in src_486.chunks_exact_mut(4) {
        px[0] = 50;
        px[1] = 180;
        px[2] = 230;
        px[3] = 255;
    }
    let dst_320 = downscale_bgra_frame(&src_486, 486, 486, 320, 320);
    assert_eq!(dst_320.len(), 320 * 320 * 4);
    assert_eq!(&dst_320[0..4], &[50, 180, 230, 255]);

    // 3. Real D2DRenderer zero-copy DXVA GPU surface wrapping, CPU fallback byte tracking,
    //    opacity crossfade blending, and 28-entry LRU cap!
    unsafe extern "system" fn r3_wnd_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, w, l)
    }
    let hwnd = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let cls = w!("AMLightR3UnitHost");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(r3_wnd_proc),
            hInstance: hinst,
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            cls,
            PCWSTR(w!("AM Light R3 Unit").as_ptr()),
            WS_POPUP,
            0,
            0,
            640,
            640,
            None,
            None,
            Some(hinst),
            None,
        )
        .expect("CreateWindowExW R3")
    };

    let mut renderer = D2DRenderer::new(hwnd, 640, 640, 1.0).expect("D2DRenderer::new R3");
    let d3d_dev = renderer.d3d_device().expect("D3D11Device must be exposed");
    if renderer.has_d3d_video_support() {
        assert!(
            renderer.mf_dxgi_device_manager().is_some(),
            "Video-capable D3D11 device must create IMFDXGIDeviceManager"
        );
        assert_ne!(renderer.mf_dxgi_reset_token(), 0);
    }
    let mut ui = AppUi::new(0);
    ui.attach_dxgi_device_manager(renderer.mf_dxgi_device_manager(), renderer.d3d_device());
    ui.attach_dxgi_device_manager(None, None);
    drop(ui);

    // Create a real single-slice GPU ID3D11Texture2D filled with cyan BGRA (240, 210, 20, 255)
    let mut cyan_init = vec![0u8; 256 * 256 * 4];
    for px in cyan_init.chunks_exact_mut(4) {
        px[0] = 240; // B
        px[1] = 210; // G
        px[2] = 20;  // R
        px[3] = 255;
    }
    let gpu_tex: ID3D11Texture2D = unsafe {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 256,
            Height: 256,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let init_data = D3D11_SUBRESOURCE_DATA {
            pSysMem: cyan_init.as_ptr() as *const _,
            SysMemPitch: 256 * 4,
            SysMemSlicePitch: 0,
        };
        let mut out_opt: Option<ID3D11Texture2D> = None;
        d3d_dev
            .CreateTexture2D(&desc, Some(&init_data), Some(&mut out_opt))
            .expect("CreateTexture2D cyan");
        out_opt.expect("cyan texture")
    };

    renderer.reset_frame_stats();
    let dxva_snap = MotionFrameSnapshot {
        key: "u_r3_gpu_slot".to_string(),
        width: 256,
        height: 256,
        frame_seq: 1,
        bgra: Arc::new(Vec::new()), // intentionally empty for DXVA zero-copy!
        dxgi_texture: Some(gpu_tex.clone()),
        _dxgi_lease: None,
        target_dim: 256,
    };
    let card_rect = RectF::new(100.0, 100.0, 220.0, 220.0);
    renderer.begin_draw(Color::rgb(16, 16, 19));
    assert!(
        renderer.draw_motion_artwork_alpha(&dxva_snap, card_rect, 12.0, 1.0),
        "DXVA zero-copy GPU texture draw must succeed even when bgra is empty"
    );
    renderer.end_window_draw_and_present(0.0, true, 0);

    let st_dxva = renderer.frame_stats();
    assert_eq!(st_dxva.motion_dxva_frames, 1);
    assert_eq!(
        st_dxva.motion_copy_from_memory_bytes, 0,
        "DXVA zero-copy path must incur 0 CopyFromMemory bytes"
    );
    assert_eq!(st_dxva.motion_cpu_fallback_frames, 0);

    let (rw, rh, px_dxva) = renderer.readback_backbuffer_bgra().expect("readback dxva");
    assert_eq!((rw, rh), (640, 640));
    let ci = ((210 * rw + 210) * 4) as usize;
    assert!(
        px_dxva[ci].abs_diff(240) <= 3
            && px_dxva[ci + 1].abs_diff(210) <= 3
            && px_dxva[ci + 2].abs_diff(20) <= 3,
        "DXVA surface must render cyan pixels accurately, got {:?}",
        &px_dxva[ci..ci + 4]
    );

    // Same key seamlessly transitions to downscaled 256x256 CPU fallback + opacity 0.5 crossfade!
    let mut blue_cpu = vec![0u8; 256 * 256 * 4];
    for px in blue_cpu.chunks_exact_mut(4) {
        px[0] = 240; // B
        px[1] = 20;  // G
        px[2] = 20;  // R
        px[3] = 255;
    }
    let cpu_snap = MotionFrameSnapshot {
        key: "u_r3_gpu_slot".to_string(),
        width: 256,
        height: 256,
        frame_seq: 2,
        bgra: Arc::new(blue_cpu),
        dxgi_texture: None,
        _dxgi_lease: None,
        target_dim: 256,
    };
    renderer.begin_draw(Color::rgb(220, 20, 20)); // bright red static base
    assert!(renderer.draw_motion_artwork_alpha(&cpu_snap, card_rect, 12.0, 0.5));
    renderer.end_window_draw_and_present(0.0, true, 0);

    let st_cpu = renderer.frame_stats();
    assert_eq!(st_cpu.motion_cpu_fallback_frames, 1);
    assert_eq!(
        st_cpu.motion_copy_from_memory_bytes,
        (256 * 256 * 4) as u64,
        "Downscaled 256x256 CPU upload must be 262,144 bytes (3.6x less than 486x486)"
    );
    let (_, _, px_blend) = renderer.readback_backbuffer_bgra().expect("readback crossfade");
    // 50% red (B=20,G=20,R=220) + 50% blue (B=240,G=20,R=20) -> B~130, G~20, R~120
    assert!(
        px_blend[ci].abs_diff(130) <= 6
            && px_blend[ci + 1].abs_diff(20) <= 4
            && px_blend[ci + 2].abs_diff(120) <= 6,
        "50% motion crossfade must blend smoothly over static cover, got {:?}",
        &px_blend[ci..ci + 4]
    );

    // Verify 28-entry bounded LRU cap in D2DRenderer::motion_textures
    renderer.begin_draw(Color::rgb(16, 16, 19));
    for idx in 0..36 {
        let s = MotionFrameSnapshot {
            key: format!("u_lru_{idx}"),
            width: 256,
            height: 256,
            frame_seq: 1,
            bgra: Arc::new(Vec::new()),
            dxgi_texture: Some(gpu_tex.clone()),
            _dxgi_lease: None,
            target_dim: 256,
        };
        assert!(renderer.draw_motion_artwork(&s, card_rect, 8.0, 1.0));
    }
    renderer.end_window_draw_and_present(0.0, true, 0);
    assert_eq!(
        renderer.motion_texture_cache_len(),
        MOTION_TEXTURE_LRU_CAP,
        "motion_textures LRU must stay bounded at 28 entries"
    );

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn test_phase2_perf_network_audio_dsp_and_aux_storage() {
    use am_light_lib::am_agent::{
        BoundedLruMap, AGENT_LYRICS_CACHE_MAX_ENTRIES, HLS_MANIFEST_CACHE_MAX_ENTRIES,
        TRACK_META_CACHE_MAX_ENTRIES, TRACK_TRAITS_CACHE_MAX_ENTRIES,
    };
    use am_light_lib::am_api::{
        artwork_canonical_stem, artwork_canonical_stem_ref, fetch_artwork_bytes_if_current,
        ordered_motion_probe_storefronts, prune_art_cache_dir, write_artwork_cache_file_atomic,
        CachedDevToken, DevTokenSingleflight,
    };
    use am_light_lib::audio_viz::{
        compute_unbiased_autocorr_fft, sample_live_visualizer, set_active_viz_style_inspector,
        SharedSpectrumAnalyzer,
    };
    use am_light_lib::backends::{ResolvedAudioStream, WebAmStatus};
    use am_light_lib::dolby_binaural::{
        legacy_restore_marker_path_in_base, pop_restore_marker_in_base,
        restore_marker_path_in_base, save_restore_marker_in_base,
    };
    use am_light_lib::drm_fix::{prune_old_drm_backups, MAX_DRM_BACKUPS};
    use am_light_lib::listen_together::{
        compute_next_poll_interval_ms, AdaptivePollState, ListenTogetherStatus,
        POLL_INTERVAL_ACTIVE_MS, POLL_INTERVAL_IDLE_MAX_MS, POLL_INTERVAL_IDLE_STEP1_MS,
    };
    use am_light_lib::native_player::{
        find_cached_stream_file, inspect_audio_file_specs_from_header,
        is_download_cancelled_err, stable_stream_cache_key, stable_stream_cache_key_from_url,
        strip_ephemeral_url_query,
    };
    use am_light_lib::visualizers::VisualizerState;
    use am_light_lib::web_am_player::{build_edge_launch_args, status_eq};
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::Arc;

    // P1-2 & P1-5: am_api stem_ref, epoch cancel, atomic write + prune, DevTokenSingleflight, storefront ordering
    let sample_art = "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/11/22/33/600x600bb.jpg";
    assert_eq!(artwork_canonical_stem_ref(sample_art), artwork_canonical_stem(sample_art));
    assert_eq!(ordered_motion_probe_storefronts("cn"), vec!["cn", "us"]);
    assert_eq!(ordered_motion_probe_storefronts("us"), vec!["us"]);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio rt");
    rt.block_on(async {
        let epoch = AtomicU64::new(5);
        let res = fetch_artwork_bytes_if_current(
            "https://example.invalid/stale.jpg",
            false,
            Some((&epoch, 4)),
        )
        .await;
        assert_eq!(res.unwrap_err(), "CANCELLED");

        // DevTokenSingleflight: 5 concurrent cold-start callers trigger only 1 fetch
        let sf = Arc::new(DevTokenSingleflight::new());
        let fetch_calls = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..5 {
            let sf_c = Arc::clone(&sf);
            let fc = Arc::clone(&fetch_calls);
            tasks.push(tokio::spawn(async move {
                sf_c.get_or_fetch(1_000, move || {
                    let fc = Arc::clone(&fc);
                    async move {
                        fc.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                        Ok(CachedDevToken {
                            token: "singleflight_jwt".to_string(),
                            kid: Some("kid1".to_string()),
                            exp: Some(9_999_999),
                        })
                    }
                })
                .await
            }));
        }
        for t in tasks {
            let tok = t.await.unwrap().unwrap();
            assert_eq!(tok.token, "singleflight_jwt");
        }
        assert_eq!(fetch_calls.load(Ordering::SeqCst), 1, "DevTokenSingleflight must coalesce 5 concurrent callers into 1 fetch");
    });

    let art_tmp = std::env::temp_dir().join("am_light_p2_art_cache_test");
    let _ = std::fs::remove_dir_all(&art_tmp);
    let _ = std::fs::create_dir_all(&art_tmp);
    for i in 0..6 {
        let p = art_tmp.join(format!("{i:016x}.img"));
        write_artwork_cache_file_atomic(&p, &[i as u8; 512]).expect("atomic write");
        std::thread::sleep(std::time::Duration::from_millis(12));
    }
    let pruned = prune_art_cache_dir(&art_tmp, 4, 2, 100_000, 100_000);
    assert_eq!(pruned, 4, "art_cache prune must evict 6 -> 2 files");
    let _ = std::fs::remove_dir_all(&art_tmp);

    // P1-6: web_am_player Edge cache bounds + status_eq; listen_together adaptive backoff
    let edge_args = build_edge_launch_args(
        std::path::Path::new("C:\\Temp\\prof"),
        9222,
        "https://music.apple.com",
        false,
    );
    assert!(edge_args.iter().any(|a| a == "--disk-cache-size=104857600"));
    assert!(edge_args.iter().any(|a| a == "--media-cache-size=104857600"));
    let ws1 = WebAmStatus::default();
    let ws2 = WebAmStatus::default();
    assert!(!ws1.zero_render_background);
    assert!(status_eq(&ws1, &ws2));
    assert!(
        AppSettings::default().web_am_hide_window,
        "Apple Music Web must default to silent zero-render background mode"
    );
    let parsed_empty_settings: AppSettings = serde_json::from_str("{}").expect("empty json");
    assert!(parsed_empty_settings.web_am_hide_window);

    assert_eq!(POLL_INTERVAL_ACTIVE_MS, 750);
    assert_eq!(POLL_INTERVAL_IDLE_STEP1_MS, 2000);
    assert_eq!(POLL_INTERVAL_IDLE_MAX_MS, 3000);
    assert_eq!(compute_next_poll_interval_ms(true, false, false, 10), 750);
    assert_eq!(compute_next_poll_interval_ms(false, false, false, 1), 2000);
    assert_eq!(compute_next_poll_interval_ms(false, false, false, 4), 3000);
    let mut ap = AdaptivePollState::new();
    let mut lt_st = ListenTogetherStatus {
        remote_song_id: Some("1001".to_string()),
        remote_play_status: "PAUSE".to_string(),
        remote_client_seq: 1,
        ..Default::default()
    };
    assert_eq!(ap.next_delay_ms(false, Some(&lt_st)), 750); // initial state_changed
    assert_eq!(ap.next_delay_ms(false, Some(&lt_st)), 2000); // idle tick 1
    assert_eq!(ap.next_delay_ms(false, Some(&lt_st)), 2000); // idle tick 2
    assert_eq!(ap.next_delay_ms(false, Some(&lt_st)), 3000); // idle tick 3 -> max backoff
    lt_st.remote_song_id = Some("1002".to_string());
    assert_eq!(ap.next_delay_ms(false, Some(&lt_st)), 750); // instant snap back on track change

    // P2-1: am_agent::BoundedLruMap
    assert_eq!(TRACK_META_CACHE_MAX_ENTRIES, 4096);
    assert_eq!(TRACK_TRAITS_CACHE_MAX_ENTRIES, 4096);
    assert_eq!(HLS_MANIFEST_CACHE_MAX_ENTRIES, 2048);
    assert_eq!(AGENT_LYRICS_CACHE_MAX_ENTRIES, 32);
    let mut blru: BoundedLruMap<u32> = BoundedLruMap::new(3);
    blru.insert("k0".to_string(), 10);
    blru.insert("k1".to_string(), 20);
    blru.insert("k2".to_string(), 30);
    assert_eq!(blru.get_cloned_touch("k0"), Some(10));
    blru.insert("k3".to_string(), 40);
    assert_eq!(blru.len(), 3);
    assert!(blru.contains_key("k0"), "touched k0 must survive BoundedLruMap eviction");
    assert!(!blru.contains_key("k1"), "untouched oldest k1 must be evicted");

    // P0-7: native_player stable stream cache key, rotating token strip, multi-ext probe & 64-byte FLAC header
    let ne_u1 = "https://m801.music.126.net/20261128010203/0123456789abcdef0123456789abcdef/ymusic/obj/song123.flac?auth=aaa";
    let ne_u2 = "https://m701.music.126.net/20261128095959/fedcba9876543210fedcba9876543210/ymusic/obj/song123.flac?auth=bbb";
    assert_eq!(strip_ephemeral_url_query(ne_u1), strip_ephemeral_url_query(ne_u2));
    assert_eq!(
        stable_stream_cache_key_from_url(ne_u1, "FLAC", false),
        stable_stream_cache_key_from_url(ne_u2, "FLAC", false)
    );
    let skey = stable_stream_cache_key("netease", "ne:98765", "hires");
    assert_eq!(skey, stable_stream_cache_key("NetEase", "98765", "HIRES"));
    assert!(is_download_cancelled_err("cancelled: superseded"));
    assert!(!is_download_cancelled_err("HTTP 404"));

    let st_tmp = std::env::temp_dir().join("am_light_p2_stream_cache_test");
    let _ = std::fs::remove_dir_all(&st_tmp);
    let _ = std::fs::create_dir_all(&st_tmp);
    let cached_flac = st_tmp.join(format!("trk_{skey:016x}.flac"));
    std::fs::write(&cached_flac, vec![0x66u8; 16_384]).expect("write cached flac");
    assert_eq!(find_cached_stream_file(&st_tmp, skey), Some(cached_flac));
    let _ = std::fs::remove_dir_all(&st_tmp);

    // Synthetic 64-byte FLAC STREAMINFO header: 48,000 Hz, 2ch, 24-bit
    let mut flac_head = vec![0u8; 64];
    flac_head[0..4].copy_from_slice(b"fLaC");
    flac_head[4] = 0x80; // last metadata block, type 0 (STREAMINFO)
    flac_head[5..8].copy_from_slice(&[0, 0, 34]); // length 34
    // Bytes 18..22 pack: sample_rate (20 bits) | (channels-1) (3 bits) | (bps-1) (5 bits) | total_samples_hi (4 bits)
    let packed: u32 = (48_000u32 << 12) | (1u32 << 9) | (23u32 << 4);
    flac_head[18..22].copy_from_slice(&packed.to_be_bytes());
    let dummy_stream = ResolvedAudioStream {
        url: ne_u1.to_string(),
        referer: String::new(),
        cookie: None,
        file_ext: "flac".to_string(),
        quality_label: "FLAC".to_string(),
        nominal_bitrate_kbps: 1411,
        is_trial: false,
        ..Default::default()
    };
    let specs = inspect_audio_file_specs_from_header(40_000_000, &flac_head, &dummy_stream, 44_100, 2, 240.0);
    assert_eq!(specs.codec, "FLAC");
    assert_eq!(specs.sample_rate_hz, 48_000);
    assert_eq!(specs.bit_depth, Some(24));

    // P1-3: Exact O(M log M) unbiased autocorr parity vs naive O(M^2), SharedSpectrumAnalyzer, Inspector DSP gate & Visualizer draw-call caps
    let sig: Vec<f32> = (0..192)
        .map(|i| (2.0 * PI * (i as f32) / 16.0).sin() + 0.35 * (2.0 * PI * (i as f32) / 7.0).cos())
        .collect();
    let fast_ac = compute_unbiased_autocorr_fft(&sig, 20, 60);
    assert_eq!(fast_ac.len(), 62);
    for lag in 10..=60 {
        let mut dot = 0.0f32;
        let mut e1 = 0.0f32;
        let mut e2 = 0.0f32;
        for i in 0..(sig.len() - lag) {
            dot += sig[i] * sig[i + lag];
            e1 += sig[i] * sig[i];
            e2 += sig[i + lag] * sig[i + lag];
        }
        let naive = if e1 > 1e-6 && e2 > 1e-6 {
            (dot / (e1 * e2).sqrt()).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        assert!(
            (fast_ac[lag] - naive).abs() < 1e-4,
            "FFT autocorr mismatch at lag={lag}: fast={} naive={naive}",
            fast_ac[lag]
        );
    }

    let mut analyzer = SharedSpectrumAnalyzer::new();
    let sr = 48_000u32;
    let sine_2048: Vec<f32> = (0..2048)
        .map(|n| 0.85 * (2.0 * PI * 1000.0 * (n as f32) / (sr as f32)).sin())
        .collect();
    let (b32, b64, b120) = analyzer.compute_raw_bands(&sine_2048, sr);
    assert!(b32.iter().copied().fold(0.0f32, f32::max) > 0.5);
    assert!(b64.iter().copied().fold(0.0f32, f32::max) > 0.5);
    assert!(b120.iter().copied().fold(0.0f32, f32::max) > 0.5);
    let fast32 = analyzer.compute_raw_32_fast(&sine_2048[..512], sr);
    assert!(fast32.iter().copied().fold(0.0f32, f32::max) > 0.5);

    set_active_viz_style_inspector(false);
    let gated_snap = sample_live_visualizer(0.016);
    assert!(gated_snap.soundstage_lr.is_empty());
    assert!(gated_snap.soundstage_band_pts.iter().all(|v| v.is_empty()));
    set_active_viz_style_inspector(true);

    let viz = VisualizerState::default();
    assert_eq!(viz.matrix_pillar_count(), 1369);
    assert!(
        viz.matrix_render_active_count() <= 361,
        "stride-2 ChernobylRods render count must stay <= 361, got {}",
        viz.matrix_render_active_count()
    );
    assert!(viz.soundstage_stats().0 <= 420);

    // P1-6: Binaural marker migration & DRM backup pruning (keep latest 3)
    let bin_tmp = std::env::temp_dir().join("am_light_p2_binaural_marker_test");
    let _ = std::fs::remove_dir_all(&bin_tmp);
    let legacy_path = legacy_restore_marker_path_in_base(&bin_tmp);
    let primary_path = restore_marker_path_in_base(&bin_tmp);
    std::fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
    std::fs::write(&legacy_path, "legacy-dev-1").unwrap();
    // `pop_restore_marker_in_base` migrates legacy-only marker and removes it
    assert_eq!(pop_restore_marker_in_base(&bin_tmp).as_deref(), Some("legacy-dev-1"));
    assert!(!legacy_path.exists());
    // `save_restore_marker_in_base` writes under AMLight\ and removes legacy file
    std::fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
    std::fs::write(&legacy_path, "stale-legacy").unwrap();
    save_restore_marker_in_base(&bin_tmp, "new-dev-2");
    assert!(primary_path.exists());
    assert!(!legacy_path.exists());
    assert_eq!(pop_restore_marker_in_base(&bin_tmp).as_deref(), Some("new-dev-2"));
    let _ = std::fs::remove_dir_all(&bin_tmp);

    let drm_tmp = std::env::temp_dir().join("am_light_p2_drm_prune_test");
    let _ = std::fs::remove_dir_all(&drm_tmp);
    let _ = std::fs::create_dir_all(&drm_tmp);
    assert_eq!(MAX_DRM_BACKUPS, 3);
    for i in 1..=5 {
        std::fs::create_dir_all(drm_tmp.join(format!("amfix-backup-2026112{i}-000000"))).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    std::fs::create_dir_all(drm_tmp.join("unrelated-dir")).unwrap();
    let removed_drm = prune_old_drm_backups(&drm_tmp, MAX_DRM_BACKUPS);
    assert_eq!(removed_drm, 2);
    assert!(drm_tmp.join("unrelated-dir").exists());
    assert!(!drm_tmp.join("amfix-backup-20261121-000000").exists());
    assert!(drm_tmp.join("amfix-backup-20261125-000000").exists());
    let _ = std::fs::remove_dir_all(&drm_tmp);
}

fn build_valid_stereo_44100_16bit_flac(num_frames: u32) -> Vec<u8> {
    fn flac_crc8(data: &[u8]) -> u8 {
        let mut crc = 0u8;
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
        let mut crc = 0u16;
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

    let block_size = 4096u32;
    let total_samples = (num_frames as u64) * (block_size as u64);
    let mut out = Vec::new();
    out.extend_from_slice(b"fLaC");
    // STREAMINFO metadata block (last=1, type=0, len=34)
    out.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]);
    out.extend_from_slice(&(block_size as u16).to_be_bytes());
    out.extend_from_slice(&(block_size as u16).to_be_bytes());
    out.extend_from_slice(&[0u8; 6]);
    let packed: u64 = ((44100u64) << 44)
        | (1u64 << 41)
        | (15u64 << 36)
        | (total_samples & ((1u64 << 36) - 1));
    out.extend_from_slice(&packed.to_be_bytes());
    out.extend_from_slice(&[0u8; 16]);

    for frame_idx in 0..num_frames {
        let mut frame = Vec::new();
        frame.extend_from_slice(&[0xFF, 0xF8, 0xC9, 0x18, frame_idx as u8]);
        let crc8 = flac_crc8(&frame);
        frame.push(crc8);
        for ch in 0..2 {
            frame.push(0x02);
            for s in 0..block_size {
                let t = ((frame_idx * block_size + s) as f32) / 44100.0;
                let freq = if ch == 0 { 440.0 } else { 554.37 };
                let sample = ((2.0 * PI * freq * t).sin() * 14000.0) as i16;
                frame.extend_from_slice(&sample.to_be_bytes());
            }
        }
        let crc16 = flac_crc16(&frame);
        frame.extend_from_slice(&crc16.to_be_bytes());
        out.extend_from_slice(&frame);
    }
    out
}

#[test]
fn test_am_import_aes128_ncm_decrypt_flac_to_alac_and_tagging() {
    use am_light_lib::am_import::{
        aes128_decrypt_block, aes128_encrypt_block, build_ncm_payload_for_test,
        convert_flac_to_alac_file, decrypt_ncm_bytes, detect_audio_format, embed_m4a_tags,
        embed_mp3_tags, parse_flac_streaminfo, resolve_am_auto_add_dir,
        stage_file_into_am_auto_add, AudioTagMetadata, DetectedAudioFormat,
    };

    // 1. NIST FIPS-197 AES-128 Appendix B reference vector
    let key: [u8; 16] = [
        0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6,
        0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c,
    ];
    let pt: [u8; 16] = [
        0x32, 0x43, 0xf6, 0xa8, 0x88, 0x5a, 0x30, 0x8d,
        0x31, 0x31, 0x98, 0xa2, 0xe0, 0x37, 0x07, 0x34,
    ];
    let ct_expected: [u8; 16] = [
        0x39, 0x25, 0x84, 0x1d, 0x02, 0xdc, 0x09, 0xfb,
        0xdc, 0x11, 0x85, 0x97, 0x19, 0x6a, 0x0b, 0x32,
    ];
    let ct = aes128_encrypt_block(&pt, &key);
    assert_eq!(ct, ct_expected, "AES-128 encrypt must match FIPS-197 vector");
    assert_eq!(
        aes128_decrypt_block(&ct, &key),
        pt,
        "AES-128 decrypt must invert FIPS-197 vector"
    );

    // 2. Synthesize real valid 16-bit 44.1kHz stereo FLAC -> wrap into NCM -> decrypt back to FLAC!
    let flac_bytes = build_valid_stereo_44100_16bit_flac(4);
    let info = parse_flac_streaminfo(&flac_bytes).expect("valid FLAC STREAMINFO");
    assert_eq!(info.sample_rate, 44100);
    assert_eq!(info.channels, 2);
    assert_eq!(info.bits_per_sample, 16);

    let fake_png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
        0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
        0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
    ];
    let ncm_flac = build_ncm_payload_for_test(
        &flac_bytes,
        "flac",
        "晴天",
        "周杰伦",
        "叶惠美",
        Some(&fake_png),
    );
    assert_eq!(detect_audio_format(&ncm_flac, "ncm"), DetectedAudioFormat::Ncm);
    let dec = decrypt_ncm_bytes(&ncm_flac).expect("NCM -> FLAC decrypt must succeed");
    assert_eq!(dec.format, DetectedAudioFormat::Flac);
    assert_eq!(dec.audio_bytes, flac_bytes);
    assert_eq!(dec.title.as_deref(), Some("晴天"));
    assert_eq!(dec.artist.as_deref(), Some("周杰伦"));
    assert_eq!(dec.album.as_deref(), Some("叶惠美"));
    assert_eq!(dec.cover_bytes.as_deref(), Some(fake_png.as_slice()));

    let mp3_payload = [0xFFu8, 0xFB, 0x90, 0x64, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66].repeat(32);
    let ncm_mp3 = build_ncm_payload_for_test(&mp3_payload, "mp3", "七里香", "周杰伦", "七里香", None);
    let dec_mp3 = decrypt_ncm_bytes(&ncm_mp3).expect("NCM -> MP3 decrypt");
    assert_eq!(dec_mp3.format, DetectedAudioFormat::Mp3);
    assert_eq!(dec_mp3.audio_bytes, mp3_payload);

    // 3. Real Windows Media Foundation FLAC -> ALAC (.m4a) lossless conversion + iTunes MP4 tagging!
    let tmp_dir = std::env::temp_dir().join("am_light_test_flac_to_alac");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).expect("create test temp dir");
    let flac_path = tmp_dir.join("input.flac");
    let alac_path = tmp_dir.join("output_alac.m4a");
    std::fs::write(&flac_path, &dec.audio_bytes).expect("write test flac");

    convert_flac_to_alac_file(&flac_path, &alac_path)
        .expect("Windows Media Foundation FLAC -> ALAC (.m4a) conversion must succeed");
    let raw_m4a = std::fs::read(&alac_path).expect("read ALAC m4a");
    assert!(raw_m4a.len() > 256, "ALAC file too small: {}", raw_m4a.len());
    assert_eq!(&raw_m4a[4..8], b"ftyp", "ALAC output must be a valid MP4/M4A container");
    assert!(
        raw_m4a.windows(4).any(|w| w == b"alac"),
        "ALAC output must contain an `alac` sample entry atom"
    );

    let tag_meta = AudioTagMetadata {
        title: "晴天".to_string(),
        artist: "周杰伦".to_string(),
        album: "叶惠美".to_string(),
        cover_bytes: Some(fake_png.clone()),
    };
    embed_m4a_tags(&alac_path, &tag_meta).expect("embed_m4a_tags must succeed");
    let tagged_m4a = std::fs::read(&alac_path).expect("read tagged m4a");
    assert!(tagged_m4a.windows(4).any(|w| w == b"ilst"));
    assert!(tagged_m4a.windows(4).any(|w| w == b"covr"));
    assert!(tagged_m4a.windows("晴天".len()).any(|w| w == "晴天".as_bytes()));
    assert!(tagged_m4a.windows("周杰伦".len()).any(|w| w == "周杰伦".as_bytes()));

    #[cfg(target_os = "windows")]
    unsafe {
        use windows::core::HSTRING;
        use windows::Win32::Media::MediaFoundation::{
            MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio, MFShutdown,
            MFStartup, MFAudioFormat_PCM, MFSTARTUP_NOSOCKET, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
            MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_VERSION,
        };
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).expect("MFStartup verify");
        let decoded_frames = {
            let h = HSTRING::from(alac_path.as_os_str());
            let rdr = MFCreateSourceReaderFromURL(&h, None)
                .expect("MediaFoundation must reopen tagged ALAC .m4a cleanly");
            let mt = MFCreateMediaType().unwrap();
            mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).unwrap();
            mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).unwrap();
            rdr.SetCurrentMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, None, &mt)
                .expect("MSAlacDecoder must decode tagged ALAC .m4a to PCM");
            let mut frames = 0u32;
            loop {
                let mut flags = 0u32;
                let mut samp = None;
                rdr.ReadSample(
                    MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32,
                    0,
                    None,
                    Some(&mut flags),
                    None,
                    Some(&mut samp),
                )
                .expect("ReadSample on tagged ALAC .m4a");
                if samp.is_some() {
                    frames += 1;
                }
                if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                    break;
                }
            }
            frames
        };
        assert!(decoded_frames > 0, "tagged ALAC .m4a must decode >0 audio samples");
        let _ = MFShutdown();
        if com_ok {
            CoUninitialize();
        }
    }

    // 4. MP3 ID3v2.3 tag writer & atomic staging into `Automatically Add to Apple Music`
    let mp3_path = tmp_dir.join("song.mp3");
    std::fs::write(&mp3_path, &mp3_payload).expect("write test mp3");
    embed_mp3_tags(&mp3_path, &tag_meta).expect("embed_mp3_tags must succeed");
    let tagged_mp3 = std::fs::read(&mp3_path).expect("read tagged mp3");
    assert_eq!(&tagged_mp3[0..3], b"ID3");
    assert!(tagged_mp3.windows(4).any(|w| w == b"TIT2"));
    assert!(tagged_mp3.windows(4).any(|w| w == b"APIC"));
    assert!(tagged_mp3.ends_with(&mp3_payload));

    let fake_lib_root = tmp_dir.join("FakeAM").join("Apple Music Library.musiclibrary");
    let auto_add = resolve_am_auto_add_dir(Some(&fake_lib_root.to_string_lossy()));
    assert!(
        auto_add
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.contains("Automatically Add")),
        "unexpected auto-add dir: {}",
        auto_add.display()
    );
    let staged1 = stage_file_into_am_auto_add(
        &alac_path,
        "周杰伦/方文山",
        "晴天:Live?",
        "m4a",
        Some(&fake_lib_root.to_string_lossy()),
    )
    .expect("stage 1 must succeed");
    assert!(staged1.is_file());
    let staged2 = stage_file_into_am_auto_add(
        &alac_path,
        "周杰伦/方文山",
        "晴天:Live?",
        "m4a",
        Some(&fake_lib_root.to_string_lossy()),
    )
    .expect("stage 2 atomic deduplication must succeed");
    assert_eq!(staged1, staged2);
    assert!(staged2.is_file());

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
