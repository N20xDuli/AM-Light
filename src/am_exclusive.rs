//! Windows WASAPI Exclusive (SRC bypass) audio engine integration for AM-Light's
//! Apple Music Native backend, compatible with AntiOblivionis/AMExclusive IPC protocol 2.3.
//!
//! Architecture:
//! - Pure wire layout (`WireIpcMessage`, 1680 bytes), UTF-16 framing, error localization,
//!   and protocol state machine (`ExclusiveStateMachine`) live in platform-neutral Rust so
//!   every invariant can be unit-tested deterministically without OS side effects.
//! - On Windows (outside test sandboxes), a lazily-started runtime runs either:
//!   - Embedded Named Pipe Broker (`Role::Broker`) + background DLL injector targeting
//!     verified same-session `AMPLibraryAgent.exe`, OR
//!   - External Controller (`Role::Controller`) attaching seamlessly if a standalone
//!     `AMExclusive` broker already owns `\\.\pipe\AppleMusicExclusive.v1.<UserSID>`.

use once_cell::sync::Lazy;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

pub const IPC_MAGIC: u32 = 0x5049_4D41; // "AMIP" little-endian
pub const IPC_PROTOCOL_MAJOR: u16 = 2;
pub const IPC_PROTOCOL_MINOR: u16 = 3;
pub const IPC_ENDPOINT_ID_CHARS: usize = 256;
pub const IPC_ENDPOINT_NAME_CHARS: usize = 128;
pub const IPC_FORMAT_CHARS: usize = 160;
pub const IPC_DETAIL_CHARS: usize = 256;

pub const DEFAULT_HARDWARE_BUFFER_MS: u32 = 20;
pub const MIN_HARDWARE_BUFFER_MS: u32 = 1;
pub const MAX_HARDWARE_BUFFER_MS: u32 = 100;

pub const WIRE_ROLE_UNKNOWN: u16 = 0;
pub const WIRE_ROLE_BROKER: u16 = 1;
pub const WIRE_ROLE_UI: u16 = 2;
pub const WIRE_ROLE_AGENT: u16 = 3;
pub const WIRE_ROLE_CONTROLLER: u16 = 4;

pub const WIRE_MSG_INVALID: u16 = 0;
pub const WIRE_MSG_HELLO: u16 = 1;
pub const WIRE_MSG_HELLO_ACK: u16 = 2;
pub const WIRE_MSG_SET_ENABLED: u16 = 3;
pub const WIRE_MSG_GET_STATUS: u16 = 4;
pub const WIRE_MSG_STATUS_CHANGED: u16 = 5;
pub const WIRE_MSG_ATTEMPT_FAILED: u16 = 6;
pub const WIRE_MSG_HEARTBEAT: u16 = 7;
pub const WIRE_MSG_GOODBYE: u16 = 8;
pub const WIRE_MSG_TRANSPORT_INTENT: u16 = 9;
pub const WIRE_MSG_SET_HARDWARE_BUFFER: u16 = 10;
pub const WIRE_MSG_SET_ALLOW_RESAMPLING: u16 = 11;
pub const WIRE_MSG_SET_OUTPUT_OVERRIDE_16: u16 = 12;
pub const WIRE_MSG_SET_OUTPUT_OVERRIDE_24: u16 = 13;
pub const WIRE_MSG_OUTPUT_OVERRIDE_RESULT: u16 = 14;

pub const WIRE_STATE_OFF: u16 = 0;
pub const WIRE_STATE_REQUESTED: u16 = 1;
pub const WIRE_STATE_WAITING_FOR_STREAM: u16 = 2;
pub const WIRE_STATE_PROBING: u16 = 3;
pub const WIRE_STATE_INITIALIZING: u16 = 4;
pub const WIRE_STATE_ALIGN_RETRY: u16 = 5;
pub const WIRE_STATE_ACTIVE: u16 = 6;
pub const WIRE_STATE_DISABLE_PENDING: u16 = 7;
pub const WIRE_STATE_FAILED_OFF: u16 = 8;

pub const WIRE_ERR_NONE: u16 = 0;
pub const WIRE_ERR_PROTOCOL_VERSION_MISMATCH: u16 = 1;
pub const WIRE_ERR_MALFORMED_MESSAGE: u16 = 2;
pub const WIRE_ERR_ACCESS_DENIED: u16 = 3;
pub const WIRE_ERR_PIPE_UNAVAILABLE: u16 = 4;
pub const WIRE_ERR_BROKER_UNAVAILABLE: u16 = 5;
pub const WIRE_ERR_UI_VERSION_UNSUPPORTED: u16 = 6;
pub const WIRE_ERR_HOOK_LOAD_FAILED: u16 = 7;
pub const WIRE_ERR_AGENT_NOT_FOUND: u16 = 8;
pub const WIRE_ERR_AGENT_EXITED: u16 = 9;
pub const WIRE_ERR_AGENT_NOT_OWNER: u16 = 10;
pub const WIRE_ERR_ENDPOINT_UNAVAILABLE: u16 = 11;
pub const WIRE_ERR_DEVICE_CHANGED: u16 = 12;
pub const WIRE_ERR_DEVICE_INVALIDATED: u16 = 13;
pub const WIRE_ERR_FORMAT_UNSUPPORTED: u16 = 14;
pub const WIRE_ERR_EXCLUSIVE_NOT_ALLOWED: u16 = 15;
pub const WIRE_ERR_DEVICE_IN_USE: u16 = 16;
pub const WIRE_ERR_AUDIO_SERVICE_UNAVAILABLE: u16 = 17;
pub const WIRE_ERR_BUFFER_SIZE_NOT_ALIGNED: u16 = 18;
pub const WIRE_ERR_INITIALIZE_FAILED: u16 = 19;
pub const WIRE_ERR_TIMEOUT: u16 = 20;
pub const WIRE_ERR_INTERNAL: u16 = 21;
pub const WIRE_ERR_UNSUPPORTED_LOCAL_INT32: u16 = 22;
pub const WIRE_ERR_BIT_PERFECT_FORMAT_UNAVAILABLE: u16 = 23;
pub const WIRE_ERR_EXCLUSIVE_FORMAT_UNAVAILABLE: u16 = 24;
pub const WIRE_ERR_ENDPOINT_DRAIN_TIMEOUT: u16 = 25;

const MAX_PENDING_TRANSPORT_EVENTS: usize = 64;
const DISABLE_PENDING_SETTLE_TIMEOUT: Duration = Duration::from_millis(1500);
const MAX_CONSECUTIVE_REARMS: u32 = 4;

/// Returns `true` when an Agent `AttemptFailed` category is transient/recoverable and warrants a
/// bounded automatic re-arm (e.g. DAC temporarily busy during handover or endpoint drain timeout).
pub(crate) fn is_recoverable_attempt_error(err: u16) -> bool {
    !matches!(
        err,
        WIRE_ERR_PROTOCOL_VERSION_MISMATCH
            | WIRE_ERR_ACCESS_DENIED
            | WIRE_ERR_UI_VERSION_UNSUPPORTED
            | WIRE_ERR_HOOK_LOAD_FAILED
            | WIRE_ERR_FORMAT_UNSUPPORTED
            | WIRE_ERR_EXCLUSIVE_NOT_ALLOWED
            | WIRE_ERR_UNSUPPORTED_LOCAL_INT32
            | WIRE_ERR_BIT_PERFECT_FORMAT_UNAVAILABLE
            | WIRE_ERR_EXCLUSIVE_FORMAT_UNAVAILABLE
    )
}

