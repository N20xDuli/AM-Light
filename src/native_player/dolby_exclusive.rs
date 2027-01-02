//! Output paths for Apple Music Web Dolby Atmos (`E-AC-3` / JOC):
//!
//! - Speaker mode: 3-tier fallback so capable devices always play:
//!   1. WASAPI Exclusive multichannel PCM (`7.1.4` -> `7.1` -> `5.1`),
//!   2. Windows Spatial Audio (`ISpatialAudioClient`) static bed (`7.1.4` -> `7.1` -> `5.1` -> stereo),
//!   3. WASAPI Shared-mode output at the endpoint mix format (direct multichannel or 7.1.4->stereo fold-down).
//! - HeadphoneSpatial mode (AirPods / Dolby Atmos for Headphones / Windows Sonic):
//!   `ISpatialAudioClient` static bed pass-through, automatically falling back to built-in
//!   OpenJOC KU100 HRIR binaural rendering when Windows Spatial Sound is disabled on the endpoint.
//! - Passthrough mode: raw E-AC-3 access units encapsulated in IEC 61937 bursts over a
//!   192 kHz / 16-bit / 2-channel `WAVEFORMATEXTENSIBLE_IEC61937` exclusive link.

use super::*;
use crate::ogg_decoder::{BufferedBuiltinReader, BuiltinAudioReader, OggReadChunk};
use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use windows::core::{HRESULT, PCWSTR};
use windows::Win32::Media::Audio::{
    AudioCategory_Media, AudioObjectType, AudioObjectType_BackLeft, AudioObjectType_BackRight,
    AudioObjectType_FrontCenter, AudioObjectType_FrontLeft, AudioObjectType_FrontRight,
    AudioObjectType_LowFrequency, AudioObjectType_SideLeft, AudioObjectType_SideRight,
    AudioObjectType_TopBackLeft, AudioObjectType_TopBackRight, AudioObjectType_TopFrontLeft,
    AudioObjectType_TopFrontRight, ISpatialAudioClient, ISpatialAudioObject,
    ISpatialAudioObjectRenderStream, SpatialAudioObjectRenderStreamActivationParams,
    AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_ENDPOINT_CREATE_FAILED,
    AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED, AUDCLNT_E_UNSUPPORTED_FORMAT,
    AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_NOPERSIST, IAudioRenderClient, WAVEFORMATEX, WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::BLOB;
use windows::Win32::System::Threading::CreateEventW;
use windows::Win32::System::Variant::VT_BLOB;

const HNS_PER_MS: i64 = 10_000;
const SPEAKER_MASK_7_1_4: u32 = 0x2D63F;
const SPEAKER_MASK_7_1: u32 = 0x63F;
const SPEAKER_MASK_5_1: u32 = 0x3F;
const SPEAKER_SAMPLE_RATE: u32 = 48_000;
const SPEAKER_CHANNELS: usize = 12;
const SPEAKER_BUFFER_MS: u32 = 64;
const PASSTHROUGH_RATE: u32 = 192_000;
const PASSTHROUGH_CHANNELS: usize = 2;
#[cfg(test)]
const PASSTHROUGH_BURST_BYTES: usize = 24_576;
const PASSTHROUGH_BUFFER_MS: u32 = 64; // two 32 ms bursts
const PCM_SUBTYPE: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const SUBTYPE_DD_PLUS: GUID = GUID::from_u128(0x0000000a_0cea_0010_8000_00aa00389b71);
const SUBTYPE_DD_PLUS_ATMOS: GUID = GUID::from_u128(0x0000010a_0cea_0010_8000_00aa00389b71);
const FLOAT_SUBTYPE: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const E_INVALIDARG_HR: HRESULT = HRESULT(0x8007_0057_u32 as i32);
const AUDCLNT_E_INVALID_DEVICE_PERIOD_HR: HRESULT = HRESULT(0x8889_0020_u32 as i32);
const MAX_ALIGNMENT_RETRIES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DolbyExclusiveKind {
    Speaker,
    Passthrough,
    HeadphoneSpatial,
}

#[derive(Clone, Copy, Debug)]
struct DeviceFormat {
    container_bytes: usize,
    valid_bits: u16,
    is_float: bool,
}

enum SpeakerTier {
    Exclusive,
    Shared,
}

struct DolbySink {
    device_id: String,
    client: IAudioClient,
    render: IAudioRenderClient,
    clock: Option<(IAudioClock, u64)>,
    /// Dedicated device callback event (never mixed with player wake events in exclusive mode).
    event: Option<EventHandleGuard>,
    /// Separate player wake event for pause/seek/stop when running in exclusive mode.
    wake: Option<EventHandleGuard>,
    buf_frames: u32,
    bytes_per_frame: usize,
    format: DeviceFormat,
    link_rate: u32,
    out_channels: usize,
    tier: SpeakerTier,
    _viz_lease: Option<audio_viz::SyntheticModeLease>,
    _exclusive_guard: Option<super::ExclusiveClientGuard>,
}

impl DolbySink {
    unsafe fn played_frames(&self) -> u64 {
        let Some((ref clk, freq)) = self.clock else {
            return 0;
        };
        let mut pos = 0u64;
        if clk.GetPosition(&mut pos, None).is_err() || freq == 0 {
            return 0;
        }
        // `IAudioClock::GetPosition` ticks at `freq` (usually frames/sec in exclusive mode,
        // bytes/sec in shared mode); normalize to frames at `link_rate`.
        let sec = pos as f64 / freq as f64;
        (sec * self.link_rate.max(1) as f64).round() as u64
    }

    unsafe fn played_sec(&self) -> f64 {
        let Some((ref clk, freq)) = self.clock else {
            return 0.0;
        };
        let mut pos = 0u64;
        if clk.GetPosition(&mut pos, None).is_err() || freq == 0 {
            return 0.0;
        }
        pos as f64 / freq as f64
    }

    /// Clears any stale pre-Start event signal before starting an event-driven exclusive stream.
    unsafe fn reset_device_event(&self) {
        if matches!(self.tier, SpeakerTier::Exclusive) {
            if let Some(ref ev) = self.event {
                let _ = ResetEvent(ev.handle);
            }
        }
    }

    /// Waits for the audio endpoint to request frames (or for a player wake-up) and returns how
    /// many frames can be written now.
    ///
    /// Event-driven exclusive streams take a whole `buf_frames` buffer per device event; HDMI and
    /// USB Audio Class 2 drivers frequently report `GetCurrentPadding() == buf_frames` at that
    /// moment, so computing `buf_frames - padding` would return `0` and stall playback.
    unsafe fn wait_for_room(&self, timeout_ms: u32) -> Result<u32, HRESULT> {
        if matches!(self.tier, SpeakerTier::Exclusive) {
            if let (Some(ref evt), Some(ref wake)) = (&self.event, &self.wake) {
                let woken =
                    WaitForMultipleObjects(&[evt.handle, wake.handle], false, timeout_ms);
                if woken == WAIT_OBJECT_0 {
                    return Ok(self.buf_frames);
                }
                return self
                    .client
                    .GetCurrentPadding()
                    .map(|_| 0)
                    .map_err(|e| e.code());
            }
            if let Some(ref wake) = self.wake {
                let _ = WaitForSingleObject(wake.handle, 8);
            } else {
                thread::sleep(Duration::from_millis(8));
            }
            let padding = self.client.GetCurrentPadding().map_err(|e| e.code())?;
            return Ok(self.buf_frames.saturating_sub(padding));
        }

        if let Some(ref ev) = self.event {
            let _ = WaitForSingleObject(ev.handle, timeout_ms);
        } else {
            thread::sleep(Duration::from_millis(8));
        }
        let padding = self.client.GetCurrentPadding().map_err(|e| e.code())?;
        Ok(self.buf_frames.saturating_sub(padding))
    }
}

/// Static bed mapping between canonical OpenJOC 7.1.4 channel indices and Windows `AudioObjectType`.
const SPATIAL_BED_7_1_4: [(usize, AudioObjectType); 12] = [
    (0, AudioObjectType_FrontLeft),
    (1, AudioObjectType_FrontRight),
    (2, AudioObjectType_FrontCenter),
    (3, AudioObjectType_LowFrequency),
    (4, AudioObjectType_BackLeft),
    (5, AudioObjectType_BackRight),
    (6, AudioObjectType_SideLeft),
    (7, AudioObjectType_SideRight),
    (8, AudioObjectType_TopFrontLeft),
    (9, AudioObjectType_TopFrontRight),
    (10, AudioObjectType_TopBackLeft),
    (11, AudioObjectType_TopBackRight),
];

struct SpatialAudioSink {
    device_id: String,
    stream: ISpatialAudioObjectRenderStream,
    /// Static bed channel descriptors to activate inside `BeginUpdatingAudioObjects`
    /// (Microsoft Spatial Audio returns `SPTLAUDCLNT_E_OUT_OF_ORDER` if activated before `Start()`).
    bed_channels: Vec<(usize, AudioObjectType)>,
    objects: Vec<(usize, ISpatialAudioObject)>,
    event: EventHandleGuard,
    wake: EventHandleGuard,
    bed_label: &'static str,
    frames_submitted: u64,
    _viz_lease: Option<audio_viz::SyntheticModeLease>,
}

/// Lightweight visualizer feed for multichannel / spatial Dolby playback (exclusive & spatial paths
/// cannot rely on loopback capture once the synthetic lease is held).
struct DolbyVizFeed {
    tx: Option<std::sync::mpsc::SyncSender<Vec<[f32; 2]>>>,
    lease: Option<audio_viz::SyntheticModeLease>,
}

impl DolbyVizFeed {
    fn new(sr: u32, bits: u16) -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<[f32; 2]>>(16);
        let spawned = thread::Builder::new()
            .name("am-dolby-viz".to_string())
            .spawn(move || {
                let mut reset = true;
                while let Ok(batch) = rx.recv() {
                    audio_viz::push_playback_audio_batch("Dolby Atmos", sr, bits, &batch, reset);
                    reset = false;
                }
            })
            .is_ok();
        Self {
            tx: spawned.then_some(tx),
            lease: None,
        }
    }

    fn set_active(&mut self, active: bool) {
        if self.tx.is_none() {
            return;
        }
        if active && self.lease.is_none() {
            self.lease = Some(audio_viz::acquire_synthetic_mode_lease());
        } else if !active {
            self.lease = None;
        }
    }

    fn push_12ch(&self, samples: &[f32]) {
        let (Some(tx), true) = (&self.tx, self.lease.is_some()) else {
            return;
        };
        if samples.is_empty() || !audio_viz::is_viz_subscribed() {
            return;
        }
        const Q: f32 = std::f32::consts::FRAC_1_SQRT_2;
        let batch: Vec<[f32; 2]> = samples
            .chunks_exact(SPEAKER_CHANNELS)
            .map(|f| {
                let c = Q * f[2];
                let lfe = 0.5 * f[3];
                let l = (f[0] + c + lfe + Q * (f[4] + f[6]) + 0.5 * (f[8] + f[10])).clamp(-1.0, 1.0);
                let r = (f[1] + c + lfe + Q * (f[5] + f[7]) + 0.5 * (f[9] + f[11])).clamp(-1.0, 1.0);
                [l, r]
            })
            .collect();
        let _ = tx.try_send(batch);
    }
}

fn hns(ms: u32) -> i64 {
    i64::from(ms) * HNS_PER_MS
}

/// Exact integer half-divisor rounding from frame count to 100-ns reference time.
fn aligned_period_hns(frames: u32, link_rate: u32) -> i64 {
    let rate = u64::from(link_rate.max(1));
    ((10_000_000u64 * u64::from(frames) + rate / 2) / rate) as i64
}

fn over(stop: &AtomicBool, gen: u64) -> bool {
    stop.load(Ordering::Acquire) || super::PLAY_SESSION_GEN.load(Ordering::Acquire) != gen
}

fn device_error(text: String) -> WorkerError {
    WorkerError::device(text)
}

fn acquire_exclusive_viz_lease() -> audio_viz::SyntheticModeLease {
    audio_viz::acquire_synthetic_mode_lease_synced(Duration::from_millis(250))
}

