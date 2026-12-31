//! Bilibili DASH MP4 Video Playback Engine synced to AM-Light's audio clock.
//!
//! Downloads the selected AV1 / H.265 (HEVC) / H.264 (AVC) DASH video stream with Bilibili's
//! required `Referer` & `Origin` headers into a bounded temporary cache file (so Media Foundation
//! never hits CDN HTTP 403), then decodes frames on a dedicated background worker thread strictly
//! synchronized to `native_player`'s playback clock (`position_sec`, play/pause, and seek).
//!
//! Decoding automatically prefers D3D11/DXGI hardware acceleration (`IMFDXGIDeviceManager` +
//! `ID3D11VideoProcessor` zero-copy BGRA output, or staging readback when the video processor is
//! unavailable) and transparently downgrades to Media Foundation software decoding, optional
//! local `ffmpeg.exe` software decoding, and finally lower-tier codec stream candidates without
//! failing playback prematurely. When closed or inactive, readers and GPU handles drop immediately
//! for 0% idle CPU/VRAM.

use std::cmp::Reverse;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::io::{ErrorKind, Read};
use std::mem::ManuallyDrop;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use windows::core::{s, w, Interface, GUID, HRESULT, PCSTR};
use windows::Win32::Foundation::{
    FreeLibrary, HANDLE, HMODULE, HWND, LPARAM, RECT, RPC_E_CHANGED_MODE, S_FALSE, S_OK, WPARAM,
};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Resource, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0,
    D3D11_DECODER_PROFILE_AV1_VLD_PROFILE1, D3D11_DECODER_PROFILE_AV1_VLD_PROFILE2,
    D3D11_DECODER_PROFILE_H264_VLD_NOFGT, D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
    D3D11_DECODER_PROFILE_HEVC_VLD_MAIN10, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
    D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_ALPHA_FILL_MODE_OPAQUE, D3D11_VIDEO_PROCESSOR_CAPS,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_RATE_NORMAL, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_RATE_CONVERSION_CAPS,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8X8_UNORM, DXGI_FORMAT_NV12,
    DXGI_FORMAT_P010, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_YUY2, DXGI_RATIONAL,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Media::MediaFoundation::{
    IMFDXGIBuffer, IMFDXGIDeviceManager, MFNominalRange_0_255, MFSampleExtension_Discontinuity,
    MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_LOCALMFT, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT,
    MFVideoFormat_ARGB32, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_IYUV, MFVideoFormat_NV12, MFVideoFormat_P010, MFVideoFormat_RGB32,
    MFVideoFormat_YUY2, MFVideoTransferMatrix_BT601, MF_MT_FRAME_RATE, MF_MT_VIDEO_NOMINAL_RANGE,
    MF_MT_YUV_MATRIX, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SOURCE_READER_D3D_MANAGER,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::bilibili_api::{
    video_short_side, BiliDashVideoStream, BiliVideoAndDanmakuMeta, BiliVideoCodec,
    BiliVideoCodecPref, BilibiliCdnPref, BilibiliQuality,
};

/// Maximum decoded output width on zero-copy hardware DXVA (`3840` = 4K).
const MAX_HW_VIDEO_DECODE_WIDTH: u32 = 3840;
/// Maximum decoded output width when DXVA falls back to CPU staging readback (`1080p`).
const MAX_HW_STAGING_DECODE_WIDTH: u32 = 1920;
/// Maximum decoded output width for software decode at or below `1080p`.
const MAX_SW_VIDEO_DECODE_WIDTH: u32 = 1920;
/// Downscale cap for `> 1080p` (e.g. 4K) software decode so playback stays smooth.
const MAX_SW_4K_DOWNSCALE_WIDTH: u32 = 1280;
/// Maximum accepted source coded dimension (supports 4K landscape/portrait & 4320p).
const MAX_SOURCE_VIDEO_DIM: u32 = 4320;
/// Default maximum preferred video height before UI supplies user preferences.
const DEFAULT_MAX_VIDEO_HEIGHT: u32 = 1080;
/// Maximum cached temp video files retained in `%TEMP%\am-light-bili-video\`.
const MAX_TEMP_VIDEO_FILES: usize = 2;
/// Initial prefix size prefetched for instant Media Foundation header/moov parsing (`512 KiB`).
const VIDEO_SEED_BYTES: u64 = 512 * 1024;
/// Aligned upstream HTTP Range block size for [`VideoRangeProxy`] (`512 KiB`).
const VIDEO_PROXY_BLOCK_BYTES: u64 = 512 * 1024;
/// Maximum aligned blocks held in RAM LRU per active video stream (`24 × 512 KiB = 12 MiB`).
const VIDEO_PROXY_RAM_BLOCKS: usize = 24;
/// How much playing time the proxy keeps downloaded ahead of the decoder (seconds).
const VIDEO_PROXY_READ_AHEAD_SEC: f64 = 6.0;
/// Bounds of that read-ahead in blocks (`1..8 MiB`); what is left of the cache serves short seeks back.
const VIDEO_PROXY_MIN_AHEAD_BLOCKS: u64 = 2;
const VIDEO_PROXY_MAX_AHEAD_BLOCKS: u64 = 16;
/// Blocks read ahead at the same time.
const VIDEO_PROXY_PREFETCH_TASKS: usize = 2;
/// Waits between the attempts to fetch a block the decoder needs (network loss, sleep, roaming).
const VIDEO_PROXY_RETRY_WAITS_MS: [u64; 6] = [500, 1_000, 2_000, 4_000, 8_000, 8_000];
/// Maximum small `200 OK` (non-Range) body size cached directly in RAM (`12 MiB`).
const VIDEO_PROXY_MAX_NON_RANGE_BYTES: u64 = VIDEO_PROXY_BLOCK_BYTES * VIDEO_PROXY_RAM_BLOCKS as u64;
/// Upstream HTTP connect/probe timeout for fast CDN mirror failover (`12 s`).
const VIDEO_PROXY_CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
/// Per-chunk HTTP read stall timeout (`20 s`).
const VIDEO_PROXY_CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(20);
/// Keep-alive idle timeout on localhost proxy sockets (`60 s`).
const VIDEO_PROXY_KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(60);
/// Resync threshold (seconds): triggers a direct decoder seek when drift exceeds this delta.
const SEEK_RESYNC_THRESHOLD_SEC: f64 = 1.45;
/// Catch-up skip threshold (seconds): drops stale decoded frames when behind audio clock.
const CATCHUP_DROP_THRESHOLD_SEC: f64 = 0.085;
/// While decoding towards a seek target, seek again only once the clock has moved this far (seconds).
const CATCHUP_RESEEK_AFTER_SEC: f64 = 12.0;
/// How often a decoder slower than real time shows progress while catching up.
const CATCHUP_PROGRESS_INTERVAL: Duration = Duration::from_millis(600);
/// Maximum cached `ID3D11VideoProcessorInputView` entries per DXVA pipeline.
const MAX_CACHED_VPIVS: usize = 32;
/// Number of lease-guarded BGRA output slots in [`DxvaVideoPipeline`] so `shared.latest_frame`,
/// UI `frame_opt`, `slot.pending_frame`, and prior ambient-glow sampling NEVER collide.
const DXVA_OUT_RING_SLOTS: usize = 4;
/// Win32 process creation flag hiding console windows when spawning optional `ffmpeg.exe`.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Target output frame rate for the optional `ffmpeg.exe` software fallback pipe.
const FFMPEG_FALLBACK_FPS: f64 = 24.0;
/// Maximum lead (seconds) before a staged non-initial frame may be published (`<= target + 8ms`).
const PENDING_FRAME_PUBLISH_LEAD_SEC: f64 = 0.008;
/// Maximum cached entries held by [`BiliPortraitPreloader`] (`<= 2` slots, `<= 4 MiB` total RAM).
const PORTRAIT_PRELOAD_MAX_SLOTS: usize = 2;
/// Time-to-live for cached portrait vertical swipe preload entries (`45 s`).
const PORTRAIT_PRELOAD_TTL: Duration = Duration::from_secs(45);
/// Debounce delay before firing network I/O for a scheduled portrait preload (`250 ms`).
const PORTRAIT_PRELOAD_DEBOUNCE: Duration = Duration::from_millis(250);
/// Hard network timeout covering resolve + parallel video/audio block prefetch (`10 s`).
const PORTRAIT_PRELOAD_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum video prefix prefetched per portrait preload slot (`2 × 512 KiB = 1.0 MiB`).
const PORTRAIT_PRELOAD_VIDEO_MAX_BYTES: u64 = VIDEO_PROXY_BLOCK_BYTES * 2;
/// Minimum remaining signed URL lifetime before a cached preload entry is discarded (`120 s`).
const PORTRAIT_PRELOAD_URL_EXPIRY_MARGIN_SECS: u64 = 120;

// ============================================================================
// Public Domain Types
// ============================================================================

/// Active video decode backend reported for the current playback session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum BiliDecodeBackend {
    MediaFoundationHardware,
    #[default]
    MediaFoundationSoftware,
    FfmpegSoftware,
}

impl BiliDecodeBackend {
    pub const fn is_hardware(self) -> bool {
        matches!(self, Self::MediaFoundationHardware)
    }

    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::MediaFoundationHardware => "硬解",
            Self::MediaFoundationSoftware => "软解",
            Self::FfmpegSoftware => "软解·FFmpeg",
        }
    }
}

/// Probed decoder availability for a single video codec.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodecDecodeCapability {
    pub mf_hardware: bool,
    pub mf_software: bool,
    pub ffmpeg_software: bool,
}

impl CodecDecodeCapability {
    pub const fn any_supported(self) -> bool {
        self.mf_hardware || self.mf_software || self.ffmpeg_software
    }
}

/// Aggregated video decoder capabilities probed on the current host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoCodecCapabilities {
    pub avc: CodecDecodeCapability,
    pub hevc: CodecDecodeCapability,
    pub av1: CodecDecodeCapability,
    pub has_dxgi_manager: bool,
}

impl VideoCodecCapabilities {
    pub const fn for_codec(self, codec: BiliVideoCodec) -> CodecDecodeCapability {
        match codec {
            BiliVideoCodec::Avc => self.avc,
            BiliVideoCodec::Hevc => self.hevc,
            BiliVideoCodec::Av1 => self.av1,
        }
    }
}

/// Single decoded video frame ready for Direct2D upload (CPU BGRA8) or zero-copy DXGI draw.
#[derive(Clone, Debug)]
pub struct DecodedVideoFrame {
    pub width: u32,
    pub height: u32,
    pub pts_sec: f64,
    pub frame_seq: u64,
    pub bgra: Arc<Vec<u8>>,
    pub dxgi_texture: Option<ID3D11Texture2D>,
    /// Lease token pinning the DXVA ring slot while this frame is live (held for `Arc::strong_count`
    /// and released automatically on `Drop`).
    #[allow(dead_code)]
    pub(crate) dxgi_lease: Option<Arc<()>>,
    pub backend: BiliDecodeBackend,
}

impl DecodedVideoFrame {
    /// Constructs a software BGRA8 frame with no GPU texture attached.
    pub fn from_bgra(
        width: u32,
        height: u32,
        pts_sec: f64,
        frame_seq: u64,
        bgra: Arc<Vec<u8>>,
    ) -> Self {
        Self {
            width,
            height,
            pts_sec,
            frame_seq,
            bgra,
            dxgi_texture: None,
            dxgi_lease: None,
            backend: BiliDecodeBackend::MediaFoundationSoftware,
        }
    }
}

/// High-level playback/buffering status reported to the Bilibili Video Stage UI.
#[derive(Clone, Debug, PartialEq)]
pub enum BiliVideoStatus {
    Idle,
    Resolving,
    Buffering {
        progress: Option<f32>,
        label: String,
    },
    Playing {
        width: u32,
        height: u32,
        codecs: String,
        codec: BiliVideoCodec,
        backend: BiliDecodeBackend,
        fallback_note: Option<String>,
    },
    Unavailable(String),
}

/// Live playback, decoder, sync, and stream-proxy telemetry for Bilibili "视频统计信息".
#[derive(Clone, Debug, Default)]
pub struct BiliVideoStats {
    pub bvid: String,
    pub cid: u64,
    pub width: u32,
    pub height: u32,
    pub target_max_height: u32,
    pub codecs: String,
    pub codec: BiliVideoCodec,
    pub backend: BiliDecodeBackend,
    pub fallback_note: Option<String>,
    pub bandwidth_bps: u64,
    pub stream_fps: String,
    pub decoded_frames: u64,
    pub dropped_frames: u64,
    pub av_sync_ms: i32,
    pub proxy_blocks_fetched: usize,
    pub proxy_mirror_failures: usize,
    pub proxy_total_bytes: Option<u64>,
    pub cdn_host: String,
    pub switching_label: Option<String>,
    pub switch_completed_seq: u64,
}

fn extract_url_host(url: &str) -> String {
    let trimmed = url.trim();
    let after_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = after_scheme.split('/').next().unwrap_or(after_scheme);
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    host_port
        .split(':')
        .next()
        .unwrap_or(host_port)
        .trim()
        .to_string()
}

/// Thread-safe wrapper around `IMFDXGIDeviceManager` (documented by Media Foundation as safe to
/// share across worker and render threads when synchronized via `LockDevice` / `UnlockDevice`).
#[derive(Clone)]
struct SendDxgiDeviceManager(IMFDXGIDeviceManager);

unsafe impl Send for SendDxgiDeviceManager {}
unsafe impl Sync for SendDxgiDeviceManager {}

#[derive(Clone)]
struct DxvaDeviceBundle {
    mgr: SendDxgiDeviceManager,
    d3d_dev: ID3D11Device,
}

const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<DecodedVideoFrame>();
    assert_send_sync::<BiliVideoEngine>();
};

// ============================================================================
// Pure Capability Probing & Planning Helpers
// ============================================================================

static FFMPEG_EXE_CACHE: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Locates an optional `ffmpeg.exe` binary via pure filesystem checks (no process spawn).
///
/// Search order:
/// 1. `AM_LIGHT_FFMPEG_PATH` environment variable
/// 2. `<current_exe_dir>/ffmpeg.exe`
/// 3. `<current_exe_dir>/codecs/ffmpeg.exe`
/// 4. `PATH` entries containing `ffmpeg.exe`
pub fn find_ffmpeg_executable() -> Option<PathBuf> {
    FFMPEG_EXE_CACHE
        .get_or_init(|| {
            if let Some(env_path) = std::env::var_os("AM_LIGHT_FFMPEG_PATH") {
                if !env_path.is_empty() {
                    let p = PathBuf::from(env_path);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    let direct = dir.join("ffmpeg.exe");
                    if direct.is_file() {
                        return Some(direct);
                    }
                    let nested = dir.join("codecs").join("ffmpeg.exe");
                    if nested.is_file() {
                        return Some(nested);
                    }
                }
            }
            if let Some(path_var) = std::env::var_os("PATH") {
                for dir in std::env::split_paths(&path_var) {
                    if dir.as_os_str().is_empty() {
                        continue;
                    }
                    let candidate = dir.join("ffmpeg.exe");
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
            None
        })
        .clone()
}

struct ComInitGuard {
    should_uninit: bool,
}

impl ComInitGuard {
    fn init_mta() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            return Self {
                should_uninit: false,
            };
        }
        Self {
            should_uninit: hr == S_OK || hr == S_FALSE,
        }
    }
}

impl Drop for ComInitGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
            self.should_uninit = false;
        }
    }
}

struct DllHandle(HMODULE);

impl DllHandle {
    unsafe fn load(name: windows::core::PCWSTR) -> Option<Self> {
        LoadLibraryW(name).ok().map(Self)
    }

    fn raw(&self) -> HMODULE {
        self.0
    }
}

impl Drop for DllHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = FreeLibrary(self.0);
            }
            self.0 = HMODULE::default();
        }
    }
}

struct MfStartupGuard {
    fn_shutdown: FnMfShutdown,
}

impl Drop for MfStartupGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.fn_shutdown)();
        }
    }
}

#[repr(C)]
struct MftRegisterTypeInfo {
    guid_major_type: GUID,
    guid_subtype: GUID,
}

type FnMftEnumEx = unsafe extern "system" fn(
    GUID,
    u32,
    *const MftRegisterTypeInfo,
    *const MftRegisterTypeInfo,
    *mut *mut *mut c_void,
    *mut u32,
) -> HRESULT;
type FnCoTaskMemFree = unsafe extern "system" fn(*const c_void);

unsafe fn count_mf_video_decoders(
    fn_enum: FnMftEnumEx,
    fn_free: FnCoTaskMemFree,
    subtype: GUID,
    flags: u32,
) -> u32 {
    let input = MftRegisterTypeInfo {
        guid_major_type: MF_MEDIA_TYPE_VIDEO,
        guid_subtype: subtype,
    };
    let mut activates: *mut *mut c_void = std::ptr::null_mut();
    let mut count: u32 = 0;
    let hr = fn_enum(
        MFT_CATEGORY_VIDEO_DECODER,
        flags,
        &input,
        std::ptr::null(),
        &mut activates,
        &mut count,
    );
    if hr.is_err() {
        return 0;
    }
    if !activates.is_null() {
        for i in 0..(count as usize) {
            let ptr = *activates.add(i);
            if !ptr.is_null() {
                let unk = &**(ptr as *const *const UnknownVtbl);
                (unk.release)(ptr);
            }
        }
        fn_free(activates as *const c_void);
    }
    count
}

/// Probes the D3D11 video device's hardware decoder profiles for AVC, HEVC, and AV1.
///
/// Windows inbox H.264, `HEVCVideoExtension`, and `AV1VideoExtension` register as D3D11-aware
/// sync/async/local MFTs rather than `MFT_ENUM_FLAG_HARDWARE` standalone driver MFTs, so querying
/// `ID3D11VideoDevice::GetVideoDecoderProfile` is required to detect real GPU decode silicon.
fn probe_d3d11_video_decoder_hw(d3d_dev: &ID3D11Device) -> (bool, bool, bool) {
    let Ok(vdev) = d3d_dev.cast::<ID3D11VideoDevice>() else {
        return (false, false, false);
    };
    let (mut avc, mut hevc, mut av1) = (false, false, false);
    unsafe {
        let count = vdev.GetVideoDecoderProfileCount().min(512);
        for i in 0..count {
            let Ok(g) = vdev.GetVideoDecoderProfile(i) else {
                continue;
            };
            if g == D3D11_DECODER_PROFILE_H264_VLD_NOFGT {
                avc = true;
            } else if g == D3D11_DECODER_PROFILE_HEVC_VLD_MAIN
                || g == D3D11_DECODER_PROFILE_HEVC_VLD_MAIN10
            {
                hevc = true;
            } else if g == D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0
                || g == D3D11_DECODER_PROFILE_AV1_VLD_PROFILE1
                || g == D3D11_DECODER_PROFILE_AV1_VLD_PROFILE2
            {
                av1 = true;
            }
            if avc && hevc && av1 {
                break;
            }
        }
    }
    (avc, hevc, av1)
}

/// Probes available Media Foundation hardware/software video decoders (via dynamically loaded
/// `MFTEnumEx`), optional D3D11 GPU decoder profiles, and optional local `ffmpeg.exe` for AVC,
/// HEVC, and AV1.
///
/// Treat the result as an ordering hint rather than a hard refusal: Store MFTs or specific
/// profiles (such as 10-bit) can still succeed or fail only when opening the actual stream.
pub fn probe_video_codec_capabilities(has_dxgi_manager: bool) -> VideoCodecCapabilities {
    probe_video_codec_capabilities_for_device(has_dxgi_manager, None)
}

/// Device-aware variant of [`probe_video_codec_capabilities`] that also checks
/// `ID3D11VideoDevice::GetVideoDecoderProfile` for hybrid D3D11-aware Windows Media Foundation MFTs.
pub fn probe_video_codec_capabilities_for_device(
    has_dxgi_manager: bool,
    d3d_dev: Option<&ID3D11Device>,
) -> VideoCodecCapabilities {
    let has_ffmpeg = find_ffmpeg_executable().is_some();
    let (d3d_avc_hw, d3d_hevc_hw, d3d_av1_hw) = if has_dxgi_manager {
        d3d_dev.map(probe_d3d11_video_decoder_hw).unwrap_or((false, false, false))
    } else {
        (false, false, false)
    };
    let mut caps = VideoCodecCapabilities {
        avc: CodecDecodeCapability {
            ffmpeg_software: has_ffmpeg,
            ..Default::default()
        },
        hevc: CodecDecodeCapability {
            ffmpeg_software: has_ffmpeg,
            ..Default::default()
        },
        av1: CodecDecodeCapability {
            ffmpeg_software: has_ffmpeg,
            ..Default::default()
        },
        has_dxgi_manager,
    };

    let _com = ComInitGuard::init_mta();
    let _ = MfVideoRuntime::shared();
    unsafe {
        let Some(mfplat) = DllHandle::load(w!("mfplat.dll")) else {
            return caps;
        };
        let Some(ole32) = DllHandle::load(w!("ole32.dll")) else {
            return caps;
        };
        let (Some(fn_startup), Some(fn_shutdown), Some(fn_enum), Some(fn_free)) = (
            load_proc::<FnMfStartup>(mfplat.raw(), s!("MFStartup")),
            load_proc::<FnMfShutdown>(mfplat.raw(), s!("MFShutdown")),
            load_proc::<FnMftEnumEx>(mfplat.raw(), s!("MFTEnumEx")),
            load_proc::<FnCoTaskMemFree>(ole32.raw(), s!("CoTaskMemFree")),
        ) else {
            return caps;
        };
        if fn_startup(MF_VERSION, MFSTARTUP_FULL).is_err() {
            return caps;
        }
        let _mf_guard = MfStartupGuard { fn_shutdown };

        // Do NOT OR `MFT_ENUM_FLAG_ASYNCMFT` into `hw_flags`: `MFTEnumEx` treats category flags
        // as a union, which would include software async MFTs when testing strictly for hardware.
        let hw_flags = (MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0) as u32;
        let sw_flags = (MFT_ENUM_FLAG_SYNCMFT.0
            | MFT_ENUM_FLAG_ASYNCMFT.0
            | MFT_ENUM_FLAG_LOCALMFT.0
            | MFT_ENUM_FLAG_SORTANDFILTER.0) as u32;

        for (slot, subtype, d3d_hw) in [
            (&mut caps.avc, MFVideoFormat_H264, d3d_avc_hw),
            (&mut caps.hevc, MFVideoFormat_HEVC, d3d_hevc_hw),
            (&mut caps.av1, MFVideoFormat_AV1, d3d_av1_hw),
        ] {
            let mf_sw = count_mf_video_decoders(fn_enum, fn_free, subtype, sw_flags) > 0;
            let mf_hw_mft = count_mf_video_decoders(fn_enum, fn_free, subtype, hw_flags) > 0;
            *slot = CodecDecodeCapability {
                mf_hardware: has_dxgi_manager && (mf_hw_mft || (d3d_hw && mf_sw)),
                mf_software: mf_sw,
                ffmpeg_software: has_ffmpeg,
            };
        }
    }

    caps
}

/// What the attached device can decode. The first call asks Media Foundation, which takes long
/// enough to drop frames, so the worker does it while the addresses of the video are looked up.
fn video_capabilities(shared: &(Mutex<SharedVideoState>, Condvar)) -> VideoCodecCapabilities {
    static PROBING: Mutex<()> = Mutex::new(());
    let known = || {
        let st = shared.0.lock().ok()?;
        st.cached_caps
            .filter(|c| c.has_dxgi_manager == st.dxva.is_some())
    };
    if let Some(caps) = known() {
        return caps;
    }
    let _probing = PROBING.lock();
    if let Some(caps) = known() {
        return caps;
    }
    let Ok((generation, d3d_dev)) = shared
        .0
        .lock()
        .map(|st| (st.clock.dxva_generation, st.dxva.as_ref().map(|b| b.d3d_dev.clone())))
    else {
        return VideoCodecCapabilities::default();
    };
    let probed = probe_video_codec_capabilities_for_device(d3d_dev.is_some(), d3d_dev.as_ref());
    if let Ok(mut st) = shared.0.lock() {
        if st.clock.dxva_generation == generation {
            st.cached_caps = Some(probed);
        }
    }
    probed
}

/// Builds the ordered list of decode backends to attempt for a single `codec`.
///
/// `MediaFoundationHardware` is tried first only when `allow_hw`, `caps.has_dxgi_manager`, and the
/// codec's `mf_hardware` flag are all true. `MediaFoundationSoftware` is always included next as a
/// guaranteed fallback (even if `MFTEnumEx` did not list a software MFT), followed by
/// `FfmpegSoftware` when `ffmpeg.exe` is available.
pub fn build_decode_attempt_plan(
    codec: BiliVideoCodec,
    caps: VideoCodecCapabilities,
    allow_hw: bool,
) -> Vec<BiliDecodeBackend> {
    let c = caps.for_codec(codec);
    let mut plan = Vec::with_capacity(3);
    if allow_hw && caps.has_dxgi_manager && c.mf_hardware {
        plan.push(BiliDecodeBackend::MediaFoundationHardware);
    }
    plan.push(BiliDecodeBackend::MediaFoundationSoftware);
    if c.ffmpeg_software {
        plan.push(BiliDecodeBackend::FfmpegSoftware);
    }
    plan
}

fn effective_height_key(height: u32, max_height: u32) -> (u8, u32) {
    if max_height == 0 {
        (0, u32::MAX.saturating_sub(height))
    } else if height <= max_height {
        (0, max_height - height)
    } else {
        (1, height - max_height)
    }
}

/// Returns indices of `streams` in optimal try-order (every index included exactly once so
/// stream-level failover can walk through all available codecs and resolutions).
pub fn plan_stream_order(
    streams: &[BiliDashVideoStream],
    pref: BiliVideoCodecPref,
    max_height: u32,
    caps: VideoCodecCapabilities,
    allow_hw: bool,
) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..streams.len()).collect();
    let explicit_target = match pref {
        BiliVideoCodecPref::Auto => None,
        BiliVideoCodecPref::Av1 => Some(BiliVideoCodec::Av1),
        BiliVideoCodecPref::Hevc => Some(BiliVideoCodec::Hevc),
        BiliVideoCodecPref::Avc => Some(BiliVideoCodec::Avc),
    };

    indices.sort_by_key(|&idx| {
        let s = &streams[idx];
        let c = caps.for_codec(s.codec);
        let has_hw = allow_hw && caps.has_dxgi_manager && c.mf_hardware;
        let has_any_sw = c.mf_software || c.ffmpeg_software;
        let (over_cap, height_dist) = effective_height_key(s.short_side(), max_height);
        let sw_tier = match s.codec {
            BiliVideoCodec::Avc => 0u8,
            BiliVideoCodec::Hevc => 1u8,
            BiliVideoCodec::Av1 => 2u8,
        };
        let hw_tier = match s.codec {
            BiliVideoCodec::Hevc => 0u8,
            BiliVideoCodec::Av1 => 1u8,
            BiliVideoCodec::Avc => 2u8,
        };
        let cap_tier = if has_hw {
            0u8
        } else if has_any_sw {
            1u8
        } else {
            2u8
        };

        if let Some(target) = explicit_target {
            let is_target = s.codec == target;
            (
                if is_target { 0u8 } else { 1u8 },
                if is_target { 0u8 } else { cap_tier },
                if is_target { 0u8 } else { sw_tier },
                u32::from(over_cap),
                height_dist,
                Reverse(s.qn),
                Reverse(s.bandwidth),
                idx,
            )
        } else {
            // A graphics card decodes any size, so there the wanted size counts before the codec. On
            // the processor a cheap codec counts first.
            let (first, second) = if has_hw {
                (height_dist, u32::from(hw_tier))
            } else {
                (u32::from(sw_tier), height_dist)
            };
            (
                over_cap,
                cap_tier,
                0u8,
                first,
                second,
                Reverse(s.qn),
                Reverse(s.bandwidth),
                idx,
            )
        }
    });

    indices
}

/// Returns a concise Chinese fallback note when playback switched codecs or downgraded from
/// requested hardware decoding to software decoding.
pub fn describe_fallback_note(
    requested_codec: BiliVideoCodec,
    actual_codec: BiliVideoCodec,
    hw_requested: bool,
    backend: BiliDecodeBackend,
) -> Option<String> {
    if requested_codec != actual_codec {
        if backend.is_hardware() {
            Some(format!(
                "{} 不可用，已切换 {} {}",
                requested_codec.short_label(),
                actual_codec.short_label(),
                backend.badge_label()
            ))
        } else {
            Some(format!(
                "{} 缺少解码器，已回退 {} {}",
                requested_codec.short_label(),
                actual_codec.short_label(),
                backend.badge_label()
            ))
        }
    } else if hw_requested && !backend.is_hardware() {
        match backend {
            BiliDecodeBackend::FfmpegSoftware => {
                Some("硬解与系统软解不可用，已切换 FFmpeg 软解".to_string())
            }
            BiliDecodeBackend::MediaFoundationSoftware => Some("硬解不可用，已切换软解".to_string()),
            BiliDecodeBackend::MediaFoundationHardware => None,
        }
    } else {
        None
    }
}

fn build_unavailable_message(tried_codecs: &[BiliVideoCodec], last_err: Option<&str>) -> String {
    let has_av1 = tried_codecs.contains(&BiliVideoCodec::Av1);
    let has_hevc = tried_codecs.contains(&BiliVideoCodec::Hevc);
    let tried_str = if tried_codecs.is_empty() {
        "未知编码".to_string()
    } else {
        tried_codecs
            .iter()
            .map(|c| c.short_label())
            .collect::<Vec<_>>()
            .join(" / ")
    };

    let mut hints: Vec<&str> = Vec::new();
    if has_av1 {
        hints.push("AV1 视频扩展");
    }
    if has_hevc {
        hints.push("HEVC 视频扩展");
    }
    let hint_text = if !hints.is_empty() {
        if find_ffmpeg_executable().is_none() {
            format!(
                "，请在 Microsoft Store 安装 {} 或放置 ffmpeg.exe",
                hints.join(" / ")
            )
        } else {
            format!("，可尝试在 Microsoft Store 安装 {}", hints.join(" / "))
        }
    } else if find_ffmpeg_executable().is_none() {
        "，可尝试放置 ffmpeg.exe 或切换其他清晰度".to_string()
    } else {
        String::new()
    };

    match last_err.filter(|s| !s.trim().is_empty()) {
        Some(err) => format!("视频流不可播放（已尝试 {tried_str}）{hint_text}：{err}"),
        None => format!("视频流不可播放（已尝试 {tried_str}）{hint_text}"),
    }
}

// ============================================================================
// Engine State & Public API
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
enum VideoMediaSource {
    LocalFile(PathBuf),
    HttpStream(String),
}

impl VideoMediaSource {
    fn to_mf_url_wide(&self) -> Vec<u16> {
        match self {
            Self::LocalFile(p) => p
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect(),
            Self::HttpStream(u) => u.encode_utf16().chain(std::iter::once(0)).collect(),
        }
    }

    fn to_ffmpeg_input(&self) -> String {
        match self {
            Self::LocalFile(p) => p.to_string_lossy().into_owned(),
            Self::HttpStream(u) => u.clone(),
        }
    }

    fn local_path(&self) -> Option<&Path> {
        match self {
            Self::LocalFile(p) => Some(p.as_path()),
            Self::HttpStream(_) => None,
        }
    }
}

#[derive(Clone, Debug)]
struct ClockState {
    active: bool,
    session_id: u64,
    position_sec: f64,
    is_playing: bool,
    seek_epoch: u64,
    source: Option<VideoMediaSource>,
    stream_idx: usize,
    codecs: String,
    codec: BiliVideoCodec,
    stream_width: u32,
    stream_height: u32,
    requested_codec: BiliVideoCodec,
    hw_accel_enabled: bool,
    dxva_generation: u64,
    shutdown: bool,
}

impl Default for ClockState {
    fn default() -> Self {
        Self {
            active: false,
            session_id: 0,
            position_sec: 0.0,
            is_playing: false,
            seek_epoch: 0,
            source: None,
            stream_idx: 0,
            codecs: String::new(),
            codec: BiliVideoCodec::Avc,
            stream_width: 0,
            stream_height: 0,
            requested_codec: BiliVideoCodec::Avc,
            hw_accel_enabled: true,
            dxva_generation: 0,
            shutdown: false,
        }
    }
}

struct StreamSession {
    session_id: u64,
    bvid: String,
    cid: u64,
    referer: String,
    ordered_streams: Vec<BiliDashVideoStream>,
    current_stream_idx: usize,
    tried_codecs: Vec<BiliVideoCodec>,
    last_error: Option<String>,
    rt_handle: Option<tokio::runtime::Handle>,
}

struct PendingSeamlessSwitch {
    session_id: u64,
    switch_id: u64,
    stream_idx: usize,
    ordered_streams: Vec<BiliDashVideoStream>,
    source: VideoMediaSource,
    proxy: VideoRangeProxy,
    codec: BiliVideoCodec,
    codecs: String,
    width: u32,
    height: u32,
    bandwidth_bps: u64,
    frame_rate: String,
    cdn_host: String,
    requested_codec: BiliVideoCodec,
    referer: String,
    bvid: String,
    cid: u64,
}

struct VideoAtomicSignals {
    is_active: AtomicBool,
    /// Packed `(width as u64) << 32 | (height as u64)`.
    video_dims: AtomicU64,
    switch_seq: AtomicU64,
}

impl Default for VideoAtomicSignals {
    fn default() -> Self {
        Self {
            is_active: AtomicBool::new(false),
            video_dims: AtomicU64::new(0),
            switch_seq: AtomicU64::new(0),
        }
    }
}

impl VideoAtomicSignals {
    #[inline]
    fn set_active(&self, active: bool) {
        self.is_active.store(active, Ordering::Release);
    }

    #[inline]
    fn set_dims(&self, w: u32, h: u32) {
        let packed = ((w as u64) << 32) | (h as u64);
        self.video_dims.store(packed, Ordering::Release);
    }

    #[inline]
    fn load_dims(&self) -> (u32, u32) {
        let packed = self.video_dims.load(Ordering::Acquire);
        ((packed >> 32) as u32, (packed & 0xFFFF_FFFF) as u32)
    }

    #[inline]
    fn set_switch_seq(&self, seq: u64) {
        self.switch_seq.store(seq, Ordering::Release);
    }
}

struct SharedVideoState {
    clock: ClockState,
    session: Option<StreamSession>,
    proxy: Option<VideoRangeProxy>,
    proxy_paused: Arc<AtomicBool>,
    pending_switch: Option<PendingSeamlessSwitch>,
    switching_label: Option<String>,
    switch_completed_seq: u64,
    completed_seek_epoch: u64,
    bandwidth_bps: u64,
    stream_fps: String,
    cdn_host: String,
    decoded_frames: u64,
    dropped_frames: u64,
    av_sync_ms: i32,
    status: Option<BiliVideoStatus>,
    latest_frame: Option<DecodedVideoFrame>,
    dxva: Option<DxvaDeviceBundle>,
    codec_pref: BiliVideoCodecPref,
    max_height: u32,
    cached_caps: Option<VideoCodecCapabilities>,
    signals: Arc<VideoAtomicSignals>,
}

impl SharedVideoState {
    #[inline]
    fn sync_signals(&self) {
        self.signals.set_active(self.clock.active);
        let (w, h) = match self.status.as_ref() {
            Some(BiliVideoStatus::Playing { width, height, .. }) if *width > 0 && *height > 0 => {
                (*width, *height)
            }
            _ => match self.latest_frame.as_ref() {
                Some(f) if f.width > 0 && f.height > 0 => (f.width, f.height),
                _ => (self.clock.stream_width, self.clock.stream_height),
            },
        };
        self.signals.set_dims(w, h);
        self.signals.set_switch_seq(self.switch_completed_seq);
    }
}

impl Default for SharedVideoState {
    fn default() -> Self {
        Self {
            clock: ClockState::default(),
            session: None,
            proxy: None,
            proxy_paused: Arc::new(AtomicBool::new(false)),
            pending_switch: None,
            switching_label: None,
            switch_completed_seq: 0,
            completed_seek_epoch: 0,
            bandwidth_bps: 0,
            stream_fps: String::new(),
            cdn_host: String::new(),
            decoded_frames: 0,
            dropped_frames: 0,
            av_sync_ms: 0,
            status: None,
            latest_frame: None,
            dxva: None,
            codec_pref: BiliVideoCodecPref::Auto,
            max_height: DEFAULT_MAX_VIDEO_HEIGHT,
            cached_caps: None,
            signals: Arc::new(VideoAtomicSignals::default()),
        }
    }
}

/// Manages background Bilibili DASH video buffering and multi-backend audio-clock-synced decoding.
pub struct BiliVideoEngine {
    shared: Arc<(Mutex<SharedVideoState>, Condvar)>,
    signals: Arc<VideoAtomicSignals>,
    wake_hwnd: Arc<AtomicUsize>,
    startup_hold: Arc<AtomicBool>,
    hidden: Arc<AtomicBool>,
    preloader: Arc<BiliPortraitPreloader>,
    worker_started: AtomicBool,
    session_counter: AtomicU64,
    switch_counter: AtomicU64,
    frame_seq_counter: Arc<AtomicU64>,
    inflight_download: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
    inflight_switch: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
}

impl Default for BiliVideoEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl BiliVideoEngine {
    pub fn new() -> Self {
        let state = SharedVideoState::default();
        let signals = Arc::clone(&state.signals);
        Self {
            shared: Arc::new((Mutex::new(state), Condvar::new())),
            signals,
            wake_hwnd: Arc::new(AtomicUsize::new(0)),
            startup_hold: Arc::new(AtomicBool::new(false)),
            hidden: Arc::new(AtomicBool::new(false)),
            preloader: Arc::new(BiliPortraitPreloader::new()),
            worker_started: AtomicBool::new(false),
            session_counter: AtomicU64::new(0),
            switch_counter: AtomicU64::new(0),
            frame_seq_counter: Arc::new(AtomicU64::new(0)),
            inflight_download: Arc::new(Mutex::new(None)),
            inflight_switch: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_wake_hwnd(&self, hwnd: usize) {
        self.wake_hwnd.store(hwnd, Ordering::Release);
    }

    /// Arms or releases the startup hold gate. While held (`true`), the decoder still downloads
    /// and decodes frame 0 at full speed (`proxy_paused = false`) and publishes frame 0, then
    /// parks cleanly on frame 0 with 0 frame advance until released (`false`).
    pub fn set_startup_hold(&self, hold: bool) {
        let prev = self.startup_hold.swap(hold, Ordering::AcqRel);
        if prev != hold {
            if let Ok(st) = self.shared.0.lock() {
                if hold && st.clock.active && st.latest_frame.is_none() {
                    st.proxy_paused.store(false, Ordering::Release);
                }
                self.shared.1.notify_all();
            }
        }
    }

    /// While the window is out of sight the decoder rests on its last frame; coming back it catches
    /// up with the sound the way it does after a seek.
    pub fn set_hidden(&self, hidden: bool) {
        if self.hidden.swap(hidden, Ordering::AcqRel) != hidden {
            // Taken so the worker is either before its check or already waiting.
            let _st = self.shared.0.lock();
            self.shared.1.notify_all();
        }
    }

    /// Cancels any in-flight portrait vertical-swipe preload task, bumps the preload generation,
    /// and when `clear_cache == true` immediately frees both video and `native_player` audio
    /// preload RAM slots.
    pub fn cancel_portrait_preload(&self, clear_cache: bool) {
        self.preloader.cancel(clear_cache);
    }

    /// Returns the number of live (non-expired) video entries currently in the portrait preload cache.
    pub fn preload_cache_len(&self) -> usize {
        self.preloader.cache_len()
    }

    /// Schedules bounded background preloading of the adjacent portrait video (1 in-flight task,
    /// 250ms debounce, 10s hard timeout, 2-slot LRU, 45s TTL, <= 1.0 MiB video + <= 1.0 MiB audio).
    #[allow(clippy::too_many_arguments)]
    pub fn schedule_portrait_preload(
        &self,
        rt: &tokio::runtime::Runtime,
        track_id: String,
        bvid: String,
        cid: Option<u64>,
        cookie: String,
        max_height: u32,
        codec_pref: BiliVideoCodecPref,
        cdn_pref: BilibiliCdnPref,
        audio_quality: BilibiliQuality,
        prefer_dolby: bool,
        hw_accel: bool,
    ) {
        let track_id_clean = track_id.trim().to_string();
        let bvid_clean = bvid.trim().to_string();
        if track_id_clean.is_empty() && bvid_clean.is_empty() {
            return;
        }
        let resolve_target = if !bvid_clean.is_empty() {
            bvid_clean
        } else {
            track_id_clean.clone()
        };
        let cookie_fp = crate::bilibili_api::cookie_fingerprint(
            (!cookie.trim().is_empty()).then_some(cookie.as_str()),
        );
        let key = PortraitPreloadKey {
            track_id: track_id_clean,
            max_height,
            codec_pref,
            cdn_pref,
            cookie_fp,
        };
        if self.preloader.touch_if_fresh(&key) {
            return;
        }

        let my_gen = self.preloader.begin_new_generation();
        let caps = self.capabilities();
        let preloader = Arc::clone(&self.preloader);
        let handle = rt.handle().spawn(async move {
            tokio::time::sleep(PORTRAIT_PRELOAD_DEBOUNCE).await;
            if preloader.gen.load(Ordering::Acquire) != my_gen {
                return;
            }
            let _ = tokio::time::timeout(PORTRAIT_PRELOAD_TIMEOUT, async {
                let Ok((meta, audio_stream)) = crate::bilibili_api::resolve_bili_preload_bundle(
                    &resolve_target,
                    cid,
                    &cookie,
                    cdn_pref,
                    max_height,
                    codec_pref,
                    audio_quality,
                    prefer_dolby,
                )
                .await
                else {
                    return;
                };
                if preloader.gen.load(Ordering::Acquire) != my_gen {
                    return;
                }
                let candidates = collect_video_stream_candidates(&meta);
                if candidates.is_empty() {
                    return;
                }
                let order =
                    plan_stream_order(&candidates, codec_pref, max_height, caps, hw_accel);
                let ordered_streams: Vec<BiliDashVideoStream> =
                    order.into_iter().map(|i| candidates[i].clone()).collect();
                if ordered_streams.is_empty() {
                    return;
                }

                let (video_res, audio_res) = tokio::join!(
                    prefetch_portrait_video_blocks(
                        &meta,
                        &ordered_streams,
                        &preloader.gen,
                        my_gen,
                    ),
                    crate::native_player::prefetch_bili_audio_block0(&audio_stream),
                );
                if preloader.gen.load(Ordering::Acquire) != my_gen {
                    return;
                }

                if let Ok(audio_seed) = audio_res {
                    crate::native_player::store_preloaded_bili_audio(
                        crate::native_player::PreloadedBiliAudio {
                            key: crate::native_player::PreloadedBiliAudioKey {
                                track_id: key.track_id.clone(),
                                quality: audio_quality,
                                cdn_pref,
                                prefer_dolby,
                                cookie_fp,
                            },
                            stream: audio_stream,
                            seed: audio_seed,
                            stored_at: Instant::now(),
                        },
                    );
                }

                if let Ok((selected_stream_idx, seeded_video)) = video_res {
                    preloader.insert(PreloadedPortraitEntry {
                        key,
                        meta,
                        ordered_streams,
                        selected_stream_idx,
                        seeded_video,
                        stored_at: Instant::now(),
                    });
                }
            })
            .await;
        });

        self.preloader.store_inflight(my_gen, handle.abort_handle());
    }

    /// Consumes a fresh preloaded portrait entry matching `(track_id, max_height, codec_pref,
    /// cdn_pref, cookie)` and immediately starts playback directly from its RAM video seed
    /// (0 WAN RTT for blocks 0..2), returning `Some(meta)` on hit or `None` on miss.
    #[allow(clippy::too_many_arguments)]
    pub fn try_start_preloaded_stream(
        &self,
        rt: &tokio::runtime::Runtime,
        track_id: &str,
        max_height: u32,
        codec_pref: BiliVideoCodecPref,
        cdn_pref: BilibiliCdnPref,
        cookie: &str,
        start_pos_sec: f64,
        is_playing: bool,
    ) -> Option<BiliVideoAndDanmakuMeta> {
        let cookie_fp = crate::bilibili_api::cookie_fingerprint(
            (!cookie.trim().is_empty()).then_some(cookie),
        );
        let key = PortraitPreloadKey {
            track_id: track_id.trim().to_string(),
            max_height,
            codec_pref,
            cdn_pref,
            cookie_fp,
        };
        let entry = self.preloader.take(&key)?;
        let meta_ret = entry.meta.clone();
        if self.start_stream_with_seed(
            rt,
            entry.meta,
            entry.ordered_streams,
            entry.selected_stream_idx,
            entry.seeded_video,
            codec_pref,
            start_pos_sec,
            is_playing,
        ) {
            Some(meta_ret)
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_stream_with_seed(
        &self,
        rt: &tokio::runtime::Runtime,
        meta: BiliVideoAndDanmakuMeta,
        ordered_streams: Vec<BiliDashVideoStream>,
        selected_stream_idx: usize,
        seeded_video: SeededVideoStream,
        codec_pref: BiliVideoCodecPref,
        initial_pos_sec: f64,
        is_playing: bool,
    ) -> bool {
        let Some(selected) = ordered_streams.get(selected_stream_idx).cloned() else {
            return false;
        };
        self.stop();

        let requested_codec = match codec_pref {
            BiliVideoCodecPref::Auto => selected.codec,
            BiliVideoCodecPref::Av1 => BiliVideoCodec::Av1,
            BiliVideoCodecPref::Hevc => BiliVideoCodec::Hevc,
            BiliVideoCodecPref::Avc => BiliVideoCodec::Avc,
        };
        let cdn_host = seeded_video
            .urls
            .get(seeded_video.active_idx)
            .or_else(|| seeded_video.urls.first())
            .map(|u| extract_url_host(u))
            .unwrap_or_default();

        let paused_flag = match self.shared.0.lock() {
            Ok(st) => {
                st.proxy_paused.store(false, Ordering::Release);
                Arc::clone(&st.proxy_paused)
            }
            Err(_) => return false,
        };
        let rt_handle = rt.handle().clone();
        let Ok(proxy) = VideoRangeProxy::start(&rt_handle, seeded_video, paused_flag) else {
            return false;
        };
        let local_url = proxy.local_url().to_string();

        self.ensure_worker_started();
        let sess_id = self.session_counter.fetch_add(1, Ordering::AcqRel) + 1;

        let old_proxy = if let Ok(mut st) = self.shared.0.lock() {
            st.clock.active = true;
            st.clock.session_id = sess_id;
            st.clock.position_sec = if initial_pos_sec.is_finite() {
                initial_pos_sec.max(0.0)
            } else {
                0.0
            };
            st.clock.is_playing = is_playing;
            st.proxy_paused.store(false, Ordering::Release);
            st.clock.seek_epoch = st.clock.seek_epoch.wrapping_add(1);
            st.completed_seek_epoch = 0;
            st.clock.source = Some(VideoMediaSource::HttpStream(local_url));
            st.clock.stream_idx = selected_stream_idx;
            st.clock.codecs = selected.codecs.clone();
            st.clock.codec = selected.codec;
            st.clock.stream_width = selected.width;
            st.clock.stream_height = selected.height;
            st.clock.requested_codec = requested_codec;
            st.bandwidth_bps = selected.bandwidth;
            st.stream_fps = selected.frame_rate.clone();
            st.cdn_host = cdn_host;
            st.decoded_frames = 0;
            st.dropped_frames = 0;
            st.av_sync_ms = 0;
            st.switching_label = None;
            st.pending_switch = None;
            let prev = st.proxy.replace(proxy);
            st.session = Some(StreamSession {
                session_id: sess_id,
                bvid: meta.bvid,
                cid: meta.cid,
                referer: meta.referer,
                ordered_streams,
                current_stream_idx: selected_stream_idx,
                tried_codecs: Vec::new(),
                last_error: None,
                rt_handle: Some(rt_handle),
            });
            st.status = Some(BiliVideoStatus::Buffering {
                progress: Some(0.92),
                label: format!("正在初始化 {} 流式解码器…", selected.codec.short_label()),
            });
            st.sync_signals();
            self.shared.1.notify_all();
            prev
        } else {
            drop(proxy);
            return false;
        };
        drop(old_proxy);
        wake_ui(self.wake_hwnd.load(Ordering::Acquire));
        true
    }

    /// Attaches optional DXGI / D3D11 handles for hardware DXVA decoding (`IMFDXGIDeviceManager`
    /// + `ID3D11VideoProcessor`). Pass `(None, None)` to detach GPU resources and decode on CPU.
    pub fn set_dxgi_device_manager(
        &self,
        mgr: Option<IMFDXGIDeviceManager>,
        d3d_dev: Option<ID3D11Device>,
    ) {
        let prepared = match (mgr, d3d_dev) {
            (Some(m), Some(d)) => {
                if let Ok(mt) = d.cast::<ID3D11Multithread>() {
                    unsafe {
                        let _ = mt.SetMultithreadProtected(true);
                    }
                }
                Some((SendDxgiDeviceManager(m), d))
            }
            _ => None,
        };

        let mut old_frame: Option<DecodedVideoFrame> = None;
        let mut old_dxva: Option<DxvaDeviceBundle> = None;
        match self.shared.0.lock() {
            Ok(mut st) => {
                st.clock.dxva_generation = st.clock.dxva_generation.wrapping_add(1);
                if st
                    .latest_frame
                    .as_ref()
                    .is_some_and(|f| f.dxgi_texture.is_some())
                {
                    old_frame = st.latest_frame.take();
                }
                let next_dxva = prepared.map(|(m, d)| DxvaDeviceBundle {
                    mgr: m,
                    d3d_dev: d,
                });
                old_dxva = std::mem::replace(&mut st.dxva, next_dxva);
                st.cached_caps = None;
                self.shared.1.notify_all();
            }
            Err(_) => {
                drop(prepared);
            }
        }
        drop(old_frame);
        drop(old_dxva);
    }

    /// Updates hardware acceleration, preferred codec, and maximum preferred vertical resolution.
    pub fn set_decode_preferences(
        &self,
        hw_accel_enabled: bool,
        codec_pref: BiliVideoCodecPref,
        max_height: u32,
    ) {
        if let Ok(mut st) = self.shared.0.lock() {
            let hw_changed = st.clock.hw_accel_enabled != hw_accel_enabled;
            st.clock.hw_accel_enabled = hw_accel_enabled;
            st.codec_pref = codec_pref;
            st.max_height = max_height;
            if hw_changed {
                self.shared.1.notify_all();
            }
        }
    }

    /// Returns cached (or lazily probed) video codec capabilities for the attached DXGI state.
    pub fn capabilities(&self) -> VideoCodecCapabilities {
        video_capabilities(&self.shared)
    }

    fn ensure_worker_started(&self) {
        if self
            .worker_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let wake_hwnd = Arc::clone(&self.wake_hwnd);
        let startup_hold = Arc::clone(&self.startup_hold);
        let hidden = Arc::clone(&self.hidden);
        let frame_seq = Arc::clone(&self.frame_seq_counter);
        let inflight = Arc::clone(&self.inflight_download);
        let spawn_res = std::thread::Builder::new()
            .name("am-bili-video".to_string())
            .spawn(move || {
                video_decoder_worker_loop(
                    shared,
                    wake_hwnd,
                    startup_hold,
                    hidden,
                    frame_seq,
                    inflight,
                )
            });
        if spawn_res.is_err() {
            self.worker_started.store(false, Ordering::Release);
        }
    }

    /// Cancels any active stream/proxy, drops the decoder & decoded frame immediately,
    /// and parks the decoder thread on its `Condvar` (0% idle CPU/VRAM).
    pub fn stop(&self) {
        abort_inflight_download(&self.inflight_download);
        abort_inflight_download(&self.inflight_switch);
        let new_sess = self.session_counter.fetch_add(1, Ordering::AcqRel) + 1;
        let (dropped_frame, dropped_proxy, dropped_pending) = if let Ok(mut st) = self.shared.0.lock() {
            st.clock.active = false;
            st.clock.session_id = new_sess;
            st.clock.source = None;
            st.clock.stream_idx = 0;
            st.clock.codecs.clear();
            st.clock.stream_width = 0;
            st.clock.stream_height = 0;
            st.session = None;
            st.switching_label = None;
            st.completed_seek_epoch = 0;
            st.bandwidth_bps = 0;
            st.stream_fps.clear();
            st.cdn_host.clear();
            st.decoded_frames = 0;
            st.dropped_frames = 0;
            st.av_sync_ms = 0;
            st.proxy_paused.store(true, Ordering::Release);
            st.status = Some(BiliVideoStatus::Idle);
            let old = st.latest_frame.take();
            let old_proxy = st.proxy.take();
            let old_pending = st.pending_switch.take();
            st.sync_signals();
            self.shared.1.notify_all();
            (old, old_proxy, old_pending)
        } else {
            (None, None, None)
        };
        drop(dropped_pending);
        drop(dropped_proxy);
        drop(dropped_frame);
    }

    /// Begins ordering, streaming/probing, and decoding Bilibili DASH video candidates for `meta` on `rt`.
    pub fn start_stream(
        &self,
        rt: &tokio::runtime::Runtime,
        meta: BiliVideoAndDanmakuMeta,
        initial_pos_sec: f64,
        is_playing: bool,
    ) {
        self.stop();

        let mut candidates: Vec<BiliDashVideoStream> = meta
            .stream_candidates
            .into_iter()
            .filter(|s| !s.urls.is_empty())
            .collect();
        if candidates.is_empty() && !meta.video_urls.is_empty() {
            let quality_label = if meta.height > 0 {
                format!("{}P", video_short_side(meta.width, meta.height))
            } else {
                format!("{}", meta.qn)
            };
            candidates.push(BiliDashVideoStream {
                qn: meta.qn,
                quality_label,
                width: meta.width,
                height: meta.height,
                frame_rate: String::new(),
                bandwidth: 0,
                codec: meta.codec,
                codec_id: meta.codec.codecid(),
                codecs: meta.codecs.clone(),
                urls: meta.video_urls,
            });
        }
        if candidates.is_empty() {
            if let Ok(mut st) = self.shared.0.lock() {
                st.status = Some(BiliVideoStatus::Unavailable(
                    "该稿件未提供可用的视频流地址".to_string(),
                ));
            }
            wake_ui(self.wake_hwnd.load(Ordering::Acquire));
            return;
        }

        let caps = self.capabilities();
        let (hw_accel_enabled, codec_pref, max_height) = match self.shared.0.lock() {
            Ok(st) => (st.clock.hw_accel_enabled, st.codec_pref, st.max_height),
            Err(_) => (true, BiliVideoCodecPref::Auto, DEFAULT_MAX_VIDEO_HEIGHT),
        };
        let order = plan_stream_order(&candidates, codec_pref, max_height, caps, hw_accel_enabled);
        let ordered_streams: Vec<BiliDashVideoStream> =
            order.into_iter().map(|i| candidates[i].clone()).collect();
        let first = ordered_streams[0].clone();
        let requested_codec = match codec_pref {
            BiliVideoCodecPref::Auto => first.codec,
            BiliVideoCodecPref::Av1 => BiliVideoCodec::Av1,
            BiliVideoCodecPref::Hevc => BiliVideoCodec::Hevc,
            BiliVideoCodecPref::Avc => BiliVideoCodec::Avc,
        };
        let init_label = if first.quality_label.is_empty() {
            format!("正在连接 {} 视频流…", first.codec.short_label())
        } else {
            format!(
                "正在连接 {} {} 视频流…",
                first.codec.short_label(),
                first.quality_label
            )
        };

        self.ensure_worker_started();
        let sess_id = self.session_counter.fetch_add(1, Ordering::AcqRel) + 1;
        let rt_handle = rt.handle().clone();
        let bvid = meta.bvid;
        let cid = meta.cid;
        let referer = meta.referer;

        let cache_dir = bili_video_cache_dir();
        let cached_first_path = cache_dir.join(cache_filename_for_stream(
            &bvid,
            cid,
            first.qn,
            first.width,
            first.height,
            first.codec_id,
            &first.codecs,
        ));
        let cached_hit = cached_first_path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() >= 16_384);

        if let Ok(mut st) = self.shared.0.lock() {
            st.clock.active = true;
            st.clock.session_id = sess_id;
            st.clock.position_sec = if initial_pos_sec.is_finite() {
                initial_pos_sec.max(0.0)
            } else {
                0.0
            };
            st.clock.is_playing = is_playing;
            // Never stall initial frame-0 download/prefetch while audio starts held paused for A/V lockstep.
            st.proxy_paused.store(false, Ordering::Release);
            st.clock.seek_epoch = st.clock.seek_epoch.wrapping_add(1);
            st.completed_seek_epoch = 0;
            st.clock.source = cached_hit.then(|| VideoMediaSource::LocalFile(cached_first_path.clone()));
            st.clock.stream_idx = 0;
            st.clock.codecs = first.codecs.clone();
            st.clock.codec = first.codec;
            st.clock.stream_width = first.width;
            st.clock.stream_height = first.height;
            st.clock.requested_codec = requested_codec;
            st.bandwidth_bps = first.bandwidth;
            st.stream_fps = first.frame_rate.clone();
            st.cdn_host = first
                .urls
                .first()
                .map(|u| extract_url_host(u))
                .unwrap_or_default();
            st.decoded_frames = 0;
            st.dropped_frames = 0;
            st.av_sync_ms = 0;
            st.switching_label = None;
            st.pending_switch = None;
            st.session = Some(StreamSession {
                session_id: sess_id,
                bvid: bvid.clone(),
                cid,
                referer: referer.clone(),
                ordered_streams: ordered_streams.clone(),
                current_stream_idx: 0,
                tried_codecs: Vec::new(),
                last_error: None,
                rt_handle: Some(rt_handle.clone()),
            });
            st.status = Some(BiliVideoStatus::Buffering {
                progress: Some(if cached_hit { 0.85 } else { 0.12 }),
                label: if cached_hit {
                    format!("正在初始化 {} 解码器…", first.codec.short_label())
                } else {
                    init_label
                },
            });
            st.sync_signals();
            self.shared.1.notify_all();
        }
        wake_ui(self.wake_hwnd.load(Ordering::Acquire));

        if cached_hit {
            prune_temp_video_cache(&cache_dir, &cached_first_path);
            return;
        }

        spawn_stream_start(
            &rt_handle,
            sess_id,
            0,
            bvid,
            cid,
            referer,
            ordered_streams,
            Arc::clone(&self.shared),
            Arc::clone(&self.wake_hwnd),
            &self.inflight_download,
        );
    }

    /// Smoothly prepares a new resolution/codec stream in the background and swaps the decoder
    /// atomically without interrupting playback or clearing the currently rendered frame.
    pub fn switch_stream_seamless(
        &self,
        rt: &tokio::runtime::Runtime,
        meta: BiliVideoAndDanmakuMeta,
    ) {
        let (has_live, active_sess, init_pos, is_playing, hw_accel_enabled, codec_pref, max_height) =
            match self.shared.0.lock() {
                Ok(st) => (
                    st.clock.active && st.latest_frame.is_some(),
                    st.clock.session_id,
                    st.clock.position_sec,
                    st.clock.is_playing,
                    st.clock.hw_accel_enabled,
                    st.codec_pref,
                    st.max_height,
                ),
                Err(_) => return,
            };
        if !has_live {
            self.start_stream(rt, meta, init_pos, is_playing);
            return;
        }

        let mut candidates: Vec<BiliDashVideoStream> = meta
            .stream_candidates
            .into_iter()
            .filter(|s| !s.urls.is_empty())
            .collect();
        if candidates.is_empty() && !meta.video_urls.is_empty() {
            let quality_label = if meta.height > 0 {
                format!("{}P", video_short_side(meta.width, meta.height))
            } else {
                format!("{}", meta.qn)
            };
            candidates.push(BiliDashVideoStream {
                qn: meta.qn,
                quality_label,
                width: meta.width,
                height: meta.height,
                frame_rate: String::new(),
                bandwidth: 0,
                codec: meta.codec,
                codec_id: meta.codec.codecid(),
                codecs: meta.codecs.clone(),
                urls: meta.video_urls,
            });
        }
        if candidates.is_empty() {
            return;
        }

        let caps = self.capabilities();
        let order = plan_stream_order(&candidates, codec_pref, max_height, caps, hw_accel_enabled);
        let ordered_streams: Vec<BiliDashVideoStream> =
            order.into_iter().map(|i| candidates[i].clone()).collect();
        let first = ordered_streams[0].clone();
        let requested_codec = match codec_pref {
            BiliVideoCodecPref::Auto => first.codec,
            BiliVideoCodecPref::Av1 => BiliVideoCodec::Av1,
            BiliVideoCodecPref::Hevc => BiliVideoCodec::Hevc,
            BiliVideoCodecPref::Avc => BiliVideoCodec::Avc,
        };
        let label = if first.quality_label.is_empty() {
            format!("正在切换至 {}…", first.codec.short_label())
        } else {
            format!(
                "正在切换至 {} · {}…",
                first.quality_label,
                first.codec.short_label()
            )
        };
        let switch_id = self.switch_counter.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut st) = self.shared.0.lock() {
            if st.clock.active && st.clock.session_id == active_sess {
                st.switching_label = Some(label);
                st.pending_switch = None;
            } else {
                return;
            }
        }
        self.ensure_worker_started();
        wake_ui(self.wake_hwnd.load(Ordering::Acquire));

        let rt_handle = rt.handle().clone();
        let shared = Arc::clone(&self.shared);
        let wake = Arc::clone(&self.wake_hwnd);
        let bvid = meta.bvid;
        let cid = meta.cid;
        let referer = meta.referer;

        abort_inflight_download(&self.inflight_switch);
        let handle = rt_handle.spawn({
            let rt_clone = rt_handle.clone();
            async move {
                let mut idx = 0usize;
                while idx < ordered_streams.len() {
                    if !is_session_active(&shared, active_sess) {
                        return;
                    }
                    let stream = &ordered_streams[idx];
                    if let Ok(mut seeded) =
                        probe_and_seed_video_stream(&referer, stream, active_sess, &shared, &wake)
                            .await
                    {
                        seeded.renew = renew_links_of(&bvid, cid, stream);
                        let paused_flag = match shared.0.lock() {
                            Ok(st) if st.clock.active && st.clock.session_id == active_sess => {
                                Arc::clone(&st.proxy_paused)
                            }
                            _ => return,
                        };
                        let cdn_host = seeded
                            .urls
                            .get(seeded.active_idx)
                            .or_else(|| seeded.urls.first())
                            .map(|u| extract_url_host(u))
                            .unwrap_or_default();
                        if let Ok(proxy) = VideoRangeProxy::start(&rt_clone, seeded, paused_flag) {
                            let local_url = proxy.local_url().to_string();
                            let mut old_pending: Option<PendingSeamlessSwitch> = None;
                            if let Ok(mut st) = shared.0.lock() {
                                if st.clock.active && st.clock.session_id == active_sess {
                                    old_pending = st.pending_switch.replace(PendingSeamlessSwitch {
                                        session_id: active_sess,
                                        switch_id,
                                        stream_idx: idx,
                                        ordered_streams: ordered_streams.clone(),
                                        source: VideoMediaSource::HttpStream(local_url),
                                        proxy,
                                        codec: stream.codec,
                                        codecs: stream.codecs.clone(),
                                        width: stream.width,
                                        height: stream.height,
                                        bandwidth_bps: stream.bandwidth,
                                        frame_rate: stream.frame_rate.clone(),
                                        cdn_host,
                                        requested_codec,
                                        referer: referer.clone(),
                                        bvid: bvid.clone(),
                                        cid,
                                    });
                                    shared.1.notify_all();
                                }
                            }
                            drop(old_pending);
                            wake_ui(wake.load(Ordering::Acquire));
                            return;
                        }
                    }
                    idx += 1;
                }
                if let Ok(mut st) = shared.0.lock() {
                    if st.clock.active && st.clock.session_id == active_sess {
                        st.switching_label = None;
                    }
                }
                wake_ui(wake.load(Ordering::Acquire));
            }
        });
        if let Ok(mut slot) = self.inflight_switch.lock() {
            *slot = Some(handle.abort_handle());
        }
    }

    /// Sets the `Resolving` status while playurl metadata is being fetched asynchronously.
    pub fn mark_resolving(&self) {
        self.stop();
        self.ensure_worker_started();
        if let Ok(mut st) = self.shared.0.lock() {
            st.clock.active = true;
            st.status = Some(BiliVideoStatus::Resolving);
            st.sync_signals();
            self.shared.1.notify_all();
        }
    }

    /// Marks the current video session unavailable with a user-facing message.
    pub fn mark_unavailable(&self, reason: String) {
        self.stop();
        if let Ok(mut st) = self.shared.0.lock() {
            st.status = Some(BiliVideoStatus::Unavailable(reason));
            st.sync_signals();
        }
    }

    /// Updates the decoder's audio synchronization clock from the UI / `native_player` state.
    pub fn sync_audio_clock(&self, position_sec: f64, is_playing: bool, seeked: bool) {
        if !self.is_active() {
            return;
        }
        if let Ok(mut st) = self.shared.0.lock() {
            if !st.clock.active {
                return;
            }
            let pos = if position_sec.is_finite() {
                position_sec.max(0.0)
            } else {
                0.0
            };
            let jumped = seeked || (pos - st.clock.position_sec).abs() > SEEK_RESYNC_THRESHOLD_SEC;
            let state_changed = st.clock.is_playing != is_playing;
            st.clock.position_sec = pos;
            st.clock.is_playing = is_playing;
            if jumped {
                st.clock.seek_epoch = st.clock.seek_epoch.wrapping_add(1);
            }
            let cold_start_need_blocks = st
                .proxy
                .as_ref()
                .is_some_and(|p| !p.has_cold_start_buffer());
            let seek_pending = st.clock.seek_epoch != st.completed_seek_epoch
                || st.latest_frame.is_none()
                || cold_start_need_blocks;
            st.proxy_paused
                .store(!is_playing && !seek_pending, Ordering::Release);
            if jumped || state_changed {
                self.shared.1.notify_all();
            }
        }
    }

    /// Returns the latest decoded video frame (if available).
    pub fn latest_frame(&self) -> Option<DecodedVideoFrame> {
        self.shared.0.lock().ok()?.latest_frame.clone()
    }

    /// Returns the current video buffering/playback status.
    pub fn status(&self) -> BiliVideoStatus {
        self.shared
            .0
            .lock()
            .ok()
            .and_then(|st| st.status.clone())
            .unwrap_or(BiliVideoStatus::Idle)
    }

    /// Returns `true` when video playback or buffering is currently active (lock-free).
    pub fn is_active(&self) -> bool {
        self.signals.is_active.load(Ordering::Acquire)
    }

    /// Returns the active session ID if a video session is currently active, else `0`.
    pub fn active_session_id(&self) -> u64 {
        self.shared
            .0
            .lock()
            .map(|st| if st.clock.active { st.clock.session_id } else { 0 })
            .unwrap_or(0)
    }

    /// Returns `true` while the active video session is still resolving playurl metadata or
    /// actively probing/buffering streams.
    pub fn is_actively_probing_or_buffering(&self) -> bool {
        self.shared
            .0
            .lock()
            .map(|st| {
                st.clock.active
                    && matches!(
                        st.status,
                        Some(BiliVideoStatus::Resolving | BiliVideoStatus::Buffering { .. })
                    )
            })
            .unwrap_or(false)
    }

    /// Returns current `(width, height)` video dimensions without locking or string allocation.
    pub fn video_dims(&self) -> (u32, u32) {
        self.signals.load_dims()
    }

    /// Single-lock snapshot for the UI render thread returning
    /// `(status, latest_frame, switching_label, has_frame, is_loading_or_seeking)`.
    pub fn ui_frame_snapshot(
        &self,
    ) -> (
        BiliVideoStatus,
        Option<DecodedVideoFrame>,
        Option<String>,
        bool,
        bool,
    ) {
        let Ok(st) = self.shared.0.lock() else {
            return (BiliVideoStatus::Idle, None, None, false, false);
        };
        let status = st.status.clone().unwrap_or(BiliVideoStatus::Idle);
        let latest_frame = st.latest_frame.clone();
        let has_frame = latest_frame.is_some();
        let settled = st.clock.active
            && matches!(status, BiliVideoStatus::Playing { .. })
            && has_frame
            && st.clock.seek_epoch == st.completed_seek_epoch;
        let is_loading_or_seeking = st.clock.active
            && !settled
            && !matches!(status, BiliVideoStatus::Unavailable(_));
        (
            status,
            latest_frame,
            st.switching_label.clone(),
            has_frame,
            is_loading_or_seeking,
        )
    }

    /// Returns `true` when at least one decoded video frame is ready to keep displaying.
    pub fn has_frame(&self) -> bool {
        self.shared
            .0
            .lock()
            .map(|st| st.latest_frame.is_some())
            .unwrap_or(false)
    }

    /// Test-only helper to inject a synthetic decoded BGRA frame and transition status to `Playing`
    /// so offline UI tests can verify startup A/V sync gating, ambient glow, and aspect layouts.
    #[cfg(test)]
    pub fn inject_test_frame(&self, width: u32, height: u32, bgra: Vec<u8>) {
        if let Ok(mut st) = self.shared.0.lock() {
            let seq = st
                .latest_frame
                .as_ref()
                .map_or(1, |f| f.frame_seq.wrapping_add(1));
            st.clock.active = true;
            st.completed_seek_epoch = st.clock.seek_epoch;
            st.latest_frame = Some(DecodedVideoFrame::from_bgra(
                width,
                height,
                st.clock.position_sec,
                seq,
                Arc::new(bgra),
            ));
            st.decoded_frames = seq;
            st.status = Some(BiliVideoStatus::Playing {
                width,
                height,
                codecs: "hev1.1.6.L120.90".to_string(),
                codec: BiliVideoCodec::Hevc,
                backend: BiliDecodeBackend::MediaFoundationHardware,
                fallback_note: None,
            });
            st.sync_signals();
        }
    }

    /// Returns `true` when a decoded frame for the latest seek epoch is loaded and playing.
    pub fn is_seek_settled(&self) -> bool {
        self.shared
            .0
            .lock()
            .map(|st| {
                st.clock.active
                    && matches!(st.status, Some(BiliVideoStatus::Playing { .. }))
                    && st.latest_frame.is_some()
                    && st.clock.seek_epoch == st.completed_seek_epoch
            })
            .unwrap_or(false)
    }

    /// Returns `true` when video stream is active and still resolving, buffering, or seeking.
    pub fn is_loading_or_seeking(&self) -> bool {
        self.shared
            .0
            .lock()
            .map(|st| {
                let settled = st.clock.active
                    && matches!(st.status, Some(BiliVideoStatus::Playing { .. }))
                    && st.latest_frame.is_some()
                    && st.clock.seek_epoch == st.completed_seek_epoch;
                st.clock.active
                    && !settled
                    && !matches!(st.status, Some(BiliVideoStatus::Unavailable(_)))
            })
            .unwrap_or(false)
    }

    #[cfg(test)]
    pub fn test_configure_seek_state(
        &self,
        active: bool,
        status: BiliVideoStatus,
        with_frame: bool,
        seek_settled: bool,
    ) {
        if let Ok(mut st) = self.shared.0.lock() {
            st.clock.active = active;
            st.status = Some(status);
            st.latest_frame =
                with_frame.then(|| DecodedVideoFrame::from_bgra(2, 2, 0.0, 1, Arc::new(vec![0; 16])));
            if seek_settled {
                st.completed_seek_epoch = st.clock.seek_epoch;
            } else {
                st.clock.seek_epoch = st.clock.seek_epoch.wrapping_add(1);
            }
            st.proxy_paused
                .store(!st.clock.is_playing && seek_settled && with_frame, Ordering::Release);
            st.sync_signals();
        }
    }

    #[cfg(test)]
    pub fn test_is_proxy_paused(&self) -> bool {
        self.shared
            .0
            .lock()
            .map(|st| st.proxy_paused.load(Ordering::Acquire))
            .unwrap_or(true)
    }

    /// Returns the transient status label while a background resolution/codec switch is preparing.
    pub fn switching_label(&self) -> Option<String> {
        self.shared.0.lock().ok()?.switching_label.clone()
    }

    /// Monotonic sequence incremented each time a seamless stream switch swaps in a new frame (lock-free).
    pub fn switch_completed_seq(&self) -> u64 {
        self.signals.switch_seq.load(Ordering::Acquire)
    }

    /// Snapshot of live video decoding, sync, and streaming telemetry for "视频统计信息".
    pub fn stats(&self) -> BiliVideoStats {
        let Ok(st) = self.shared.0.lock() else {
            return BiliVideoStats::default();
        };
        let (bvid, cid) = st
            .session
            .as_ref()
            .map(|s| (s.bvid.clone(), s.cid))
            .unwrap_or_default();
        let (width, height, codecs, codec, backend, fallback_note) = match st.status.as_ref() {
            Some(BiliVideoStatus::Playing {
                width,
                height,
                codecs,
                codec,
                backend,
                fallback_note,
            }) => (
                *width,
                *height,
                codecs.clone(),
                *codec,
                *backend,
                fallback_note.clone(),
            ),
            _ => (
                st.clock.stream_width,
                st.clock.stream_height,
                st.clock.codecs.clone(),
                st.clock.codec,
                BiliDecodeBackend::MediaFoundationSoftware,
                None,
            ),
        };
        let (proxy_blocks_fetched, proxy_mirror_failures, proxy_total_bytes) = st
            .proxy
            .as_ref()
            .map(|p| {
                let total = p.stats.total_bytes.load(Ordering::Relaxed);
                (
                    p.stats.upstream_block_hits.load(Ordering::Relaxed),
                    p.stats.mirror_failures.load(Ordering::Relaxed),
                    (total > 0).then_some(total),
                )
            })
            .unwrap_or((0, 0, None));
        BiliVideoStats {
            bvid,
            cid,
            width,
            height,
            target_max_height: st.max_height,
            codecs,
            codec,
            backend,
            fallback_note,
            bandwidth_bps: st.bandwidth_bps,
            stream_fps: st.stream_fps.clone(),
            decoded_frames: st.decoded_frames,
            dropped_frames: st.dropped_frames,
            av_sync_ms: st.av_sync_ms,
            proxy_blocks_fetched,
            proxy_mirror_failures,
            proxy_total_bytes,
            cdn_host: st.cdn_host.clone(),
            switching_label: st.switching_label.clone(),
            switch_completed_seq: st.switch_completed_seq,
        }
    }

    /// Injects a deterministic synthetic frame (for offline tests & Direct2D visual proofs).
    pub fn inject_synthetic_frame_for_test(&self, frame: DecodedVideoFrame, codecs: &str) {
        let codec = BiliVideoCodec::from_dash(0, codecs);
        self.inject_synthetic_frame_with_meta_for_test(frame, codecs, codec, None);
    }

    /// Injects a deterministic synthetic frame with explicit codec and fallback note metadata.
    pub fn inject_synthetic_frame_with_meta_for_test(
        &self,
        frame: DecodedVideoFrame,
        codecs: &str,
        codec: BiliVideoCodec,
        fallback_note: Option<String>,
    ) {
        let old = if let Ok(mut st) = self.shared.0.lock() {
            st.clock.active = true;
            st.clock.codec = codec;
            st.clock.codecs = codecs.to_string();
            st.status = Some(BiliVideoStatus::Playing {
                width: frame.width,
                height: frame.height,
                codecs: codecs.to_string(),
                codec,
                backend: frame.backend,
                fallback_note,
            });
            let prev = st.latest_frame.replace(frame);
            st.sync_signals();
            prev
        } else {
            Some(frame)
        };
        drop(old);
    }
}

impl Drop for BiliVideoEngine {
    fn drop(&mut self) {
        self.cancel_portrait_preload(true);
        abort_inflight_download(&self.inflight_download);
        abort_inflight_download(&self.inflight_switch);
        let (old_frame, old_dxva, old_proxy) = if let Ok(mut st) = self.shared.0.lock() {
            st.clock.active = false;
            st.clock.shutdown = true;
            st.clock.source = None;
            st.session = None;
            st.proxy_paused.store(true, Ordering::Release);
            let frame = st.latest_frame.take();
            let dxva = st.dxva.take();
            let proxy = st.proxy.take();
            st.sync_signals();
            self.shared.1.notify_all();
            (frame, dxva, proxy)
        } else {
            (None, None, None)
        };
        drop(old_proxy);
        drop(old_frame);
        drop(old_dxva);
    }
}

fn abort_inflight_download(slot: &Arc<Mutex<Option<tokio::task::AbortHandle>>>) {
    if let Ok(mut dl) = slot.lock() {
        if let Some(h) = dl.take() {
            h.abort();
        }
    }
}

fn wake_ui(raw_hwnd: usize) {
    if raw_hwnd != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw_hwnd as *mut c_void)),
                crate::audio_viz::WM_APP_AUDIO_WAKE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

fn is_session_active(shared: &Arc<(Mutex<SharedVideoState>, Condvar)>, sess_id: u64) -> bool {
    shared
        .0
        .lock()
        .map(|st| st.clock.active && st.clock.session_id == sess_id)
        .unwrap_or(false)
}

fn has_latest_frame(shared: &Arc<(Mutex<SharedVideoState>, Condvar)>) -> bool {
    shared.0.lock().is_ok_and(|st| st.latest_frame.is_some())
}

/// The picture has reached the position of this seek, so the sound may go on.
fn mark_seek_completed(
    shared: &Arc<(Mutex<SharedVideoState>, Condvar)>,
    sess_id: u64,
    seek_epoch: u64,
) {
    if let Ok(mut st) = shared.0.lock() {
        if st.clock.active && st.clock.session_id == sess_id {
            st.completed_seek_epoch = st.completed_seek_epoch.max(seek_epoch);
        }
    }
}

fn publish_frame(
    shared: &Arc<(Mutex<SharedVideoState>, Condvar)>,
    wake_hwnd: &Arc<AtomicUsize>,
    sess_id: u64,
    frame: DecodedVideoFrame,
) {
    publish_frame_with_sync_delta(shared, wake_hwnd, sess_id, frame, None);
}

fn publish_frame_with_sync_delta(
    shared: &Arc<(Mutex<SharedVideoState>, Condvar)>,
    wake_hwnd: &Arc<AtomicUsize>,
    sess_id: u64,
    frame: DecodedVideoFrame,
    sync_delta_sec: Option<f64>,
) {
    let mut published = false;
    let dropped = if let Ok(mut st) = shared.0.lock() {
        if st.clock.active && st.clock.session_id == sess_id {
            published = true;
            st.decoded_frames = st.decoded_frames.saturating_add(1);
            let delta = sync_delta_sec.unwrap_or(frame.pts_sec - st.clock.position_sec);
            let sync_ms = (delta * 1000.0).round();
            if sync_ms.is_finite() {
                st.av_sync_ms = sync_ms.clamp(-99_999.0, 99_999.0) as i32;
            }
            let prev = st.latest_frame.replace(frame);
            st.sync_signals();
            prev
        } else {
            Some(frame)
        }
    } else {
        Some(frame)
    };
    drop(dropped);
    if published {
        wake_ui(wake_hwnd.load(Ordering::Acquire));
    }
}

// ============================================================================
// Bounded Temp Cache Downloader (Referer + Idle Timeout + Mirror Failover)
// ============================================================================

fn bili_video_cache_dir() -> PathBuf {
    std::env::temp_dir().join("am-light-bili-video")
}

/// Computes a collision-free cache filename encoding `bvid`, `cid`, `qn`, dimensions, `codec_id`,
/// and RFC `codecs` string so AV1 / H.265 / H.264 streams never overwrite one another.
pub fn cache_filename_for_stream(
    bvid: &str,
    cid: u64,
    qn: u32,
    width: u32,
    height: u32,
    codec_id: u32,
    codecs: &str,
) -> String {
    let mut h = DefaultHasher::new();
    bvid.hash(&mut h);
    cid.hash(&mut h);
    qn.hash(&mut h);
    width.hash(&mut h);
    height.hash(&mut h);
    codec_id.hash(&mut h);
    codecs.hash(&mut h);
    format!("bili_{:016x}.mp4", h.finish())
}

fn prune_temp_video_cache(dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, std::time::SystemTime)> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p != keep && p.extension().is_some_and(|ex| ex == "mp4" || ex == "part"))
        .map(|p| {
            let mtime = p
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (p, mtime)
        })
        .collect();
    files.sort_by(|a, b| b.1.cmp(&a.1));
    for (p, _) in files
        .into_iter()
        .skip(MAX_TEMP_VIDEO_FILES.saturating_sub(1))
    {
        let _ = std::fs::remove_file(p);
    }
}

#[derive(Default)]
struct VideoProxyStats {
    upstream_block_hits: AtomicUsize,
    mirror_failures: AtomicUsize,
    total_bytes: AtomicU64,
    cached_blocks: AtomicUsize,
    /// The last block the decoder asked for could not be had, so a read error is not its fault.
    upstream_lost: AtomicBool,
}

/// Asks for new links to the same stream; the signed ones stop working after about two hours.
type RenewLinks = Arc<
    dyn Fn() -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<Vec<String>, String>> + Send>,
        > + Send
        + Sync,
>;

fn renew_links_of(bvid: &str, cid: u64, stream: &BiliDashVideoStream) -> Option<RenewLinks> {
    if bvid.is_empty() || cid == 0 {
        return None;
    }
    let (bvid, qn, codec) = (bvid.to_string(), stream.qn, stream.codec);
    Some(Arc::new(move || {
        let bvid = bvid.clone();
        Box::pin(async move {
            crate::bilibili_api::renew_dash_video_urls(
                &bvid,
                cid,
                qn,
                codec,
                crate::app_ui::active_bili_cookie().as_deref(),
                crate::app_ui::active_bili_cdn_pref(),
            )
            .await
        })
    }))
}

struct SeededVideoStream {
    urls: Vec<String>,
    active_idx: usize,
    referer: String,
    total_len: Option<u64>,
    accepts_ranges: bool,
    bandwidth_bps: u64,
    initial_blocks: Vec<(u64, Arc<Vec<u8>>)>,
    renew: Option<RenewLinks>,
}

// ============================================================================
// Bounded 2-Slot Portrait Vertical Swipe Preloader (`<= 4 MiB` total RAM, 0 VRAM/disk)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
struct PortraitPreloadKey {
    track_id: String,
    max_height: u32,
    codec_pref: BiliVideoCodecPref,
    cdn_pref: BilibiliCdnPref,
    cookie_fp: u64,
}

struct PreloadedPortraitEntry {
    key: PortraitPreloadKey,
    meta: BiliVideoAndDanmakuMeta,
    ordered_streams: Vec<BiliDashVideoStream>,
    selected_stream_idx: usize,
    seeded_video: SeededVideoStream,
    stored_at: Instant,
}

struct PortraitPreloadCache {
    slots: VecDeque<PreloadedPortraitEntry>,
}

impl PortraitPreloadCache {
    fn new() -> Self {
        Self {
            slots: VecDeque::with_capacity(PORTRAIT_PRELOAD_MAX_SLOTS),
        }
    }

    fn is_entry_expired(entry: &PreloadedPortraitEntry, now: Instant) -> bool {
        if now.saturating_duration_since(entry.stored_at) >= PORTRAIT_PRELOAD_TTL {
            return true;
        }
        entry
            .seeded_video
            .urls
            .get(entry.seeded_video.active_idx)
            .or_else(|| entry.seeded_video.urls.first())
            .is_some_and(|u| {
                crate::bilibili_api::is_stream_url_expiring(
                    u,
                    PORTRAIT_PRELOAD_URL_EXPIRY_MARGIN_SECS,
                )
            })
    }

    fn purge_expired(&mut self, now: Instant) {
        self.slots.retain(|e| !Self::is_entry_expired(e, now));
    }

    fn touch_if_fresh(&mut self, key: &PortraitPreloadKey, now: Instant) -> bool {
        self.purge_expired(now);
        let Some(pos) = self.slots.iter().position(|e| &e.key == key) else {
            return false;
        };
        if let Some(entry) = self.slots.remove(pos) {
            self.slots.push_back(entry);
        }
        true
    }

    fn insert(&mut self, entry: PreloadedPortraitEntry, now: Instant) {
        self.purge_expired(now);
        if Self::is_entry_expired(&entry, now) {
            return;
        }
        self.slots.retain(|e| e.key != entry.key);
        while self.slots.len() >= PORTRAIT_PRELOAD_MAX_SLOTS {
            self.slots.pop_front();
        }
        self.slots.push_back(entry);
    }

    fn take(&mut self, key: &PortraitPreloadKey, now: Instant) -> Option<PreloadedPortraitEntry> {
        self.purge_expired(now);
        let pos = self.slots.iter().position(|e| &e.key == key)?;
        self.slots.remove(pos)
    }

    fn clear(&mut self) {
        self.slots.clear();
    }

    fn len(&mut self, now: Instant) -> usize {
        self.purge_expired(now);
        self.slots.len()
    }
}

struct BiliPortraitPreloader {
    gen: AtomicU64,
    inflight: Mutex<Option<tokio::task::AbortHandle>>,
    cache: Mutex<PortraitPreloadCache>,
}

impl BiliPortraitPreloader {
    fn new() -> Self {
        Self {
            gen: AtomicU64::new(0),
            inflight: Mutex::new(None),
            cache: Mutex::new(PortraitPreloadCache::new()),
        }
    }

    fn begin_new_generation(&self) -> u64 {
        let next = self.gen.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut slot) = self.inflight.lock() {
            if let Some(prev) = slot.take() {
                prev.abort();
            }
        }
        next
    }

    fn store_inflight(&self, expected_gen: u64, abort: tokio::task::AbortHandle) {
        if let Ok(mut slot) = self.inflight.lock() {
            if self.gen.load(Ordering::Acquire) == expected_gen {
                if let Some(prev) = slot.replace(abort) {
                    prev.abort();
                }
            } else {
                abort.abort();
            }
        } else {
            abort.abort();
        }
    }

    fn touch_if_fresh(&self, key: &PortraitPreloadKey) -> bool {
        self.cache
            .lock()
            .map(|mut c| c.touch_if_fresh(key, Instant::now()))
            .unwrap_or(false)
    }

    fn insert(&self, entry: PreloadedPortraitEntry) {
        if let Ok(mut c) = self.cache.lock() {
            c.insert(entry, Instant::now());
        }
    }

    fn take(&self, key: &PortraitPreloadKey) -> Option<PreloadedPortraitEntry> {
        let mut c = self.cache.lock().ok()?;
        c.take(key, Instant::now())
    }

    fn cancel(&self, clear_cache: bool) {
        self.gen.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut slot) = self.inflight.lock() {
            if let Some(prev) = slot.take() {
                prev.abort();
            }
        }
        if clear_cache {
            if let Ok(mut c) = self.cache.lock() {
                c.clear();
            }
            crate::native_player::clear_preloaded_bili_audio();
        }
    }

    fn cache_len(&self) -> usize {
        self.cache
            .lock()
            .map(|mut c| c.len(Instant::now()))
            .unwrap_or(0)
    }
}

fn collect_video_stream_candidates(meta: &BiliVideoAndDanmakuMeta) -> Vec<BiliDashVideoStream> {
    let mut candidates: Vec<BiliDashVideoStream> = meta
        .stream_candidates
        .iter()
        .filter(|s| !s.urls.is_empty())
        .cloned()
        .collect();
    if candidates.is_empty() && !meta.video_urls.is_empty() {
        let quality_label = if meta.height > 0 {
            format!("{}P", video_short_side(meta.width, meta.height))
        } else {
            format!("{}", meta.qn)
        };
        candidates.push(BiliDashVideoStream {
            qn: meta.qn,
            quality_label,
            width: meta.width,
            height: meta.height,
            frame_rate: String::new(),
            bandwidth: 0,
            codec: meta.codec,
            codec_id: meta.codec.codecid(),
            codecs: meta.codecs.clone(),
            urls: meta.video_urls.clone(),
        });
    }
    candidates
}

async fn prefetch_portrait_video_blocks(
    meta: &BiliVideoAndDanmakuMeta,
    ordered_streams: &[BiliDashVideoStream],
    gen_atomic: &AtomicU64,
    my_gen: u64,
) -> Result<(usize, SeededVideoStream), String> {
    let seed_range = format!("bytes=0-{}", PORTRAIT_PRELOAD_VIDEO_MAX_BYTES - 1);
    let mut last_err = "所有 B 站视频 CDN 节点均不可用".to_string();

    for (stream_idx, stream) in ordered_streams.iter().enumerate() {
        for (url_idx, url) in stream.urls.iter().enumerate() {
            if gen_atomic.load(Ordering::Acquire) != my_gen {
                return Err("已取消预加载".to_string());
            }
            let req = crate::http_client::browser_api()
                .get(url)
                .header("Referer", &meta.referer)
                .header("Origin", "https://www.bilibili.com")
                .header("Range", &seed_range)
                .timeout(Duration::from_secs(8));
            let mut resp = match tokio::time::timeout(Duration::from_secs(6), req.send()).await {
                Ok(Ok(r)) if r.status().is_success() => r,
                Ok(Ok(r)) => {
                    last_err = format!("预加载视频流返回 HTTP {}", r.status().as_u16());
                    continue;
                }
                Ok(Err(e)) => {
                    last_err = format!("预加载视频流失败: {e}");
                    continue;
                }
                Err(_) => {
                    last_err = "预加载视频流连接超时".to_string();
                    continue;
                }
            };

            let status = resp.status().as_u16();
            let accepts_ranges = status == 206;
            let header_total = if accepts_ranges {
                resp.headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_content_range_total)
            } else {
                resp.content_length().filter(|&n| n > 0)
            };

            if !accepts_ranges
                && header_total.is_some_and(|t| t > PORTRAIT_PRELOAD_VIDEO_MAX_BYTES)
            {
                last_err = "预加载视频节点不支持 Range 请求".to_string();
                continue;
            }

            let max_read = PORTRAIT_PRELOAD_VIDEO_MAX_BYTES as usize;
            let mut buf = Vec::with_capacity(max_read.min(VIDEO_PROXY_BLOCK_BYTES as usize * 2));
            let mut failed = false;
            while buf.len() < max_read {
                if gen_atomic.load(Ordering::Acquire) != my_gen {
                    return Err("已取消预加载".to_string());
                }
                match tokio::time::timeout(Duration::from_secs(6), resp.chunk()).await {
                    Ok(Ok(Some(chunk))) => {
                        crate::perf_monitor::record_net_rx(chunk.len() as u64);
                        let remaining = max_read - buf.len();
                        let take = chunk.len().min(remaining);
                        buf.extend_from_slice(&chunk[..take]);
                        if !accepts_ranges
                            && buf.len() >= max_read
                            && header_total.is_none_or(|t| t > PORTRAIT_PRELOAD_VIDEO_MAX_BYTES)
                        {
                            failed = true;
                            last_err = "预加载视频节点不支持 Range 请求".to_string();
                            break;
                        }
                    }
                    Ok(Ok(None)) => break,
                    Ok(Err(e)) => {
                        last_err = format!("读取预加载视频分片中断: {e}");
                        failed = true;
                        break;
                    }
                    Err(_) => {
                        last_err = "读取预加载视频分片超时".to_string();
                        failed = true;
                        break;
                    }
                }
            }

            let min_seed = if header_total.is_some_and(|t| t >= 256 && (buf.len() as u64) >= t) {
                256
            } else {
                4096
            };
            if failed || buf.len() < min_seed {
                continue;
            }

            let final_total = if accepts_ranges {
                header_total.or(if (buf.len() as u64) < PORTRAIT_PRELOAD_VIDEO_MAX_BYTES {
                    Some(buf.len() as u64)
                } else {
                    None
                })
            } else {
                Some(buf.len() as u64)
            };

            let mut initial_blocks = Vec::new();
            for (blk_i, chunk) in buf.chunks(VIDEO_PROXY_BLOCK_BYTES as usize).enumerate() {
                let blk_start = (blk_i as u64).saturating_mul(VIDEO_PROXY_BLOCK_BYTES);
                let is_full_block = chunk.len() == VIDEO_PROXY_BLOCK_BYTES as usize;
                let is_exact_eof_block = final_total
                    .is_some_and(|t| blk_start.saturating_add(chunk.len() as u64) >= t);
                if blk_i == 0 || is_full_block || is_exact_eof_block {
                    initial_blocks.push((blk_i as u64, Arc::new(chunk.to_vec())));
                }
            }
            if initial_blocks.is_empty() {
                continue;
            }

            return Ok((
                stream_idx,
                SeededVideoStream {
                    urls: stream.urls.clone(),
                    active_idx: url_idx,
                    referer: meta.referer.clone(),
                    total_len: final_total,
                    accepts_ranges,
                    bandwidth_bps: stream.bandwidth,
                    initial_blocks,
                    renew: renew_links_of(&meta.bvid, meta.cid, stream),
                },
            ));
        }
    }

    Err(last_err)
}

struct BlockCache {
    map: HashMap<u64, Arc<Vec<u8>>>,
    lru: VecDeque<u64>,
}

impl BlockCache {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            lru: VecDeque::new(),
        }
    }

    fn get(&mut self, block_idx: u64) -> Option<Arc<Vec<u8>>> {
        let val = self.map.get(&block_idx).cloned()?;
        self.touch_lru(block_idx);
        Some(val)
    }

    fn insert(&mut self, block_idx: u64, data: Arc<Vec<u8>>) -> Arc<Vec<u8>> {
        if self.map.contains_key(&block_idx) {
            self.map.insert(block_idx, Arc::clone(&data));
            self.touch_lru(block_idx);
            return data;
        }
        while self.lru.len() >= VIDEO_PROXY_RAM_BLOCKS {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            if oldest == 0 && !self.lru.is_empty() {
                // Keep block 0 (MP4 ftyp/moov header) pinned in RAM for fast reopens/seeks.
                self.lru.push_back(oldest);
                continue;
            }
            self.map.remove(&oldest);
        }
        self.lru.push_back(block_idx);
        self.map.insert(block_idx, Arc::clone(&data));
        data
    }

    fn touch_lru(&mut self, block_idx: u64) {
        if let Some(pos) = self.lru.iter().position(|&b| b == block_idx) {
            self.lru.remove(pos);
        }
        self.lru.push_back(block_idx);
    }
}

struct ProxyUpstreamState {
    urls: Vec<String>,
    active_url_idx: usize,
    referer: String,
    total_len: Option<u64>,
    accepts_ranges: bool,
    cache: BlockCache,
    inflight: HashMap<u64, Arc<tokio::sync::Notify>>,
    renew: Option<RenewLinks>,
    /// Block last handed to the decoder; reading ahead follows it, also across a seek.
    read_block: u64,
    ahead_blocks: u64,
    prefetch_tasks: usize,
}

impl ProxyUpstreamState {
    fn next_block_ahead(&self) -> Option<u64> {
        if !self.accepts_ranges {
            return None;
        }
        (self.read_block + 1..=self.read_block + self.ahead_blocks)
            .take_while(|b| {
                self.total_len
                    .is_none_or(|t| b.saturating_mul(VIDEO_PROXY_BLOCK_BYTES) < t)
            })
            .find(|b| !self.cache.map.contains_key(b) && !self.inflight.contains_key(b))
    }
}

/// Blocks to keep ready for a stream of `bandwidth_bps`.
fn read_ahead_blocks(bandwidth_bps: u64) -> u64 {
    let bytes = bandwidth_bps as f64 / 8.0 * VIDEO_PROXY_READ_AHEAD_SEC;
    ((bytes / VIDEO_PROXY_BLOCK_BYTES as f64).ceil() as u64)
        .clamp(VIDEO_PROXY_MIN_AHEAD_BLOCKS, VIDEO_PROXY_MAX_AHEAD_BLOCKS)
}

struct InflightGuard {
    state: Arc<tokio::sync::Mutex<ProxyUpstreamState>>,
    block_idx: u64,
    notify: Arc<tokio::sync::Notify>,
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.state.try_lock() {
            if guard
                .inflight
                .get(&self.block_idx)
                .is_some_and(|n| Arc::ptr_eq(n, &self.notify))
            {
                guard.inflight.remove(&self.block_idx);
            }
            self.notify.notify_waiters();
            return;
        }
        let state = Arc::clone(&self.state);
        let block_idx = self.block_idx;
        let notify = Arc::clone(&self.notify);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut guard = state.lock().await;
                if guard
                    .inflight
                    .get(&block_idx)
                    .is_some_and(|n| Arc::ptr_eq(n, &notify))
                {
                    guard.inflight.remove(&block_idx);
                }
                notify.notify_waiters();
            });
        } else {
            self.notify.notify_waiters();
        }
    }
}

struct VideoRangeProxy {
    local_url: String,
    stop: Arc<AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
    accept_abort: tokio::task::AbortHandle,
    #[allow(dead_code)]
    stats: Arc<VideoProxyStats>,
}

impl VideoRangeProxy {
    fn start(
        rt: &tokio::runtime::Handle,
        seeded: SeededVideoStream,
        paused: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("绑定本地流媒体代理端口失败: {e}"))?;
        std_listener
            .set_nonblocking(true)
            .map_err(|e| format!("配置流媒体代理套接字失败: {e}"))?;
        let local_addr = std_listener
            .local_addr()
            .map_err(|e| format!("读取流媒体代理端口失败: {e}"))?;
        let _guard = rt.enter();
        let listener = tokio::net::TcpListener::from_std(std_listener)
            .map_err(|e| format!("创建异步流媒体代理监听器失败: {e}"))?;
        let local_url = format!("http://127.0.0.1:{}/video.mp4", local_addr.port());

        let mut cache = BlockCache::new();
        for (idx, bytes) in seeded.initial_blocks {
            // A block cut off in transit would leave a hole the decoder can never read past.
            let start = idx.saturating_mul(VIDEO_PROXY_BLOCK_BYTES);
            let whole = seeded
                .total_len
                .map_or(VIDEO_PROXY_BLOCK_BYTES, |t| t.saturating_sub(start))
                .min(VIDEO_PROXY_BLOCK_BYTES);
            if !seeded.accepts_ranges || bytes.len() as u64 >= whole {
                cache.insert(idx, bytes);
            }
        }
        let initial_cached_blocks = cache.map.len();
        let seed_accepts_ranges = seeded.accepts_ranges;
        let seed_total_len = seeded.total_len;

        let state = Arc::new(tokio::sync::Mutex::new(ProxyUpstreamState {
            urls: seeded.urls,
            active_url_idx: seeded.active_idx,
            referer: seeded.referer,
            total_len: seed_total_len,
            accepts_ranges: seed_accepts_ranges,
            cache,
            inflight: HashMap::new(),
            renew: seeded.renew,
            read_block: 0,
            ahead_blocks: read_ahead_blocks(seeded.bandwidth_bps),
            prefetch_tasks: 0,
        }));

        let stop = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(tokio::sync::Notify::new());
        let stats = Arc::new(VideoProxyStats::default());
        stats
            .total_bytes
            .store(seed_total_len.unwrap_or(0), Ordering::Relaxed);
        stats
            .cached_blocks
            .store(initial_cached_blocks, Ordering::Release);

        // Read ahead immediately on cold start when only block 0 was seeded so TCP slow-start
        // never stalls `ReadSample` during the first 1-3 seconds.
        if seed_accepts_ranges
            && initial_cached_blocks < 2
            && seed_total_len.is_none_or(|t| VIDEO_PROXY_BLOCK_BYTES < t)
        {
            spawn_read_ahead(
                rt,
                &state,
                0,
                &paused,
                &stop,
                &notify,
                &stats,
            );
        }

        let stop_accept = Arc::clone(&stop);
        let notify_accept = Arc::clone(&notify);
        let state_accept = Arc::clone(&state);
        let stats_accept = Arc::clone(&stats);
        let rt_accept = rt.clone();

        let accept_task = rt.spawn(async move {
            loop {
                let accepted = tokio::select! {
                    biased;
                    _ = wait_proxy_stop(&stop_accept, &notify_accept) => break,
                    res = listener.accept() => res,
                };
                let Ok((stream, _)) = accepted else {
                    break;
                };
                let _ = stream.set_nodelay(true);
                let state_conn = Arc::clone(&state_accept);
                let paused_conn = Arc::clone(&paused);
                let stop_conn = Arc::clone(&stop_accept);
                let notify_conn = Arc::clone(&notify_accept);
                let stats_conn = Arc::clone(&stats_accept);
                let rt_conn = rt_accept.clone();
                rt_accept.spawn(async move {
                    serve_proxy_connection(
                        stream,
                        state_conn,
                        paused_conn,
                        stop_conn,
                        notify_conn,
                        stats_conn,
                        rt_conn,
                    )
                    .await;
                });
            }
        });

        Ok(Self {
            local_url,
            stop,
            notify,
            accept_abort: accept_task.abort_handle(),
            stats,
        })
    }

    fn local_url(&self) -> &str {
        &self.local_url
    }

    fn has_cold_start_buffer(&self) -> bool {
        let total = self.stats.total_bytes.load(Ordering::Acquire);
        let cached = self.stats.cached_blocks.load(Ordering::Acquire);
        if total > 0 && total <= VIDEO_PROXY_BLOCK_BYTES {
            cached >= 1
        } else {
            cached >= 2
        }
    }
}

impl Drop for VideoRangeProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.notify.notify_waiters();
        self.accept_abort.abort();
    }
}

async fn wait_proxy_stop(stop: &AtomicBool, notify: &tokio::sync::Notify) {
    loop {
        // Created before the check: a stop in between still wakes it.
        let stopped = notify.notified();
        if stop.load(Ordering::Acquire) {
            return;
        }
        stopped.await;
    }
}

fn parse_content_range_total(header_val: &str) -> Option<u64> {
    let slash = header_val.rfind('/')?;
    let total_str = header_val[slash + 1..].trim();
    if total_str == "*" {
        return None;
    }
    total_str.parse::<u64>().ok().filter(|&n| n > 0)
}

#[derive(Debug, PartialEq, Eq)]
enum ParsedHttpRange {
    None,
    Satisfiable(u64, u64),
    Unsatisfiable,
}

fn parse_http_byte_range(header_val: &str, total_len: Option<u64>) -> ParsedHttpRange {
    let trimmed = header_val.trim();
    let Some(spec) = trimmed
        .strip_prefix("bytes=")
        .or_else(|| trimmed.strip_prefix("BYTES="))
    else {
        return ParsedHttpRange::None;
    };
    let first = spec.split(',').next().unwrap_or("").trim();
    let Some((start_s, end_s)) = first.split_once('-') else {
        return ParsedHttpRange::Unsatisfiable;
    };
    let start_s = start_s.trim();
    let end_s = end_s.trim();

    if start_s.is_empty() {
        let Ok(suffix) = end_s.parse::<u64>() else {
            return ParsedHttpRange::Unsatisfiable;
        };
        if suffix == 0 {
            return ParsedHttpRange::Unsatisfiable;
        }
        let Some(total) = total_len.filter(|&t| t > 0) else {
            return ParsedHttpRange::None;
        };
        let start = total.saturating_sub(suffix);
        return ParsedHttpRange::Satisfiable(start, total - 1);
    }

    let Ok(start) = start_s.parse::<u64>() else {
        return ParsedHttpRange::Unsatisfiable;
    };
    let requested_end = if end_s.is_empty() {
        None
    } else if let Ok(v) = end_s.parse::<u64>() {
        Some(v)
    } else {
        return ParsedHttpRange::Unsatisfiable;
    };

    if let Some(total) = total_len {
        if total == 0 || start >= total {
            return ParsedHttpRange::Unsatisfiable;
        }
        let clamped_end = requested_end
            .unwrap_or(total - 1)
            .min(total - 1);
        if clamped_end < start {
            return ParsedHttpRange::Unsatisfiable;
        }
        ParsedHttpRange::Satisfiable(start, clamped_end)
    } else if let Some(end) = requested_end {
        if end < start {
            return ParsedHttpRange::Unsatisfiable;
        }
        ParsedHttpRange::Satisfiable(start, end)
    } else {
        ParsedHttpRange::None
    }
}

async fn read_http_request_head(
    stream: &mut tokio::net::TcpStream,
    stop: &AtomicBool,
    notify: &tokio::sync::Notify,
) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos + 4]).into_owned();
            return Some(head);
        }
        if buf.len() >= 16 * 1024 {
            return None;
        }
        let read_fut = tokio::time::timeout(VIDEO_PROXY_KEEPALIVE_TIMEOUT, stream.read(&mut tmp));
        let res = tokio::select! {
            biased;
            _ = wait_proxy_stop(stop, notify) => return None,
            r = read_fut => r,
        };
        match res {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return None,
            Ok(Ok(n)) => buf.extend_from_slice(&tmp[..n]),
        }
    }
}

async fn write_all_cancelable(
    stream: &mut tokio::net::TcpStream,
    bytes: &[u8],
    stop: &AtomicBool,
    notify: &tokio::sync::Notify,
) -> bool {
    let res = tokio::select! {
        biased;
        _ = wait_proxy_stop(stop, notify) => return false,
        r = tokio::time::timeout(VIDEO_PROXY_CHUNK_IDLE_TIMEOUT, stream.write_all(bytes)) => r,
    };
    matches!(res, Ok(Ok(())))
}

struct BlockFetchError {
    /// A mirror answered but refused the link, which is what an expired one looks like.
    refused: bool,
    msg: String,
}

impl BlockFetchError {
    fn stopped() -> Self {
        Self {
            refused: false,
            msg: "视频流代理已停止".to_string(),
        }
    }
}

async fn fetch_block_from_mirrors(
    urls: &[String],
    start_idx: usize,
    referer: &str,
    block_idx: u64,
    total_len: Option<u64>,
    accepts_ranges: bool,
    stop: &AtomicBool,
    notify: &tokio::sync::Notify,
    stats: &VideoProxyStats,
) -> Result<(usize, Arc<Vec<u8>>, Option<u64>), BlockFetchError> {
    if !accepts_ranges {
        return Err(BlockFetchError {
            refused: false,
            msg: "上游视频节点不支持随机分片范围请求".to_string(),
        });
    }
    let start_byte = block_idx.saturating_mul(VIDEO_PROXY_BLOCK_BYTES);
    let mut end_byte = start_byte.saturating_add(VIDEO_PROXY_BLOCK_BYTES - 1);
    if let Some(total) = total_len {
        if start_byte >= total {
            return Ok((start_idx, Arc::new(Vec::new()), Some(total)));
        }
        end_byte = end_byte.min(total - 1);
    }

    let range_hdr = format!("bytes={start_byte}-{end_byte}");
    let mut last_err = "所有 B 站视频 CDN 节点均不可用".to_string();
    let mut refused = false;

    for offset in 0..urls.len() {
        if stop.load(Ordering::Acquire) {
            return Err(BlockFetchError::stopped());
        }
        let url_idx = (start_idx + offset) % urls.len();
        let url = &urls[url_idx];
        let req = crate::http_client::browser_api()
            .get(url)
            .header("Referer", referer)
            .header("Origin", "https://www.bilibili.com")
            .header("Range", &range_hdr)
            .timeout(VIDEO_PROXY_CONNECT_TIMEOUT + VIDEO_PROXY_CHUNK_IDLE_TIMEOUT);

        let send_fut = tokio::time::timeout(VIDEO_PROXY_CONNECT_TIMEOUT, req.send());
        let resp_res = tokio::select! {
            biased;
            _ = wait_proxy_stop(stop, notify) => return Err(BlockFetchError::stopped()),
            r = send_fut => r,
        };
        let mut resp = match resp_res {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                stats.mirror_failures.fetch_add(1, Ordering::Relaxed);
                last_err = format!("请求视频分片失败: {e}");
                continue;
            }
            Err(_) => {
                stats.mirror_failures.fetch_add(1, Ordering::Relaxed);
                last_err = "连接视频 CDN 分片超时".to_string();
                continue;
            }
        };

        let status = resp.status();
        if status.as_u16() == 416 && total_len.is_none() {
            return Ok((url_idx, Arc::new(Vec::new()), total_len));
        }
        if !status.is_success() {
            stats.mirror_failures.fetch_add(1, Ordering::Relaxed);
            refused |= status.is_client_error();
            last_err = format!("视频 CDN 返回 HTTP {}", status.as_u16());
            continue;
        }
        if start_byte > 0 && status.as_u16() != 206 {
            stats.mirror_failures.fetch_add(1, Ordering::Relaxed);
            last_err = format!("视频 CDN 未响应 206 Range（HTTP {}）", status.as_u16());
            continue;
        }

        let discovered_total = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_range_total)
            .or(total_len);

        let last_byte = discovered_total.map_or(end_byte, |t| end_byte.min(t.saturating_sub(1)));
        let expected_len = (last_byte.saturating_sub(start_byte) + 1) as usize;
        let mut data = Vec::with_capacity(expected_len.min(VIDEO_PROXY_BLOCK_BYTES as usize));
        let mut chunk_failed = false;

        loop {
            let chunk_fut = tokio::time::timeout(VIDEO_PROXY_CHUNK_IDLE_TIMEOUT, resp.chunk());
            let chunk_res = tokio::select! {
                biased;
                _ = wait_proxy_stop(stop, notify) => return Err(BlockFetchError::stopped()),
                r = chunk_fut => r,
            };
            match chunk_res {
                Ok(Ok(Some(chunk))) => {
                    crate::perf_monitor::record_net_rx(chunk.len() as u64);
                    data.extend_from_slice(&chunk);
                    if status.as_u16() == 200 && data.len() > VIDEO_PROXY_BLOCK_BYTES as usize {
                        data.truncate(VIDEO_PROXY_BLOCK_BYTES as usize);
                        break;
                    }
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    stats.mirror_failures.fetch_add(1, Ordering::Relaxed);
                    last_err = format!("读取视频分片中断: {e}");
                    chunk_failed = true;
                    break;
                }
                Err(_) => {
                    stats.mirror_failures.fetch_add(1, Ordering::Relaxed);
                    last_err = "读取视频分片超时".to_string();
                    chunk_failed = true;
                    break;
                }
            }
        }

        if chunk_failed {
            continue;
        }
        if discovered_total.is_some() && data.len() < expected_len {
            // Kept, it would leave a hole the decoder can never read past.
            stats.mirror_failures.fetch_add(1, Ordering::Relaxed);
            last_err = "视频分片不完整".to_string();
            continue;
        }
        stats.upstream_block_hits.fetch_add(1, Ordering::Relaxed);
        return Ok((url_idx, Arc::new(data), discovered_total));
    }

    Err(BlockFetchError {
        refused,
        msg: last_err,
    })
}

/// Fetches a block, trying again while the network is away and with new links once the old ones are
/// refused. Reading ahead (`patient == false`) gives up at once: the block is asked for again when
/// the decoder gets there.
async fn fetch_block_with_retries(
    state: &Arc<tokio::sync::Mutex<ProxyUpstreamState>>,
    block_idx: u64,
    patient: bool,
    stop: &AtomicBool,
    notify: &tokio::sync::Notify,
    stats: &VideoProxyStats,
) -> Result<(usize, Arc<Vec<u8>>, Option<u64>), String> {
    let mut waits = VIDEO_PROXY_RETRY_WAITS_MS.iter();
    let mut may_renew = true;
    loop {
        let (urls, active_idx, referer, total_len, accepts_ranges, renew) = {
            let guard = state.lock().await;
            (
                guard.urls.clone(),
                guard.active_url_idx,
                guard.referer.clone(),
                guard.total_len,
                guard.accepts_ranges,
                guard.renew.clone(),
            )
        };
        let err = match fetch_block_from_mirrors(
            &urls,
            active_idx,
            &referer,
            block_idx,
            total_len,
            accepts_ranges,
            stop,
            notify,
            stats,
        )
        .await
        {
            Ok(v) => {
                if patient {
                    stats.upstream_lost.store(false, Ordering::Release);
                }
                return Ok(v);
            }
            Err(e) => e,
        };
        if !patient || !accepts_ranges || stop.load(Ordering::Acquire) {
            return Err(err.msg);
        }
        if let Some(renew) = renew.filter(|_| err.refused && may_renew) {
            let fresh = tokio::select! {
                biased;
                _ = wait_proxy_stop(stop, notify) => return Err(err.msg),
                r = renew() => r,
            };
            if let Ok(fresh) = fresh {
                may_renew = false;
                if !fresh.is_empty() {
                    let mut guard = state.lock().await;
                    guard.urls = fresh;
                    guard.active_url_idx = 0;
                    continue;
                }
            }
        }
        let Some(&wait_ms) = waits.next() else {
            stats.upstream_lost.store(true, Ordering::Release);
            return Err(err.msg);
        };
        tokio::select! {
            biased;
            _ = wait_proxy_stop(stop, notify) => return Err(err.msg),
            _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
        }
    }
}

async fn get_or_fetch_proxy_block(
    state: &Arc<tokio::sync::Mutex<ProxyUpstreamState>>,
    block_idx: u64,
    patient: bool,
    stop: &AtomicBool,
    notify: &tokio::sync::Notify,
    stats: &VideoProxyStats,
) -> Result<(Arc<Vec<u8>>, Option<u64>), String> {
    loop {
        if stop.load(Ordering::Acquire) {
            return Err("视频流代理已停止".to_string());
        }

        let (block_notify, is_ours) = {
            let mut guard = state.lock().await;
            if let Some(cached) = guard.cache.get(block_idx) {
                return Ok((cached, guard.total_len));
            }
            if let Some(total) = guard.total_len {
                if block_idx.saturating_mul(VIDEO_PROXY_BLOCK_BYTES) >= total {
                    return Ok((Arc::new(Vec::new()), Some(total)));
                }
            }
            if let Some(existing) = guard.inflight.get(&block_idx) {
                (Arc::clone(existing), false)
            } else {
                let n = Arc::new(tokio::sync::Notify::new());
                guard.inflight.insert(block_idx, Arc::clone(&n));
                (n, true)
            }
        };

        if !is_ours {
            let arrived = block_notify.notified();
            // It may have arrived between the look above and this wait, which would then never end.
            let still_loading = state
                .lock()
                .await
                .inflight
                .get(&block_idx)
                .is_some_and(|n| Arc::ptr_eq(n, &block_notify));
            if still_loading {
                tokio::select! {
                    biased;
                    _ = wait_proxy_stop(stop, notify) => return Err("视频流代理已停止".to_string()),
                    _ = arrived => {}
                }
            }
            continue;
        }

        let _inflight_guard = InflightGuard {
            state: Arc::clone(state),
            block_idx,
            notify: Arc::clone(&block_notify),
        };

        let (used_idx, data, discovered_total) =
            fetch_block_with_retries(state, block_idx, patient, stop, notify, stats).await?;

        let mut guard = state.lock().await;
        guard.active_url_idx = used_idx;
        if guard.total_len.is_none() {
            guard.total_len = discovered_total;
        }
        let stored = if !data.is_empty() {
            let s = guard.cache.insert(block_idx, Arc::clone(&data));
            stats
                .cached_blocks
                .store(guard.cache.map.len(), Ordering::Release);
            s
        } else {
            data
        };
        let out_total = guard.total_len;
        guard.inflight.remove(&block_idx);
        block_notify.notify_waiters();
        return Ok((stored, out_total));
    }
}

/// Notes that the decoder has got `read_block` and keeps the next blocks coming.
fn spawn_read_ahead(
    rt: &tokio::runtime::Handle,
    state: &Arc<tokio::sync::Mutex<ProxyUpstreamState>>,
    read_block: u64,
    paused: &Arc<AtomicBool>,
    stop: &Arc<AtomicBool>,
    notify: &Arc<tokio::sync::Notify>,
    stats: &Arc<VideoProxyStats>,
) {
    let state = Arc::clone(state);
    let paused = Arc::clone(paused);
    let stop = Arc::clone(stop);
    let notify = Arc::clone(notify);
    let stats = Arc::clone(stats);
    rt.spawn(async move {
        {
            let mut guard = state.lock().await;
            guard.read_block = read_block;
            if guard.prefetch_tasks >= VIDEO_PROXY_PREFETCH_TASKS {
                return;
            }
            guard.prefetch_tasks += 1;
        }
        loop {
            let next = if stop.load(Ordering::Acquire) || paused.load(Ordering::Acquire) {
                None
            } else {
                state.lock().await.next_block_ahead()
            };
            let fetched = match next {
                Some(block) => {
                    get_or_fetch_proxy_block(&state, block, false, &stop, &notify, &stats).await
                }
                None => break,
            };
            // Nothing comes behind the end of a stream whose length is unknown.
            if fetched.is_ok_and(|(data, _)| !data.is_empty()) {
                continue;
            }
            break;
        }
        state.lock().await.prefetch_tasks -= 1;
    });
}

async fn serve_proxy_connection(
    mut stream: tokio::net::TcpStream,
    state: Arc<tokio::sync::Mutex<ProxyUpstreamState>>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
    stats: Arc<VideoProxyStats>,
    rt: tokio::runtime::Handle,
) {
    loop {
        let Some(head) = read_http_request_head(&mut stream, &stop, &notify).await else {
            break;
        };
        let mut lines = head.lines();
        let req_line = lines.next().unwrap_or("");
        let mut parts = req_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let target = parts.next().unwrap_or("/");
        if method != "GET" && method != "HEAD" {
            let resp = b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = write_all_cancelable(&mut stream, resp, &stop, &notify).await;
            break;
        }
        let path_only = target.split('?').next().unwrap_or(target);
        if path_only != "/video.mp4" && path_only != "/" {
            let resp = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = write_all_cancelable(&mut stream, resp, &stop, &notify).await;
            break;
        }

        let mut range_header: Option<String> = None;
        let mut conn_close = false;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let k_low = k.trim().to_ascii_lowercase();
                if k_low == "range" {
                    range_header = Some(v.trim().to_string());
                } else if k_low == "connection" && v.trim().eq_ignore_ascii_case("close") {
                    conn_close = true;
                }
            }
        }

        let total_len = state.lock().await.total_len;
        let parsed_range = match range_header.as_deref() {
            Some(r) => parse_http_byte_range(r, total_len),
            None => ParsedHttpRange::None,
        };

        if matches!(parsed_range, ParsedHttpRange::Unsatisfiable) {
            let hdr = match total_len {
                Some(total) => format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nAccept-Ranges: bytes\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                ),
                None => "HTTP/1.1 416 Range Not Satisfiable\r\nAccept-Ranges: bytes\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
            };
            let _ = write_all_cancelable(&mut stream, hdr.as_bytes(), &stop, &notify).await;
            break;
        }

        let conn_hdr = if conn_close { "close" } else { "keep-alive" };
        let (is_partial, range_start, range_end_opt) = match parsed_range {
            ParsedHttpRange::Satisfiable(s, e) => (true, s, Some(e)),
            ParsedHttpRange::None => (false, 0, total_len.and_then(|t| t.checked_sub(1))),
            ParsedHttpRange::Unsatisfiable => unreachable!(),
        };

        let hdr = match (is_partial, range_end_opt, total_len) {
            (true, Some(end), Some(total)) => format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {range_start}-{end}/{total}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: {conn_hdr}\r\n\r\n",
                end - range_start + 1
            ),
            (true, Some(end), None) => format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {range_start}-{end}/*\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: {conn_hdr}\r\n\r\n",
                end - range_start + 1
            ),
            (false, Some(_), Some(total)) => format!(
                "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Length: {total}\r\nCache-Control: no-store\r\nConnection: {conn_hdr}\r\n\r\n"
            ),
            _ => "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n".to_string(),
        };

        if !write_all_cancelable(&mut stream, hdr.as_bytes(), &stop, &notify).await {
            break;
        }
        let close_after_unknown_len = range_end_opt.is_none();
        if method == "HEAD" {
            if conn_close || close_after_unknown_len {
                break;
            }
            continue;
        }

        let mut pos = range_start;
        let mut aborted = false;
        loop {
            if let Some(end) = range_end_opt {
                if pos > end {
                    break;
                }
            }
            let block_idx = pos / VIDEO_PROXY_BLOCK_BYTES;
            let block_off = (pos % VIDEO_PROXY_BLOCK_BYTES) as usize;

            let Ok((block_bytes, _)) =
                get_or_fetch_proxy_block(&state, block_idx, true, &stop, &notify, &stats).await
            else {
                aborted = true;
                break;
            };
            if block_bytes.is_empty() || block_off >= block_bytes.len() {
                // Less than the announced length: only closing tells the client.
                aborted = range_end_opt.is_some();
                break;
            }

            let avail = block_bytes.len() - block_off;
            let to_send = match range_end_opt {
                Some(end) => avail.min((end - pos + 1) as usize),
                None => avail,
            };
            if to_send == 0 {
                break;
            }

            if !write_all_cancelable(
                &mut stream,
                &block_bytes[block_off..block_off + to_send],
                &stop,
                &notify,
            )
            .await
            {
                aborted = true;
                break;
            }
            pos = pos.saturating_add(to_send as u64);

            spawn_read_ahead(&rt, &state, block_idx, &paused, &stop, &notify, &stats);
        }

        if aborted || conn_close || close_after_unknown_len {
            break;
        }
    }
}

async fn probe_and_seed_video_stream(
    referer: &str,
    stream: &BiliDashVideoStream,
    sess_id: u64,
    shared: &Arc<(Mutex<SharedVideoState>, Condvar)>,
    wake: &Arc<AtomicUsize>,
) -> Result<SeededVideoStream, String> {
    let mut last_err = "所有 B 站视频 CDN 节点均不可用".to_string();
    let codec_tag = stream.codec.short_label();
    let seed_range = format!("bytes=0-{}", VIDEO_SEED_BYTES - 1);

    for (idx, url) in stream.urls.iter().enumerate() {
        if !is_session_active(shared, sess_id) {
            return Err("已取消视频缓冲".to_string());
        }
        let req = crate::http_client::browser_api()
            .get(url)
            .header("Referer", referer)
            .header("Origin", "https://www.bilibili.com")
            .header("Range", &seed_range)
            .timeout(VIDEO_PROXY_CONNECT_TIMEOUT + VIDEO_PROXY_CHUNK_IDLE_TIMEOUT);
        let mut resp = match tokio::time::timeout(VIDEO_PROXY_CONNECT_TIMEOUT, req.send()).await {
            Ok(Ok(r)) if r.status().is_success() => r,
            Ok(Ok(r)) => {
                last_err = format!("B 站视频流返回 HTTP {}", r.status().as_u16());
                continue;
            }
            Ok(Err(e)) => {
                last_err = format!("连接 B 站视频流失败: {e}");
                continue;
            }
            Err(_) => {
                last_err = "连接 B 站视频流超时".to_string();
                continue;
            }
        };

        let status = resp.status().as_u16();
        let accepts_ranges = status == 206;
        let header_total = if accepts_ranges {
            resp.headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range_total)
        } else {
            resp.content_length().filter(|&n| n > 0)
        };

        if !accepts_ranges && header_total.is_some_and(|t| t > VIDEO_PROXY_MAX_NON_RANGE_BYTES) {
            last_err = "该视频节点不支持分片流式传输，正在尝试其他节点…".to_string();
            continue;
        }

        let max_read = if accepts_ranges {
            VIDEO_SEED_BYTES as usize
        } else {
            VIDEO_PROXY_MAX_NON_RANGE_BYTES as usize
        };
        let mut buf = Vec::with_capacity((max_read.min(VIDEO_SEED_BYTES as usize)).max(64 * 1024));
        let mut failed = false;

        while buf.len() < max_read {
            match tokio::time::timeout(VIDEO_PROXY_CHUNK_IDLE_TIMEOUT, resp.chunk()).await {
                Ok(Ok(Some(chunk))) => {
                    crate::perf_monitor::record_net_rx(chunk.len() as u64);
                    if !is_session_active(shared, sess_id) {
                        return Err("已取消视频缓冲".to_string());
                    }
                    let remaining = max_read - buf.len();
                    let take = chunk.len().min(remaining);
                    buf.extend_from_slice(&chunk[..take]);
                    if !accepts_ranges && buf.len() >= VIDEO_PROXY_MAX_NON_RANGE_BYTES as usize {
                        last_err = "该视频节点不支持分片流式传输".to_string();
                        failed = true;
                        break;
                    }
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    last_err = format!("读取视频流首包中断: {e}");
                    failed = true;
                    break;
                }
                Err(_) => {
                    last_err = "读取视频流首包超时".to_string();
                    failed = true;
                    break;
                }
            }
        }

        let min_seed = if header_total.is_some_and(|t| t >= 256 && (buf.len() as u64) >= t) {
            256
        } else {
            4096
        };
        if failed || buf.len() < min_seed {
            if !failed {
                last_err = "视频流首包数据过短".to_string();
            }
            continue;
        }

        if let Ok(mut st) = shared.0.lock() {
            if st.clock.active && st.clock.session_id == sess_id {
                st.status = Some(BiliVideoStatus::Buffering {
                    progress: Some(0.65),
                    label: format!("已缓冲 {codec_tag} 视频首帧数据，正在连接解码器…"),
                });
            }
        }
        wake_ui(wake.load(Ordering::Acquire));

        let final_total = if accepts_ranges {
            header_total.or(if (buf.len() as u64) < VIDEO_SEED_BYTES {
                Some(buf.len() as u64)
            } else {
                None
            })
        } else {
            Some(buf.len() as u64)
        };

        let mut initial_blocks = Vec::new();
        for (block_idx, chunk) in buf.chunks(VIDEO_PROXY_BLOCK_BYTES as usize).enumerate() {
            initial_blocks.push((block_idx as u64, Arc::new(chunk.to_vec())));
        }

        return Ok(SeededVideoStream {
            urls: stream.urls.clone(),
            active_idx: idx,
            referer: referer.to_string(),
            total_len: final_total,
            accepts_ranges,
            bandwidth_bps: stream.bandwidth,
            initial_blocks,
            renew: None,
        });
    }

    Err(last_err)
}

#[allow(clippy::too_many_arguments)]
fn spawn_stream_start(
    rt: &tokio::runtime::Handle,
    sess_id: u64,
    start_idx: usize,
    bvid: String,
    cid: u64,
    referer: String,
    ordered_streams: Vec<BiliDashVideoStream>,
    shared: Arc<(Mutex<SharedVideoState>, Condvar)>,
    wake: Arc<AtomicUsize>,
    inflight_download: &Arc<Mutex<Option<tokio::task::AbortHandle>>>,
) {
    let shared_for_check = Arc::clone(&shared);
    let rt_clone = rt.clone();
    let handle = rt.spawn(async move {
        let mut idx = start_idx;
        while idx < ordered_streams.len() {
            if !is_session_active(&shared, sess_id) {
                return;
            }
            let stream = &ordered_streams[idx];
            match probe_and_seed_video_stream(&referer, stream, sess_id, &shared, &wake).await {
                Ok(mut seeded) => {
                    seeded.renew = renew_links_of(&bvid, cid, stream);
                    let paused_flag = match shared.0.lock() {
                        Ok(st) if st.clock.active && st.clock.session_id == sess_id => {
                            Arc::clone(&st.proxy_paused)
                        }
                        _ => return,
                    };
                    match VideoRangeProxy::start(&rt_clone, seeded, paused_flag) {
                        Ok(proxy) => {
                            let local_url = proxy.local_url().to_string();
                            let mut old_proxy: Option<VideoRangeProxy> = None;
                            if let Ok(mut st) = shared.0.lock() {
                                if st.clock.active && st.clock.session_id == sess_id {
                                    st.clock.stream_idx = idx;
                                    st.clock.codec = stream.codec;
                                    st.clock.codecs = stream.codecs.clone();
                                    st.clock.stream_width = stream.width;
                                    st.clock.stream_height = stream.height;
                                    st.clock.source = Some(VideoMediaSource::HttpStream(local_url));
                                    old_proxy = st.proxy.replace(proxy);
                                    if let Some(ref mut sess) = st.session {
                                        if sess.session_id == sess_id {
                                            sess.current_stream_idx = idx;
                                        }
                                    }
                                    st.status = Some(BiliVideoStatus::Buffering {
                                        progress: Some(0.92),
                                        label: format!(
                                            "正在初始化 {} 流式解码器…",
                                            stream.codec.short_label()
                                        ),
                                    });
                                    st.sync_signals();
                                    shared.1.notify_all();
                                }
                            }
                            drop(old_proxy);
                            wake_ui(wake.load(Ordering::Acquire));
                            return;
                        }
                        Err(err) => {
                            let mut should_stop = false;
                            let mut dropped_frame: Option<DecodedVideoFrame> = None;
                            let mut old_proxy: Option<VideoRangeProxy> = None;
                            if let Ok(mut st) = shared.0.lock() {
                                if !st.clock.active || st.clock.session_id != sess_id {
                                    should_stop = true;
                                } else {
                                    old_proxy = st.proxy.take();
                                    if let Some(ref mut sess) = st.session {
                                        if sess.session_id == sess_id {
                                            if !sess.tried_codecs.contains(&stream.codec) {
                                                sess.tried_codecs.push(stream.codec);
                                            }
                                            sess.last_error = Some(err.clone());
                                            sess.current_stream_idx = idx + 1;
                                        }
                                    }
                                    st.status = Some(BiliVideoStatus::Unavailable(err));
                                    st.clock.active = false;
                                    dropped_frame = st.latest_frame.take();
                                    st.sync_signals();
                                    shared.1.notify_all();
                                    should_stop = true;
                                }
                            }
                            drop(old_proxy);
                            drop(dropped_frame);
                            wake_ui(wake.load(Ordering::Acquire));
                            if should_stop {
                                return;
                            }
                        }
                    }
                }
                Err(err) => {
                    let mut should_stop = false;
                    let mut dropped_frame: Option<DecodedVideoFrame> = None;
                    let mut old_proxy: Option<VideoRangeProxy> = None;
                    if let Ok(mut st) = shared.0.lock() {
                        if !st.clock.active || st.clock.session_id != sess_id {
                            should_stop = true;
                        } else if let Some(ref mut sess) = st.session {
                            if sess.session_id == sess_id {
                                if !sess.tried_codecs.contains(&stream.codec) {
                                    sess.tried_codecs.push(stream.codec);
                                }
                                sess.last_error = Some(err.clone());
                                sess.current_stream_idx = idx + 1;
                            }
                            if idx + 1 < ordered_streams.len() {
                                let next = &ordered_streams[idx + 1];
                                st.clock.stream_idx = idx + 1;
                                st.clock.codec = next.codec;
                                st.clock.codecs = next.codecs.clone();
                                st.clock.stream_width = next.width;
                                st.clock.stream_height = next.height;
                                st.status = Some(BiliVideoStatus::Buffering {
                                    progress: Some(0.08),
                                    label: if next.quality_label.is_empty() {
                                        format!("正在切换 {} 视频流…", next.codec.short_label())
                                    } else {
                                        format!(
                                            "正在切换 {} {} 视频流…",
                                            next.codec.short_label(),
                                            next.quality_label
                                        )
                                    },
                                });
                                st.sync_signals();
                            } else {
                                let msg = build_unavailable_message(
                                    &sess.tried_codecs,
                                    sess.last_error.as_deref(),
                                );
                                old_proxy = st.proxy.take();
                                st.status = Some(BiliVideoStatus::Unavailable(msg));
                                st.clock.active = false;
                                dropped_frame = st.latest_frame.take();
                                st.sync_signals();
                                shared.1.notify_all();
                                should_stop = true;
                            }
                        } else {
                            old_proxy = st.proxy.take();
                            st.status = Some(BiliVideoStatus::Unavailable(err));
                            st.clock.active = false;
                            dropped_frame = st.latest_frame.take();
                            st.sync_signals();
                            shared.1.notify_all();
                            should_stop = true;
                        }
                    } else {
                        return;
                    }
                    drop(old_proxy);
                    drop(dropped_frame);
                    wake_ui(wake.load(Ordering::Acquire));
                    if should_stop {
                        return;
                    }
                    idx += 1;
                }
            }
        }
    });

    let abort = handle.abort_handle();
    if let Ok(mut dl) = inflight_download.lock() {
        if let Some(prev) = dl.replace(abort.clone()) {
            prev.abort();
        }
    }
    if !is_session_active(&shared_for_check, sess_id) {
        abort.abort();
    }
}

// ============================================================================
// Pure Frame Sync & Scaling Helpers (Unit-Tested)
// ============================================================================

/// Outcome of comparing the decoder's current frame PTS against the audio master clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VideoSyncAction {
    /// Seek decoder directly to `target_sec`.
    SeekTo(f64),
    /// Frame is behind audio clock — decode & discard frames to catch up.
    DropBehind,
    /// Frame is slightly ahead — sleep `wait` before publishing/advancing.
    Wait(Duration),
    /// Frame matches audio clock — present immediately.
    PresentNow,
}

/// Pure audio-to-video synchronization decision helper.
pub fn evaluate_video_sync_action(
    decoder_pts_sec: Option<f64>,
    audio_pos_sec: f64,
    seek_requested: bool,
) -> VideoSyncAction {
    let target = if audio_pos_sec.is_finite() {
        audio_pos_sec.max(0.0)
    } else {
        0.0
    };
    if seek_requested {
        return VideoSyncAction::SeekTo(target);
    }
    let Some(pts) = decoder_pts_sec else {
        return if target > 0.5 {
            VideoSyncAction::SeekTo(target)
        } else {
            VideoSyncAction::PresentNow
        };
    };
    let delta = pts - target;
    if delta.abs() > SEEK_RESYNC_THRESHOLD_SEC {
        VideoSyncAction::SeekTo(target)
    } else if delta < -CATCHUP_DROP_THRESHOLD_SEC {
        VideoSyncAction::DropBehind
    } else if delta > 0.018 {
        VideoSyncAction::Wait(Duration::from_secs_f64(delta.min(0.25)))
    } else {
        VideoSyncAction::PresentNow
    }
}

/// Outcome of comparing a staged `pending_frame` PTS against the audio master clock.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PendingFrameDecision {
    PublishNow,
    Wait(Duration),
    DropBehind,
    SeekTo(f64),
}

/// Computes the DASH `elst`/`tfdt` PTS bias converting raw video PTS into audio-elapsed seconds
/// (`audio_pos_sec` starting at 0.0 from audio sample 0). When `|first_video - first_audio| > 2.0s`
/// (e.g. non-zero segment `tfdt`), falls back to normalizing against `first_video_pts_sec`.
#[inline]
fn video_pts_offset_bias(first_video_pts_sec: f64, first_audio_pts_sec: f64) -> f64 {
    let fv = if first_video_pts_sec.is_finite() {
        first_video_pts_sec.max(0.0)
    } else {
        0.0
    };
    let fa = if first_audio_pts_sec.is_finite() {
        first_audio_pts_sec.max(0.0)
    } else {
        0.0
    };
    if (fv - fa).abs() > 2.0 {
        fv
    } else {
        fa
    }
}

/// Aligns a raw video frame presentation timestamp onto the audio master clock timeline.
#[inline]
fn align_video_pts_to_audio_timeline(
    frame_pts_sec: f64,
    first_video_pts_sec: f64,
    first_audio_pts_sec: f64,
) -> f64 {
    let bias = video_pts_offset_bias(first_video_pts_sec, first_audio_pts_sec);
    (frame_pts_sec - bias).max(0.0)
}

/// Evaluates whether a newly decoded staged frame (`pending_frame`) should publish now
/// (`aligned_pts <= target_pos + 0.008`), wait for its presentation time, drop behind, or seek.
fn evaluate_pending_frame(
    aligned_pts_sec: f64,
    target_pos_sec: f64,
    playback_rate: f64,
) -> PendingFrameDecision {
    let target = if target_pos_sec.is_finite() {
        target_pos_sec.max(0.0)
    } else {
        0.0
    };
    let rate = if playback_rate.is_finite() && playback_rate >= 0.5 {
        playback_rate
    } else {
        1.0
    };
    let delta = aligned_pts_sec - target;
    if delta.abs() > SEEK_RESYNC_THRESHOLD_SEC {
        PendingFrameDecision::SeekTo(target)
    } else if delta < -CATCHUP_DROP_THRESHOLD_SEC {
        PendingFrameDecision::DropBehind
    } else if delta <= PENDING_FRAME_PUBLISH_LEAD_SEC {
        PendingFrameDecision::PublishNow
    } else {
        let wait_sec = ((delta - PENDING_FRAME_PUBLISH_LEAD_SEC * 0.5) / rate).clamp(0.001, 0.25);
        PendingFrameDecision::Wait(Duration::from_secs_f64(wait_sec))
    }
}

/// Resolved audio master clock snapshot consumed by [`video_decoder_worker_loop`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct ResolvedVideoClock {
    effective_playing: bool,
    target_pos_sec: f64,
    first_audio_pts_sec: f64,
    playback_rate: f64,
    awaiting_audio_calibration: bool,
}

#[allow(clippy::too_many_arguments)]
fn resolve_video_master_clock(
    startup_hold: bool,
    ui_pos_sec: f64,
    ui_is_playing: bool,
    ui_seek_epoch: u64,
    live: crate::native_player::LiveAudioClock,
    now: Instant,
    was_playing: &mut bool,
    last_clock_pos: &mut f64,
    last_clock_snapshot_at: &mut Instant,
    last_ui_seek_epoch: u64,
) -> ResolvedVideoClock {
    let safe_ui_pos = if ui_pos_sec.is_finite() {
        ui_pos_sec.max(0.0)
    } else {
        0.0
    };
    if startup_hold {
        *was_playing = false;
        *last_clock_pos = safe_ui_pos;
        *last_clock_snapshot_at = now;
        return ResolvedVideoClock {
            effective_playing: false,
            target_pos_sec: safe_ui_pos,
            first_audio_pts_sec: if live.active && live.first_audio_pts_sec.is_finite() {
                live.first_audio_pts_sec.max(0.0)
            } else {
                0.0
            },
            playback_rate: 1.0,
            awaiting_audio_calibration: false,
        };
    }

    // Consume `native_player::live_audio_clock()` directly whenever native audio is active and
    // playback is not explicitly paused via the UI clock.
    if live.active && ui_is_playing {
        let rate = if live.playback_rate.is_finite() && (0.5..=3.0).contains(&live.playback_rate) {
            live.playback_rate
        } else {
            1.0
        };
        let latency = if live.output_latency_sec.is_finite() && live.output_latency_sec >= 0.0 {
            live.output_latency_sec
        } else {
            0.0
        };
        let base_pos = if live.position_sec.is_finite() {
            live.position_sec.max(0.0)
        } else {
            0.0
        };
        let first_audio_pts = if live.first_audio_pts_sec.is_finite() {
            live.first_audio_pts_sec.max(0.0)
        } else {
            0.0
        };
        let effective_playing = live.is_playing;
        if !*was_playing && effective_playing {
            *last_clock_snapshot_at = now;
            *last_clock_pos = base_pos;
        }
        *was_playing = effective_playing;
        if effective_playing && live.calibrated {
            let elapsed = live
                .anchor_instant
                .map(|t0| now.saturating_duration_since(t0).as_secs_f64().min(0.25))
                .unwrap_or(0.0);
            let target_pos = (base_pos + elapsed * rate - latency).max(0.0);
            *last_clock_pos = target_pos;
            *last_clock_snapshot_at = now;
            return ResolvedVideoClock {
                effective_playing: true,
                target_pos_sec: target_pos,
                first_audio_pts_sec: first_audio_pts,
                playback_rate: rate,
                awaiting_audio_calibration: false,
            };
        }
        // Hold cleanly at `live.position_sec` without free-running wall clock while
        // `live.is_playing && !live.calibrated` (or while paused).
        *last_clock_pos = base_pos;
        *last_clock_snapshot_at = now;
        return ResolvedVideoClock {
            effective_playing,
            target_pos_sec: base_pos,
            first_audio_pts_sec: first_audio_pts,
            playback_rate: rate,
            awaiting_audio_calibration: effective_playing && !live.calibrated,
        };
    }

    // Fallback to UI `sync_audio_clock` snapshot (unit tests, non-native backends, or UI-paused).
    let effective_playing = ui_is_playing;
    if !*was_playing && effective_playing {
        // Reset snapshot anchor on unpause so a parked frame-0 never jumps +250ms and drops frames.
        *last_clock_pos = safe_ui_pos;
        *last_clock_snapshot_at = now;
    } else if (safe_ui_pos - *last_clock_pos).abs() > 0.001 || ui_seek_epoch != last_ui_seek_epoch {
        *last_clock_pos = safe_ui_pos;
        *last_clock_snapshot_at = now;
    }
    *was_playing = effective_playing;
    let rate = crate::native_player::get_playback_rate();
    let target_pos = if effective_playing {
        *last_clock_pos
            + now
                .saturating_duration_since(*last_clock_snapshot_at)
                .as_secs_f64()
                .min(0.25)
                * rate
    } else {
        safe_ui_pos
    };
    ResolvedVideoClock {
        effective_playing,
        target_pos_sec: target_pos.max(0.0),
        first_audio_pts_sec: 0.0,
        playback_rate: rate,
        awaiting_audio_calibration: false,
    }
}

/// Computes aspect-preserving decoded output dimensions capped at `max_w` (always even >= 2).
pub fn compute_video_output_size(src_w: u32, src_h: u32, max_w: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (0, 0);
    }
    if max_w == 0 || src_w <= max_w {
        return (src_w, src_h);
    }
    let mut dst_w = max_w;
    let mut dst_h = ((src_h as u64 * max_w as u64 + (src_w as u64 / 2)) / src_w as u64).max(2) as u32;
    if dst_w >= 4 && (dst_w & 1) != 0 {
        dst_w -= 1;
    }
    if dst_h >= 4 && (dst_h & 1) != 0 {
        dst_h -= 1;
    }
    (dst_w.min(src_w).max(2), dst_h.min(src_h).max(2))
}

#[inline]
fn compute_sw_decode_cap(src_w: u32) -> u32 {
    if src_w > MAX_SW_VIDEO_DECODE_WIDTH {
        MAX_SW_4K_DOWNSCALE_WIDTH
    } else {
        MAX_SW_VIDEO_DECODE_WIDTH
    }
}

#[inline]
fn div_ceil_2(v: usize) -> usize {
    v.saturating_add(1) / 2
}

// ============================================================================
// Pure Bounds-Safe YUV -> BGRA8 Converters (Unit-Tested)
// ============================================================================

#[derive(Clone, Copy)]
struct YuvCoeffs {
    y_bias: i32,
    y_mul: i32,
    r_v: i32,
    g_u: i32,
    g_v: i32,
    b_u: i32,
}

impl YuvCoeffs {
    const fn new(bt601: bool, full_range: bool) -> Self {
        match (bt601, full_range) {
            (true, false) => Self {
                y_bias: 16,
                y_mul: 298,
                r_v: 409,
                g_u: -100,
                g_v: -208,
                b_u: 516,
            },
            (true, true) => Self {
                y_bias: 0,
                y_mul: 256,
                r_v: 359,
                g_u: -88,
                g_v: -183,
                b_u: 454,
            },
            (false, false) => Self {
                y_bias: 16,
                y_mul: 298,
                r_v: 459,
                g_u: -55,
                g_v: -136,
                b_u: 541,
            },
            (false, true) => Self {
                y_bias: 0,
                y_mul: 256,
                r_v: 403,
                g_u: -48,
                g_v: -120,
                b_u: 475,
            },
        }
    }

    #[inline(always)]
    fn to_bgra(self, y: i32, u: i32, v: i32) -> [u8; 4] {
        let c = (y - self.y_bias).max(0);
        let d = u - 128;
        let e = v - 128;
        let yc = self.y_mul * c + 128;
        let r = ((yc + self.r_v * e) >> 8).clamp(0, 255) as u8;
        let g = ((yc + self.g_u * d + self.g_v * e) >> 8).clamp(0, 255) as u8;
        let b = ((yc + self.b_u * d) >> 8).clamp(0, 255) as u8;
        [b, g, r, 0xFF]
    }
}

fn check_plane_bounds(len: usize, stride: usize, rows: usize, row_bytes: usize) -> bool {
    if rows == 0 || row_bytes == 0 || stride < row_bytes {
        return false;
    }
    match (rows - 1).checked_mul(stride).and_then(|o| o.checked_add(row_bytes)) {
        Some(need) => need <= len,
        None => false,
    }
}

fn check_dst_bgra_bounds(dst: &[u8], dst_w: usize, dst_h: usize) -> bool {
    if dst_w == 0 || dst_h == 0 {
        return false;
    }
    dst_w
        .checked_mul(dst_h)
        .and_then(|n| n.checked_mul(4))
        .is_some_and(|need| dst.len() >= need)
}

fn build_sx_lut(src_w: usize, dst_w: usize) -> Vec<usize> {
    (0..dst_w).map(|dx| (dx * src_w) / dst_w).collect()
}

/// Converts 8-bit 4:2:0 semi-planar NV12 (`y_plane`, interleaved `uv_plane`) into opaque BGRA8
/// with optional nearest-neighbor scaling. Returns `false` if any buffer is too small.
#[allow(clippy::too_many_arguments)]
pub fn convert_nv12_to_bgra(
    y_plane: &[u8],
    uv_plane: &[u8],
    y_stride: usize,
    uv_stride: usize,
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    bt601: bool,
    full_range: bool,
    dst: &mut [u8],
) -> bool {
    if src_w == 0 || src_h == 0 || !check_dst_bgra_bounds(dst, dst_w, dst_h) {
        return false;
    }
    let chroma_h = div_ceil_2(src_h);
    let chroma_row_bytes = div_ceil_2(src_w).saturating_mul(2);
    if !check_plane_bounds(y_plane.len(), y_stride, src_h, src_w)
        || !check_plane_bounds(uv_plane.len(), uv_stride, chroma_h, chroma_row_bytes)
    {
        return false;
    }
    let coeffs = YuvCoeffs::new(bt601, full_range);
    let sx_lut = build_sx_lut(src_w, dst_w);
    let dst_row_bytes = dst_w * 4;
    for dy in 0..dst_h {
        let sy = (dy * src_h) / dst_h;
        let y_row = &y_plane[sy * y_stride..sy * y_stride + src_w];
        let uv_base = (sy >> 1) * uv_stride;
        let uv_row = &uv_plane[uv_base..uv_base + chroma_row_bytes];
        let out_row = &mut dst[dy * dst_row_bytes..(dy + 1) * dst_row_bytes];
        for (dx, &sx) in sx_lut.iter().enumerate() {
            let uv_idx = sx & !1;
            let px = coeffs.to_bgra(y_row[sx] as i32, uv_row[uv_idx] as i32, uv_row[uv_idx + 1] as i32);
            let dp = dx * 4;
            out_row[dp..dp + 4].copy_from_slice(&px);
        }
    }
    true
}

/// Converts 8-bit 4:2:0 planar IYUV/I420 (`y_plane`, `u_plane`, `v_plane`) into opaque BGRA8
/// with optional nearest-neighbor scaling. Returns `false` if any buffer is too small.
#[allow(clippy::too_many_arguments)]
pub fn convert_iyuv_to_bgra(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    y_stride: usize,
    u_stride: usize,
    v_stride: usize,
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    bt601: bool,
    full_range: bool,
    dst: &mut [u8],
) -> bool {
    if src_w == 0 || src_h == 0 || !check_dst_bgra_bounds(dst, dst_w, dst_h) {
        return false;
    }
    let chroma_w = div_ceil_2(src_w);
    let chroma_h = div_ceil_2(src_h);
    if !check_plane_bounds(y_plane.len(), y_stride, src_h, src_w)
        || !check_plane_bounds(u_plane.len(), u_stride, chroma_h, chroma_w)
        || !check_plane_bounds(v_plane.len(), v_stride, chroma_h, chroma_w)
    {
        return false;
    }
    let coeffs = YuvCoeffs::new(bt601, full_range);
    let sx_lut = build_sx_lut(src_w, dst_w);
    let dst_row_bytes = dst_w * 4;
    for dy in 0..dst_h {
        let sy = (dy * src_h) / dst_h;
        let cy = sy >> 1;
        let y_row = &y_plane[sy * y_stride..sy * y_stride + src_w];
        let u_row = &u_plane[cy * u_stride..cy * u_stride + chroma_w];
        let v_row = &v_plane[cy * v_stride..cy * v_stride + chroma_w];
        let out_row = &mut dst[dy * dst_row_bytes..(dy + 1) * dst_row_bytes];
        for (dx, &sx) in sx_lut.iter().enumerate() {
            let cx = sx >> 1;
            let px = coeffs.to_bgra(y_row[sx] as i32, u_row[cx] as i32, v_row[cx] as i32);
            let dp = dx * 4;
            out_row[dp..dp + 4].copy_from_slice(&px);
        }
    }
    true
}

/// Converts 8-bit 4:2:2 packed YUY2 (`Y0 U Y1 V`) into opaque BGRA8 with optional
/// nearest-neighbor scaling. Returns `false` if any buffer is too small.
#[allow(clippy::too_many_arguments)]
pub fn convert_yuy2_to_bgra(
    src: &[u8],
    stride: usize,
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    bt601: bool,
    full_range: bool,
    dst: &mut [u8],
) -> bool {
    if src_w == 0 || src_h == 0 || !check_dst_bgra_bounds(dst, dst_w, dst_h) {
        return false;
    }
    let row_bytes = div_ceil_2(src_w).saturating_mul(4);
    if !check_plane_bounds(src.len(), stride, src_h, row_bytes) {
        return false;
    }
    let coeffs = YuvCoeffs::new(bt601, full_range);
    let sx_lut = build_sx_lut(src_w, dst_w);
    let dst_row_bytes = dst_w * 4;
    for dy in 0..dst_h {
        let sy = (dy * src_h) / dst_h;
        let src_row = &src[sy * stride..sy * stride + row_bytes];
        let out_row = &mut dst[dy * dst_row_bytes..(dy + 1) * dst_row_bytes];
        for (dx, &sx) in sx_lut.iter().enumerate() {
            let pair = (sx >> 1) * 4;
            let y = src_row[pair + (sx & 1) * 2] as i32;
            let u = src_row[pair + 1] as i32;
            let v = src_row[pair + 3] as i32;
            let px = coeffs.to_bgra(y, u, v);
            let dp = dx * 4;
            out_row[dp..dp + 4].copy_from_slice(&px);
        }
    }
    true
}

/// Converts 10-bit 4:2:0 semi-planar P010 (10-bit values packed in the upper 10 bits of
/// little-endian `u16` words) into opaque 8-bit BGRA8 via `v >> 8`. Returns `false` if any buffer
/// is too small.
#[allow(clippy::too_many_arguments)]
pub fn convert_p010_to_bgra(
    y_plane: &[u8],
    uv_plane: &[u8],
    y_stride: usize,
    uv_stride: usize,
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    bt601: bool,
    full_range: bool,
    dst: &mut [u8],
) -> bool {
    if src_w == 0 || src_h == 0 || !check_dst_bgra_bounds(dst, dst_w, dst_h) {
        return false;
    }
    let y_row_bytes = src_w.saturating_mul(2);
    let chroma_h = div_ceil_2(src_h);
    let uv_row_bytes = div_ceil_2(src_w).saturating_mul(4);
    if !check_plane_bounds(y_plane.len(), y_stride, src_h, y_row_bytes)
        || !check_plane_bounds(uv_plane.len(), uv_stride, chroma_h, uv_row_bytes)
    {
        return false;
    }
    let coeffs = YuvCoeffs::new(bt601, full_range);
    let sx_lut = build_sx_lut(src_w, dst_w);
    let dst_row_bytes = dst_w * 4;
    for dy in 0..dst_h {
        let sy = (dy * src_h) / dst_h;
        let y_row = &y_plane[sy * y_stride..sy * y_stride + y_row_bytes];
        let uv_base = (sy >> 1) * uv_stride;
        let uv_row = &uv_plane[uv_base..uv_base + uv_row_bytes];
        let out_row = &mut dst[dy * dst_row_bytes..(dy + 1) * dst_row_bytes];
        for (dx, &sx) in sx_lut.iter().enumerate() {
            let yi = sx * 2;
            let y16 = u16::from_le_bytes([y_row[yi], y_row[yi + 1]]);
            let uvi = (sx >> 1) * 4;
            let u16v = u16::from_le_bytes([uv_row[uvi], uv_row[uvi + 1]]);
            let v16v = u16::from_le_bytes([uv_row[uvi + 2], uv_row[uvi + 3]]);
            let px = coeffs.to_bgra((y16 >> 8) as i32, (u16v >> 8) as i32, (v16v >> 8) as i32);
            let dp = dx * 4;
            out_row[dp..dp + 4].copy_from_slice(&px);
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
unsafe fn copy_scale_rgb32_to_bgra_opaque(
    scan0: *const u8,
    pitch: isize,
    src_w: usize,
    src_h: usize,
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    swap_rb: bool,
) {
    if src_w == dst_w && src_h == dst_h && !swap_rb {
        let row_bytes = dst_w * 4;
        for y in 0..dst_h {
            let src_row = scan0.offset(y as isize * pitch);
            let dst_row = &mut dst[y * row_bytes..(y + 1) * row_bytes];
            std::ptr::copy_nonoverlapping(src_row, dst_row.as_mut_ptr(), row_bytes);
            for px in dst_row.chunks_exact_mut(4) {
                px[3] = 0xFF;
            }
        }
        return;
    }
    let sx_lut = build_sx_lut(src_w, dst_w);
    for dy in 0..dst_h {
        let sy = (dy * src_h) / dst_h;
        let src_row = scan0.offset(sy as isize * pitch);
        let dst_row = &mut dst[dy * dst_w * 4..(dy + 1) * dst_w * 4];
        for (dx, &sx) in sx_lut.iter().enumerate() {
            let sp = src_row.add(sx * 4);
            let dp = dx * 4;
            if swap_rb {
                dst_row[dp] = *sp.add(2);
                dst_row[dp + 1] = *sp.add(1);
                dst_row[dp + 2] = *sp;
            } else {
                dst_row[dp] = *sp;
                dst_row[dp + 1] = *sp.add(1);
                dst_row[dp + 2] = *sp.add(2);
            }
            dst_row[dp + 3] = 0xFF;
        }
    }
}

// ============================================================================
// Windows Media Foundation Background Decoder (Dynamic COM Vtable Pattern)
// ============================================================================

const MF_VERSION: u32 = 0x0002_0070;
const MFSTARTUP_FULL: u32 = 0x0;
const MF_SOURCE_READER_FIRST_VIDEO_STREAM: u32 = 0xFFFF_FFFC;
const MF_SOURCE_READERF_ENDOFSTREAM: u32 = 0x0000_0002;
const MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED: u32 = 0x0000_0020;

const MF_MT_MAJOR_TYPE: GUID = GUID::from_u128(0x48eba18e_f8c9_4687_bf11_0a74c9f96a8f);
const MF_MT_SUBTYPE: GUID = GUID::from_u128(0xf7e34c9a_42e8_4714_b74b_cb29d72c35e5);
const MF_MT_FRAME_SIZE: GUID = GUID::from_u128(0x1652c33d_d6b2_4012_b834_72030849a37d);
const MF_MT_DEFAULT_STRIDE: GUID = GUID::from_u128(0x644b4e48_1e02_4516_b0eb_c01ca9d49ac6);
const MF_MT_MINIMUM_DISPLAY_APERTURE: GUID =
    GUID::from_u128(0xd7388766_18fe_48c6_a177_ee894867c8c4);
const MF_MT_GEOMETRIC_APERTURE: GUID = GUID::from_u128(0x66758743_7e5f_400d_980a_aa8596c85696);
const MF_MT_PAN_SCAN_APERTURE: GUID = GUID::from_u128(0x79614dde_9187_48fb_b8c7_4d52689de649);
const MF_MEDIA_TYPE_VIDEO: GUID = GUID::from_u128(0x73646976_0000_0010_8000_00aa00389b71);
const MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING: GUID =
    GUID::from_u128(0xfb394f3d_ccf1_42ee_bbb3_f9b845d5681d);
const IID_IMF2DBUFFER: GUID = GUID::from_u128(0x7dc9d5f9_9ed9_44ec_9bbf_0600bb589fbb);
const GUID_NULL: GUID = GUID::from_u128(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MfPixelFormat {
    Rgb32,
    Argb32,
    Nv12,
    P010,
    Iyuv,
    Yuy2,
}

impl MfPixelFormat {
    const fn guid(self) -> GUID {
        match self {
            Self::Rgb32 => MFVideoFormat_RGB32,
            Self::Argb32 => MFVideoFormat_ARGB32,
            Self::Nv12 => MFVideoFormat_NV12,
            Self::P010 => MFVideoFormat_P010,
            Self::Iyuv => MFVideoFormat_IYUV,
            Self::Yuy2 => MFVideoFormat_YUY2,
        }
    }

    fn from_guid(g: GUID) -> Option<Self> {
        if g == MFVideoFormat_RGB32 {
            Some(Self::Rgb32)
        } else if g == MFVideoFormat_ARGB32 {
            Some(Self::Argb32)
        } else if g == MFVideoFormat_NV12 {
            Some(Self::Nv12)
        } else if g == MFVideoFormat_P010 {
            Some(Self::P010)
        } else if g == MFVideoFormat_IYUV {
            Some(Self::Iyuv)
        } else if g == MFVideoFormat_YUY2 {
            Some(Self::Yuy2)
        } else {
            None
        }
    }

    const fn default_stride(self, coded_w: u32) -> i32 {
        match self {
            Self::Rgb32 | Self::Argb32 => (coded_w * 4) as i32,
            Self::Nv12 | Self::Iyuv => coded_w as i32,
            Self::P010 | Self::Yuy2 => (coded_w * 2) as i32,
        }
    }

    fn min_row_bytes(self, coded_w: usize) -> usize {
        match self {
            Self::Rgb32 | Self::Argb32 => coded_w.saturating_mul(4),
            Self::Nv12 => coded_w,
            Self::Iyuv => coded_w,
            Self::P010 => coded_w.saturating_mul(2),
            Self::Yuy2 => div_ceil_2(coded_w).saturating_mul(4),
        }
    }
}

#[repr(C)]
#[allow(dead_code)]
struct UnknownVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct PropVariantI8 {
    vt: u16,
    reserved1: u16,
    reserved2: u16,
    reserved3: u16,
    val: i64,
    pad: u64,
}

#[repr(C)]
#[allow(dead_code)]
struct MfAttributesVtbl {
    base: UnknownVtbl,
    get_item: *const c_void,
    get_item_type: *const c_void,
    compare_item: *const c_void,
    compare: *const c_void,
    get_uint32: unsafe extern "system" fn(*mut c_void, *const GUID, *mut u32) -> HRESULT,
    get_uint64: unsafe extern "system" fn(*mut c_void, *const GUID, *mut u64) -> HRESULT,
    get_double: *const c_void,
    get_guid: unsafe extern "system" fn(*mut c_void, *const GUID, *mut GUID) -> HRESULT,
    get_string_length: *const c_void,
    get_string: *const c_void,
    get_allocated_string: *const c_void,
    get_blob_size: *const c_void,
    get_blob: unsafe extern "system" fn(*mut c_void, *const GUID, *mut u8, u32, *mut u32) -> HRESULT,
    get_allocated_blob: *const c_void,
    get_unknown: *const c_void,
    set_item: *const c_void,
    delete_item: *const c_void,
    delete_all_items: *const c_void,
    set_uint32: unsafe extern "system" fn(*mut c_void, *const GUID, u32) -> HRESULT,
    set_uint64: *const c_void,
    set_double: *const c_void,
    set_guid: unsafe extern "system" fn(*mut c_void, *const GUID, *const GUID) -> HRESULT,
    set_string: *const c_void,
    set_blob: *const c_void,
    set_unknown: unsafe extern "system" fn(*mut c_void, *const GUID, *mut c_void) -> HRESULT,
    lock_store: *const c_void,
    unlock_store: *const c_void,
    get_count: *const c_void,
    get_item_by_index: *const c_void,
    copy_all_items: *const c_void,
}

#[repr(C)]
#[allow(dead_code)]
struct MfSourceReaderVtbl {
    base: UnknownVtbl,
    get_stream_selection: *const c_void,
    set_stream_selection: *const c_void,
    get_native_media_type:
        unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> HRESULT,
    get_current_media_type:
        unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
    set_current_media_type:
        unsafe extern "system" fn(*mut c_void, u32, *const u32, *mut c_void) -> HRESULT,
    set_current_position:
        unsafe extern "system" fn(*mut c_void, *const GUID, *const PropVariantI8) -> HRESULT,
    read_sample: unsafe extern "system" fn(
        *mut c_void,
        u32,
        u32,
        *mut u32,
        *mut u32,
        *mut i64,
        *mut *mut c_void,
    ) -> HRESULT,
    flush: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    get_service_for_stream: *const c_void,
    get_presentation_attribute: *const c_void,
}

#[repr(C)]
#[allow(dead_code)]
struct MfSampleVtbl {
    base: MfAttributesVtbl,
    get_sample_flags: *const c_void,
    set_sample_flags: *const c_void,
    get_sample_time: *const c_void,
    set_sample_time: *const c_void,
    get_sample_duration: *const c_void,
    set_sample_duration: *const c_void,
    get_buffer_count: *const c_void,
    get_buffer_by_index: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
    convert_to_contiguous_buffer:
        unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    add_buffer: *const c_void,
    remove_buffer_by_index: *const c_void,
    remove_all_buffers: *const c_void,
    get_total_length: *const c_void,
    copy_to_buffer: *const c_void,
}

#[repr(C)]
#[allow(dead_code)]
struct MfMediaBufferVtbl {
    base: UnknownVtbl,
    lock: unsafe extern "system" fn(*mut c_void, *mut *mut u8, *mut u32, *mut u32) -> HRESULT,
    unlock: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    get_current_length: *const c_void,
    set_current_length: *const c_void,
    get_max_length: *const c_void,
}

#[repr(C)]
#[allow(dead_code)]
struct Mf2dBufferVtbl {
    base: UnknownVtbl,
    lock2d: unsafe extern "system" fn(*mut c_void, *mut *mut u8, *mut i32) -> HRESULT,
    unlock2d: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    get_scanline0_and_pitch: *const c_void,
    is_contiguous_format: *const c_void,
    get_contiguous_length: *const c_void,
    contiguous_copy_to: *const c_void,
    contiguous_copy_from: *const c_void,
}

struct ComPtr(*mut c_void);

impl ComPtr {
    fn from_raw_opt(raw: *mut c_void) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }

    unsafe fn vtbl<T>(&self) -> &T {
        &*(*(self.0 as *const *const T))
    }

    fn as_raw(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let unk = &**(self.0 as *const *const UnknownVtbl);
                (unk.release)(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

type FnMfStartup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type FnMfShutdown = unsafe extern "system" fn() -> HRESULT;
type FnMfCreateAttributes = unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT;
type FnMfCreateMediaType = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type FnMfCreateSourceReaderFromURL =
    unsafe extern "system" fn(*const u16, *mut c_void, *mut *mut c_void) -> HRESULT;

struct MfVideoRuntime {
    #[allow(dead_code)]
    mfplat: HMODULE,
    #[allow(dead_code)]
    mfreadwrite: HMODULE,
    #[allow(dead_code)]
    fn_shutdown: FnMfShutdown,
    fn_create_attributes: FnMfCreateAttributes,
    fn_create_media_type: FnMfCreateMediaType,
    fn_create_source_reader: FnMfCreateSourceReaderFromURL,
}

unsafe impl Send for MfVideoRuntime {}
unsafe impl Sync for MfVideoRuntime {}

static MF_VIDEO_RUNTIME: OnceLock<Result<MfVideoRuntime, String>> = OnceLock::new();

unsafe fn load_proc<T>(module: HMODULE, name: PCSTR) -> Option<T> {
    let proc = GetProcAddress(module, name)?;
    Some(std::mem::transmute_copy(&proc))
}

impl MfVideoRuntime {
    fn shared() -> Result<&'static Self, String> {
        MF_VIDEO_RUNTIME
            .get_or_init(Self::load)
            .as_ref()
            .map_err(|e| e.clone())
    }

    fn load() -> Result<Self, String> {
        unsafe {
            let mfplat = LoadLibraryW(w!("mfplat.dll"))
                .map_err(|e| format!("加载 mfplat.dll 失败: {e}"))?;
            let mfreadwrite = match LoadLibraryW(w!("mfreadwrite.dll")) {
                Ok(h) => h,
                Err(e) => {
                    let _ = FreeLibrary(mfplat);
                    return Err(format!("加载 mfreadwrite.dll 失败: {e}"));
                }
            };
            let cleanup = || {
                let _ = FreeLibrary(mfreadwrite);
                let _ = FreeLibrary(mfplat);
            };
            let Some(fn_startup) = load_proc::<FnMfStartup>(mfplat, s!("MFStartup")) else {
                cleanup();
                return Err("缺少 MFStartup".to_string());
            };
            let Some(fn_shutdown) = load_proc::<FnMfShutdown>(mfplat, s!("MFShutdown")) else {
                cleanup();
                return Err("缺少 MFShutdown".to_string());
            };
            let Some(fn_create_attributes) =
                load_proc::<FnMfCreateAttributes>(mfplat, s!("MFCreateAttributes"))
            else {
                cleanup();
                return Err("缺少 MFCreateAttributes".to_string());
            };
            let Some(fn_create_media_type) =
                load_proc::<FnMfCreateMediaType>(mfplat, s!("MFCreateMediaType"))
            else {
                cleanup();
                return Err("缺少 MFCreateMediaType".to_string());
            };
            let Some(fn_create_source_reader) = load_proc::<FnMfCreateSourceReaderFromURL>(
                mfreadwrite,
                s!("MFCreateSourceReaderFromURL"),
            ) else {
                cleanup();
                return Err("缺少 MFCreateSourceReaderFromURL".to_string());
            };
            let hr = fn_startup(MF_VERSION, MFSTARTUP_FULL);
            if hr.is_err() {
                cleanup();
                return Err(format!("MFStartup 失败: 0x{:08X}", hr.0 as u32));
            }
            Ok(Self {
                mfplat,
                mfreadwrite,
                fn_shutdown,
                fn_create_attributes,
                fn_create_media_type,
                fn_create_source_reader,
            })
        }
    }
}

unsafe fn read_mf_video_area(media_type: &ComPtr, key: &GUID) -> Option<(i16, i16, i32, i32)> {
    let mut buf = [0u8; 16];
    let mut got: u32 = 0;
    let hr = (media_type.vtbl::<MfAttributesVtbl>().get_blob)(
        media_type.as_raw(),
        key,
        buf.as_mut_ptr(),
        16,
        &mut got,
    );
    if hr.is_ok() && got >= 16 {
        let ox = i16::from_le_bytes([buf[2], buf[3]]);
        let oy = i16::from_le_bytes([buf[6], buf[7]]);
        let cx = i32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
        let cy = i32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
        Some((ox, oy, cx, cy))
    } else {
        None
    }
}

fn compute_clean_display_crop(
    coded_w: u32,
    coded_h: u32,
    aperture: Option<(i16, i16, i32, i32)>,
    initial_w: u32,
    initial_h: u32,
) -> (u32, u32, u32, u32) {
    if let Some((ox, oy, cx, cy)) = aperture {
        if ox >= 0 && oy >= 0 && cx > 0 && cy > 0 {
            let ux = ox as u32;
            let uy = oy as u32;
            let uw = cx as u32;
            let uh = cy as u32;
            if ux.saturating_add(uw) <= coded_w && uy.saturating_add(uh) <= coded_h {
                return (ux, uy, uw, uh);
            }
        }
    }
    let clean_w = if initial_w > 0 && initial_w < coded_w && coded_w - initial_w <= 64 {
        initial_w
    } else {
        coded_w
    };
    let clean_h = if initial_h > 0 && initial_h < coded_h && coded_h - initial_h <= 72 {
        initial_h
    } else {
        coded_h
    };
    (0, 0, clean_w, clean_h)
}

fn probe_mf_native_dimensions(mf: &MfVideoRuntime, source: &VideoMediaSource) -> Option<(u32, u32)> {
    unsafe {
        let wide = source.to_mf_url_wide();
        let mut reader_raw: *mut c_void = std::ptr::null_mut();
        let hr = (mf.fn_create_source_reader)(wide.as_ptr(), std::ptr::null_mut(), &mut reader_raw);
        if hr.is_err() {
            return None;
        }
        let reader = ComPtr::from_raw_opt(reader_raw)?;
        let mut mt_raw: *mut c_void = std::ptr::null_mut();
        let hr_mt = (reader.vtbl::<MfSourceReaderVtbl>().get_native_media_type)(
            reader.as_raw(),
            MF_SOURCE_READER_FIRST_VIDEO_STREAM,
            0,
            &mut mt_raw,
        );
        if hr_mt.is_err() {
            return None;
        }
        let mt = ComPtr::from_raw_opt(mt_raw)?;
        let mut packed = 0u64;
        if (mt.vtbl::<MfAttributesVtbl>().get_uint64)(mt.as_raw(), &MF_MT_FRAME_SIZE, &mut packed)
            .is_err()
        {
            return None;
        }
        let w = (packed >> 32) as u32;
        let h = (packed & 0xFFFF_FFFF) as u32;
        if w == 0 || h == 0 || w > MAX_SOURCE_VIDEO_DIM || h > MAX_SOURCE_VIDEO_DIM {
            return None;
        }
        let aperture = read_mf_video_area(&mt, &MF_MT_MINIMUM_DISPLAY_APERTURE)
            .or_else(|| read_mf_video_area(&mt, &MF_MT_GEOMETRIC_APERTURE));
        let (_, _, cw, ch) = compute_clean_display_crop(w, h, aperture, 0, 0);
        Some((cw.max(2), ch.max(2)))
    }
}

// ============================================================================
// D3D11 / DXGI Video Processor & Staging Readback Pipeline
// ============================================================================

struct MultithreadGuard<'a>(Option<&'a ID3D11Multithread>);

impl<'a> MultithreadGuard<'a> {
    fn enter(mt: Option<&'a ID3D11Multithread>) -> Self {
        if let Some(m) = mt {
            unsafe {
                m.Enter();
            }
        }
        Self(mt)
    }
}

impl Drop for MultithreadGuard<'_> {
    fn drop(&mut self) {
        if let Some(m) = self.0 {
            unsafe {
                m.Leave();
            }
        }
    }
}

struct DxgiDeviceLockGuard<'a> {
    mgr: &'a IMFDXGIDeviceManager,
    h_device: HANDLE,
    _locked_dev: Option<ComPtr>,
    locked: bool,
}

impl<'a> DxgiDeviceLockGuard<'a> {
    unsafe fn lock(mgr: &'a IMFDXGIDeviceManager, h_device: HANDLE) -> Result<Self, String> {
        let mut dev_raw: *mut c_void = std::ptr::null_mut();
        mgr.LockDevice(h_device, &ID3D11Device::IID, &mut dev_raw, true)
            .map_err(|e| format!("IMFDXGIDeviceManager::LockDevice 失败: {e}"))?;
        Ok(Self {
            mgr,
            h_device,
            _locked_dev: ComPtr::from_raw_opt(dev_raw),
            locked: true,
        })
    }
}

impl Drop for DxgiDeviceLockGuard<'_> {
    fn drop(&mut self) {
        if self.locked {
            self._locked_dev = None;
            unsafe {
                let _ = self.mgr.UnlockDevice(self.h_device, false);
            }
            self.locked = false;
        }
    }
}

#[inline]
fn rect_eq(a: RECT, b: RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

/// Selects the first slot `(cursor + k) % 4` whose lease has `Arc::strong_count == 1`
/// (not currently referenced by `shared.latest_frame`, UI `frame_opt`, `slot.pending_frame`,
/// or prior ambient-glow sampling), advancing `cursor` past it and returning `(slot, lease)`.
/// Returns `None` if all 4 slots are simultaneously leased in-flight.
fn acquire_free_dxva_ring_slot(
    leases: &[Arc<()>; DXVA_OUT_RING_SLOTS],
    cursor: &mut usize,
) -> Option<(usize, Arc<()>)> {
    let start = *cursor % DXVA_OUT_RING_SLOTS;
    for k in 0..DXVA_OUT_RING_SLOTS {
        let slot = (start + k) % DXVA_OUT_RING_SLOTS;
        if Arc::strong_count(&leases[slot]) == 1 {
            *cursor = (slot + 1) % DXVA_OUT_RING_SLOTS;
            return Some((slot, Arc::clone(&leases[slot])));
        }
    }
    None
}

/// Guards decoded sample PTS against negative values and non-monotonic backward dips on quirky
/// containers while allowing legitimate resets on `MFSampleExtension_Discontinuity` or post-seek.
#[inline]
fn sanitize_sample_pts_sec(
    raw_ts_100ns: i64,
    prev_sample_pts_sec: Option<f64>,
    discontinuity: bool,
) -> f64 {
    let raw_pts = (raw_ts_100ns as f64 / 10_000_000.0).max(0.0);
    if !discontinuity {
        if let Some(prev) = prev_sample_pts_sec {
            if raw_pts + 0.001 < prev {
                return prev;
            }
        }
    }
    raw_pts
}

enum DxvaConvertedFrame {
    GpuTexture {
        texture: ID3D11Texture2D,
        lease: Option<Arc<()>>,
        width: u32,
        height: u32,
    },
    CpuBgra {
        bgra: Arc<Vec<u8>>,
        width: u32,
        height: u32,
    },
}

struct DxvaVideoPipeline {
    mgr: IMFDXGIDeviceManager,
    h_device: HANDLE,
    d3d_dev: ID3D11Device,
    imm_ctx: ID3D11DeviceContext,
    video_device: Option<ID3D11VideoDevice>,
    video_ctx: Option<ID3D11VideoContext>,
    multithread: Option<ID3D11Multithread>,
    vp_enum: Option<ID3D11VideoProcessorEnumerator>,
    vp: Option<ID3D11VideoProcessor>,
    /// 4-slot lease-guarded BGRA output ring so D2D reading frame N, `shared.latest_frame`,
    /// `slot.pending_frame`, and ambient-glow sampling NEVER race with `VideoProcessorBlt`.
    out_tex: [Option<ID3D11Texture2D>; DXVA_OUT_RING_SLOTS],
    out_vpov: [Option<ID3D11VideoProcessorOutputView>; DXVA_OUT_RING_SLOTS],
    out_leases: [Arc<()>; DXVA_OUT_RING_SLOTS],
    out_ring_idx: usize,
    vpiv_cache: HashMap<(usize, u32), ID3D11VideoProcessorInputView>,
    configured_in_w: u32,
    configured_in_h: u32,
    configured_out_w: u32,
    configured_out_h: u32,
    configured_fps_num: u32,
    configured_fps_den: u32,
    configured_yuv_matrix: u32,
    configured_nominal_range: u32,
    last_src_rect: Option<RECT>,
    last_dst_rect: Option<RECT>,
    vp_disabled: bool,
    staging_tex: Option<ID3D11Texture2D>,
    staging_key: Option<(u32, u32, i32)>,
}

impl DxvaVideoPipeline {
    fn new(bundle: &DxvaDeviceBundle) -> Result<Self, String> {
        unsafe {
            let imm_ctx: ID3D11DeviceContext = bundle
                .d3d_dev
                .GetImmediateContext()
                .map_err(|e| format!("GetImmediateContext 失败: {e}"))?;
            let video_device = bundle.d3d_dev.cast::<ID3D11VideoDevice>().ok();
            let video_ctx = imm_ctx.cast::<ID3D11VideoContext>().ok();
            let multithread = bundle.d3d_dev.cast::<ID3D11Multithread>().ok();
            if let Some(ref mt) = multithread {
                let _ = mt.SetMultithreadProtected(true);
            }
            let h_device = bundle
                .mgr
                .0
                .OpenDeviceHandle()
                .map_err(|e| format!("OpenDeviceHandle 失败: {e}"))?;
            let vp_disabled = video_device.is_none() || video_ctx.is_none();
            Ok(Self {
                mgr: bundle.mgr.0.clone(),
                h_device,
                d3d_dev: bundle.d3d_dev.clone(),
                imm_ctx,
                video_device,
                video_ctx,
                multithread,
                vp_enum: None,
                vp: None,
                out_tex: std::array::from_fn(|_| None),
                out_vpov: std::array::from_fn(|_| None),
                out_leases: std::array::from_fn(|_| Arc::new(())),
                out_ring_idx: 0,
                vpiv_cache: HashMap::with_capacity(16),
                configured_in_w: 0,
                configured_in_h: 0,
                configured_out_w: 0,
                configured_out_h: 0,
                configured_fps_num: 0,
                configured_fps_den: 0,
                configured_yuv_matrix: u32::MAX,
                configured_nominal_range: u32::MAX,
                last_src_rect: None,
                last_dst_rect: None,
                vp_disabled,
                staging_tex: None,
                staging_key: None,
            })
        }
    }

    #[inline]
    fn bgra_output_tex_desc(out_w: u32, out_h: u32) -> D3D11_TEXTURE2D_DESC {
        D3D11_TEXTURE2D_DESC {
            Width: out_w,
            Height: out_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        }
    }

    unsafe fn create_vpiv(
        video_device: &ID3D11VideoDevice,
        vp_enum: &ID3D11VideoProcessorEnumerator,
        src_tex: &ID3D11Texture2D,
        mip_slice: u32,
        array_slice: u32,
    ) -> Result<ID3D11VideoProcessorInputView, String> {
        let vpiv_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: mip_slice,
                    ArraySlice: array_slice,
                },
            },
        };
        let mut vpiv_opt: Option<ID3D11VideoProcessorInputView> = None;
        video_device
            .CreateVideoProcessorInputView(src_tex, vp_enum, &vpiv_desc, Some(&mut vpiv_opt))
            .map_err(|e| format!("CreateVideoProcessorInputView 失败: {e}"))?;
        vpiv_opt.ok_or_else(|| "CreateVideoProcessorInputView 返回空".to_string())
    }

    fn clear_vpiv_cache(&mut self) {
        self.vpiv_cache.clear();
    }

    fn reset_video_processor(&mut self) {
        self.vpiv_cache.clear();
        self.out_vpov = std::array::from_fn(|_| None);
        self.out_tex = std::array::from_fn(|_| None);
        self.out_leases = std::array::from_fn(|_| Arc::new(()));
        self.vp = None;
        self.vp_enum = None;
        self.last_src_rect = None;
        self.last_dst_rect = None;
        self.out_ring_idx = 0;
        self.configured_in_w = 0;
        self.configured_in_h = 0;
        self.configured_out_w = 0;
        self.configured_out_h = 0;
        self.configured_fps_num = 0;
        self.configured_fps_den = 0;
        self.configured_yuv_matrix = u32::MAX;
        self.configured_nominal_range = u32::MAX;
    }

    fn on_media_type_changed(&mut self) {
        self.reset_video_processor();
        self.staging_tex = None;
        self.staging_key = None;
        self.vp_disabled = self.video_device.is_none() || self.video_ctx.is_none();
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn ensure_processor(
        &mut self,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        fps_num: u32,
        fps_den: u32,
        yuv_matrix: u32,
        nominal_range: u32,
    ) -> Result<(), String> {
        let video_device = self
            .video_device
            .as_ref()
            .ok_or_else(|| "ID3D11VideoDevice 不可用".to_string())?;
        let video_ctx = self
            .video_ctx
            .as_ref()
            .ok_or_else(|| "ID3D11VideoContext 不可用".to_string())?;

        let eff_fps_num = fps_num.max(1);
        let eff_fps_den = fps_den.max(1);
        let same_geom = self.vp_enum.is_some()
            && self.vp.is_some()
            && self.out_tex.iter().all(Option::is_some)
            && self.out_vpov.iter().all(Option::is_some)
            && self.configured_in_w == in_w
            && self.configured_in_h == in_h
            && self.configured_out_w == out_w
            && self.configured_out_h == out_h
            && self.configured_fps_num == eff_fps_num
            && self.configured_fps_den == eff_fps_den;
        if same_geom
            && self.configured_yuv_matrix == yuv_matrix
            && self.configured_nominal_range == nominal_range
        {
            return Ok(());
        }

        if !same_geom {
            self.vpiv_cache.clear();
            self.last_src_rect = None;
            self.last_dst_rect = None;
            self.out_ring_idx = 0;

            let frame_rate = DXGI_RATIONAL {
                Numerator: eff_fps_num,
                Denominator: eff_fps_den,
            };
            let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: frame_rate,
                InputWidth: in_w,
                InputHeight: in_h,
                OutputFrameRate: frame_rate,
                OutputWidth: out_w,
                OutputHeight: out_h,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let vp_enum = video_device
                .CreateVideoProcessorEnumerator(&content_desc)
                .map_err(|e| format!("CreateVideoProcessorEnumerator 失败: {e}"))?;
            // Pick the first rate-conversion cap requiring PastFrames == 0 && FutureFrames == 0
            // so drivers never engage temporal motion-adaptive deinterlacing on progressive streams.
            let mut rate_conv_idx = 0u32;
            let mut vp_caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
            if vp_enum.GetVideoProcessorCaps(&mut vp_caps).is_ok() {
                for i in 0..vp_caps.RateConversionCapsCount {
                    let mut rc_caps = D3D11_VIDEO_PROCESSOR_RATE_CONVERSION_CAPS::default();
                    if vp_enum
                        .GetVideoProcessorRateConversionCaps(i, &mut rc_caps)
                        .is_ok()
                        && rc_caps.PastFrames == 0
                        && rc_caps.FutureFrames == 0
                    {
                        rate_conv_idx = i;
                        break;
                    }
                }
            }
            let vp = video_device
                .CreateVideoProcessor(&vp_enum, rate_conv_idx)
                .map_err(|e| format!("CreateVideoProcessor 失败: {e}"))?;

            let tex_desc = Self::bgra_output_tex_desc(out_w, out_h);
            let vpov_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };

            let mut new_out_tex: [Option<ID3D11Texture2D>; DXVA_OUT_RING_SLOTS] =
                std::array::from_fn(|_| None);
            let mut new_out_vpov: [Option<ID3D11VideoProcessorOutputView>; DXVA_OUT_RING_SLOTS] =
                std::array::from_fn(|_| None);
            for i in 0..DXVA_OUT_RING_SLOTS {
                let mut out_tex_opt: Option<ID3D11Texture2D> = None;
                self.d3d_dev
                    .CreateTexture2D(&tex_desc, None, Some(&mut out_tex_opt))
                    .map_err(|e| format!("CreateTexture2D(BGRA) 失败: {e}"))?;
                let out_tex =
                    out_tex_opt.ok_or_else(|| "CreateTexture2D 返回空纹理".to_string())?;

                let mut vpov_opt: Option<ID3D11VideoProcessorOutputView> = None;
                video_device
                    .CreateVideoProcessorOutputView(
                        &out_tex,
                        &vp_enum,
                        &vpov_desc,
                        Some(&mut vpov_opt),
                    )
                    .map_err(|e| format!("CreateVideoProcessorOutputView 失败: {e}"))?;
                let out_vpov =
                    vpov_opt.ok_or_else(|| "CreateVideoProcessorOutputView 返回空".to_string())?;

                new_out_tex[i] = Some(out_tex);
                new_out_vpov[i] = Some(out_vpov);
            }

            self.vp_enum = Some(vp_enum);
            self.vp = Some(vp);
            self.out_tex = new_out_tex;
            self.out_vpov = new_out_vpov;
            self.out_leases = std::array::from_fn(|_| Arc::new(()));
            self.configured_in_w = in_w;
            self.configured_in_h = in_h;
            self.configured_out_w = out_w;
            self.configured_out_h = out_h;
            self.configured_fps_num = eff_fps_num;
            self.configured_fps_den = eff_fps_den;
        }

        if let Some(ref vp) = self.vp {
            let _mt = MultithreadGuard::enter(self.multithread.as_ref());
            video_ctx.VideoProcessorSetStreamFrameFormat(
                vp,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            video_ctx.VideoProcessorSetStreamOutputRate(
                vp,
                0,
                D3D11_VIDEO_PROCESSOR_OUTPUT_RATE_NORMAL,
                false,
                None,
            );
            video_ctx.VideoProcessorSetStreamAutoProcessingMode(vp, 0, false);
            video_ctx.VideoProcessorSetOutputAlphaFillMode(
                vp,
                D3D11_VIDEO_PROCESSOR_ALPHA_FILL_MODE_OPAQUE,
                0,
            );
            let bt709_bit = if yuv_matrix == MFVideoTransferMatrix_BT601.0 as u32 {
                0u32
            } else {
                1u32 << 2
            };
            let nom_bits = if nominal_range == MFNominalRange_0_255.0 as u32 {
                2u32 << 4
            } else {
                1u32 << 4
            };
            let in_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                _bitfield: bt709_bit | nom_bits,
            };
            let out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                _bitfield: 2u32 << 4, // Full-range sRGB 0..255
            };
            video_ctx.VideoProcessorSetStreamColorSpace(vp, 0, &in_cs);
            video_ctx.VideoProcessorSetOutputColorSpace(vp, &out_cs);
            self.configured_yuv_matrix = yuv_matrix;
            self.configured_nominal_range = nominal_range;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn blit_to_bgra(
        &mut self,
        src_tex: &ID3D11Texture2D,
        src_desc: &D3D11_TEXTURE2D_DESC,
        subresource_index: u32,
        crop_x: u32,
        crop_y: u32,
        crop_w: u32,
        crop_h: u32,
        out_w: u32,
        out_h: u32,
        fps_num: u32,
        fps_den: u32,
        yuv_matrix: u32,
        nominal_range: u32,
    ) -> Result<(ID3D11Texture2D, Option<Arc<()>>), String> {
        let mgr = self.mgr.clone();
        let _dev_lock = DxgiDeviceLockGuard::lock(&mgr, self.h_device)?;
        self.ensure_processor(
            src_desc.Width,
            src_desc.Height,
            out_w,
            out_h,
            fps_num,
            fps_den,
            yuv_matrix,
            nominal_range,
        )?;

        let video_device = self
            .video_device
            .as_ref()
            .ok_or_else(|| "ID3D11VideoDevice 不可用".to_string())?;
        let mip_levels = src_desc.MipLevels.max(1);
        let mip_slice = subresource_index % mip_levels;
        let array_slice = subresource_index / mip_levels;
        let vpiv = if src_desc.ArraySize > 1 {
            let vpiv_key = (src_tex.as_raw() as usize, subresource_index);
            if let Some(cached) = self.vpiv_cache.get(&vpiv_key) {
                cached.clone()
            } else {
                if self.vpiv_cache.len() >= MAX_CACHED_VPIVS {
                    self.vpiv_cache.clear();
                }
                let created = Self::create_vpiv(
                    video_device,
                    self.vp_enum.as_ref().unwrap(),
                    src_tex,
                    mip_slice,
                    array_slice,
                )?;
                self.vpiv_cache.insert(vpiv_key, created.clone());
                created
            }
        } else {
            // Do not cache single-slice per-sample textures in vpiv_cache so VRAM is never pinned.
            Self::create_vpiv(
                video_device,
                self.vp_enum.as_ref().unwrap(),
                src_tex,
                mip_slice,
                array_slice,
            )?
        };

        let clamped_x = crop_x.min(src_desc.Width.saturating_sub(1));
        let clamped_y = crop_y.min(src_desc.Height.saturating_sub(1));
        let clamped_r = clamped_x
            .saturating_add(crop_w)
            .min(src_desc.Width)
            .max(clamped_x + 1);
        let clamped_b = clamped_y
            .saturating_add(crop_h)
            .min(src_desc.Height)
            .max(clamped_y + 1);
        let src_rect = RECT {
            left: clamped_x as i32,
            top: clamped_y as i32,
            right: clamped_r as i32,
            bottom: clamped_b as i32,
        };
        let dst_rect = RECT {
            left: 0,
            top: 0,
            right: out_w as i32,
            bottom: out_h as i32,
        };

        let (out_tex, out_vpov, lease) = if let Some((ring_slot, lease_token)) =
            acquire_free_dxva_ring_slot(&self.out_leases, &mut self.out_ring_idx)
        {
            (
                self.out_tex[ring_slot].as_ref().unwrap().clone(),
                self.out_vpov[ring_slot].as_ref().unwrap().clone(),
                Some(lease_token),
            )
        } else {
            // Every pooled ring slot is simultaneously leased in-flight: allocate a fresh
            // unpooled BGRA texture + VPOV rather than EVER overwriting a live GPU texture.
            let tex_desc = Self::bgra_output_tex_desc(out_w, out_h);
            let mut unpooled_tex_opt: Option<ID3D11Texture2D> = None;
            self.d3d_dev
                .CreateTexture2D(&tex_desc, None, Some(&mut unpooled_tex_opt))
                .map_err(|e| format!("CreateTexture2D(BGRA unpooled) 失败: {e}"))?;
            let unpooled_tex =
                unpooled_tex_opt.ok_or_else(|| "CreateTexture2D(unpooled) 返回空纹理".to_string())?;
            let vpov_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let vp_enum = self.vp_enum.as_ref().unwrap();
            let mut unpooled_vpov_opt: Option<ID3D11VideoProcessorOutputView> = None;
            video_device
                .CreateVideoProcessorOutputView(
                    &unpooled_tex,
                    vp_enum,
                    &vpov_desc,
                    Some(&mut unpooled_vpov_opt),
                )
                .map_err(|e| format!("CreateVideoProcessorOutputView(unpooled) 失败: {e}"))?;
            let unpooled_vpov = unpooled_vpov_opt
                .ok_or_else(|| "CreateVideoProcessorOutputView(unpooled) 返回空".to_string())?;
            (unpooled_tex, unpooled_vpov, None)
        };

        let update_src = self.last_src_rect.map_or(true, |r| !rect_eq(r, src_rect));
        let update_dst = self.last_dst_rect.map_or(true, |r| !rect_eq(r, dst_rect));

        let blt_res = {
            let vp = self.vp.as_ref().unwrap();
            let video_ctx = self.video_ctx.as_ref().unwrap();
            let _mt = MultithreadGuard::enter(self.multithread.as_ref());
            if update_src {
                video_ctx.VideoProcessorSetStreamSourceRect(vp, 0, true, Some(&src_rect));
            }
            if update_dst {
                video_ctx.VideoProcessorSetStreamDestRect(vp, 0, true, Some(&dst_rect));
                video_ctx.VideoProcessorSetOutputTargetRect(vp, true, Some(&dst_rect));
            }
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: ManuallyDrop::new(Some(vpiv)),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            };
            let res = video_ctx.VideoProcessorBlt(vp, &out_vpov, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            ManuallyDrop::drop(&mut stream.pInputSurfaceRight);
            if res.is_ok() {
                // Flush the D3D11 immediate context while still holding `_mt` and `_dev_lock`,
                // BEFORE returning and dropping `IMFSample` (returning the DXVA slice to the MFT).
                self.imm_ctx.Flush();
            }
            res
        };
        blt_res.map_err(|e| format!("VideoProcessorBlt 失败: {e}"))?;

        if update_src {
            self.last_src_rect = Some(src_rect);
        }
        if update_dst {
            self.last_dst_rect = Some(dst_rect);
        }
        Ok((out_tex, lease))
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn copy_via_staging(
        &mut self,
        src_tex: &ID3D11Texture2D,
        src_desc: &D3D11_TEXTURE2D_DESC,
        subresource_index: u32,
        crop_x: u32,
        crop_y: u32,
        crop_w: u32,
        crop_h: u32,
        yuv_matrix: u32,
        nominal_range: u32,
        frame_pool: &mut Vec<Arc<Vec<u8>>>,
    ) -> Result<(Arc<Vec<u8>>, u32, u32), String> {
        let mgr = self.mgr.clone();
        let _dev_lock = DxgiDeviceLockGuard::lock(&mgr, self.h_device)?;
        let _mt = MultithreadGuard::enter(self.multithread.as_ref());

        let key = (src_desc.Width, src_desc.Height, src_desc.Format.0);
        if self.staging_key != Some(key) || self.staging_tex.is_none() {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: src_desc.Width,
                Height: src_desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: src_desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging_opt: Option<ID3D11Texture2D> = None;
            self.d3d_dev
                .CreateTexture2D(&desc, None, Some(&mut staging_opt))
                .map_err(|e| format!("CreateTexture2D(staging) 失败: {e}"))?;
            self.staging_tex =
                Some(staging_opt.ok_or_else(|| "CreateTexture2D(staging) 返回空".to_string())?);
            self.staging_key = Some(key);
        }

        let staging = self.staging_tex.as_ref().unwrap();
        let dst_res: ID3D11Resource = staging
            .cast()
            .map_err(|e| format!("staging cast(ID3D11Resource) 失败: {e}"))?;
        let src_res: ID3D11Resource = src_tex
            .cast()
            .map_err(|e| format!("src cast(ID3D11Resource) 失败: {e}"))?;
        self.imm_ctx
            .CopySubresourceRegion(&dst_res, 0, 0, 0, 0, &src_res, subresource_index, None);

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        self.imm_ctx
            .Map(&dst_res, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(|e| format!("staging Map 失败: {e}"))?;

        struct UnmapGuard<'a> {
            ctx: &'a ID3D11DeviceContext,
            res: &'a ID3D11Resource,
        }
        impl Drop for UnmapGuard<'_> {
            fn drop(&mut self) {
                unsafe {
                    self.ctx.Unmap(self.res, 0);
                }
            }
        }
        let _unmap = UnmapGuard {
            ctx: &self.imm_ctx,
            res: &dst_res,
        };

        if mapped.pData.is_null() || mapped.RowPitch == 0 {
            return Err("staging 纹理映射返回空指针或零行距".to_string());
        }
        let pitch = mapped.RowPitch as usize;
        let tex_w = src_desc.Width as usize;
        let tex_h = src_desc.Height as usize;
        let base_ptr = mapped.pData as *const u8;
        let bt601 = yuv_matrix == MFVideoTransferMatrix_BT601.0 as u32;
        let full_range = nominal_range == MFNominalRange_0_255.0 as u32;

        let clamped_cx = (crop_x as usize).min(tex_w.saturating_sub(1));
        let clamped_cy = (crop_y as usize).min(tex_h.saturating_sub(1));
        let clamped_cw = (crop_w as usize).min(tex_w.saturating_sub(clamped_cx)).max(1);
        let clamped_ch = (crop_h as usize).min(tex_h.saturating_sub(clamped_cy)).max(1);
        let (out_w, out_h) = compute_video_output_size(
            clamped_cw as u32,
            clamped_ch as u32,
            MAX_HW_STAGING_DECODE_WIDTH,
        );
        let mut out_arc = acquire_pooled_bgra_arc(frame_pool, out_w, out_h);
        let conv_res = {
            let out_slice = Arc::get_mut(&mut out_arc)
                .expect("pooled BGRA buffer must be uniquely owned")
                .as_mut_slice();
            let fmt: DXGI_FORMAT = src_desc.Format;
            if fmt == DXGI_FORMAT_NV12 || fmt == DXGI_FORMAT_P010 {
                let cx = clamped_cx & !1;
                let cy = clamped_cy & !1;
                let cw = clamped_cw.min(tex_w.saturating_sub(cx));
                let ch = clamped_ch.min(tex_h.saturating_sub(cy));
                let chroma_h = div_ceil_2(tex_h);
                let y_len = pitch.saturating_mul(tex_h);
                let uv_len = pitch.saturating_mul(chroma_h);
                let y_plane = std::slice::from_raw_parts(base_ptr, y_len);
                let uv_plane = std::slice::from_raw_parts(base_ptr.add(y_len), uv_len);
                let ok = if fmt == DXGI_FORMAT_NV12 {
                    let y_off = cy * pitch + cx;
                    let uv_off = (cy >> 1) * pitch + cx;
                    match (y_plane.get(y_off..), uv_plane.get(uv_off..)) {
                        (Some(yp), Some(uvp)) => convert_nv12_to_bgra(
                            yp,
                            uvp,
                            pitch,
                            pitch,
                            cw,
                            ch,
                            out_w as usize,
                            out_h as usize,
                            bt601,
                            full_range,
                            out_slice,
                        ),
                        _ => false,
                    }
                } else {
                    let y_off = cy * pitch + cx * 2;
                    let uv_off = (cy >> 1) * pitch + cx * 2;
                    match (y_plane.get(y_off..), uv_plane.get(uv_off..)) {
                        (Some(yp), Some(uvp)) => convert_p010_to_bgra(
                            yp,
                            uvp,
                            pitch,
                            pitch,
                            cw,
                            ch,
                            out_w as usize,
                            out_h as usize,
                            bt601,
                            full_range,
                            out_slice,
                        ),
                        _ => false,
                    }
                };
                if ok {
                    Ok(())
                } else {
                    Err("DXGI 暂存纹理像素转换失败".to_string())
                }
            } else if fmt == DXGI_FORMAT_YUY2 {
                let cx = clamped_cx & !1;
                let cw = clamped_cw.min(tex_w.saturating_sub(cx));
                let total_len = pitch.saturating_mul(tex_h);
                let plane = std::slice::from_raw_parts(base_ptr, total_len);
                let off = clamped_cy * pitch + cx * 2;
                let ok = plane.get(off..).is_some_and(|p| {
                    convert_yuy2_to_bgra(
                        p,
                        pitch,
                        cw,
                        clamped_ch,
                        out_w as usize,
                        out_h as usize,
                        bt601,
                        full_range,
                        out_slice,
                    )
                });
                if ok {
                    Ok(())
                } else {
                    Err("DXGI 暂存纹理像素转换失败".to_string())
                }
            } else if fmt == DXGI_FORMAT_B8G8R8A8_UNORM
                || fmt == DXGI_FORMAT_B8G8R8X8_UNORM
                || fmt == DXGI_FORMAT_R8G8B8A8_UNORM
            {
                if pitch < tex_w.saturating_mul(4) {
                    Err("DXGI 暂存纹理行距不足".to_string())
                } else {
                    let scan0 = base_ptr.add(clamped_cy * pitch + clamped_cx * 4);
                    copy_scale_rgb32_to_bgra_opaque(
                        scan0,
                        pitch as isize,
                        clamped_cw,
                        clamped_ch,
                        out_slice,
                        out_w as usize,
                        out_h as usize,
                        fmt == DXGI_FORMAT_R8G8B8A8_UNORM,
                    );
                    Ok(())
                }
            } else {
                Err(format!("不支持的 DXGI 暂存纹理格式: {}", fmt.0))
            }
        };

        conv_res?;
        recycle_pooled_bgra(frame_pool, &out_arc);
        Ok((out_arc, out_w, out_h))
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn convert_or_copy(
        &mut self,
        src_tex: &ID3D11Texture2D,
        subresource_index: u32,
        crop_x: u32,
        crop_y: u32,
        crop_w: u32,
        crop_h: u32,
        fps_num: u32,
        fps_den: u32,
        yuv_matrix: u32,
        nominal_range: u32,
        frame_pool: &mut Vec<Arc<Vec<u8>>>,
    ) -> Result<DxvaConvertedFrame, String> {
        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
        src_tex.GetDesc(&mut src_desc);
        if src_desc.Width == 0 || src_desc.Height == 0 {
            return Err("DXVA 源纹理尺寸无效".to_string());
        }
        let eff_w = crop_w.min(src_desc.Width).max(1);
        let eff_h = crop_h.min(src_desc.Height).max(1);
        let (out_w, out_h) = compute_video_output_size(eff_w, eff_h, MAX_HW_VIDEO_DECODE_WIDTH);

        if !self.vp_disabled {
            match self.blit_to_bgra(
                src_tex,
                &src_desc,
                subresource_index,
                crop_x,
                crop_y,
                eff_w,
                eff_h,
                out_w,
                out_h,
                fps_num,
                fps_den,
                yuv_matrix,
                nominal_range,
            ) {
                Ok((texture, lease)) => {
                    return Ok(DxvaConvertedFrame::GpuTexture {
                        texture,
                        lease,
                        width: out_w,
                        height: out_h,
                    });
                }
                Err(_) => {
                    self.reset_video_processor();
                    self.vp_disabled = true;
                }
            }
        }

        let (bgra, w, h) = self.copy_via_staging(
            src_tex,
            &src_desc,
            subresource_index,
            crop_x,
            crop_y,
            eff_w,
            eff_h,
            yuv_matrix,
            nominal_range,
            frame_pool,
        )?;
        Ok(DxvaConvertedFrame::CpuBgra {
            bgra,
            width: w,
            height: h,
        })
    }
}

impl Drop for DxvaVideoPipeline {
    fn drop(&mut self) {
        self.reset_video_processor();
        self.staging_tex = None;
        self.staging_key = None;
        self.video_ctx = None;
        self.video_device = None;
        if !self.h_device.is_invalid() {
            unsafe {
                let _ = self.mgr.CloseDeviceHandle(self.h_device);
            }
            self.h_device = HANDLE::default();
        }
    }
}

fn acquire_pooled_bgra_arc(pool: &mut Vec<Arc<Vec<u8>>>, w: u32, h: u32) -> Arc<Vec<u8>> {
    let total = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if let Some(pos) = pool
        .iter()
        .position(|b| Arc::strong_count(b) == 1 && b.len() == total)
    {
        pool.swap_remove(pos)
    } else {
        Arc::new(vec![0u8; total])
    }
}

fn recycle_pooled_bgra(pool: &mut Vec<Arc<Vec<u8>>>, arc: &Arc<Vec<u8>>) {
    if pool.len() < 4 {
        pool.push(Arc::clone(arc));
    }
}

// ============================================================================
// Media Foundation Stream Reader (HW DXVA + SW Multi-Subtype)
// ============================================================================

struct MfStreamReader {
    reader: ComPtr,
    dxva: Option<DxvaVideoPipeline>,
    pixel_fmt: MfPixelFormat,
    reported_backend: BiliDecodeBackend,
    coded_w: u32,
    coded_h: u32,
    initial_display_w: u32,
    initial_display_h: u32,
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
    default_stride: i32,
    frame_rate_num: u32,
    frame_rate_den: u32,
    yuv_matrix: u32,
    nominal_range: u32,
    last_pts_sec: Option<f64>,
    prev_sample_pts_sec: Option<f64>,
    eof: bool,
    frame_pool: Vec<Arc<Vec<u8>>>,
    empty_bgra: Arc<Vec<u8>>,
}

impl MfStreamReader {
    fn open_hw(
        mf: &MfVideoRuntime,
        source: &VideoMediaSource,
        bundle: &DxvaDeviceBundle,
    ) -> Result<Self, String> {
        let pipeline = DxvaVideoPipeline::new(bundle)?;
        // Try `enable_advanced_vp = false` FIRST so Media Foundation delivers raw DXVA NV12/P010
        // surfaces straight into our progressive `ID3D11VideoProcessor` without XVP interference;
        // fall back to `true` only if raw DXVA negotiation fails.
        let (reader, pixel_fmt) = Self::create_hw_reader(mf, source, &bundle.mgr.0, false)
            .or_else(|_| Self::create_hw_reader(mf, source, &bundle.mgr.0, true))?;

        let mut s = Self {
            reader,
            dxva: Some(pipeline),
            pixel_fmt,
            reported_backend: BiliDecodeBackend::MediaFoundationHardware,
            coded_w: 0,
            coded_h: 0,
            initial_display_w: 0,
            initial_display_h: 0,
            crop_x: 0,
            crop_y: 0,
            crop_w: 0,
            crop_h: 0,
            default_stride: 0,
            frame_rate_num: 30,
            frame_rate_den: 1,
            yuv_matrix: 0,
            nominal_range: 0,
            last_pts_sec: None,
            prev_sample_pts_sec: None,
            eof: false,
            frame_pool: Vec::with_capacity(4),
            empty_bgra: Arc::new(Vec::new()),
        };
        s.refresh_geometry()?;
        s.initial_display_w = s.crop_w;
        s.initial_display_h = s.crop_h;
        Ok(s)
    }

    fn open_sw(mf: &MfVideoRuntime, source: &VideoMediaSource) -> Result<Self, String> {
        let (reader, pixel_fmt) = Self::create_sw_reader(mf, source, true)
            .or_else(|_| Self::create_sw_reader(mf, source, false))?;

        let mut s = Self {
            reader,
            dxva: None,
            pixel_fmt,
            reported_backend: BiliDecodeBackend::MediaFoundationSoftware,
            coded_w: 0,
            coded_h: 0,
            initial_display_w: 0,
            initial_display_h: 0,
            crop_x: 0,
            crop_y: 0,
            crop_w: 0,
            crop_h: 0,
            default_stride: 0,
            frame_rate_num: 30,
            frame_rate_den: 1,
            yuv_matrix: 0,
            nominal_range: 0,
            last_pts_sec: None,
            prev_sample_pts_sec: None,
            eof: false,
            frame_pool: Vec::with_capacity(4),
            empty_bgra: Arc::new(Vec::new()),
        };
        s.refresh_geometry()?;
        s.initial_display_w = s.crop_w;
        s.initial_display_h = s.crop_h;
        Ok(s)
    }

    fn create_hw_reader(
        mf: &MfVideoRuntime,
        source: &VideoMediaSource,
        mgr: &IMFDXGIDeviceManager,
        enable_advanced_vp: bool,
    ) -> Result<(ComPtr, MfPixelFormat), String> {
        unsafe {
            let mut attrs_raw: *mut c_void = std::ptr::null_mut();
            let hr = (mf.fn_create_attributes)(&mut attrs_raw, 4);
            let attrs = ComPtr::from_raw_opt(attrs_raw)
                .ok_or_else(|| format!("MFCreateAttributes 失败: 0x{:08X}", hr.0 as u32))?;
            let hr_mgr = (attrs.vtbl::<MfAttributesVtbl>().set_unknown)(
                attrs.as_raw(),
                &MF_SOURCE_READER_D3D_MANAGER,
                mgr.as_raw(),
            );
            if hr_mgr.is_err() {
                return Err(format!(
                    "SetUnknown(MF_SOURCE_READER_D3D_MANAGER) 失败: 0x{:08X}",
                    hr_mgr.0 as u32
                ));
            }
            let _ = (attrs.vtbl::<MfAttributesVtbl>().set_uint32)(
                attrs.as_raw(),
                &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
                1,
            );
            if enable_advanced_vp {
                let _ = (attrs.vtbl::<MfAttributesVtbl>().set_uint32)(
                    attrs.as_raw(),
                    &MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
                    1,
                );
            }

            let wide = source.to_mf_url_wide();
            let mut reader_raw: *mut c_void = std::ptr::null_mut();
            let hr = (mf.fn_create_source_reader)(wide.as_ptr(), attrs.as_raw(), &mut reader_raw);
            let reader = ComPtr::from_raw_opt(reader_raw).ok_or_else(|| {
                format!(
                    "MFCreateSourceReaderFromURL(DXVA) 失败: 0x{:08X}",
                    hr.0 as u32
                )
            })?;

            const HW_FORMATS: [MfPixelFormat; 4] = [
                MfPixelFormat::Nv12,
                MfPixelFormat::P010,
                MfPixelFormat::Rgb32,
                MfPixelFormat::Argb32,
            ];
            let fmt = Self::negotiate_output_subtype(mf, &reader, &HW_FORMATS)?;
            Ok((reader, fmt))
        }
    }

    fn create_sw_reader(
        mf: &MfVideoRuntime,
        source: &VideoMediaSource,
        enable_video_processing: bool,
    ) -> Result<(ComPtr, MfPixelFormat), String> {
        unsafe {
            let mut attrs_raw: *mut c_void = std::ptr::null_mut();
            let hr = (mf.fn_create_attributes)(&mut attrs_raw, 3);
            let attrs = ComPtr::from_raw_opt(attrs_raw)
                .ok_or_else(|| format!("MFCreateAttributes 失败: 0x{:08X}", hr.0 as u32))?;
            let _ = (attrs.vtbl::<MfAttributesVtbl>().set_uint32)(
                attrs.as_raw(),
                &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
                0,
            );
            let _ = (attrs.vtbl::<MfAttributesVtbl>().set_uint32)(
                attrs.as_raw(),
                &MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
                u32::from(enable_video_processing),
            );

            let wide = source.to_mf_url_wide();
            let mut reader_raw: *mut c_void = std::ptr::null_mut();
            let hr = (mf.fn_create_source_reader)(wide.as_ptr(), attrs.as_raw(), &mut reader_raw);
            let reader = ComPtr::from_raw_opt(reader_raw)
                .ok_or_else(|| format!("打开视频软解解码器失败: 0x{:08X}", hr.0 as u32))?;

            const SW_FORMATS: [MfPixelFormat; 6] = [
                MfPixelFormat::Rgb32,
                MfPixelFormat::Argb32,
                MfPixelFormat::Nv12,
                MfPixelFormat::Iyuv,
                MfPixelFormat::Yuy2,
                MfPixelFormat::P010,
            ];
            let fmt = Self::negotiate_output_subtype(mf, &reader, &SW_FORMATS)?;
            Ok((reader, fmt))
        }
    }

    unsafe fn negotiate_output_subtype(
        mf: &MfVideoRuntime,
        reader: &ComPtr,
        candidates: &[MfPixelFormat],
    ) -> Result<MfPixelFormat, String> {
        let mut last_hr = HRESULT(0);
        for &fmt in candidates {
            let mut mtype_raw: *mut c_void = std::ptr::null_mut();
            let hr_mt = (mf.fn_create_media_type)(&mut mtype_raw);
            let mtype = ComPtr::from_raw_opt(mtype_raw)
                .ok_or_else(|| format!("MFCreateMediaType 失败: 0x{:08X}", hr_mt.0 as u32))?;
            let _ = (mtype.vtbl::<MfAttributesVtbl>().set_guid)(
                mtype.as_raw(),
                &MF_MT_MAJOR_TYPE,
                &MF_MEDIA_TYPE_VIDEO,
            );
            let subtype = fmt.guid();
            let _ = (mtype.vtbl::<MfAttributesVtbl>().set_guid)(
                mtype.as_raw(),
                &MF_MT_SUBTYPE,
                &subtype,
            );
            let hr = (reader.vtbl::<MfSourceReaderVtbl>().set_current_media_type)(
                reader.as_raw(),
                MF_SOURCE_READER_FIRST_VIDEO_STREAM,
                std::ptr::null(),
                mtype.as_raw(),
            );
            if hr.is_ok() {
                return Ok(fmt);
            }
            last_hr = hr;
        }
        Err(format!("配置视频输出像素格式失败: 0x{:08X}", last_hr.0 as u32))
    }

    fn refresh_geometry(&mut self) -> Result<(), String> {
        unsafe {
            let mut cur_raw: *mut c_void = std::ptr::null_mut();
            let hr = (self.reader.vtbl::<MfSourceReaderVtbl>().get_current_media_type)(
                self.reader.as_raw(),
                MF_SOURCE_READER_FIRST_VIDEO_STREAM,
                &mut cur_raw,
            );
            let cur = ComPtr::from_raw_opt(cur_raw)
                .ok_or_else(|| format!("GetCurrentMediaType 失败: 0x{:08X}", hr.0 as u32))?;

            let mut subtype = GUID_NULL;
            if (cur.vtbl::<MfAttributesVtbl>().get_guid)(cur.as_raw(), &MF_MT_SUBTYPE, &mut subtype)
                .is_ok()
            {
                if let Some(fmt) = MfPixelFormat::from_guid(subtype) {
                    self.pixel_fmt = fmt;
                }
            }

            let mut packed = 0u64;
            let hr = (cur.vtbl::<MfAttributesVtbl>().get_uint64)(
                cur.as_raw(),
                &MF_MT_FRAME_SIZE,
                &mut packed,
            );
            if hr.is_err() {
                return Err(format!("读取视频分辨率失败: 0x{:08X}", hr.0 as u32));
            }
            let w = (packed >> 32) as u32;
            let h = (packed & 0xFFFF_FFFF) as u32;
            if w == 0 || h == 0 || w > MAX_SOURCE_VIDEO_DIM || h > MAX_SOURCE_VIDEO_DIM {
                return Err(format!("不支持的视频分辨率: {w}x{h}"));
            }

            let aperture = read_mf_video_area(&cur, &MF_MT_MINIMUM_DISPLAY_APERTURE)
                .or_else(|| read_mf_video_area(&cur, &MF_MT_GEOMETRIC_APERTURE))
                .or_else(|| read_mf_video_area(&cur, &MF_MT_PAN_SCAN_APERTURE));
            let (cx, cy, cw, ch) = compute_clean_display_crop(
                w,
                h,
                aperture,
                self.initial_display_w,
                self.initial_display_h,
            );

            let mut stride_u32 = 0u32;
            let fallback_stride = self.pixel_fmt.default_stride(w);
            let stride = if (cur.vtbl::<MfAttributesVtbl>().get_uint32)(
                cur.as_raw(),
                &MF_MT_DEFAULT_STRIDE,
                &mut stride_u32,
            )
            .is_ok()
                && stride_u32 != 0
            {
                stride_u32 as i32
            } else {
                fallback_stride
            };

            let mut fps_packed = 0u64;
            let (frame_rate_num, frame_rate_den) = if (cur.vtbl::<MfAttributesVtbl>().get_uint64)(
                cur.as_raw(),
                &MF_MT_FRAME_RATE,
                &mut fps_packed,
            )
            .is_ok()
            {
                let num = (fps_packed >> 32) as u32;
                let den = (fps_packed & 0xFFFF_FFFF) as u32;
                if num > 0 && den > 0 {
                    let fps = (num as f64) / (den as f64);
                    if (1.0..=240.0).contains(&fps) {
                        (num, den)
                    } else {
                        (30, 1)
                    }
                } else {
                    (30, 1)
                }
            } else {
                (30, 1)
            };

            let mut yuv_matrix = 0u32;
            let _ = (cur.vtbl::<MfAttributesVtbl>().get_uint32)(
                cur.as_raw(),
                &MF_MT_YUV_MATRIX,
                &mut yuv_matrix,
            );
            let mut nominal_range = 0u32;
            let _ = (cur.vtbl::<MfAttributesVtbl>().get_uint32)(
                cur.as_raw(),
                &MF_MT_VIDEO_NOMINAL_RANGE,
                &mut nominal_range,
            );

            self.coded_w = w;
            self.coded_h = h;
            self.crop_x = cx;
            self.crop_y = cy;
            self.crop_w = cw.max(1);
            self.crop_h = ch.max(1);
            self.default_stride = stride;
            self.frame_rate_num = frame_rate_num;
            self.frame_rate_den = frame_rate_den;
            self.yuv_matrix = yuv_matrix;
            self.nominal_range = nominal_range;
            if let Some(ref mut dxva) = self.dxva {
                dxva.on_media_type_changed();
            }
            Ok(())
        }
    }

    fn seek_to(&mut self, pos_sec: f64) {
        unsafe {
            let clamped = pos_sec.max(0.0);
            let pos_100ns = (clamped * 10_000_000.0).round() as i64;
            let pv = PropVariantI8 {
                vt: 20, // VT_I8
                reserved1: 0,
                reserved2: 0,
                reserved3: 0,
                val: pos_100ns,
                pad: 0,
            };
            let _ = (self.reader.vtbl::<MfSourceReaderVtbl>().flush)(
                self.reader.as_raw(),
                MF_SOURCE_READER_FIRST_VIDEO_STREAM,
            );
            let _ = (self.reader.vtbl::<MfSourceReaderVtbl>().set_current_position)(
                self.reader.as_raw(),
                &GUID_NULL,
                &pv,
            );
            if let Some(ref mut dxva) = self.dxva {
                dxva.clear_vpiv_cache();
            }
            self.eof = false;
            self.last_pts_sec = Some(clamped);
            self.prev_sample_pts_sec = None;
        }
    }

    fn read_frame(
        &mut self,
        decode_pixels: bool,
        seq: u64,
    ) -> Result<Option<DecodedVideoFrame>, String> {
        unsafe {
            let mut actual_idx = 0u32;
            let mut flags = 0u32;
            let mut ts_100ns = 0i64;
            let mut sample_raw: *mut c_void = std::ptr::null_mut();
            let hr = (self.reader.vtbl::<MfSourceReaderVtbl>().read_sample)(
                self.reader.as_raw(),
                MF_SOURCE_READER_FIRST_VIDEO_STREAM,
                0,
                &mut actual_idx,
                &mut flags,
                &mut ts_100ns,
                &mut sample_raw,
            );
            if hr.is_err() {
                return Err(format!("视频帧读取失败: 0x{:08X}", hr.0 as u32));
            }
            let sample = ComPtr::from_raw_opt(sample_raw);
            if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) != 0 {
                self.refresh_geometry()?;
            }
            if (flags & MF_SOURCE_READERF_ENDOFSTREAM) != 0 {
                self.eof = true;
                return Ok(None);
            }
            let Some(sample) = sample else {
                return Ok(None);
            };
            let mut disc_val = 0u32;
            let discontinuity = (sample.vtbl::<MfSampleVtbl>().base.get_uint32)(
                sample.as_raw(),
                &MFSampleExtension_Discontinuity,
                &mut disc_val,
            )
            .is_ok()
                && disc_val != 0;
            let pts_sec = sanitize_sample_pts_sec(ts_100ns, self.prev_sample_pts_sec, discontinuity);
            self.prev_sample_pts_sec = Some(pts_sec);
            self.last_pts_sec = Some(pts_sec);
            if !decode_pixels {
                return Ok(None);
            }

            let mut first_buf: Option<ComPtr> = None;
            if self.dxva.is_some() {
                let mut buf_raw: *mut c_void = std::ptr::null_mut();
                let hr_buf = (sample.vtbl::<MfSampleVtbl>().get_buffer_by_index)(
                    sample.as_raw(),
                    0,
                    &mut buf_raw,
                );
                if hr_buf.is_ok() {
                    if let Some(buf) = ComPtr::from_raw_opt(buf_raw) {
                        let mut dxgi_raw: *mut c_void = std::ptr::null_mut();
                        let hr_qi = (buf.vtbl::<UnknownVtbl>().query_interface)(
                            buf.as_raw(),
                            &IMFDXGIBuffer::IID,
                            &mut dxgi_raw,
                        );
                        if hr_qi.is_ok() && !dxgi_raw.is_null() {
                            let dxgi_buf = IMFDXGIBuffer::from_raw(dxgi_raw);
                            let mut src_tex_raw: *mut c_void = std::ptr::null_mut();
                            dxgi_buf
                                .GetResource(&ID3D11Texture2D::IID, &mut src_tex_raw)
                                .map_err(|e| format!("IMFDXGIBuffer::GetResource 失败: {e}"))?;
                            if src_tex_raw.is_null() {
                                return Err("IMFDXGIBuffer::GetResource 返回空指针".to_string());
                            }
                            let src_tex = ID3D11Texture2D::from_raw(src_tex_raw);
                            let subresource_index = dxgi_buf.GetSubresourceIndex().unwrap_or(0);
                            let converted = {
                                let pipe = self.dxva.as_mut().unwrap();
                                pipe.convert_or_copy(
                                    &src_tex,
                                    subresource_index,
                                    self.crop_x,
                                    self.crop_y,
                                    self.crop_w,
                                    self.crop_h,
                                    self.frame_rate_num,
                                    self.frame_rate_den,
                                    self.yuv_matrix,
                                    self.nominal_range,
                                    &mut self.frame_pool,
                                )?
                            };
                            self.reported_backend = BiliDecodeBackend::MediaFoundationHardware;
                            return Ok(Some(match converted {
                                DxvaConvertedFrame::GpuTexture {
                                    texture,
                                    lease,
                                    width,
                                    height,
                                } => DecodedVideoFrame {
                                    width,
                                    height,
                                    pts_sec,
                                    frame_seq: seq,
                                    bgra: Arc::clone(&self.empty_bgra),
                                    dxgi_texture: Some(texture),
                                    dxgi_lease: lease,
                                    backend: BiliDecodeBackend::MediaFoundationHardware,
                                },
                                DxvaConvertedFrame::CpuBgra {
                                    bgra,
                                    width,
                                    height,
                                } => DecodedVideoFrame {
                                    width,
                                    height,
                                    pts_sec,
                                    frame_seq: seq,
                                    bgra,
                                    dxgi_texture: None,
                                    dxgi_lease: None,
                                    backend: BiliDecodeBackend::MediaFoundationHardware,
                                },
                            }));
                        }
                        first_buf = Some(buf);
                    }
                }
                // Media Foundation did not return an `IMFDXGIBuffer` — it decoded on CPU, so
                // report software honestly rather than claiming hardware acceleration.
                self.reported_backend = BiliDecodeBackend::MediaFoundationSoftware;
            }

            let mut buf_raw: *mut c_void = std::ptr::null_mut();
            let hr_buf = (sample.vtbl::<MfSampleVtbl>().convert_to_contiguous_buffer)(
                sample.as_raw(),
                &mut buf_raw,
            );
            let buf = match ComPtr::from_raw_opt(buf_raw).or(first_buf) {
                Some(b) => b,
                None => {
                    return Err(format!("转换视频帧缓冲区失败: 0x{:08X}", hr_buf.0 as u32));
                }
            };

            let cap = compute_sw_decode_cap(self.crop_w);
            let (dst_w, dst_h) = compute_video_output_size(self.crop_w, self.crop_h, cap);
            let bt601 = self.yuv_matrix == MFVideoTransferMatrix_BT601.0 as u32;
            let full_range = self.nominal_range == MFNominalRange_0_255.0 as u32;
            let pixel_fmt = self.pixel_fmt;
            let coded_w = self.coded_w as usize;
            let coded_h = self.coded_h as usize;
            let crop_x = self.crop_x as usize;
            let crop_y = self.crop_y as usize;
            let crop_w = self.crop_w as usize;
            let crop_h = self.crop_h as usize;
            let default_stride = self.default_stride;

            let mut out_arc = acquire_pooled_bgra_arc(&mut self.frame_pool, dst_w, dst_h);
            let copied = {
                let out = Arc::get_mut(&mut out_arc)
                    .expect("pooled BGRA buffer must be uniquely owned")
                    .as_mut_slice();
                let mut copied = false;
                let mut buf2d_raw: *mut c_void = std::ptr::null_mut();
                if (buf.vtbl::<UnknownVtbl>().query_interface)(
                    buf.as_raw(),
                    &IID_IMF2DBUFFER,
                    &mut buf2d_raw,
                )
                .is_ok()
                {
                    if let Some(b2d) = ComPtr::from_raw_opt(buf2d_raw) {
                        let mut scan0: *mut u8 = std::ptr::null_mut();
                        let mut pitch: i32 = 0;
                        if (b2d.vtbl::<Mf2dBufferVtbl>().lock2d)(
                            b2d.as_raw(),
                            &mut scan0,
                            &mut pitch,
                        )
                        .is_ok()
                        {
                            if !scan0.is_null() && pitch != 0 {
                                copied = decode_cpu_buffer_to_bgra(
                                    pixel_fmt,
                                    scan0,
                                    pitch as isize,
                                    None,
                                    coded_w,
                                    coded_h,
                                    crop_x,
                                    crop_y,
                                    crop_w,
                                    crop_h,
                                    dst_w as usize,
                                    dst_h as usize,
                                    bt601,
                                    full_range,
                                    out,
                                );
                            }
                            let _ = (b2d.vtbl::<Mf2dBufferVtbl>().unlock2d)(b2d.as_raw());
                        }
                    }
                }

                if !copied {
                    let mut data_ptr: *mut u8 = std::ptr::null_mut();
                    let mut max_len = 0u32;
                    let mut cur_len = 0u32;
                    if (buf.vtbl::<MfMediaBufferVtbl>().lock)(
                        buf.as_raw(),
                        &mut data_ptr,
                        &mut max_len,
                        &mut cur_len,
                    )
                    .is_ok()
                    {
                        let stride = if default_stride != 0 {
                            default_stride as isize
                        } else {
                            pixel_fmt.default_stride(coded_w as u32) as isize
                        };
                        let avail = cur_len as usize;
                        let abs_stride = stride.unsigned_abs();
                        if !data_ptr.is_null() && abs_stride > 0 && avail > 0 {
                            let (scan0, signed_pitch) = if stride < 0
                                && matches!(pixel_fmt, MfPixelFormat::Rgb32 | MfPixelFormat::Argb32)
                            {
                                if coded_h > 0
                                    && coded_h
                                        .checked_mul(abs_stride)
                                        .is_some_and(|need| need <= avail)
                                {
                                    (data_ptr.add(abs_stride * (coded_h - 1)), stride)
                                } else {
                                    (std::ptr::null_mut(), 0)
                                }
                            } else {
                                (data_ptr, stride)
                            };
                            if !scan0.is_null() && signed_pitch != 0 {
                                copied = decode_cpu_buffer_to_bgra(
                                    pixel_fmt,
                                    scan0,
                                    signed_pitch,
                                    Some(avail),
                                    coded_w,
                                    coded_h,
                                    crop_x,
                                    crop_y,
                                    crop_w,
                                    crop_h,
                                    dst_w as usize,
                                    dst_h as usize,
                                    bt601,
                                    full_range,
                                    out,
                                );
                            }
                        }
                        let _ = (buf.vtbl::<MfMediaBufferVtbl>().unlock)(buf.as_raw());
                    }
                }
                copied
            };

            if !copied {
                return Err("无法锁定或转换视频帧像素缓冲区".to_string());
            }
            recycle_pooled_bgra(&mut self.frame_pool, &out_arc);

            Ok(Some(DecodedVideoFrame {
                width: dst_w,
                height: dst_h,
                pts_sec,
                frame_seq: seq,
                bgra: out_arc,
                dxgi_texture: None,
                dxgi_lease: None,
                backend: self.reported_backend,
            }))
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn decode_cpu_buffer_to_bgra(
    fmt: MfPixelFormat,
    scan0: *const u8,
    pitch: isize,
    avail_bytes: Option<usize>,
    coded_w: usize,
    coded_h: usize,
    crop_x: usize,
    crop_y: usize,
    crop_w: usize,
    crop_h: usize,
    dst_w: usize,
    dst_h: usize,
    bt601: bool,
    full_range: bool,
    dst: &mut [u8],
) -> bool {
    if scan0.is_null() || coded_w == 0 || coded_h == 0 || crop_w == 0 || crop_h == 0 {
        return false;
    }
    let abs_pitch = pitch.unsigned_abs();
    if abs_pitch < fmt.min_row_bytes(coded_w) {
        return false;
    }
    let cx = crop_x.min(coded_w.saturating_sub(1));
    let cy = crop_y.min(coded_h.saturating_sub(1));
    let cw = crop_w.min(coded_w.saturating_sub(cx));
    let ch = crop_h.min(coded_h.saturating_sub(cy));
    if cw == 0 || ch == 0 {
        return false;
    }

    match fmt {
        MfPixelFormat::Rgb32 | MfPixelFormat::Argb32 => {
            if let Some(avail) = avail_bytes {
                let need = match coded_h.checked_mul(abs_pitch) {
                    Some(n) => n,
                    None => return false,
                };
                if avail < need {
                    return false;
                }
            }
            let cropped = scan0.offset(cy as isize * pitch).add(cx * 4);
            copy_scale_rgb32_to_bgra_opaque(cropped, pitch, cw, ch, dst, dst_w, dst_h, false);
            true
        }
        MfPixelFormat::Nv12 | MfPixelFormat::P010 => {
            if pitch <= 0 {
                return false;
            }
            let stride = pitch as usize;
            let chroma_h = div_ceil_2(coded_h);
            let y_len = match stride.checked_mul(coded_h) {
                Some(n) => n,
                None => return false,
            };
            let uv_len = match stride.checked_mul(chroma_h) {
                Some(n) => n,
                None => return false,
            };
            let total = match y_len.checked_add(uv_len) {
                Some(n) => n,
                None => return false,
            };
            if avail_bytes.is_some_and(|a| a < total) {
                return false;
            }
            let y_plane = std::slice::from_raw_parts(scan0, y_len);
            let uv_plane = std::slice::from_raw_parts(scan0.add(y_len), uv_len);
            let ecx = cx & !1;
            let ecy = cy & !1;
            let ecw = cw.min(coded_w.saturating_sub(ecx));
            let ech = ch.min(coded_h.saturating_sub(ecy));
            if fmt == MfPixelFormat::Nv12 {
                let y_off = ecy * stride + ecx;
                let uv_off = (ecy >> 1) * stride + ecx;
                match (y_plane.get(y_off..), uv_plane.get(uv_off..)) {
                    (Some(yp), Some(uvp)) => convert_nv12_to_bgra(
                        yp, uvp, stride, stride, ecw, ech, dst_w, dst_h, bt601, full_range, dst,
                    ),
                    _ => false,
                }
            } else {
                let y_off = ecy * stride + ecx * 2;
                let uv_off = (ecy >> 1) * stride + ecx * 2;
                match (y_plane.get(y_off..), uv_plane.get(uv_off..)) {
                    (Some(yp), Some(uvp)) => convert_p010_to_bgra(
                        yp, uvp, stride, stride, ecw, ech, dst_w, dst_h, bt601, full_range, dst,
                    ),
                    _ => false,
                }
            }
        }
        MfPixelFormat::Iyuv => {
            if pitch <= 0 {
                return false;
            }
            let y_stride = pitch as usize;
            let uv_stride = div_ceil_2(y_stride);
            let chroma_h = div_ceil_2(coded_h);
            let y_len = match y_stride.checked_mul(coded_h) {
                Some(n) => n,
                None => return false,
            };
            let uv_len = match uv_stride.checked_mul(chroma_h) {
                Some(n) => n,
                None => return false,
            };
            let total = match y_len.checked_add(uv_len).and_then(|n| n.checked_add(uv_len)) {
                Some(n) => n,
                None => return false,
            };
            if avail_bytes.is_some_and(|a| a < total) {
                return false;
            }
            let y_plane = std::slice::from_raw_parts(scan0, y_len);
            let u_plane = std::slice::from_raw_parts(scan0.add(y_len), uv_len);
            let v_plane = std::slice::from_raw_parts(scan0.add(y_len + uv_len), uv_len);
            let ecx = cx & !1;
            let ecy = cy & !1;
            let ecw = cw.min(coded_w.saturating_sub(ecx));
            let ech = ch.min(coded_h.saturating_sub(ecy));
            let y_off = ecy * y_stride + ecx;
            let uv_off = (ecy >> 1) * uv_stride + (ecx >> 1);
            match (
                y_plane.get(y_off..),
                u_plane.get(uv_off..),
                v_plane.get(uv_off..),
            ) {
                (Some(yp), Some(up), Some(vp)) => convert_iyuv_to_bgra(
                    yp, up, vp, y_stride, uv_stride, uv_stride, ecw, ech, dst_w, dst_h, bt601,
                    full_range, dst,
                ),
                _ => false,
            }
        }
        MfPixelFormat::Yuy2 => {
            if pitch <= 0 {
                return false;
            }
            let stride = pitch as usize;
            let total = match stride.checked_mul(coded_h) {
                Some(n) => n,
                None => return false,
            };
            if avail_bytes.is_some_and(|a| a < total) {
                return false;
            }
            let plane = std::slice::from_raw_parts(scan0, total);
            let ecx = cx & !1;
            let ecw = cw.min(coded_w.saturating_sub(ecx));
            let off = cy * stride + ecx * 2;
            plane.get(off..).is_some_and(|p| {
                convert_yuy2_to_bgra(p, stride, ecw, ch, dst_w, dst_h, bt601, full_range, dst)
            })
        }
    }
}

// ============================================================================
// Optional Local `ffmpeg.exe` Software Fallback Reader
// ============================================================================

struct FfmpegStreamReader {
    exe: PathBuf,
    input: String,
    width: u32,
    height: u32,
    fps: f64,
    child: Option<Child>,
    next_pts_sec: f64,
    last_pts_sec: Option<f64>,
    eof: bool,
    ever_produced_frame: bool,
    frame_pool: Vec<Arc<Vec<u8>>>,
}

impl FfmpegStreamReader {
    fn open(exe: PathBuf, input: String, hint_w: u32, hint_h: u32) -> Result<Self, String> {
        let (base_w, base_h) = if hint_w > 0 && hint_h > 0 {
            (hint_w, hint_h)
        } else {
            (1280, 720)
        };
        let (mut w, mut h) = compute_video_output_size(base_w, base_h, compute_sw_decode_cap(base_w));
        if w >= 4 && (w & 1) != 0 {
            w -= 1;
        }
        if h >= 4 && (h & 1) != 0 {
            h -= 1;
        }
        let w = w.max(2);
        let h = h.max(2);

        let mut reader = Self {
            exe,
            input,
            width: w,
            height: h,
            fps: FFMPEG_FALLBACK_FPS,
            child: None,
            next_pts_sec: 0.0,
            last_pts_sec: None,
            eof: false,
            ever_produced_frame: false,
            frame_pool: Vec::with_capacity(4),
        };
        reader.spawn_at(0.0)?;
        Ok(reader)
    }

    fn spawn_at(&mut self, pos_sec: f64) -> Result<(), String> {
        self.kill_child();
        let start = if pos_sec.is_finite() {
            pos_sec.max(0.0)
        } else {
            0.0
        };
        let ss_arg = format!("{start:.3}");
        let scale_arg = format!("scale={}:{}", self.width, self.height);
        let fps_arg = format!("{}", self.fps as u32);
        let child = Command::new(&self.exe)
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-v", "error", "-hwaccel", "none", "-ss", &ss_arg, "-i"])
            .arg(&self.input)
            .args([
                "-an", "-sn", "-dn", "-vf", &scale_arg, "-r", &fps_arg, "-f", "rawvideo",
                "-pix_fmt", "bgra", "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动 ffmpeg.exe 失败: {e}"))?;
        self.child = Some(child);
        self.next_pts_sec = start;
        self.last_pts_sec = Some(start);
        self.eof = false;
        Ok(())
    }

    fn kill_child(&mut self) -> Option<bool> {
        let mut child = self.child.take()?;
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status.success());
        }
        let _ = child.kill();
        child.wait().ok().map(|s| s.success())
    }

    fn seek_to(&mut self, pos_sec: f64) {
        if self.spawn_at(pos_sec).is_err() {
            self.eof = true;
        }
    }

    fn read_frame(
        &mut self,
        decode_pixels: bool,
        seq: u64,
    ) -> Result<Option<DecodedVideoFrame>, String> {
        if self.eof {
            return Ok(None);
        }
        let w = self.width;
        let h = self.height;
        let mut arc = acquire_pooled_bgra_arc(&mut self.frame_pool, w, h);
        let read_res = {
            let buf = Arc::get_mut(&mut arc)
                .expect("pooled ffmpeg buffer must be uniquely owned")
                .as_mut_slice();
            match self.child.as_mut().and_then(|c| c.stdout.as_mut()) {
                Some(stdout) => stdout.read_exact(buf),
                None => Err(std::io::Error::new(
                    ErrorKind::BrokenPipe,
                    "ffmpeg stdout 不可用",
                )),
            }
        };

        match read_res {
            Ok(()) => {
                let pts = self.next_pts_sec;
                self.last_pts_sec = Some(pts);
                self.next_pts_sec += 1.0 / self.fps;
                self.ever_produced_frame = true;
                recycle_pooled_bgra(&mut self.frame_pool, &arc);
                if !decode_pixels {
                    return Ok(None);
                }
                Ok(Some(DecodedVideoFrame {
                    width: w,
                    height: h,
                    pts_sec: pts,
                    frame_seq: seq,
                    bgra: arc,
                    dxgi_texture: None,
                    dxgi_lease: None,
                    backend: BiliDecodeBackend::FfmpegSoftware,
                }))
            }
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => {
                let exited_ok = self.kill_child().unwrap_or(false);
                if !self.ever_produced_frame && !exited_ok {
                    return Err("ffmpeg.exe 解码失败（非零退出）".to_string());
                }
                self.eof = true;
                Ok(None)
            }
            Err(e) => {
                self.kill_child();
                Err(format!("读取 ffmpeg.exe 视频帧失败: {e}"))
            }
        }
    }
}

impl Drop for FfmpegStreamReader {
    fn drop(&mut self) {
        self.kill_child();
    }
}

// ============================================================================
// Unified Active Decoder & Public Single-Frame Probe Helper
// ============================================================================

enum ActiveDecoder {
    Mf(MfStreamReader),
    Ffmpeg(FfmpegStreamReader),
}

impl ActiveDecoder {
    fn open_backend(
        backend: BiliDecodeBackend,
        mf_opt: Option<&MfVideoRuntime>,
        source: &VideoMediaSource,
        hint_w: u32,
        hint_h: u32,
        dxva_bundle: Option<&DxvaDeviceBundle>,
    ) -> Result<Self, String> {
        match backend {
            BiliDecodeBackend::MediaFoundationHardware => {
                let mf = mf_opt.ok_or_else(|| "系统 Media Foundation 初始化失败".to_string())?;
                let bundle =
                    dxva_bundle.ok_or_else(|| "DXGI 设备管理器未附加".to_string())?;
                MfStreamReader::open_hw(mf, source, bundle).map(Self::Mf)
            }
            BiliDecodeBackend::MediaFoundationSoftware => {
                let mf = mf_opt.ok_or_else(|| "系统 Media Foundation 初始化失败".to_string())?;
                MfStreamReader::open_sw(mf, source).map(Self::Mf)
            }
            BiliDecodeBackend::FfmpegSoftware => {
                let exe = find_ffmpeg_executable()
                    .ok_or_else(|| "未检测到本地 ffmpeg.exe".to_string())?;
                let (w, h) = if hint_w > 0 && hint_h > 0 {
                    (hint_w, hint_h)
                } else {
                    mf_opt
                        .and_then(|mf| probe_mf_native_dimensions(mf, source))
                        .unwrap_or((1280, 720))
                };
                FfmpegStreamReader::open(exe, source.to_ffmpeg_input(), w, h).map(Self::Ffmpeg)
            }
        }
    }

    fn src_size(&self) -> (u32, u32) {
        match self {
            Self::Mf(r) => (r.crop_w, r.crop_h),
            Self::Ffmpeg(r) => (r.width, r.height),
        }
    }

    fn last_pts_sec(&self) -> Option<f64> {
        match self {
            Self::Mf(r) => r.last_pts_sec,
            Self::Ffmpeg(r) => r.last_pts_sec,
        }
    }

    fn eof(&self) -> bool {
        match self {
            Self::Mf(r) => r.eof,
            Self::Ffmpeg(r) => r.eof,
        }
    }

    fn seek_to(&mut self, pos_sec: f64) {
        match self {
            Self::Mf(r) => r.seek_to(pos_sec),
            Self::Ffmpeg(r) => r.seek_to(pos_sec),
        }
    }

    fn read_frame(
        &mut self,
        decode_pixels: bool,
        seq: u64,
    ) -> Result<Option<DecodedVideoFrame>, String> {
        match self {
            Self::Mf(r) => r.read_frame(decode_pixels, seq),
            Self::Ffmpeg(r) => r.read_frame(decode_pixels, seq),
        }
    }
}

/// What the catch-up after a seek needs from a decoder.
trait FrameSource {
    fn last_pts_sec(&self) -> Option<f64>;
    fn eof(&self) -> bool;
    fn seek_to(&mut self, pos_sec: f64);
    fn read_frame(
        &mut self,
        decode_pixels: bool,
        seq: u64,
    ) -> Result<Option<DecodedVideoFrame>, String>;
}

impl FrameSource for ActiveDecoder {
    fn last_pts_sec(&self) -> Option<f64> {
        ActiveDecoder::last_pts_sec(self)
    }

    fn eof(&self) -> bool {
        ActiveDecoder::eof(self)
    }

    fn seek_to(&mut self, pos_sec: f64) {
        ActiveDecoder::seek_to(self, pos_sec)
    }

    fn read_frame(
        &mut self,
        decode_pixels: bool,
        seq: u64,
    ) -> Result<Option<DecodedVideoFrame>, String> {
        ActiveDecoder::read_frame(self, decode_pixels, seq)
    }
}

enum CatchUpStep {
    /// Not there yet. A slow decoder may hand over a frame to show progress.
    Pending(Option<DecodedVideoFrame>),
    Done(Option<DecodedVideoFrame>),
}

/// Decodes from the keyframe a seek landed on to the wanted position, in short batches so the
/// worker can react to a new seek or a stop in between.
struct SeekCatchUp {
    seek_target: f64,
    /// The position lies past the end: show the last frame, which is at this time.
    tail: Option<f64>,
    last_read_pts: Option<f64>,
    frame_gap: f64,
    /// Newest frame not past the position; retains its `dxgi_lease` so the 4-slot lease-guarded
    /// GPU ring cannot overwrite it before it is shown.
    landed: Option<DecodedVideoFrame>,
    last_shown_at: Instant,
}

impl SeekCatchUp {
    fn new(seek_target: f64) -> Self {
        Self {
            seek_target,
            tail: None,
            last_read_pts: None,
            frame_gap: 0.0,
            landed: None,
            last_shown_at: Instant::now(),
        }
    }

    /// Catch-up for a freshly opened decoder whose first frame is at `first_pts`.
    fn after_open(source: &mut impl FrameSource, first_pts: f64, pos: f64) -> Option<Self> {
        let gap = pos - first_pts;
        if gap <= CATCHUP_DROP_THRESHOLD_SEC {
            return None;
        }
        if gap > CATCHUP_RESEEK_AFTER_SEC {
            source.seek_to(pos);
        }
        Some(Self::new(pos))
    }

    /// Seeking again only helps when the clock went back, or so far ahead that a later keyframe
    /// is likely; otherwise it would land on the same keyframe.
    fn needs_new_seek(&self, target: f64) -> bool {
        let behind = self.last_read_pts.map_or(0.0, |p| target - p);
        target < self.seek_target - SEEK_RESYNC_THRESHOLD_SEC
            || (target > self.seek_target + CATCHUP_RESEEK_AFTER_SEC
                && behind > SEEK_RESYNC_THRESHOLD_SEC)
    }

    fn step(
        &mut self,
        source: &mut impl FrameSource,
        target: f64,
        playing: bool,
        budget: Duration,
        frame_seq: &AtomicU64,
    ) -> Result<CatchUpStep, String> {
        let started = Instant::now();
        loop {
            let goal = self.tail.unwrap_or(target);
            let near = self
                .last_read_pts
                .is_some_and(|p| p >= goal - (self.frame_gap * 2.0).max(0.12));
            let progress_due =
                playing && !near && self.last_shown_at.elapsed() >= CATCHUP_PROGRESS_INTERVAL;
            let seq = frame_seq.fetch_add(1, Ordering::AcqRel) + 1;
            let frame = source.read_frame(near || progress_due, seq)?;
            if source.eof() {
                if self.landed.is_none() && self.tail.is_none() {
                    if let Some(last) = self.last_read_pts.take() {
                        self.tail = Some(last);
                        source.seek_to(last);
                        continue;
                    }
                }
                return Ok(CatchUpStep::Done(self.landed.take()));
            }
            if let Some(pts) = source.last_pts_sec() {
                if let Some(prev) = self.last_read_pts {
                    self.frame_gap = self.frame_gap.max(pts - prev);
                }
                self.last_read_pts = Some(pts);
            }
            if let Some(frame) = frame {
                let pts = frame.pts_sec;
                if self.tail.is_none() && playing && pts >= goal - 0.05 {
                    return Ok(CatchUpStep::Done(Some(frame)));
                }
                if pts > goal + 0.001 {
                    return Ok(CatchUpStep::Done(self.landed.take().or(Some(frame))));
                }
                if progress_due {
                    self.last_shown_at = Instant::now();
                    return Ok(CatchUpStep::Pending(Some(frame)));
                }
                self.landed = Some(frame);
            }
            if started.elapsed() >= budget {
                return Ok(CatchUpStep::Pending(None));
            }
        }
    }
}

fn read_first_verifiable_frame(
    decoder: &mut ActiveDecoder,
    seek_pos: f64,
    frame_seq: &AtomicU64,
) -> Result<DecodedVideoFrame, String> {
    let clamped_seek = if seek_pos.is_finite() {
        seek_pos.max(0.0)
    } else {
        0.0
    };
    if clamped_seek > 0.5 {
        decoder.seek_to(clamped_seek);
    }
    let mut retried_zero = clamped_seek <= 0.5;
    for _ in 0..10 {
        let seq = frame_seq.fetch_add(1, Ordering::AcqRel) + 1;
        match decoder.read_frame(true, seq)? {
            Some(frame) => return Ok(frame),
            None if decoder.eof() => {
                if !retried_zero {
                    retried_zero = true;
                    decoder.seek_to(0.0);
                    continue;
                }
                return Err("视频文件未产生可解码帧".to_string());
            }
            None => continue,
        }
    }
    Err("连续读取 10 个样本后仍未获得视频帧".to_string())
}

fn decode_first_frame_from_source(
    source: &VideoMediaSource,
    codec: BiliVideoCodec,
    allow_hw: bool,
    mgr: Option<&IMFDXGIDeviceManager>,
    d3d_dev: Option<&ID3D11Device>,
) -> Result<(DecodedVideoFrame, BiliDecodeBackend), String> {
    let _com = ComInitGuard::init_mta();
    let bundle = match (mgr, d3d_dev) {
        (Some(m), Some(d)) => {
            if let Ok(mt) = d.cast::<ID3D11Multithread>() {
                unsafe {
                    let _ = mt.SetMultithreadProtected(true);
                }
            }
            Some(DxvaDeviceBundle {
                mgr: SendDxgiDeviceManager(m.clone()),
                d3d_dev: d.clone(),
            })
        }
        _ => None,
    };
    let caps = probe_video_codec_capabilities_for_device(
        bundle.is_some(),
        bundle.as_ref().map(|b| &b.d3d_dev),
    );
    let plan = build_decode_attempt_plan(codec, caps, allow_hw);
    let mf_opt = MfVideoRuntime::shared().ok();
    let seq = AtomicU64::new(0);
    let mut errors: Vec<String> = Vec::new();

    for backend in plan {
        match ActiveDecoder::open_backend(backend, mf_opt, source, 0, 0, bundle.as_ref()) {
            Ok(mut decoder) => match read_first_verifiable_frame(&mut decoder, 0.0, &seq) {
                Ok(frame) => {
                    let actual = frame.backend;
                    drop(decoder);
                    return Ok((frame, actual));
                }
                Err(e) => {
                    drop(decoder);
                    errors.push(format!("{}: {e}", backend.badge_label()));
                }
            },
            Err(e) => {
                errors.push(format!("{}: {e}", backend.badge_label()));
            }
        }
    }
    Err(errors.join("；"))
}

/// Decodes a single verified frame from `path` using `build_decode_attempt_plan`, triggering
/// automatic backend fallback whenever `open` or lazy first-frame `ReadSample` fails.
pub fn decode_first_frame_from_file(
    path: &Path,
    codec: BiliVideoCodec,
    allow_hw: bool,
    mgr: Option<&IMFDXGIDeviceManager>,
    d3d_dev: Option<&ID3D11Device>,
) -> Result<(DecodedVideoFrame, BiliDecodeBackend), String> {
    decode_first_frame_from_source(
        &VideoMediaSource::LocalFile(path.to_path_buf()),
        codec,
        allow_hw,
        mgr,
        d3d_dev,
    )
}

/// Decodes a single verified frame from a local HTTP Range proxy URL using
/// `build_decode_attempt_plan` and automatic hardware/software fallback.
pub fn decode_first_frame_from_url(
    url: &str,
    codec: BiliVideoCodec,
    allow_hw: bool,
    mgr: Option<&IMFDXGIDeviceManager>,
    d3d_dev: Option<&ID3D11Device>,
) -> Result<(DecodedVideoFrame, BiliDecodeBackend), String> {
    decode_first_frame_from_source(
        &VideoMediaSource::HttpStream(url.to_string()),
        codec,
        allow_hw,
        mgr,
        d3d_dev,
    )
}

// ============================================================================
// Dedicated Background Decoder Worker Loop
// ============================================================================

struct ActiveSlot {
    session_id: u64,
    stream_idx: usize,
    source: VideoMediaSource,
    codec: BiliVideoCodec,
    codecs: String,
    requested_codec: BiliVideoCodec,
    attempt_plan: Vec<BiliDecodeBackend>,
    attempt_idx: usize,
    decoder: ActiveDecoder,
    reported_backend: BiliDecodeBackend,
    hw_requested: bool,
    dxva_generation: u64,
    ever_decoded: bool,
    errors: Vec<String>,
    catch_up: Option<SeekCatchUp>,
    /// The video ended before the audio and one seek has already failed to find more of it.
    end_confirmed: bool,
    /// Presentation timestamp of frame 0 (when opened near start of stream) for DASH `elst`/`tfdt` alignment.
    first_video_pts_sec: f64,
    /// Next decoded frame staged until `aligned_pts <= target_pos + 0.008` (eliminates `+1 frame` early bias).
    pending_frame: Option<DecodedVideoFrame>,
}

#[allow(clippy::too_many_arguments)]
fn open_slot_from_attempt(
    mf_opt: Option<&MfVideoRuntime>,
    source: &VideoMediaSource,
    hint_w: u32,
    hint_h: u32,
    dxva_bundle: Option<&DxvaDeviceBundle>,
    attempt_plan: &[BiliDecodeBackend],
    start_idx: usize,
    seek_pos: f64,
    frame_seq: &AtomicU64,
    shared: &Arc<(Mutex<SharedVideoState>, Condvar)>,
    sess_id: u64,
    errors: &mut Vec<String>,
) -> Option<(usize, ActiveDecoder, DecodedVideoFrame)> {
    for (idx, &backend) in attempt_plan.iter().enumerate().skip(start_idx) {
        if !is_session_active(shared, sess_id) {
            return None;
        }
        match ActiveDecoder::open_backend(backend, mf_opt, source, hint_w, hint_h, dxva_bundle) {
            Ok(mut decoder) => match read_first_verifiable_frame(&mut decoder, seek_pos, frame_seq)
            {
                Ok(frame) => return Some((idx, decoder, frame)),
                Err(e) => {
                    drop(decoder);
                    errors.push(format!("{}: {e}", backend.badge_label()));
                }
            },
            Err(e) => {
                errors.push(format!("{}: {e}", backend.badge_label()));
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn update_playing_status(
    shared: &Arc<(Mutex<SharedVideoState>, Condvar)>,
    wake_hwnd: &Arc<AtomicUsize>,
    sess_id: u64,
    width: u32,
    height: u32,
    codecs: &str,
    codec: BiliVideoCodec,
    requested_codec: BiliVideoCodec,
    hw_requested: bool,
    backend: BiliDecodeBackend,
) {
    let note = describe_fallback_note(requested_codec, codec, hw_requested, backend);
    let mut updated = false;
    if let Ok(mut st) = shared.0.lock() {
        if st.clock.active && st.clock.session_id == sess_id {
            st.status = Some(BiliVideoStatus::Playing {
                width,
                height,
                codecs: codecs.to_string(),
                codec,
                backend,
                fallback_note: note,
            });
            st.sync_signals();
            updated = true;
        }
    }
    if updated {
        wake_ui(wake_hwnd.load(Ordering::Acquire));
    }
}

#[allow(clippy::too_many_arguments)]
fn failover_to_next_stream_or_unavailable(
    shared: &Arc<(Mutex<SharedVideoState>, Condvar)>,
    wake_hwnd: &Arc<AtomicUsize>,
    inflight_download: &Arc<Mutex<Option<tokio::task::AbortHandle>>>,
    sess_id: u64,
    failed_stream_idx: usize,
    failed_codec: BiliVideoCodec,
    failed_source: &VideoMediaSource,
    remove_if_corrupt: bool,
    combined_err: String,
) {
    if remove_if_corrupt {
        if let Some(p) = failed_source.local_path() {
            let _ = std::fs::remove_file(p);
        }
    }

    let mut next_download: Option<(
        tokio::runtime::Handle,
        usize,
        String,
        u64,
        String,
        Vec<BiliDashVideoStream>,
    )> = None;
    let mut dropped_frame: Option<DecodedVideoFrame> = None;
    let mut dropped_proxy: Option<VideoRangeProxy> = None;

    if let Ok(mut st) = shared.0.lock() {
        if !st.clock.active || st.clock.session_id != sess_id {
            return;
        }
        let st = &mut *st;
        st.clock.source = None;
        dropped_proxy = st.proxy.take();
        let next_idx = failed_stream_idx.saturating_add(1);
        if let Some(ref mut sess) = st.session {
            if sess.session_id == sess_id {
                if !sess.tried_codecs.contains(&failed_codec) {
                    sess.tried_codecs.push(failed_codec);
                }
                if !combined_err.is_empty() {
                    sess.last_error = Some(combined_err.clone());
                }
                sess.current_stream_idx = next_idx;
                if let (Some(next), Some(rt_handle)) =
                    (sess.ordered_streams.get(next_idx), sess.rt_handle.clone())
                {
                    let label = if next.quality_label.is_empty() {
                        format!(
                            "{} 解码失败，正在切换 {} 视频流…",
                            failed_codec.short_label(),
                            next.codec.short_label()
                        )
                    } else {
                        format!(
                            "{} 解码失败，正在切换 {} {} 视频流…",
                            failed_codec.short_label(),
                            next.codec.short_label(),
                            next.quality_label
                        )
                    };
                    st.clock.stream_idx = next_idx;
                    st.clock.codec = next.codec;
                    st.clock.codecs = next.codecs.clone();
                    st.clock.stream_width = next.width;
                    st.clock.stream_height = next.height;
                    st.status = Some(BiliVideoStatus::Buffering {
                        progress: Some(0.0),
                        label,
                    });
                    next_download = Some((
                        rt_handle,
                        next_idx,
                        sess.bvid.clone(),
                        sess.cid,
                        sess.referer.clone(),
                        sess.ordered_streams.clone(),
                    ));
                    st.sync_signals();
                } else {
                    let msg = build_unavailable_message(
                        &sess.tried_codecs,
                        sess.last_error.as_deref(),
                    );
                    st.status = Some(BiliVideoStatus::Unavailable(msg));
                    st.clock.active = false;
                    dropped_frame = st.latest_frame.take();
                    st.sync_signals();
                    shared.1.notify_all();
                }
            }
        } else {
            let msg = build_unavailable_message(&[failed_codec], Some(&combined_err));
            st.status = Some(BiliVideoStatus::Unavailable(msg));
            st.clock.active = false;
            dropped_frame = st.latest_frame.take();
            st.sync_signals();
            shared.1.notify_all();
        }
    }
    drop(dropped_proxy);
    drop(dropped_frame);
    wake_ui(wake_hwnd.load(Ordering::Acquire));

    if let Some((rt_handle, next_idx, bvid, cid, referer, ordered_streams)) = next_download {
        spawn_stream_start(
            &rt_handle,
            sess_id,
            next_idx,
            bvid,
            cid,
            referer,
            ordered_streams,
            Arc::clone(shared),
            Arc::clone(wake_hwnd),
            inflight_download,
        );
    }
}

fn video_decoder_worker_loop(
    shared: Arc<(Mutex<SharedVideoState>, Condvar)>,
    wake_hwnd: Arc<AtomicUsize>,
    startup_hold: Arc<AtomicBool>,
    hidden: Arc<AtomicBool>,
    frame_seq: Arc<AtomicU64>,
    inflight_download: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
) {
    let _com = ComInitGuard::init_mta();
    let mf_opt = MfVideoRuntime::shared().ok();
    let mut active_slot: Option<ActiveSlot> = None;
    let mut last_seek_epoch = 0u64;
    let mut last_clock_snapshot_at = Instant::now();
    let mut last_clock_pos = 0.0f64;
    let mut was_playing = false;

    loop {
        let mut drop_slot_outside_lock = false;
        let mut pending_switch_opt: Option<PendingSeamlessSwitch> = None;
        let snapshot: Option<(ClockState, Option<DxvaDeviceBundle>, Option<VideoCodecCapabilities>)> = {
            let Ok(mut guard) = shared.0.lock() else {
                break;
            };
            loop {
                if guard.clock.shutdown {
                    break None;
                }
                if guard.clock.active && guard.pending_switch.is_some() {
                    pending_switch_opt = guard.pending_switch.take();
                    let dxva_clone = guard.dxva.clone();
                    let cached_caps = guard.cached_caps;
                    break Some((guard.clock.clone(), dxva_clone, cached_caps));
                }
                let ready = guard.clock.active && guard.clock.source.is_some();
                if !ready {
                    was_playing = false;
                    if active_slot.is_some() {
                        // Drop DXVA/COM/ffmpeg handles OUTSIDE `shared.0` mutex!
                        drop_slot_outside_lock = true;
                        break Some((guard.clock.clone(), None, None));
                    }
                    if guard.clock.active && guard.cached_caps.is_none() {
                        drop(guard);
                        let _ = video_capabilities(&shared);
                        let Ok(g) = shared.0.lock() else {
                            break None;
                        };
                        guard = g;
                        continue;
                    }
                    guard = match shared.1.wait(guard) {
                        Ok(g) => g,
                        Err(e) => {
                            drop(e);
                            break None;
                        }
                    };
                    continue;
                }
                let held_startup = startup_hold.load(Ordering::Acquire);
                let live_now = crate::native_player::live_audio_clock();
                let effective_playing_now = if held_startup {
                    false
                } else if live_now.active {
                    live_now.is_playing && guard.clock.is_playing
                } else {
                    guard.clock.is_playing
                };
                let config_changed = active_slot.as_ref().is_some_and(|slot| {
                    slot.session_id != guard.clock.session_id
                        || slot.stream_idx != guard.clock.stream_idx
                        || slot.dxva_generation != guard.clock.dxva_generation
                        || slot.hw_requested != guard.clock.hw_accel_enabled
                });
                let is_hidden = hidden.load(Ordering::Acquire);
                let resting_with_frame = (is_hidden || !effective_playing_now)
                    && guard.latest_frame.is_some()
                    && guard.clock.seek_epoch == last_seek_epoch
                    && active_slot.as_ref().is_some_and(|slot| slot.catch_up.is_none())
                    && !config_changed;
                if resting_with_frame {
                    was_playing = false;
                    let next_guard = if !is_hidden
                        && !held_startup
                        && live_now.active
                        && guard.clock.is_playing
                        && !live_now.is_playing
                    {
                        shared
                            .1
                            .wait_timeout(guard, Duration::from_millis(10))
                            .ok()
                            .map(|(g, _)| g)
                    } else {
                        shared.1.wait(guard).ok()
                    };
                    let Some(g) = next_guard else {
                        break None;
                    };
                    guard = g;
                    continue;
                }
                let dxva_clone = guard.dxva.clone();
                let cached_caps = guard.cached_caps;
                break Some((guard.clock.clone(), dxva_clone, cached_caps));
            }
        };

        let Some((clock, dxva_bundle, cached_caps)) = snapshot else {
            break;
        };
        if drop_slot_outside_lock {
            active_slot = None;
            was_playing = false;
            continue;
        }
        if let Some(sw) = pending_switch_opt {
            if sw.session_id == clock.session_id && is_session_active(&shared, sw.session_id) {
                let has_dxgi = dxva_bundle.is_some();
                let caps = match cached_caps {
                    Some(c) if c.has_dxgi_manager == has_dxgi => c,
                    _ => {
                        let probed = probe_video_codec_capabilities_for_device(
                            has_dxgi,
                            dxva_bundle.as_ref().map(|b| &b.d3d_dev),
                        );
                        if let Ok(mut st) = shared.0.lock() {
                            if st.dxva.is_some() == has_dxgi {
                                st.cached_caps = Some(probed);
                            }
                        }
                        probed
                    }
                };
                let attempt_plan =
                    build_decode_attempt_plan(sw.codec, caps, clock.hw_accel_enabled);
                let live_seek = if clock.position_sec.is_finite() {
                    clock.position_sec.max(0.0)
                } else {
                    0.0
                };
                let mut sw_errors = Vec::new();
                // Open the replacement decoder BEFORE dropping `active_slot` or clearing
                // `latest_frame` so resolution/codec switching never interrupts playback!
                match open_slot_from_attempt(
                    mf_opt,
                    &sw.source,
                    sw.width,
                    sw.height,
                    dxva_bundle.as_ref(),
                    &attempt_plan,
                    0,
                    live_seek,
                    &frame_seq,
                    &shared,
                    sw.session_id,
                    &mut sw_errors,
                ) {
                    Some((attempt_idx, mut decoder, first_frame)) => {
                        let (src_w, src_h) = decoder.src_size();
                        let actual_backend = first_frame.backend;
                        let mut old_proxy: Option<VideoRangeProxy> = None;
                        let mut swapped = false;
                        if let Ok(mut st) = shared.0.lock() {
                            if st.clock.active && st.clock.session_id == sw.session_id {
                                st.clock.stream_idx = sw.stream_idx;
                                st.clock.codec = sw.codec;
                                st.clock.codecs = sw.codecs.clone();
                                st.clock.stream_width = src_w;
                                st.clock.stream_height = src_h;
                                st.clock.requested_codec = sw.requested_codec;
                                st.clock.source = Some(sw.source.clone());
                                st.bandwidth_bps = sw.bandwidth_bps;
                                st.stream_fps = sw.frame_rate.clone();
                                st.cdn_host = sw.cdn_host.clone();
                                st.switching_label = None;
                                st.switch_completed_seq =
                                    st.switch_completed_seq.wrapping_add(1);
                                st.session = Some(StreamSession {
                                    session_id: sw.session_id,
                                    bvid: sw.bvid.clone(),
                                    cid: sw.cid,
                                    referer: sw.referer.clone(),
                                    ordered_streams: sw.ordered_streams.clone(),
                                    current_stream_idx: sw.stream_idx,
                                    tried_codecs: Vec::new(),
                                    last_error: None,
                                    rt_handle: st
                                        .session
                                        .as_ref()
                                        .and_then(|s| s.rt_handle.clone()),
                                });
                                old_proxy = st.proxy.replace(sw.proxy);
                                st.sync_signals();
                                swapped = true;
                            }
                        }
                        if swapped {
                            let prev_first_pts =
                                active_slot.as_ref().map_or(0.0, |s| s.first_video_pts_sec);
                            let first_video_pts_sec = if live_seek <= 0.5
                                && first_frame.pts_sec.is_finite()
                            {
                                first_frame.pts_sec.max(0.0)
                            } else {
                                prev_first_pts
                            };
                            let catch_up = SeekCatchUp::after_open(
                                &mut decoder,
                                first_frame.pts_sec,
                                live_seek,
                            );
                            let landed = catch_up.is_none();
                            let show_first = landed || !has_latest_frame(&shared);
                            let old_slot = active_slot.replace(ActiveSlot {
                                session_id: sw.session_id,
                                stream_idx: sw.stream_idx,
                                source: sw.source,
                                codec: sw.codec,
                                codecs: sw.codecs.clone(),
                                requested_codec: sw.requested_codec,
                                attempt_plan,
                                attempt_idx,
                                decoder,
                                reported_backend: actual_backend,
                                hw_requested: clock.hw_accel_enabled,
                                dxva_generation: clock.dxva_generation,
                                ever_decoded: true,
                                errors: sw_errors,
                                catch_up,
                                end_confirmed: false,
                                first_video_pts_sec,
                                pending_frame: None,
                            });
                            last_clock_pos = live_seek;
                            last_clock_snapshot_at = Instant::now();
                            last_seek_epoch = clock.seek_epoch;
                            update_playing_status(
                                &shared,
                                &wake_hwnd,
                                sw.session_id,
                                src_w,
                                src_h,
                                &sw.codecs,
                                sw.codec,
                                sw.requested_codec,
                                clock.hw_accel_enabled,
                                actual_backend,
                            );
                            if show_first {
                                publish_frame(&shared, &wake_hwnd, sw.session_id, first_frame);
                            }
                            if landed {
                                mark_seek_completed(&shared, sw.session_id, clock.seek_epoch);
                            }
                            drop(old_slot);
                            drop(old_proxy);
                        } else {
                            drop(decoder);
                            drop(first_frame);
                            drop(old_proxy);
                        }
                    }
                    None => {
                        let _ = sw.switch_id;
                        drop(sw.proxy);
                        if let Ok(mut st) = shared.0.lock() {
                            if st.clock.active && st.clock.session_id == sw.session_id {
                                st.switching_label = None;
                            }
                        }
                        wake_ui(wake_hwnd.load(Ordering::Acquire));
                    }
                }
            } else {
                drop(sw.proxy);
            }
            drop(dxva_bundle);
            continue;
        }
        let Some(ref target_source) = clock.source else {
            active_slot = None;
            was_playing = false;
            continue;
        };

        let need_open = match active_slot.as_ref() {
            Some(slot) => {
                slot.session_id != clock.session_id
                    || slot.stream_idx != clock.stream_idx
                    || slot.source != *target_source
                    || slot.dxva_generation != clock.dxva_generation
                    || slot.hw_requested != clock.hw_accel_enabled
            }
            None => true,
        };

        if need_open {
            // Release any prior decoder (and its D3D11 handles) before opening the next one.
            let was_same_source_reconfig = active_slot.as_ref().is_some_and(|s| {
                s.session_id == clock.session_id && s.source == *target_source && s.ever_decoded
            });
            active_slot = None;
            was_playing = false;

            let has_dxgi = dxva_bundle.is_some();
            let caps = match cached_caps {
                Some(c) if c.has_dxgi_manager == has_dxgi => c,
                _ => {
                    let probed = probe_video_codec_capabilities_for_device(
                        has_dxgi,
                        dxva_bundle.as_ref().map(|b| &b.d3d_dev),
                    );
                    if let Ok(mut st) = shared.0.lock() {
                        if st.dxva.is_some() == has_dxgi {
                            st.cached_caps = Some(probed);
                        }
                    }
                    probed
                }
            };
            let attempt_plan = build_decode_attempt_plan(clock.codec, caps, clock.hw_accel_enabled);
            let mut errors = Vec::new();
            let initial_seek = if clock.position_sec.is_finite() {
                clock.position_sec.max(0.0)
            } else {
                0.0
            };

            match open_slot_from_attempt(
                mf_opt,
                target_source,
                clock.stream_width,
                clock.stream_height,
                dxva_bundle.as_ref(),
                &attempt_plan,
                0,
                initial_seek,
                &frame_seq,
                &shared,
                clock.session_id,
                &mut errors,
            ) {
                Some((attempt_idx, mut decoder, first_frame)) => {
                    let (src_w, src_h) = decoder.src_size();
                    let actual_backend = first_frame.backend;
                    let first_video_pts_sec =
                        if initial_seek <= 0.5 && first_frame.pts_sec.is_finite() {
                            first_frame.pts_sec.max(0.0)
                        } else {
                            0.0
                        };
                    last_clock_pos = initial_seek;
                    last_clock_snapshot_at = Instant::now();
                    last_seek_epoch = clock.seek_epoch;
                    update_playing_status(
                        &shared,
                        &wake_hwnd,
                        clock.session_id,
                        src_w,
                        src_h,
                        &clock.codecs,
                        clock.codec,
                        clock.requested_codec,
                        clock.hw_accel_enabled,
                        actual_backend,
                    );
                    let catch_up =
                        SeekCatchUp::after_open(&mut decoder, first_frame.pts_sec, initial_seek);
                    if catch_up.is_none() || !has_latest_frame(&shared) {
                        publish_frame(&shared, &wake_hwnd, clock.session_id, first_frame);
                    }
                    if catch_up.is_none() {
                        mark_seek_completed(&shared, clock.session_id, clock.seek_epoch);
                    }
                    active_slot = Some(ActiveSlot {
                        session_id: clock.session_id,
                        stream_idx: clock.stream_idx,
                        source: target_source.clone(),
                        codec: clock.codec,
                        codecs: clock.codecs.clone(),
                        requested_codec: clock.requested_codec,
                        attempt_plan,
                        attempt_idx,
                        decoder,
                        reported_backend: actual_backend,
                        hw_requested: clock.hw_accel_enabled,
                        dxva_generation: clock.dxva_generation,
                        ever_decoded: true,
                        errors,
                        catch_up,
                        end_confirmed: false,
                        first_video_pts_sec,
                        pending_frame: None,
                    });
                }
                None => {
                    if is_session_active(&shared, clock.session_id) {
                        let combined = if errors.is_empty() {
                            "没有可用的视频解码器".to_string()
                        } else {
                            errors.join("；")
                        };
                        failover_to_next_stream_or_unavailable(
                            &shared,
                            &wake_hwnd,
                            &inflight_download,
                            clock.session_id,
                            clock.stream_idx,
                            clock.codec,
                            target_source,
                            !was_same_source_reconfig,
                            combined,
                        );
                    }
                }
            }
            drop(dxva_bundle);
            continue;
        }

        // Resolve direct hardware audio master clock (or fall back seamlessly to UI clock snapshot).
        let held_startup = startup_hold.load(Ordering::Acquire);
        let live_clock = crate::native_player::live_audio_clock();
        let resolved = resolve_video_master_clock(
            held_startup,
            clock.position_sec,
            clock.is_playing,
            clock.seek_epoch,
            live_clock,
            Instant::now(),
            &mut was_playing,
            &mut last_clock_pos,
            &mut last_clock_snapshot_at,
            last_seek_epoch,
        );
        let target_pos = resolved.target_pos_sec;
        let playback_rate = resolved.playback_rate;
        let effective_playing = resolved.effective_playing;

        let seek_req = clock.seek_epoch != last_seek_epoch;
        if seek_req {
            last_seek_epoch = clock.seek_epoch;
        }

        let mut decode_err: Option<String> = None;
        let mut frame_to_publish: Option<DecodedVideoFrame> = None;
        let mut sync_delta_to_publish: Option<f64> = None;
        let mut wait_dur_opt: Option<Duration> = None;
        let mut backend_changed_info: Option<(u32, u32, BiliDecodeBackend)> = None;

        let mut seek_completed_epoch_opt: Option<u64> = None;
        if let Some(ref mut slot) = active_slot {
            let pts_bias =
                video_pts_offset_bias(slot.first_video_pts_sec, resolved.first_audio_pts_sec);
            let video_target = target_pos + pts_bias;
            if seek_req {
                slot.end_confirmed = false;
                slot.pending_frame = None;
            }
            let seek_now = seek_req
                || slot
                    .catch_up
                    .as_ref()
                    .is_some_and(|c| c.needs_new_seek(video_target));
            let past_end = slot.decoder.eof()
                && slot
                    .decoder
                    .last_pts_sec()
                    .is_some_and(|p| video_target >= p);

            if slot.catch_up.is_none() && !seek_now && resolved.awaiting_audio_calibration {
                // Audio is starting (`live.is_playing && !live.calibrated`): hold cleanly at
                // `live.position_sec` without free-running wall clock until WASAPI calibrates.
                wait_dur_opt = Some(Duration::from_millis(8));
            } else if slot.catch_up.is_none() && !seek_now {
                let mut run_drop_behind = false;
                let mut run_seek_to: Option<f64> = None;
                let mut handled_pending = false;

                if let Some(ref pf) = slot.pending_frame {
                    handled_pending = true;
                    let aligned_pts = align_video_pts_to_audio_timeline(
                        pf.pts_sec,
                        slot.first_video_pts_sec,
                        resolved.first_audio_pts_sec,
                    );
                    match evaluate_pending_frame(aligned_pts, target_pos, playback_rate) {
                        PendingFrameDecision::PublishNow => {
                            sync_delta_to_publish = Some(aligned_pts - target_pos);
                            frame_to_publish = slot.pending_frame.take();
                            let lead_sec = aligned_pts - target_pos;
                            if lead_sec > 0.0005 {
                                // Pace before decoding the next lookahead frame while `delta` is
                                // still positive so we avoid zero-sleep immediate double-decodes.
                                let wait_sec =
                                    (lead_sec / playback_rate.max(0.5)).clamp(0.001, 0.012);
                                wait_dur_opt = Some(Duration::from_secs_f64(wait_sec));
                            }
                        }
                        PendingFrameDecision::Wait(wait_dur) => {
                            wait_dur_opt = Some(wait_dur);
                        }
                        PendingFrameDecision::DropBehind => {
                            slot.pending_frame = None;
                            if let Ok(mut st) = shared.0.lock() {
                                st.dropped_frames = st.dropped_frames.saturating_add(1);
                            }
                            run_drop_behind = true;
                        }
                        PendingFrameDecision::SeekTo(pos) => {
                            slot.pending_frame = None;
                            run_seek_to = Some(pos);
                        }
                    }
                }

                if !handled_pending {
                    let aligned_last_pts = slot
                        .decoder
                        .last_pts_sec()
                        .map(|p| (p - pts_bias).max(0.0));
                    match evaluate_video_sync_action(aligned_last_pts, target_pos, false) {
                        VideoSyncAction::SeekTo(_) if past_end && slot.end_confirmed => {
                            wait_dur_opt = Some(Duration::from_millis(80));
                        }
                        VideoSyncAction::SeekTo(pos) => {
                            run_seek_to = Some(pos);
                        }
                        VideoSyncAction::DropBehind => {
                            run_drop_behind = true;
                        }
                        VideoSyncAction::Wait(wait_dur) => {
                            let scaled = (wait_dur.as_secs_f64() / playback_rate.max(0.5))
                                .clamp(0.001, 0.25);
                            wait_dur_opt = Some(Duration::from_secs_f64(scaled));
                        }
                        VideoSyncAction::PresentNow => {
                            if slot.decoder.eof() {
                                wait_dur_opt = Some(Duration::from_millis(80));
                            } else {
                                let seq = frame_seq.fetch_add(1, Ordering::AcqRel) + 1;
                                match slot.decoder.read_frame(true, seq) {
                                    Ok(Some(frame)) => {
                                        slot.end_confirmed = false;
                                        let aligned_pts = align_video_pts_to_audio_timeline(
                                            frame.pts_sec,
                                            slot.first_video_pts_sec,
                                            resolved.first_audio_pts_sec,
                                        );
                                        match evaluate_pending_frame(
                                            aligned_pts,
                                            target_pos,
                                            playback_rate,
                                        ) {
                                            PendingFrameDecision::Wait(wait_dur) => {
                                                slot.pending_frame = Some(frame);
                                                wait_dur_opt = Some(wait_dur);
                                            }
                                            _ => {
                                                sync_delta_to_publish =
                                                    Some(aligned_pts - target_pos);
                                                frame_to_publish = Some(frame);
                                            }
                                        }
                                    }
                                    Ok(None) => {
                                        wait_dur_opt = Some(Duration::from_millis(20));
                                    }
                                    Err(err) => {
                                        decode_err = Some(err);
                                    }
                                }
                            }
                        }
                    }
                }

                if let Some(pos) = run_seek_to {
                    if past_end && slot.end_confirmed {
                        wait_dur_opt = Some(Duration::from_millis(80));
                    } else {
                        let seek_video_pos = pos + pts_bias;
                        slot.end_confirmed = past_end;
                        slot.pending_frame = None;
                        slot.decoder.seek_to(seek_video_pos);
                        slot.catch_up = Some(SeekCatchUp::new(seek_video_pos));
                    }
                } else if run_drop_behind {
                    if slot.decoder.eof() {
                        wait_dur_opt = Some(Duration::from_millis(80));
                    } else {
                        let mut newest: Option<DecodedVideoFrame> = None;
                        let mut skipped = 0u64;
                        let max_steps = if playback_rate > 1.25 { 12usize } else { 6usize };
                        for step in 0..max_steps {
                            let seq = frame_seq.fetch_add(1, Ordering::AcqRel) + 1;
                            let want_pixels = step + 1 == max_steps;
                            match slot.decoder.read_frame(want_pixels, seq) {
                                Ok(Some(f)) => {
                                    newest = Some(f);
                                    break;
                                }
                                Ok(None) => {
                                    skipped += 1;
                                    if slot.decoder.eof() {
                                        break;
                                    }
                                    if slot
                                        .decoder
                                        .last_pts_sec()
                                        .is_some_and(|p| (p - pts_bias) >= target_pos - 0.04)
                                    {
                                        let next_seq = frame_seq.fetch_add(1, Ordering::AcqRel) + 1;
                                        match slot.decoder.read_frame(true, next_seq) {
                                            Ok(Some(f)) => newest = Some(f),
                                            Ok(None) => {}
                                            Err(err) => decode_err = Some(err),
                                        }
                                        break;
                                    }
                                }
                                Err(err) => {
                                    decode_err = Some(err);
                                    break;
                                }
                            }
                        }
                        if let Some(f) = newest {
                            let aligned_f = align_video_pts_to_audio_timeline(
                                f.pts_sec,
                                slot.first_video_pts_sec,
                                resolved.first_audio_pts_sec,
                            );
                            match evaluate_pending_frame(aligned_f, target_pos, playback_rate) {
                                PendingFrameDecision::Wait(wait_dur) => {
                                    slot.pending_frame = Some(f);
                                    wait_dur_opt = Some(wait_dur);
                                }
                                _ => {
                                    sync_delta_to_publish = Some(aligned_f - target_pos);
                                    frame_to_publish = Some(f);
                                }
                            }
                        }
                        if skipped > 0 {
                            if let Ok(mut st) = shared.0.lock() {
                                st.dropped_frames = st.dropped_frames.saturating_add(skipped);
                            }
                        }
                    }
                }
            } else if seek_now {
                slot.pending_frame = None;
                slot.end_confirmed = past_end && !seek_req;
                slot.decoder.seek_to(video_target);
                slot.catch_up = Some(SeekCatchUp::new(video_target));
            }

            if let Some(ref mut catch_up) = slot.catch_up {
                match catch_up.step(
                    &mut slot.decoder,
                    video_target,
                    effective_playing,
                    Duration::from_millis(12),
                    &frame_seq,
                ) {
                    Ok(CatchUpStep::Pending(frame)) => {
                        if let Some(ref f) = frame {
                            sync_delta_to_publish = Some((f.pts_sec - pts_bias).max(0.0) - target_pos);
                        }
                        frame_to_publish = frame;
                    }
                    Ok(CatchUpStep::Done(frame)) => {
                        if let Some(ref f) = frame {
                            sync_delta_to_publish = Some((f.pts_sec - pts_bias).max(0.0) - target_pos);
                        }
                        frame_to_publish = frame;
                        slot.catch_up = None;
                        seek_completed_epoch_opt = Some(clock.seek_epoch);
                    }
                    Err(err) => decode_err = Some(err),
                }
            }

            if let Some(f) = frame_to_publish.as_ref().or(slot.pending_frame.as_ref()) {
                slot.ever_decoded = true;
                if f.backend != slot.reported_backend {
                    slot.reported_backend = f.backend;
                    let (sw, sh) = slot.decoder.src_size();
                    backend_changed_info = Some((sw, sh, f.backend));
                }
            }
        }

        if let Some((sw, sh, new_backend)) = backend_changed_info {
            if let Some(ref slot) = active_slot {
                update_playing_status(
                    &shared,
                    &wake_hwnd,
                    slot.session_id,
                    sw,
                    sh,
                    &slot.codecs,
                    slot.codec,
                    slot.requested_codec,
                    slot.hw_requested,
                    new_backend,
                );
            }
        }

        if let Some(frame) = frame_to_publish {
            publish_frame_with_sync_delta(
                &shared,
                &wake_hwnd,
                clock.session_id,
                frame,
                sync_delta_to_publish,
            );
        }
        if let Some(done_epoch) = seek_completed_epoch_opt {
            let mut should_wake = false;
            if let Ok(mut st) = shared.0.lock() {
                if st.clock.active && st.clock.session_id == clock.session_id {
                    st.completed_seek_epoch = st.completed_seek_epoch.max(done_epoch);
                    let cold_start_need_blocks = st
                        .proxy
                        .as_ref()
                        .is_some_and(|p| !p.has_cold_start_buffer());
                    let seek_pending = st.clock.seek_epoch != st.completed_seek_epoch
                        || st.latest_frame.is_none()
                        || cold_start_need_blocks;
                    st.proxy_paused
                        .store(!st.clock.is_playing && !seek_pending, Ordering::Release);
                    should_wake = true;
                }
            }
            if should_wake {
                wake_ui(wake_hwnd.load(Ordering::Acquire));
            }
        }

        if let Some(err) = decode_err {
            if let Some(failed) = active_slot.take() {
                let ActiveSlot {
                    session_id,
                    stream_idx,
                    source,
                    codec,
                    codecs,
                    requested_codec,
                    attempt_plan,
                    attempt_idx,
                    decoder,
                    reported_backend,
                    hw_requested,
                    dxva_generation,
                    ever_decoded,
                    mut errors,
                    catch_up: _,
                    end_confirmed: _,
                    first_video_pts_sec,
                    pending_frame: _,
                } = failed;
                drop(decoder);
                errors.push(format!("{}: {err}", reported_backend.badge_label()));

                let stream_lost = shared.0.lock().is_ok_and(|st| {
                    st.proxy
                        .as_ref()
                        .is_some_and(|p| p.stats.upstream_lost.swap(false, Ordering::AcqRel))
                });
                let next_attempt = attempt_idx + usize::from(!stream_lost);
                if let Some((new_idx, mut new_decoder, first_frame)) = open_slot_from_attempt(
                    mf_opt,
                    &source,
                    clock.stream_width,
                    clock.stream_height,
                    dxva_bundle.as_ref(),
                    &attempt_plan,
                    next_attempt,
                    target_pos,
                    &frame_seq,
                    &shared,
                    session_id,
                    &mut errors,
                ) {
                    let (sw, sh) = new_decoder.src_size();
                    let actual_backend = first_frame.backend;
                    update_playing_status(
                        &shared,
                        &wake_hwnd,
                        session_id,
                        sw,
                        sh,
                        &codecs,
                        codec,
                        requested_codec,
                        hw_requested,
                        actual_backend,
                    );
                    let catch_up =
                        SeekCatchUp::after_open(&mut new_decoder, first_frame.pts_sec, target_pos);
                    if catch_up.is_none() || !has_latest_frame(&shared) {
                        publish_frame(&shared, &wake_hwnd, session_id, first_frame);
                    }
                    if catch_up.is_none() {
                        mark_seek_completed(&shared, session_id, clock.seek_epoch);
                    }
                    active_slot = Some(ActiveSlot {
                        session_id,
                        stream_idx,
                        source,
                        codec,
                        codecs,
                        requested_codec,
                        attempt_plan,
                        attempt_idx: new_idx,
                        decoder: new_decoder,
                        reported_backend: actual_backend,
                        hw_requested,
                        dxva_generation,
                        ever_decoded: true,
                        errors,
                        catch_up,
                        end_confirmed: false,
                        first_video_pts_sec,
                        pending_frame: None,
                    });
                } else if is_session_active(&shared, session_id) {
                    let combined = errors.join("；");
                    failover_to_next_stream_or_unavailable(
                        &shared,
                        &wake_hwnd,
                        &inflight_download,
                        session_id,
                        stream_idx,
                        codec,
                        &source,
                        !ever_decoded,
                        combined,
                    );
                }
            }
            drop(dxva_bundle);
            continue;
        }

        drop(dxva_bundle);
        if let Some(wait_dur) = wait_dur_opt {
            if let Ok(guard) = shared.0.lock() {
                let _ = shared.1.wait_timeout(guard, wait_dur);
            }
        }
    }

    drop(active_slot);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_stream(
        qn: u32,
        height: u32,
        codec: BiliVideoCodec,
        bandwidth: u64,
    ) -> BiliDashVideoStream {
        let codecs = match codec {
            BiliVideoCodec::Avc => "avc1.640028",
            BiliVideoCodec::Hevc => "hev1.1.6.L120.90",
            BiliVideoCodec::Av1 => "av01.0.08M.08",
        };
        BiliDashVideoStream {
            qn,
            quality_label: format!("{height}P"),
            width: (height * 16) / 9,
            height,
            frame_rate: "30".to_string(),
            bandwidth,
            codec,
            codec_id: codec.codecid(),
            codecs: codecs.to_string(),
            urls: vec![format!("https://example.invalid/{qn}_{}.m4s", codec.codecid())],
        }
    }

    #[test]
    fn video_sync_action_handles_seek_behind_ahead_and_in_sync() {
        assert_eq!(
            evaluate_video_sync_action(Some(10.0), 10.01, false),
            VideoSyncAction::PresentNow
        );
        assert_eq!(extract_url_host("https://upos-sz-mirrorcos.bilivideo.com:443/a.m4s"), "upos-sz-mirrorcos.bilivideo.com");
        let eng = BiliVideoEngine::new();
        eng.inject_synthetic_frame_for_test(
            DecodedVideoFrame::from_bgra(640, 360, 12.0, 1, Arc::new(vec![0u8; 640 * 360 * 4])),
            "avc1.640028",
        );
        assert!(eng.has_frame());
        let st = eng.stats();
        assert_eq!(st.width, 640);
        assert_eq!(st.height, 360);
        assert_eq!(st.codec, BiliVideoCodec::Avc);
        assert_eq!(
            evaluate_video_sync_action(Some(10.0), 42.0, false),
            VideoSyncAction::SeekTo(42.0)
        );
        assert_eq!(
            evaluate_video_sync_action(Some(10.0), 10.2, true),
            VideoSyncAction::SeekTo(10.2)
        );
        assert_eq!(
            evaluate_video_sync_action(Some(9.7), 10.0, false),
            VideoSyncAction::DropBehind
        );
        match evaluate_video_sync_action(Some(10.12), 10.0, false) {
            VideoSyncAction::Wait(d) => assert!(d.as_millis() >= 100 && d.as_millis() <= 130),
            other => panic!("expected Wait, got {other:?}"),
        }
    }

    #[test]
    fn compute_video_output_size_caps_width_and_preserves_aspect() {
        assert_eq!(compute_video_output_size(1920, 1080, 1280), (1280, 720));
        assert_eq!(compute_video_output_size(1280, 720, 1280), (1280, 720));
        assert_eq!(compute_video_output_size(854, 480, 1280), (854, 480));
        assert_eq!(compute_video_output_size(0, 1080, 1280), (0, 0));
    }

    #[test]
    fn video_engine_stop_clears_active_state_and_synthetic_frame() {
        let eng = BiliVideoEngine::new();
        assert!(!eng.is_active());
        assert_eq!(eng.status(), BiliVideoStatus::Idle);

        eng.inject_synthetic_frame_for_test(
            DecodedVideoFrame::from_bgra(64, 36, 1.5, 1, Arc::new(vec![0xFF; 64 * 36 * 4])),
            "avc1.640028",
        );
        assert!(eng.is_active());
        assert!(eng.latest_frame().is_some());
        assert!(matches!(
            eng.status(),
            BiliVideoStatus::Playing {
                width: 64,
                height: 36,
                codec: BiliVideoCodec::Avc,
                backend: BiliDecodeBackend::MediaFoundationSoftware,
                fallback_note: None,
                ..
            }
        ));

        eng.stop();
        assert!(!eng.is_active());
        assert!(eng.latest_frame().is_none());
        assert_eq!(eng.status(), BiliVideoStatus::Idle);
    }

    #[test]
    fn build_decode_attempt_plan_covers_all_codecs_and_capability_modes() {
        for codec in [BiliVideoCodec::Avc, BiliVideoCodec::Hevc, BiliVideoCodec::Av1] {
            let cap_hw_sw = CodecDecodeCapability {
                mf_hardware: true,
                mf_software: true,
                ffmpeg_software: true,
            };
            let caps_hw_sw = VideoCodecCapabilities {
                avc: cap_hw_sw,
                hevc: cap_hw_sw,
                av1: cap_hw_sw,
                has_dxgi_manager: true,
            };
            assert_eq!(
                build_decode_attempt_plan(codec, caps_hw_sw, true),
                vec![
                    BiliDecodeBackend::MediaFoundationHardware,
                    BiliDecodeBackend::MediaFoundationSoftware,
                    BiliDecodeBackend::FfmpegSoftware,
                ]
            );
            // HW disabled by user preference
            assert_eq!(
                build_decode_attempt_plan(codec, caps_hw_sw, false),
                vec![
                    BiliDecodeBackend::MediaFoundationSoftware,
                    BiliDecodeBackend::FfmpegSoftware,
                ]
            );
            // No DXGI device manager attached -> skip HW even if mf_hardware is true
            let mut no_dxgi = caps_hw_sw;
            no_dxgi.has_dxgi_manager = false;
            assert_eq!(
                build_decode_attempt_plan(codec, no_dxgi, true),
                vec![
                    BiliDecodeBackend::MediaFoundationSoftware,
                    BiliDecodeBackend::FfmpegSoftware,
                ]
            );
            // SW-only (no HW, no ffmpeg)
            let cap_sw = CodecDecodeCapability {
                mf_hardware: false,
                mf_software: true,
                ffmpeg_software: false,
            };
            let caps_sw = VideoCodecCapabilities {
                avc: cap_sw,
                hevc: cap_sw,
                av1: cap_sw,
                has_dxgi_manager: true,
            };
            assert_eq!(
                build_decode_attempt_plan(codec, caps_sw, true),
                vec![BiliDecodeBackend::MediaFoundationSoftware]
            );
            // Neither MF HW nor MF SW + ffmpeg available -> still tries MF SW before ffmpeg
            let cap_ff = CodecDecodeCapability {
                mf_hardware: false,
                mf_software: false,
                ffmpeg_software: true,
            };
            let caps_ff = VideoCodecCapabilities {
                avc: cap_ff,
                hevc: cap_ff,
                av1: cap_ff,
                has_dxgi_manager: true,
            };
            assert_eq!(
                build_decode_attempt_plan(codec, caps_ff, true),
                vec![
                    BiliDecodeBackend::MediaFoundationSoftware,
                    BiliDecodeBackend::FfmpegSoftware,
                ]
            );
            // Neither MF HW nor MF SW + no ffmpeg -> still tries MF SW as guaranteed attempt
            let caps_none = VideoCodecCapabilities {
                has_dxgi_manager: true,
                ..Default::default()
            };
            assert_eq!(
                build_decode_attempt_plan(codec, caps_none, true),
                vec![BiliDecodeBackend::MediaFoundationSoftware]
            );
        }
    }

    #[test]
    fn plan_stream_order_ranks_auto_explicit_and_height_cap() {
        let streams = vec![
            make_stream(80, 1080, BiliVideoCodec::Avc, 3_000_000),  // 0
            make_stream(80, 1080, BiliVideoCodec::Hevc, 2_200_000), // 1
            make_stream(80, 1080, BiliVideoCodec::Av1, 1_800_000),  // 2
            make_stream(64, 720, BiliVideoCodec::Avc, 1_500_000),   // 3
            make_stream(120, 2160, BiliVideoCodec::Hevc, 8_000_000), // 4
        ];

        let all_hw = VideoCodecCapabilities {
            avc: CodecDecodeCapability {
                mf_hardware: true,
                mf_software: true,
                ffmpeg_software: false,
            },
            hevc: CodecDecodeCapability {
                mf_hardware: true,
                mf_software: false,
                ffmpeg_software: false,
            },
            av1: CodecDecodeCapability {
                mf_hardware: true,
                mf_software: false,
                ffmpeg_software: false,
            },
            has_dxgi_manager: true,
        };
        // Auto + HW: within cap (<=1080), HEVC > AV1 > AVC, then above cap (4K HEVC).
        let auto_hw = plan_stream_order(&streams, BiliVideoCodecPref::Auto, 1080, all_hw, true);
        assert_eq!(auto_hw, vec![1, 2, 0, 3, 4]);

        // A codec the video offers only in a small size does not lower the picture.
        let mut few_hevc = streams.clone();
        few_hevc.remove(1);
        few_hevc.push(make_stream(32, 480, BiliVideoCodec::Hevc, 400_000));
        few_hevc.retain(|s| s.codec != BiliVideoCodec::Av1);
        let best = plan_stream_order(&few_hevc, BiliVideoCodecPref::Auto, 1080, all_hw, true)[0];
        assert_eq!((few_hevc[best].codec, few_hevc[best].height), (BiliVideoCodec::Avc, 1080));

        // Auto + SW-only: AVC > HEVC > AV1, with undecodable AV1 below decodable AVC/HEVC.
        let sw_caps = VideoCodecCapabilities {
            avc: CodecDecodeCapability {
                mf_hardware: false,
                mf_software: true,
                ffmpeg_software: false,
            },
            hevc: CodecDecodeCapability {
                mf_hardware: false,
                mf_software: true,
                ffmpeg_software: false,
            },
            av1: CodecDecodeCapability::default(),
            has_dxgi_manager: true,
        };
        let auto_sw = plan_stream_order(&streams, BiliVideoCodecPref::Auto, 1080, sw_caps, false);
        assert_eq!(auto_sw, vec![0, 3, 1, 2, 4]);

        // Explicit AV1 puts AV1 first, then remaining codecs by capability (AVC SW before HEVC SW).
        let exp_av1 = plan_stream_order(&streams, BiliVideoCodecPref::Av1, 1080, sw_caps, true);
        assert_eq!(exp_av1, vec![2, 0, 3, 1, 4]);

        // Explicit HEVC puts 1080p HEVC before 4K HEVC (cap=1080), then remaining codecs.
        let exp_hevc = plan_stream_order(&streams, BiliVideoCodecPref::Hevc, 1080, sw_caps, true);
        assert_eq!(exp_hevc, vec![1, 4, 0, 3, 2]);

        // Explicit AVC puts 1080p AVC, 720p AVC, then remaining codecs.
        let exp_avc = plan_stream_order(&streams, BiliVideoCodecPref::Avc, 1080, all_hw, true);
        assert_eq!(exp_avc[0..2], [0, 3]);
        assert_eq!(exp_avc.len(), streams.len());

        // Max height 720 selects 720p AVC before 1080p/2160p streams in Auto SW mode.
        let cap_720 = plan_stream_order(&streams, BiliVideoCodecPref::Auto, 720, sw_caps, false);
        assert_eq!(cap_720[0], 3);
        assert_eq!(cap_720.len(), streams.len());
    }

    #[test]
    fn plan_stream_order_uses_short_side_for_portrait() {
        let portrait: Vec<BiliDashVideoStream> = [(80, 1080), (64, 720), (32, 480)]
            .into_iter()
            .map(|(qn, short)| {
                let mut s = make_stream(qn, short, BiliVideoCodec::Avc, 1_000_000);
                s.width = short;
                s.height = short * 16 / 9;
                s
            })
            .collect();
        let caps = VideoCodecCapabilities::default();
        for (cap, first) in [(1080, 0), (720, 1), (480, 2)] {
            let order = plan_stream_order(&portrait, BiliVideoCodecPref::Auto, cap, caps, false);
            assert_eq!(order[0], first, "cap {cap}");
        }
    }

    /// 30 fps source with a keyframe every `gop` seconds, like Media Foundation: a seek lands on
    /// the keyframe before the position.
    struct FakeSource {
        gop: f64,
        duration: f64,
        next: f64,
        last: Option<f64>,
        eof: bool,
        seeks: Vec<f64>,
        reads: usize,
        converted: usize,
    }

    impl FakeSource {
        fn new(gop: f64, duration: f64) -> Self {
            Self {
                gop,
                duration,
                next: 0.0,
                last: None,
                eof: false,
                seeks: Vec::new(),
                reads: 0,
                converted: 0,
            }
        }
    }

    impl FrameSource for FakeSource {
        fn last_pts_sec(&self) -> Option<f64> {
            self.last
        }

        fn eof(&self) -> bool {
            self.eof
        }

        fn seek_to(&mut self, pos_sec: f64) {
            self.seeks.push(pos_sec);
            self.next = (pos_sec.min(self.duration - 0.01) / self.gop).floor() * self.gop;
            self.last = Some(pos_sec);
            self.eof = false;
        }

        fn read_frame(
            &mut self,
            decode_pixels: bool,
            seq: u64,
        ) -> Result<Option<DecodedVideoFrame>, String> {
            if self.next >= self.duration - 1e-6 {
                self.eof = true;
                return Ok(None);
            }
            self.reads += 1;
            let pts = self.next;
            self.last = Some(pts);
            self.next += 1.0 / 30.0;
            if !decode_pixels {
                return Ok(None);
            }
            self.converted += 1;
            Ok(Some(DecodedVideoFrame::from_bgra(2, 2, pts, seq, Arc::new(vec![0; 16]))))
        }
    }

    fn run_catch_up(
        cu: &mut SeekCatchUp,
        src: &mut FakeSource,
        target: f64,
        playing: bool,
    ) -> Option<f64> {
        let seq = AtomicU64::new(0);
        for _ in 0..100_000 {
            match cu.step(src, target, playing, Duration::ZERO, &seq).unwrap() {
                CatchUpStep::Pending(_) => assert!(!cu.needs_new_seek(target)),
                CatchUpStep::Done(f) => return f.map(|f| f.pts_sec),
            }
        }
        panic!("catch-up never finished");
    }

    #[test]
    fn seek_catch_up_reaches_target_with_one_seek_and_few_conversions() {
        for playing in [false, true] {
            let mut src = FakeSource::new(10.0, 60.0);
            src.seek_to(19.5);
            let mut cu = SeekCatchUp::new(19.5);
            let pts = run_catch_up(&mut cu, &mut src, 19.5, playing).unwrap();
            assert!((pts - 19.5).abs() < 0.051, "playing={playing} pts={pts}");
            if !playing {
                assert!(pts <= 19.501 && pts > 19.5 - 0.034, "pts={pts}");
            }
            assert_eq!(src.seeks.len(), 1);
            assert!(src.reads > 280, "must decode from the keyframe: {}", src.reads);
            assert!(src.converted <= 6, "converted {} frames", src.converted);
        }
    }

    #[test]
    fn seek_catch_up_shows_last_frame_past_the_end() {
        let mut src = FakeSource::new(10.0, 24.0);
        src.seek_to(30.0);
        let mut cu = SeekCatchUp::new(30.0);
        let pts = run_catch_up(&mut cu, &mut src, 30.0, false).unwrap();
        assert!(pts > 23.9, "pts={pts}");
        assert!(src.eof, "the end must be known afterwards");
        assert_eq!(src.seeks.len(), 2);
    }

    #[test]
    fn seek_catch_up_reseeks_only_when_it_helps() {
        let mut cu = SeekCatchUp::new(100.0);
        cu.last_read_pts = Some(95.0);
        assert!(!cu.needs_new_seek(100.0));
        assert!(!cu.needs_new_seek(104.0));
        assert!(cu.needs_new_seek(90.0));
        assert!(cu.needs_new_seek(113.0));
        cu.last_read_pts = Some(112.5);
        assert!(!cu.needs_new_seek(113.0));

        let mut src = FakeSource::new(10.0, 60.0);
        assert!(SeekCatchUp::after_open(&mut src, 9.98, 10.0).is_none());
        assert!(SeekCatchUp::after_open(&mut src, 10.0, 18.0).is_some());
        assert!(src.seeks.is_empty());
        assert!(SeekCatchUp::after_open(&mut src, 0.0, 40.0).is_some());
        assert_eq!(src.seeks, vec![40.0]);
    }

    /// Drives the real worker on a local file with a 10 s keyframe interval. Runs only when
    /// `AM_LIGHT_LONG_GOP_MP4` names such a file (30 fps, at least 24 s).
    #[test]
    fn long_gop_seek_lands_on_target_and_idles_past_the_end() {
        let Some(path) = std::env::var_os("AM_LIGHT_LONG_GOP_MP4").map(PathBuf::from) else {
            return;
        };
        let eng = BiliVideoEngine::new();
        if let Ok(mut st) = eng.shared.0.lock() {
            st.clock.active = true;
            st.clock.session_id = 1;
            st.clock.source = Some(VideoMediaSource::LocalFile(path));
            st.clock.stream_width = 1280;
            st.clock.stream_height = 720;
            st.sync_signals();
        }
        eng.ensure_worker_started();
        let wait_for = |what: &str, ok: &dyn Fn(f64) -> bool| -> f64 {
            let t0 = Instant::now();
            loop {
                let pts = eng.latest_frame().map(|f| f.pts_sec);
                if let Some(p) = pts.filter(|p| ok(*p)) {
                    eprintln!("LONG_GOP {what}: pts={p:.3} after {} ms", t0.elapsed().as_millis());
                    return p;
                }
                assert!(t0.elapsed() < Duration::from_secs(8), "{what}: stuck at {pts:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait_for("open", &|_| true);

        // Paused seek far from the keyframe: exactly the frame that covers the position.
        for target in [7.31, 9.95, 12.5, 3.2] {
            eng.sync_audio_clock(target, false, true);
            wait_for("paused seek", &|p| p <= target + 0.001 && p > target - 1.0 / 30.0 - 0.001);
        }

        // Playing after a seek: the picture catches up with the clock and then stays with it.
        let t0 = Instant::now();
        eng.sync_audio_clock(16.0, true, true);
        let mut in_sync_since: Option<Instant> = None;
        while in_sync_since.is_none_or(|t| t.elapsed() < Duration::from_millis(1000)) {
            assert!(t0.elapsed() < Duration::from_secs(7), "never stayed in sync");
            let now = 16.0 + t0.elapsed().as_secs_f64();
            eng.sync_audio_clock(now, true, false);
            std::thread::sleep(Duration::from_millis(16));
            if (eng.latest_frame().unwrap().pts_sec - now).abs() > 0.2 {
                in_sync_since = None;
            } else if in_sync_since.is_none() {
                eprintln!("LONG_GOP playing: in sync after {} ms", t0.elapsed().as_millis());
                in_sync_since = Some(Instant::now());
            }
        }

        // The clock runs past the end of the video: last frame stays, the worker sleeps.
        eng.sync_audio_clock(23.8, true, true);
        wait_for("tail", &|p| p > 23.7);
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(1500) {
            eng.sync_audio_clock(23.8 + t0.elapsed().as_secs_f64() * 3.0, true, false);
            std::thread::sleep(Duration::from_millis(16));
        }
        let before = eng.frame_seq_counter.load(Ordering::Acquire);
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(1000) {
            eng.sync_audio_clock(28.3 + t0.elapsed().as_secs_f64(), true, false);
            std::thread::sleep(Duration::from_millis(16));
        }
        let reads = eng.frame_seq_counter.load(Ordering::Acquire) - before;
        eprintln!("LONG_GOP reads per second past the end={reads}");
        assert!(reads <= 40, "worker spins past the end: {reads} reads/s");

        // Seeking past the end while paused still shows the last frame.
        eng.sync_audio_clock(2.0, false, true);
        wait_for("back", &|p| p < 2.1);
        eng.sync_audio_clock(23.99, false, true);
        wait_for("paused tail", &|p| p > 23.9);
        eng.stop();
    }

    #[test]
    fn cache_filename_distinguishes_av1_hevc_and_avc() {
        let avc = cache_filename_for_stream("BV1xx411c7mD", 12345, 80, 1920, 1080, 7, "avc1.640028");
        let hevc =
            cache_filename_for_stream("BV1xx411c7mD", 12345, 80, 1920, 1080, 12, "hev1.1.6.L120.90");
        let av1 =
            cache_filename_for_stream("BV1xx411c7mD", 12345, 80, 1920, 1080, 13, "av01.0.08M.08");
        assert_ne!(avc, hevc);
        assert_ne!(avc, av1);
        assert_ne!(hevc, av1);
        assert!(avc.starts_with("bili_") && avc.ends_with(".mp4"));
    }

    fn assert_pixel_close(actual: &[u8], expected: [u8; 4], tol: u8) {
        assert_eq!(actual.len(), 4);
        assert_eq!(actual[3], 0xFF, "alpha must be opaque");
        for i in 0..3 {
            let diff = actual[i].abs_diff(expected[i]);
            assert!(
                diff <= tol,
                "channel {i}: actual={} expected={} tol={tol}",
                actual[i],
                expected[i]
            );
        }
    }

    #[test]
    fn yuv_converters_decode_white_black_green_neutral_and_downscale() {
        // 4x2 BT.601 studio test cases:
        // white=(235,128,128), black=(16,128,128), green=(145,54,34), neutral=(126,128,128)
        let cases = [
            ((235u8, 128u8, 128u8), [255u8, 255, 255, 255]),
            ((16u8, 128u8, 128u8), [0u8, 0, 0, 255]),
            ((145u8, 54u8, 34u8), [0u8, 255, 0, 255]),
            ((126u8, 128u8, 128u8), [128u8, 128, 128, 255]),
        ];

        for ((y, u, v), expected_bgra) in cases {
            // NV12 (4x2)
            let nv_y = vec![y; 4 * 2];
            let nv_uv = vec![u, v, u, v];
            let mut dst = vec![0u8; 4 * 2 * 4];
            assert!(convert_nv12_to_bgra(
                &nv_y, &nv_uv, 4, 4, 4, 2, 4, 2, true, false, &mut dst
            ));
            for px in dst.chunks_exact(4) {
                assert_pixel_close(px, expected_bgra, 2);
            }
            // NV12 downscale 4x2 -> 2x1
            let mut small = vec![0u8; 2 * 4];
            assert!(convert_nv12_to_bgra(
                &nv_y, &nv_uv, 4, 4, 4, 2, 2, 1, true, false, &mut small
            ));
            for px in small.chunks_exact(4) {
                assert_pixel_close(px, expected_bgra, 2);
            }

            // IYUV (4x2)
            let iy_y = vec![y; 8];
            let iy_u = vec![u; 2];
            let iy_v = vec![v; 2];
            dst.fill(0);
            assert!(convert_iyuv_to_bgra(
                &iy_y, &iy_u, &iy_v, 4, 2, 2, 4, 2, 4, 2, true, false, &mut dst
            ));
            for px in dst.chunks_exact(4) {
                assert_pixel_close(px, expected_bgra, 2);
            }

            // YUY2 (4x2 -> 8 bytes/row)
            let yuy2 = vec![y, u, y, v, y, u, y, v, y, u, y, v, y, u, y, v];
            dst.fill(0);
            assert!(convert_yuy2_to_bgra(
                &yuy2, 8, 4, 2, 4, 2, true, false, &mut dst
            ));
            for px in dst.chunks_exact(4) {
                assert_pixel_close(px, expected_bgra, 2);
            }

            // P010 (4x2 -> little-endian u16 with sample in upper 10 bits)
            let y16 = (y as u16) << 8 | 0x0040;
            let u16v = (u as u16) << 8;
            let v16v = (v as u16) << 8;
            let mut p010_y = Vec::with_capacity(4 * 2 * 2);
            for _ in 0..8 {
                p010_y.extend_from_slice(&y16.to_le_bytes());
            }
            let mut p010_uv = Vec::with_capacity(2 * 4);
            for _ in 0..2 {
                p010_uv.extend_from_slice(&u16v.to_le_bytes());
                p010_uv.extend_from_slice(&v16v.to_le_bytes());
            }
            dst.fill(0);
            assert!(convert_p010_to_bgra(
                &p010_y, &p010_uv, 8, 8, 4, 2, 4, 2, true, false, &mut dst
            ));
            for px in dst.chunks_exact(4) {
                assert_pixel_close(px, expected_bgra, 2);
            }
            // P010 downscale 4x2 -> 2x1
            small.fill(0);
            assert!(convert_p010_to_bgra(
                &p010_y, &p010_uv, 8, 8, 4, 2, 2, 1, true, false, &mut small
            ));
            for px in small.chunks_exact(4) {
                assert_pixel_close(px, expected_bgra, 2);
            }
        }

        // Bounds check: short buffers return false without panicking.
        let mut tiny = [0u8; 4];
        assert!(!convert_nv12_to_bgra(
            &[0u8; 2], &[0u8; 2], 4, 4, 4, 2, 1, 1, false, false, &mut tiny
        ));
        assert!(!convert_p010_to_bgra(
            &[0u8; 4], &[0u8; 4], 8, 8, 4, 2, 1, 1, false, false, &mut tiny
        ));
    }

    #[test]
    fn probe_video_codec_capabilities_smoke_test() {
        let caps_no_dxgi = probe_video_codec_capabilities(false);
        assert!(!caps_no_dxgi.has_dxgi_manager);
        assert!(!caps_no_dxgi.avc.mf_hardware);
        assert!(!caps_no_dxgi.hevc.mf_hardware);
        assert!(!caps_no_dxgi.av1.mf_hardware);
        assert_eq!(caps_no_dxgi.for_codec(BiliVideoCodec::Avc), caps_no_dxgi.avc);
        assert_eq!(caps_no_dxgi.for_codec(BiliVideoCodec::Hevc), caps_no_dxgi.hevc);
        assert_eq!(caps_no_dxgi.for_codec(BiliVideoCodec::Av1), caps_no_dxgi.av1);

        let caps_with_dxgi = probe_video_codec_capabilities(true);
        assert!(caps_with_dxgi.has_dxgi_manager);
    }

    #[test]
    fn describe_fallback_note_reports_hw_downgrade_and_codec_switch() {
        assert_eq!(
            describe_fallback_note(
                BiliVideoCodec::Hevc,
                BiliVideoCodec::Hevc,
                true,
                BiliDecodeBackend::MediaFoundationHardware
            ),
            None
        );
        assert_eq!(
            describe_fallback_note(
                BiliVideoCodec::Avc,
                BiliVideoCodec::Avc,
                false,
                BiliDecodeBackend::MediaFoundationSoftware
            ),
            None
        );
        assert_eq!(
            describe_fallback_note(
                BiliVideoCodec::Avc,
                BiliVideoCodec::Avc,
                true,
                BiliDecodeBackend::MediaFoundationSoftware
            ),
            Some("硬解不可用，已切换软解".to_string())
        );
        assert_eq!(
            describe_fallback_note(
                BiliVideoCodec::Av1,
                BiliVideoCodec::Av1,
                true,
                BiliDecodeBackend::FfmpegSoftware
            ),
            Some("硬解与系统软解不可用，已切换 FFmpeg 软解".to_string())
        );
        assert_eq!(
            describe_fallback_note(
                BiliVideoCodec::Av1,
                BiliVideoCodec::Avc,
                true,
                BiliDecodeBackend::MediaFoundationSoftware
            ),
            Some("AV1 缺少解码器，已回退 H.264 软解".to_string())
        );
        assert_eq!(
            describe_fallback_note(
                BiliVideoCodec::Av1,
                BiliVideoCodec::Hevc,
                true,
                BiliDecodeBackend::MediaFoundationHardware
            ),
            Some("AV1 不可用，已切换 H.265 硬解".to_string())
        );
    }

    async fn spawn_mock_range_origin(
        payload: Arc<Vec<u8>>,
        always_403: bool,
    ) -> (
        String,
        Arc<AtomicUsize>,
        tokio::task::AbortHandle,
    ) {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std_listener.set_nonblocking(true).unwrap();
        let addr = std_listener.local_addr().unwrap();
        let listener = tokio::net::TcpListener::from_std(std_listener).unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        let task = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&payload);
                let hits_conn = Arc::clone(&hits_srv);
                tokio::spawn(async move {
                    let stop = AtomicBool::new(false);
                    let notify = tokio::sync::Notify::new();
                    let Some(head) = read_http_request_head(&mut sock, &stop, &notify).await else {
                        return;
                    };
                    hits_conn.fetch_add(1, Ordering::Relaxed);
                    if always_403 {
                        let _ = sock
                            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let total = data.len() as u64;
                    let range_hdr = head.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("range") {
                            Some(v.trim().to_string())
                        } else {
                            None
                        }
                    });
                    match range_hdr.as_deref().map(|r| parse_http_byte_range(r, Some(total))) {
                        Some(ParsedHttpRange::Satisfiable(s, e)) => {
                            let len = (e - s + 1) as usize;
                            let hdr = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {s}-{e}/{total}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                            );
                            let _ = sock.write_all(hdr.as_bytes()).await;
                            let _ = sock.write_all(&data[s as usize..=e as usize]).await;
                        }
                        Some(ParsedHttpRange::Unsatisfiable) => {
                            let hdr = format!(
                                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            );
                            let _ = sock.write_all(hdr.as_bytes()).await;
                        }
                        _ => {
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                            );
                            let _ = sock.write_all(hdr.as_bytes()).await;
                            let _ = sock.write_all(&data).await;
                        }
                    }
                });
            }
        });
        (format!("http://127.0.0.1:{}/upstream.mp4", addr.port()), hits, task.abort_handle())
    }

    #[test]
    fn http_byte_range_parser_covers_open_closed_suffix_and_invalid() {
        assert_eq!(
            parse_http_byte_range("bytes=0-99", Some(1000)),
            ParsedHttpRange::Satisfiable(0, 99)
        );
        assert_eq!(
            parse_http_byte_range("bytes=900-", Some(1000)),
            ParsedHttpRange::Satisfiable(900, 999)
        );
        assert_eq!(
            parse_http_byte_range("bytes=-128", Some(1000)),
            ParsedHttpRange::Satisfiable(872, 999)
        );
        assert_eq!(
            parse_http_byte_range("bytes=1000-", Some(1000)),
            ParsedHttpRange::Unsatisfiable
        );
    }

    #[tokio::test]
    async fn video_range_proxy_serves_seed_range_failover_and_clean_shutdown() {
        let total_size = 1_400_000usize;
        let payload: Arc<Vec<u8>> = Arc::new(
            (0..total_size)
                .map(|i| ((i.wrapping_mul(31) ^ (i >> 7)) & 0xFF) as u8)
                .collect(),
        );
        let (bad_url, bad_hits, bad_abort) =
            spawn_mock_range_origin(Arc::clone(&payload), true).await;
        let (good_url, good_hits, good_abort) =
            spawn_mock_range_origin(Arc::clone(&payload), false).await;

        let stream = BiliDashVideoStream {
            qn: 80,
            quality_label: "1080P".to_string(),
            width: 1920,
            height: 1080,
            frame_rate: "30".to_string(),
            bandwidth: 2_000_000,
            codec: BiliVideoCodec::Avc,
            codec_id: 7,
            codecs: "avc1.640028".to_string(),
            urls: vec![bad_url, good_url],
        };
        let shared = Arc::new((Mutex::new(SharedVideoState::default()), Condvar::new()));
        if let Ok(mut st) = shared.0.lock() {
            st.clock.active = true;
            st.clock.session_id = 1;
        }
        let wake = Arc::new(AtomicUsize::new(0));
        let seeded = probe_and_seed_video_stream(
            "https://www.bilibili.com/video/BV1test",
            &stream,
            1,
            &shared,
            &wake,
        )
        .await
        .expect("seed should succeed via mirror #1 after mirror #0 403");

        assert!(bad_hits.load(Ordering::Relaxed) >= 1);
        assert_eq!(good_hits.load(Ordering::Relaxed), 1);
        assert_eq!(seeded.total_len, Some(total_size as u64));

        // Pause prefetch so mid-file range assertion verifies exact demand-fetch hit count.
        let paused = Arc::new(AtomicBool::new(true));
        let rt = tokio::runtime::Handle::current();
        let proxy = VideoRangeProxy::start(&rt, seeded, paused).expect("proxy starts");
        let proxy_url = proxy.local_url().to_string();
        let client = reqwest::Client::new();

        let head_resp = client.head(&proxy_url).send().await.expect("HEAD succeeds");
        assert_eq!(head_resp.status().as_u16(), 200);
        assert_eq!(
            head_resp
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some(total_size.to_string().as_str())
        );

        let r0 = client
            .get(&proxy_url)
            .header("Range", "bytes=0-65535")
            .send()
            .await
            .expect("seed range GET succeeds");
        assert_eq!(r0.status().as_u16(), 206);
        let b0 = r0.bytes().await.expect("seed bytes");
        assert_eq!(b0.as_ref(), &payload[0..65536]);
        // Seeded block 0 must serve 0..64K without an extra upstream hit.
        assert_eq!(good_hits.load(Ordering::Relaxed), 1);

        let r_mid = client
            .get(&proxy_url)
            .header("Range", "bytes=700000-765535")
            .send()
            .await
            .expect("mid range GET succeeds");
        assert_eq!(r_mid.status().as_u16(), 206);
        let b_mid = r_mid.bytes().await.expect("mid bytes");
        assert_eq!(b_mid.as_ref(), &payload[700_000..=765_535]);
        assert!(good_hits.load(Ordering::Relaxed) >= 2);

        let r_416 = client
            .get(&proxy_url)
            .header("Range", format!("bytes={total_size}-"))
            .send()
            .await
            .expect("416 GET succeeds");
        assert_eq!(r_416.status().as_u16(), 416);

        drop(proxy);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(client.get(&proxy_url).send().await.is_err());

        bad_abort.abort();
        good_abort.abort();
    }

    fn seeded_for_test(
        url: String,
        total: usize,
        bandwidth_bps: u64,
        renew: Option<RenewLinks>,
    ) -> SeededVideoStream {
        SeededVideoStream {
            urls: vec![url],
            active_idx: 0,
            referer: "https://www.bilibili.com".to_string(),
            total_len: Some(total as u64),
            accepts_ranges: true,
            bandwidth_bps,
            initial_blocks: Vec::new(),
            renew,
        }
    }

    #[tokio::test]
    async fn video_range_proxy_asks_for_new_links_once_the_old_ones_are_refused() {
        let payload: Arc<Vec<u8>> = Arc::new((0..900_000).map(|i| (i % 251) as u8).collect());
        let (dead_url, dead_hits, dead_abort) =
            spawn_mock_range_origin(Arc::clone(&payload), true).await;
        let (live_url, live_hits, live_abort) =
            spawn_mock_range_origin(Arc::clone(&payload), false).await;
        let asked = Arc::new(AtomicUsize::new(0));
        let asked_in = Arc::clone(&asked);
        let renew: RenewLinks = Arc::new(move || {
            asked_in.fetch_add(1, Ordering::Relaxed);
            let url = live_url.clone();
            Box::pin(async move { Ok(vec![url]) })
        });
        let seeded = seeded_for_test(dead_url, payload.len(), 0, Some(renew));
        let paused = Arc::new(AtomicBool::new(true));
        let proxy = VideoRangeProxy::start(&tokio::runtime::Handle::current(), seeded, paused)
            .expect("proxy starts");
        let body = reqwest::Client::new()
            .get(proxy.local_url())
            .header("Range", "bytes=0-")
            .send()
            .await
            .expect("GET succeeds")
            .bytes()
            .await
            .expect("whole body");
        assert_eq!(body.as_ref(), payload.as_slice());
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        assert_eq!(dead_hits.load(Ordering::Relaxed), 1);
        assert_eq!(live_hits.load(Ordering::Relaxed), 2);
        assert!(!proxy.stats.upstream_lost.load(Ordering::Relaxed));
        dead_abort.abort();
        live_abort.abort();
    }

    #[tokio::test]
    async fn video_range_proxy_fetches_a_seeded_block_that_was_cut_off_again() {
        let payload: Arc<Vec<u8>> = Arc::new((0..900_000).map(|i| (i % 251) as u8).collect());
        let (url, hits, abort) = spawn_mock_range_origin(Arc::clone(&payload), false).await;
        let mut seeded = seeded_for_test(url, payload.len(), 0, None);
        seeded.initial_blocks = vec![(0, Arc::new(payload[..100_000].to_vec()))];
        let paused = Arc::new(AtomicBool::new(true));
        let proxy = VideoRangeProxy::start(&tokio::runtime::Handle::current(), seeded, paused)
            .expect("proxy starts");
        let body = reqwest::Client::new()
            .get(proxy.local_url())
            .header("Range", "bytes=0-")
            .send()
            .await
            .expect("GET succeeds")
            .bytes()
            .await
            .expect("whole body");
        assert_eq!(body.as_ref(), payload.as_slice());
        assert_eq!(hits.load(Ordering::Relaxed), 2);
        abort.abort();
    }

    #[test]
    fn worker_learns_the_codecs_while_a_video_is_looked_up() {
        let eng = BiliVideoEngine::new();
        eng.mark_resolving();
        let known = || eng.shared.0.lock().unwrap().cached_caps.is_some();
        let started = Instant::now();
        while !known() && started.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(known());
    }

    #[test]
    fn read_ahead_covers_seconds_of_the_stream_and_follows_the_reader() {
        assert_eq!(read_ahead_blocks(0), VIDEO_PROXY_MIN_AHEAD_BLOCKS);
        assert_eq!(read_ahead_blocks(3_000_000), 5);
        assert_eq!(read_ahead_blocks(40_000_000), VIDEO_PROXY_MAX_AHEAD_BLOCKS);

        let mut st = ProxyUpstreamState {
            urls: Vec::new(),
            active_url_idx: 0,
            referer: String::new(),
            total_len: Some(VIDEO_PROXY_BLOCK_BYTES * 10 + 1),
            accepts_ranges: true,
            cache: BlockCache::new(),
            inflight: HashMap::new(),
            renew: None,
            read_block: 0,
            ahead_blocks: 3,
            prefetch_tasks: 0,
        };
        st.cache.insert(1, Arc::new(vec![1]));
        st.inflight.insert(2, Arc::new(tokio::sync::Notify::new()));
        assert_eq!(st.next_block_ahead(), Some(3));
        st.cache.insert(3, Arc::new(vec![1]));
        assert_eq!(st.next_block_ahead(), None);
        // After a seek close to the end only what is left of the file counts.
        st.read_block = 9;
        assert_eq!(st.next_block_ahead(), Some(10));
        st.cache.insert(10, Arc::new(vec![1]));
        assert_eq!(st.next_block_ahead(), None);
    }

    #[test]
    fn real_mp4_fixtures_decode_over_http_range_proxy() {
        let Ok(dir) = std::env::var("AM_LIGHT_REAL_MP4_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        if !dir.is_dir() {
            return;
        }
        let fixtures = [
            ("test_h264.mp4", BiliVideoCodec::Avc),
            ("test_h265.mp4", BiliVideoCodec::Hevc),
            ("test_av1.mp4", BiliVideoCodec::Av1),
        ];
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime");

        for (fname, codec) in fixtures {
            let path = dir.join(fname);
            if !path.is_file() {
                continue;
            }
            let raw = Arc::new(std::fs::read(&path).expect("read fixture"));
            let (proxy, origin_abort) = rt.block_on(async {
                let (origin_url, _hits, origin_abort) =
                    spawn_mock_range_origin(Arc::clone(&raw), false).await;
                let stream = BiliDashVideoStream {
                    qn: 80,
                    quality_label: "720P".to_string(),
                    width: 1280,
                    height: 720,
                    frame_rate: "30".to_string(),
                    bandwidth: 1_500_000,
                    codec,
                    codec_id: codec.codecid(),
                    codecs: codec.short_label().to_string(),
                    urls: vec![origin_url],
                };
                let shared = Arc::new((Mutex::new(SharedVideoState::default()), Condvar::new()));
                if let Ok(mut st) = shared.0.lock() {
                    st.clock.active = true;
                    st.clock.session_id = 1;
                }
                let wake = Arc::new(AtomicUsize::new(0));
                let seeded = probe_and_seed_video_stream(
                    "https://www.bilibili.com/video/BV1test",
                    &stream,
                    1,
                    &shared,
                    &wake,
                )
                .await
                .expect("seed fixture");
                let proxy = VideoRangeProxy::start(
                    &tokio::runtime::Handle::current(),
                    seeded,
                    Arc::new(AtomicBool::new(false)),
                )
                .expect("proxy start");
                (proxy, origin_abort)
            });

            // Test software/fallback path over HTTP URL (always valid on CPU without D3D device).
            eprintln!("[bili_video_stream_test] {fname} SW start url={}", proxy.local_url());
            let (frame_sw, backend_sw) =
                decode_first_frame_from_url(proxy.local_url(), codec, false, None, None)
                    .unwrap_or_else(|e| panic!("HTTP stream SW decode failed for {fname}: {e}"));
            eprintln!(
                "[bili_video_stream_test] {fname} SW ok: {}x{} via {:?}",
                frame_sw.width, frame_sw.height, backend_sw
            );
            assert!(frame_sw.width >= 2 && frame_sw.height >= 2);
            assert_ne!(backend_sw, BiliDecodeBackend::MediaFoundationHardware);

            // Also verify allow_hw=true transparently decodes (either HW or clean SW fallback).
            eprintln!("[bili_video_stream_test] {fname} AUTO start");
            let (frame_auto, backend_auto) =
                decode_first_frame_from_url(proxy.local_url(), codec, true, None, None)
                    .unwrap_or_else(|e| panic!("HTTP stream auto decode failed for {fname}: {e}"));
            eprintln!(
                "[bili_video_stream_test] {fname} AUTO ok: {}x{} via {:?}",
                frame_auto.width, frame_auto.height, backend_auto
            );
            assert!(frame_auto.width >= 2 && frame_auto.height >= 2);

            drop(proxy);
            origin_abort.abort();
        }
    }

    #[test]
    fn unpause_does_not_jump_250ms_and_direct_live_clock_holds_until_calibrated() {
        let stale = Instant::now();
        let now = stale + Duration::from_secs(3);
        let mut was_playing = false;
        let mut last_pos = 0.0f64;
        let mut last_snap = stale;

        // 1. UI fallback unpause from parked frame-0 must reset snapshot anchor (no +0.25s jump).
        let inactive_live = crate::native_player::LiveAudioClock::default();
        let res = resolve_video_master_clock(
            false,
            0.0,
            true,
            1,
            inactive_live,
            now,
            &mut was_playing,
            &mut last_pos,
            &mut last_snap,
            1,
        );
        assert!(res.effective_playing);
        assert!(
            res.target_pos_sec.abs() < 1e-6,
            "unpause must not jump +250ms; got {}",
            res.target_pos_sec
        );
        assert_eq!(last_snap, now);

        // 2. Direct LiveAudioClock while playing & uncalibrated holds cleanly at live.position_sec.
        let mut live = crate::native_player::LiveAudioClock {
            session_gen: 7,
            active: true,
            is_playing: true,
            calibrated: false,
            position_sec: 0.0,
            first_audio_pts_sec: 0.021,
            anchor_instant: Some(stale),
            playback_rate: 1.0,
            output_latency_sec: 0.034,
            timeline_epoch: 1,
        };
        let res_uncal = resolve_video_master_clock(
            false,
            0.0,
            true,
            1,
            live,
            now,
            &mut was_playing,
            &mut last_pos,
            &mut last_snap,
            1,
        );
        assert!(res_uncal.awaiting_audio_calibration);
        assert_eq!(res_uncal.target_pos_sec, 0.0);
        assert_eq!(res_uncal.first_audio_pts_sec, 0.021);

        // 3. Once calibrated, derives target_pos directly from anchor + rate - output_latency.
        live.calibrated = true;
        live.position_sec = 1.0;
        live.anchor_instant = Some(now - Duration::from_millis(50));
        let res_cal = resolve_video_master_clock(
            false,
            0.8,
            true,
            1,
            live,
            now,
            &mut was_playing,
            &mut last_pos,
            &mut last_snap,
            1,
        );
        assert!(!res_cal.awaiting_audio_calibration);
        assert!(
            (res_cal.target_pos_sec - (1.0 + 0.050 - 0.034)).abs() < 0.002,
            "expected ~1.016s, got {}",
            res_cal.target_pos_sec
        );

        // 4. Startup hold parks playback cleanly even when audio clock is active.
        let res_held = resolve_video_master_clock(
            true,
            0.0,
            true,
            1,
            live,
            now,
            &mut was_playing,
            &mut last_pos,
            &mut last_snap,
            1,
        );
        assert!(!res_held.effective_playing);
        assert_eq!(res_held.target_pos_sec, 0.0);
    }

    #[test]
    fn pending_frame_holds_until_within_8ms_and_elst_pts_alignment() {
        // Frame 1 at 33.3ms must wait while target_pos is 0.0s (eliminates +1 frame early bias).
        assert!(matches!(
            evaluate_pending_frame(0.0333, 0.0, 1.0),
            PendingFrameDecision::Wait(d) if d >= Duration::from_millis(20)
        ));
        // Still waits at +10ms ahead (> 8ms threshold).
        assert!(matches!(
            evaluate_pending_frame(0.0333, 0.023, 1.0),
            PendingFrameDecision::Wait(_)
        ));
        // Publishes once aligned PTS <= target_pos + 0.008.
        assert_eq!(
            evaluate_pending_frame(0.0333, 0.026, 1.0),
            PendingFrameDecision::PublishNow
        );
        assert_eq!(
            evaluate_pending_frame(0.0333, 0.0333, 1.0),
            PendingFrameDecision::PublishNow
        );
        // Drops when behind beyond catch-up threshold, seeks on large drift.
        assert_eq!(
            evaluate_pending_frame(0.0333, 0.25, 1.0),
            PendingFrameDecision::DropBehind
        );
        assert_eq!(
            evaluate_pending_frame(0.0333, 5.0, 1.0),
            PendingFrameDecision::SeekTo(5.0)
        );

        // DASH elst/tfdt alignment: small offset uses first_audio_pts_sec; > 2.0s diverges to first_video_pts_sec.
        assert!((align_video_pts_to_audio_timeline(0.080, 0.000, 0.080) - 0.0).abs() < 1e-6);
        assert!((align_video_pts_to_audio_timeline(0.113, 0.000, 0.080) - 0.033).abs() < 1e-6);
        assert!((align_video_pts_to_audio_timeline(120.033, 120.0, 0.0) - 0.033).abs() < 1e-6);
    }

    #[test]
    fn portrait_preloader_lru_ttl_cancel_and_clear() {
        let mk_key = |id: &str| PortraitPreloadKey {
            track_id: id.to_string(),
            max_height: 1080,
            codec_pref: BiliVideoCodecPref::Auto,
            cdn_pref: BilibiliCdnPref::Auto,
            cookie_fp: 99,
        };
        let mk_entry = |id: &str, url: &str, stored_at: Instant| PreloadedPortraitEntry {
            key: mk_key(id),
            meta: BiliVideoAndDanmakuMeta {
                bvid: id.to_string(),
                cid: 1,
                width: 1080,
                height: 1920,
                ..Default::default()
            },
            ordered_streams: vec![make_stream(80, 1080, BiliVideoCodec::Avc, 2_000_000)],
            selected_stream_idx: 0,
            seeded_video: SeededVideoStream {
                urls: vec![url.to_string()],
                active_idx: 0,
                referer: "https://www.bilibili.com".to_string(),
                total_len: Some(2_000_000),
                accepts_ranges: true,
                bandwidth_bps: 2_000_000,
                initial_blocks: vec![(0, Arc::new(vec![0u8; 4096]))],
                renew: None,
            },
            stored_at,
        };

        let mut cache = PortraitPreloadCache::new();
        let t0 = Instant::now();
        cache.insert(mk_entry("bili:BV1a:1", "https://example.invalid/a.m4s", t0), t0);
        cache.insert(mk_entry("bili:BV1b:2", "https://example.invalid/b.m4s", t0), t0);
        assert_eq!(cache.len(t0), 2);
        // Touching `BV1a` promotes it to MRU so inserting `BV1c` evicts `BV1b`.
        assert!(cache.touch_if_fresh(&mk_key("bili:BV1a:1"), t0));
        cache.insert(mk_entry("bili:BV1c:3", "https://example.invalid/c.m4s", t0), t0);
        assert_eq!(cache.len(t0), 2);
        assert!(cache.take(&mk_key("bili:BV1b:2"), t0).is_none());
        assert!(cache.take(&mk_key("bili:BV1a:1"), t0).is_some());
        assert_eq!(cache.len(t0), 1);

        // TTL expiration (> 45s) automatically purges remaining slot.
        let t_exp = t0 + Duration::from_secs(46);
        assert_eq!(cache.len(t_exp), 0);
        assert!(cache.take(&mk_key("bili:BV1c:3"), t_exp).is_none());

        // Expiring signed deadline URL is rejected immediately.
        cache.insert(
            mk_entry(
                "bili:BV1dead:4",
                "https://example.invalid/d.m4s?deadline=1000000001",
                t0,
            ),
            t0,
        );
        assert_eq!(cache.len(t0), 0);

        // Engine cancel_portrait_preload(true) clears both video AND native_player audio caches.
        let _audio_lock = crate::native_player::lock_bili_audio_preload_test();
        crate::native_player::clear_preloaded_bili_audio();
        let eng = BiliVideoEngine::new();
        eng.preloader.insert(mk_entry(
            "bili:BV1eng:5",
            "https://example.invalid/e.m4s",
            Instant::now(),
        ));
        crate::native_player::store_test_preloaded_bili_audio(
            "bili:BV1eng:5",
            "https://example.invalid/e_audio.m4s",
        );
        assert_eq!(eng.preload_cache_len(), 1);
        assert_eq!(crate::native_player::preloaded_bili_audio_len(), 1);
        eng.cancel_portrait_preload(false);
        assert_eq!(eng.preload_cache_len(), 1);
        eng.cancel_portrait_preload(true);
        assert_eq!(eng.preload_cache_len(), 0);
        assert_eq!(crate::native_player::preloaded_bili_audio_len(), 0);
    }

    #[test]
    fn dxva_4slot_lease_allocator_never_overwrites_live_frames_and_recycles_cleanly() {
        let leases: [Arc<()>; DXVA_OUT_RING_SLOTS] = std::array::from_fn(|_| Arc::new(()));
        let mut cursor = 0usize;

        // 3 frames simultaneously live: `latest_frame` + `ui_snapshot` (clone) + `pending_frame`.
        let (slot0, latest_lease) =
            acquire_free_dxva_ring_slot(&leases, &mut cursor).expect("slot 0 free");
        assert_eq!(slot0, 0);
        let ui_snapshot_lease = Arc::clone(&latest_lease);

        let (slot1, pending_lease) =
            acquire_free_dxva_ring_slot(&leases, &mut cursor).expect("slot 1 free");
        assert_eq!(slot1, 1);

        let (slot2, glow_lease) =
            acquire_free_dxva_ring_slot(&leases, &mut cursor).expect("slot 2 free");
        assert_eq!(slot2, 2);

        // Next decode while all 3 prior frames are live MUST land on slot 3 (never 0, 1, or 2).
        let (slot3, extra_lease) =
            acquire_free_dxva_ring_slot(&leases, &mut cursor).expect("slot 3 free");
        assert_eq!(slot3, 3);

        // All 4 slots simultaneously leased -> allocator returns `None` (forces unpooled texture)
        // instead of EVER overwriting an in-flight GPU surface.
        assert!(acquire_free_dxva_ring_slot(&leases, &mut cursor).is_none());

        // Dropping `latest_frame`'s ref while `ui_snapshot` STILL holds slot 0 keeps slot 0 protected.
        drop(latest_lease);
        assert!(acquire_free_dxva_ring_slot(&leases, &mut cursor).is_none());

        // Dropping `ui_snapshot` frees slot 0 (strong_count == 1) so it recycles cleanly.
        drop(ui_snapshot_lease);
        let (recycled0, recycled0_lease) =
            acquire_free_dxva_ring_slot(&leases, &mut cursor).expect("slot 0 recycled");
        assert_eq!(recycled0, 0);

        // Dropping all remaining leases recycles slots 1 -> 2 -> 3 cleanly in round-robin order.
        drop(pending_lease);
        drop(glow_lease);
        drop(extra_lease);
        drop(recycled0_lease);

        let mut visited = Vec::new();
        for _ in 0..DXVA_OUT_RING_SLOTS {
            let (s, l) =
                acquire_free_dxva_ring_slot(&leases, &mut cursor).expect("ring slot free");
            visited.push(s);
            drop(l);
        }
        assert_eq!(visited, vec![1, 2, 3, 0]);
    }

    #[test]
    fn active_session_id_and_probing_buffering_transitions() {
        let eng = BiliVideoEngine::new();
        assert_eq!(eng.active_session_id(), 0);
        assert!(!eng.is_actively_probing_or_buffering());

        // Resolving state: non-zero active session ID & actively probing.
        eng.mark_resolving();
        let sid1 = eng.active_session_id();
        assert!(sid1 > 0);
        assert!(eng.is_actively_probing_or_buffering());

        // Buffering state: retains active session ID & actively buffering.
        eng.test_configure_seek_state(
            true,
            BiliVideoStatus::Buffering {
                progress: Some(0.25),
                label: "buffering".to_string(),
            },
            false,
            false,
        );
        assert_eq!(eng.active_session_id(), sid1);
        assert!(eng.is_actively_probing_or_buffering());

        // Playing state: active session ID stays non-zero, probing/buffering becomes false.
        eng.inject_test_frame(64, 36, vec![0u8; 64 * 36 * 4]);
        assert_eq!(eng.active_session_id(), sid1);
        assert!(!eng.is_actively_probing_or_buffering());

        // Unavailable stops active session.
        eng.mark_unavailable("network error".to_string());
        assert_eq!(eng.active_session_id(), 0);
        assert!(!eng.is_actively_probing_or_buffering());

        // Next session gets a strictly newer ID; stop() returns to 0 / false.
        eng.mark_resolving();
        let sid2 = eng.active_session_id();
        assert!(sid2 > sid1);
        assert!(eng.is_actively_probing_or_buffering());

        eng.stop();
        assert_eq!(eng.active_session_id(), 0);
        assert!(!eng.is_actively_probing_or_buffering());

        // Verify HEVC 64-CTU 1080 -> 1152 clean crop and monotonic PTS guard helpers.
        assert_eq!(
            compute_clean_display_crop(2560, 1152, None, 2560, 1080),
            (0, 0, 2560, 1080)
        );
        assert_eq!(sanitize_sample_pts_sec(-500_000, None, false), 0.0);
        assert!((sanitize_sample_pts_sec(9_950_000, Some(1.0), false) - 1.0).abs() < 1e-6);
        assert!((sanitize_sample_pts_sec(8_000_000, Some(1.0), true) - 0.8).abs() < 1e-6);
        assert!((sanitize_sample_pts_sec(8_000_000, None, false) - 0.8).abs() < 1e-6);
    }
}

/// Test-only helper that opens a local MP4/M4S sample through the real hardware DXVA (fallback SW)
/// `MfStreamReader`, decodes up to `max_frames` consecutive frames while keeping 3 live frames
/// simultaneously pinned (`latest` + `ui_snapshot` + `pending`), and returns every decoded frame
/// so callers can verify monotonic PTS, distinct GPU texture pointers, and D2D rendering.
#[cfg(test)]
pub fn test_decode_consecutive_frames_with_3_live_pins(
    path: &Path,
    dxgi_mgr: Option<IMFDXGIDeviceManager>,
    d3d_dev: Option<ID3D11Device>,
    max_frames: usize,
) -> Result<(BiliDecodeBackend, Vec<DecodedVideoFrame>), String> {
    let _com = ComInitGuard::init_mta();
    let mf = MfVideoRuntime::shared()?;
    let source = VideoMediaSource::LocalFile(path.to_path_buf());
    let mut reader = match (dxgi_mgr, d3d_dev) {
        (Some(mgr), Some(dev)) => {
            if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
                unsafe {
                    let _ = mt.SetMultithreadProtected(true);
                }
            }
            let bundle = DxvaDeviceBundle {
                mgr: SendDxgiDeviceManager(mgr),
                d3d_dev: dev,
            };
            MfStreamReader::open_hw(mf, &source, &bundle)
                .or_else(|_| MfStreamReader::open_sw(mf, &source))?
        }
        _ => MfStreamReader::open_sw(mf, &source)?,
    };
    let backend = reader.reported_backend;
    let mut frames: Vec<DecodedVideoFrame> = Vec::with_capacity(max_frames);
    let mut pinned: VecDeque<DecodedVideoFrame> = VecDeque::with_capacity(3);
    let mut seq = 0u64;
    while frames.len() < max_frames {
        match reader.read_frame(true, seq + 1)? {
            Some(f) => {
                seq += 1;
                if let Some(ref tex) = f.dxgi_texture {
                    let cur_ptr = tex.as_raw() as usize;
                    for held in &pinned {
                        if let Some(ref htex) = held.dxgi_texture {
                            if htex.as_raw() as usize == cur_ptr {
                                return Err(format!(
                                    "DXVA texture aliasing on frame {seq}: ptr=0x{cur_ptr:x} still held by frame {}",
                                    held.frame_seq
                                ));
                            }
                        }
                    }
                }
                if pinned.len() == 3 {
                    pinned.pop_front();
                }
                pinned.push_back(f.clone());
                frames.push(f);
            }
            None => break,
        }
    }
    Ok((backend, frames))
}