/// Returns `true` when switching to a different track should clear a previous error and re-arm.
fn is_track_change_rearmable_error(err: u16) -> bool {
    !matches!(
        err,
        WIRE_ERR_PROTOCOL_VERSION_MISMATCH
            | WIRE_ERR_ACCESS_DENIED
            | WIRE_ERR_UI_VERSION_UNSUPPORTED
            | WIRE_ERR_HOOK_LOAD_FAILED
            | WIRE_ERR_EXCLUSIVE_NOT_ALLOWED
    )
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811C_9DC5;
    for &b in bytes {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Deterministic content-hashed DLL filename so hook updates never fail on an in-use file lock.
pub(crate) fn hashed_hook_dll_filename(bytes: &[u8]) -> String {
    format!("am_exclusive_hook_{:08x}.dll", fnv1a_32(bytes))
}

/// SDDL for the exclusive IPC pipe: grants SYSTEM and current user full access, AppContainer
/// read/write, and sets Medium Mandatory Label (`ME`) so a Medium-IL `AMPLibraryAgent.exe` can
/// connect even when AM-Light runs elevated (High-IL Administrator).
pub(crate) fn pipe_sddl_for_user_sid(sid: &str) -> String {
    format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})(A;;GRGW;;;AC)S:(ML;;NW;;;ME)")
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WireGuid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl WireGuid {
    pub const ZERO: Self = Self {
        data1: 0,
        data2: 0,
        data3: 0,
        data4: [0; 8],
    };

    #[inline]
    pub const fn is_zero(self) -> bool {
        self.data1 == 0
            && self.data2 == 0
            && self.data3 == 0
            && self.data4[0] == 0
            && self.data4[1] == 0
            && self.data4[2] == 0
            && self.data4[3] == 0
            && self.data4[4] == 0
            && self.data4[5] == 0
            && self.data4[6] == 0
            && self.data4[7] == 0
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WireFileTime {
    pub dw_low_date_time: u32,
    pub dw_high_date_time: u32,
}

/// Wire-compatible representation of `ammod::ipc::Message` (protocol 2.3, 1680 bytes).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct WireIpcMessage {
    pub magic: u32,
    pub major: u16,
    pub minor: u16,
    pub msg_type: u16,
    pub role: u16,
    pub bytes: u32,
    pub request_id: WireGuid,
    pub timestamp_utc: WireFileTime,
    pub sender_pid: u32,
    pub ui_pid: u32,
    pub agent_pid: u32,
    pub generation: u64,
    pub state: u16,
    pub error: u16,
    pub hresult: i32,
    pub hardware_buffer_ms: u32,
    pub enabled_intent: u8,
    pub allow_resampling: u8,
    // Protocol 2.3 reuses the six formerly reserved bytes. Older peers send zeroes.
    pub output_override_16: u8,
    pub output_override_24: u8,
    pub active_sample_rate: u32,
    pub endpoint_id: [u16; IPC_ENDPOINT_ID_CHARS],
    pub endpoint_name: [u16; IPC_ENDPOINT_NAME_CHARS],
    pub format: [u16; IPC_FORMAT_CHARS],
    pub detail: [u16; IPC_DETAIL_CHARS],
}

const _: () = assert!(std::mem::size_of::<WireIpcMessage>() == 1680);

impl Default for WireIpcMessage {
    fn default() -> Self {
        Self {
            magic: IPC_MAGIC,
            major: IPC_PROTOCOL_MAJOR,
            minor: IPC_PROTOCOL_MINOR,
            msg_type: WIRE_MSG_INVALID,
            role: WIRE_ROLE_UNKNOWN,
            bytes: std::mem::size_of::<Self>() as u32,
            request_id: WireGuid::ZERO,
            timestamp_utc: WireFileTime::default(),
            sender_pid: 0,
            ui_pid: 0,
            agent_pid: 0,
            generation: 0,
            state: WIRE_STATE_OFF,
            error: WIRE_ERR_NONE,
            hresult: 0,
            hardware_buffer_ms: DEFAULT_HARDWARE_BUFFER_MS,
            enabled_intent: 0,
            allow_resampling: 0,
            output_override_16: 0,
            output_override_24: 0,
            active_sample_rate: 0,
            endpoint_id: [0; IPC_ENDPOINT_ID_CHARS],
            endpoint_name: [0; IPC_ENDPOINT_NAME_CHARS],
            format: [0; IPC_FORMAT_CHARS],
            detail: [0; IPC_DETAIL_CHARS],
        }
    }
}

impl WireIpcMessage {
    pub fn new(msg_type: u16, role: u16, sender_pid: u32, request_id: WireGuid) -> Self {
        Self {
            msg_type,
            role,
            sender_pid,
            request_id,
            ..Self::default()
        }
    }

    pub fn is_valid(&self) -> bool {
        let magic = self.magic;
        let major = self.major;
        let bytes = self.bytes;
        let msg_type = self.msg_type;
        let role = self.role;
        magic == IPC_MAGIC
            && major == IPC_PROTOCOL_MAJOR
            && bytes == std::mem::size_of::<Self>() as u32
            && msg_type != WIRE_MSG_INVALID
            && role != WIRE_ROLE_UNKNOWN
    }

    pub fn set_format(&mut self, text: &str) {
        self.format = encode_utf16_fixed_buf::<IPC_FORMAT_CHARS>(text);
    }

    pub fn set_detail(&mut self, text: &str) {
        self.detail = encode_utf16_fixed_buf::<IPC_DETAIL_CHARS>(text);
    }

    pub fn decode_format(&self) -> String {
        let buf = self.format;
        decode_utf16_fixed_buf(&buf)
    }

    pub fn decode_detail(&self) -> String {
        let buf = self.detail;
        decode_utf16_fixed_buf(&buf)
    }

    pub fn as_bytes(&self) -> &[u8; 1680] {
        // SAFETY: `WireIpcMessage` is `#[repr(C, packed)]`, has no padding bytes, and is
        // exactly 1680 bytes of initialized POD fields.
        unsafe { &*(self as *const Self as *const [u8; 1680]) }
    }

    pub fn from_bytes(raw: &[u8; 1680]) -> Self {
        // SAFETY: Any 1680-byte bit pattern is valid for POD integer fields of `WireIpcMessage`.
        unsafe { std::ptr::read_unaligned(raw.as_ptr() as *const Self) }
    }
}

/// Encodes UTF-8 text into a fixed UTF-16 buffer `[u16; N]`, never splitting a surrogate pair
/// and always ending with a NUL terminator when `N > 0`.
pub fn encode_utf16_fixed_buf<const N: usize>(text: &str) -> [u16; N] {
    let mut buf = [0u16; N];
    if N == 0 {
        return buf;
    }
    let max_units = N - 1;
    let mut len = 0usize;
    let mut tmp = [0u16; 2];
    for ch in text.chars() {
        let units = ch.encode_utf16(&mut tmp);
        if len + units.len() > max_units {
            break;
        }
        for &u in units.iter() {
            buf[len] = u;
            len += 1;
        }
    }
    buf[len] = 0;
    buf
}

/// Decodes a NUL-terminated UTF-16 slice into a `String`.
pub fn decode_utf16_fixed_buf(buf: &[u16]) -> String {
    let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ExclusiveRuntimePhase {
    #[default]
    Off,
    WaitingForAgent,
    Connecting,
    WaitingForStream,
    Probing,
    Initializing,
    AlignRetry,
    Active,
    DisablePending,
    FailedOff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExclusiveTransportEvent {
    PlayPause,
    PlaybackUnavailable,
    PlaybackState { playing: bool, queue_item: u64 },
    SelectionArm,
    SkipArm,
    Skip,
    SeekBegin,
    SeekCommit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExclusiveStatusSnapshot {
    pub desired_enabled: bool,
    pub hardware_buffer_ms: u32,
    pub allow_resampling: bool,
    pub phase: ExclusiveRuntimePhase,
    pub format_text: String,
    pub mode_detail: String,
    pub last_error_code: u16,
    pub last_hresult: i32,
    pub last_error_text: String,
    pub connected_agent_pid: Option<u32>,
    pub external_broker: bool,
}

impl Default for ExclusiveStatusSnapshot {
    fn default() -> Self {
        Self {
            desired_enabled: false,
            hardware_buffer_ms: DEFAULT_HARDWARE_BUFFER_MS,
            allow_resampling: false,
            phase: ExclusiveRuntimePhase::Off,
            format_text: String::new(),
            mode_detail: String::new(),
            last_error_code: WIRE_ERR_NONE,
            last_hresult: 0,
            last_error_text: String::new(),
            connected_agent_pid: None,
            external_broker: false,
        }
    }
}

/// Formats an [`ExclusiveTransportEvent`] into the exact `Message::detail` action text
/// consumed by `HookDll.cpp` and `UiPlaybackState.h`.
pub fn format_transport_intent_detail(ev: ExclusiveTransportEvent) -> String {
    match ev {
        ExclusiveTransportEvent::PlayPause => "play_pause".to_string(),
        ExclusiveTransportEvent::PlaybackUnavailable => "playback_unavailable".to_string(),
        ExclusiveTransportEvent::PlaybackState {
            playing: true,
            queue_item,
        } => format!("playback_playing:{queue_item}"),
        ExclusiveTransportEvent::PlaybackState {
            playing: false,
            queue_item,
        } => format!("playback_paused:{queue_item}"),
        ExclusiveTransportEvent::SelectionArm => "selection_arm".to_string(),
        ExclusiveTransportEvent::SkipArm => "skip_arm".to_string(),
        ExclusiveTransportEvent::Skip => "skip".to_string(),
        ExclusiveTransportEvent::SeekBegin => "seek_begin".to_string(),
        ExclusiveTransportEvent::SeekCommit => "seek_commit".to_string(),
    }
}

/// Returns a concise, user-facing Chinese description for an `ammod::ipc::ErrorCategory`
/// and optional failing `HRESULT`.
pub fn localize_error_category(err: u16, hr: i32) -> String {
    let hr_u = hr as u32;
    let hr_specific = match hr_u {
        0x8889_000A => Some("输出设备已被其他程序独占"),
        0x8889_0008 => Some("输出设备不支持此采样率或音频格式的独占输出"),
        0x8889_000E => Some("系统未允许独占此设备，请在声音设置 → 设备属性 → 其他设备属性 → 高级中启用独占控制"),
        0x8889_0004 => Some("输出设备已断开或配置已更改"),
        0x8889_0010 => Some("Windows 音频服务未运行"),
        0x8889_0019 => Some("输出设备缓冲区时长不受支持"),
        0x8889_000F => Some("无法创建音频输出端点"),
        0x8007_0005 => Some("没有权限使用独占输出"),
        _ => None,
    };
    let base = match err {
        WIRE_ERR_NONE => {
            if let Some(text) = hr_specific {
                return text.to_string();
            }
            if hr < 0 {
                "独占输出失败"
            } else {
                return String::new();
            }
        }
        WIRE_ERR_PROTOCOL_VERSION_MISMATCH => "独占输出协议版本不匹配",
        WIRE_ERR_MALFORMED_MESSAGE => "独占输出通信数据损坏",
        WIRE_ERR_ACCESS_DENIED => "没有权限使用独占输出",
        WIRE_ERR_PIPE_UNAVAILABLE => "无法连接独占输出服务",
        WIRE_ERR_BROKER_UNAVAILABLE => "独占输出服务不可用",
        WIRE_ERR_UI_VERSION_UNSUPPORTED => "当前 Apple Music 版本不支持独占输出",
        WIRE_ERR_HOOK_LOAD_FAILED => "独占输出组件无法加载，可能被安全软件阻止",
        WIRE_ERR_AGENT_NOT_FOUND => "等待 Apple Music 启动",
        WIRE_ERR_AGENT_EXITED => "等待 Apple Music 启动",
        WIRE_ERR_AGENT_NOT_OWNER => "等待 Apple Music 开始播放",
        WIRE_ERR_ENDPOINT_UNAVAILABLE => "音频输出设备不可用",
        WIRE_ERR_DEVICE_CHANGED => "默认输出设备已更改",
        WIRE_ERR_DEVICE_INVALIDATED => "输出设备已断开",
        WIRE_ERR_FORMAT_UNSUPPORTED => "输出设备不支持此采样率或音频格式的独占输出",
        WIRE_ERR_EXCLUSIVE_NOT_ALLOWED => "系统未允许独占此设备，请在声音设置中启用",
        WIRE_ERR_DEVICE_IN_USE => "输出设备已被其他程序独占",
        WIRE_ERR_AUDIO_SERVICE_UNAVAILABLE => "Windows 音频服务未运行",
        WIRE_ERR_BUFFER_SIZE_NOT_ALIGNED => "输出设备缓冲区时长不受支持",
        WIRE_ERR_INITIALIZE_FAILED => hr_specific.unwrap_or("独占输出初始化失败"),
        WIRE_ERR_TIMEOUT => "独占输出响应超时",
        WIRE_ERR_INTERNAL => "独占输出内部错误",
        WIRE_ERR_UNSUPPORTED_LOCAL_INT32 => "不支持此音频格式",
        WIRE_ERR_BIT_PERFECT_FORMAT_UNAVAILABLE => {
            "设备不支持此采样率或位深，可开启“允许兼容转换”"
        }
        WIRE_ERR_EXCLUSIVE_FORMAT_UNAVAILABLE => "输出设备不支持当前采样率或格式的独占输出",
        WIRE_ERR_ENDPOINT_DRAIN_TIMEOUT => "正在重试…",
        _ => hr_specific.unwrap_or("独占输出失败"),
    };

    if hr < 0 && !matches!(err, WIRE_ERR_DEVICE_IN_USE | WIRE_ERR_EXCLUSIVE_NOT_ALLOWED | WIRE_ERR_FORMAT_UNSUPPORTED | WIRE_ERR_EXCLUSIVE_FORMAT_UNAVAILABLE | WIRE_ERR_DEVICE_INVALIDATED | WIRE_ERR_AUDIO_SERVICE_UNAVAILABLE | WIRE_ERR_BUFFER_SIZE_NOT_ALIGNED | WIRE_ERR_ENDPOINT_UNAVAILABLE) {
        format!("{base} [0x{:08X}]", hr_u)
    } else {
        base.to_string()
    }
}

/// Same text for a status update; the codes behind it go to the log when they change.
fn logged_error_text(err: u16, hr: i32) -> String {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let key = (u64::from(err) << 32) | u64::from(hr as u32);
    if LAST.swap(key, Ordering::Relaxed) != key && key != 0 {
        crate::logger::warn(
            "am_exclusive",
            &format!("exclusive output status: error category {err}, HRESULT 0x{:08X}", hr as u32),
        );
    }
    localize_error_category(err, hr)
}

#[inline]
pub fn clamp_hardware_buffer_ms(ms: u32) -> u32 {
    ms.clamp(MIN_HARDWARE_BUFFER_MS, MAX_HARDWARE_BUFFER_MS)
}

pub(crate) fn render_exclusive_ini(
    enabled: bool,
    hardware_buffer_ms: u32,
    allow_resampling: bool,
) -> String {
    let mode = if enabled { "exclusive" } else { "probe" };
    let period_100ns = (clamp_hardware_buffer_ms(hardware_buffer_ms) as u64) * 10_000;
    let resampling = if allow_resampling { 1 } else { 0 };
    format!("[mod]\nmode={mode}\nperiod_100ns={period_100ns}\nallow_resampling={resampling}\n")
}

fn map_wire_runtime_state(state: u16, desired_enabled: bool) -> ExclusiveRuntimePhase {
    match state {
        WIRE_STATE_OFF => {
            if desired_enabled {
                ExclusiveRuntimePhase::WaitingForStream
            } else {
                ExclusiveRuntimePhase::Off
            }
        }
        WIRE_STATE_REQUESTED => ExclusiveRuntimePhase::Connecting,
        WIRE_STATE_WAITING_FOR_STREAM => ExclusiveRuntimePhase::WaitingForStream,
        WIRE_STATE_PROBING => ExclusiveRuntimePhase::Probing,
        WIRE_STATE_INITIALIZING => ExclusiveRuntimePhase::Initializing,
        WIRE_STATE_ALIGN_RETRY => ExclusiveRuntimePhase::AlignRetry,
        WIRE_STATE_ACTIVE => ExclusiveRuntimePhase::Active,
        WIRE_STATE_DISABLE_PENDING => ExclusiveRuntimePhase::DisablePending,
        WIRE_STATE_FAILED_OFF => ExclusiveRuntimePhase::FailedOff,
        _ => {
            if desired_enabled {
                ExclusiveRuntimePhase::WaitingForStream
            } else {
                ExclusiveRuntimePhase::Off
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ConfigDiff {
    changed: bool,
    enabled_changed: bool,
    buffer_changed: bool,
    resampling_changed: bool,
}

/// Pure, platform-neutral state machine for AM-Exclusive broker/controller coordination.
struct ExclusiveStateMachine {
    snapshot: ExclusiveStatusSnapshot,
    broker_status_generation: u64,
    current_intent_token: WireGuid,
    last_external_broker_generation: u64,
    next_transport_epoch: u64,
    pending_arm_epoch: Option<u64>,
    active_seek_epoch: u64,
    disable_pending_since: Option<Instant>,
    rearm_at: Option<Instant>,
    consecutive_rearm_attempts: u32,
    last_observed_queue_item: u64,
    config_dirty_for_agent: bool,
    pending_controller_buffer_push: bool,
    pending_controller_resampling_push: bool,
    pending_controller_enabled_push: bool,
    pending_transport: VecDeque<(ExclusiveTransportEvent, u64)>,
}

impl ExclusiveStateMachine {
    fn new() -> Self {
        Self {
            snapshot: ExclusiveStatusSnapshot::default(),
            broker_status_generation: 0,
            current_intent_token: fallback_non_zero_guid(),
            last_external_broker_generation: 0,
            next_transport_epoch: 0,
            pending_arm_epoch: None,
            active_seek_epoch: 0,
            disable_pending_since: None,
            rearm_at: None,
            consecutive_rearm_attempts: 0,
            last_observed_queue_item: 0,
            config_dirty_for_agent: false,
            pending_controller_buffer_push: false,
            pending_controller_resampling_push: false,
            pending_controller_enabled_push: false,
            pending_transport: VecDeque::new(),
        }
    }

    fn is_exclusive_released(&self) -> bool {
        matches!(
            self.snapshot.phase,
            ExclusiveRuntimePhase::Off
                | ExclusiveRuntimePhase::FailedOff
                | ExclusiveRuntimePhase::WaitingForAgent
        )
    }

    fn snapshot(&self) -> ExclusiveStatusSnapshot {
        self.snapshot.clone()
    }

    fn apply_config(
        &mut self,
        effective_enabled: bool,
        hardware_buffer_ms: u32,
        allow_resampling: bool,
        rotated_token: WireGuid,
        sandbox: bool,
    ) -> ConfigDiff {
        let clamped_ms = clamp_hardware_buffer_ms(hardware_buffer_ms);
        let enabled_changed = self.snapshot.desired_enabled != effective_enabled;
        let buffer_changed = self.snapshot.hardware_buffer_ms != clamped_ms;
        let resampling_changed = self.snapshot.allow_resampling != allow_resampling;
        let changed = enabled_changed || buffer_changed || resampling_changed;

        if !changed {
            return ConfigDiff {
                changed: false,
                enabled_changed: false,
                buffer_changed: false,
                resampling_changed: false,
            };
        }

        self.snapshot.desired_enabled = effective_enabled;
        self.snapshot.hardware_buffer_ms = clamped_ms;
        self.snapshot.allow_resampling = allow_resampling;
        self.rearm_at = None;
        self.consecutive_rearm_attempts = 0;

        if enabled_changed {
            self.current_intent_token = if rotated_token.is_zero() {
                fallback_non_zero_guid()
            } else {
                rotated_token
            };
            self.snapshot.last_error_code = WIRE_ERR_NONE;
            self.snapshot.last_hresult = 0;
            self.snapshot.last_error_text.clear();

            if effective_enabled {
                self.disable_pending_since = None;
                self.snapshot.phase = if sandbox {
                    ExclusiveRuntimePhase::WaitingForAgent
                } else if self.snapshot.external_broker {
                    ExclusiveRuntimePhase::Connecting
                } else if self.snapshot.connected_agent_pid.is_some() {
                    ExclusiveRuntimePhase::WaitingForStream
                } else {
                    ExclusiveRuntimePhase::WaitingForAgent
                };
            } else {
                self.snapshot.format_text.clear();
                self.snapshot.mode_detail.clear();
                self.pending_transport.clear();
                self.pending_arm_epoch = None;
                self.active_seek_epoch = 0;
                let has_live_session = !sandbox
                    && (self.snapshot.connected_agent_pid.is_some()
                        || self.snapshot.external_broker)
                    && !matches!(
                        self.snapshot.phase,
                        ExclusiveRuntimePhase::Off
                            | ExclusiveRuntimePhase::WaitingForAgent
                            | ExclusiveRuntimePhase::FailedOff
                    );
                if has_live_session {
                    self.snapshot.phase = ExclusiveRuntimePhase::DisablePending;
                    self.disable_pending_since = Some(Instant::now());
                } else {
                    self.snapshot.phase = ExclusiveRuntimePhase::Off;
                    self.disable_pending_since = None;
                }
            }
        } else if effective_enabled
            && (buffer_changed || resampling_changed)
            && self.snapshot.last_error_code != WIRE_ERR_NONE
        {
            // Changing buffer or resampling policy (e.g. turning on "允许兼容转换") should
            // immediately clear the previous failure and re-arm the Agent with a fresh token.
            self.current_intent_token = if rotated_token.is_zero() {
                fallback_non_zero_guid()
            } else {
                rotated_token
            };
            self.snapshot.last_error_code = WIRE_ERR_NONE;
            self.snapshot.last_hresult = 0;
            self.snapshot.last_error_text.clear();
            if self.snapshot.connected_agent_pid.is_some() {
                self.snapshot.phase = ExclusiveRuntimePhase::WaitingForStream;
            }
        }

        if !sandbox {
            self.config_dirty_for_agent = true;
            if buffer_changed {
                self.pending_controller_buffer_push = true;
            }
            if resampling_changed {
                self.pending_controller_resampling_push = true;
            }
            if enabled_changed {
                self.pending_controller_enabled_push = true;
            }
        }

        ConfigDiff {
            changed,
            enabled_changed,
            buffer_changed,
            resampling_changed,
        }
    }

    fn on_agent_connected(&mut self, agent_pid: u32, intent_token: WireGuid) {
        self.snapshot.external_broker = false;
        self.snapshot.connected_agent_pid = Some(agent_pid);
        self.current_intent_token = if intent_token.is_zero() {
            fallback_non_zero_guid()
        } else {
            intent_token
        };
        self.broker_status_generation = 0;
        self.snapshot.format_text.clear();
        self.snapshot.mode_detail.clear();
        self.snapshot.last_error_code = WIRE_ERR_NONE;
        self.snapshot.last_hresult = 0;
        self.snapshot.last_error_text.clear();
        self.disable_pending_since = None;
        self.rearm_at = None;
        self.consecutive_rearm_attempts = 0;
        self.snapshot.phase = if self.snapshot.desired_enabled {
            ExclusiveRuntimePhase::WaitingForStream
        } else {
            ExclusiveRuntimePhase::Off
        };
        self.config_dirty_for_agent = true;
    }

    fn on_agent_disconnected(&mut self) {
        let was_connected = self.snapshot.connected_agent_pid.take().is_some();
        self.snapshot.format_text.clear();
        self.snapshot.mode_detail.clear();
        self.disable_pending_since = None;
        self.rearm_at = None;
        self.consecutive_rearm_attempts = 0;
        self.config_dirty_for_agent = false;
        if self.snapshot.desired_enabled {
            self.snapshot.phase = ExclusiveRuntimePhase::WaitingForAgent;
            if was_connected {
                self.snapshot.last_error_code = WIRE_ERR_AGENT_EXITED;
                self.snapshot.last_hresult = 0;
                self.snapshot.last_error_text =
                    logged_error_text(WIRE_ERR_AGENT_EXITED, 0);
            }
        } else {
            self.snapshot.phase = ExclusiveRuntimePhase::Off;
            self.snapshot.last_error_code = WIRE_ERR_NONE;
            self.snapshot.last_hresult = 0;
            self.snapshot.last_error_text.clear();
        }
    }

    fn build_broker_status_message(&mut self, sender_pid: u32) -> WireIpcMessage {
        self.broker_status_generation = self.broker_status_generation.saturating_add(1).max(1);
        self.config_dirty_for_agent = false;
        let mut msg = WireIpcMessage::new(
            WIRE_MSG_STATUS_CHANGED,
            WIRE_ROLE_BROKER,
            sender_pid,
            self.current_intent_token,
        );
        msg.agent_pid = self.snapshot.connected_agent_pid.unwrap_or(0);
        msg.generation = self.broker_status_generation;
        msg.state = if self.snapshot.desired_enabled {
            WIRE_STATE_WAITING_FOR_STREAM
        } else {
            WIRE_STATE_OFF
        };
        msg.hardware_buffer_ms = self.snapshot.hardware_buffer_ms;
        msg.enabled_intent = u8::from(self.snapshot.desired_enabled);
        msg.allow_resampling = u8::from(self.snapshot.allow_resampling);
        msg
    }

    /// Triggers a scheduled re-arm after a recoverable `AttemptFailed` once its backoff expires.
    fn trigger_rearm_if_due(&mut self, now: Instant, rotated_token: WireGuid) -> bool {
        if !self.snapshot.desired_enabled || self.snapshot.connected_agent_pid.is_none() {
            self.rearm_at = None;
            return false;
        }
        let Some(due) = self.rearm_at else {
            return false;
        };
        if now < due {
            return false;
        }
        self.rearm_at = None;
        self.consecutive_rearm_attempts = self.consecutive_rearm_attempts.saturating_add(1);
        self.current_intent_token = if rotated_token.is_zero() {
            fallback_non_zero_guid()
        } else {
            rotated_token
        };
        self.snapshot.phase = ExclusiveRuntimePhase::WaitingForStream;
        self.config_dirty_for_agent = true;
        true
    }

    /// Applies an incoming message from a verified `Role::Agent` in Embedded Broker mode.
    /// Returns `true` if the user-visible [`ExclusiveStatusSnapshot`] changed.
    fn on_agent_message(&mut self, msg: &WireIpcMessage) -> bool {
        self.on_agent_message_at(msg, Instant::now())
    }

    fn on_agent_message_at(&mut self, msg: &WireIpcMessage, now: Instant) -> bool {
        if !msg.is_valid() {
            return false;
        }
        let role = msg.role;
        let msg_type = msg.msg_type;
        if role != WIRE_ROLE_AGENT {
            return false;
        }
        if !matches!(msg_type, WIRE_MSG_STATUS_CHANGED | WIRE_MSG_ATTEMPT_FAILED) {
            return false;
        }

        let req_id = msg.request_id;
        if req_id != self.current_intent_token {
            return false;
        }

        let prev = self.snapshot.clone();
        let wire_state = msg.state;
        let wire_err = msg.error;
        let wire_hr = msg.hresult;
        let fmt_text = msg.decode_format().trim().to_string();
        let detail_text = msg.decode_detail().trim().to_string();

        match msg_type {
            WIRE_MSG_STATUS_CHANGED => {
                let next_phase =
                    map_wire_runtime_state(wire_state, self.snapshot.desired_enabled);
                self.snapshot.phase = next_phase;
                match next_phase {
                    ExclusiveRuntimePhase::Active => {
                        self.disable_pending_since = None;
                        self.rearm_at = None;
                        self.consecutive_rearm_attempts = 0;
                        self.snapshot.format_text = fmt_text;
                        self.snapshot.mode_detail = detail_text;
                        self.snapshot.last_error_code = WIRE_ERR_NONE;
                        self.snapshot.last_hresult = 0;
                        self.snapshot.last_error_text.clear();
                    }
                    ExclusiveRuntimePhase::Off => {
                        self.disable_pending_since = None;
                        self.rearm_at = None;
                        self.snapshot.format_text.clear();
                        self.snapshot.mode_detail.clear();
                        if wire_err == WIRE_ERR_NONE && wire_hr >= 0 {
                            self.snapshot.last_error_code = WIRE_ERR_NONE;
                            self.snapshot.last_hresult = 0;
                            self.snapshot.last_error_text.clear();
                        } else {
                            self.snapshot.last_error_code = wire_err;
                            self.snapshot.last_hresult = wire_hr;
                            self.snapshot.last_error_text =
                                logged_error_text(wire_err, wire_hr);
                        }
                    }
                    _ => {
                        self.snapshot.format_text = fmt_text;
                        self.snapshot.mode_detail = detail_text;
                        if wire_err != WIRE_ERR_NONE || wire_hr < 0 {
                            self.snapshot.last_error_code = wire_err;
                            self.snapshot.last_hresult = wire_hr;
                            self.snapshot.last_error_text =
                                logged_error_text(wire_err, wire_hr);
                        }
                    }
                }
            }
            WIRE_MSG_ATTEMPT_FAILED => {
                if !self.snapshot.desired_enabled {
                    return false;
                }
                self.snapshot.phase = if wire_state == WIRE_STATE_FAILED_OFF {
                    ExclusiveRuntimePhase::FailedOff
                } else {
                    ExclusiveRuntimePhase::WaitingForStream
                };
                self.snapshot.format_text.clear();
                self.snapshot.mode_detail.clear();
                self.snapshot.last_error_code = wire_err;
                self.snapshot.last_hresult = wire_hr;
                self.snapshot.last_error_text = logged_error_text(wire_err, wire_hr);
                // The Agent hook disarms its local intent on `AttemptFailed`; schedule a bounded
                // re-arm with a fresh intent token for transient errors so playback recovers
                // automatically instead of staying permanently disarmed.
                if is_recoverable_attempt_error(wire_err)
                    && self.consecutive_rearm_attempts < MAX_CONSECUTIVE_REARMS
                {
                    let backoff_ms = 800u64 << self.consecutive_rearm_attempts.min(3);
                    self.rearm_at = Some(now + Duration::from_millis(backoff_ms));
                } else {
                    self.rearm_at = None;
                }
            }
            _ => {}
        }

        self.snapshot != prev
    }

    fn on_external_broker_connected(&mut self) -> bool {
        let prev = self.snapshot.clone();
        self.snapshot.external_broker = true;
        self.last_external_broker_generation = 0;
        self.pending_controller_buffer_push = true;
        self.pending_controller_resampling_push = true;
        self.pending_controller_enabled_push = true;
        self.disable_pending_since = None;
        self.snapshot.last_error_code = WIRE_ERR_NONE;
        self.snapshot.last_hresult = 0;
        self.snapshot.last_error_text.clear();
        self.snapshot.phase = if self.snapshot.desired_enabled {
            ExclusiveRuntimePhase::Connecting
        } else {
            ExclusiveRuntimePhase::Off
        };
        self.snapshot != prev
    }

    fn on_external_broker_disconnected(&mut self) -> bool {
        let prev = self.snapshot.clone();
        self.snapshot.external_broker = false;
        self.snapshot.connected_agent_pid = None;
        self.snapshot.format_text.clear();
        self.snapshot.mode_detail.clear();
        self.disable_pending_since = None;
        self.snapshot.phase = if self.snapshot.desired_enabled {
            ExclusiveRuntimePhase::WaitingForAgent
        } else {
            ExclusiveRuntimePhase::Off
        };
        self.snapshot != prev
    }

    /// Mirrors an incoming `StatusChanged` / `AttemptFailed` from an external standalone
    /// `AMExclusive` Broker (`Role::Broker`). Filters stale generations strictly.
    fn on_external_broker_message(&mut self, msg: &WireIpcMessage) -> bool {
        if !msg.is_valid() {
            return false;
        }
        let role = msg.role;
        let msg_type = msg.msg_type;
        if role != WIRE_ROLE_BROKER {
            return false;
        }
        if !matches!(msg_type, WIRE_MSG_STATUS_CHANGED | WIRE_MSG_ATTEMPT_FAILED) {
            return false;
        }

        let gen = msg.generation;
        if gen < self.last_external_broker_generation {
            return false;
        }
        self.last_external_broker_generation = gen;

        let prev = self.snapshot.clone();
        self.snapshot.external_broker = true;
        let agent_pid = msg.agent_pid;
        self.snapshot.connected_agent_pid = (agent_pid != 0).then_some(agent_pid);

        let wire_state = msg.state;
        let wire_err = msg.error;
        let wire_hr = msg.hresult;
        let fmt_text = msg.decode_format().trim().to_string();
        let detail_text = msg.decode_detail().trim().to_string();

        if msg_type == WIRE_MSG_ATTEMPT_FAILED {
            if self.snapshot.desired_enabled {
                self.snapshot.phase = if wire_state == WIRE_STATE_FAILED_OFF {
                    ExclusiveRuntimePhase::FailedOff
                } else {
                    ExclusiveRuntimePhase::WaitingForStream
                };
                self.snapshot.format_text.clear();
                self.snapshot.mode_detail.clear();
                self.snapshot.last_error_code = wire_err;
                self.snapshot.last_hresult = wire_hr;
                self.snapshot.last_error_text = logged_error_text(wire_err, wire_hr);
            }
        } else {
            let next_phase = map_wire_runtime_state(wire_state, self.snapshot.desired_enabled);
            self.snapshot.phase = next_phase;
            if next_phase == ExclusiveRuntimePhase::Active {
                self.disable_pending_since = None;
                self.snapshot.format_text = fmt_text;
                self.snapshot.mode_detail = detail_text;
                self.snapshot.last_error_code = WIRE_ERR_NONE;
                self.snapshot.last_hresult = 0;
                self.snapshot.last_error_text.clear();
            } else if next_phase == ExclusiveRuntimePhase::Off {
                self.disable_pending_since = None;
                self.snapshot.format_text.clear();
                self.snapshot.mode_detail.clear();
                if wire_err == WIRE_ERR_NONE && wire_hr >= 0 {
                    self.snapshot.last_error_code = WIRE_ERR_NONE;
                    self.snapshot.last_hresult = 0;
                    self.snapshot.last_error_text.clear();
                } else {
                    self.snapshot.last_error_code = wire_err;
                    self.snapshot.last_hresult = wire_hr;
                    self.snapshot.last_error_text = logged_error_text(wire_err, wire_hr);
                }
            } else {
                self.snapshot.format_text = fmt_text;
                self.snapshot.mode_detail = detail_text;
                if wire_err != WIRE_ERR_NONE || wire_hr < 0 {
                    self.snapshot.last_error_code = wire_err;
                    self.snapshot.last_hresult = wire_hr;
                    self.snapshot.last_error_text = logged_error_text(wire_err, wire_hr);
                }
            }
        }

        self.snapshot != prev
    }

    fn on_runtime_error(&mut self, err_code: u16, hr: i32, phase: ExclusiveRuntimePhase) -> bool {
        let prev = self.snapshot.clone();
        self.snapshot.phase = phase;
        self.snapshot.last_error_code = err_code;
        self.snapshot.last_hresult = hr;
        self.snapshot.last_error_text = logged_error_text(err_code, hr);
        if phase != ExclusiveRuntimePhase::Active {
            self.snapshot.format_text.clear();
            self.snapshot.mode_detail.clear();
        }
        self.snapshot != prev
    }

    fn settle_disable_pending_if_expired(&mut self, now: Instant) -> bool {
        if self.snapshot.phase == ExclusiveRuntimePhase::DisablePending
            && !self.snapshot.desired_enabled
            && self
                .disable_pending_since
                .is_some_and(|t0| now.saturating_duration_since(t0) >= DISABLE_PENDING_SETTLE_TIMEOUT)
        {
            self.disable_pending_since = None;
            self.snapshot.phase = ExclusiveRuntimePhase::Off;
            self.snapshot.format_text.clear();
            self.snapshot.mode_detail.clear();
            return true;
        }
        false
    }

    fn bump_transport_epoch(&mut self) -> u64 {
        self.next_transport_epoch = self.next_transport_epoch.saturating_add(1).max(1);
        self.next_transport_epoch
    }

    /// Allocates the protocol `generation` / `revision` paired to `AudioCoreRuntime.cpp`:
    /// - `SelectionArm` / `SkipArm` pair their epoch with the following `Skip`.
    /// - `SeekBegin` pairs its epoch with the matching `SeekCommit`.
    /// - `PlayPause` / `PlaybackUnavailable` / `PlaybackState` advance strictly monotonically.
    fn allocate_transport_generation(&mut self, ev: ExclusiveTransportEvent) -> u64 {
        match ev {
            ExclusiveTransportEvent::SelectionArm | ExclusiveTransportEvent::SkipArm => {
                let ep = self.bump_transport_epoch();
                self.pending_arm_epoch = Some(ep);
                ep
            }
            ExclusiveTransportEvent::Skip => self
                .pending_arm_epoch
                .take()
                .unwrap_or_else(|| self.bump_transport_epoch()),
            ExclusiveTransportEvent::SeekBegin => {
                self.pending_arm_epoch = None;
                let ep = self.bump_transport_epoch();
                self.active_seek_epoch = ep;
                ep
            }
            ExclusiveTransportEvent::SeekCommit => {
                if self.active_seek_epoch != 0 {
                    std::mem::take(&mut self.active_seek_epoch)
                } else {
                    self.bump_transport_epoch()
                }
            }
            ExclusiveTransportEvent::PlayPause
            | ExclusiveTransportEvent::PlaybackUnavailable
            | ExclusiveTransportEvent::PlaybackState { .. } => self.bump_transport_epoch(),
        }
    }

    fn enqueue_transport(&mut self, ev: ExclusiveTransportEvent, rotated_token: WireGuid) -> u64 {
        let is_new_track_start = match ev {
            ExclusiveTransportEvent::SelectionArm | ExclusiveTransportEvent::Skip => true,
            ExclusiveTransportEvent::PlaybackState {
                playing: true,
                queue_item,
            } => {
                let changed = queue_item != 0 && queue_item != self.last_observed_queue_item;
                if queue_item != 0 {
                    self.last_observed_queue_item = queue_item;
                }
                changed
            }
            _ => false,
        };
        if is_new_track_start
            && self.snapshot.desired_enabled
            && self.snapshot.connected_agent_pid.is_some()
            && self.snapshot.last_error_code != WIRE_ERR_NONE
            && is_track_change_rearmable_error(self.snapshot.last_error_code)
            && matches!(
                self.snapshot.phase,
                ExclusiveRuntimePhase::FailedOff | ExclusiveRuntimePhase::WaitingForStream
            )
        {
            self.rearm_at = None;
            self.consecutive_rearm_attempts = 0;
            self.current_intent_token = if rotated_token.is_zero() {
                fallback_non_zero_guid()
            } else {
                rotated_token
            };
            self.snapshot.last_error_code = WIRE_ERR_NONE;
            self.snapshot.last_hresult = 0;
            self.snapshot.last_error_text.clear();
            self.snapshot.phase = ExclusiveRuntimePhase::WaitingForStream;
            self.config_dirty_for_agent = true;
        }
        let gen = self.allocate_transport_generation(ev);
        if self.pending_transport.len() >= MAX_PENDING_TRANSPORT_EVENTS {
            // Drop oldest non-SeekCommit entry if saturated.
            if let Some(pos) = self
                .pending_transport
                .iter()
                .position(|(e, _)| !matches!(e, ExclusiveTransportEvent::SeekCommit))
            {
                self.pending_transport.remove(pos);
            } else {
                self.pending_transport.pop_front();
            }
        }
        self.pending_transport.push_back((ev, gen));
        gen
    }
}

/// Validates that a Win32 process image path belongs to an installed Microsoft Store / MSIX
/// Apple Music `AMPLibraryAgent.exe` package.
pub(crate) fn is_verified_apple_music_agent_path(
    image_path: &str,
    installed_package_roots: &[String],
    program_files_roots: &[String],
) -> bool {
    let norm = normalize_win_path(image_path);
    if norm.is_empty() || norm.contains("..") {
        return false;
    }
    let Some((dir_part, file_part)) = norm.rsplit_once('\\') else {
        return false;
    };
    if !file_part.eq_ignore_ascii_case("amplibraryagent.exe") {
        return false;
    }

    if !installed_package_roots.is_empty() {
        return installed_package_roots.iter().any(|root| {
            let root_norm = normalize_win_path(root);
            if root_norm.is_empty() {
                return false;
            }
            dir_part.eq_ignore_ascii_case(&root_norm)
                || (dir_part.len() > root_norm.len()
                    && dir_part
                        .as_bytes()
                        .get(..root_norm.len())
                        .is_some_and(|p| p.eq_ignore_ascii_case(root_norm.as_bytes()))
                    && dir_part.as_bytes().get(root_norm.len()) == Some(&b'\\'))
        });
    }

    // Fallback when `GetPackagesByPackageFamily` returned no roots: require real
    // `<ProgramFiles>\WindowsApps\AppleInc.AppleMusicWin_<non-empty>` prefix.
    program_files_roots.iter().any(|pf| {
        let pf_norm = normalize_win_path(pf);
        if pf_norm.is_empty() {
            return false;
        }
        let prefix = format!("{pf_norm}\\windowsapps\\appleinc.applemusicwin_");
        dir_part.len() > prefix.len()
            && dir_part
                .as_bytes()
                .get(..prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix.as_bytes()))
    })
}

fn normalize_win_path(path: &str) -> String {
    let mut s = path.trim().replace('/', "\\");
    if let Some(stripped) = s.strip_prefix("\\\\?\\") {
        s = stripped.to_string();
    }
    while s.ends_with('\\') {
        s.pop();
    }
    s
}

static FALLBACK_GUID_SEQ: AtomicU64 = AtomicU64::new(1);

fn fallback_non_zero_guid() -> WireGuid {
    let seq = FALLBACK_GUID_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5EED_CAFE);
    let mix = nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    WireGuid {
        data1: pid.max(1),
        data2: ((seq & 0xFFFF) as u16) ^ 0xA11E,
        data3: (0x4000 | ((seq >> 16) & 0x0FFF) as u16),
        data4: [
            (0x80 | ((mix & 0x3F) as u8)),
            ((mix >> 8) & 0xFF) as u8,
            ((mix >> 16) & 0xFF) as u8,
            ((mix >> 24) & 0xFF) as u8,
            ((mix >> 32) & 0xFF) as u8,
            ((mix >> 40) & 0xFF) as u8,
            ((mix >> 48) & 0xFF) as u8,
            (((mix >> 56) & 0xFF) as u8) | 1,
        ],
    }
}

static ENGINE_STATE: Lazy<Mutex<ExclusiveStateMachine>> =
    Lazy::new(|| Mutex::new(ExclusiveStateMachine::new()));
static RELEASE_COND: Lazy<(Mutex<bool>, Condvar)> = Lazy::new(|| (Mutex::new(true), Condvar::new()));
static STATE_REV: AtomicU64 = AtomicU64::new(1);
static WAKE_HWND: AtomicUsize = AtomicUsize::new(0);
static EFFECTIVE_ENABLED: AtomicBool = AtomicBool::new(false);
static WORKER_STARTED: AtomicBool = AtomicBool::new(false);

fn update_release_signal_from_state(released: bool) {
    let (lock, cvar) = &*RELEASE_COND;
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    if *g != released {
        *g = released;
        if released {
            cvar.notify_all();
        }
    }
}

/// Blocks until Apple Music Official exclusive mode has released the DAC (or `timeout` elapses).
/// Instantaneous no-op when AM-Exclusive has never started or is already Off/FailedOff.
pub fn wait_until_released(timeout: Duration) -> bool {
    if !WORKER_STARTED.load(Ordering::Acquire) || crate::paths::is_test_sandbox() {
        return true;
    }
    let (lock, cvar) = &*RELEASE_COND;
    let deadline = Instant::now() + timeout;
    let mut released = lock.lock().unwrap_or_else(|e| e.into_inner());
    while !*released {
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let rem = deadline.saturating_duration_since(now);
        let (next, res) = cvar
            .wait_timeout(released, rem)
            .unwrap_or_else(|e| e.into_inner());
        released = next;
        if res.timed_out() && !*released {
            return false;
        }
    }
    true
}

/// Wakes the hook-injection watcher immediately when `am_agent` starts or connects to
/// `AMPLibraryAgent.exe`, avoiding a 1.5–10 s poll backoff delay on fresh launch.
pub fn notify_agent_launched() {
    if !EFFECTIVE_ENABLED.load(Ordering::Acquire) || !WORKER_STARTED.load(Ordering::Acquire) {
        return;
    }
    if crate::paths::is_test_sandbox() {
        return;
    }
    win_runtime::signal_watcher_only();
}

#[inline]
fn bump_state_rev() {
    STATE_REV.fetch_add(1, Ordering::Release);
}

/// Lock-free monotonic revision bumped whenever [`ExclusiveStatusSnapshot`] changes.
/// Allows the UI frame loop to skip mutex acquisition and `String` clones completely
/// on frames where status is unchanged.
#[inline]
pub fn state_rev() -> u64 {
    STATE_REV.load(Ordering::Acquire)
}

fn lock_state() -> std::sync::MutexGuard<'static, ExclusiveStateMachine> {
    ENGINE_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn wake_ui() {
    let hwnd = WAKE_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        win_runtime::post_wake_message(hwnd);
    }
}

/// Registers the native Win32 HWND notified via `WM_APP_AUDIO_WAKE` whenever
/// [`ExclusiveStatusSnapshot`] changes.
pub fn register_wake_hwnd(hwnd: usize) {
    WAKE_HWND.store(hwnd, Ordering::Release);
}

/// Fast, short-lock read of the current WASAPI Exclusive runtime status for the UI render loop.
pub fn status_snapshot() -> ExclusiveStatusSnapshot {
    lock_state().snapshot()
}

/// Synchronizes user preference and active backend into the WASAPI Exclusive engine.
///
/// - Effective enabled = `enabled && backend_is_am_native`.
/// - Clamps `hardware_buffer_ms` to `1..=100` (default `20`).
/// - Idempotent when called repeatedly with unchanged arguments.
/// - Never spawns worker threads or touches named pipes / `AMPLibraryAgent.exe` until
///   `effective_enabled` becomes `true` at least once outside test sandboxes.
pub fn sync_config(
    enabled: bool,
    backend_is_am_native: bool,
    hardware_buffer_ms: u32,
    allow_resampling: bool,
) {
    let effective_enabled = enabled && backend_is_am_native;
    let clamped_ms = clamp_hardware_buffer_ms(hardware_buffer_ms);
    let sandbox = crate::paths::is_test_sandbox();

    EFFECTIVE_ENABLED.store(effective_enabled, Ordering::Release);

    let rotated_token = win_runtime::new_non_zero_guid();
    let (diff, released) = {
        let mut st = lock_state();
        let diff = st.apply_config(
            effective_enabled,
            clamped_ms,
            allow_resampling,
            rotated_token,
            sandbox,
        );
        (diff, st.is_exclusive_released())
    };
    update_release_signal_from_state(released);

    if diff.changed {
        bump_state_rev();
    }

    if sandbox {
        if diff.changed {
            wake_ui();
        }
        return;
    }

    if effective_enabled {
        win_runtime::ensure_runtime_started();
    }

    if diff.changed {
        if WORKER_STARTED.load(Ordering::Acquire) {
            win_runtime::signal_runtime_wake();
        }
        wake_ui();
    }
}

/// Emits a non-blocking transport intent to the active `AMPLibraryAgent.exe` hook (or
/// external `AMExclusive` broker). O(1) atomic no-op when disabled or never started.
pub fn notify_transport(ev: ExclusiveTransportEvent) {
    if !EFFECTIVE_ENABLED.load(Ordering::Acquire) || !WORKER_STARTED.load(Ordering::Acquire) {
        return;
    }
    if crate::paths::is_test_sandbox() {
        return;
    }
    let rotated = win_runtime::new_non_zero_guid();
    let (rearmed, released) = {
        let mut st = lock_state();
        let prev_phase = st.snapshot.phase;
        let prev_err = st.snapshot.last_error_code;
        st.enqueue_transport(ev, rotated);
        let rearmed = st.snapshot.phase != prev_phase || st.snapshot.last_error_code != prev_err;
        (rearmed, st.is_exclusive_released())
    };
    update_release_signal_from_state(released);
    if rearmed {
        bump_state_rev();
        wake_ui();
    }
    win_runtime::signal_runtime_wake();
}

/// Gracefully releases WASAPI Exclusive mode on AM-Light shutdown, waiting briefly (up to 350ms)
/// for `enabledIntent = 0` + `Goodbye` delivery before disconnecting. Idempotent.
pub fn shutdown() {
    EFFECTIVE_ENABLED.store(false, Ordering::Release);
    if !WORKER_STARTED.load(Ordering::Acquire) || crate::paths::is_test_sandbox() {
        let changed = {
            let mut st = lock_state();
            let token = fallback_non_zero_guid();
            let buf = st.snapshot.hardware_buffer_ms;
            let res = st.snapshot.allow_resampling;
            st.apply_config(false, buf, res, token, true).changed
        };
        if changed {
            bump_state_rev();
        }
        return;
    }
    win_runtime::shutdown_runtime();
}

#[cfg(target_os = "windows")]
mod win_runtime {
    use super::*;
    use std::ffi::c_void;
    use std::fs;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use std::thread;

    const AM_EXCLUSIVE_HOOK_DLL_BYTES: &[u8] = include_bytes!("../c_proxy/am_exclusive_hook.dll");
    const APPLE_MUSIC_PACKAGE_FAMILY: &str = "AppleInc.AppleMusicWin_nzyj5cx40ttqa";

    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const PIPE_TYPE_MESSAGE: u32 = 0x0000_0004;
    const PIPE_READMODE_MESSAGE: u32 = 0x0000_0002;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;

    const ERROR_SUCCESS: u32 = 0;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_BAD_LENGTH: u32 = 24;
    const ERROR_BROKEN_PIPE: u32 = 109;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_PIPE_BUSY: u32 = 231;
    const ERROR_NO_DATA: u32 = 232;
    const ERROR_MORE_DATA: u32 = 234;
    const ERROR_PARTIAL_COPY: u32 = 299;
    const ERROR_PIPE_CONNECTED: u32 = 535;
    const ERROR_IO_PENDING: u32 = 997;

    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 258;
    const INFINITE_MS: u32 = 0xFFFF_FFFF;
    const MAX_ACL_RETRIES: u32 = 3;
    const SDDL_REVISION_1: u32 = 1;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER_INFO_CLASS: u32 = 1;

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const TH32CS_SNAPMODULE: u32 = 0x0000_0008;
    const TH32CS_SNAPMODULE32: u32 = 0x0000_0010;

    const PROCESS_CREATE_THREAD: u32 = 0x0002;
    const PROCESS_VM_OPERATION: u32 = 0x0008;
    const PROCESS_VM_READ: u32 = 0x0010;
    const PROCESS_VM_WRITE: u32 = 0x0020;
    const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    const MEM_COMMIT: u32 = 0x0000_1000;
    const MEM_RESERVE: u32 = 0x0000_2000;
    const MEM_RELEASE: u32 = 0x0000_8000;
    const PAGE_READWRITE: u32 = 0x04;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[repr(C)]
    struct SecurityAttributes {
        n_length: u32,
        lp_security_descriptor: *mut c_void,
        b_inherit_handle: i32,
    }

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: Handle,
    }

    impl Overlapped {
        fn with_event(h_event: Handle) -> Self {
            Self {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event,
            }
        }
    }

    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut c_void,
        attributes: u32,
    }

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[repr(C)]
    struct ModuleEntry32W {
        dw_size: u32,
        th32_module_id: u32,
        th32_process_id: u32,
        glblcnt_usage: u32,
        proccnt_usage: u32,
        mod_base_addr: *mut u8,
        mod_base_size: u32,
        h_module: *mut c_void,
        sz_module: [u16; 256],
        sz_exe_path: [u16; 260],
    }

    type GetPackagesByPackageFamilyFn = unsafe extern "system" fn(
        package_family_name: *const u16,
        count: *mut u32,
        package_full_names: *mut *mut u16,
        buffer_length: *mut u32,
        buffer: *mut u16,
    ) -> i32;

    type GetPackagePathByFullNameFn = unsafe extern "system" fn(
        package_full_name: *const u16,
        path_length: *mut u32,
        path: *mut u16,
    ) -> i32;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn GetCurrentProcessId() -> u32;
        fn GetLastError() -> u32;
        fn CloseHandle(h_object: Handle) -> i32;
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
        fn GetSystemTimeAsFileTime(lp_system_time_as_file_time: *mut WireFileTime);
        fn CreateEventW(
            lp_event_attributes: *const SecurityAttributes,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> Handle;
        fn SetEvent(h_event: Handle) -> i32;
        fn ResetEvent(h_event: Handle) -> i32;
        fn WaitForSingleObject(h_handle: Handle, dw_milliseconds: u32) -> u32;
        fn WaitForMultipleObjects(
            n_count: u32,
            lp_handles: *const Handle,
            b_wait_all: i32,
            dw_milliseconds: u32,
        ) -> u32;
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *const SecurityAttributes,
        ) -> Handle;
        fn ConnectNamedPipe(h_named_pipe: Handle, lp_overlapped: *mut Overlapped) -> i32;
        fn DisconnectNamedPipe(h_named_pipe: Handle) -> i32;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> i32;
        fn SetNamedPipeHandleState(
            h_named_pipe: Handle,
            lp_mode: *const u32,
            lp_max_collection_count: *const u32,
            lp_collect_data_timeout: *const u32,
        ) -> i32;
        fn GetNamedPipeClientProcessId(pipe: Handle, client_process_id: *mut u32) -> i32;
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *const SecurityAttributes,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: Handle,
        ) -> Handle;
        fn ReadFile(
            h_file: Handle,
            lp_buffer: *mut c_void,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut Overlapped,
        ) -> i32;
        fn WriteFile(
            h_file: Handle,
            lp_buffer: *const c_void,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut Overlapped,
        ) -> i32;
        fn GetOverlappedResult(
            h_file: Handle,
            lp_overlapped: *mut Overlapped,
            lp_number_of_bytes_transferred: *mut u32,
            b_wait: i32,
        ) -> i32;
        fn CancelIoEx(h_file: Handle, lp_overlapped: *mut Overlapped) -> i32;
        fn FlushFileBuffers(h_file: Handle) -> i32;
        fn ProcessIdToSessionId(dw_process_id: u32, p_session_id: *mut u32) -> i32;
        fn OpenProcess(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            dw_process_id: u32,
        ) -> Handle;
        fn QueryFullProcessImageNameW(
            h_process: Handle,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> i32;
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> Handle;
        fn Process32FirstW(h_snapshot: Handle, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: Handle, lppe: *mut ProcessEntry32W) -> i32;
        fn Module32FirstW(h_snapshot: Handle, lpme: *mut ModuleEntry32W) -> i32;
        fn Module32NextW(h_snapshot: Handle, lpme: *mut ModuleEntry32W) -> i32;
        fn VirtualAllocEx(
            h_process: Handle,
            lp_address: *mut c_void,
            dw_size: usize,
            fl_allocation_type: u32,
            fl_protect: u32,
        ) -> *mut c_void;
        fn VirtualFreeEx(
            h_process: Handle,
            lp_address: *mut c_void,
            dw_size: usize,
            dw_free_type: u32,
        ) -> i32;
        fn WriteProcessMemory(
            h_process: Handle,
            lp_base_address: *mut c_void,
            lp_buffer: *const c_void,
            n_size: usize,
            lp_number_of_bytes_written: *mut usize,
        ) -> i32;
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *const c_void;
        fn CreateRemoteThread(
            h_process: Handle,
            lp_thread_attributes: *const SecurityAttributes,
            dw_stack_size: usize,
            lp_start_address: Option<unsafe extern "system" fn(*mut c_void) -> u32>,
            lp_parameter: *mut c_void,
            dw_creation_flags: u32,
            lp_thread_id: *mut u32,
        ) -> Handle;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(
            process_handle: Handle,
            desired_access: u32,
            token_handle: *mut Handle,
        ) -> i32;
        fn GetTokenInformation(
            token_handle: Handle,
            token_information_class: u32,
            token_information: *mut c_void,
            token_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut u32,
        ) -> i32;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoCreateGuid(pguid: *mut WireGuid) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn PostMessageW(h_wnd: Handle, msg: u32, w_param: usize, l_param: isize) -> i32;
    }

    struct OwnedHandle(Handle);

    impl OwnedHandle {
        fn new(h: Handle) -> Option<Self> {
            if h.is_null() || h == INVALID_HANDLE_VALUE {
                None
            } else {
                Some(Self(h))
            }
        }

        fn raw(&self) -> Handle {
            self.0
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    pub(super) struct PipeSecurity {
        sd: *mut c_void,
        attrs: SecurityAttributes,
    }

    impl PipeSecurity {
        pub(super) fn for_current_user_sid(sid: &str) -> Option<Self> {
            let sddl = pipe_sddl_for_user_sid(sid);
            let sddl_w = to_wide_nul(&sddl);
            let mut sd: *mut c_void = null_mut();
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl_w.as_ptr(),
                    SDDL_REVISION_1,
                    &mut sd,
                    null_mut(),
                )
            };
            if ok == 0 || sd.is_null() {
                return None;
            }
            let attrs = SecurityAttributes {
                n_length: std::mem::size_of::<SecurityAttributes>() as u32,
                lp_security_descriptor: sd,
                b_inherit_handle: 0,
            };
            Some(Self { sd, attrs })
        }

        fn as_ptr(&self) -> *const SecurityAttributes {
            &self.attrs
        }
    }

    impl Drop for PipeSecurity {
        fn drop(&mut self) {
            if !self.sd.is_null() {
                unsafe {
                    let _ = LocalFree(self.sd);
                }
            }
        }
    }

    struct RemoteAllocGuard {
        h_proc: Handle,
        addr: *mut c_void,
        should_free: bool,
    }

    impl Drop for RemoteAllocGuard {
        fn drop(&mut self) {
            if self.should_free && !self.addr.is_null() {
                unsafe {
                    let _ = VirtualFreeEx(self.h_proc, self.addr, 0, MEM_RELEASE);
                }
            }
        }
    }

    static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
    static WAKE_EVENT_HANDLE: AtomicUsize = AtomicUsize::new(0);
    static STOP_EVENT_HANDLE: AtomicUsize = AtomicUsize::new(0);
    static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    static VIZ_LEASE: Lazy<Mutex<Option<crate::audio_viz::SyntheticModeLease>>> =
        Lazy::new(|| Mutex::new(None));
    static ACL_APPLIED: AtomicBool = AtomicBool::new(false);
    static ACL_FAIL_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static LAST_WRITTEN_INI: Lazy<Mutex<Option<(bool, u32, bool)>>> = Lazy::new(|| Mutex::new(None));
    static CACHED_AM_PKG_ROOTS: Lazy<Mutex<Option<(Instant, Vec<String>)>>> =
        Lazy::new(|| Mutex::new(None));
    static CACHED_PF_ROOTS: Lazy<Vec<String>> = Lazy::new(program_files_candidates);
    static WATCHER_WAKE: Lazy<(Mutex<u64>, Condvar)> =
        Lazy::new(|| (Mutex::new(0), Condvar::new()));
    static BROKER_EXITED: Lazy<(Mutex<bool>, Condvar)> =
        Lazy::new(|| (Mutex::new(false), Condvar::new()));
    static START_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

    fn set_viz_lease_active(active: bool) {
        if active {
            let already = VIZ_LEASE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some();
            if !already {
                let lease =
                    crate::audio_viz::acquire_synthetic_mode_lease_synced(Duration::from_millis(250));
                let mut g = VIZ_LEASE.lock().unwrap_or_else(|e| e.into_inner());
                if g.is_none() {
                    *g = Some(lease);
                }
            }
        } else {
            let _old = VIZ_LEASE.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    }

    fn sync_release_and_viz_from_state() {
        let released = lock_state().is_exclusive_released();
        update_release_signal_from_state(released);
        if released {
            set_viz_lease_active(false);
        }
    }

    /// Zero-allocation case-insensitive ASCII comparison against a NUL-terminated UTF-16 buffer.
    #[inline]
    fn utf16_eq_ascii_ignore_case(buf: &[u16], ascii_target: &[u8]) -> bool {
        let len = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
        if len != ascii_target.len() {
            return false;
        }
        buf[..len]
            .iter()
            .zip(ascii_target.iter())
            .all(|(&u, &b)| u <= 0x7F && (u as u8).eq_ignore_ascii_case(&b))
    }

    pub(super) fn is_hook_dll_module_name(buf: &[u16]) -> bool {
        if utf16_eq_ascii_ignore_case(buf, b"am_exclusive_hook.dll")
            || utf16_eq_ascii_ignore_case(buf, b"am-exclusive-hook.dll")
        {
            return true;
        }
        let name = decode_utf16_fixed_buf(buf).to_ascii_lowercase();
        name.starts_with("am_exclusive_hook_") && name.ends_with(".dll")
    }

    #[inline]
    fn broker_wait_timeout_ms() -> u32 {
        let st = lock_state();
        if st.disable_pending_since.is_some() || st.rearm_at.is_some() {
            250
        } else {
            INFINITE_MS
        }
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn hresult_from_win32(code: u32) -> i32 {
        if code == 0 {
            0
        } else {
            ((code & 0x0000_FFFF) | 0x8007_0000) as i32
        }
    }

    fn current_filetime() -> WireFileTime {
        let mut ft = WireFileTime::default();
        unsafe {
            GetSystemTimeAsFileTime(&mut ft);
        }
        ft
    }

    pub(super) fn new_non_zero_guid() -> WireGuid {
        let mut guid = WireGuid::ZERO;
        let hr = unsafe { CoCreateGuid(&mut guid) };
        if hr >= 0 && !guid.is_zero() {
            guid
        } else {
            fallback_non_zero_guid()
        }
    }

    pub(super) fn post_wake_message(hwnd: usize) {
        unsafe {
            let _ = PostMessageW(hwnd as Handle, crate::audio_viz::WM_APP_AUDIO_WAKE, 0, 0);
        }
    }

    fn current_user_sid() -> Option<String> {
        unsafe {
            let mut token: Handle = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let _token_guard = OwnedHandle::new(token)?;
            let mut needed: u32 = 0;
            let _ = GetTokenInformation(token, TOKEN_USER_INFO_CLASS, null_mut(), 0, &mut needed);
            if needed == 0 || needed > 65_536 {
                return None;
            }
            let mut buf = vec![0u8; needed as usize];
            if GetTokenInformation(
                token,
                TOKEN_USER_INFO_CLASS,
                buf.as_mut_ptr() as *mut c_void,
                needed,
                &mut needed,
            ) == 0
            {
                return None;
            }
            let user = &*(buf.as_ptr() as *const SidAndAttributes);
            if user.sid.is_null() {
                return None;
            }
            let mut str_sid: *mut u16 = null_mut();
            if ConvertSidToStringSidW(user.sid, &mut str_sid) == 0 || str_sid.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *str_sid.add(len) != 0 && len < 256 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(str_sid, len);
            let result = String::from_utf16_lossy(slice);
            let _ = LocalFree(str_sid as *mut c_void);
            (!result.is_empty()).then_some(result)
        }
    }

    fn pipe_name_for_sid(sid: &str) -> String {
        format!(r"\\.\pipe\AppleMusicExclusive.v1.{sid}")
    }

    fn system32_exe(name: &str) -> PathBuf {
        let root = std::env::var_os("SystemRoot")
            .or_else(|| std::env::var_os("WINDIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        root.join("System32").join(name)
    }

    fn write_file_atomic_or_direct(path: &Path, data: &[u8]) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let pid = unsafe { GetCurrentProcessId() };
        let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("tmp");
        let tmp = path.with_file_name(format!("{file_name}.{pid}.{seq}.tmp"));
        fs::write(&tmp, data)?;
        match fs::rename(&tmp, path) {
            Ok(()) => Ok(()),
            Err(_) => {
                let _ = fs::remove_file(&tmp);
                fs::write(path, data)
            }
        }
    }

    fn sync_ini_file(dir: &Path, enabled: bool, hardware_buffer_ms: u32, allow_resampling: bool) {
        let key = (enabled, hardware_buffer_ms, allow_resampling);
        if let Ok(last) = LAST_WRITTEN_INI.lock() {
            if *last == Some(key) {
                return;
            }
        }
        let ini_path = dir.join("am-exclusive.ini");
        let mut rendered = render_exclusive_ini(enabled, hardware_buffer_ms, allow_resampling);
        if let Ok(existing) = fs::read_to_string(&ini_path) {
            if let Some(trace_line) = existing
                .lines()
                .find(|l| l.trim_start().starts_with("native_trace="))
            {
                rendered.push_str(trace_line.trim());
                rendered.push('\n');
            }
            if existing == rendered {
                if let Ok(mut last) = LAST_WRITTEN_INI.lock() {
                    *last = Some(key);
                }
                return;
            }
        }
        if let Err(err) = write_file_atomic_or_direct(&ini_path, rendered.as_bytes()) {
            crate::logger::warn(
                "am_exclusive",
                &format!("Failed to update am-exclusive.ini: {err}"),
            );
        } else if let Ok(mut last) = LAST_WRITTEN_INI.lock() {
            *last = Some(key);
        }
    }

    fn grant_msix_dir_acl(dir: &Path, user_sid: Option<&str>) {
        if ACL_FAIL_COUNT.load(Ordering::Acquire) >= MAX_ACL_RETRIES {
            return;
        }
        let icacls = system32_exe("icacls.exe");
        let mut cmd = std::process::Command::new(icacls);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.arg(dir);
        if let Some(sid) = user_sid {
            cmd.arg("/grant").arg(format!("*{sid}:(OI)(CI)F"));
        }
        cmd.args([
            "/grant",
            "*S-1-5-18:(OI)(CI)F",
            "/grant",
            "*S-1-15-2-1:(OI)(CI)RX",
            "/grant",
            "*S-1-15-2-2:(OI)(CI)RX",
            "/T",
            "/C",
            "/Q",
        ]);
        match cmd.output() {
            Ok(out) if out.status.success() => {
                ACL_APPLIED.store(true, Ordering::Release);
                ACL_FAIL_COUNT.store(0, Ordering::Release);
            }
            Ok(out) => {
                let fails = ACL_FAIL_COUNT.fetch_add(1, Ordering::AcqRel) + 1;
                crate::logger::warn(
                    "am_exclusive",
                    &format!(
                        "icacls exited with status {:?} on {} (attempt {fails}/{MAX_ACL_RETRIES})",
                        out.status.code(),
                        dir.display()
                    ),
                );
            }
            Err(err) => {
                let fails = ACL_FAIL_COUNT.fetch_add(1, Ordering::AcqRel) + 1;
                crate::logger::warn(
                    "am_exclusive",
                    &format!(
                        "Failed to run icacls on {} (attempt {fails}/{MAX_ACL_RETRIES}): {err}",
                        dir.display()
                    ),
                );
            }
        }
    }

    fn ensure_hook_dll_and_config(
        enabled: bool,
        hardware_buffer_ms: u32,
        allow_resampling: bool,
        user_sid: Option<&str>,
    ) -> Result<PathBuf, (u16, i32)> {
        let dir = crate::paths::am_exclusive_dir();
        let dir_existed = dir.is_dir();
        if let Err(err) = fs::create_dir_all(&dir) {
            let hr = hresult_from_win32(err.raw_os_error().unwrap_or(5) as u32);
            return Err((WIRE_ERR_HOOK_LOAD_FAILED, hr));
        }

        let dll_name = hashed_hook_dll_filename(AM_EXCLUSIVE_HOOK_DLL_BYTES);
        let dll_path = dir.join(&dll_name);
        let needs_extract = match fs::metadata(&dll_path) {
            Ok(meta) if meta.len() == AM_EXCLUSIVE_HOOK_DLL_BYTES.len() as u64 => {
                fs::read(&dll_path).map_or(true, |cur| cur.as_slice() != AM_EXCLUSIVE_HOOK_DLL_BYTES)
            }
            _ => true,
        };
        let mut extracted = false;
        if needs_extract {
            if let Err(err) = write_file_atomic_or_direct(&dll_path, AM_EXCLUSIVE_HOOK_DLL_BYTES) {
                if dll_path.is_file() {
                    crate::logger::warn(
                        "am_exclusive",
                        &format!(
                            "Hook DLL {} appears locked in-use ({err}); reusing existing file",
                            dll_name
                        ),
                    );
                } else {
                    let hr = hresult_from_win32(err.raw_os_error().unwrap_or(5) as u32);
                    return Err((WIRE_ERR_HOOK_LOAD_FAILED, hr));
                }
            } else {
                extracted = true;
            }
        }

        // Best-effort cleanup of outdated hook DLL revisions no longer locked by AMPLibraryAgent.
        if extracted {
            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if name != dll_name
                        && (name == "am_exclusive_hook.dll"
                            || (name.starts_with("am_exclusive_hook_") && name.ends_with(".dll")))
                    {
                        let _ = fs::remove_file(entry.path());
                    }
                }
            }
        }

        sync_ini_file(&dir, enabled, hardware_buffer_ms, allow_resampling);

        if !dir_existed || extracted || !ACL_APPLIED.load(Ordering::Acquire) {
            grant_msix_dir_acl(&dir, user_sid);
        }

        Ok(dll_path)
    }

    fn query_installed_apple_music_package_roots() -> Vec<String> {
        let mut roots = Vec::new();
        unsafe {
            let k32_name = to_wide_nul("kernel32.dll");
            let k32 = GetModuleHandleW(k32_name.as_ptr());
            if k32.is_null() {
                return roots;
            }
            let get_pkgs_raw = GetProcAddress(k32, b"GetPackagesByPackageFamily\0".as_ptr());
            let get_path_raw = GetProcAddress(k32, b"GetPackagePathByFullName\0".as_ptr());
            if get_pkgs_raw.is_null() || get_path_raw.is_null() {
                return roots;
            }
            let get_pkgs: GetPackagesByPackageFamilyFn = std::mem::transmute(get_pkgs_raw);
            let get_path: GetPackagePathByFullNameFn = std::mem::transmute(get_path_raw);

            let family_w = to_wide_nul(APPLE_MUSIC_PACKAGE_FAMILY);
            let mut count: u32 = 0;
            let mut buf_len: u32 = 0;
            let rc = get_pkgs(
                family_w.as_ptr(),
                &mut count,
                null_mut(),
                &mut buf_len,
                null_mut(),
            );
            if rc != ERROR_INSUFFICIENT_BUFFER as i32
                || count == 0
                || count > 64
                || buf_len == 0
                || buf_len > 65_536
            {
                return roots;
            }

            let mut full_names: Vec<*mut u16> = vec![null_mut(); count as usize];
            let mut buffer: Vec<u16> = vec![0u16; buf_len as usize];
            let rc2 = get_pkgs(
                family_w.as_ptr(),
                &mut count,
                full_names.as_mut_ptr(),
                &mut buf_len,
                buffer.as_mut_ptr(),
            );
            if rc2 != ERROR_SUCCESS as i32 {
                return roots;
            }

            for &name_ptr in full_names.iter().take(count as usize) {
                if name_ptr.is_null() {
                    continue;
                }
                let mut path_len: u32 = 0;
                let prc = get_path(name_ptr, &mut path_len, null_mut());
                if prc != ERROR_INSUFFICIENT_BUFFER as i32 || path_len == 0 || path_len > 4096 {
                    continue;
                }
                let mut path_buf = vec![0u16; path_len as usize];
                if get_path(name_ptr, &mut path_len, path_buf.as_mut_ptr()) == ERROR_SUCCESS as i32
                {
                    let decoded = decode_utf16_fixed_buf(&path_buf);
                    if !decoded.is_empty() {
                        roots.push(decoded);
                    }
                }
            }
        }
        roots
    }

    fn program_files_candidates() -> Vec<String> {
        let mut out = Vec::new();
        for key in ["ProgramFiles", "ProgramW6432"] {
            if let Ok(val) = std::env::var(key) {
                if !val.trim().is_empty() && !out.iter().any(|p: &String| p.eq_ignore_ascii_case(&val))
                {
                    out.push(val);
                }
            }
        }
        if out.is_empty() {
            out.push(r"C:\Program Files".to_string());
        }
        out
    }

    fn verify_apple_music_agent_process(pid: u32) -> bool {
        unsafe {
            if pid == 0 || pid == GetCurrentProcessId() {
                return false;
            }
            let mut my_session: u32 = 0;
            let mut target_session: u32 = 0;
            if ProcessIdToSessionId(GetCurrentProcessId(), &mut my_session) == 0
                || ProcessIdToSessionId(pid, &mut target_session) == 0
                || my_session != target_session
            {
                return false;
            }
            let Some(h_proc) = OwnedHandle::new(OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )) else {
                return false;
            };
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(h_proc.raw(), 0, buf.as_mut_ptr(), &mut len) == 0 {
                return false;
            }
            let image_path = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
            let pkg_roots = cached_apple_music_package_roots();
            is_verified_apple_music_agent_path(&image_path, &pkg_roots, &CACHED_PF_ROOTS)
        }
    }

    fn cached_apple_music_package_roots() -> Vec<String> {
        let now = Instant::now();
        if let Ok(guard) = CACHED_AM_PKG_ROOTS.lock() {
            if let Some((at, ref roots)) = *guard {
                let ttl = if roots.is_empty() {
                    Duration::from_secs(15)
                } else {
                    Duration::from_secs(120)
                };
                if now.saturating_duration_since(at) < ttl {
                    return roots.clone();
                }
            }
        }
        let fresh = query_installed_apple_music_package_roots();
        if let Ok(mut guard) = CACHED_AM_PKG_ROOTS.lock() {
            *guard = Some((now, fresh.clone()));
        }
        fresh
    }

    fn find_verified_agent_pids() -> Vec<u32> {
        let mut pids = Vec::new();
        unsafe {
            let Some(snap) = OwnedHandle::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0))
            else {
                return pids;
            };
            let mut entry: ProcessEntry32W = std::mem::zeroed();
            entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
            if Process32FirstW(snap.raw(), &mut entry) == 0 {
                return pids;
            }
            loop {
                if utf16_eq_ascii_ignore_case(&entry.sz_exe_file, b"AMPLibraryAgent.exe")
                    && verify_apple_music_agent_process(entry.th32_process_id)
                {
                    pids.push(entry.th32_process_id);
                }
                if Process32NextW(snap.raw(), &mut entry) == 0 {
                    break;
                }
            }
        }
        pids
    }

    fn is_hook_dll_loaded_in_process(pid: u32) -> Option<bool> {
        unsafe {
            for _ in 0..10 {
                let raw = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid);
                if raw == INVALID_HANDLE_VALUE || raw.is_null() {
                    let gle = GetLastError();
                    if gle == ERROR_BAD_LENGTH || gle == ERROR_PARTIAL_COPY {
                        thread::sleep(Duration::from_millis(25));
                        continue;
                    }
                    return None;
                }
                let _guard = OwnedHandle(raw);
                let mut me: ModuleEntry32W = std::mem::zeroed();
                me.dw_size = std::mem::size_of::<ModuleEntry32W>() as u32;
                if Module32FirstW(raw, &mut me) == 0 {
                    return Some(false);
                }
                loop {
                    if is_hook_dll_module_name(&me.sz_module) {
                        return Some(true);
                    }
                    if Module32NextW(raw, &mut me) == 0 {
                        break;
                    }
                }
                return Some(false);
            }
            None
        }
    }

    fn inject_hook_dll(pid: u32, dll_path: &Path) -> Result<(), (u16, i32)> {
        if !verify_apple_music_agent_process(pid) {
            return Err((WIRE_ERR_AGENT_NOT_FOUND, 0));
        }
        if is_hook_dll_loaded_in_process(pid) == Some(true) {
            return Ok(());
        }
        unsafe {
            let access = PROCESS_CREATE_THREAD
                | PROCESS_QUERY_INFORMATION
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ;
            let Some(h_proc) = OwnedHandle::new(OpenProcess(access, 0, pid)) else {
                let gle = GetLastError();
                let err = if gle == ERROR_ACCESS_DENIED {
                    WIRE_ERR_ACCESS_DENIED
                } else {
                    WIRE_ERR_HOOK_LOAD_FAILED
                };
                return Err((err, hresult_from_win32(gle)));
            };

            let dll_str = dll_path.to_string_lossy();
            let wide = to_wide_nul(&dll_str);
            let byte_len = wide.len() * std::mem::size_of::<u16>();

            let remote_mem = VirtualAllocEx(
                h_proc.raw(),
                null_mut(),
                byte_len,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            if remote_mem.is_null() {
                return Err((WIRE_ERR_HOOK_LOAD_FAILED, hresult_from_win32(GetLastError())));
            }
            let mut alloc_guard = RemoteAllocGuard {
                h_proc: h_proc.raw(),
                addr: remote_mem,
                should_free: true,
            };

            let mut written: usize = 0;
            if WriteProcessMemory(
                h_proc.raw(),
                remote_mem,
                wide.as_ptr() as *const c_void,
                byte_len,
                &mut written,
            ) == 0
                || written != byte_len
            {
                return Err((WIRE_ERR_HOOK_LOAD_FAILED, hresult_from_win32(GetLastError())));
            }

            let k32_name = to_wide_nul("kernel32.dll");
            let k32 = GetModuleHandleW(k32_name.as_ptr());
            let load_lib_raw = if k32.is_null() {
                null()
            } else {
                GetProcAddress(k32, b"LoadLibraryW\0".as_ptr())
            };
            if load_lib_raw.is_null() {
                return Err((WIRE_ERR_HOOK_LOAD_FAILED, hresult_from_win32(GetLastError())));
            }
            let load_library_w: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(load_lib_raw);

            let Some(h_thread) = OwnedHandle::new(CreateRemoteThread(
                h_proc.raw(),
                null(),
                0,
                Some(load_library_w),
                remote_mem,
                0,
                null_mut(),
            )) else {
                return Err((WIRE_ERR_HOOK_LOAD_FAILED, hresult_from_win32(GetLastError())));
            };

            let wait_rc = WaitForSingleObject(h_thread.raw(), 8_000);
            if wait_rc != WAIT_OBJECT_0 {
                // Keep remote buffer alive if remote LoadLibraryW thread is still running.
                alloc_guard.should_free = false;
                return Err((WIRE_ERR_TIMEOUT, 0));
            }
            drop(alloc_guard);

            // Authoritative 64-bit-safe verification via module list rather than 32-bit exit code.
            if is_hook_dll_loaded_in_process(pid) == Some(true) {
                Ok(())
            } else {
                Err((WIRE_ERR_HOOK_LOAD_FAILED, 0))
            }
        }
    }

    fn cancel_and_drain_overlapped(pipe: Handle, ov: &mut Overlapped) {
        unsafe {
            let _ = CancelIoEx(pipe, ov);
            let mut transferred: u32 = 0;
            let _ = GetOverlappedResult(pipe, ov, &mut transferred, 1);
        }
    }

    fn write_message_overlapped(
        pipe: Handle,
        msg: &WireIpcMessage,
        write_ev: Handle,
        timeout_ms: u32,
    ) -> bool {
        if !msg.is_valid() {
            return false;
        }
        let bytes = msg.as_bytes();
        unsafe {
            let _ = ResetEvent(write_ev);
            let mut ov = Overlapped::with_event(write_ev);
            let mut written: u32 = 0;
            let ok = WriteFile(
                pipe,
                bytes.as_ptr() as *const c_void,
                bytes.len() as u32,
                &mut written,
                &mut ov,
            );
            if ok != 0 {
                return written as usize == bytes.len();
            }
            let gle = GetLastError();
            if gle != ERROR_IO_PENDING {
                return false;
            }
            let wait = WaitForSingleObject(write_ev, timeout_ms);
            if wait != WAIT_OBJECT_0 {
                cancel_and_drain_overlapped(pipe, &mut ov);
                return false;
            }
            GetOverlappedResult(pipe, &mut ov, &mut written, 0) != 0
                && written as usize == bytes.len()
        }
    }

    fn read_message_overlapped_timeout(
        pipe: Handle,
        read_ev: Handle,
        stop_ev: Handle,
        timeout_ms: u32,
    ) -> Option<WireIpcMessage> {
        let mut raw = [0u8; 1680];
        unsafe {
            let _ = ResetEvent(read_ev);
            let mut ov = Overlapped::with_event(read_ev);
            let mut bytes_read: u32 = 0;
            let ok = ReadFile(
                pipe,
                raw.as_mut_ptr() as *mut c_void,
                raw.len() as u32,
                &mut bytes_read,
                &mut ov,
            );
            if ok != 0 {
                if bytes_read as usize == raw.len() {
                    let msg = WireIpcMessage::from_bytes(&raw);
                    return msg.is_valid().then_some(msg);
                }
                return None;
            }
            let gle = GetLastError();
            if gle != ERROR_IO_PENDING {
                return None;
            }
            // Wait only on [read_ev, stop_ev]: never wake_ev, which may already be signaled by
            // `sync_config` before `Hello` / `HelloAck` completes.
            let handles = [read_ev, stop_ev];
            let wait = WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout_ms);
            if wait == WAIT_OBJECT_0 {
                if GetOverlappedResult(pipe, &mut ov, &mut bytes_read, 0) != 0
                    && bytes_read as usize == raw.len()
                {
                    let msg = WireIpcMessage::from_bytes(&raw);
                    return msg.is_valid().then_some(msg);
                }
                return None;
            }
            cancel_and_drain_overlapped(pipe, &mut ov);
            None
        }
    }

    fn make_timestamped_message(msg_type: u16, role: u16, request_id: WireGuid) -> WireIpcMessage {
        let mut msg = WireIpcMessage::new(msg_type, role, unsafe { GetCurrentProcessId() }, request_id);
        msg.timestamp_utc = current_filetime();
        msg
    }

    fn flush_embedded_broker_outbound(
        pipe: Handle,
        write_ev: Handle,
        user_sid: &str,
    ) -> bool {
        let mut status_to_send: Option<(WireIpcMessage, bool, u32, bool)> = None;
        let mut intents_to_send: Vec<(ExclusiveTransportEvent, u64)> = Vec::new();
        let pid = unsafe { GetCurrentProcessId() };

        {
            let mut st = lock_state();
            if st.config_dirty_for_agent {
                let msg = st.build_broker_status_message(pid);
                status_to_send = Some((
                    msg,
                    st.snapshot.desired_enabled,
                    st.snapshot.hardware_buffer_ms,
                    st.snapshot.allow_resampling,
                ));
            }
            while let Some(item) = st.pending_transport.pop_front() {
                intents_to_send.push(item);
            }
        }

        if let Some((mut msg, enabled, buf_ms, allow_res)) = status_to_send {
            if enabled {
                // Ensure any outgoing native_player exclusive stream and audio_viz loopback capture
                // have fully closed BEFORE commanding AMPLibraryAgent to open the DAC exclusively.
                let _ = crate::native_player::wait_until_exclusive_released(Duration::from_millis(1200));
                set_viz_lease_active(true);
            }
            msg.timestamp_utc = current_filetime();
            let dir = crate::paths::am_exclusive_dir();
            if dir.is_dir() {
                sync_ini_file(&dir, enabled, buf_ms, allow_res);
            } else {
                let _ = ensure_hook_dll_and_config(enabled, buf_ms, allow_res, Some(user_sid));
            }
            if !write_message_overlapped(pipe, &msg, write_ev, 500) {
                return false;
            }
        }

        for (ev, gen) in intents_to_send {
            let mut msg = make_timestamped_message(
                WIRE_MSG_TRANSPORT_INTENT,
                WIRE_ROLE_BROKER,
                new_non_zero_guid(),
            );
            msg.generation = gen;
            msg.set_detail(&format_transport_intent_detail(ev));
            if !write_message_overlapped(pipe, &msg, write_ev, 300) {
                return false;
            }
        }
        true
    }

    fn run_embedded_agent_session(
        pipe: Handle,
        read_ev: Handle,
        write_ev: Handle,
        wake_ev: Handle,
        stop_ev: Handle,
        user_sid: &str,
    ) {
        let mut client_pid: u32 = 0;
        let got_pid = unsafe { GetNamedPipeClientProcessId(pipe, &mut client_pid) != 0 };
        if !got_pid || !verify_apple_music_agent_process(client_pid) {
            crate::logger::warn(
                "am_exclusive",
                &format!("Rejected unverified pipe client pid={client_pid}"),
            );
            return;
        }

        let Some(hello) = read_message_overlapped_timeout(pipe, read_ev, stop_ev, 2_000) else {
            return;
        };
        let hello_type = hello.msg_type;
        let hello_role = hello.role;
        let hello_sender_pid = hello.sender_pid;
        let hello_minor = hello.minor;
        let hello_req_id = hello.request_id;
        if hello_type != WIRE_MSG_HELLO
            || hello_role != WIRE_ROLE_AGENT
            || hello_sender_pid != client_pid
            || hello_minor < 2
        {
            crate::logger::warn(
                "am_exclusive",
                &format!(
                    "Rejected Agent Hello (type={hello_type}, role={hello_role}, sender_pid={hello_sender_pid}, client_pid={client_pid}, minor={hello_minor})"
                ),
            );
            return;
        }

        let mut ack = make_timestamped_message(WIRE_MSG_HELLO_ACK, WIRE_ROLE_BROKER, hello_req_id);
        ack.agent_pid = client_pid;
        if !write_message_overlapped(pipe, &ack, write_ev, 1_000) {
            return;
        }

        {
            let mut st = lock_state();
            st.on_agent_connected(client_pid, new_non_zero_guid());
        }
        sync_release_and_viz_from_state();
        bump_state_rev();
        wake_ui();
        crate::logger::info(
            "am_exclusive",
            &format!("AMPLibraryAgent pid={client_pid} connected to embedded broker"),
        );

        if !flush_embedded_broker_outbound(pipe, write_ev, user_sid) {
            let mut st = lock_state();
            st.on_agent_disconnected();
            drop(st);
            sync_release_and_viz_from_state();
            bump_state_rev();
            wake_ui();
            return;
        }

        let mut raw = [0u8; 1680];
        let mut read_ov = Overlapped::with_event(read_ev);
        let mut read_pending = false;

        loop {
            if STOP_REQUESTED.load(Ordering::Acquire) {
                break;
            }

            if !read_pending {
                unsafe {
                    let _ = ResetEvent(read_ev);
                    read_ov = Overlapped::with_event(read_ev);
                    let mut bytes_read: u32 = 0;
                    let ok = ReadFile(
                        pipe,
                        raw.as_mut_ptr() as *mut c_void,
                        raw.len() as u32,
                        &mut bytes_read,
                        &mut read_ov,
                    );
                    if ok != 0 {
                        if bytes_read as usize == raw.len() {
                            let incoming = WireIpcMessage::from_bytes(&raw);
                            if incoming.is_valid() {
                                let t = incoming.msg_type;
                                if t == WIRE_MSG_GOODBYE {
                                    break;
                                }
                                let changed = lock_state().on_agent_message(&incoming);
                                sync_release_and_viz_from_state();
                                if changed {
                                    bump_state_rev();
                                    wake_ui();
                                }
                            }
                            continue;
                        } else {
                            break;
                        }
                    }
                    let gle = GetLastError();
                    if gle == ERROR_IO_PENDING {
                        read_pending = true;
                    } else if gle == ERROR_MORE_DATA {
                        continue;
                    } else {
                        break;
                    }
                }
            }

            let handles = [read_ev, wake_ev];
            let wait_ms = broker_wait_timeout_ms();
            let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, wait_ms) };
            match wait {
                WAIT_OBJECT_0 => {
                    read_pending = false;
                    let mut bytes_read: u32 = 0;
                    let ok =
                        unsafe { GetOverlappedResult(pipe, &mut read_ov, &mut bytes_read, 0) != 0 };
                    if !ok || bytes_read as usize != raw.len() {
                        break;
                    }
                    let incoming = WireIpcMessage::from_bytes(&raw);
                    if incoming.is_valid() {
                        let t = incoming.msg_type;
                        if t == WIRE_MSG_GOODBYE {
                            break;
                        }
                        let changed = lock_state().on_agent_message(&incoming);
                        sync_release_and_viz_from_state();
                        if changed {
                            bump_state_rev();
                            wake_ui();
                        }
                    }
                }
                w if w == WAIT_OBJECT_0 + 1 => {
                    unsafe {
                        let _ = ResetEvent(wake_ev);
                    }
                    if STOP_REQUESTED.load(Ordering::Acquire) {
                        break;
                    }
                    if !flush_embedded_broker_outbound(pipe, write_ev, user_sid) {
                        break;
                    }
                }
                WAIT_TIMEOUT => {
                    let rearmed = lock_state()
                        .trigger_rearm_if_due(Instant::now(), new_non_zero_guid());
                    if rearmed {
                        sync_release_and_viz_from_state();
                        bump_state_rev();
                        wake_ui();
                    }
                    if !flush_embedded_broker_outbound(pipe, write_ev, user_sid) {
                        break;
                    }
                    let settled = lock_state().settle_disable_pending_if_expired(Instant::now());
                    if settled {
                        sync_release_and_viz_from_state();
                        bump_state_rev();
                        wake_ui();
                    }
                }
                _ => break,
            }
        }

        if STOP_REQUESTED.load(Ordering::Acquire) {
            let pid = unsafe { GetCurrentProcessId() };
            let mut off_msg = {
                let mut st = lock_state();
                let buf = st.snapshot.hardware_buffer_ms;
                let res = st.snapshot.allow_resampling;
                st.apply_config(false, buf, res, new_non_zero_guid(), false);
                st.build_broker_status_message(pid)
            };
            off_msg.timestamp_utc = current_filetime();
            let _ = write_message_overlapped(pipe, &off_msg, write_ev, 150);
            let bye = make_timestamped_message(
                WIRE_MSG_GOODBYE,
                WIRE_ROLE_BROKER,
                new_non_zero_guid(),
            );
            let _ = write_message_overlapped(pipe, &bye, write_ev, 100);
            unsafe {
                let _ = FlushFileBuffers(pipe);
            }
        }

        if read_pending {
            cancel_and_drain_overlapped(pipe, &mut read_ov);
        }

        {
            let mut st = lock_state();
            st.on_agent_disconnected();
        }
        sync_release_and_viz_from_state();
        bump_state_rev();
        wake_ui();
        notify_watcher();
    }

    fn run_embedded_broker_loop(
        pipe: OwnedHandle,
        connect_ev: Handle,
        read_ev: Handle,
        write_ev: Handle,
        wake_ev: Handle,
        stop_ev: Handle,
        user_sid: &str,
    ) {
        while !STOP_REQUESTED.load(Ordering::Acquire) {
            unsafe {
                let _ = ResetEvent(connect_ev);
            }
            let mut ov = Overlapped::with_event(connect_ev);
            let connected_now = unsafe { ConnectNamedPipe(pipe.raw(), &mut ov) != 0 };
            let mut pending = false;
            if !connected_now {
                let gle = unsafe { GetLastError() };
                if gle == ERROR_PIPE_CONNECTED {
                    // Client connected between CreateNamedPipe/Disconnect and ConnectNamedPipe.
                } else if gle == ERROR_IO_PENDING {
                    pending = true;
                } else {
                    thread::sleep(Duration::from_millis(200));
                    continue;
                }
            }

            if pending {
                let mut accepted = false;
                while !STOP_REQUESTED.load(Ordering::Acquire) {
                    let handles = [connect_ev, wake_ev];
                    let wait_ms = broker_wait_timeout_ms();
                    let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, wait_ms) };
                    match wait {
                        WAIT_OBJECT_0 => {
                            let mut dummy: u32 = 0;
                            accepted = unsafe {
                                GetOverlappedResult(pipe.raw(), &mut ov, &mut dummy, 0) != 0
                            };
                            pending = false;
                            break;
                        }
                        w if w == WAIT_OBJECT_0 + 1 => {
                            unsafe {
                                let _ = ResetEvent(wake_ev);
                            }
                            if STOP_REQUESTED.load(Ordering::Acquire) {
                                break;
                            }
                            let (enabled, buf_ms, allow_res) = {
                                let st = lock_state();
                                (
                                    st.snapshot.desired_enabled,
                                    st.snapshot.hardware_buffer_ms,
                                    st.snapshot.allow_resampling,
                                )
                            };
                            let dir = crate::paths::am_exclusive_dir();
                            if dir.is_dir() {
                                sync_ini_file(&dir, enabled, buf_ms, allow_res);
                            }
                            sync_release_and_viz_from_state();
                            notify_watcher();
                        }
                        WAIT_TIMEOUT => {
                            let settled =
                                lock_state().settle_disable_pending_if_expired(Instant::now());
                            if settled {
                                sync_release_and_viz_from_state();
                                bump_state_rev();
                                wake_ui();
                            }
                        }
                        _ => break,
                    }
                }
                if pending {
                    cancel_and_drain_overlapped(pipe.raw(), &mut ov);
                }
                if !accepted || STOP_REQUESTED.load(Ordering::Acquire) {
                    continue;
                }
            }

            run_embedded_agent_session(pipe.raw(), read_ev, write_ev, wake_ev, stop_ev, user_sid);
            unsafe {
                let _ = DisconnectNamedPipe(pipe.raw());
            }
        }
    }

    fn flush_external_controller_outbound(pipe: Handle, write_ev: Handle) -> bool {
        let (push_buf, push_res, push_en, enabled, buf_ms, allow_res, intents) = {
            let mut st = lock_state();
            let pb = std::mem::take(&mut st.pending_controller_buffer_push);
            let pr = std::mem::take(&mut st.pending_controller_resampling_push);
            let pe = std::mem::take(&mut st.pending_controller_enabled_push);
            let mut intents = Vec::new();
            while let Some(item) = st.pending_transport.pop_front() {
                intents.push(item);
            }
            (
                pb,
                pr,
                pe,
                st.snapshot.desired_enabled,
                st.snapshot.hardware_buffer_ms,
                st.snapshot.allow_resampling,
                intents,
            )
        };

        let my_pid = unsafe { GetCurrentProcessId() };
        if push_en && enabled {
            let _ = crate::native_player::wait_until_exclusive_released(Duration::from_millis(1200));
            set_viz_lease_active(true);
        }
        if push_buf {
            let mut msg = make_timestamped_message(
                WIRE_MSG_SET_HARDWARE_BUFFER,
                WIRE_ROLE_CONTROLLER,
                new_non_zero_guid(),
            );
            msg.ui_pid = my_pid;
            msg.hardware_buffer_ms = buf_ms;
            if !write_message_overlapped(pipe, &msg, write_ev, 500) {
                return false;
            }
        }
        if push_res {
            let mut msg = make_timestamped_message(
                WIRE_MSG_SET_ALLOW_RESAMPLING,
                WIRE_ROLE_CONTROLLER,
                new_non_zero_guid(),
            );
            msg.ui_pid = my_pid;
            msg.allow_resampling = u8::from(allow_res);
            if !write_message_overlapped(pipe, &msg, write_ev, 500) {
                return false;
            }
        }
        if push_en {
            let mut msg = make_timestamped_message(
                WIRE_MSG_SET_ENABLED,
                WIRE_ROLE_CONTROLLER,
                new_non_zero_guid(),
            );
            msg.ui_pid = my_pid;
            msg.enabled_intent = u8::from(enabled);
            msg.hardware_buffer_ms = buf_ms;
            msg.allow_resampling = u8::from(allow_res);
            if !write_message_overlapped(pipe, &msg, write_ev, 500) {
                return false;
            }
        }
        for (ev, gen) in intents {
            let mut msg = make_timestamped_message(
                WIRE_MSG_TRANSPORT_INTENT,
                WIRE_ROLE_CONTROLLER,
                new_non_zero_guid(),
            );
            msg.ui_pid = my_pid;
            msg.generation = gen;
            msg.set_detail(&format_transport_intent_detail(ev));
            if !write_message_overlapped(pipe, &msg, write_ev, 300) {
                return false;
            }
        }
        true
    }

    fn run_external_controller_session(
        pipe_name_w: &[u16],
        read_ev: Handle,
        write_ev: Handle,
        wake_ev: Handle,
        stop_ev: Handle,
    ) -> bool {
        let Some(pipe) = OwnedHandle::new(unsafe {
            CreateFileW(
                pipe_name_w.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        }) else {
            return false;
        };

        let mode = PIPE_READMODE_MESSAGE;
        if unsafe { SetNamedPipeHandleState(pipe.raw(), &mode, null(), null()) == 0 } {
            return false;
        }

        let my_pid = unsafe { GetCurrentProcessId() };
        let mut hello = make_timestamped_message(
            WIRE_MSG_HELLO,
            WIRE_ROLE_CONTROLLER,
            new_non_zero_guid(),
        );
        hello.ui_pid = my_pid;
        if !write_message_overlapped(pipe.raw(), &hello, write_ev, 1_000) {
            return false;
        }
        let Some(ack) = read_message_overlapped_timeout(pipe.raw(), read_ev, stop_ev, 2_000) else {
            return false;
        };
        let ack_type = ack.msg_type;
        let ack_role = ack.role;
        if ack_type != WIRE_MSG_HELLO_ACK || ack_role != WIRE_ROLE_BROKER {
            return false;
        }

        if lock_state().on_external_broker_connected() {
            bump_state_rev();
            wake_ui();
        }
        sync_release_and_viz_from_state();
        crate::logger::info(
            "am_exclusive",
            "Attached as Role::Controller to external standalone AMExclusive broker",
        );

        if !flush_external_controller_outbound(pipe.raw(), write_ev) {
            if lock_state().on_external_broker_disconnected() {
                bump_state_rev();
                wake_ui();
            }
            sync_release_and_viz_from_state();
            return true;
        }
        let mut get_status = make_timestamped_message(
            WIRE_MSG_GET_STATUS,
            WIRE_ROLE_CONTROLLER,
            new_non_zero_guid(),
        );
        get_status.ui_pid = my_pid;
        let _ = write_message_overlapped(pipe.raw(), &get_status, write_ev, 500);

        let mut raw = [0u8; 1680];
        let mut read_ov = Overlapped::with_event(read_ev);
        let mut read_pending = false;

        loop {
            if STOP_REQUESTED.load(Ordering::Acquire) {
                break;
            }
            if !read_pending {
                unsafe {
                    let _ = ResetEvent(read_ev);
                    read_ov = Overlapped::with_event(read_ev);
                    let mut bytes_read: u32 = 0;
                    let ok = ReadFile(
                        pipe.raw(),
                        raw.as_mut_ptr() as *mut c_void,
                        raw.len() as u32,
                        &mut bytes_read,
                        &mut read_ov,
                    );
                    if ok != 0 {
                        if bytes_read as usize == raw.len() {
                            let incoming = WireIpcMessage::from_bytes(&raw);
                            if incoming.is_valid() {
                                let t = incoming.msg_type;
                                if t == WIRE_MSG_GOODBYE {
                                    break;
                                }
                                if lock_state().on_external_broker_message(&incoming) {
                                    bump_state_rev();
                                    wake_ui();
                                }
                                sync_release_and_viz_from_state();
                            }
                            continue;
                        } else {
                            break;
                        }
                    }
                    let gle = GetLastError();
                    if gle == ERROR_IO_PENDING {
                        read_pending = true;
                    } else if gle == ERROR_MORE_DATA {
                        continue;
                    } else if matches!(gle, ERROR_BROKEN_PIPE | ERROR_NO_DATA) {
                        break;
                    } else {
                        break;
                    }
                }
            }

            let handles = [read_ev, wake_ev];
            let wait_ms = broker_wait_timeout_ms();
            let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, wait_ms) };
            match wait {
                WAIT_OBJECT_0 => {
                    read_pending = false;
                    let mut bytes_read: u32 = 0;
                    let ok = unsafe {
                        GetOverlappedResult(pipe.raw(), &mut read_ov, &mut bytes_read, 0) != 0
                    };
                    if !ok || bytes_read as usize != raw.len() {
                        break;
                    }
                    let incoming = WireIpcMessage::from_bytes(&raw);
                    if incoming.is_valid() {
                        let t = incoming.msg_type;
                        if t == WIRE_MSG_GOODBYE {
                            break;
                        }
                        if lock_state().on_external_broker_message(&incoming) {
                            bump_state_rev();
                            wake_ui();
                        }
                        sync_release_and_viz_from_state();
                    }
                }
                w if w == WAIT_OBJECT_0 + 1 => {
                    unsafe {
                        let _ = ResetEvent(wake_ev);
                    }
                    if STOP_REQUESTED.load(Ordering::Acquire) {
                        break;
                    }
                    if !flush_external_controller_outbound(pipe.raw(), write_ev) {
                        break;
                    }
                }
                WAIT_TIMEOUT => {
                    if !flush_external_controller_outbound(pipe.raw(), write_ev) {
                        break;
                    }
                    if lock_state().settle_disable_pending_if_expired(Instant::now()) {
                        bump_state_rev();
                        wake_ui();
                    }
                    sync_release_and_viz_from_state();
                }
                _ => break,
            }
        }

        if STOP_REQUESTED.load(Ordering::Acquire) {
            let mut disable = make_timestamped_message(
                WIRE_MSG_SET_ENABLED,
                WIRE_ROLE_CONTROLLER,
                new_non_zero_guid(),
            );
            disable.ui_pid = my_pid;
            disable.enabled_intent = 0;
            let _ = write_message_overlapped(pipe.raw(), &disable, write_ev, 150);
            let mut bye = make_timestamped_message(
                WIRE_MSG_GOODBYE,
                WIRE_ROLE_CONTROLLER,
                new_non_zero_guid(),
            );
            bye.ui_pid = my_pid;
            let _ = write_message_overlapped(pipe.raw(), &bye, write_ev, 100);
            unsafe {
                let _ = FlushFileBuffers(pipe.raw());
            }
        }

        if read_pending {
            cancel_and_drain_overlapped(pipe.raw(), &mut read_ov);
        }

        if lock_state().on_external_broker_disconnected() {
            bump_state_rev();
            wake_ui();
        }
        sync_release_and_viz_from_state();
        true
    }

    fn broker_thread_main() {
        let _exit_signal = BrokerExitSignal;
        let Some(sid) = current_user_sid() else {
            if lock_state().on_runtime_error(
                WIRE_ERR_ACCESS_DENIED,
                0,
                ExclusiveRuntimePhase::FailedOff,
            ) {
                bump_state_rev();
                wake_ui();
            }
            sync_release_and_viz_from_state();
            crate::logger::error("am_exclusive", "Failed to resolve current user SID");
            return;
        };
        let pipe_name = pipe_name_for_sid(&sid);
        let pipe_name_w = to_wide_nul(&pipe_name);

        let Some(connect_ev) = OwnedHandle::new(unsafe { CreateEventW(null(), 1, 0, null()) })
        else {
            return;
        };
        let Some(read_ev) = OwnedHandle::new(unsafe { CreateEventW(null(), 1, 0, null()) }) else {
            return;
        };
        let Some(write_ev) = OwnedHandle::new(unsafe { CreateEventW(null(), 1, 0, null()) })
        else {
            return;
        };
        let wake_ev = WAKE_EVENT_HANDLE.load(Ordering::Acquire) as Handle;
        let stop_ev = STOP_EVENT_HANDLE.load(Ordering::Acquire) as Handle;
        if wake_ev.is_null() || stop_ev.is_null() {
            return;
        }

        while !STOP_REQUESTED.load(Ordering::Acquire) {
            let Some(sec) = PipeSecurity::for_current_user_sid(&sid) else {
                if lock_state().on_runtime_error(
                    WIRE_ERR_ACCESS_DENIED,
                    0,
                    ExclusiveRuntimePhase::FailedOff,
                ) {
                    bump_state_rev();
                    wake_ui();
                }
                sync_release_and_viz_from_state();
                thread::sleep(Duration::from_secs(2));
                continue;
            };

            let raw_pipe = unsafe {
                CreateNamedPipeW(
                    pipe_name_w.as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                    PIPE_TYPE_MESSAGE
                        | PIPE_READMODE_MESSAGE
                        | PIPE_WAIT
                        | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    8192,
                    8192,
                    0,
                    sec.as_ptr(),
                )
            };

            if let Some(server_pipe) = OwnedHandle::new(raw_pipe) {
                notify_watcher();
                run_embedded_broker_loop(
                    server_pipe,
                    connect_ev.raw(),
                    read_ev.raw(),
                    write_ev.raw(),
                    wake_ev,
                    stop_ev,
                    &sid,
                );
                continue;
            }

            let gle = unsafe { GetLastError() };
            let external_detected = gle == ERROR_ACCESS_DENIED
                || gle == ERROR_PIPE_BUSY
                || unsafe { WaitNamedPipeW(pipe_name_w.as_ptr(), 150) != 0 };
            if external_detected {
                if !run_external_controller_session(
                    &pipe_name_w,
                    read_ev.raw(),
                    write_ev.raw(),
                    wake_ev,
                    stop_ev,
                ) {
                    thread::sleep(Duration::from_millis(500));
                }
            } else {
                if lock_state().on_runtime_error(
                    WIRE_ERR_PIPE_UNAVAILABLE,
                    hresult_from_win32(gle),
                    ExclusiveRuntimePhase::FailedOff,
                ) {
                    bump_state_rev();
                    wake_ui();
                }
                sync_release_and_viz_from_state();
                thread::sleep(Duration::from_millis(1_000));
            }
        }
    }

    struct BrokerExitSignal;

    impl Drop for BrokerExitSignal {
        fn drop(&mut self) {
            set_viz_lease_active(false);
            update_release_signal_from_state(true);
            let (lock, cvar) = &*BROKER_EXITED;
            let mut exited = lock.lock().unwrap_or_else(|p| p.into_inner());
            *exited = true;
            cvar.notify_all();
        }
    }

    fn watcher_thread_main() {
        let user_sid = current_user_sid();
        let mut attempts: HashMap<u32, (Instant, u32)> = HashMap::new();
        let mut poll_backoff_ms: u64 = 1_500;
        let mut last_wake_seq: u64 = 0;

        while !STOP_REQUESTED.load(Ordering::Acquire) {
            let (should_watch, buf_ms, allow_res) = {
                let st = lock_state();
                (
                    st.snapshot.desired_enabled
                        && st.snapshot.connected_agent_pid.is_none()
                        && !st.snapshot.external_broker,
                    st.snapshot.hardware_buffer_ms,
                    st.snapshot.allow_resampling,
                )
            };

            let mut found_candidate = false;
            if should_watch {
                match ensure_hook_dll_and_config(true, buf_ms, allow_res, user_sid.as_deref()) {
                    Ok(dll_path) => {
                        let pids = find_verified_agent_pids();
                        attempts.retain(|pid, _| pids.contains(pid));
                        found_candidate = !pids.is_empty();
                        for pid in pids {
                            if STOP_REQUESTED.load(Ordering::Acquire)
                                || !EFFECTIVE_ENABLED.load(Ordering::Acquire)
                            {
                                break;
                            }
                            match is_hook_dll_loaded_in_process(pid) {
                                Some(true) => continue,
                                Some(false) => {}
                                None => {
                                    crate::logger::warn(
                                        "am_exclusive",
                                        &format!(
                                            "Module snapshot unavailable for AMPLibraryAgent pid={pid}; proceeding with direct injection attempt"
                                        ),
                                    );
                                }
                            }
                            if let Some(&(at, tries)) = attempts.get(&pid) {
                                let cooldown_secs = (3u64 << tries.saturating_sub(1).min(3)).min(20);
                                if at.elapsed() < Duration::from_secs(cooldown_secs) {
                                    continue;
                                }
                            }
                            let next_tries = attempts
                                .get(&pid)
                                .map_or(1, |&(_, t)| t.saturating_add(1));
                            attempts.insert(pid, (Instant::now(), next_tries));
                            match inject_hook_dll(pid, &dll_path) {
                                Ok(()) => {
                                    crate::logger::info(
                                        "am_exclusive",
                                        &format!(
                                            "Injected {} into AMPLibraryAgent pid={pid}",
                                            dll_path
                                                .file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("am_exclusive_hook.dll")
                                        ),
                                    );
                                }
                                Err((err_code, hr)) => {
                                    crate::logger::warn(
                                        "am_exclusive",
                                        &format!(
                                            "Failed to inject hook DLL into pid={pid}: err={err_code} hr=0x{:08X}",
                                            hr as u32
                                        ),
                                    );
                                    if lock_state().on_runtime_error(
                                        err_code,
                                        hr,
                                        ExclusiveRuntimePhase::WaitingForAgent,
                                    ) {
                                        bump_state_rev();
                                        wake_ui();
                                    }
                                }
                            }
                        }
                    }
                    Err((err_code, hr)) => {
                        crate::logger::warn(
                            "am_exclusive",
                            &format!(
                                "Failed to prepare hook DLL: err={err_code} hr=0x{:08X}",
                                hr as u32
                            ),
                        );
                        if lock_state().on_runtime_error(
                            err_code,
                            hr,
                            ExclusiveRuntimePhase::FailedOff,
                        ) {
                            bump_state_rev();
                            wake_ui();
                        }
                        sync_release_and_viz_from_state();
                    }
                }
            } else {
                attempts.clear();
                poll_backoff_ms = 1_500;
            }

            let (lock, cvar) = &*WATCHER_WAKE;
            let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
            if STOP_REQUESTED.load(Ordering::Acquire) {
                break;
            }
            if *guard != last_wake_seq {
                last_wake_seq = *guard;
                poll_backoff_ms = 1_500;
                continue;
            }
            if should_watch {
                let wait_ms = if found_candidate { 1_500 } else { poll_backoff_ms };
                let (next_g, wait_res) = cvar
                    .wait_timeout(guard, Duration::from_millis(wait_ms))
                    .unwrap_or_else(|p| p.into_inner());
                if *next_g != last_wake_seq {
                    last_wake_seq = *next_g;
                    poll_backoff_ms = 1_500;
                } else if wait_res.timed_out() && !found_candidate {
                    poll_backoff_ms = (poll_backoff_ms.saturating_mul(2)).min(10_000);
                }
            } else {
                let next_g = cvar.wait(guard).unwrap_or_else(|p| p.into_inner());
                last_wake_seq = *next_g;
                poll_backoff_ms = 1_500;
            }
        }
    }

    fn notify_watcher() {
        let (lock, cvar) = &*WATCHER_WAKE;
        let mut seq = lock.lock().unwrap_or_else(|p| p.into_inner());
        *seq = seq.wrapping_add(1);
        cvar.notify_all();
    }

    pub(super) fn signal_watcher_only() {
        notify_watcher();
    }

    pub(super) fn signal_runtime_wake() {
        let h = WAKE_EVENT_HANDLE.load(Ordering::Acquire) as Handle;
        if !h.is_null() {
            unsafe {
                let _ = SetEvent(h);
            }
        }
        notify_watcher();
    }

    pub(super) fn ensure_runtime_started() {
        if WORKER_STARTED.load(Ordering::Acquire) {
            return;
        }
        let _guard = START_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        if WORKER_STARTED.load(Ordering::Acquire) {
            return;
        }
        STOP_REQUESTED.store(false, Ordering::Release);
        {
            let (lock, _) = &*BROKER_EXITED;
            let mut exited = lock.lock().unwrap_or_else(|p| p.into_inner());
            *exited = false;
        }
        let wake_ev = unsafe { CreateEventW(null(), 1, 0, null()) };
        if wake_ev.is_null() {
            crate::logger::error("am_exclusive", "Failed to create broker wake event");
            return;
        }
        let stop_ev = unsafe { CreateEventW(null(), 1, 0, null()) };
        if stop_ev.is_null() {
            unsafe {
                let _ = CloseHandle(wake_ev);
            }
            crate::logger::error("am_exclusive", "Failed to create broker stop event");
            return;
        }
        WAKE_EVENT_HANDLE.store(wake_ev as usize, Ordering::Release);
        STOP_EVENT_HANDLE.store(stop_ev as usize, Ordering::Release);
        WORKER_STARTED.store(true, Ordering::Release);

        if let Err(err) = thread::Builder::new()
            .name("am-exclusive-broker".to_string())
            .spawn(broker_thread_main)
        {
            crate::logger::error(
                "am_exclusive",
                &format!("Failed to spawn am-exclusive-broker thread: {err}"),
            );
            WORKER_STARTED.store(false, Ordering::Release);
            unsafe {
                let _ = CloseHandle(wake_ev);
                let _ = CloseHandle(stop_ev);
            }
            WAKE_EVENT_HANDLE.store(0, Ordering::Release);
            STOP_EVENT_HANDLE.store(0, Ordering::Release);
            return;
        }

        if let Err(err) = thread::Builder::new()
            .name("am-exclusive-watcher".to_string())
            .spawn(watcher_thread_main)
        {
            crate::logger::warn(
                "am_exclusive",
                &format!("Failed to spawn am-exclusive-watcher thread: {err}"),
            );
        }
    }

    pub(super) fn shutdown_runtime() {
        STOP_REQUESTED.store(true, Ordering::Release);
        let stop_h = STOP_EVENT_HANDLE.load(Ordering::Acquire) as Handle;
        if !stop_h.is_null() {
            unsafe {
                let _ = SetEvent(stop_h);
            }
        }
        signal_runtime_wake();

        let (lock, cvar) = &*BROKER_EXITED;
        let deadline = Instant::now() + Duration::from_millis(350);
        let mut exited = lock.lock().unwrap_or_else(|p| p.into_inner());
        while !*exited {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (next_guard, res) = cvar
                .wait_timeout(exited, deadline.saturating_duration_since(now))
                .unwrap_or_else(|p| p.into_inner());
            exited = next_guard;
            if res.timed_out() {
                break;
            }
        }
        set_viz_lease_active(false);
        update_release_signal_from_state(true);
    }
}

