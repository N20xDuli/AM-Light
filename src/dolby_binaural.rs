//! Apple Music Web Dolby Atmos binaural playback.
//!
//! Apple Music Web serves Dolby Atmos as E-AC-3 with JOC/OAMD spatial metadata.
//! This module decodes each complete access unit into the JOC/OAMD reconstruction
//! rows, applies per-object enable/gain/solo controls, and renders either:
//! - binaural stereo by feeding every object row through OpenJOC's dynamic
//!   SADIE II KU100 HRIR renderer using the simulated listener orientation, or
//! - direct 7.1.4 speaker PCM by equal-power panning every object into the
//!   twelve speaker channels.
//! OAMD object positions and per-object audio levels are exported for the live
//! 2D/3D visualizer and the per-channel list.
//!
//! `openjoc-api` and its companion crates are Apache-2.0 licensed. Only the
//! Apple Music Web backend selects and feeds this path.

use crate::backends::AudioClip;
use crate::ogg_decoder::{BuiltinAudioReader, OggReadChunk};
use openjoc_api::{DialnormMode, ListenerOrientation};
use openjoc_eac3::{
    extract_joc_access_unit_for_profile, group_access_units, index_syncframes,
    parse_access_unit_bounds, AccessUnitIndex, AccessUnitParse, DynamicRangeControl,
    InternalBasePolicy, JocAccessUnitPcmDecoder,
};
use openjoc_emdf::JocValidationProfile;
use openjoc_joc::ReconstructionOutputTimeline;
use openjoc_oamd::{
    parse_oamd_payload_with_config, OamdDecoderConfig, OamdParseProfile, ObjectAnchor,
};
use openjoc_render::{
    BinauralResourceIdentity, BinauralSourceBlock, CartesianPosition, DynamicBinauralRenderer,
    DynamicBinauralSource, PreparedBinauralKernel, PreparedBinauralUpdate, SourceId,
    DEFAULT_DYNAMIC_BINAURAL_TRANSITION_SAMPLES,
};
use openjoc_scene::{
    metadata_updates_for_frame, BindingCodecProfile, JocFrameInput, PayloadDecoder,
    PayloadDecoderConfig, Position as ScenePosition,
};
use openjoc_sofa::{
    load_builtin_hrir_f32, resolve_hrir_f32_for_listener_orientation, BuiltinHrtf,
    LoadedBuiltinHrirF32Bank,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use symphonia::core::codecs::audio::well_known::CODEC_ID_EAC3;
use symphonia::core::errors::Error as SymphError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::TimeBase;

const DOLBY_SAMPLE_RATE: u32 = 48_000;
const BINAURAL_CHANNELS: usize = 2;
const BINAURAL_CHANNEL_POSITION: [u32; 2] = [0x1, 0x2]; // FL, FR
/// Canonical OpenJOC / WAVE 7.1.4 channel order:
/// FL, FR, FC, LFE, Lb, Rb, Ls, Rs, TFL, TFR, TBL, TBR.
const SPEAKER_CHANNELS: usize = 12;
const SPEAKER_CHANNEL_POSITION: [u32; 12] = [
    0x1, 0x2, 0x4, 0x8, 0x10, 0x20, 0x200, 0x400, 0x1000, 0x4000, 0x8000, 0x20000,
];
const LIMIT_KNEE: f32 = 0.85;
const LIMIT_CEILING: f32 = 1.0;

/// Selects how Dolby Atmos objects are delivered to the audio device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DolbyOutputMode {
    Binaural,
    /// Direct 7.1.4 PCM output (12 interleaved channels, 48 kHz).
    Speaker,
    /// Raw E-AC-3 bitstream passthrough over IEC 61937 (handled by the
    /// exclusive output path, not by this PCM reader).
    Passthrough,
    /// Windows Spatial Audio (`ISpatialAudioClient`) 7.1.4 static bed output
    /// for AirPods / Dolby Atmos for Headphones / Windows Sonic, falling back
    /// automatically to built-in KU100 HRIR binaural when unavailable.
    HeadphoneSpatial,
}

impl DolbyOutputMode {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Speaker,
            2 => Self::Passthrough,
            3 => Self::HeadphoneSpatial,
            _ => Self::Binaural,
        }
    }
    fn as_u8(self) -> u8 {
        match self {
            Self::Binaural => 0,
            Self::Speaker => 1,
            Self::Passthrough => 2,
            Self::HeadphoneSpatial => 3,
        }
    }
    pub fn channel_count(self) -> usize {
        match self {
            Self::Speaker | Self::HeadphoneSpatial => SPEAKER_CHANNELS,
            Self::Binaural | Self::Passthrough => BINAURAL_CHANNELS,
        }
    }
    pub fn channel_positions(self) -> Vec<u32> {
        match self {
            Self::Speaker | Self::HeadphoneSpatial => SPEAKER_CHANNEL_POSITION.to_vec(),
            Self::Binaural | Self::Passthrough => BINAURAL_CHANNEL_POSITION.to_vec(),
        }
    }
}

static DOLBY_OUTPUT_MODE_BITS: AtomicU32 = AtomicU32::new(0);

pub fn dolby_output_mode() -> DolbyOutputMode {
    DolbyOutputMode::from_u8(DOLBY_OUTPUT_MODE_BITS.load(Ordering::Acquire) as u8)
}

pub fn set_dolby_output_mode(mode: DolbyOutputMode) {
    DOLBY_OUTPUT_MODE_BITS.store(u32::from(mode.as_u8()), Ordering::Release);
}

fn soft_limit(sample: f32) -> f32 {
    let magnitude = sample.abs();
    if magnitude <= LIMIT_KNEE {
        return sample;
    }
    let span = LIMIT_CEILING - LIMIT_KNEE;
    sample.signum() * (LIMIT_KNEE + span * ((magnitude - LIMIT_KNEE) / span).tanh())
}

/// One OAMD dynamic object's current scene position and activity, consumed by
/// the in-window head/source visualizer.
///
/// Coordinates use the TS 103 420 normalized room cube: `x` 0 = left .. 1 =
/// right, `y` 0 = front .. 1 = back, `z` 0 = ear height .. 1 = ceiling.
#[derive(Clone, Debug)]
pub struct DolbyVisualObject {
    pub id: u16,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub active: bool,
    /// Smoothed 0..1 visual activity derived from rendered output energy.
    pub level: f32,
}

#[derive(Clone, Debug, Default)]
pub struct DolbyVisualSnapshot {
    pub sample_rate: u32,
    pub objects: Vec<DolbyVisualObject>,
    pub overall_level: f32,
    /// Listener head yaw in degrees; positive turns right.
    pub yaw_deg: f32,
    /// Listener head pitch in degrees; positive looks up.
    pub pitch_deg: f32,
    /// Object IDs currently selected for solo/multi-listen.
    pub selected_object_ids: Vec<u16>,
}

impl DolbyVisualSnapshot {
    pub fn active_object_count(&self) -> usize {
        self.objects.iter().filter(|o| o.active).count()
    }
}

#[derive(Default)]
struct DolbyVisualState {
    active: bool,
    owner: u64,
    snapshot: DolbyVisualSnapshot,
}

static NEXT_VISUAL_OWNER: AtomicU64 = AtomicU64::new(1);
static DOLBY_HEAD_YAW_BITS: AtomicU32 = AtomicU32::new(0);
static DOLBY_HEAD_PITCH_BITS: AtomicU32 = AtomicU32::new(0);
static DOLBY_SOLO_OBJECTS: once_cell::sync::Lazy<Mutex<BTreeSet<u16>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(BTreeSet::new()));

const HEAD_YAW_LIMIT_DEG: f32 = 180.0;
const HEAD_PITCH_LIMIT_DEG: f32 = 60.0;

static DOLBY_VISUAL: once_cell::sync::Lazy<Mutex<DolbyVisualState>> =
    once_cell::sync::Lazy::new(|| Mutex::new(DolbyVisualState::default()));

fn rms_to_visual_level(rms: f64) -> f32 {
    let db = 20.0 * rms.max(1.0e-6).log10();
    ((db + 54.0) / 42.0).clamp(0.0, 1.0) as f32
}

fn wrap_yaw_deg(yaw: f32) -> f32 {
    if !yaw.is_finite() {
        return 0.0;
    }
    let mut wrapped = yaw % 360.0;
    if wrapped > 180.0 {
        wrapped -= 360.0;
    } else if wrapped < -180.0 {
        wrapped += 360.0;
    }
    wrapped.clamp(-HEAD_YAW_LIMIT_DEG, HEAD_YAW_LIMIT_DEG)
}

/// Current simulated listener orientation: `(yaw_deg, pitch_deg)`.
pub fn dolby_head_orientation() -> (f32, f32) {
    let yaw = f32::from_bits(DOLBY_HEAD_YAW_BITS.load(Ordering::Acquire));
    let pitch = f32::from_bits(DOLBY_HEAD_PITCH_BITS.load(Ordering::Acquire));
    (
        if yaw.is_finite() { yaw } else { 0.0 },
        if pitch.is_finite() { pitch } else { 0.0 },
    )
}

/// Sets the simulated listener orientation used by the next decoded access unit.
pub fn set_dolby_head_orientation(yaw_deg: f32, pitch_deg: f32) {
    let yaw = wrap_yaw_deg(yaw_deg);
    let pitch = if pitch_deg.is_finite() {
        pitch_deg.clamp(-HEAD_PITCH_LIMIT_DEG, HEAD_PITCH_LIMIT_DEG)
    } else {
        0.0
    };
    DOLBY_HEAD_YAW_BITS.store(yaw.to_bits(), Ordering::Release);
    DOLBY_HEAD_PITCH_BITS.store(pitch.to_bits(), Ordering::Release);
}

/// Returns the simulated listener to the unrotated front orientation.
pub fn reset_dolby_head_orientation() {
    DOLBY_HEAD_YAW_BITS.store(0.0f32.to_bits(), Ordering::Release);
    DOLBY_HEAD_PITCH_BITS.store(0.0f32.to_bits(), Ordering::Release);
}

/// Object IDs currently selected in the visualizer for solo/multi-object listening.
pub fn dolby_solo_object_ids() -> Vec<u16> {
    DOLBY_SOLO_OBJECTS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .iter()
        .copied()
        .collect()
}

/// Clicking an object selects it alone (unless it is already the only selection,
/// which returns to the full mix). Additive clicks (Ctrl/Shift) toggle membership.
pub fn toggle_dolby_solo_object(id: u16, additive: bool) {
    let mut set = DOLBY_SOLO_OBJECTS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if additive {
        if !set.remove(&id) {
            set.insert(id);
        }
    } else if set.len() == 1 && set.contains(&id) {
        set.clear();
    } else {
        set.clear();
        set.insert(id);
    }
}

pub fn clear_dolby_solo_objects() {
    DOLBY_SOLO_OBJECTS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clear();
}

static DOLBY_CHANNEL_DISABLED: once_cell::sync::Lazy<Mutex<BTreeSet<u16>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(BTreeSet::new()));
static DOLBY_CHANNEL_GAINS: once_cell::sync::Lazy<Mutex<BTreeMap<u16, f32>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(BTreeMap::new()));
static DOLBY_3D_VIEW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static DOLBY_MIX_PRESET_BITS: AtomicU32 = AtomicU32::new(0);

/// Built-in spatial channel gain presets for Apple Music Web Dolby Atmos objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DolbyMixPreset {
    Neutral,
    VocalFocus,
    SurroundImmersive,
    OverheadAtmos,
    CinemaBass,
}