fn format_unsupported_text(kind: DolbyExclusiveKind, required: &str) -> String {
    let zh = match kind {
        DolbyExclusiveKind::Speaker | DolbyExclusiveKind::HeadphoneSpatial => {
            format!("扬声器模式输出失败：当前输出设备不支持 {required}。")
        }
        DolbyExclusiveKind::Passthrough => {
            format!("杜比直通输出失败：当前输出设备不支持 {required} 独占播放。请确认通过 HDMI/eARC/DisplayPort 连接支持 Dolby Digital Plus / Atmos 的解码器，并允许独占控制。")
        }
    };
    let other = match kind {
        DolbyExclusiveKind::Speaker | DolbyExclusiveKind::HeadphoneSpatial => [
            format!("揚聲器模式輸出失敗：目前輸出裝置不支援 {required}。"),
            format!("Speaker mode failed: this output device does not support {required}."),
            format!("スピーカーモード出力エラー：この出力デバイスは {required} に対応していません。"),
            format!("스피커 모드 출력 실패: 이 출력 장치는 {required}을(를) 지원하지 않습니다."),
        ],
        DolbyExclusiveKind::Passthrough => [
            format!("杜比直通輸出失敗：目前輸出裝置不支援 {required} 獨佔播放。請確認透過 HDMI/eARC/DisplayPort 連接支援 Dolby Digital Plus / Atmos 的解碼器，並允許獨佔控制。"),
            format!("Dolby passthrough failed: this output device does not support {required} in exclusive mode. Connect a Dolby Digital Plus / Atmos receiver over HDMI/eARC/DisplayPort and allow exclusive control."),
            format!("Dolby パススルー出力エラー：この出力デバイスは {required} の排他再生に対応していません。HDMI/eARC/DisplayPort で Dolby Digital Plus / Atmos 対応レシーバーを接続し、排他制御を許可してください。"),
            format!("Dolby 패스스루 출력 실패: 이 출력 장치는 {required} 단독 재생을 지원하지 않습니다. HDMI/eARC/DisplayPort로 Dolby Digital Plus / Atmos 리시버를 연결하고 단독 제어를 허용하십시오."),
        ],
    };
    super::bitperfect::l10n(
        &zh,
        [
            other[0].as_str(),
            other[1].as_str(),
            other[2].as_str(),
            other[3].as_str(),
        ],
    )
}

fn unsupported_text(kind: DolbyExclusiveKind) -> String {
    match kind {
        DolbyExclusiveKind::Speaker | DolbyExclusiveKind::HeadphoneSpatial => {
            format_unsupported_text(kind, "7.1.4 / 7.1 / 5.1 或共享立体声输出")
        }
        DolbyExclusiveKind::Passthrough => format_unsupported_text(
            kind,
            "Dolby Digital Plus IEC 61937 直通（192 kHz / 16-bit / 2 声道）",
        ),
    }
}

fn classify_open_error(hr: HRESULT, fallback: &str) -> String {
    if hr == AUDCLNT_E_DEVICE_IN_USE {
        super::bitperfect::msg_device_busy()
    } else if hr == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED {
        super::bitperfect::msg_exclusive_not_allowed()
    } else {
        super::bitperfect::describe_hresult(hr, fallback, [fallback, fallback, fallback, fallback])
    }
}

fn speaker_wave_format(channels: usize, fmt: DeviceFormat, mask_override: Option<u32>) -> WAVEFORMATEXTENSIBLE {
    let block_align = (channels * fmt.container_bytes) as u16;
    let mask = mask_override.unwrap_or(match channels {
        12 => SPEAKER_MASK_7_1_4,
        8 => SPEAKER_MASK_7_1,
        6 => SPEAKER_MASK_5_1,
        2 => 0x3,
        _ => 0,
    });
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: super::WAVE_FORMAT_EXTENSIBLE_TAG as u16,
            nChannels: channels as u16,
            nSamplesPerSec: SPEAKER_SAMPLE_RATE,
            nAvgBytesPerSec: SPEAKER_SAMPLE_RATE * u32::from(block_align),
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
            PCM_SUBTYPE
        },
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WfxIec61937 {
    format_ext: WAVEFORMATEXTENSIBLE,
    dw_encoded_samples_per_sec: u32,
    dw_encoded_channel_count: u32,
    dw_average_bytes_per_sec: u32,
}

fn passthrough_wave_format(
    atmos_guid: bool,
    encoded_channels: u32,
    channel_mask: u32,
    avg_bytes_per_sec: u32,
) -> WfxIec61937 {
    let block_align = (PASSTHROUGH_CHANNELS * 2) as u16;
    WfxIec61937 {
        format_ext: WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: super::WAVE_FORMAT_EXTENSIBLE_TAG as u16,
                nChannels: PASSTHROUGH_CHANNELS as u16,
                nSamplesPerSec: PASSTHROUGH_RATE,
                nAvgBytesPerSec: PASSTHROUGH_RATE * u32::from(block_align),
                nBlockAlign: block_align,
                wBitsPerSample: 16,
                cbSize: 34,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 16,
            },
            dwChannelMask: channel_mask,
            SubFormat: if atmos_guid {
                SUBTYPE_DD_PLUS_ATMOS
            } else {
                SUBTYPE_DD_PLUS
            },
        },
        dw_encoded_samples_per_sec: SPEAKER_SAMPLE_RATE,
        dw_encoded_channel_count: encoded_channels,
        dw_average_bytes_per_sec: avg_bytes_per_sec,
    }
}

fn is_format_rejection_hr(hr: HRESULT) -> bool {
    hr == AUDCLNT_E_UNSUPPORTED_FORMAT
        || hr == E_INVALIDARG_HR
        || hr == AUDCLNT_E_ENDPOINT_CREATE_FAILED
        || hr == AUDCLNT_E_INVALID_DEVICE_PERIOD_HR
}

fn candidate_periods_hns(default_period: i64, min_period: i64, preferred_ms: u32) -> Vec<i64> {
    let mut out = Vec::with_capacity(5);
    let mut push_unique = |v: i64| {
        if v > 0 && !out.contains(&v) {
            out.push(v);
        }
    };
    push_unique(default_period.max(min_period));
    push_unique(min_period);
    push_unique(hns(20));
    push_unique(hns(32));
    push_unique(hns(preferred_ms));
    out
}

/// Relaxed exclusive-client opener:
/// - Probes `IsFormatSupported` once; if the driver reports `S_OK`, tries all candidate periods
///   with alignment retries plus a timer-driven exclusive fallback.
/// - If `IsFormatSupported` reports unsupported, performs at most ONE quick `Initialize` attempt
///   at the default device period (covering quirky drivers without stalling behind hundreds of
///   redundant `Activate` + `Initialize` calls).
/// - Returns only the raw device event handle (never registers it as a player wake handle).
unsafe fn try_open_exclusive_client(
    dev: &IMMDevice,
    wfx: *const WAVEFORMATEX,
    link_rate: u32,
    preferred_buffer_ms: u32,
) -> Result<(IAudioClient, u32, Option<EventHandleGuard>), (bool, String)> {
    let probe_client: IAudioClient = dev.Activate(CLSCTX_ALL, None).map_err(|e| {
        (
            e.code() == AUDCLNT_E_DEVICE_IN_USE,
            classify_open_error(e.code(), "激活输出设备失败"),
        )
    })?;

    let supported = probe_client.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, wfx, None);
    if supported == AUDCLNT_E_DEVICE_IN_USE {
        return Err((true, super::bitperfect::msg_device_busy()));
    }
    if supported == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED {
        return Err((false, super::bitperfect::msg_exclusive_not_allowed()));
    }

    let mut default_period = 0i64;
    let mut min_period = 0i64;
    let _ = probe_client.GetDevicePeriod(Some(&mut default_period), Some(&mut min_period));
    drop(probe_client);

    let full_periods = candidate_periods_hns(default_period, min_period, preferred_buffer_ms);
    let driver_accepted = supported == HRESULT(0);
    let periods: &[i64] = if driver_accepted {
        &full_periods
    } else if !full_periods.is_empty() {
        &full_periods[..1]
    } else {
        &[]
    };
    let mut last_msg = String::new();

    // 1. Event-driven exclusive mode (with up to 3 exact-rounded alignment retries).
    for &base_period in periods {
        let mut period = base_period;
        for attempt in 0..=MAX_ALIGNMENT_RETRIES {
            let client: IAudioClient = match dev.Activate(CLSCTX_ALL, None) {
                Ok(c) => c,
                Err(e) => {
                    return Err((
                        e.code() == AUDCLNT_E_DEVICE_IN_USE,
                        classify_open_error(e.code(), "激活输出设备失败"),
                    ));
                }
            };
            match client.Initialize(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_NOPERSIST,
                period,
                period,
                wfx,
                None,
            ) {
                Ok(()) => {
                    if let Ok(handle) = CreateEventW(None, false, false, PCWSTR::null()) {
                        let ev = EventHandleGuard { handle };
                        if client.SetEventHandle(ev.handle).is_ok() {
                            if let Ok(buf) = client.GetBufferSize() {
                                if buf > 0 {
                                    return Ok((client, buf, Some(ev)));
                                }
                            }
                        }
                    }
                    break;
                }
                Err(e) if e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                    let frames = client.GetBufferSize().unwrap_or(0);
                    drop(client);
                    if frames == 0 || attempt >= MAX_ALIGNMENT_RETRIES {
                        break;
                    }
                    period = aligned_period_hns(frames, link_rate);
                }
                Err(e) if e.code() == AUDCLNT_E_DEVICE_IN_USE => {
                    return Err((true, super::bitperfect::msg_device_busy()));
                }
                Err(e) if e.code() == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => {
                    return Err((false, super::bitperfect::msg_exclusive_not_allowed()));
                }
                Err(e) => {
                    if !is_format_rejection_hr(e.code()) {
                        last_msg = classify_open_error(e.code(), "独占模式初始化失败");
                    }
                    break;
                }
            }
        }
    }

    if !driver_accepted {
        return Err((false, last_msg));
    }

    // 2. Timer-driven exclusive fallback (`hnsPeriodicity = 0`).
    for buf_ms in [preferred_buffer_ms, 40u32, 32u32] {
        let client: IAudioClient = match dev.Activate(CLSCTX_ALL, None) {
            Ok(c) => c,
            Err(e) => {
                return Err((
                    e.code() == AUDCLNT_E_DEVICE_IN_USE,
                    classify_open_error(e.code(), "激活输出设备失败"),
                ));
            }
        };
        match client.Initialize(
            AUDCLNT_SHAREMODE_EXCLUSIVE,
            AUDCLNT_STREAMFLAGS_NOPERSIST,
            hns(buf_ms),
            0,
            wfx,
            None,
        ) {
            Ok(()) => {
                if let Ok(buf) = client.GetBufferSize() {
                    if buf > 0 {
                        return Ok((client, buf, None));
                    }
                }
            }
            Err(e) if e.code() == AUDCLNT_E_DEVICE_IN_USE => {
                return Err((true, super::bitperfect::msg_device_busy()));
            }
            Err(e) if e.code() == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => {
                return Err((false, super::bitperfect::msg_exclusive_not_allowed()));
            }
            Err(e) => {
                if !is_format_rejection_hr(e.code()) {
                    last_msg = classify_open_error(e.code(), "独占模式初始化失败");
                }
            }
        }
    }

    Err((false, last_msg))
}

/// Opens a WASAPI shared-mode fallback sink for Speaker mode so audio always plays even when
/// exclusive multichannel is disallowed or unavailable on the endpoint.
unsafe fn open_shared_speaker_sink(
    dev: &IMMDevice,
    device_id: String,
    gen: u64,
) -> Result<DolbySink, String> {
    let client: IAudioClient = dev
        .Activate(CLSCTX_ALL, None)
        .map_err(|e| classify_open_error(e.code(), "激活共享输出设备失败"))?;
    let wfx_ptr = client
        .GetMixFormat()
        .map_err(|e| classify_open_error(e.code(), "读取共享混合格式失败"))?;
    struct WfxGuard(*mut WAVEFORMATEX);
    impl Drop for WfxGuard {
        fn drop(&mut self) {
            unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
        }
    }
    let _wfx_g = WfxGuard(wfx_ptr);
    let wfx = std::ptr::read_unaligned(wfx_ptr);
    let mix_sr = wfx.nSamplesPerSec.max(8000);
    let mix_ch = usize::from(wfx.nChannels.max(1));
    let is_float = if u32::from(wfx.wFormatTag) == u32::from(WAVE_FORMAT_IEEE_FLOAT_TAG) {
        true
    } else if u32::from(wfx.wFormatTag) == super::WAVE_FORMAT_EXTENSIBLE_TAG {
        let ext = std::ptr::read_unaligned(wfx_ptr as *const WAVEFORMATEXTENSIBLE);
        let sf = ext.SubFormat;
        sf == FLOAT_SUBTYPE
    } else {
        false
    };
    let container_bytes = usize::from((wfx.wBitsPerSample / 8).max(2));
    let fmt = DeviceFormat {
        container_bytes,
        valid_bits: wfx.wBitsPerSample,
        is_float,
    };

    let ev_opt = CreateEventW(None, false, false, PCWSTR::null())
        .ok()
        .map(|handle| EventHandleGuard { handle });
    let mut attached_ev = None;
    let init_client = if let Some(ev) = ev_opt {
        if client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                hns(100),
                0,
                wfx_ptr,
                None,
            )
            .is_ok()
            && client.SetEventHandle(ev.handle).is_ok()
        {
            let _ = super::register_player_wake_event_for_gen(gen, ev.handle.0 as usize);
            attached_ev = Some(ev);
            client
        } else {
            let c2: IAudioClient = dev
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| classify_open_error(e.code(), "激活共享输出设备失败"))?;
            c2.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, hns(100), 0, wfx_ptr, None)
                .map_err(|e| classify_open_error(e.code(), "初始化共享输出失败"))?;
            c2
        }
    } else {
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, hns(100), 0, wfx_ptr, None)
            .map_err(|e| classify_open_error(e.code(), "初始化共享输出失败"))?;
        client
    };

    let buf_frames = init_client
        .GetBufferSize()
        .map_err(|e| classify_open_error(e.code(), "读取共享缓冲区失败"))?;
    let render: IAudioRenderClient = init_client
        .GetService()
        .map_err(|e| classify_open_error(e.code(), "获取共享渲染接口失败"))?;
    let clock = init_client.GetService::<IAudioClock>().ok().and_then(|clk| {
        clk.GetFrequency()
            .ok()
            .filter(|&f| f > 0)
            .map(|freq| (clk, freq))
    });
    Ok(DolbySink {
        device_id,
        client: init_client,
        render,
        clock,
        event: attached_ev,
        wake: None,
        buf_frames,
        bytes_per_frame: mix_ch * container_bytes,
        format: fmt,
        link_rate: mix_sr,
        out_channels: mix_ch,
        tier: SpeakerTier::Shared,
        _viz_lease: None,
        _exclusive_guard: None,
    })
}