#[cfg(not(target_os = "windows"))]
mod win_runtime {
    use super::*;

    pub(super) fn new_non_zero_guid() -> WireGuid {
        fallback_non_zero_guid()
    }

    pub(super) fn post_wake_message(_hwnd: usize) {}

    pub(super) fn ensure_runtime_started() {}

    pub(super) fn signal_watcher_only() {}

    pub(super) fn signal_runtime_wake() {}

    pub(super) fn shutdown_runtime() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn wire_ipc_message_size_and_offsets_match_cpp_protocol_2_2() {
        assert_eq!(size_of::<WireGuid>(), 16);
        assert_eq!(size_of::<WireFileTime>(), 8);
        assert_eq!(size_of::<WireIpcMessage>(), 1680);

        assert_eq!(offset_of!(WireIpcMessage, magic), 0);
        assert_eq!(offset_of!(WireIpcMessage, major), 4);
        assert_eq!(offset_of!(WireIpcMessage, minor), 6);
        assert_eq!(offset_of!(WireIpcMessage, msg_type), 8);
        assert_eq!(offset_of!(WireIpcMessage, role), 10);
        assert_eq!(offset_of!(WireIpcMessage, bytes), 12);
        assert_eq!(offset_of!(WireIpcMessage, request_id), 16);
        assert_eq!(offset_of!(WireIpcMessage, timestamp_utc), 32);
        assert_eq!(offset_of!(WireIpcMessage, sender_pid), 40);
        assert_eq!(offset_of!(WireIpcMessage, ui_pid), 44);
        assert_eq!(offset_of!(WireIpcMessage, agent_pid), 48);
        assert_eq!(offset_of!(WireIpcMessage, generation), 52);
        assert_eq!(offset_of!(WireIpcMessage, state), 60);
        assert_eq!(offset_of!(WireIpcMessage, error), 62);
        assert_eq!(offset_of!(WireIpcMessage, hresult), 64);
        assert_eq!(offset_of!(WireIpcMessage, hardware_buffer_ms), 68);
        assert_eq!(offset_of!(WireIpcMessage, enabled_intent), 72);
        assert_eq!(offset_of!(WireIpcMessage, allow_resampling), 73);
        assert_eq!(offset_of!(WireIpcMessage, output_override_16), 74);
        assert_eq!(offset_of!(WireIpcMessage, output_override_24), 75);
        assert_eq!(offset_of!(WireIpcMessage, active_sample_rate), 76);
        assert_eq!(offset_of!(WireIpcMessage, endpoint_id), 80);
        assert_eq!(offset_of!(WireIpcMessage, endpoint_name), 592);
        assert_eq!(offset_of!(WireIpcMessage, format), 848);
        assert_eq!(offset_of!(WireIpcMessage, detail), 1168);

        let mut msg = WireIpcMessage::new(
            WIRE_MSG_STATUS_CHANGED,
            WIRE_ROLE_BROKER,
            4242,
            fallback_non_zero_guid(),
        );
        msg.generation = 0x1122_3344_5566_7788;
        msg.set_format("24-bit / 192 kHz");
        msg.set_detail("native");
        assert!(msg.is_valid());

        let roundtrip = WireIpcMessage::from_bytes(msg.as_bytes());
        assert!(roundtrip.is_valid());
        let rt_gen = roundtrip.generation;
        assert_eq!(rt_gen, 0x1122_3344_5566_7788);
        assert_eq!(roundtrip.decode_format(), "24-bit / 192 kHz");
        assert_eq!(roundtrip.decode_detail(), "native");
    }