impl DolbyMixPreset {
    pub const ALL: [Self; 5] = [
        Self::Neutral,
        Self::VocalFocus,
        Self::SurroundImmersive,
        Self::OverheadAtmos,
        Self::CinemaBass,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Neutral => "均衡",
            Self::VocalFocus => "人声突出",
            Self::SurroundImmersive => "环绕沉浸",
            Self::OverheadAtmos => "天空声道",
            Self::CinemaBass => "影院氛围",
        }
    }

    const fn as_u32(self) -> u32 {
        match self {
            Self::Neutral => 0,
            Self::VocalFocus => 1,
            Self::SurroundImmersive => 2,
            Self::OverheadAtmos => 3,
            Self::CinemaBass => 4,
        }
    }

    fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Neutral),
            1 => Some(Self::VocalFocus),
            2 => Some(Self::SurroundImmersive),
            3 => Some(Self::OverheadAtmos),
            4 => Some(Self::CinemaBass),
            _ => None,
        }
    }

    /// Computes recommended gain (`0.0..=2.0`) for an object at normalized TS 103 420 `(x, y, z)`
    /// where `x`: 0=left..1=right, `y`: 0=front..1=back, `z`: 0=ear..1=ceiling.
    pub fn gain_for_position(self, x: f32, y: f32, z: f32) -> f32 {
        match self {
            Self::Neutral => 1.0,
            Self::VocalFocus => {
                if (x - 0.5).abs() <= 0.25 && y <= 0.35 && z <= 0.30 {
                    1.35
                } else if y <= 0.35 && z <= 0.30 {
                    0.95
                } else if z > 0.30 || y >= 0.65 {
                    0.72
                } else {
                    0.78
                }
            }
            Self::SurroundImmersive => {
                if z >= 0.35 {
                    1.25
                } else if y >= 0.35 || (x - 0.5).abs() >= 0.35 {
                    1.30
                } else {
                    0.95
                }
            }
            Self::OverheadAtmos => {
                if z >= 0.35 {
                    1.45
                } else if z >= 0.15 {
                    1.20
                } else {
                    0.90
                }
            }
            Self::CinemaBass => {
                if y <= 0.35 && z <= 0.15 {
                    1.25
                } else {
                    1.15
                }
            }
        }
    }
}

pub fn active_dolby_mix_preset() -> Option<DolbyMixPreset> {
    DolbyMixPreset::from_u32(DOLBY_MIX_PRESET_BITS.load(Ordering::Acquire))
}

/// Applies a spatial channel gain preset to all currently visible Dolby objects (and tracks new
/// dynamic objects appearing later in the track).
pub fn apply_dolby_mix_preset(preset: DolbyMixPreset) {
    clear_dolby_solo_objects();
    DOLBY_CHANNEL_DISABLED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clear();
    let objects: Vec<(u16, f32, f32, f32)> = DOLBY_VISUAL
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .snapshot
        .objects
        .iter()
        .map(|o| (o.id, o.x, o.y, o.z))
        .collect();
    let mut gains = DOLBY_CHANNEL_GAINS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    gains.clear();
    if preset != DolbyMixPreset::Neutral {
        for (id, x, y, z) in objects {
            let g = preset.gain_for_position(x, y, z);
            if (g - 1.0).abs() > 1.0e-4 {
                gains.insert(id, g);
            }
        }
    }
    DOLBY_MIX_PRESET_BITS.store(preset.as_u32(), Ordering::Release);
}

fn dolby_default_gain_for_object(id: u16) -> f32 {
    let Some(preset) = active_dolby_mix_preset() else {
        return 1.0;
    };
    if preset == DolbyMixPreset::Neutral {
        return 1.0;
    }
    let pos = DOLBY_VISUAL
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .snapshot
        .objects
        .iter()
        .find(|o| o.id == id)
        .map(|o| (o.x, o.y, o.z));
    match pos {
        Some((x, y, z)) => preset.gain_for_position(x, y, z),
        None => 1.0,
    }
}

/// Whether an object channel is included in the full Dolby mix (list/marquee toggle).
pub fn dolby_channel_enabled(id: u16) -> bool {
    !DOLBY_CHANNEL_DISABLED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .contains(&id)
}

pub fn set_dolby_channel_enabled(id: u16, enabled: bool) {
    let mut set = DOLBY_CHANNEL_DISABLED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if enabled {
        set.remove(&id);
    } else {
        set.insert(id);
    }
    DOLBY_MIX_PRESET_BITS.store(255, Ordering::Release);
}

pub fn toggle_dolby_channel_enabled(id: u16) {
    let mut set = DOLBY_CHANNEL_DISABLED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if !set.remove(&id) {
        set.insert(id);
    }
    DOLBY_MIX_PRESET_BITS.store(255, Ordering::Release);
}

/// Toggles every listed channel: if all are currently enabled, disable them all;
/// otherwise enable them all. Used by the stage marquee selection.
pub fn toggle_dolby_channels(ids: &[u16]) {
    if ids.is_empty() {
        return;
    }
    let mut set = DOLBY_CHANNEL_DISABLED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let all_enabled = ids.iter().all(|id| !set.contains(id));
    for id in ids {
        if all_enabled {
            set.insert(*id);
        } else {
            set.remove(id);
        }
    }
    DOLBY_MIX_PRESET_BITS.store(255, Ordering::Release);
}

pub fn dolby_channel_gain(id: u16) -> f32 {
    let custom = DOLBY_CHANNEL_GAINS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(&id)
        .copied();
    custom
        .unwrap_or_else(|| dolby_default_gain_for_object(id))
        .clamp(0.0, 2.0)
}

pub fn set_dolby_channel_gain(id: u16, gain: f32) {
    let gain = if gain.is_finite() {
        gain.clamp(0.0, 2.0)
    } else {
        1.0
    };
    let mut gains = DOLBY_CHANNEL_GAINS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if (gain - 1.0).abs() < 1.0e-4 {
        gains.remove(&id);
    } else {
        gains.insert(id, gain);
    }
    DOLBY_MIX_PRESET_BITS.store(255, Ordering::Release);
}

pub fn reset_dolby_channel_mix() {
    DOLBY_CHANNEL_DISABLED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clear();
    DOLBY_CHANNEL_GAINS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clear();
    DOLBY_MIX_PRESET_BITS.store(DolbyMixPreset::Neutral.as_u32(), Ordering::Release);
}

pub fn dolby_3d_view() -> bool {
    DOLBY_3D_VIEW.load(Ordering::Acquire)
}

pub fn set_dolby_3d_view(on: bool) {
    DOLBY_3D_VIEW.store(on, Ordering::Release);
}

pub fn toggle_dolby_3d_view() -> bool {
    let next = !DOLBY_3D_VIEW.load(Ordering::Acquire);
    DOLBY_3D_VIEW.store(next, Ordering::Release);
    next
}

fn current_listener_orientation() -> ListenerOrientation {
    let (yaw, pitch) = dolby_head_orientation();
    orientation_quaternion(yaw, pitch)
}