/// Decides whether an `ISpatialAudioClient` endpoint exposes a usable spatial static bed.
///
/// On Windows 11, even 2-channel stereo USB DACs with Windows Spatial Sound OFF report
/// `GetNativeStaticObjectTypeMask() == 0x000FFFFE` (all 7.1.4 bits set) with
/// `GetMaxDynamicObjectCount() == 0`. Therefore:
/// - `HeadphoneSpatial` (`require_spatial_engine == true`) MUST require `max_dynamic > 0`
///   regardless of static mask bits, so headphones without Windows Spatial Sound cleanly fall
///   back to built-in OpenJOC KU100 binaural rendering.
/// - `Speaker` Tier 2 (`require_spatial_engine == false`) uses Spatial Audio only when a spatial
///   sound engine is active (`max_dynamic > 0`) OR the endpoint's physical mix format actually has
///   multichannel speakers (`physical_mix_channels >= 6`); stereo endpoints with Spatial Sound OFF
///   proceed cleanly to Tier 3 (`open_shared_speaker_sink`).
fn select_spatial_bed(
    native_mask_bits: i32,
    max_dynamic: u32,
    physical_mix_channels: usize,
    require_spatial_engine: bool,
) -> Option<(i32, &'static str, Vec<(usize, AudioObjectType)>)> {
    if require_spatial_engine && max_dynamic == 0 {
        return None;
    }
    if !require_spatial_engine && max_dynamic == 0 && physical_mix_channels < 6 {
        return None;
    }

    let mask_7_1_4 = SPATIAL_BED_7_1_4
        .iter()
        .fold(0i32, |acc, &(_, ty)| acc | ty.0);
    let mask_7_1 = SPATIAL_BED_7_1_4[..8]
        .iter()
        .fold(0i32, |acc, &(_, ty)| acc | ty.0);
    let bed_5_1_back: [(usize, AudioObjectType); 6] = [
        SPATIAL_BED_7_1_4[0],
        SPATIAL_BED_7_1_4[1],
        SPATIAL_BED_7_1_4[2],
        SPATIAL_BED_7_1_4[3],
        SPATIAL_BED_7_1_4[4],
        SPATIAL_BED_7_1_4[5],
    ];
    let bed_5_1_side: [(usize, AudioObjectType); 6] = [
        SPATIAL_BED_7_1_4[0],
        SPATIAL_BED_7_1_4[1],
        SPATIAL_BED_7_1_4[2],
        SPATIAL_BED_7_1_4[3],
        (4, AudioObjectType_SideLeft),
        (5, AudioObjectType_SideRight),
    ];
    let mask_5_1_back = bed_5_1_back.iter().fold(0i32, |acc, &(_, ty)| acc | ty.0);
    let mask_5_1_side = bed_5_1_side.iter().fold(0i32, |acc, &(_, ty)| acc | ty.0);
    let mask_stereo = AudioObjectType_FrontLeft.0 | AudioObjectType_FrontRight.0;

    if (native_mask_bits & mask_7_1_4) == mask_7_1_4 {
        Some((mask_7_1_4, "7.1.4", SPATIAL_BED_7_1_4.to_vec()))
    } else if (native_mask_bits & mask_7_1) == mask_7_1 {
        Some((mask_7_1, "7.1", SPATIAL_BED_7_1_4[..8].to_vec()))
    } else if (native_mask_bits & mask_5_1_back) == mask_5_1_back {
        Some((mask_5_1_back, "5.1", bed_5_1_back.to_vec()))
    } else if (native_mask_bits & mask_5_1_side) == mask_5_1_side {
        Some((mask_5_1_side, "5.1", bed_5_1_side.to_vec()))
    } else if (native_mask_bits & mask_stereo) == mask_stereo && max_dynamic > 0 {
        Some((mask_stereo, "立体声", SPATIAL_BED_7_1_4[..2].to_vec()))
    } else {
        None
    }
}

/// Attempts to open a Windows Spatial Audio (`ISpatialAudioClient`) static bed stream on `dev`.
/// Works with Dolby Atmos for Headphones, Dolby Atmos for Home Theater, DTS Headphone:X,
/// Windows Sonic, and Bluetooth spatial endpoints (e.g. AirPods with Windows Spatial Sound on).
unsafe fn try_open_spatial_sink(
    dev: &IMMDevice,
    gen: u64,
    require_spatial_engine: bool,
) -> Result<SpatialAudioSink, String> {
    let device_id = super::read_immdevice_id(dev);
    let physical_mix_channels = dev
        .Activate::<IAudioClient>(CLSCTX_ALL, None)
        .ok()
        .and_then(|c| c.GetMixFormat().ok())
        .map(|ptr| {
            let ch = usize::from(std::ptr::read_unaligned(ptr).nChannels);
            CoTaskMemFree(Some(ptr as *const _));
            ch
        })
        .unwrap_or(2);
    let sa_client: ISpatialAudioClient = dev
        .Activate(CLSCTX_ALL, None)
        .map_err(|e| format!("ISpatialAudioClient 不可用: {e}"))?;

    let native_mask = sa_client
        .GetNativeStaticObjectTypeMask()
        .map_err(|e| format!("读取空间静态声道掩码失败: {e}"))?;
    let max_dynamic = sa_client.GetMaxDynamicObjectCount().unwrap_or(0);

    let Some((bed_mask_bits, bed_label, bed_channels)) = select_spatial_bed(
        native_mask.0,
        max_dynamic,
        physical_mix_channels,
        require_spatial_engine,
    ) else {
        return Err("当前输出设备未开启 Windows 空间音效或不支持多声道空间床".to_string());
    };
    let bed_mask = AudioObjectType(bed_mask_bits);

    let obj_fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT_TAG,
        nChannels: 1,
        nSamplesPerSec: SPEAKER_SAMPLE_RATE,
        nAvgBytesPerSec: SPEAKER_SAMPLE_RATE * 4,
        nBlockAlign: 4,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    sa_client
        .IsAudioObjectFormatSupported(&obj_fmt)
        .map_err(|e| format!("空间音频不支持 48 kHz 浮点对象格式: {e}"))?;

    let handle = CreateEventW(None, false, false, PCWSTR::null())
        .map_err(|e| format!("创建空间音频事件失败: {e}"))?;
    let event = EventHandleGuard { handle };
    let wake_handle = CreateEventW(None, false, false, PCWSTR::null())
        .map_err(|e| format!("创建空间音频唤醒事件失败: {e}"))?;
    let wake = EventHandleGuard { handle: wake_handle };
    let _ = super::register_player_wake_event_for_gen(gen, wake.handle.0 as usize);

    let mut params = SpatialAudioObjectRenderStreamActivationParams {
        ObjectFormat: &obj_fmt,
        StaticObjectTypeMask: bed_mask,
        MinDynamicObjectCount: 0,
        MaxDynamicObjectCount: 0,
        Category: AudioCategory_Media,
        EventHandle: event.handle,
        NotifyObject: core::mem::ManuallyDrop::new(None),
    };
    // SAFETY: `PROPVARIANT` implements `Drop` via `PropVariantClear`, which calls
    // `CoTaskMemFree(blob.pBlobData)` on `VT_BLOB`. Wrapping in `ManuallyDrop` ensures
    // `PropVariantClear` NEVER frees our stack-allocated `params` (which otherwise triggers
    // `0xC0000374` `STATUS_HEAP_CORRUPTION` in `ntdll.dll`).
    let pv = core::mem::ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: core::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: core::mem::size_of::<SpatialAudioObjectRenderStreamActivationParams>()
                            as u32,
                        pBlobData: (&mut params as *mut SpatialAudioObjectRenderStreamActivationParams)
                            as *mut u8,
                    },
                },
            }),
        },
    });
    let stream: ISpatialAudioObjectRenderStream = sa_client
        .ActivateSpatialAudioStream(&*pv)
        .map_err(|e| format!("激活空间音频流失败: {e}"))?;

    Ok(SpatialAudioSink {
        device_id,
        stream,
        bed_channels,
        objects: Vec::new(),
        event,
        wake,
        bed_label,
        frames_submitted: 0,
        _viz_lease: None,
    })
}

enum OpenedSpeakerSink {
    Direct(DolbySink),
    Spatial(SpatialAudioSink),
}