    #[test]
    fn utf16_fixed_buf_roundtrip_truncates_cleanly_without_splitting_surrogates() {
        let simple = encode_utf16_fixed_buf::<16>("24-bit/96kHz");
        assert_eq!(decode_utf16_fixed_buf(&simple), "24-bit/96kHz");
        assert_eq!(simple[12], 0);

        // Buffer of 4 u16s holds at most 3 code units + NUL. "ab🎵" needs 2 + 2 = 4 units,
        // so the surrogate pair for 🎵 must NOT be split.
        let truncated = encode_utf16_fixed_buf::<4>("ab🎵");
        assert_eq!(decode_utf16_fixed_buf(&truncated), "ab");
        assert_eq!(truncated[2], 0);
        assert_eq!(truncated[3], 0);

        // Exact fit for 1 BMP + 1 surrogate pair + NUL = 4 u16s.
        let exact = encode_utf16_fixed_buf::<4>("a🎵");
        assert_eq!(decode_utf16_fixed_buf(&exact), "a🎵");
        assert_eq!(exact[3], 0);

        // Decode stops at embedded NUL.
        let with_nul = [b'o' as u16, b'k' as u16, 0, b'x' as u16];
        assert_eq!(decode_utf16_fixed_buf(&with_nul), "ok");
    }