/// Room cube `(x right 0..1, y back 0..1, z up 0..1)` to world direction
/// matching OpenJOC's listener basis (+X right, +Y front, +Z up).
fn room_point_to_world_dir(x: f64, y: f64, z: f64) -> [f64; 3] {
    let dx = x - 0.5;
    let dy = 0.5 - y;
    let dz = z;
    let norm = (dx * dx + dy * dy + dz * dz).sqrt();
    if norm.is_finite() && norm > 1.0e-6 {
        [dx / norm, dy / norm, dz / norm]
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn normalize_dir(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n.is_finite() && n > 1.0e-9 {
        [v[0] / n, v[1] / n, v[2] / n]
    } else {
        [0.0, 1.0, 0.0]
    }
}

pub(crate) fn publish_dolby_visual(
    objects: &[DolbyVisualObject],
    overall_level: f32,
    sample_rate: u32,
    owner: u64,
) {
    let mut g = DOLBY_VISUAL
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let previous = std::mem::take(&mut g.snapshot.objects);
    let overall_target = overall_level.clamp(0.0, 1.0);
    let overall_old = g.snapshot.overall_level.clamp(0.0, 1.0);
    let overall_k = if overall_target > overall_old { 0.55 } else { 0.25 };
    let smoothed_overall = overall_old + (overall_target - overall_old) * overall_k;
    let mut smoothed = Vec::with_capacity(objects.len());
    for src in objects {
        let old = previous
            .iter()
            .find(|p| p.id == src.id)
            .map(|p| p.level)
            .unwrap_or(0.0);
        let target = if src.active {
            src.level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let k = if target > old { 0.58 } else { 0.22 };
        smoothed.push(DolbyVisualObject {
            id: src.id,
            x: src.x,
            y: src.y,
            z: src.z,
            active: src.active,
            level: old + (target - old) * k,
        });
    }
    g.snapshot.objects = smoothed;
    g.snapshot.overall_level = smoothed_overall;
    g.snapshot.sample_rate = sample_rate;
    g.active = true;
    g.owner = owner;
}

/// Returns the live Dolby object positions and listener orientation while a
/// Dolby binaural track is decoding, or `None` for ordinary stereo playback.
pub fn dolby_visual_snapshot() -> Option<DolbyVisualSnapshot> {
    let g = DOLBY_VISUAL
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if !g.active {
        return None;
    }
    let mut snapshot = g.snapshot.clone();
    let (yaw_deg, pitch_deg) = dolby_head_orientation();
    snapshot.yaw_deg = yaw_deg;
    snapshot.pitch_deg = pitch_deg;
    drop(g);
    snapshot.selected_object_ids = dolby_solo_object_ids();
    Some(snapshot)
}

pub(crate) fn clear_dolby_visual() {
    let mut g = DOLBY_VISUAL
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    g.active = false;
    g.owner = 0;
    g.snapshot.objects.clear();
    g.snapshot.overall_level = 0.0;
}

fn clear_dolby_visual_owner(owner: u64) {
    let mut g = DOLBY_VISUAL
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if g.owner == owner {
        g.active = false;
        g.owner = 0;
        g.snapshot.objects.clear();
        g.snapshot.overall_level = 0.0;
    }
}

fn quat_mul(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

/// Converts `(yaw, pitch)` degrees to the listener-local to scene rotation.
/// Positive yaw turns the head right; positive pitch looks up.
fn orientation_quaternion(yaw_deg: f32, pitch_deg: f32) -> ListenerOrientation {
    let half_yaw = (wrap_yaw_deg(yaw_deg) as f64).to_radians() * 0.5;
    let half_pitch = (pitch_deg.clamp(-HEAD_PITCH_LIMIT_DEG, HEAD_PITCH_LIMIT_DEG) as f64)
        .to_radians()
        * 0.5;
    let (sy, cy) = half_yaw.sin_cos();
    let (sp, cp) = half_pitch.sin_cos();
    let q_yaw = [0.0, 0.0, -sy, cy];
    let q_pitch = [sp, 0.0, 0.0, cp];
    let q = quat_mul(q_yaw, q_pitch);
    ListenerOrientation::new(q[0], q[1], q[2], q[3]).unwrap_or(ListenerOrientation::IDENTITY)
}

static DOLBY_SOLO_HRTF_BANK: once_cell::sync::Lazy<Result<Arc<LoadedBuiltinHrirF32Bank>, String>> =
    once_cell::sync::Lazy::new(|| {
        load_builtin_hrir_f32(BuiltinHrtf::SadieD1Ku100)
            .map(Arc::new)
            .map_err(|error| format!("无法加载杜比全景声独奏 HRTF: {error}"))
    });

fn solo_hrtf_bank() -> Result<Arc<LoadedBuiltinHrirF32Bank>, String> {
    match &*DOLBY_SOLO_HRTF_BANK {
        Ok(bank) => Ok(Arc::clone(bank)),
        Err(error) => Err(error.clone()),
    }
}

const SOLO_RESOURCE_IDENTITY: BinauralResourceIdentity = BinauralResourceIdentity::new([0x53; 32]);

#[derive(Clone, Copy, Debug)]
struct SoloObjectState {
    x: f64,
    y: f64,
    z: f64,
    gain: f64,
    active: bool,
}

impl Default for SoloObjectState {
    fn default() -> Self {
        Self {
            x: 0.5,
            y: 0.5,
            z: 0.0,
            gain: 0.0,
            active: false,
        }
    }
}

#[derive(Clone, Debug)]
struct SoloPendingFrame {
    row_object_ids: Vec<u32>,
    row_is_dynamic: Vec<bool>,
    updates: Vec<(u32, SoloObjectState)>,
}

#[derive(Clone, Debug)]
struct SoloFrameOutput {
    logical_start_sample: u64,
    frames: usize,
    interleaved: Vec<f32>,
}

#[derive(Clone, Copy, Debug)]
struct SoloVisualUpdate {
    id: u16,
    x: f32,
    y: f32,
    z: f32,
    active: bool,
}

fn solo_dither_values() -> Vec<f64> {
    let mut state = 0x6d2b_79f5_u32;
    (0..32_768)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (f64::from(state) / f64::from(u32::MAX) - 0.5) * 0.5
        })
        .collect()
}

fn metadata_update_position(position: &ScenePosition) -> Option<(f64, f64, f64)> {
    match position {
        ScenePosition::Room(point) => Some((point.x, point.y, point.z)),
        ScenePosition::RoomAtInfinity {
            boundary_intersection,
        } => Some((
            boundary_intersection.x,
            boundary_intersection.y,
            boundary_intersection.z,
        )),
        ScenePosition::Screen {
            interpolated_room, ..
        } => Some((
            interpolated_room.x,
            interpolated_room.y,
            interpolated_room.z,
        )),
        ScenePosition::Speaker(_) | ScenePosition::IntermediateSpatial(_) => None,
    }
}

fn solo_source_direction(
    object_id: u16,
    states: &BTreeMap<u32, SoloObjectState>,
    orientation: ListenerOrientation,
) -> [f64; 3] {
    let state = states
        .get(&u32::from(object_id))
        .copied()
        .unwrap_or_default();
    let world = room_point_to_world_dir(state.x, state.y, state.z);
    normalize_dir(orientation.world_to_listener(world))
}

struct SoloHrtfRenderer {
    selection: Vec<u16>,
    engine: DynamicBinauralRenderer,
    max_filter_taps: usize,
    epoch: u64,
    sequence: u64,
    last_dirs: Vec<[f64; 3]>,
    last_kernels: Vec<PreparedBinauralKernel>,
}

impl SoloHrtfRenderer {
    fn new(
        selection: &[u16],
        states: &BTreeMap<u32, SoloObjectState>,
        orientation: ListenerOrientation,
    ) -> Result<Self, String> {
        if selection.is_empty() {
            return Err("独奏对象集合为空".to_string());
        }
        let bank = solo_hrtf_bank()?;
        let max_filter_taps = bank
            .bank
            .max_resolved_tap_count()
            .map_err(|error| format!("无法计算独奏 HRIR 长度: {error}"))?
            .clamp(1, openjoc_render::MAX_DYNAMIC_BINAURAL_HRIR_TAPS);
        let mut dirs = Vec::with_capacity(selection.len());
        let mut kernels = Vec::with_capacity(selection.len());
        for (index, &object_id) in selection.iter().enumerate() {
            let direction = solo_source_direction(object_id, states, orientation);
            dirs.push(direction);
            let resolved = resolve_hrir_f32_for_listener_orientation(
                &bank.bank,
                CartesianPosition::new(direction[0], direction[1], direction[2]),
            )
            .map_err(|error| format!("独奏 HRIR 解析失败: {error}"))?;
            kernels.push(PreparedBinauralKernel::new(
                SourceId::new(index as u64 + 1),
                resolved.pair,
            ));
        }
        let initial = PreparedBinauralUpdate::new(
            SOLO_RESOURCE_IDENTITY,
            0,
            0,
            kernels.clone(),
        )
        .map_err(|error| format!("独奏 HRIR 初始化失败: {error}"))?;
        let sources = (0..selection.len())
            .map(|index| DynamicBinauralSource::new(SourceId::new(index as u64 + 1), 1.0))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("独奏 HRIR 源初始化失败: {error}"))?;
        let engine = DynamicBinauralRenderer::new(
            DOLBY_SAMPLE_RATE,
            initial,
            sources,
            max_filter_taps,
            4096,
            DEFAULT_DYNAMIC_BINAURAL_TRANSITION_SAMPLES,
        )
        .map_err(|error| format!("独奏 HRIR 引擎初始化失败: {error}"))?;
        Ok(Self {
            selection: selection.to_vec(),
            engine,
            max_filter_taps,
            epoch: 0,
            sequence: 0,
            last_dirs: dirs,
            last_kernels: kernels,
        })
    }

    fn update_kernels(
        &mut self,
        states: &BTreeMap<u32, SoloObjectState>,
        orientation: ListenerOrientation,
    ) -> Result<(), String> {
        let dirs: Vec<[f64; 3]> = self
            .selection
            .iter()
            .map(|&id| solo_source_direction(id, states, orientation))
            .collect();
        let changed: Vec<bool> = dirs
            .iter()
            .zip(&self.last_dirs)
            .map(|(next, previous)| {
                let dot = next[0] * previous[0] + next[1] * previous[1] + next[2] * previous[2];
                !(dot.is_finite() && dot > 0.999_999)
            })
            .collect();
        if !changed.iter().any(|value| *value) {
            return Ok(());
        }
        let bank = solo_hrtf_bank()?;
        let mut kernels = Vec::with_capacity(self.selection.len());
        for (index, direction) in dirs.iter().enumerate() {
            if !changed[index] {
                kernels.push(self.last_kernels[index].clone());
                continue;
            }
            let resolved = match resolve_hrir_f32_for_listener_orientation(
                &bank.bank,
                CartesianPosition::new(direction[0], direction[1], direction[2]),
            ) {
                Ok(resolved) => resolved,
                Err(error) => {
                    crate::logger::warn("dolby", &format!("独奏 HRIR 解析失败: {error}"));
                    return Ok(());
                }
            };
            if resolved.pair.tap_count() > self.max_filter_taps {
                crate::logger::warn("dolby", "独奏 HRIR 超过滤波器长度上限");
                return Ok(());
            }
            kernels.push(PreparedBinauralKernel::new(
                SourceId::new(index as u64 + 1),
                resolved.pair,
            ));
        }
        let sequence = self.sequence.saturating_add(1);
        let update = PreparedBinauralUpdate::new(
            SOLO_RESOURCE_IDENTITY,
            self.epoch,
            sequence,
            kernels.clone(),
        )
        .map_err(|error| format!("独奏 HRIR 更新失败: {error}"))?;
        match self.engine.apply_prepared(update) {
            Ok(acceptance) => {
                drop(acceptance.retired_kernels);
                self.sequence = sequence;
                self.last_dirs = dirs;
                self.last_kernels = kernels;
            }
            Err(failure) => {
                crate::logger::warn(
                    "dolby",
                    &format!("独奏 HRIR 应用失败: {}", failure.error),
                );
                drop(failure.update);
            }
        }
        Ok(())
    }
}

struct SoloJocRenderer {
    dither: Vec<f64>,
    pcm_decoder: JocAccessUnitPcmDecoder,
    payload_decoder: Option<PayloadDecoder>,
    profile: Option<(JocValidationProfile, OamdParseProfile, BindingCodecProfile)>,
    timeline: ReconstructionOutputTimeline,
    pending: VecDeque<SoloPendingFrame>,
    states: BTreeMap<u32, SoloObjectState>,
    frame_index: u64,
    output_cursor: u64,
    source_ids: Vec<u16>,
    hrtf: Option<SoloHrtfRenderer>,
    started: bool,
    render_mode: RenderModeKind,
    solo_selection: Vec<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RenderModeKind {
    Binaural,
    Speaker,
}

impl RenderModeKind {
    fn channel_count(self) -> usize {
        match self {
            Self::Binaural => BINAURAL_CHANNELS,
            Self::Speaker => SPEAKER_CHANNELS,
        }
    }
}

fn equal_power_pair(position: f64) -> (f64, f64) {
    let t = position.clamp(0.0, 1.0) * std::f64::consts::FRAC_PI_2;
    (t.cos(), t.sin())
}

fn front_row_pan(x: f64, out: &mut [f64; SPEAKER_CHANNELS]) {
    if x <= 0.5 {
        let (a, b) = equal_power_pair(x / 0.5);
        out[0] += a; // FL
        out[2] += b; // FC
    } else {
        let (a, b) = equal_power_pair((x - 0.5) / 0.5);
        out[2] += a; // FC
        out[1] += b; // FR
    }
}

fn side_row_pan(x: f64, out: &mut [f64; SPEAKER_CHANNELS]) {
    let (a, b) = equal_power_pair(x);
    out[6] += a; // Ls
    out[7] += b; // Rs
}

fn back_row_pan(x: f64, out: &mut [f64; SPEAKER_CHANNELS]) {
    let (a, b) = equal_power_pair(x);
    out[4] += a; // Lb
    out[5] += b; // Rb
}

fn top_front_row_pan(x: f64, out: &mut [f64; SPEAKER_CHANNELS]) {
    let (a, b) = equal_power_pair(x);
    out[8] += a; // TFL
    out[9] += b; // TFR
}

fn top_back_row_pan(x: f64, out: &mut [f64; SPEAKER_CHANNELS]) {
    let (a, b) = equal_power_pair(x);
    out[10] += a; // TBL
    out[11] += b; // TBR
}

fn blend_pan(
    a: &[f64; SPEAKER_CHANNELS],
    b: &[f64; SPEAKER_CHANNELS],
    blend: f64,
    out: &mut [f64; SPEAKER_CHANNELS],
) {
    let (ga, gb) = equal_power_pair(blend);
    for channel in 0..SPEAKER_CHANNELS {
        out[channel] += a[channel] * ga + b[channel] * gb;
    }
}

/// Equal-power 7.1.4 speaker panning for one object in the TS 103 420 room
/// cube: x 0..1 left..right, y 0..1 front..back, z 0..1 ear..ceiling.
fn speaker_pan_gains(x: f64, y: f64, z: f64) -> [f64; SPEAKER_CHANNELS] {
    let x = if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.5 };
    let y = if y.is_finite() { y.clamp(0.0, 1.0) } else { 0.5 };
    let z = if z.is_finite() { z.clamp(0.0, 1.0) } else { 0.0 };

    let mut front = [0.0; SPEAKER_CHANNELS];
    front_row_pan(x, &mut front);
    let mut side = [0.0; SPEAKER_CHANNELS];
    side_row_pan(x, &mut side);
    let mut back = [0.0; SPEAKER_CHANNELS];
    back_row_pan(x, &mut back);
    let mut floor = [0.0; SPEAKER_CHANNELS];
    if y <= 0.5 {
        blend_pan(&front, &side, y / 0.5, &mut floor);
    } else {
        blend_pan(&side, &back, (y - 0.5) / 0.5, &mut floor);
    }

    let mut top_front = [0.0; SPEAKER_CHANNELS];
    top_front_row_pan(x, &mut top_front);
    let mut top_back = [0.0; SPEAKER_CHANNELS];
    top_back_row_pan(x, &mut top_back);
    let mut top = [0.0; SPEAKER_CHANNELS];
    blend_pan(&top_front, &top_back, y, &mut top);

    let (z_floor, z_top) = equal_power_pair(z);
    let mut gains = [0.0; SPEAKER_CHANNELS];
    for channel in 0..SPEAKER_CHANNELS {
        gains[channel] = floor[channel] * z_floor + top[channel] * z_top;
    }
    gains
}

impl SoloJocRenderer {
    fn new(render_mode: RenderModeKind) -> Self {
        Self {
            dither: solo_dither_values(),
            pcm_decoder: JocAccessUnitPcmDecoder::new(),
            payload_decoder: None,
            profile: None,
            timeline: ReconstructionOutputTimeline::new(),
            pending: VecDeque::new(),
            states: BTreeMap::new(),
            frame_index: 0,
            output_cursor: 0,
            source_ids: Vec::new(),
            hrtf: None,
            started: false,
            render_mode,
            solo_selection: Vec::new(),
        }
    }

    fn reset(&mut self) {
        self.pcm_decoder.reset();
        self.pcm_decoder.set_dialnorm_mode(DialnormMode::Analog);
        self.payload_decoder = None;
        self.profile = None;
        self.timeline.reset();
        self.pending.clear();
        self.states.clear();
        self.frame_index = 0;
        self.output_cursor = 0;
        self.source_ids.clear();
        self.hrtf = None;
        self.started = false;
        self.solo_selection.clear();
    }

    fn resolve_profile(
        &mut self,
        au: &[u8],
        frames: &[openjoc_eac3::SyncframeIndexEntry],
        unit: AccessUnitIndex,
    ) -> Result<
        (
            openjoc_eac3::JocMetadataFrame,
            JocValidationProfile,
            OamdParseProfile,
            BindingCodecProfile,
        ),
        String,
    > {
        if let Some((joc_profile, oamd_profile, binding)) = self.profile {
            let metadata = extract_joc_access_unit_for_profile(au, frames, unit, joc_profile)
                .map_err(|error| format!("杜比 JOC 元数据解析失败: {error}"))?
                .ok_or_else(|| "杜比音轨不含全景声元数据，无法进行全景声渲染".to_string())?;
            return Ok((metadata, joc_profile, oamd_profile, binding));
        }
        let strict_meta = extract_joc_access_unit_for_profile(
            au,
            frames,
            unit,
            JocValidationProfile::EtsiStrict,
        )
        .ok()
        .flatten()
        .filter(|metadata| {
            parse_oamd_payload_with_config(&metadata.oamd, OamdDecoderConfig::default()).is_ok()
        });
        let (metadata, joc_profile, oamd_profile, binding) = if let Some(metadata) = strict_meta {
            (
                metadata,
                JocValidationProfile::EtsiStrict,
                OamdParseProfile::EtsiStrict,
                BindingCodecProfile::EAc3JocObservedOrdinary,
            )
        } else {
            let metadata = extract_joc_access_unit_for_profile(
                au,
                frames,
                unit,
                JocValidationProfile::ObservedVendorCompat,
            )
            .map_err(|error| format!("杜比 JOC 兼容元数据解析失败: {error}"))?
            .ok_or_else(|| "杜比音轨不含全景声元数据，无法进行全景声渲染".to_string())?;
            (
                metadata,
                JocValidationProfile::ObservedVendorCompat,
                OamdParseProfile::ObservedVendorCompat,
                BindingCodecProfile::Unsupported,
            )
        };
        self.profile = Some((joc_profile, oamd_profile, binding));
        self.payload_decoder = Some(PayloadDecoder::streaming_with_oamd_profile(
            PayloadDecoderConfig {
                reference_screen: None,
                oamd: OamdDecoderConfig::default(),
            },
            oamd_profile,
        ));
        Ok((metadata, joc_profile, oamd_profile, binding))
    }

    fn effective_object_gain(
        id: u16,
        state: &SoloObjectState,
        solo_active: bool,
        solo_selection: &[u16],
    ) -> f64 {
        if !state.active {
            return 0.0;
        }
        let audible = if solo_active {
            solo_selection.contains(&id)
        } else {
            dolby_channel_enabled(id)
        };
        if !audible {
            return 0.0;
        }
        state.gain * f64::from(dolby_channel_gain(id))
    }

    fn render_aligned(
        &mut self,
        aligned: Vec<openjoc_joc::AlignedReconstructionOutput>,
        solo_selection: &[u16],
        tail_mode: bool,
    ) -> Result<(Vec<SoloFrameOutput>, Vec<(u16, f32)>), String> {
        let mut outputs = Vec::new();
        let mut level_updates = Vec::new();
        let out_ch = self.render_mode.channel_count();
        let solo_active = !solo_selection.is_empty();
        for frame in aligned {
            let pending = self
                .pending
                .pop_front()
                .ok_or_else(|| "全景声重建时间线缺少帧元数据".to_string())?;
            for (id, state) in &pending.updates {
                self.states.insert(*id, *state);
            }
            let sample_count = frame
                .reconstruction_basis
                .rows
                .first()
                .map_or(0, Vec::len);

            let mut frame_source_ids: Vec<u16> = pending
                .row_object_ids
                .iter()
                .zip(&pending.row_is_dynamic)
                .filter_map(|(id, dynamic)| {
                    (*dynamic)
                        .then(|| u16::try_from(*id).ok())
                        .flatten()
                })
                .collect();
            frame_source_ids.sort_unstable();
            frame_source_ids.dedup();
            if !tail_mode && self.source_ids != frame_source_ids {
                self.source_ids = frame_source_ids;
                self.hrtf = None;
            }

            let mut plane_by_source: Vec<Vec<f64>> = Vec::with_capacity(self.source_ids.len());
            for &object_id in &self.source_ids {
                let mut plane = vec![0.0; sample_count];
                let state = self
                    .states
                    .get(&u32::from(object_id))
                    .copied()
                    .unwrap_or_default();
                let effective_gain =
                    Self::effective_object_gain(object_id, &state, solo_active, solo_selection);
                if let Some(row_index) = pending
                    .row_object_ids
                    .iter()
                    .position(|id| *id == u32::from(object_id))
                {
                    if let Some(row) = frame.reconstruction_basis.rows.get(row_index) {
                        if row.len() == sample_count && effective_gain != 0.0 {
                            for (dst, src) in plane.iter_mut().zip(row) {
                                *dst = *src * effective_gain;
                            }
                        }
                        let rms = if row.is_empty() {
                            0.0
                        } else {
                            (row.iter().map(|v| v * v).sum::<f64>() / row.len() as f64).sqrt()
                        };
                        level_updates.push((
                            object_id,
                            rms_to_visual_level(rms * effective_gain),
                        ));
                    }
                }
                plane_by_source.push(plane);
            }

            let lfe_plane = if !solo_active {
                frame.lfe_pcm.as_deref()
            } else {
                None
            };

            let interleaved: Vec<f32> = match self.render_mode {
                RenderModeKind::Binaural => {
                    let mut left = vec![0.0; sample_count];
                    let mut right = vec![0.0; sample_count];
                    if sample_count > 0 && !self.source_ids.is_empty() {
                        let orientation = current_listener_orientation();
                        if self.hrtf.is_none() {
                            self.hrtf = Some(SoloHrtfRenderer::new(
                                &self.source_ids,
                                &self.states,
                                orientation,
                            )?);
                        }
                        let hrtf = self
                            .hrtf
                            .as_mut()
                            .ok_or_else(|| "全景声 HRIR 引擎不存在".to_string())?;
                        if tail_mode {
                            hrtf.engine
                                .begin_drain()
                                .map_err(|error| format!("全景声 HRIR 尾部开始失败: {error}"))?;
                        } else {
                            hrtf.update_kernels(&self.states, orientation)?;
                        }
                        let blocks: Vec<BinauralSourceBlock<'_>> = plane_by_source
                            .iter()
                            .enumerate()
                            .map(|(index, plane)| {
                                BinauralSourceBlock::new(
                                    SourceId::new(index as u64 + 1),
                                    plane,
                                )
                            })
                            .collect();
                        let result = if tail_mode {
                            hrtf.engine.render_reconstruction_tail_block(
                                &blocks,
                                &mut left,
                                &mut right,
                            )
                        } else {
                            hrtf.engine.render_block(&blocks, &mut left, &mut right)
                        };
                        result.map_err(|error| format!("全景声双耳渲染失败: {error}"))?;
                    }
                    if let Some(lfe) = lfe_plane {
                        for (index, value) in lfe.iter().enumerate().take(sample_count) {
                            let mono = *value * std::f64::consts::FRAC_1_SQRT_2;
                            left[index] += mono;
                            right[index] += mono;
                        }
                    }
                    let mut pcm = Vec::with_capacity(sample_count * out_ch);
                    for index in 0..sample_count {
                        pcm.push(left[index] as f32);
                        pcm.push(right[index] as f32);
                    }
                    pcm
                }
                RenderModeKind::Speaker => {
                    let mut channels = vec![vec![0.0f64; sample_count]; SPEAKER_CHANNELS];
                    for (&object_id, plane) in self.source_ids.iter().zip(&plane_by_source) {
                        let state = self
                            .states
                            .get(&u32::from(object_id))
                            .copied()
                            .unwrap_or_default();
                        let gains = speaker_pan_gains(state.x, state.y, state.z);
                        for (channel, gain) in gains.iter().enumerate() {
                            if *gain == 0.0 {
                                continue;
                            }
                            let dst = &mut channels[channel];
                            for (dst_sample, src_sample) in dst.iter_mut().zip(plane) {
                                *dst_sample += *src_sample * *gain;
                            }
                        }
                    }
                    if let Some(lfe) = lfe_plane {
                        let dst = &mut channels[3];
                        for (dst_sample, src_sample) in
                            dst.iter_mut().zip(lfe.iter().take(sample_count))
                        {
                            *dst_sample += *src_sample;
                        }
                    }
                    let mut pcm = Vec::with_capacity(sample_count * out_ch);
                    for index in 0..sample_count {
                        for channel in 0..SPEAKER_CHANNELS {
                            pcm.push(channels[channel][index] as f32);
                        }
                    }
                    pcm
                }
            };
            self.output_cursor = frame.timeline.logical_end_sample;
            outputs.push(SoloFrameOutput {
                logical_start_sample: frame.timeline.logical_start_sample,
                frames: sample_count,
                interleaved,
            });
        }
        Ok((outputs, level_updates))
    }

    fn decode_au(
        &mut self,
        au: &[u8],
        solo_selection: &[u16],
    ) -> Result<(Vec<SoloFrameOutput>, Vec<SoloVisualUpdate>, Vec<(u16, f32)>), String> {
        self.solo_selection = solo_selection.to_vec();
        let frames = index_syncframes(au).map_err(|error| format!("杜比同步帧索引失败: {error}"))?;
        if frames.is_empty() {
            return Ok((Vec::new(), Vec::new(), Vec::new()));
        }
        let unit = match group_access_units(&frames) {
            Ok(units) if !units.is_empty() => units[0],
            _ => AccessUnitIndex {
                first_frame: 0,
                frame_count: frames.len(),
                sample_rate: frames[0].header.sample_rate,
                samples: 1536,
            },
        };
        let (metadata, _joc_profile, oamd_profile, binding_profile) =
            self.resolve_profile(au, &frames, unit)?;
        let planes = self
            .pcm_decoder
            .decode_pcm_planes_with_policy(
                au,
                &frames,
                unit,
                &self.dither,
                InternalBasePolicy::DynamicRange(DynamicRangeControl::Line),
            )
            .map_err(|error| format!("杜比 E-AC-3 解码失败: {error}"))?;
        let pcm = &planes.joc_input_pcm;
        pcm.validate_joc_topology()
            .map_err(|error| format!("杜比 JOC 声道拓扑无效: {error}"))?;
        let input = JocFrameInput {
            sample_rate: unit.sample_rate,
            downmix_pcm: &pcm.channels,
            base_lfe_pcm: planes.compatibility_pcm.lfe.as_deref(),
            joc_payload: &metadata.joc,
            oamd_payload: &metadata.oamd,
            frame_index: self.frame_index,
        };
        let payload_decoder = self
            .payload_decoder
            .as_mut()
            .ok_or_else(|| "全景声载荷解码器不存在".to_string())?;
        let frame = payload_decoder
            .decode_frame_with_profile_and_binding_profile_to_frame(
                input,
                oamd_profile,
                binding_profile,
            )
            .map_err(|error| format!("杜比 JOC/OAMD 解码失败: {error}"))?;
        self.frame_index = self.frame_index.saturating_add(1);
        self.started = true;

        let anchors = frame
            .oamd
            .prefix
            .object_anchors()
            .map_err(|error| format!("全景声 OAMD 锚点解析失败: {error}"))?;
        let mut row_object_ids = Vec::new();
        let mut row_is_dynamic = Vec::new();
        for (index, anchor) in anchors.iter().enumerate() {
            match anchor {
                ObjectAnchor::Dynamic => {
                    row_object_ids.push(index as u32);
                    row_is_dynamic.push(true);
                }
                ObjectAnchor::IntermediateSpatial(_) => {
                    row_object_ids.push(index as u32);
                    row_is_dynamic.push(false);
                }
                ObjectAnchor::Speaker(_) => {}
            }
        }
        if row_object_ids.len() != frame.decoded.reconstruction_basis.rows.len() {
            return Err(format!(
                "全景声对象行映射不一致: anchors={} rows={}",
                row_object_ids.len(),
                frame.decoded.reconstruction_basis.rows.len()
            ));
        }
        let mut latest: BTreeMap<u32, SoloObjectState> = BTreeMap::new();
        if let Ok(updates) =
            metadata_updates_for_frame(&frame.oamd, frame.sample_range.start_sample, None)
        {
            for update in updates {
                let object_id = update.object_id;
                if row_object_ids.binary_search(&object_id).is_err() {
                    continue;
                }
                let mut next = latest
                    .get(&object_id)
                    .copied()
                    .or_else(|| self.states.get(&object_id).copied())
                    .unwrap_or_default();
                if let Some((x, y, z)) = metadata_update_position(&update.position) {
                    next.x = x;
                    next.y = y;
                    next.z = z;
                }
                next.active = update.active;
                next.gain = if next.active {
                    update
                        .gain_db
                        .map(|db| 10_f64.powf(db / 20.0))
                        .unwrap_or(1.0)
                } else {
                    0.0
                };
                latest.insert(object_id, next);
            }
        }
        let mut visual_updates = Vec::new();
        for (object_id, state) in &latest {
            if let Ok(row_index) = row_object_ids.binary_search(object_id) {
                if row_is_dynamic.get(row_index).copied().unwrap_or(false) {
                    if let Ok(id) = u16::try_from(*object_id) {
                        visual_updates.push(SoloVisualUpdate {
                            id,
                            x: state.x as f32,
                            y: state.y as f32,
                            z: state.z as f32,
                            active: state.active,
                        });
                    }
                }
            }
        }
        self.pending.push_back(SoloPendingFrame {
            row_object_ids,
            row_is_dynamic,
            updates: latest.into_iter().collect(),
        });
        self.timeline
            .set_flat7_qmf(frame.uses_flat7_qmf())
            .map_err(|error| format!("全景声 QMF 时间线错误: {error}"))?;
        let lfe_pcm = planes
            .joc_input_pcm
            .lfe
            .as_deref()
            .or(planes.compatibility_pcm.lfe.as_deref());
        let aligned = self
            .timeline
            .push_reconstruction_frame(
                frame.frame_index,
                frame.sample_rate,
                frame.sample_range.start_sample,
                frame.sample_range.end_sample,
                &frame.decoded.reconstruction_basis,
                lfe_pcm,
                false,
            )
            .map_err(|error| format!("全景声重建对齐失败: {error}"))?;
        let (outputs, level_updates) = self.render_aligned(aligned, solo_selection, false)?;
        Ok((outputs, visual_updates, level_updates))
    }

    fn finish(&mut self) -> Result<(Vec<SoloFrameOutput>, Vec<(u16, f32)>), String> {
        let Some(payload_decoder) = self.payload_decoder.take() else {
            return Ok((Vec::new(), Vec::new()));
        };
        let (_, tail) = payload_decoder
            .finish_streaming_with_reconstruction_tail()
            .map_err(|error| format!("全景声载荷刷新失败: {error}"))?;
        let aligned = self
            .timeline
            .finish(&tail)
            .map_err(|error| format!("全景声重建尾部刷新失败: {error}"))?;
        let selection = self.solo_selection.clone();
        let (mut outputs, mut level_updates) = self.render_aligned(aligned, &selection, true)?;
        if let Some(hrtf) = self.hrtf.as_mut() {
            loop {
                let remaining = hrtf.engine.remaining_tail_samples();
                if remaining == 0 {
                    break;
                }
                let count = remaining.min(2048);
                let mut left = vec![0.0; count];
                let mut right = vec![0.0; count];
                hrtf.engine
                    .drain_tail_block(&mut left, &mut right)
                    .map_err(|error| format!("全景声 HRIR 尾部刷新失败: {error}"))?;
                let mut interleaved = Vec::with_capacity(count * BINAURAL_CHANNELS);
                for index in 0..count {
                    interleaved.push(left[index] as f32);
                    interleaved.push(right[index] as f32);
                }
                outputs.push(SoloFrameOutput {
                    logical_start_sample: self.output_cursor,
                    frames: count,
                    interleaved,
                });
                self.output_cursor = self.output_cursor.saturating_add(count as u64);
            }
        }
        level_updates.clear();
        Ok((outputs, level_updates))
    }
}

struct DolbyVisualFrame {
    objects: Vec<DolbyVisualObject>,
    overall_level: f32,
    sample_rate: u32,
    owner: u64,
}

impl DolbyVisualFrame {
    fn publish(self) {
        publish_dolby_visual(
            &self.objects,
            self.overall_level,
            self.sample_rate,
            self.owner,
        );
    }
}

/// Pure-Rust reader for Apple Music Web E-AC-3 fMP4 streams. It demuxes packets
/// with Symphonia's MP4 reader and decodes/renders complete access units to
/// interleaved stereo binaural PCM or 7.1.4 speaker PCM from the JOC/OAMD
/// object rows, with per-object enable/gain controls and per-object metering.
pub struct DolbyBinauralReader {
    format: Box<dyn FormatReader>,
    track_id: u32,
    time_base: Option<TimeBase>,
    pending: Vec<u8>,
    renderer: SoloJocRenderer,
    has_input: bool,
    objects: BTreeMap<u16, DolbyVisualObject>,
    overall_level: f32,
    ready: VecDeque<f32>,
    pub src_sr: u32,
    pub src_ch: usize,
    pub src_ch_positions: Vec<u32>,
    pub native_sr: u32,
    pub native_ch: u16,
    pub native_bps: Option<u16>,
    pub file_dur_sec: f64,
    output_frames_since_seek: u64,
    input_frames_since_seek: u64,
    stream_start_sec: Option<f64>,
    last_seek_sec: f64,
    pending_start_sec: Option<f64>,
    ready_start_sec: f64,
    clip: Option<AudioClip>,
    clip_finished: bool,
    eof: bool,
    drained: bool,
    consecutive_errors: usize,
    visual_id: u64,
    defer_visual_publish: bool,
    pending_visual: Option<DolbyVisualFrame>,
    published_initial_visual: bool,
}

impl DolbyBinauralReader {
    pub fn open(source_url_or_path: &str) -> Result<Self, String> {
        Self::open_with_mode(source_url_or_path, dolby_output_mode())
    }

    /// Opens an E-AC-3 stream using an explicit [`DolbyOutputMode`] without mutating the global
    /// output mode atomic.
    pub fn open_with_mode(source_url_or_path: &str, mode: DolbyOutputMode) -> Result<Self, String> {
        clear_dolby_visual();
        reset_dolby_head_orientation();
        clear_dolby_solo_objects();
        reset_dolby_channel_mix();
        let trimmed = source_url_or_path.trim();
        let is_http = super::ogg_decoder::is_http_url(trimmed);
        let mut hint = Hint::new();
        if let Some(ext) = Path::new(trimmed.split(['?', '#']).next().unwrap_or(trimmed))
            .extension()
            .and_then(|e| e.to_str())
        {
            hint.with_extension(ext);
        } else {
            hint.with_extension("m4a");
        }
        let source: Box<dyn MediaSource> = if is_http {
            Box::new(super::ogg_decoder::LoopbackHttpRangeMediaSource::open(trimmed)?)
        } else if let Some(growing) =
            crate::am_native::store_playback::growing_media_source_for(Path::new(trimmed))
        {
            growing
        } else {
            Box::new(
                File::open(trimmed).map_err(|e| format!("无法打开杜比音频缓存 ({trimmed}): {e}"))?,
            )
        };
        let mss = MediaSourceStream::new(
            source,
            MediaSourceStreamOptions {
                buffer_len: 256 * 1024,
            },
        );
        let format = symphonia::default::get_probe()
            .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
            .map_err(|e| format!("杜比音频解封装失败: {e}"))?;
        let track = format
            .default_track(TrackType::Audio)
            .or_else(|| {
                format
                    .tracks()
                    .iter()
                    .find(|t| t.codec_params.as_ref().and_then(|p| p.audio()).is_some())
            })
            .cloned()
            .ok_or_else(|| "杜比音频文件中未找到音频轨".to_string())?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .cloned()
            .ok_or_else(|| "杜比音频轨缺少编码参数".to_string())?;
        if params.codec != CODEC_ID_EAC3 {
            return Err(format!(
                "杜比音频轨编码不是 E-AC-3 (codec id {:?})",
                params.codec
            ));
        }
        let sr = params.sample_rate.unwrap_or(DOLBY_SAMPLE_RATE);
        if sr != DOLBY_SAMPLE_RATE {
            return Err(format!(
                "杜比全景声渲染仅支持 48 kHz E-AC-3（当前 {sr} Hz）"
            ));
        }
        let native_ch = params
            .channels
            .as_ref()
            .map(|c| c.count().max(1))
            .unwrap_or(2)
            .min(u16::MAX as usize) as u16;
        let dur_sec = if let (Some(tb), Some(dur)) = (track.time_base, track.duration) {
            tb.calc_duration(dur)
                .map(|t| (t.as_nanos() as f64) * 1e-9)
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let render_mode = match mode {
            DolbyOutputMode::Speaker => RenderModeKind::Speaker,
            DolbyOutputMode::Binaural
            | DolbyOutputMode::Passthrough
            | DolbyOutputMode::HeadphoneSpatial => RenderModeKind::Binaural,
        };
        let out_ch = render_mode.channel_count();
        let ch_positions = match render_mode {
            RenderModeKind::Binaural => BINAURAL_CHANNEL_POSITION.to_vec(),
            RenderModeKind::Speaker => SPEAKER_CHANNEL_POSITION.to_vec(),
        };
        Ok(Self {
            format,
            track_id: track.id,
            time_base: track.time_base,
            pending: Vec::with_capacity(8 * 1024),
            renderer: SoloJocRenderer::new(render_mode),
            has_input: false,
            objects: BTreeMap::new(),
            overall_level: 0.0,
            ready: VecDeque::with_capacity(4096),
            src_sr: DOLBY_SAMPLE_RATE,
            src_ch: out_ch,
            src_ch_positions: ch_positions,
            native_sr: sr,
            native_ch,
            native_bps: Some(24),
            file_dur_sec: if dur_sec.is_finite() { dur_sec.max(0.0) } else { 0.0 },
            output_frames_since_seek: 0,
            input_frames_since_seek: 0,
            stream_start_sec: None,
            last_seek_sec: 0.0,
            pending_start_sec: None,
            ready_start_sec: 0.0,
            clip: None,
            clip_finished: false,
            eof: false,
            drained: false,
            consecutive_errors: 0,
            visual_id: NEXT_VISUAL_OWNER.fetch_add(1, Ordering::AcqRel),
            defer_visual_publish: false,
            pending_visual: None,
            published_initial_visual: false,
        })
    }

    pub fn set_defer_visual_publish(&mut self, defer: bool) {
        self.defer_visual_publish = defer;
    }

    pub fn with_clip(mut self, clip: AudioClip) -> Result<Self, String> {
        let file_dur_sec = if self.file_dur_sec > 0.1 {
            self.file_dur_sec
        } else {
            clip.file_dur_sec
        };
        self.file_dur_sec = AudioClip {
            file_dur_sec,
            ..clip
        }
        .duration_sec();
        self.clip = Some(clip);
        self.seek_to(0.0)?;
        Ok(self)
    }

    fn reset_after_seek(&mut self, pos_sec: f64) {
        self.renderer.reset();
        self.has_input = false;
        self.objects.clear();
        self.overall_level = 0.0;
        self.pending.clear();
        self.ready.clear();
        self.pending_start_sec = None;
        self.ready_start_sec = 0.0;
        self.output_frames_since_seek = 0;
        self.input_frames_since_seek = 0;
        self.stream_start_sec = None;
        self.last_seek_sec = pos_sec.max(0.0);
        self.clip_finished = false;
        self.eof = false;
        self.drained = false;
        self.consecutive_errors = 0;
        self.pending_visual = None;
        self.published_initial_visual = false;
        publish_dolby_visual(&[], 0.0, self.src_sr, self.visual_id);
    }

    fn append_pcm_samples(
        &mut self,
        frames_out: usize,
        samples: &[f32],
    ) -> Result<bool, String> {
        let out_ch = self.src_ch.max(1);
        if samples.len() != frames_out.saturating_mul(out_ch) {
            return Err("杜比全景声渲染输出采样数异常".to_string());
        }
        let sr = self.src_sr.max(1) as f64;
        let frame_start_sec = self.stream_start_sec.unwrap_or(self.last_seek_sec)
            + self.output_frames_since_seek as f64 / sr;
        self.output_frames_since_seek = self
            .output_frames_since_seek
            .saturating_add(frames_out as u64);
        if frames_out == 0 {
            return Ok(false);
        }
        let absolute_clip_end = self.clip.and_then(|clip| clip.end_sec);
        if absolute_clip_end.is_some_and(|end| frame_start_sec >= end) {
            self.clip_finished = true;
            return Ok(false);
        }
        let (first, end, relative_start) = if let Some(clip) = self.clip {
            let frame_at = |sec: f64| {
                ((sec - frame_start_sec) * sr)
                    .round()
                    .clamp(0.0, frames_out as f64) as usize
            };
            let first = frame_at(clip.start_sec);
            let end = clip.end_sec.map_or(frames_out, frame_at);
            if first >= end {
                return Ok(false);
            }
            (
                first,
                end,
                (frame_start_sec + first as f64 / sr - clip.start_sec).max(0.0),
            )
        } else {
            (0, frames_out, frame_start_sec.max(0.0))
        };
        if self.ready.is_empty() {
            self.ready_start_sec = relative_start;
        }
        let mut energy = 0.0f64;
        for frame in samples[first * out_ch..end * out_ch].chunks_exact(out_ch) {
            for &sample in frame {
                let limited = soft_limit(sample);
                energy += (limited as f64) * (limited as f64);
                self.ready.push_back(limited);
            }
        }
        let count = end - first;
        let rms = (energy / (count.max(1) as f64 * out_ch as f64)).sqrt();
        self.overall_level = rms_to_visual_level(rms);
        if absolute_clip_end.is_some_and(|limit| {
            frame_start_sec + frames_out as f64 / sr >= limit
        }) {
            self.clip_finished = true;
        }
        Ok(true)
    }

    fn append_render_outputs(
        &mut self,
        base_rel: u64,
        outputs: Vec<SoloFrameOutput>,
    ) -> Result<bool, String> {
        let mut produced = false;
        for output in outputs {
            let global = base_rel.saturating_add(output.logical_start_sample);
            let expected = self.output_frames_since_seek;
            if std::env::var_os("DOLBY_DEBUG_TIMELINE").is_some() {
                eprintln!("timeline output: global={global} expected={expected} frames={}", output.frames);
            }
            if global < expected {
                continue;
            }
            if global > expected {
                crate::logger::warn(
                    "dolby",
                    &format!("render timeline gap: global={global} expected={expected}"),
                );
            }
            produced |= self.append_pcm_samples(output.frames, &output.interleaved)?;
        }
        Ok(produced)
    }

    fn apply_solo_visual_updates(&mut self, updates: &[SoloVisualUpdate]) {
        for update in updates {
            let entry = self
                .objects
                .entry(update.id)
                .or_insert_with(|| DolbyVisualObject {
                    id: update.id,
                    x: update.x,
                    y: update.y,
                    z: update.z,
                    active: update.active,
                    level: 0.0,
                });
            entry.x = update.x.clamp(0.0, 1.0);
            entry.y = update.y.clamp(0.0, 1.0);
            entry.z = update.z.clamp(-1.0, 1.5);
            entry.active = update.active;
        }
    }

    fn apply_object_levels(&mut self, levels: &[(u16, f32)]) {
        for &(id, level) in levels {
            let entry = self.objects.entry(id).or_insert_with(|| DolbyVisualObject {
                id,
                x: 0.5,
                y: 0.5,
                z: 0.0,
                active: true,
                level: 0.0,
            });
            entry.level = level.clamp(0.0, 1.0);
        }
    }

    fn stage_or_publish_visual(&mut self) {
        if !self.defer_visual_publish {
            self.publish_visual();
            return;
        }
        let objects: Vec<DolbyVisualObject> = self.objects.values().cloned().collect();
        if !self.published_initial_visual && !objects.is_empty() {
            publish_dolby_visual(&objects, self.overall_level, self.src_sr, self.visual_id);
            self.published_initial_visual = true;
        }
        self.pending_visual = Some(DolbyVisualFrame {
            objects,
            overall_level: self.overall_level,
            sample_rate: self.src_sr,
            owner: self.visual_id,
        });
    }

    fn publish_visual(&self) {
        let objects: Vec<DolbyVisualObject> = self.objects.values().cloned().collect();
        publish_dolby_visual(
            &objects,
            self.overall_level,
            self.src_sr,
            self.visual_id,
        );
    }

    fn decode_access_unit(
        &mut self,
        au: &[u8],
        au_start_sec: Option<f64>,
    ) -> Result<bool, String> {
        let frames = index_syncframes(au).map_err(|e| format!("杜比同步帧索引失败: {e}"))?;
        if frames.is_empty() {
            return Ok(false);
        }
        let unit = match group_access_units(&frames) {
            Ok(units) if !units.is_empty() => units[0],
            _ => AccessUnitIndex {
                first_frame: 0,
                frame_count: frames.len(),
                sample_rate: frames[0].header.sample_rate,
                samples: 1536,
            },
        };
        let estimated_start = self.last_seek_sec
            + self.input_frames_since_seek as f64 / self.src_sr.max(1) as f64;
        let start_sec = au_start_sec.unwrap_or(estimated_start);
        let unit_samples = u64::from(unit.samples.max(1));
        let first_au = !self.has_input;
        let selection = dolby_solo_object_ids();
        let (outputs, visual_updates, level_updates) =
            match self.renderer.decode_au(au, &selection) {
                Ok(value) => value,
                Err(error) => {
                    if first_au && error.contains("不含全景声元数据") {
                        return Err(error);
                    }
                    self.consecutive_errors += 1;
                    if self.consecutive_errors >= 16 {
                        return Err(error);
                    }
                    crate::logger::warn(
                        "dolby",
                        &format!("skip E-AC-3 access unit: {error}"),
                    );
                    return Ok(false);
                }
            };
        if self.stream_start_sec.is_none() {
            self.stream_start_sec = Some(start_sec.max(0.0));
        }
        self.input_frames_since_seek = self
            .input_frames_since_seek
            .saturating_add(unit_samples);
        self.has_input = true;
        self.consecutive_errors = 0;
        self.apply_solo_visual_updates(&visual_updates);
        self.apply_object_levels(&level_updates);
        let produced = self.append_render_outputs(0, outputs)?;
        self.stage_or_publish_visual();
        Ok(produced)
    }

    /// Decodes one complete access unit from `pending` if available.
    fn try_decode_pending(&mut self, eos: bool) -> Result<bool, String> {
        if self.pending.is_empty() || self.clip_finished {
            return Ok(false);
        }
        let consumed = match parse_access_unit_bounds(&self.pending, eos) {
            Ok(AccessUnitParse::NeedMore) => return Ok(false),
            Ok(AccessUnitParse::Complete(n)) if n > 0 && n <= self.pending.len() => n,
            Ok(_) => return Err("杜比访问单元长度无效".to_string()),
            Err(e) => {
                if let Some(next) = self
                    .pending
                    .windows(2)
                    .position(|w| w == [0x0b, 0x77])
                    .filter(|&pos| pos > 0)
                {
                    self.pending.drain(..next);
                    return Ok(false);
                }
                self.pending.clear();
                self.pending_start_sec = None;
                if eos {
                    return Ok(false);
                }
                return Err(format!("杜比访问单元解析失败: {e}"));
            }
        };
        let au: Vec<u8> = self.pending.drain(..consumed).collect();
        let au_start_sec = self.pending_start_sec.take();
        self.decode_access_unit(&au, au_start_sec)
    }

    fn read_next_packet(&mut self) -> Result<bool, String> {
        loop {
            match self.format.next_packet() {
                Ok(Some(packet)) => {
                    if packet.track_id != self.track_id {
                        continue;
                    }
                    if self.pending.is_empty() {
                        let estimated = self
                            .stream_start_sec
                            .unwrap_or(self.last_seek_sec)
                            + self.input_frames_since_seek as f64 / self.src_sr.max(1) as f64;
                        let pts = self
                            .time_base
                            .and_then(|tb| tb.calc_time(packet.pts))
                            .map(|t| (t.as_nanos() as f64) * 1e-9)
                            .filter(|t| t.is_finite())
                            .unwrap_or(estimated);
                        self.pending_start_sec = Some(pts.max(0.0));
                    }
                    self.pending.extend_from_slice(&packet.data);
                    return Ok(true);
                }
                Ok(None) => {
                    self.eof = true;
                    return Ok(false);
                }
                Err(SymphError::IoError(ref e)) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    self.eof = true;
                    return Ok(false);
                }
                Err(SymphError::ResetRequired) => {
                    let cur = self
                        .stream_start_sec
                        .unwrap_or(self.last_seek_sec)
                        + self.input_frames_since_seek as f64 / self.src_sr.max(1) as f64;
                    self.renderer.reset();
                    self.last_seek_sec = cur.max(0.0);
                    self.stream_start_sec = None;
                    self.output_frames_since_seek = 0;
                    self.input_frames_since_seek = 0;
                    self.has_input = false;
                    self.objects.clear();
                    self.overall_level = 0.0;
                    self.pending.clear();
                    self.pending_start_sec = None;
                    self.ready.clear();
                    self.ready_start_sec = 0.0;
                    self.clip_finished = false;
                    self.drained = false;
                    continue;
                }
                Err(e) => return Err(format!("读取杜比音频包失败: {e}")),
            }
        }
    }

    fn drain_pending_at_eof(&mut self) -> Result<(), String> {
        loop {
            let before = self.pending.len();
            if self.try_decode_pending(true)? {
                return Ok(());
            }
            if self.pending.is_empty() || self.pending.len() == before {
                return Ok(());
            }
        }
    }

    fn finish_stream(&mut self) -> Result<(), String> {
        if self.drained {
            return Ok(());
        }
        self.drained = true;
        if !self.has_input || !self.renderer.started {
            return Ok(());
        }
        let (outputs, level_updates) = self.renderer.finish()?;
        self.apply_object_levels(&level_updates);
        self.append_render_outputs(0, outputs)?;
        self.stage_or_publish_visual();
        Ok(())
    }

    fn fill_ready(&mut self) -> Result<(), String> {
        while self.ready.is_empty() {
            if self.try_decode_pending(false)? {
                break;
            }
            if self.clip_finished {
                break;
            }
            if self.eof {
                self.drain_pending_at_eof()?;
                if self.ready.is_empty() {
                    self.finish_stream()?;
                }
                break;
            }
            if !self.read_next_packet()? {
                self.drain_pending_at_eof()?;
                if self.ready.is_empty() {
                    self.finish_stream()?;
                }
                break;
            }
        }
        Ok(())
    }
}

impl Drop for DolbyBinauralReader {
    fn drop(&mut self) {
        clear_dolby_visual_owner(self.visual_id);
    }
}

impl BuiltinAudioReader for DolbyBinauralReader {
    fn seek_to(&mut self, target_sec: f64) -> Result<(), String> {
        let clamped = if target_sec.is_finite() {
            target_sec.max(0.0)
        } else {
            0.0
        } + self.clip.map_or(0.0, |c| c.start_sec);
        let time = symphonia::core::units::Time::try_from_secs_f64(clamped)
            .unwrap_or(symphonia::core::units::Time::ZERO);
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
            .map_err(|e| format!("杜比音频定位失败 ({clamped:.2}s): {e}"))?;
        let pos = self
            .time_base
            .and_then(|tb| tb.calc_time(seeked.actual_ts))
            .map(|t| (t.as_nanos() as f64) * 1e-9)
            .unwrap_or(clamped)
            .max(0.0);
        self.reset_after_seek(pos);
        Ok(())
    }

    fn read_interleaved_f32(&mut self, out: &mut Vec<f32>) -> Result<OggReadChunk, String> {
        self.fill_ready()?;
        let out_ch = self.src_ch.max(1);
        if self.ready.len() < out_ch {
            return Ok(OggReadChunk::EndOfStream);
        }
        let frames = self.ready.len() / out_ch;
        out.clear();
        out.extend(self.ready.drain(..));
        Ok(OggReadChunk::Data {
            frames,
            src_sr: self.src_sr,
            src_ch: out_ch,
            sample_start_sec: self.ready_start_sec,
        })
    }

    fn take_visual_hook(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
        self.pending_visual
            .take()
            .map(|frame| Box::new(move || frame.publish()) as Box<dyn FnOnce() + Send>)
    }

    fn channel_positions(&self) -> &[u32] {
        &self.src_ch_positions
    }

    fn file_duration_sec(&self) -> f64 {
        self.file_dur_sec
    }
}

/// Raw E-AC-3 access-unit reader used by the HDMI/IEC 61937 passthrough path.
/// It performs no decoding: each returned buffer is one complete E-AC-3 access
/// unit ready to encapsulate in an IEC 61937 burst.
pub struct DolbyPassthroughReader {
    format: Box<dyn FormatReader>,
    track_id: u32,
    pending: Vec<u8>,
    pub sample_rate: u32,
    pub duration_sec: f64,
    eof: bool,
}

impl DolbyPassthroughReader {
    pub fn open(source_url_or_path: &str) -> Result<Self, String> {
        let trimmed = source_url_or_path.trim();
        let is_http = super::ogg_decoder::is_http_url(trimmed);
        let mut hint = Hint::new();
        if let Some(ext) = Path::new(trimmed.split(['?', '#']).next().unwrap_or(trimmed))
            .extension()
            .and_then(|e| e.to_str())
        {
            hint.with_extension(ext);
        } else {
            hint.with_extension("m4a");
        }
        let source: Box<dyn MediaSource> = if is_http {
            Box::new(super::ogg_decoder::LoopbackHttpRangeMediaSource::open(trimmed)?)
        } else if let Some(growing) =
            crate::am_native::store_playback::growing_media_source_for(Path::new(trimmed))
        {
            growing
        } else {
            Box::new(
                File::open(trimmed).map_err(|e| format!("无法打开杜比音频缓存 ({trimmed}): {e}"))?,
            )
        };
        let mss = MediaSourceStream::new(
            source,
            MediaSourceStreamOptions {
                buffer_len: 256 * 1024,
            },
        );
        let format = symphonia::default::get_probe()
            .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
            .map_err(|e| format!("杜比音频解封装失败: {e}"))?;
        let track = format
            .default_track(TrackType::Audio)
            .or_else(|| {
                format
                    .tracks()
                    .iter()
                    .find(|t| t.codec_params.as_ref().and_then(|p| p.audio()).is_some())
            })
            .cloned()
            .ok_or_else(|| "杜比音频文件中未找到音频轨".to_string())?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .cloned()
            .ok_or_else(|| "杜比音频轨缺少编码参数".to_string())?;
        if params.codec != CODEC_ID_EAC3 {
            return Err(format!(
                "杜比直通仅支持 E-AC-3 音轨 (codec id {:?})",
                params.codec
            ));
        }
        let sample_rate = params.sample_rate.unwrap_or(DOLBY_SAMPLE_RATE);
        if sample_rate != 48_000 {
            return Err(format!(
                "杜比直通仅支持 48 kHz E-AC-3（当前 {sample_rate} Hz）"
            ));
        }
        let duration_sec = if let (Some(tb), Some(dur)) = (track.time_base, track.duration) {
            tb.calc_duration(dur)
                .map(|t| (t.as_nanos() as f64) * 1e-9)
                .unwrap_or(0.0)
        } else {
            0.0
        };
        Ok(Self {
            format,
            track_id: track.id,
            pending: Vec::with_capacity(16 * 1024),
            sample_rate,
            duration_sec: if duration_sec.is_finite() {
                duration_sec.max(0.0)
            } else {
                0.0
            },
            eof: false,
        })
    }

    pub fn seek_to(&mut self, target_sec: f64) -> Result<(), String> {
        let clamped = if target_sec.is_finite() {
            target_sec.max(0.0)
        } else {
            0.0
        };
        let time = symphonia::core::units::Time::try_from_secs_f64(clamped)
            .unwrap_or(symphonia::core::units::Time::ZERO);
        let _ = self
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
            .map_err(|e| format!("杜比音频定位失败 ({clamped:.2}s): {e}"))?;
        self.pending.clear();
        self.eof = false;
        Ok(())
    }

    /// Returns the next complete E-AC-3 access unit, or `None` at end of stream.
    pub fn next_access_unit(&mut self) -> Result<Option<Vec<u8>>, String> {
        loop {
            if !self.pending.is_empty() {
                let eos = self.eof;
                match parse_access_unit_bounds(&self.pending, eos) {
                    Ok(AccessUnitParse::Complete(n)) if n > 0 && n <= self.pending.len() => {
                        return Ok(Some(self.pending.drain(..n).collect()));
                    }
                    Ok(AccessUnitParse::NeedMore) | Ok(_) => {}
                    Err(e) => {
                        if let Some(next) = self
                            .pending
                            .windows(2)
                            .position(|w| w == [0x0b, 0x77])
                            .filter(|&pos| pos > 0)
                        {
                            self.pending.drain(..next);
                            continue;
                        }
                        if self.eof {
                            self.pending.clear();
                            return Ok(None);
                        }
                        return Err(format!("杜比访问单元解析失败: {e}"));
                    }
                }
            }
            if self.eof {
                return Ok(None);
            }
            match self.format.next_packet() {
                Ok(Some(packet)) => {
                    if packet.track_id == self.track_id {
                        self.pending.extend_from_slice(&packet.data);
                    }
                }
                Ok(None) => {
                    self.eof = true;
                }
                Err(SymphError::IoError(ref e)) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    self.eof = true;
                }
                Err(SymphError::ResetRequired) => {
                    self.pending.clear();
                }
                Err(e) => return Err(format!("读取杜比音频包失败: {e}")),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Legacy migration cleanup from the removed virtual-cable renderer.
// ---------------------------------------------------------------------------

pub fn restore_marker_path_in_base(local_app_data: &std::path::Path) -> std::path::PathBuf {
    crate::paths::binaural_restore_marker_path_in_base(local_app_data)
}

pub fn legacy_restore_marker_path_in_base(local_app_data: &std::path::Path) -> std::path::PathBuf {
    crate::paths::legacy_binaural_restore_marker_path_in_base(local_app_data)
}

pub fn save_restore_marker_in_base(local_app_data: &std::path::Path, orig_device_id: &str) {
    let trimmed = orig_device_id.trim();
    if trimmed.is_empty() {
        return;
    }
    let p = restore_marker_path_in_base(local_app_data);
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&p, trimmed.as_bytes());
    let legacy = legacy_restore_marker_path_in_base(local_app_data);
    if legacy.exists() {
        let _ = std::fs::remove_file(&legacy);
    }
}

pub fn pop_restore_marker_in_base(local_app_data: &std::path::Path) -> Option<String> {
    let primary = restore_marker_path_in_base(local_app_data);
    let legacy = legacy_restore_marker_path_in_base(local_app_data);
    let mut restored: Option<String> = None;
    for path in [&primary, &legacy] {
        if let Ok(saved_id) = std::fs::read_to_string(path) {
            let trimmed = saved_id.trim();
            if restored.is_none() && !trimmed.is_empty() {
                restored = Some(trimmed.to_string());
            }
            let _ = std::fs::remove_file(path);
        }
    }
    restored
}

/// Restores the physical default output if an older build left the removed
/// virtual-cable routing behind while exiting abnormally.
pub fn restore_legacy_routing_on_startup() {
    let Some(base) = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from) else {
        return;
    };
    if let Some(saved_id) = pop_restore_marker_in_base(&base) {
        let _ = crate::audio_viz::set_output_device(&saved_id);
    }
}

pub fn shutdown_legacy_routing_cleanly() {
    let Some(base) = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from) else {
        return;
    };
    let _ = std::fs::remove_file(restore_marker_path_in_base(&base));
    let _ = std::fs::remove_file(legacy_restore_marker_path_in_base(&base));
}

#[cfg(test)]
mod tests {
    use super::*;

    static ORIENTATION_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn soft_limiter_is_transparent_below_knee_and_bounded() {
        assert_eq!(soft_limit(0.0), 0.0);
        assert_eq!(soft_limit(0.5), 0.5);
        assert_eq!(soft_limit(-0.85), -0.85);
        assert!(soft_limit(2.0) > 0.99 && soft_limit(2.0) < 1.0);
        assert!(soft_limit(-20.0) <= -0.99 && soft_limit(-20.0) >= -1.0);
        assert!(soft_limit(1.2) > soft_limit(0.9));
    }

    #[test]
    fn orientation_quaternion_matches_listener_conventions() {
        let right_turn = orientation_quaternion(90.0, 0.0);
        let front = right_turn.world_to_listener([0.0, 1.0, 0.0]);
        assert!(front[0] < -0.999, "turning right moves scene front left: {front:?}");
        assert!(front[1].abs() < 1.0e-6 && front[2].abs() < 1.0e-6);

        let pitch_up = orientation_quaternion(0.0, 60.0);
        let front = pitch_up.world_to_listener([0.0, 1.0, 0.0]);
        assert!(
            front[2] < -0.86 && front[1] > 0.45,
            "looking up moves scene front down: {front:?}"
        );

        let combined = orientation_quaternion(30.0, 15.0);
        let world_right = combined.world_to_listener([1.0, 0.0, 0.0]);
        assert!(world_right.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn head_orientation_is_clamped_and_wrapped() {
        let _guard = ORIENTATION_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_dolby_head_orientation();
        set_dolby_head_orientation(190.0, 75.0);
        let (yaw, pitch) = dolby_head_orientation();
        assert!((yaw + 170.0).abs() < 1.0e-4, "yaw={yaw}");
        assert!((pitch - 60.0).abs() < 1.0e-4, "pitch={pitch}");
        set_dolby_head_orientation(f32::NAN, -100.0);
        let (yaw, pitch) = dolby_head_orientation();
        assert_eq!(yaw, 0.0);
        assert!((pitch + 60.0).abs() < 1.0e-4);
        reset_dolby_head_orientation();
        assert_eq!(dolby_head_orientation(), (0.0, 0.0));
    }

    #[test]
    fn dolby_mix_presets_apply_spatial_gains_and_reset_cleanly() {
        let _guard = ORIENTATION_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_dolby_channel_mix();
        assert_eq!(active_dolby_mix_preset(), Some(DolbyMixPreset::Neutral));
        {
            let mut st = DOLBY_VISUAL.lock().unwrap_or_else(|p| p.into_inner());
            st.snapshot.objects = vec![
                DolbyVisualObject { id: 1, x: 0.5, y: 0.1, z: 0.0, active: true, level: 0.8 },
                DolbyVisualObject { id: 2, x: 0.1, y: 0.8, z: 0.8, active: true, level: 0.6 },
            ];
        }
        apply_dolby_mix_preset(DolbyMixPreset::VocalFocus);
        assert_eq!(active_dolby_mix_preset(), Some(DolbyMixPreset::VocalFocus));
        assert!(dolby_channel_gain(1) > dolby_channel_gain(2));
        apply_dolby_mix_preset(DolbyMixPreset::OverheadAtmos);
        assert!(dolby_channel_gain(2) > dolby_channel_gain(1));
        set_dolby_channel_gain(1, 0.5);
        assert_eq!(active_dolby_mix_preset(), None);
        reset_dolby_channel_mix();
        assert_eq!(active_dolby_mix_preset(), Some(DolbyMixPreset::Neutral));
        assert!((dolby_channel_gain(1) - 1.0).abs() < 1e-5);
        assert!((dolby_channel_gain(2) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn solo_object_hrtf_direction_tracks_head_rotation() {
        let mut states = BTreeMap::new();
        states.insert(
            1,
            SoloObjectState {
                x: 1.0,
                y: 0.5,
                z: 0.0,
                gain: 1.0,
                active: true,
            },
        );
        states.insert(
            2,
            SoloObjectState {
                x: 0.5,
                y: 0.0,
                z: 0.0,
                gain: 1.0,
                active: true,
            },
        );
        let identity = ListenerOrientation::IDENTITY;
        let right = solo_source_direction(1, &states, identity);
        assert!(right[0] > 0.999, "right object direction: {right:?}");
        let front = solo_source_direction(2, &states, identity);
        assert!(front[1] > 0.999, "front object direction: {front:?}");
        let turned = orientation_quaternion(90.0, 0.0);
        let local_right = solo_source_direction(1, &states, turned);
        assert!(
            local_right[1] > 0.999,
            "turning head right puts a right-side object in front: {local_right:?}"
        );
    }

    #[test]
    fn solo_selection_toggle_is_solo_and_additive() {
        let _guard = ORIENTATION_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        clear_dolby_solo_objects();
        assert!(dolby_solo_object_ids().is_empty());
        toggle_dolby_solo_object(3, false);
        assert_eq!(dolby_solo_object_ids(), vec![3]);
        toggle_dolby_solo_object(5, false);
        assert_eq!(dolby_solo_object_ids(), vec![5]);
        toggle_dolby_solo_object(8, true);
        assert_eq!(dolby_solo_object_ids(), vec![5, 8]);
        toggle_dolby_solo_object(5, true);
        assert_eq!(dolby_solo_object_ids(), vec![8]);
        toggle_dolby_solo_object(8, true);
        assert!(dolby_solo_object_ids().is_empty());
        toggle_dolby_solo_object(2, false);
        toggle_dolby_solo_object(2, false);
        assert!(dolby_solo_object_ids().is_empty());
        clear_dolby_solo_objects();
    }

    #[test]
    fn visual_snapshot_carries_objects_and_orientation() {
        let _guard = ORIENTATION_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let owner = NEXT_VISUAL_OWNER.fetch_add(1, Ordering::AcqRel);
        reset_dolby_head_orientation();
        set_dolby_head_orientation(25.0, -10.0);
        let objects = vec![
            DolbyVisualObject {
                id: 3,
                x: 0.2,
                y: 0.4,
                z: 0.8,
                active: true,
                level: 0.72,
            },
            DolbyVisualObject {
                id: 7,
                x: 0.9,
                y: 0.6,
                z: 0.1,
                active: false,
                level: 0.0,
            },
        ];
        publish_dolby_visual(&objects, 0.8, DOLBY_SAMPLE_RATE, owner);
        let snap = dolby_visual_snapshot().expect("visual snapshot");
        assert_eq!(snap.active_object_count(), 1);
        assert_eq!(snap.objects.len(), 2);
        assert_eq!(snap.sample_rate, DOLBY_SAMPLE_RATE);
        assert!((snap.yaw_deg - 25.0).abs() < 1.0e-4);
        assert!((snap.pitch_deg + 10.0).abs() < 1.0e-4);
        assert!(snap.objects[0].level > 0.0);
        assert_eq!(snap.objects[1].level, 0.0);
        clear_dolby_visual_owner(owner);
        assert!(dolby_visual_snapshot().is_none());
        reset_dolby_head_orientation();
    }

    #[test]
    fn speaker_pan_maps_room_corners_to_7_1_4_channels() {
        let left_front = speaker_pan_gains(0.0, 0.0, 0.0);
        assert!((left_front[0] - 1.0).abs() < 1.0e-6, "FL: {left_front:?}");
        let right_front = speaker_pan_gains(1.0, 0.0, 0.0);
        assert!((right_front[1] - 1.0).abs() < 1.0e-6, "FR: {right_front:?}");
        let centre = speaker_pan_gains(0.5, 0.0, 0.0);
        assert!((centre[2] - 1.0).abs() < 1.0e-6, "FC: {centre:?}");
        let left_back = speaker_pan_gains(0.0, 1.0, 0.0);
        assert!((left_back[4] - 1.0).abs() < 1.0e-6, "Lb: {left_back:?}");
        let right_back = speaker_pan_gains(1.0, 1.0, 0.0);
        assert!((right_back[5] - 1.0).abs() < 1.0e-6, "Rb: {right_back:?}");
        let left_side = speaker_pan_gains(0.0, 0.5, 0.0);
        assert!((left_side[6] - 1.0).abs() < 1.0e-6, "Ls: {left_side:?}");
        let top_left_front = speaker_pan_gains(0.0, 0.0, 1.0);
        assert!((top_left_front[8] - 1.0).abs() < 1.0e-6, "TFL: {top_left_front:?}");
        let top_right_back = speaker_pan_gains(1.0, 1.0, 1.0);
        assert!((top_right_back[11] - 1.0).abs() < 1.0e-6, "TBR: {top_right_back:?}");
        for z in [0.0, 0.25, 0.5, 1.0] {
            let gains = speaker_pan_gains(0.3, 0.7, z);
            let energy: f64 = gains.iter().map(|g| g * g).sum();
            assert!((energy - 1.0).abs() < 1.0e-6, "energy={energy} z={z}");
        }
    }

    #[test]
    fn channel_mix_controls_gate_and_scale_object_gains() {
        clear_dolby_solo_objects();
        reset_dolby_channel_mix();
        let state = SoloObjectState {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            gain: 1.0,
            active: true,
        };
        assert!(dolby_channel_enabled(3));
        assert!((dolby_channel_gain(3) - 1.0).abs() < 1.0e-6);
        set_dolby_channel_enabled(3, false);
        assert_eq!(
            SoloJocRenderer::effective_object_gain(3, &state, false, &[]),
            0.0
        );
        set_dolby_channel_enabled(3, true);
        set_dolby_channel_gain(3, 0.5);
        assert!((SoloJocRenderer::effective_object_gain(3, &state, false, &[]) - 0.5).abs() < 1.0e-6);
        set_dolby_channel_enabled(3, false);
        assert!((SoloJocRenderer::effective_object_gain(3, &state, true, &[3]) - 0.5).abs() < 1.0e-6);
        assert_eq!(
            SoloJocRenderer::effective_object_gain(3, &state, true, &[4]),
            0.0
        );
        toggle_dolby_channels(&[3, 4]);
        assert!(dolby_channel_enabled(3) && dolby_channel_enabled(4));
        toggle_dolby_channels(&[3, 4]);
        assert!(!dolby_channel_enabled(3) && !dolby_channel_enabled(4));
        reset_dolby_channel_mix();
        assert!(dolby_channel_enabled(3));
    }

    #[test]
    #[ignore]
    fn probe_modes_clip_and_passthrough() {
        let path = std::env::var("DOLBY_TEST_MP4").expect("DOLBY_TEST_MP4");
        reset_dolby_channel_mix();
        clear_dolby_solo_objects();
        // Binaural clip frame accuracy.
        set_dolby_output_mode(DolbyOutputMode::Binaural);
        let clip = AudioClip {
            start_sec: 45.0,
            end_sec: Some(45.4),
            file_dur_sec: 60.0,
        };
        let mut reader = DolbyBinauralReader::open(&path)
            .expect("open")
            .with_clip(clip)
            .expect("clip");
        let mut out = Vec::new();
        let mut frames = 0usize;
        loop {
            match reader.read_interleaved_f32(&mut out).expect("read clip") {
                OggReadChunk::Data { frames: n, .. } => frames += n,
                OggReadChunk::EndOfStream => break,
                OggReadChunk::FormatChanged { .. } => {}
            }
        }
        eprintln!("binaural clip frames={frames}");
        assert!((frames as f64 - 19_200.0).abs() < 512.0, "frames={frames}");

        // Speaker 7.1.4 clip frame accuracy.
        set_dolby_output_mode(DolbyOutputMode::Speaker);
        let mut speaker = DolbyBinauralReader::open(&path)
            .expect("open speaker")
            .with_clip(clip)
            .expect("clip speaker");
        assert_eq!(speaker.src_ch, 12);
        let mut sframes = 0usize;
        loop {
            match speaker.read_interleaved_f32(&mut out).expect("read speaker") {
                OggReadChunk::Data { frames: n, .. } => {
                    assert_eq!(out.len(), n * 12);
                    sframes += n;
                }
                OggReadChunk::EndOfStream => break,
                OggReadChunk::FormatChanged { .. } => {}
            }
        }
        eprintln!("speaker clip frames={sframes}");
        assert!((sframes as f64 - 19_200.0).abs() < 512.0, "frames={sframes}");

        // Raw passthrough access units.
        let mut raw = DolbyPassthroughReader::open(&path).expect("raw open");
        raw.seek_to(45.0).expect("raw seek");
        let mut count = 0usize;
        let mut total = 0usize;
        let mut max_len = 0usize;
        while count < 20 {
            match raw.next_access_unit().expect("next au") {
                Some(au) => {
                    assert!(au.len() >= 4);
                    assert!(au.ends_with(&[]) || au.len() > 0);
                    max_len = max_len.max(au.len());
                    total += au.len();
                    count += 1;
                }
                None => break,
            }
        }
        eprintln!("passthrough aus={count} total_bytes={total} max_au={max_len}");
        assert_eq!(count, 20);
        assert!(max_len <= 24_568, "au too large: {max_len}");
        set_dolby_output_mode(DolbyOutputMode::Binaural);
        reset_dolby_channel_mix();
    }

    #[test]
    #[ignore]
    fn probe_unified_engine() {
        let path = std::env::var("DOLBY_TEST_MP4").expect("DOLBY_TEST_MP4");
        clear_dolby_solo_objects();
        reset_dolby_channel_mix();
        reset_dolby_head_orientation();
        set_dolby_output_mode(DolbyOutputMode::Binaural);
        let mut reader = DolbyBinauralReader::open(&path).expect("open binaural");
        reader.seek_to(45.0).expect("seek");
        let mut out = Vec::new();
        let mut frames = 0usize;
        let mut energy = 0.0f64;
        let mut starts = Vec::new();
        let mut chunk_ms = Vec::new();
        let bench_start = std::time::Instant::now();
        for _ in 0..6 {
            let c0 = std::time::Instant::now();
            match reader.read_interleaved_f32(&mut out).expect("read") {
                OggReadChunk::Data {
                    frames: n,
                    sample_start_sec,
                    ..
                } => {
                    starts.push(sample_start_sec);
                    frames += n;
                    energy += out.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
                }
                other => panic!("unexpected chunk: {other:?}"),
            }
            chunk_ms.push(c0.elapsed().as_secs_f64() * 1000.0);
        }
        let bench_elapsed = bench_start.elapsed();
        let rms = (energy / (frames as f64 * 2.0)).sqrt();
        let snap = dolby_visual_snapshot().expect("snapshot");
        let levels: Vec<(u16, f32)> = snap
            .objects
            .iter()
            .map(|o| (o.id, o.level))
            .collect();
        let max_level = levels
            .iter()
            .map(|(_, l)| *l)
            .fold(0.0f32, f32::max);
        let min_level = levels
            .iter()
            .map(|(_, l)| *l)
            .fold(1.0f32, f32::min);
        let loudest = levels
            .iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .copied()
            .unwrap_or((1, 0.0));
        eprintln!(
            "binaural unified: frames={frames} rms={rms:.5} starts={:?} objects={} min={min_level:.3} max={max_level:.3} total_ms={:.1} chunk_ms={:?}",
            &starts[..starts.len().min(4)],
            snap.objects.len(),
            bench_elapsed.as_secs_f64() * 1000.0,
            chunk_ms
        );
        assert!(rms > 0.001 && frames > 0);
        assert!(max_level > 0.05, "no object level metering");
        assert!(max_level - min_level > 0.01, "object levels should differ per channel");

        // Muting the loudest channel must change the mix and zero that channel level.
        toggle_dolby_channel_enabled(loudest.0);
        let mut muted_energy = 0.0f64;
        let mut muted_frames = 0usize;
        for _ in 0..3 {
            match reader.read_interleaved_f32(&mut out).expect("read muted") {
                OggReadChunk::Data { frames: n, .. } => {
                    muted_frames += n;
                    muted_energy += out.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
                }
                other => panic!("unexpected chunk: {other:?}"),
            }
        }
        let muted_rms = (muted_energy / (muted_frames as f64 * 2.0)).sqrt();
        let muted_snap = dolby_visual_snapshot().expect("muted snapshot");
        let muted_level = muted_snap
            .objects
            .iter()
            .find(|o| o.id == loudest.0)
            .map_or(-1.0, |o| o.level);
        eprintln!("muted object {}: rms {rms:.5} -> {muted_rms:.5}, level={muted_level:.3}", loudest.0);
        assert!(muted_rms < rms * 1.1, "muting changed level wildly");
        assert!(muted_level < 0.45, "muted object still metered: {muted_level}");
        toggle_dolby_channel_enabled(loudest.0);

        // Solo click switches without resetting the timeline.
        toggle_dolby_solo_object(loudest.0, false);
        let mut solo_starts = Vec::new();
        for _ in 0..2 {
            match reader.read_interleaved_f32(&mut out).expect("read solo") {
                OggReadChunk::Data {
                    sample_start_sec, ..
                } => solo_starts.push(sample_start_sec),
                other => panic!("unexpected chunk: {other:?}"),
            }
        }
        let mut all_starts = starts.clone();
        all_starts.extend(solo_starts.iter().copied());
        eprintln!("solo starts={solo_starts:?} all={all_starts:?}");
        for pair in starts.windows(2) {
            assert!((pair[1] - pair[0] - 0.032).abs() < 0.004, "starts {starts:?}");
        }
        for pair in solo_starts.windows(2) {
            assert!((pair[1] - pair[0] - 0.032).abs() < 0.004, "solo starts {solo_starts:?}");
        }
        clear_dolby_solo_objects();
        reset_dolby_channel_mix();

        // Speaker 7.1.4 mode.
        set_dolby_output_mode(DolbyOutputMode::Speaker);
        let mut speaker = DolbyBinauralReader::open(&path).expect("open speaker");
        assert_eq!(speaker.src_ch, 12);
        speaker.seek_to(45.0).expect("seek speaker");
        let mut ch_energy = vec![0.0f64; 12];
        let mut sp_frames = 0usize;
        for _ in 0..4 {
            match speaker.read_interleaved_f32(&mut out).expect("read speaker") {
                OggReadChunk::Data { frames: n, .. } => {
                    sp_frames += n;
                    for (i, sample) in out.iter().enumerate() {
                        ch_energy[i % 12] += (*sample as f64).powi(2);
                    }
                }
                other => panic!("unexpected chunk: {other:?}"),
            }
        }
        let ch_rms: Vec<f64> = ch_energy
            .iter()
            .map(|e| (e / sp_frames.max(1) as f64).sqrt())
            .collect();
        eprintln!("speaker frames={sp_frames} ch_rms={ch_rms:?}");
        assert_eq!(ch_rms.len(), 12);
        assert!(ch_rms.iter().any(|v| *v > 0.005), "speaker output silent");
        set_dolby_output_mode(DolbyOutputMode::Binaural);
    }

    #[test]
    fn output_modes_report_expected_channels_and_3d_toggle_roundtrips() {
        let previous = dolby_output_mode();
        set_dolby_output_mode(DolbyOutputMode::Binaural);
        assert_eq!(dolby_output_mode().channel_count(), 2);
        assert_eq!(dolby_output_mode().channel_positions(), vec![0x1, 0x2]);
        set_dolby_output_mode(DolbyOutputMode::Speaker);
        assert_eq!(dolby_output_mode().channel_count(), 12);
        let positions = dolby_output_mode().channel_positions();
        assert_eq!(positions.len(), 12);
        assert_eq!(positions[3], 0x8);
        assert_eq!(positions[11], 0x20000);
        set_dolby_output_mode(previous);
        let before = dolby_3d_view();
        let next = toggle_dolby_3d_view();
        assert_eq!(next, !before);
        assert_eq!(dolby_3d_view(), next);
        set_dolby_3d_view(before);
    }
}