unsafe fn open_dolby_sink(
    enumerator: &IMMDeviceEnumerator,
    kind: DolbyExclusiveKind,
    gen: u64,
    stop: &AtomicBool,
) -> Result<OpenedSpeakerSink, WorkerError> {
    // Wait for Apple Music Official exclusive hook to release the DAC if switching backends.
    crate::am_exclusive::wait_until_released(Duration::from_millis(1200));

    let dev = super::pick_output_endpoint(enumerator, super::chosen_output_id().as_deref())
        .map_err(|e| device_error(format!("无法选择输出设备：{e}")))?;
    let device_id = super::read_immdevice_id(&dev);
    let viz_lease = acquire_exclusive_viz_lease();
    let started = Instant::now();
    let mut speaker_channels = SPEAKER_CHANNELS;
    let (client, buf_frames, ev_opt, format, link_rate) = loop {
        let mut busy = false;
        let mut last_open_error: Option<String> = None;
        let mut chosen: Option<(IAudioClient, u32, Option<EventHandleGuard>, DeviceFormat, u32)> =
            None;
        match kind {
            DolbyExclusiveKind::Speaker => {
                let formats = [
                    DeviceFormat {
                        container_bytes: 4,
                        valid_bits: 32,
                        is_float: true,
                    },
                    DeviceFormat {
                        container_bytes: 4,
                        valid_bits: 24,
                        is_float: false,
                    },
                    DeviceFormat {
                        container_bytes: 4,
                        valid_bits: 32,
                        is_float: false,
                    },
                    DeviceFormat {
                        container_bytes: 3,
                        valid_bits: 24,
                        is_float: false,
                    },
                    DeviceFormat {
                        container_bytes: 2,
                        valid_bits: 16,
                        is_float: false,
                    },
                ];
                'layout: for channels in [12usize, 8usize, 6usize] {
                    for fmt in formats {
                        let wfx = speaker_wave_format(channels, fmt, None);
                        let ptr = &wfx as *const WAVEFORMATEXTENSIBLE as *const WAVEFORMATEX;
                        match try_open_exclusive_client(
                            &dev,
                            ptr,
                            SPEAKER_SAMPLE_RATE,
                            SPEAKER_BUFFER_MS,
                        ) {
                            Ok((client, buf, ev)) => {
                                chosen = Some((client, buf, ev, fmt, SPEAKER_SAMPLE_RATE));
                                speaker_channels = channels;
                                break 'layout;
                            }
                            Err((is_busy, message)) => {
                                if is_busy {
                                    busy = true;
                                    break 'layout;
                                }
                                if !message.is_empty() {
                                    last_open_error = Some(message);
                                }
                            }
                        }
                    }
                }
            }
            DolbyExclusiveKind::Passthrough => {
                // Strictly use `WAVEFORMATEXTENSIBLE_IEC61937` (never fall back to raw PCM, which
                // causes HDMI receivers to play compressed E-AC-3 packets as full-scale noise).
                'pt: for avg_bps in [PASSTHROUGH_RATE * 4, 0u32] {
                    for atmos in [true, false] {
                        for encoded_channels in [8u32, 6u32] {
                            for mask in [0x3Fu32, 0x63Fu32, 0x03u32, 0x00u32] {
                                let wfx = passthrough_wave_format(
                                    atmos,
                                    encoded_channels,
                                    mask,
                                    avg_bps,
                                );
                                let ptr = &wfx as *const WfxIec61937 as *const WAVEFORMATEX;
                                match try_open_exclusive_client(
                                    &dev,
                                    ptr,
                                    PASSTHROUGH_RATE,
                                    PASSTHROUGH_BUFFER_MS,
                                ) {
                                    Ok((client, buf, ev)) => {
                                        let fmt = DeviceFormat {
                                            container_bytes: 2,
                                            valid_bits: 16,
                                            is_float: false,
                                        };
                                        chosen = Some((client, buf, ev, fmt, PASSTHROUGH_RATE));
                                        break 'pt;
                                    }
                                    Err((is_busy, message)) => {
                                        if is_busy {
                                            busy = true;
                                            break 'pt;
                                        }
                                        if !message.is_empty() {
                                            last_open_error = Some(message);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            DolbyExclusiveKind::HeadphoneSpatial => {
                return Err(device_error(
                    "内部错误：耳机空间直通应走 ISpatialAudioClient".to_string(),
                ));
            }
        }
        if let Some(result) = chosen {
            break result;
        }
        if busy {
            if started.elapsed() >= Duration::from_millis(2500) || over(stop, gen) {
                return Err(device_error(super::bitperfect::msg_device_busy()));
            }
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        if kind == DolbyExclusiveKind::Speaker {
            // Release exclusive lease before trying Windows Spatial Audio (Tier 2) or shared (Tier 3).
            drop(viz_lease);
            if let Ok(spatial) = try_open_spatial_sink(&dev, gen, false) {
                return Ok(OpenedSpeakerSink::Spatial(spatial));
            }
            return open_shared_speaker_sink(&dev, device_id, gen)
                .map(OpenedSpeakerSink::Direct)
                .map_err(device_error);
        }
        if let Some(message) = last_open_error {
            return Err(device_error(message));
        }
        return Err(device_error(unsupported_text(kind)));
    };

    let wake_handle = CreateEventW(None, false, false, PCWSTR::null())
        .map_err(|e| device_error(format!("创建音频唤醒事件失败：{e}")))?;
    let wake = EventHandleGuard { handle: wake_handle };
    let _ = super::register_player_wake_event_for_gen(gen, wake.handle.0 as usize);

    let render: IAudioRenderClient = client
        .GetService()
        .map_err(|e| device_error(classify_open_error(e.code(), "获取音频渲染接口失败")))?;
    let clock = client.GetService::<IAudioClock>().ok().and_then(|clk| {
        clk.GetFrequency()
            .ok()
            .filter(|&f| f > 0)
            .map(|freq| (clk, freq))
    });
    let out_channels = match kind {
        DolbyExclusiveKind::Speaker => speaker_channels,
        DolbyExclusiveKind::Passthrough | DolbyExclusiveKind::HeadphoneSpatial => {
            PASSTHROUGH_CHANNELS
        }
    };
    let bytes_per_frame = match kind {
        DolbyExclusiveKind::Speaker => out_channels * format.container_bytes,
        DolbyExclusiveKind::Passthrough | DolbyExclusiveKind::HeadphoneSpatial => 4,
    };
    Ok(OpenedSpeakerSink::Direct(DolbySink {
        device_id,
        client,
        render,
        clock,
        event: ev_opt,
        wake: Some(wake),
        buf_frames,
        bytes_per_frame,
        format,
        link_rate,
        out_channels,
        tier: SpeakerTier::Exclusive,
        _viz_lease: Some(viz_lease),
        _exclusive_guard: Some(super::ExclusiveClientGuard::acquire()),
    }))
}

fn write_one_pcm_sample(value: f32, fmt: DeviceFormat, out: &mut Vec<u8>) {
    let value = value.clamp(-1.0, 1.0);
    if fmt.is_float {
        out.extend_from_slice(&value.to_le_bytes());
    } else if fmt.container_bytes == 3 {
        let quantized = (value * 8_388_607.0).round() as i32;
        let bytes = quantized.to_le_bytes();
        out.extend_from_slice(&bytes[..3]);
    } else if fmt.container_bytes == 2 {
        let quantized = (value * 32_767.0).round() as i16;
        out.extend_from_slice(&quantized.to_le_bytes());
    } else {
        let quantized = (value * 2_147_483_647.0).round() as i32;
        let quantized = if fmt.valid_bits <= 24 {
            quantized & !0xFF
        } else {
            quantized
        };
        out.extend_from_slice(&quantized.to_le_bytes());
    }
}

/// Converts 12-channel reader frames (7.1.4 canonical order) into the device layout
/// (`12ch` 7.1.4, `8ch` 7.1 with height fold-down, `6ch` 5.1 with height+rear fold-down,
/// or `2ch` stereo ITU-R fold-down).
fn fill_speaker_bytes(
    samples: &[f32],
    out_channels: usize,
    fmt: DeviceFormat,
    gain: f32,
    out: &mut Vec<u8>,
) {
    out.clear();
    const Q: f32 = std::f32::consts::FRAC_1_SQRT_2;
    for frame in samples.chunks_exact(SPEAKER_CHANNELS) {
        if out_channels == SPEAKER_CHANNELS {
            for &sample in frame {
                write_one_pcm_sample(sample * gain, fmt, out);
            }
        } else if out_channels == 8 {
            // Windows 7.1 order: FL FR FC LFE Lb Rb Ls Rs. Fold height channels at -3 dB.
            let mapped = [
                frame[0] + Q * frame[8],
                frame[1] + Q * frame[9],
                frame[2],
                frame[3],
                frame[4] + Q * frame[10],
                frame[5] + Q * frame[11],
                frame[6],
                frame[7],
            ];
            for &sample in &mapped {
                write_one_pcm_sample(sample * gain, fmt, out);
            }
        } else if out_channels == 6 {
            // Windows 5.1 order: FL FR FC LFE BL BR. Fold side + height into front/rear.
            let mapped = [
                frame[0] + Q * frame[8],
                frame[1] + Q * frame[9],
                frame[2],
                frame[3],
                frame[4] + Q * frame[6] + Q * frame[10],
                frame[5] + Q * frame[7] + Q * frame[11],
            ];
            for &sample in &mapped {
                write_one_pcm_sample(sample * gain, fmt, out);
            }
        } else if out_channels == 2 {
            let c = Q * frame[2];
            let lfe = 0.5 * frame[3];
            let l = frame[0] + c + lfe + Q * (frame[4] + frame[6]) + 0.5 * (frame[8] + frame[10]);
            let r = frame[1] + c + lfe + Q * (frame[5] + frame[7]) + 0.5 * (frame[9] + frame[11]);
            write_one_pcm_sample(l * gain, fmt, out);
            write_one_pcm_sample(r * gain, fmt, out);
        } else {
            for channel in 0..out_channels.min(SPEAKER_CHANNELS) {
                write_one_pcm_sample(frame[channel] * gain, fmt, out);
            }
        }
    }
}

/// Parses the number of audio blocks (`1 | 2 | 3 | 6`) carried by an E-AC-3 syncframe
/// (ETSI TS 102 366 §E.1.2.2). Returns `6` for AC-3 or short synthetic frames.
fn eac3_au_blocks(au: &[u8]) -> u32 {
    if au.len() < 6 || au[0] != 0x0B || au[1] != 0x77 {
        return 6;
    }
    let bsid = au[5] >> 3;
    if bsid <= 10 {
        return 6;
    }
    let fscod = (au[4] >> 6) & 0x03;
    if fscod == 3 {
        return 6;
    }
    match (au[4] >> 4) & 0x03 {
        0 => 1,
        1 => 2,
        2 => 3,
        _ => 6,
    }
}

/// Encapsulates one E-AC-3 access unit into an IEC 61937-3 (data-type 21) burst and returns
/// `(burst_bytes, audio_samples_at_48khz)`.
fn build_iec61937_burst(au: &[u8]) -> Result<(Vec<u8>, u32), String> {
    let blocks = eac3_au_blocks(au);
    let audio_samples = blocks * 256;
    // E-AC-3 over 192 kHz IEC 61937 uses a 4x clock multiplier (4 bytes/frame -> 16 bytes/audio sample).
    let burst_bytes = (audio_samples as usize) * 16;
    if au.len() > burst_bytes - 8 {
        return Err(format!(
            "E-AC-3 访问单元过大，无法装入 IEC 61937 帧（{} 字节 > {}）",
            au.len(),
            burst_bytes - 8
        ));
    }
    let mut burst = vec![0u8; burst_bytes];
    burst[0..2].copy_from_slice(&0xF872u16.to_le_bytes());
    burst[2..4].copy_from_slice(&0x4E1Fu16.to_le_bytes());
    // IEC 61937 data-type 21 = E-AC-3.
    burst[4..6].copy_from_slice(&0x0015u16.to_le_bytes());
    // Per IEC 61937-3, Pd for E-AC-3 is the payload length in bytes.
    burst[6..8].copy_from_slice(&(au.len() as u16).to_le_bytes());
    let even_len = au.len() & !1;
    let mut i = 0usize;
    while i < even_len {
        burst[8 + i] = au[i + 1];
        burst[8 + i + 1] = au[i];
        i += 2;
    }
    if even_len < au.len() {
        // Odd trailing byte goes in the high byte of the final 16-bit LE word (`[0x00, last]`).
        burst[8 + even_len + 1] = au[au.len() - 1];
    }
    Ok((burst, audio_samples))
}

/// Assembles a single contiguous `want_frames * 4`-byte buffer for one WASAPI `GetBuffer` call,
/// spanning arbitrary IEC 61937 burst boundaries and padding with silence once EOF is reached.
/// Returns `(real_frames_copied, total_frames_written)`.
fn fill_passthrough_staging<F>(
    want_frames: u32,
    staging: &mut Vec<u8>,
    queued_burst: &mut Option<Vec<u8>>,
    burst_pos: &mut usize,
    total_real_frames: &mut u64,
    mut next_burst: F,
) -> Result<(u32, u32), String>
where
    F: FnMut() -> Result<Option<Vec<u8>>, String>,
{
    let want_bytes = want_frames as usize * 4;
    staging.clear();
    staging.reserve(want_bytes);
    let mut real_frames = 0u32;
    while real_frames < want_frames {
        if queued_burst.is_none() {
            *queued_burst = next_burst()?;
            *burst_pos = 0;
            if queued_burst.is_none() {
                break;
            }
        }
        let burst = queued_burst.as_ref().unwrap();
        let avail_frames = ((burst.len().saturating_sub(*burst_pos)) / 4) as u32;
        if avail_frames == 0 {
            *queued_burst = None;
            *burst_pos = 0;
            continue;
        }
        let take = avail_frames.min(want_frames - real_frames);
        let byte_len = take as usize * 4;
        staging.extend_from_slice(&burst[*burst_pos..*burst_pos + byte_len]);
        *burst_pos += byte_len;
        real_frames += take;
        *total_real_frames = total_real_frames.saturating_add(u64::from(take));
        if *burst_pos >= burst.len() {
            *queued_burst = None;
            *burst_pos = 0;
        }
    }
    if staging.len() < want_bytes {
        staging.resize(want_bytes, 0);
    }
    Ok((real_frames, want_frames))
}

unsafe fn write_sink_frames(sink: &DolbySink, frames: u32, bytes: &[u8]) -> Result<(), HRESULT> {
    if frames == 0 {
        return Ok(());
    }
    let ptr = sink.render.GetBuffer(frames).map_err(|e| e.code())?;
    if ptr.is_null() {
        return Err(HRESULT(0x8000_4005_u32 as i32));
    }
    let expected = frames as usize * sink.bytes_per_frame;
    if bytes.len() != expected {
        let _ = sink.render.ReleaseBuffer(frames, 0);
        return Err(HRESULT(0x8007_0057_u32 as i32));
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, expected);
    sink.render.ReleaseBuffer(frames, 0).map_err(|e| e.code())
}

fn read_player_transport(_gen: u64) -> (bool, Option<f64>) {
    if !super::PENDING_SEEK_ARMED.load(Ordering::Acquire) {
        return (super::NATIVE_PAUSED.load(Ordering::Acquire), None);
    }
    let Ok(mut g) = super::PLAYER.lock_timeout(super::PLAYER_LOCK_TIMEOUT, "dolby_exclusive::tick")
    else {
        return (super::NATIVE_PAUSED.load(Ordering::Acquire), None);
    };
    let sk = g.pending_seek_sec.take();
    super::PENDING_SEEK_ARMED.store(false, Ordering::Release);
    let paused = g.paused;
    drop(g);
    (paused, sk)
}

fn current_volume_gain() -> f32 {
    let vol = f64::from_bits(super::SAVED_VOLUME_BITS.load(Ordering::Acquire));
    if vol.is_finite() {
        vol.clamp(0.0, 1.0) as f32
    } else {
        1.0
    }
}

fn clamp_seek(sec: f64, dur: f64) -> f64 {
    if !sec.is_finite() {
        return 0.0;
    }
    let max = if dur > 0.5 { (dur - 0.05).max(0.0) } else { sec };
    sec.clamp(0.0, max.max(0.0))
}

/// Fills a 12-channel spatial-audio bed frame block from `reader`, de-interleaving directly into
/// each active `ISpatialAudioObject` buffer. Handles 7.1, 5.1, and stereo static-bed fold-down.
fn write_spatial_bed_frame(
    ch_idx: usize,
    bed_count: usize,
    frame: &[f32],
    gain: f32,
) -> f32 {
    const Q: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let raw = match (bed_count, ch_idx) {
        (12, i) if i < 12 => frame[i],
        (8, 0) => frame[0] + Q * frame[8],
        (8, 1) => frame[1] + Q * frame[9],
        (8, 4) => frame[4] + Q * frame[10],
        (8, 5) => frame[5] + Q * frame[11],
        (8, i) if i < 8 => frame[i],
        (6, 0) => frame[0] + Q * frame[8],
        (6, 1) => frame[1] + Q * frame[9],
        (6, 4) => frame[4] + Q * frame[6] + Q * frame[10],
        (6, 5) => frame[5] + Q * frame[7] + Q * frame[11],
        (6, i) if i < 6 => frame[i],
        (2, 0) => {
            frame[0] + Q * frame[2] + 0.5 * frame[3] + Q * (frame[4] + frame[6]) + 0.5 * (frame[8] + frame[10])
        }
        (2, 1) => {
            frame[1] + Q * frame[2] + 0.5 * frame[3] + Q * (frame[5] + frame[7]) + 0.5 * (frame[9] + frame[11])
        }
        _ => 0.0,
    };
    (raw * gain).clamp(-1.0, 1.0)
}

pub(super) fn render_dolby_exclusive_pass(
    source_url_or_path: &str,
    stream: &ResolvedAudioStream,
    cached_header: &(u64, Vec<u8>, usize),
    proxy_observed: Option<&Arc<Mutex<RangeProxyObserved>>>,
    initial_seek_sec: f64,
    gen: u64,
    stop: &AtomicBool,
) -> Result<PassEnd, WorkerError> {
    let kind = match crate::dolby_binaural::dolby_output_mode() {
        crate::dolby_binaural::DolbyOutputMode::Speaker => DolbyExclusiveKind::Speaker,
        crate::dolby_binaural::DolbyOutputMode::Passthrough => DolbyExclusiveKind::Passthrough,
        crate::dolby_binaural::DolbyOutputMode::HeadphoneSpatial => {
            DolbyExclusiveKind::HeadphoneSpatial
        }
        crate::dolby_binaural::DolbyOutputMode::Binaural => {
            return Err(String::from("内部错误：双耳模式不应进入独占输出").into());
        }
    };
    let _active_guard = super::DolbyExclusiveActiveGuard::acquire();
    let _prio = unsafe { super::AudioThreadPriorityGuard::boost() };
    let _mmcss = super::bitperfect::MmcssGuard::join_pro_audio();
    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    let _com = ComGuard(com_ok);

    let result = unsafe {
        match kind {
            DolbyExclusiveKind::Speaker => run_speaker(
                source_url_or_path,
                stream,
                cached_header,
                proxy_observed,
                initial_seek_sec,
                gen,
                stop,
            ),
            DolbyExclusiveKind::Passthrough => run_passthrough(
                source_url_or_path,
                stream,
                cached_header,
                proxy_observed,
                initial_seek_sec,
                gen,
                stop,
            ),
            DolbyExclusiveKind::HeadphoneSpatial => run_spatial_bed(
                source_url_or_path,
                stream,
                cached_header,
                proxy_observed,
                initial_seek_sec,
                gen,
                stop,
                true,
            ),
        }
    };
    match result {
        Ok(PassEnd::FallbackToBinaural(pos)) => Ok(PassEnd::FallbackToBinaural(pos)),
        Ok(done) => {
            super::clear_dolby_status(gen);
            Ok(done)
        }
        Err(error) => {
            super::set_dolby_status(gen, &error.text);
            Err(error)
        }
    }
}

/// Renders 12-channel decoded Atmos PCM into Windows Spatial Audio (`ISpatialAudioClient` static bed).
/// When `fallback_to_binaural` is true and the endpoint has no active Windows Spatial Sound, returns
/// `Ok(PassEnd::FallbackToBinaural(last_pos))` cleanly so AirPods/headphones still play spatial audio.
#[allow(clippy::too_many_arguments)]
unsafe fn run_spatial_bed(
    source_url_or_path: &str,
    stream: &ResolvedAudioStream,
    cached_header: &(u64, Vec<u8>, usize),
    proxy_observed: Option<&Arc<Mutex<RangeProxyObserved>>>,
    initial_seek_sec: f64,
    gen: u64,
    stop: &AtomicBool,
    fallback_to_binaural: bool,
) -> Result<PassEnd, WorkerError> {
    let mut reader = crate::dolby_binaural::DolbyBinauralReader::open_with_mode(
        source_url_or_path,
        crate::dolby_binaural::DolbyOutputMode::Speaker,
    )
    .map_err(WorkerError::from)?;
    if let Some(clip) = stream.clip {
        reader = reader.with_clip(clip).map_err(WorkerError::from)?;
    }
    let dur = {
        let mut d = reader.file_dur_sec;
        if d <= 0.5 {
            if let Ok(g) = super::PLAYER.lock_timeout(super::PLAYER_LOCK_TIMEOUT, "dolby_spatial::dur") {
                if g.duration_sec > 0.5 {
                    d = g.duration_sec;
                }
            }
        }
        d
    };
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        .map_err(|e| device_error(format!("无法初始化音频设备枚举：{e}")))?;
    let dev = super::pick_output_endpoint(&enumerator, super::chosen_output_id().as_deref())
        .map_err(|e| device_error(format!("无法选择输出设备：{e}")))?;

    let sink = match try_open_spatial_sink(&dev, gen, fallback_to_binaural) {
        Ok(s) => s,
        Err(err) => {
            if fallback_to_binaural {
                super::set_dolby_status(
                    gen,
                    &super::bitperfect::l10n(
                        "耳机空间直通未在系统开启，已自动切换至内置双耳渲染（AirPods / 耳机适用）",
                        [
                            "耳機空間直通未在系統開啟，已自動切換至內建雙耳渲染（AirPods / 耳機適用）",
                            "Windows Spatial Sound is off on this endpoint; switched to built-in binaural rendering",
                            "この出力デバイスで立体音響がオフのため、内蔵バイノーラルレンダリングに切り替えました",
                            "이 장치에서 공간 음향이 꺼져 있어 내장 바이노럴 렌더링으로 자동 전환했습니다",
                        ],
                    ),
                );
                return Ok(PassEnd::FallbackToBinaural(clamp_seek(initial_seek_sec, dur)));
            }
            return Err(device_error(err));
        }
    };
    reader.set_defer_visual_publish(true);
    let reader = BufferedBuiltinReader::spawn(Box::new(reader), 12_288, "am-dolby-spatial-decode")
        .map_err(WorkerError::from)?;

    run_spatial_bed_inner(
        reader,
        enumerator,
        sink,
        dur,
        source_url_or_path,
        stream,
        cached_header,
        proxy_observed,
        initial_seek_sec,
        gen,
        stop,
        fallback_to_binaural,
    )
}

#[allow(clippy::too_many_arguments)]
unsafe fn run_spatial_bed_inner(
    mut reader: BufferedBuiltinReader,
    enumerator: IMMDeviceEnumerator,
    initial_sink: SpatialAudioSink,
    dur: f64,
    source_url_or_path: &str,
    stream: &ResolvedAudioStream,
    cached_header: &(u64, Vec<u8>, usize),
    proxy_observed: Option<&Arc<Mutex<RangeProxyObserved>>>,
    initial_seek_sec: f64,
    gen: u64,
    stop: &AtomicBool,
    fallback_to_binaural: bool,
) -> Result<PassEnd, WorkerError> {
    let mut sink_opt: Option<SpatialAudioSink> = Some(initial_sink);

    super::publish_decoded_specs(
        gen,
        stream,
        cached_header,
        proxy_observed,
        (SPEAKER_SAMPLE_RATE, SPEAKER_CHANNELS as u16, Some(32)),
        dur,
        Some(&super::bitperfect::l10n(
            "Windows 空间音频直通",
            [
                "Windows 空間音訊直通",
                "Windows Spatial Audio",
                "Windows 立体音響パススルー",
                "Windows 공간 음향 패스스루",
            ],
        )),
    );
    let mut seek_base = if initial_seek_sec > 0.05 && initial_seek_sec.is_finite() {
        clamp_seek(initial_seek_sec, dur)
    } else {
        0.0
    };
    if seek_base > 0.0 {
        let _ = super::wait_growing_seek_ready(source_url_or_path, seek_base, stop, gen, true);
        reader.seek_to(seek_base).map_err(WorkerError::from)?;
    }

    let mut viz = DolbyVizFeed::new(SPEAKER_SAMPLE_RATE, 32);
    let mut running = false;
    let mut last_pos = seek_base;
    let mut eof = false;
    let mut pending: Vec<f32> = Vec::new();
    let mut pending_pos = 0usize;
    let mut announced_near_end = false;
    let mut last_sync = Instant::now();
    let mut last_dev_epoch = audio_viz::output_device_epoch();
    let mut last_dev_probe = Instant::now();
    let mut settle_seq: Option<u64> = None;
    let mut paused_clock_synced = false;
    let _ = super::sync_audible_clock_to_player_ex(gen, seek_base, false, true, true, false);

    loop {
        if over(stop, gen) {
            break;
        }
        let (paused, seek_req) = read_player_transport(gen);
        if let Some(target) = seek_req {
            let target = clamp_seek(target, dur);
            if let Some(ref mut s) = sink_opt {
                let _ = s.stream.Stop();
                let _ = s.stream.Reset();
                s.objects.clear();
            }
            running = false;
            eof = false;
            pending.clear();
            pending_pos = 0;
            last_pos = target;
            seek_base = target;
            announced_near_end = false;
            let _ = super::wait_growing_seek_ready(source_url_or_path, target, stop, gen, true);
            reader.seek_to(target).map_err(WorkerError::from)?;
            if let Some(ref mut s) = sink_opt {
                s.frames_submitted = 0;
            }
            let _ = super::sync_audible_clock_and_settle_seek(
                gen,
                target,
                paused,
                true,
                true,
                !paused,
                &mut settle_seq,
            );
        }
        if paused {
            if running || sink_opt.is_some() {
                if let Some(ref s) = sink_opt {
                    let _ = s.stream.Stop();
                }
                viz.set_active(false);
                running = false;
                let _ = super::sync_audible_clock_to_player(gen, last_pos, true, true, true);
                paused_clock_synced = true;
            } else if !paused_clock_synced {
                let _ = super::sync_audible_clock_to_player(gen, last_pos, true, true, true);
                paused_clock_synced = true;
            }
            thread::sleep(Duration::from_millis(12));
            continue;
        }
        paused_clock_synced = false;

        let epoch_now = audio_viz::output_device_epoch();
        if sink_opt.is_some()
            && (epoch_now != last_dev_epoch || last_dev_probe.elapsed() >= Duration::from_millis(650))
        {
            last_dev_epoch = epoch_now;
            last_dev_probe = Instant::now();
            if let Some(ref s) = sink_opt {
                if let Some(want) =
                    super::wanted_output_id(&enumerator, super::chosen_output_id().as_deref())
                {
                    if want != s.device_id {
                        let _ = s.stream.Stop();
                        viz.set_active(false);
                        sink_opt = None;
                        running = false;
                        if let Ok(nd) =
                            super::pick_output_endpoint(&enumerator, super::chosen_output_id().as_deref())
                        {
                            match try_open_spatial_sink(&nd, gen, fallback_to_binaural) {
                                Ok(ns) => {
                                    seek_base = last_pos;
                                    reader.seek_to(seek_base).map_err(WorkerError::from)?;
                                    pending.clear();
                                    pending_pos = 0;
                                    eof = false;
                                    sink_opt = Some(ns);
                                }
                                Err(_) if fallback_to_binaural => {
                                    return Ok(PassEnd::FallbackToBinaural(last_pos));
                                }
                                Err(e) => return Err(device_error(e)),
                            }
                        }
                        continue;
                    }
                }
            }
        }

        let Some(ref mut s) = sink_opt else {
            break;
        };
        if !running {
            let _ = ResetEvent(s.event.handle);
            s.stream
                .Start()
                .map_err(|e| device_error(format!("启动空间音频流失败: {e}")))?;
            super::set_dolby_status(
                gen,
                &format!("Windows 空间音频直通已启用 · 48 kHz / {} 声道床", s.bed_label),
            );
            super::note_output_playing(Some(&s.device_id));
            viz.set_active(true);
            running = true;
        }

        let woken = WaitForMultipleObjects(&[s.event.handle, s.wake.handle], false, 80);
        if over(stop, gen) {
            break;
        }
        if woken != WAIT_OBJECT_0 {
            continue;
        }
        let mut avail_dyn = 0u32;
        let mut frame_count = 0u32;
        if s.stream
            .BeginUpdatingAudioObjects(&mut avail_dyn, &mut frame_count)
            .is_err()
        {
            if fallback_to_binaural {
                return Ok(PassEnd::FallbackToBinaural(last_pos));
            }
            return Err(device_error(super::bitperfect::msg_device_lost()));
        }

        // Static bed objects MUST be activated inside `BeginUpdatingAudioObjects`..`EndUpdatingAudioObjects`
        // (calling `ActivateSpatialAudioObject` beforehand fails with `SPTLAUDCLNT_E_OUT_OF_ORDER`).
        if s.objects.is_empty() {
            let mut activated = Vec::with_capacity(s.bed_channels.len());
            let mut activate_err: Option<String> = None;
            for &(ch_idx, obj_type) in &s.bed_channels {
                match s.stream.ActivateSpatialAudioObject(obj_type) {
                    Ok(obj) => activated.push((ch_idx, obj)),
                    Err(e) => {
                        activate_err = Some(format!("激活空间声道对象失败 ({ch_idx}): {e}"));
                        break;
                    }
                }
            }
            if let Some(err) = activate_err {
                let _ = s.stream.EndUpdatingAudioObjects();
                let _ = s.stream.Stop();
                viz.set_active(false);
                if fallback_to_binaural {
                    super::set_dolby_status(
                        gen,
                        &super::bitperfect::l10n(
                            "Windows 空间音频通道激活失败，已自动切换至内置双耳渲染",
                            [
                                "Windows 空間音訊通道啟用失敗，已自動切換至內建雙耳渲染",
                                "Windows Spatial Audio activation failed; switched to built-in binaural rendering",
                                "Windows 立体音響オブジェクトの作成に失敗したため、内蔵バイノーラルに切り替えました",
                                "Windows 공간 음향 활성화에 실패하여 내장 바이노럴 렌더링으로 전환했습니다",
                            ],
                        ),
                    );
                    return Ok(PassEnd::FallbackToBinaural(last_pos));
                }
                return Err(device_error(err));
            }
            s.objects = activated;
        }

        let frames_needed = frame_count as usize;
        let mut chunk_12ch = vec![0.0f32; frames_needed * SPEAKER_CHANNELS];
        let mut filled = 0usize;
        while filled < frames_needed {
            if pending_pos >= pending.len() {
                pending.clear();
                pending_pos = 0;
                if eof {
                    break;
                }
                match reader.read_interleaved_f32(&mut pending) {
                    Ok(OggReadChunk::Data { frames, .. }) => {
                        if frames == 0 {
                            continue;
                        }
                    }
                    Ok(OggReadChunk::FormatChanged { .. }) => continue,
                    Ok(OggReadChunk::EndOfStream) => {
                        eof = true;
                        break;
                    }
                    Err(e) => {
                        let _ = s.stream.EndUpdatingAudioObjects();
                        return Err(WorkerError::from(e));
                    }
                }
            }
            let avail_frames = (pending.len() - pending_pos) / SPEAKER_CHANNELS;
            let take = avail_frames.min(frames_needed - filled);
            if take == 0 {
                break;
            }
            let src = &pending[pending_pos..pending_pos + take * SPEAKER_CHANNELS];
            let dst = &mut chunk_12ch[filled * SPEAKER_CHANNELS..(filled + take) * SPEAKER_CHANNELS];
            dst.copy_from_slice(src);
            pending_pos += take * SPEAKER_CHANNELS;
            filled += take;
        }
        viz.push_12ch(&chunk_12ch[..filled * SPEAKER_CHANNELS]);

        let gain = current_volume_gain();
        let bed_count = s.objects.len();
        for (ch_idx, obj) in &s.objects {
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len = 0u32;
            if obj.GetBuffer(&mut ptr, &mut len).is_ok() && !ptr.is_null() {
                let cap = (len as usize) / 4;
                let dst = std::slice::from_raw_parts_mut(ptr as *mut f32, cap.min(frames_needed));
                for f in 0..dst.len() {
                    if f < filled {
                        let frame = &chunk_12ch[f * SPEAKER_CHANNELS..(f + 1) * SPEAKER_CHANNELS];
                        dst[f] = write_spatial_bed_frame(*ch_idx, bed_count, frame, gain);
                    } else {
                        dst[f] = 0.0;
                    }
                }
            }
            if eof && filled < frames_needed {
                let _ = obj.SetEndOfStream(filled as u32);
            }
        }
        let _ = s.stream.EndUpdatingAudioObjects();

        s.frames_submitted = s.frames_submitted.saturating_add(filled as u64);
        last_pos = (seek_base + s.frames_submitted as f64 / SPEAKER_SAMPLE_RATE as f64)
            .min(if dur > 0.5 { dur } else { f64::MAX });
        super::handover::announce_when_near_end(gen, last_pos, dur, &mut announced_near_end);
        if last_sync.elapsed() >= Duration::from_millis(45) {
            let _ = super::sync_audible_clock_and_settle_seek(
                gen,
                last_pos,
                false,
                false,
                false,
                true,
                &mut settle_seq,
            );
            last_sync = Instant::now();
        }
        if eof && filled < frames_needed {
            let _ = s.stream.Stop();
            viz.set_active(false);
            super::dispatch_natural_eof(gen, stop);
            return Ok(PassEnd::Done);
        }
    }
    if let Some(ref s) = sink_opt {
        let _ = s.stream.Stop();
    }
    viz.set_active(false);
    Ok(PassEnd::Done)
}

unsafe fn run_speaker(
    source_url_or_path: &str,
    stream: &ResolvedAudioStream,
    cached_header: &(u64, Vec<u8>, usize),
    proxy_observed: Option<&Arc<Mutex<RangeProxyObserved>>>,
    initial_seek_sec: f64,
    gen: u64,
    stop: &AtomicBool,
) -> Result<PassEnd, WorkerError> {
    let mut reader = crate::dolby_binaural::DolbyBinauralReader::open_with_mode(
        source_url_or_path,
        crate::dolby_binaural::DolbyOutputMode::Speaker,
    )
    .map_err(WorkerError::from)?;
    if let Some(clip) = stream.clip {
        reader = reader.with_clip(clip).map_err(WorkerError::from)?;
    }
    let dur = {
        let mut d = reader.file_dur_sec;
        if d <= 0.5 {
            if let Ok(g) = super::PLAYER.lock_timeout(super::PLAYER_LOCK_TIMEOUT, "dolby_exclusive::dur") {
                if g.duration_sec > 0.5 {
                    d = g.duration_sec;
                }
            }
        }
        d
    };
    reader.set_defer_visual_publish(true);
    let mut reader =
        BufferedBuiltinReader::spawn(Box::new(reader), 12_288, "am-dolby-speaker-decode")
            .map_err(WorkerError::from)?;
    super::publish_decoded_specs(
        gen,
        stream,
        cached_header,
        proxy_observed,
        (SPEAKER_SAMPLE_RATE, SPEAKER_CHANNELS as u16, Some(32)),
        dur,
        Some(&super::bitperfect::l10n(
            "杜比多声道扬声器",
            [
                "杜比多聲道揚聲器",
                "Dolby multichannel speakers",
                "Dolby マルチチャンネルスピーカー",
                "Dolby 멀티채널 스피커",
            ],
        )),
    );
    let mut seek_base = if initial_seek_sec > 0.05 && initial_seek_sec.is_finite() {
        clamp_seek(initial_seek_sec, dur)
    } else {
        0.0
    };
    if seek_base > 0.0 {
        let _ = super::wait_growing_seek_ready(source_url_or_path, seek_base, stop, gen, true);
        if let Err(e) = reader.seek_to(seek_base) {
            return Err(WorkerError::from(e));
        }
    }
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        .map_err(|e| device_error(format!("无法初始化音频设备枚举：{e}")))?;
    let initial_paused = super::PLAYER
        .lock_timeout(super::PLAYER_LOCK_TIMEOUT, "dolby_exclusive::initial_paused")
        .map(|g| g.paused)
        .unwrap_or(false);
    let mut sink: Option<DolbySink> = None;
    let mut running = false;
    let mut last_pos = seek_base;
    let mut total_real_frames: u64 = 0;
    let mut eof = false;
    let mut pending: Vec<f32> = Vec::new();
    let mut pending_pos = 0usize;
    let mut staging: Vec<u8> = Vec::new();
    let mut resampled_queue: VecDeque<[f32; SPEAKER_CHANNELS]> = VecDeque::new();
    let mut resampler_phase: f64 = 0.0;
    let mut announced_near_end = false;
    let mut last_sync = Instant::now();
    let mut last_dev_epoch = audio_viz::output_device_epoch();
    let mut last_dev_probe = Instant::now();
    let mut last_feed = Instant::now();
    let mut awaiting_onset = true;
    let mut settle_seq: Option<u64> = None;
    let mut paused_clock_synced = false;
    let mut viz = DolbyVizFeed::new(SPEAKER_SAMPLE_RATE, 32);
    let _ = super::sync_audible_clock_to_player_ex(gen, seek_base, initial_paused, true, true, false);

    loop {
        if over(stop, gen) {
            break;
        }
        let (paused, seek_req) = read_player_transport(gen);
        if let Some(target) = seek_req {
            let target = clamp_seek(target, dur);
            if let Some(ref s) = sink {
                let _ = s.client.Stop();
                let _ = s.client.Reset();
            }
            running = false;
            eof = false;
            pending.clear();
            pending_pos = 0;
            resampled_queue.clear();
            resampler_phase = 0.0;
            total_real_frames = 0;
            last_pos = target;
            seek_base = target;
            announced_near_end = false;
            let _ = super::wait_growing_seek_ready(source_url_or_path, target, stop, gen, true);
            if let Err(e) = reader.seek_to(target) {
                return Err(WorkerError::from(e));
            }
            if let Some(ref s) = sink {
                let _ = s.client.Reset();
            }
            let _ = super::sync_audible_clock_and_settle_seek(
                gen,
                target,
                paused,
                true,
                true,
                !paused,
                &mut settle_seq,
            );
        }
        if paused {
            if running || sink.is_some() {
                if let Some(ref s) = sink {
                    let pos = s.played_sec();
                    last_pos = (seek_base + pos).min(if dur > 0.5 { dur } else { f64::MAX });
                    let _ = s.client.Stop();
                }
                viz.set_active(false);
                sink = None;
                running = false;
                awaiting_onset = true;
                let _ = super::sync_audible_clock_to_player(gen, last_pos, true, true, true);
                paused_clock_synced = true;
            } else if !paused_clock_synced {
                let _ = super::sync_audible_clock_to_player(gen, last_pos, true, true, true);
                paused_clock_synced = true;
            }
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        paused_clock_synced = false;

        if sink.is_none() {
            if let Err(e) = reader.seek_to(last_pos.max(0.0)) {
                return Err(WorkerError::from(e));
            }
            seek_base = last_pos.max(0.0);
            eof = false;
            pending.clear();
            pending_pos = 0;
            resampled_queue.clear();
            resampler_phase = 0.0;
            total_real_frames = 0;
            running = false;
            awaiting_onset = true;
            let opened = match open_dolby_sink(&enumerator, DolbyExclusiveKind::Speaker, gen, stop) {
                Ok(OpenedSpeakerSink::Direct(s)) => s,
                Ok(OpenedSpeakerSink::Spatial(spatial)) => {
                    return run_spatial_bed_inner(
                        reader,
                        enumerator,
                        spatial,
                        dur,
                        source_url_or_path,
                        stream,
                        cached_header,
                        proxy_observed,
                        last_pos,
                        gen,
                        stop,
                        false,
                    );
                }
                Err(_) if over(stop, gen) => return Ok(PassEnd::Done),
                Err(error) => return Err(error),
            };
            let tier_lbl = match opened.tier {
                SpeakerTier::Exclusive => "独占",
                SpeakerTier::Shared => "共享",
            };
            let layout_lbl = match opened.out_channels {
                12 => "7.1.4",
                8 => "7.1，顶部声道已折叠",
                6 => "5.1，侧/顶部声道已折叠",
                2 => "立体声下混",
                _ => "多声道",
            };
            let desc = format!(
                "杜比扬声器{tier_lbl}输出 · {} / {}-bit / {} ch（{layout_lbl}）",
                super::bitperfect::format_rate(opened.link_rate),
                opened.format.container_bytes * 8,
                opened.out_channels,
            );
            super::set_dolby_status(gen, &desc);
            sink = Some(opened);
            last_dev_epoch = audio_viz::output_device_epoch();
            last_dev_probe = Instant::now();
        }

        let epoch_now = audio_viz::output_device_epoch();
        if epoch_now != last_dev_epoch || last_dev_probe.elapsed() >= Duration::from_millis(650) {
            last_dev_epoch = epoch_now;
            last_dev_probe = Instant::now();
            if let Some(ref s) = sink {
                if let Some(want) =
                    super::wanted_output_id(&enumerator, super::chosen_output_id().as_deref())
                {
                    if want != s.device_id {
                        last_pos = if running {
                            (seek_base + s.played_sec()).min(if dur > 0.5 { dur } else { f64::MAX })
                        } else {
                            seek_base
                        };
                        let _ = s.client.Stop();
                        viz.set_active(false);
                        sink = None;
                        running = false;
                        continue;
                    }
                }
            }
        }

        let s = sink.as_ref().unwrap();
        let gain = current_volume_gain();
        let out_rate = s.link_rate;

        let pull_frames = |want: usize,
                           reader: &mut BufferedBuiltinReader,
                           pending: &mut Vec<f32>,
                           pending_pos: &mut usize,
                           rq: &mut VecDeque<[f32; SPEAKER_CHANNELS]>,
                           phase: &mut f64,
                           eof: &mut bool,
                           viz: &DolbyVizFeed|
         -> Result<Vec<f32>, String> {
            let mut out = Vec::with_capacity(want * SPEAKER_CHANNELS);
            if out_rate == SPEAKER_SAMPLE_RATE {
                let mut got = 0usize;
                while got < want {
                    if *pending_pos >= pending.len() {
                        pending.clear();
                        *pending_pos = 0;
                        if *eof {
                            break;
                        }
                        match reader.read_interleaved_f32(pending)? {
                            OggReadChunk::Data { frames, .. } => {
                                if frames == 0 {
                                    continue;
                                }
                            }
                            OggReadChunk::FormatChanged { .. } => continue,
                            OggReadChunk::EndOfStream => {
                                *eof = true;
                                break;
                            }
                        }
                    }
                    let avail = (pending.len() - *pending_pos) / SPEAKER_CHANNELS;
                    let take = avail.min(want - got);
                    if take == 0 {
                        break;
                    }
                    let slice = &pending[*pending_pos..*pending_pos + take * SPEAKER_CHANNELS];
                    out.extend_from_slice(slice);
                    *pending_pos += take * SPEAKER_CHANNELS;
                    got += take;
                }
            } else {
                // Lightweight linear multichannel resampler for shared-mode endpoints whose mix rate != 48 kHz.
                let step = SPEAKER_SAMPLE_RATE as f64 / out_rate.max(1) as f64;
                for _ in 0..want {
                    while rq.len() < 2 && !*eof {
                        pending.clear();
                        *pending_pos = 0;
                        match reader.read_interleaved_f32(pending)? {
                            OggReadChunk::Data { frames, .. } => {
                                for f in 0..frames {
                                    let mut arr = [0.0f32; SPEAKER_CHANNELS];
                                    arr.copy_from_slice(
                                        &pending[f * SPEAKER_CHANNELS..(f + 1) * SPEAKER_CHANNELS],
                                    );
                                    rq.push_back(arr);
                                }
                            }
                            OggReadChunk::FormatChanged { .. } => continue,
                            OggReadChunk::EndOfStream => {
                                *eof = true;
                                break;
                            }
                        }
                    }
                    if rq.is_empty() {
                        break;
                    }
                    let a = rq[0];
                    let b = if rq.len() > 1 { rq[1] } else { a };
                    let frac = (*phase).clamp(0.0, 1.0) as f32;
                    for ch in 0..SPEAKER_CHANNELS {
                        out.push(a[ch] + (b[ch] - a[ch]) * frac);
                    }
                    *phase += step;
                    while *phase >= 1.0 && !rq.is_empty() {
                        *phase -= 1.0;
                        rq.pop_front();
                    }
                }
            }
            if matches!(s.tier, SpeakerTier::Exclusive) {
                viz.push_12ch(&out);
            }
            Ok(out)
        };

        if !running {
            let padding = match s.client.GetCurrentPadding() {
                Ok(p) => p,
                Err(e) => {
                    return Err(device_error(classify_open_error(
                        e.code(),
                        "读取设备缓冲区状态失败",
                    )));
                }
            };
            let free = s.buf_frames.saturating_sub(padding);
            let data = pull_frames(
                free as usize,
                &mut reader,
                &mut pending,
                &mut pending_pos,
                &mut resampled_queue,
                &mut resampler_phase,
                &mut eof,
                &viz,
            )
            .map_err(WorkerError::from)?;
            let real_frames = (data.len() / SPEAKER_CHANNELS) as u32;
            total_real_frames += u64::from(real_frames);
            let mut full = data;
            if real_frames < free {
                full.resize(free as usize * SPEAKER_CHANNELS, 0.0);
            }
            if eof && total_real_frames == 0 {
                break;
            }
            fill_speaker_bytes(&full, s.out_channels, s.format, gain, &mut staging);
            if let Err(hr) = write_sink_frames(s, free, &staging) {
                return Err(device_error(classify_open_error(hr, "写入音频数据失败")));
            }
            s.reset_device_event();
            if let Err(e) = s.client.Start() {
                return Err(device_error(classify_open_error(
                    e.code(),
                    "启动音频输出失败",
                )));
            }
            if matches!(s.tier, SpeakerTier::Exclusive) {
                viz.set_active(true);
            }
            super::note_output_playing(Some(&s.device_id));
            let _ =
                super::sync_audible_clock_to_player_ex(gen, seek_base, false, true, true, false);
            running = true;
            awaiting_onset = true;
            last_feed = Instant::now();
            continue;
        }

        let free = match s.wait_for_room(120) {
            Ok(frames) => frames,
            Err(hr) => {
                return Err(device_error(classify_open_error(
                    hr,
                    "读取设备缓冲区状态失败",
                )));
            }
        };
        if over(stop, gen) {
            break;
        }
        if free == 0 {
            if last_feed.elapsed() > Duration::from_secs(3)
                && !super::PENDING_SEEK_ARMED.load(Ordering::Acquire)
            {
                return Err(device_error(super::bitperfect::msg_device_lost()));
            }
        } else {
            last_feed = Instant::now();
            let data = pull_frames(
                free as usize,
                &mut reader,
                &mut pending,
                &mut pending_pos,
                &mut resampled_queue,
                &mut resampler_phase,
                &mut eof,
                &viz,
            )
            .map_err(WorkerError::from)?;
            let real_frames = (data.len() / SPEAKER_CHANNELS) as u32;
            total_real_frames += u64::from(real_frames);
            if real_frames > 0 || eof {
                let mut full = data;
                if real_frames < free {
                    full.resize(free as usize * SPEAKER_CHANNELS, 0.0);
                }
                fill_speaker_bytes(&full, s.out_channels, s.format, gain, &mut staging);
                if let Err(hr) = write_sink_frames(s, free, &staging) {
                    return Err(device_error(classify_open_error(hr, "写入音频数据失败")));
                }
            }
        }
        let played = s.played_sec();
        last_pos = if dur > 0.5 {
            (seek_base + played).min(dur)
        } else {
            seek_base + played
        };
        super::handover::announce_when_near_end(gen, last_pos, dur, &mut announced_near_end);
        if awaiting_onset {
            if played > 0.001 {
                let _ = super::sync_audible_clock_and_settle_seek(
                    gen,
                    last_pos,
                    false,
                    true,
                    true,
                    true,
                    &mut settle_seq,
                );
                awaiting_onset = false;
                last_sync = Instant::now();
            }
        } else if last_sync.elapsed() >= Duration::from_millis(45) {
            let _ = super::sync_audible_clock_and_settle_seek(
                gen,
                last_pos,
                false,
                false,
                false,
                true,
                &mut settle_seq,
            );
            last_sync = Instant::now();
        }
        if eof && s.played_frames() >= total_real_frames {
            let _ = s.client.Stop();
            viz.set_active(false);
            super::dispatch_natural_eof(gen, stop);
            return Ok(PassEnd::Done);
        }
    }
    if let Some(ref s) = sink {
        let _ = s.client.Stop();
    }
    viz.set_active(false);
    Ok(PassEnd::Done)
}

unsafe fn run_passthrough(
    source_url_or_path: &str,
    stream: &ResolvedAudioStream,
    cached_header: &(u64, Vec<u8>, usize),
    proxy_observed: Option<&Arc<Mutex<RangeProxyObserved>>>,
    initial_seek_sec: f64,
    gen: u64,
    stop: &AtomicBool,
) -> Result<PassEnd, WorkerError> {
    let mut reader = crate::dolby_binaural::DolbyPassthroughReader::open(source_url_or_path)
        .map_err(WorkerError::from)?;
    let clip_start = stream.clip.map_or(0.0, |c| c.start_sec);
    let clip_duration = stream.clip.map(|c| c.duration_sec());
    let dur = clip_duration.unwrap_or(reader.duration_sec).max(0.0);
    super::publish_decoded_specs(
        gen,
        stream,
        cached_header,
        proxy_observed,
        (PASSTHROUGH_RATE, PASSTHROUGH_CHANNELS as u16, Some(16)),
        dur,
        Some(&super::bitperfect::l10n(
            "杜比直通",
            ["杜比直通", "Dolby passthrough", "Dolby パススルー", "Dolby 패스스루"],
        )),
    );
    let mut seek_base = if initial_seek_sec > 0.05 && initial_seek_sec.is_finite() {
        clamp_seek(initial_seek_sec, dur)
    } else {
        0.0
    };
    if seek_base > 0.0 {
        let _ = super::wait_growing_seek_ready(
            source_url_or_path,
            clip_start + seek_base,
            stop,
            gen,
            true,
        );
        reader
            .seek_to(clip_start + seek_base)
            .map_err(WorkerError::from)?;
    }
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        .map_err(|e| device_error(format!("无法初始化音频设备枚举：{e}")))?;
    let mut sink: Option<DolbySink> = None;
    let mut running = false;
    let mut last_pos = seek_base;
    let mut emitted_content_frames: u64 = 0;
    let max_content_frames: Option<u64> = if dur > 0.5 {
        Some((dur * SPEAKER_SAMPLE_RATE as f64).round() as u64)
    } else {
        None
    };
    let mut eof = false;
    let mut queued_burst: Option<Vec<u8>> = None;
    let mut burst_pos = 0usize;
    let mut staging: Vec<u8> = Vec::new();
    let mut total_real_frames: u64 = 0;
    let mut announced_near_end = false;
    let mut last_sync = Instant::now();
    let mut last_dev_epoch = audio_viz::output_device_epoch();
    let mut last_dev_probe = Instant::now();
    let mut last_feed = Instant::now();
    let mut awaiting_onset = true;
    let mut settle_seq: Option<u64> = None;
    let mut paused_clock_synced = false;
    let _ = super::sync_audible_clock_to_player_ex(gen, seek_base, false, true, true, false);

    loop {
        if over(stop, gen) {
            break;
        }
        let (paused, seek_req) = read_player_transport(gen);
        if let Some(target) = seek_req {
            let target = clamp_seek(target, dur);
            if let Some(ref s) = sink {
                let _ = s.client.Stop();
                let _ = s.client.Reset();
            }
            running = false;
            eof = false;
            queued_burst = None;
            burst_pos = 0;
            emitted_content_frames = (target * SPEAKER_SAMPLE_RATE as f64).round() as u64;
            total_real_frames = 0;
            last_pos = target;
            seek_base = target;
            announced_near_end = false;
            let _ = super::wait_growing_seek_ready(
                source_url_or_path,
                clip_start + target,
                stop,
                gen,
                true,
            );
            reader
                .seek_to(clip_start + target)
                .map_err(WorkerError::from)?;
            if let Some(ref s) = sink {
                let _ = s.client.Reset();
            }
            let _ = super::sync_audible_clock_and_settle_seek(
                gen,
                target,
                paused,
                true,
                true,
                !paused,
                &mut settle_seq,
            );
        }
        if paused {
            if running || sink.is_some() {
                if let Some(ref s) = sink {
                    last_pos = (seek_base + s.played_sec()).min(if dur > 0.5 { dur } else { f64::MAX });
                    let _ = s.client.Stop();
                }
                sink = None;
                running = false;
                awaiting_onset = true;
                let _ = super::sync_audible_clock_to_player(gen, last_pos, true, true, true);
                paused_clock_synced = true;
            } else if !paused_clock_synced {
                let _ = super::sync_audible_clock_to_player(gen, last_pos, true, true, true);
                paused_clock_synced = true;
            }
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        paused_clock_synced = false;
        if sink.is_none() {
            reader
                .seek_to(clip_start + last_pos.max(0.0))
                .map_err(WorkerError::from)?;
            seek_base = last_pos.max(0.0);
            eof = false;
            queued_burst = None;
            burst_pos = 0;
            emitted_content_frames = (seek_base * SPEAKER_SAMPLE_RATE as f64).round() as u64;
            total_real_frames = 0;
            running = false;
            awaiting_onset = true;
            sink = Some(match open_dolby_sink(&enumerator, DolbyExclusiveKind::Passthrough, gen, stop) {
                Ok(OpenedSpeakerSink::Direct(sink)) => sink,
                Ok(OpenedSpeakerSink::Spatial(_)) => {
                    return Err(device_error(unsupported_text(DolbyExclusiveKind::Passthrough)));
                }
                Err(_) if over(stop, gen) => return Ok(PassEnd::Done),
                Err(error) => return Err(error),
            });
            last_dev_epoch = audio_viz::output_device_epoch();
            last_dev_probe = Instant::now();
            super::set_dolby_status(gen, &super::bitperfect::l10n(
                "杜比直通已启用 · HDMI IEC 61937（E-AC-3 / Dolby Digital Plus）",
                [
                    "杜比直通已啟用 · HDMI IEC 61937（E-AC-3 / Dolby Digital Plus）",
                    "Dolby passthrough active · HDMI IEC 61937 (E-AC-3 / Dolby Digital Plus)",
                    "Dolby パススルー有効 · HDMI IEC 61937（E-AC-3 / Dolby Digital Plus）",
                    "Dolby 패스스루 활성 · HDMI IEC 61937(E-AC-3 / Dolby Digital Plus)",
                ],
            ));
        }

        let epoch_now = audio_viz::output_device_epoch();
        if epoch_now != last_dev_epoch || last_dev_probe.elapsed() >= Duration::from_millis(650) {
            last_dev_epoch = epoch_now;
            last_dev_probe = Instant::now();
            if let Some(ref s) = sink {
                if let Some(want) =
                    super::wanted_output_id(&enumerator, super::chosen_output_id().as_deref())
                {
                    if want != s.device_id {
                        last_pos = if running {
                            (seek_base + s.played_sec()).min(if dur > 0.5 { dur } else { f64::MAX })
                        } else {
                            seek_base
                        };
                        let _ = s.client.Stop();
                        sink = None;
                        running = false;
                        continue;
                    }
                }
            }
        }

        let make_next_burst = |reader: &mut crate::dolby_binaural::DolbyPassthroughReader,
                                   emitted: &mut u64,
                                   eof: &mut bool|
         -> Result<Option<Vec<u8>>, String> {
            if let Some(max) = max_content_frames {
                if *emitted >= max {
                    *eof = true;
                    return Ok(None);
                }
            }
            match reader.next_access_unit()? {
                Some(au) => {
                    let (burst, audio_samples) = build_iec61937_burst(&au)?;
                    *emitted = emitted.saturating_add(u64::from(audio_samples));
                    Ok(Some(burst))
                }
                None => {
                    *eof = true;
                    Ok(None)
                }
            }
        };

        if !running {
            let s = sink.as_ref().unwrap();
            let padding = match s.client.GetCurrentPadding() {
                Ok(p) => p,
                Err(e) => {
                    return Err(device_error(classify_open_error(
                        e.code(),
                        "读取设备缓冲区状态失败",
                    )));
                }
            };
            let free = s.buf_frames.saturating_sub(padding);
            let (_, total_written) = fill_passthrough_staging(
                free,
                &mut staging,
                &mut queued_burst,
                &mut burst_pos,
                &mut total_real_frames,
                || make_next_burst(&mut reader, &mut emitted_content_frames, &mut eof),
            )
            .map_err(WorkerError::from)?;
            if eof && queued_burst.is_none() && total_real_frames == 0 {
                break;
            }
            // Event-driven exclusive requires ONE GetBuffer/ReleaseBuffer covering the entire buffer.
            if let Err(hr) = write_sink_frames(s, total_written, &staging) {
                return Err(device_error(classify_open_error(hr, "写入直通数据失败")));
            }
            s.reset_device_event();
            if let Err(e) = s.client.Start() {
                return Err(device_error(classify_open_error(
                    e.code(),
                    "启动直通输出失败",
                )));
            }
            super::note_output_playing(Some(&s.device_id));
            let _ =
                super::sync_audible_clock_to_player_ex(gen, seek_base, false, true, true, false);
            running = true;
            awaiting_onset = true;
            last_feed = Instant::now();
            continue;
        }

        let s = sink.as_ref().unwrap();
        let free = match s.wait_for_room(120) {
            Ok(frames) => frames,
            Err(hr) => {
                return Err(device_error(classify_open_error(
                    hr,
                    "读取设备缓冲区状态失败",
                )));
            }
        };
        if over(stop, gen) {
            break;
        }
        if free == 0 {
            if last_feed.elapsed() > Duration::from_secs(3)
                && !super::PENDING_SEEK_ARMED.load(Ordering::Acquire)
            {
                return Err(device_error(super::bitperfect::msg_device_lost()));
            }
        } else {
            last_feed = Instant::now();
            let (_, total_written) = fill_passthrough_staging(
                free,
                &mut staging,
                &mut queued_burst,
                &mut burst_pos,
                &mut total_real_frames,
                || make_next_burst(&mut reader, &mut emitted_content_frames, &mut eof),
            )
            .map_err(WorkerError::from)?;
            if let Err(hr) = write_sink_frames(s, total_written, &staging) {
                return Err(device_error(classify_open_error(hr, "写入直通数据失败")));
            }
        }
        let played = s.played_sec();
        last_pos = if dur > 0.5 {
            (seek_base + played).min(dur)
        } else {
            seek_base + played
        };
        super::handover::announce_when_near_end(gen, last_pos, dur, &mut announced_near_end);
        if awaiting_onset {
            if played > 0.001 {
                let _ = super::sync_audible_clock_and_settle_seek(
                    gen,
                    last_pos,
                    false,
                    true,
                    true,
                    true,
                    &mut settle_seq,
                );
                awaiting_onset = false;
                last_sync = Instant::now();
            }
        } else if last_sync.elapsed() >= Duration::from_millis(45) {
            let _ = super::sync_audible_clock_and_settle_seek(
                gen,
                last_pos,
                false,
                false,
                false,
                true,
                &mut settle_seq,
            );
            last_sync = Instant::now();
        }
        if eof && queued_burst.is_none() && s.played_frames() >= total_real_frames {
            let _ = s.client.Stop();
            super::dispatch_natural_eof(gen, stop);
            return Ok(PassEnd::Done);
        }
    }
    if let Some(ref s) = sink {
        let _ = s.client.Stop();
    }
    Ok(PassEnd::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensible_iec61937_struct_has_documented_size_and_layout() {
        let wfx = passthrough_wave_format(false, 8, 0x3F, PASSTHROUGH_RATE * 4);
        assert_eq!(std::mem::size_of::<WAVEFORMATEXTENSIBLE>(), 40);
        assert_eq!(std::mem::size_of::<WfxIec61937>(), 52);
        let raw = &wfx as *const WfxIec61937 as *const u8;
        let u16_at =
            |offset: usize| unsafe { u16::from_le_bytes([*raw.add(offset), *raw.add(offset + 1)]) };
        let u32_at = |offset: usize| unsafe {
            u32::from_le_bytes([
                *raw.add(offset),
                *raw.add(offset + 1),
                *raw.add(offset + 2),
                *raw.add(offset + 3),
            ])
        };
        assert_eq!(u16_at(0), 0xFFFE);
        assert_eq!(u16_at(2), 2);
        assert_eq!(u32_at(4), 192_000);
        assert_eq!(u16_at(14), 16);
        assert_eq!(u16_at(16), 34);
        assert_eq!(u32_at(20), 0x3F);
        assert_eq!(u32_at(40), 48_000);
        assert_eq!(u32_at(44), 8);
        assert_eq!(u32_at(48), 768_000);
    }

    #[test]
    fn speaker_layout_conversion_folds_heights_for_7_1_and_5_1_and_stereo() {
        let fmt = DeviceFormat {
            container_bytes: 4,
            valid_bits: 32,
            is_float: true,
        };
        let mut frame = [0.0f32; SPEAKER_CHANNELS];
        frame[0] = 0.4;
        frame[6] = 0.2;
        frame[8] = 0.2;
        frame[9] = 0.1;
        let mut out = Vec::new();
        fill_speaker_bytes(&frame, 8, fmt, 1.0, &mut out);
        assert_eq!(out.len(), 8 * 4);
        let sample = |buf: &[u8], index: usize| {
            f32::from_le_bytes(buf[index * 4..index * 4 + 4].try_into().unwrap())
        };
        assert!((sample(&out, 0) - (0.4 + 0.2 * std::f32::consts::FRAC_1_SQRT_2)).abs() < 1.0e-5);
        assert!((sample(&out, 1) - 0.1 * std::f32::consts::FRAC_1_SQRT_2).abs() < 1.0e-5);

        fill_speaker_bytes(&frame, 6, fmt, 1.0, &mut out);
        assert_eq!(out.len(), 6 * 4);
        assert!((sample(&out, 4) - 0.2 * std::f32::consts::FRAC_1_SQRT_2).abs() < 1.0e-5);

        fill_speaker_bytes(&frame, 2, fmt, 1.0, &mut out);
        assert_eq!(out.len(), 2 * 4);
        assert!(sample(&out, 0) > sample(&out, 1));

        fill_speaker_bytes(&frame, 12, fmt, 0.5, &mut out);
        assert_eq!(out.len(), 12 * 4);
        assert!((sample(&out, 0) - 0.2).abs() < 1.0e-6);
    }

    #[test]
    fn alignment_rounding_matches_half_divisor_formula() {
        // 480 frames @ 48 kHz = exactly 10 ms = 100_000 hns.
        assert_eq!(aligned_period_hns(480, 48_000), 100_000);
        // 441 frames @ 44.1 kHz = exactly 10 ms = 100_000 hns.
        assert_eq!(aligned_period_hns(441, 44_100), 100_000);
        // 512 frames @ 44.1 kHz = 116_099.77 hns -> 116_100 hns (NOT +500!).
        assert_eq!(aligned_period_hns(512, 44_100), 116_100);
    }

    #[test]
    fn iec61937_burst_header_length_and_byte_swap() {
        let au = vec![0x0Bu8, 0x77, 0x12, 0x34, 0x56];
        let (burst, samples) = build_iec61937_burst(&au).expect("burst");
        assert_eq!(samples, 1536);
        assert_eq!(burst.len(), PASSTHROUGH_BURST_BYTES);
        assert_eq!(&burst[0..2], &[0x72, 0xF8]);
        assert_eq!(&burst[2..4], &[0x1F, 0x4E]);
        assert_eq!(&burst[4..6], &[0x15, 0x00]);
        assert_eq!(&burst[6..8], &[5, 0]);
        assert_eq!(&burst[8..14], &[0x77, 0x0B, 0x34, 0x12, 0x00, 0x56]);

        // E-AC-3 syncframe with bsid=16 (0x80), fscod=0 (48 kHz), numblkscod=1 (2 blocks -> 512 samples).
        let au_2blk = vec![0x0B, 0x77, 0x00, 0xFF, 0x10, 0x80, 0xAA, 0xBB];
        let (burst2, samples2) = build_iec61937_burst(&au_2blk).expect("2-block burst");
        assert_eq!(samples2, 512);
        assert_eq!(burst2.len(), 8192);
        assert_eq!(&burst2[6..8], &[8, 0]);
    }

    #[test]
    fn passthrough_staging_packs_single_contiguous_buffer_across_burst_boundaries() {
        // Two synthetic bursts of 3 frames (12 bytes) and 2 frames (8 bytes), rendered into
        // a WASAPI buffer size of 4 frames (non-divisible boundary).
        let mut bursts: VecDeque<Vec<u8>> = VecDeque::from([
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
            vec![21, 22, 23, 24, 25, 26, 27, 28],
        ]);
        let mut staging = Vec::new();
        let mut queued = None;
        let mut pos = 0usize;
        let mut total_real = 0u64;

        let (r1, w1) = fill_passthrough_staging(
            4,
            &mut staging,
            &mut queued,
            &mut pos,
            &mut total_real,
            || Ok(bursts.pop_front()),
        )
        .unwrap();
        assert_eq!((r1, w1), (4, 4));
        assert_eq!(staging.len(), 16);
        assert_eq!(
            staging,
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 21, 22, 23, 24]
        );
        assert_eq!(total_real, 4);

        // Second buffer gets the last 1 frame + 3 frames of zero padding.
        let (r2, w2) = fill_passthrough_staging(
            4,
            &mut staging,
            &mut queued,
            &mut pos,
            &mut total_real,
            || Ok(bursts.pop_front()),
        )
        .unwrap();
        assert_eq!((r2, w2), (1, 4));
        assert_eq!(staging.len(), 16);
        assert_eq!(
            staging,
            vec![25, 26, 27, 28, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(total_real, 5);
    }

    #[test]
    fn spatial_bed_selection_rejects_stereo_without_active_spatial_engine() {
        let mask_stereo = AudioObjectType_FrontLeft.0 | AudioObjectType_FrontRight.0;
        let mask_5_1 = SPATIAL_BED_7_1_4[..6]
            .iter()
            .fold(0i32, |acc, &(_, ty)| acc | ty.0);
        let mask_7_1_4 = SPATIAL_BED_7_1_4
            .iter()
            .fold(0i32, |acc, &(_, ty)| acc | ty.0);
        // Windows 11 reports `0x000FFFFE` even on 2-channel USB DACs when Spatial Sound is OFF.
        let win11_all_static_mask = 0x000F_FFFEi32;

        // Windows Spatial Sound OFF on stereo headphones/USB DACs: MUST return None for both
        // HeadphoneSpatial (falls back to KU100 binaural) and Speaker Tier 2 (falls back to Tier 3 shared).
        assert_eq!(select_spatial_bed(mask_stereo, 0, 2, true), None);
        assert_eq!(select_spatial_bed(mask_stereo, 0, 2, false), None);
        assert_eq!(select_spatial_bed(win11_all_static_mask, 0, 2, true), None);
        assert_eq!(select_spatial_bed(win11_all_static_mask, 0, 2, false), None);

        // Windows Spatial Sound ON on headphones (Dolby Atmos for Headphones / Windows Sonic):
        let bed_714 = select_spatial_bed(mask_7_1_4, 16, 2, true).expect("7.1.4 bed");
        assert_eq!((bed_714.0, bed_714.1, bed_714.2.len()), (mask_7_1_4, "7.1.4", 12));
        let bed_st = select_spatial_bed(mask_stereo, 12, 2, true).expect("stereo bed");
        assert_eq!((bed_st.0, bed_st.1, bed_st.2.len()), (mask_stereo, "立体声", 2));

        // 5.1 physical speaker endpoint without dynamic objects: usable in Speaker mode, not HeadphoneSpatial.
        assert_eq!(select_spatial_bed(mask_5_1, 0, 6, true), None);
        let bed_51 = select_spatial_bed(mask_5_1, 0, 6, false).expect("5.1 bed");
        assert_eq!((bed_51.0, bed_51.1, bed_51.2.len()), (mask_5_1, "5.1", 6));
    }
}