    #[test]
    fn format_transport_intent_detail_matches_hook_dll_actions() {
        assert_eq!(
            format_transport_intent_detail(ExclusiveTransportEvent::PlayPause),
            "play_pause"
        );
        assert_eq!(
            format_transport_intent_detail(ExclusiveTransportEvent::PlaybackUnavailable),
            "playback_unavailable"
        );
        assert_eq!(
            format_transport_intent_detail(ExclusiveTransportEvent::PlaybackState {
                playing: true,
                queue_item: 12345,
            }),
            "playback_playing:12345"
        );
        assert_eq!(
            format_transport_intent_detail(ExclusiveTransportEvent::PlaybackState {
                playing: false,
                queue_item: 0,
            }),
            "playback_paused:0"
        );
        assert_eq!(
            format_transport_intent_detail(ExclusiveTransportEvent::SelectionArm),
            "selection_arm"
        );
        assert_eq!(
            format_transport_intent_detail(ExclusiveTransportEvent::SkipArm),
            "skip_arm"
        );
        assert_eq!(
            format_transport_intent_detail(ExclusiveTransportEvent::Skip),
            "skip"
        );
        assert_eq!(
            format_transport_intent_detail(ExclusiveTransportEvent::SeekBegin),
            "seek_begin"
        );
        assert_eq!(
            format_transport_intent_detail(ExclusiveTransportEvent::SeekCommit),
            "seek_commit"
        );
    }

    #[test]
    fn localize_error_category_formats_categories_and_negative_hresults() {
        assert_eq!(localize_error_category(WIRE_ERR_NONE, 0), "");

        let in_use = localize_error_category(WIRE_ERR_DEVICE_IN_USE, 0x8889_000Au32 as i32);
        assert!(in_use.contains("已被其他程序独占"));
        assert!(!in_use.contains("0x"), "known HRESULT should not expose a bare code: {in_use}");

        let not_allowed =
            localize_error_category(WIRE_ERR_EXCLUSIVE_NOT_ALLOWED, 0x8889_000Eu32 as i32);
        assert!(not_allowed.contains("声音设置"));
        assert!(!not_allowed.contains("0x"));
        let generic = localize_error_category(WIRE_ERR_INITIALIZE_FAILED, 0x8889_000Au32 as i32);
        assert!(generic.contains("已被其他程序独占"));
        let unknown = localize_error_category(WIRE_ERR_NONE, 0x8000_4005u32 as i32);
        assert!(unknown.contains("独占输出失败"));
        assert!(unknown.contains("0x80004005"));
        assert_ne!(unknown, "0x80004005");

        let bp = localize_error_category(WIRE_ERR_BIT_PERFECT_FORMAT_UNAVAILABLE, 0);
        assert!(bp.contains("允许兼容转换"));
        assert!(!bp.contains("0x"));

        for code in 1..=WIRE_ERR_ENDPOINT_DRAIN_TIMEOUT {
            let text = localize_error_category(code, 0);
            assert!(!text.is_empty(), "missing localization for error code {code}");
        }
    }

    #[test]
    fn broker_state_machine_enforces_intent_token_and_transitions_cleanly() {
        let mut sm = ExclusiveStateMachine::new();
        let tok1 = WireGuid {
            data1: 1,
            data2: 2,
            data3: 3,
            data4: [1, 2, 3, 4, 5, 6, 7, 8],
        };
        let tok2 = WireGuid {
            data1: 9,
            data2: 8,
            data3: 7,
            data4: [8, 7, 6, 5, 4, 3, 2, 1],
        };

        // Enable exclusive mode -> WaitingForAgent.
        let diff = sm.apply_config(true, 150, true, tok1, false);
        assert!(diff.enabled_changed && diff.buffer_changed && diff.resampling_changed);
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::WaitingForAgent);
        assert_eq!(sm.snapshot().hardware_buffer_ms, 100);
        assert!(sm.snapshot().allow_resampling);

        // Agent connects -> WaitingForStream, broker pushes StatusChanged with token.
        sm.on_agent_connected(7777, tok1);
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::WaitingForStream);
        assert_eq!(sm.snapshot().connected_agent_pid, Some(7777));
        let status_msg = sm.build_broker_status_message(1000);
        let st_gen = status_msg.generation;
        let st_tok = status_msg.request_id;
        assert_eq!(st_gen, 1);
        assert_eq!(st_tok, tok1);
        assert_eq!(status_msg.enabled_intent, 1);
        assert_eq!(status_msg.allow_resampling, 1);

        // Stale Agent event with wrong intent token is strictly ignored!
        let mut stale = WireIpcMessage::new(WIRE_MSG_STATUS_CHANGED, WIRE_ROLE_AGENT, 7777, tok2);
        stale.state = WIRE_STATE_ACTIVE;
        stale.set_format("16-bit / 44.1 kHz");
        assert!(!sm.on_agent_message(&stale));
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::WaitingForStream);

        // Matching Agent StatusChanged(Active) updates phase, format, and detail.
        let mut active = WireIpcMessage::new(WIRE_MSG_STATUS_CHANGED, WIRE_ROLE_AGENT, 7777, tok1);
        active.state = WIRE_STATE_ACTIVE;
        active.set_format("24-bit / 192 kHz");
        active.set_detail("native");
        assert!(sm.on_agent_message(&active));
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::Active);
        assert_eq!(sm.snapshot().format_text, "24-bit / 192 kHz");
        assert_eq!(sm.snapshot().mode_detail, "native");
        assert_eq!(sm.snapshot().last_error_code, WIRE_ERR_NONE);

        // Matching AttemptFailed records error and keeps intent armed in WaitingForStream.
        let mut fail = WireIpcMessage::new(WIRE_MSG_ATTEMPT_FAILED, WIRE_ROLE_AGENT, 7777, tok1);
        fail.state = WIRE_STATE_WAITING_FOR_STREAM;
        fail.error = WIRE_ERR_DEVICE_IN_USE;
        fail.hresult = 0x8889_000Au32 as i32;
        assert!(sm.on_agent_message(&fail));
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::WaitingForStream);
        assert_eq!(sm.snapshot().last_error_code, WIRE_ERR_DEVICE_IN_USE);
        assert!(sm.snapshot().last_error_text.contains("已被其他程序独占"));
        assert!(!sm.snapshot().last_error_text.contains("0x"));

        // Disable rotates intent token -> DisablePending, old tok1 Active is ignored!
        sm.apply_config(false, 20, false, tok2, false);
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::DisablePending);
        assert!(!sm.on_agent_message(&active));
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::DisablePending);

        // Agent echoes Disabled(Off) with rotated tok2 -> settles cleanly to Off.
        let mut disabled = WireIpcMessage::new(WIRE_MSG_STATUS_CHANGED, WIRE_ROLE_AGENT, 7777, tok2);
        disabled.state = WIRE_STATE_OFF;
        assert!(sm.on_agent_message(&disabled));
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::Off);
    }

    #[test]
    fn external_broker_mode_filters_stale_generations() {
        let mut sm = ExclusiveStateMachine::new();
        sm.apply_config(true, 20, false, fallback_non_zero_guid(), false);
        assert!(sm.on_external_broker_connected());
        assert!(sm.snapshot().external_broker);

        let mut newer = WireIpcMessage::new(
            WIRE_MSG_STATUS_CHANGED,
            WIRE_ROLE_BROKER,
            500,
            fallback_non_zero_guid(),
        );
        newer.generation = 10;
        newer.agent_pid = 8888;
        newer.state = WIRE_STATE_ACTIVE;
        newer.set_format("24-bit / 96 kHz");
        newer.set_detail("native");
        assert!(sm.on_external_broker_message(&newer));
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::Active);
        assert_eq!(sm.snapshot().connected_agent_pid, Some(8888));
        assert_eq!(sm.snapshot().format_text, "24-bit / 96 kHz");

        // Stale generation 9 must be rejected!
        let mut stale = WireIpcMessage::new(
            WIRE_MSG_STATUS_CHANGED,
            WIRE_ROLE_BROKER,
            500,
            fallback_non_zero_guid(),
        );
        stale.generation = 9;
        stale.state = WIRE_STATE_PROBING;
        assert!(!sm.on_external_broker_message(&stale));
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::Active);
        assert_eq!(sm.snapshot().format_text, "24-bit / 96 kHz");
    }

    #[test]
    fn transport_intent_epoch_pairing_matches_audio_core_runtime_contract() {
        let mut sm = ExclusiveStateMachine::new();

        // SelectionArm + Skip share identical epoch.
        let sel_arm = sm.allocate_transport_generation(ExclusiveTransportEvent::SelectionArm);
        let sel_skip = sm.allocate_transport_generation(ExclusiveTransportEvent::Skip);
        assert!(sel_arm > 0);
        assert_eq!(sel_arm, sel_skip);

        // SkipArm + Skip share identical epoch strictly > previous.
        let skip_arm = sm.allocate_transport_generation(ExclusiveTransportEvent::SkipArm);
        let skip_commit = sm.allocate_transport_generation(ExclusiveTransportEvent::Skip);
        assert!(skip_arm > sel_arm);
        assert_eq!(skip_arm, skip_commit);

        // SeekBegin + intervening PlaybackState + SeekCommit preserves seek epoch while
        // PlaybackState advances monotonically.
        let seek_begin = sm.allocate_transport_generation(ExclusiveTransportEvent::SeekBegin);
        let pb_state = sm.allocate_transport_generation(ExclusiveTransportEvent::PlaybackState {
            playing: true,
            queue_item: 42,
        });
        let seek_commit = sm.allocate_transport_generation(ExclusiveTransportEvent::SeekCommit);
        assert!(seek_begin > skip_arm);
        assert!(pb_state > seek_begin);
        assert_eq!(seek_commit, seek_begin);

        // Standalone PlayPause and PlaybackState stay strictly monotonic.
        let pp = sm.allocate_transport_generation(ExclusiveTransportEvent::PlayPause);
        let pb2 = sm.allocate_transport_generation(ExclusiveTransportEvent::PlaybackState {
            playing: false,
            queue_item: 42,
        });
        assert!(pp > pb_state);
        assert!(pb2 > pp);
    }

    #[test]
    fn verified_apple_music_agent_path_checks_installed_roots_and_rejects_spoofs() {
        let roots = vec![
            r"C:\Program Files\WindowsApps\AppleInc.AppleMusicWin_1.1792.39942.0_x64__nzyj5cx40ttqa"
                .to_string(),
        ];
        let pf = vec![r"C:\Program Files".to_string()];

        assert!(is_verified_apple_music_agent_path(
            r"C:\Program Files\WindowsApps\AppleInc.AppleMusicWin_1.1792.39942.0_x64__nzyj5cx40ttqa\AMPLibraryAgent.exe",
            &roots,
            &pf
        ));
        assert!(is_verified_apple_music_agent_path(
            r"\\?\C:\Program Files\WindowsApps\AppleInc.AppleMusicWin_1.1792.39942.0_x64__nzyj5cx40ttqa\AMPLibraryAgent.exe",
            &roots,
            &pf
        ));
        // Wrong binary name in real package.
        assert!(!is_verified_apple_music_agent_path(
            r"C:\Program Files\WindowsApps\AppleInc.AppleMusicWin_1.1792.39942.0_x64__nzyj5cx40ttqa\AppleMusic.exe",
            &roots,
            &pf
        ));
        // Spoofed directory outside installed package root.
        assert!(!is_verified_apple_music_agent_path(
            r"C:\Temp\WindowsApps\AppleInc.AppleMusicWin_1.0\AMPLibraryAgent.exe",
            &roots,
            &pf
        ));
        assert!(!is_verified_apple_music_agent_path(
            r"C:\Temp\WindowsApps\AppleInc.AppleMusicWin_1.0\AMPLibraryAgent.exe",
            &[],
            &pf
        ));
        // Path traversal rejected.
        assert!(!is_verified_apple_music_agent_path(
            r"C:\Program Files\WindowsApps\AppleInc.AppleMusicWin_1.0\..\evil\AMPLibraryAgent.exe",
            &[],
            &pf
        ));
        // Fallback succeeds only under real ProgramFiles\WindowsApps\AppleInc.AppleMusicWin_*.
        assert!(is_verified_apple_music_agent_path(
            r"C:\Program Files\WindowsApps\AppleInc.AppleMusicWin_1.1792.39942.0_x64__nzyj5cx40ttqa\AMPLibraryAgent.exe",
            &[],
            &pf
        ));
    }

    #[test]
    fn ini_rendering_matches_expected_schema() {
        assert_eq!(
            render_exclusive_ini(true, 20, false),
            "[mod]\nmode=exclusive\nperiod_100ns=200000\nallow_resampling=0\n"
        );
        assert_eq!(
            render_exclusive_ini(false, 0, true),
            "[mod]\nmode=probe\nperiod_100ns=10000\nallow_resampling=1\n"
        );
        assert_eq!(
            render_exclusive_ini(true, 999, true),
            "[mod]\nmode=exclusive\nperiod_100ns=1000000\nallow_resampling=1\n"
        );
    }

    #[test]
    fn test_sandbox_sync_config_and_notify_never_spawn_os_runtime() {
        let _guard = crate::paths::ScopedTestDataDir::temp_unique("am_exclusive");
        assert!(crate::paths::is_test_sandbox());

        sync_config(true, true, 30, true);
        assert!(!WORKER_STARTED.load(Ordering::Acquire));
        let snap = status_snapshot();
        assert!(snap.desired_enabled);
        assert_eq!(snap.hardware_buffer_ms, 30);
        assert!(snap.allow_resampling);
        assert_eq!(snap.phase, ExclusiveRuntimePhase::WaitingForAgent);

        // Non-AM-Native backend disables effective exclusive intent cleanly.
        sync_config(true, false, 30, true);
        let snap2 = status_snapshot();
        assert!(!snap2.desired_enabled);
        assert_eq!(snap2.phase, ExclusiveRuntimePhase::Off);

        // notify_transport & shutdown are safe no-ops in sandbox.
        notify_transport(ExclusiveTransportEvent::PlayPause);
        shutdown();
        assert!(!WORKER_STARTED.load(Ordering::Acquire));
        assert_eq!(status_snapshot().phase, ExclusiveRuntimePhase::Off);
    }

    #[test]
    fn recoverable_attempt_failed_schedules_bounded_rearm_and_track_change_rearms_immediately() {
        let mut sm = ExclusiveStateMachine::new();
        let tok1 = WireGuid { data1: 11, data2: 1, data3: 1, data4: [1; 8] };
        let tok2 = WireGuid { data1: 22, data2: 2, data3: 2, data4: [2; 8] };
        let tok3 = WireGuid { data1: 33, data2: 3, data3: 3, data4: [3; 8] };
        let tok4 = WireGuid { data1: 44, data2: 4, data3: 4, data4: [4; 8] };
        let t0 = Instant::now();

        sm.apply_config(true, 20, false, tok1, false);
        sm.on_agent_connected(9001, tok1);
        let _ = sm.build_broker_status_message(100);

        // Recoverable error (`DEVICE_IN_USE`) schedules a re-arm after 800ms.
        let mut fail = WireIpcMessage::new(WIRE_MSG_ATTEMPT_FAILED, WIRE_ROLE_AGENT, 9001, tok1);
        fail.state = WIRE_STATE_FAILED_OFF;
        fail.error = WIRE_ERR_DEVICE_IN_USE;
        fail.hresult = 0x8889_000Au32 as i32;
        assert!(sm.on_agent_message_at(&fail, t0));
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::FailedOff);
        assert!(sm.rearm_at.is_some());
        assert!(!sm.trigger_rearm_if_due(t0 + Duration::from_millis(200), tok2));
        assert!(sm.trigger_rearm_if_due(t0 + Duration::from_millis(900), tok2));
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::WaitingForStream);
        assert!(sm.config_dirty_for_agent);
        let rearm_msg = sm.build_broker_status_message(100);
        let rearm_tok = rearm_msg.request_id;
        assert_eq!(rearm_tok, tok2);

        // Format error (`BIT_PERFECT_FORMAT_UNAVAILABLE`) does NOT spin-retry on same track,
        // but switching to the next track (`Skip`) or enabling `allow_resampling` re-arms immediately.
        let mut fmt_fail = WireIpcMessage::new(WIRE_MSG_ATTEMPT_FAILED, WIRE_ROLE_AGENT, 9001, tok2);
        fmt_fail.state = WIRE_STATE_FAILED_OFF;
        fmt_fail.error = WIRE_ERR_BIT_PERFECT_FORMAT_UNAVAILABLE;
        assert!(sm.on_agent_message_at(&fmt_fail, t0 + Duration::from_secs(1)));
        assert!(sm.rearm_at.is_none(), "format mismatch must not spin-retry same track");

        sm.enqueue_transport(ExclusiveTransportEvent::Skip, tok3);
        assert!(sm.config_dirty_for_agent, "track skip must re-arm Agent");
        assert_eq!(sm.snapshot().phase, ExclusiveRuntimePhase::WaitingForStream);
        assert_eq!(sm.snapshot().last_error_code, WIRE_ERR_NONE);
        let skip_msg = sm.build_broker_status_message(100);
        let skip_tok = skip_msg.request_id;
        assert_eq!(skip_tok, tok3);

        // Non-recoverable policy error (`EXCLUSIVE_NOT_ALLOWED`) must never auto-rearm.
        let mut policy_fail = WireIpcMessage::new(WIRE_MSG_ATTEMPT_FAILED, WIRE_ROLE_AGENT, 9001, tok3);
        policy_fail.state = WIRE_STATE_FAILED_OFF;
        policy_fail.error = WIRE_ERR_EXCLUSIVE_NOT_ALLOWED;
        assert!(sm.on_agent_message_at(&policy_fail, t0 + Duration::from_secs(2)));
        assert!(sm.rearm_at.is_none());
        sm.enqueue_transport(ExclusiveTransportEvent::Skip, tok4);
        assert!(!sm.config_dirty_for_agent, "policy error must not auto-rearm on skip");
    }

    #[test]
    fn pipe_sddl_and_hashed_hook_dll_naming_are_valid() {
        let sddl = pipe_sddl_for_user_sid("S-1-5-21-100-200-300-1001");
        assert!(sddl.contains("(A;;GRGW;;;AC)"));
        assert!(sddl.contains("S:(ML;;NW;;;ME)"));
        #[cfg(target_os = "windows")]
        {
            assert!(
                win_runtime::PipeSecurity::for_current_user_sid("S-1-5-21-100-200-300-1001")
                    .is_some(),
                "Windows ConvertStringSecurityDescriptorToSecurityDescriptorW must accept SDDL"
            );
            let hashed = hashed_hook_dll_filename(b"dummy-dll-payload");
            assert!(hashed.starts_with("am_exclusive_hook_") && hashed.ends_with(".dll"));
            let wide: Vec<u16> = hashed.encode_utf16().chain(std::iter::once(0)).collect();
            assert!(win_runtime::is_hook_dll_module_name(&wide));
            let legacy: Vec<u16> = "AM_EXCLUSIVE_HOOK.DLL"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            assert!(win_runtime::is_hook_dll_module_name(&legacy));
            let other: Vec<u16> = "kernel32.dll"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            assert!(!win_runtime::is_hook_dll_module_name(&other));
        }
    }
}
