//! Pure-Rust causal streaming neural Beat & Tempo (`AMB1`) engine.
//!
//! Four-stage zero-allocation-per-hop streaming pipeline:
//! 1. [`BpmRawFeatureExtractor`] — resamples arbitrary pre-AGC stereo PCM to 24 kHz mono
//!    with anti-aliasing Butterworth lowpass and emits 50 Hz [`RawBpmFrame`] features
//!    (32 HTK log-mel bands + frame RMS dB) over overlapping 1024-sample Hann windows.
//! 2. [`BpmCausalNormalizer`] — transforms raw frames into 64 strictly causal,
//!    volume-invariant features (32 log-mel + 32 positive mel deltas) via running EMA
//!    mean/variance normalization.
//! 3. [`BpmWeights`] / [`NeuralBpmNet`] — loads `AMB1` IEEE-754 f16 binary weights and
//!    runs a causal depthwise-separable TCN (`dilations = [1,2,4,8,16,32,64,128]`) +
//!    1-layer PyTorch-compatible GRU with dual beat activation and 161-bin tempo heads.
//! 4. [`BpmStreamingDecoder`] / [`BpmEngine`] — fuses the decayed sharpness-weighted tempo
//!    posterior with complex Fourier comb verification, sub-0.1 BPM refinement, causal
//!    peak picking, and a phase-locked beat clock.

use std::f32::consts::PI as PI_F32;
use std::f64::consts::{PI as PI_F64, SQRT_2};
use std::sync::Arc;

use once_cell::sync::Lazy;

use crate::audio_viz::fft_radix2_in_place;
use crate::chorus_detector::f16_to_f32;

pub const BPM_SR: u32 = 24_000;
pub const BPM_HOP: usize = 480;
pub const BPM_FFT: usize = 1_024;
pub const BPM_DT_SEC: f32 = 0.02;
pub const MEL_BANDS: usize = 32;
pub const NORM_DIM: usize = 64;
pub const HALF_FFT_BINS: usize = BPM_FFT / 2 + 1;
pub const AUDIBLE_RMS_DB_GATE: f32 = -72.0;
pub const DEFAULT_BPM: f32 = 120.0;
pub const AMB1_MAGIC: [u8; 4] = *b"AMB1";
pub const EMBEDDED_BPM_WEIGHTS_BYTES: &[u8] = include_bytes!("assets/bpm_beat_v1.bin");

static EMBEDDED_BPM_WEIGHTS: Lazy<Arc<BpmWeights>> = Lazy::new(|| {
    Arc::new(
        BpmWeights::from_bytes(EMBEDDED_BPM_WEIGHTS_BYTES)
            .expect("embedded assets/bpm_beat_v1.bin must be valid AMB1 weights"),
    )
});

pub fn embedded_bpm_weights() -> Arc<BpmWeights> {
    Arc::clone(&EMBEDDED_BPM_WEIGHTS)
}

const LPF_CUTOFF_HZ: f64 = 10_800.0;
const MEL_MIN_HZ: f64 = 40.0;
const MEL_MAX_HZ: f64 = 11_500.0;
const LOG_MEL_EPS: f64 = 1e-20;

const NORM_TAU_LONG_SEC: f64 = 6.0;
const NORM_VAR_EPS: f64 = 0.05;
const NORM_CLIP: f64 = 6.0;

const AMB1_VERSION: u32 = 1;
const MAX_HIDDEN_DIM: usize = 256;
const MAX_TCN_BLOCKS: usize = 12;
const MAX_DILATION: usize = 512;
const MAX_BPM_BINS: usize = 512;
const LAYER_NORM_EPS: f32 = 1e-5;

const DECODER_EVAL_STRIDE: u64 = 15;
const DECODER_BEAT_HIST_CAP: usize = 400;

// ============================================================================
// Stage 1: BpmRawFeatureExtractor (24 kHz Mono, 50 Hz Hop, 32 HTK Log-Mel)
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RawBpmFrame {
    pub log_mel: [f32; MEL_BANDS],
    pub rms_db: f32,
}

#[derive(Clone, Copy, Debug)]
struct BiquadLowpass {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl BiquadLowpass {
    fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn butterworth_lowpass(cutoff_hz: f64, sample_rate: f64) -> Self {
        let fc = cutoff_hz.min(0.45 * sample_rate).max(1.0);
        let w0 = 2.0 * PI_F64 * fc / sample_rate;
        let (sin_w0, cos_w0) = w0.sin_cos();
        let alpha = sin_w0 / SQRT_2;
        let a0 = 1.0 + alpha;
        let b0 = ((1.0 - cos_w0) * 0.5) / a0;
        let b1 = (1.0 - cos_w0) / a0;
        let b2 = b0;
        let a1 = (-2.0 * cos_w0) / a0;
        let a2 = (1.0 - alpha) / a0;
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[derive(Clone, Debug)]
struct MonoResampler {
    eff_sr: f64,
    use_lpf: bool,
    step: f64,
    phase: f64,
    has_prev: bool,
    prev: f64,
    lpf: BiquadLowpass,
}

impl MonoResampler {
    fn new() -> Self {
        Self {
            eff_sr: 0.0,
            use_lpf: false,
            step: 1.0,
            phase: 0.0,
            has_prev: false,
            prev: 0.0,
            lpf: BiquadLowpass::identity(),
        }
    }

    fn reset(&mut self) {
        self.eff_sr = 0.0;
        self.use_lpf = false;
        self.step = 1.0;
        self.phase = 0.0;
        self.has_prev = false;
        self.prev = 0.0;
        self.lpf.reset();
    }

    fn configure(&mut self, eff_sr: f64) {
        if (self.eff_sr - eff_sr).abs() < 1e-6 {
            return;
        }
        self.eff_sr = eff_sr;
        self.phase = 0.0;
        self.has_prev = false;
        self.prev = 0.0;
        self.step = eff_sr / (BPM_SR as f64);
        if eff_sr > (BPM_SR as f64) + 1e-3 {
            self.lpf = BiquadLowpass::butterworth_lowpass(LPF_CUTOFF_HZ, eff_sr);
            self.use_lpf = true;
        } else {
            self.lpf = BiquadLowpass::identity();
            self.use_lpf = false;
        }
    }

    #[inline]
    fn push_stereo<F: FnMut(f32)>(&mut self, stereo_pcm: &[[f32; 2]], eff_sr: f64, mut emit: F) {
        if !eff_sr.is_finite() || eff_sr <= 0.0 || stereo_pcm.is_empty() {
            return;
        }
        self.configure(eff_sr);

        if (eff_sr - (BPM_SR as f64)).abs() < 1e-6 {
            for &[raw_l, raw_r] in stereo_pcm {
                let l = if raw_l.is_finite() { raw_l } else { 0.0 };
                let r = if raw_r.is_finite() { raw_r } else { 0.0 };
                emit(0.5 * (l + r));
            }
            return;
        }

        for &[raw_l, raw_r] in stereo_pcm {
            let l = if raw_l.is_finite() { raw_l as f64 } else { 0.0 };
            let r = if raw_r.is_finite() { raw_r as f64 } else { 0.0 };
            let mono = 0.5 * (l + r);
            let cur = if self.use_lpf {
                self.lpf.process(mono)
            } else {
                mono
            };

            if !self.has_prev {
                self.prev = cur;
                self.has_prev = true;
                self.phase = 0.0;
                continue;
            }

            let prev = self.prev;
            let dm = cur - prev;
            while self.phase < 1.0 {
                emit((prev + dm * self.phase) as f32);
                self.phase += self.step;
            }
            self.phase -= 1.0;
            self.prev = cur;
        }
    }
}

#[derive(Clone, Debug)]
struct MelBandFilter {
    start_bin: usize,
    weights: Vec<f32>,
}

fn hz_to_mel_htk(hz: f64) -> f64 {
    2595.0 * (1.0 + hz / 700.0).log10()
}

fn mel_to_hz_htk(mel: f64) -> f64 {
    700.0 * (10.0_f64.powf(mel / 2595.0) - 1.0)
}

fn build_mel_filterbank() -> Vec<MelBandFilter> {
    let mel_min = hz_to_mel_htk(MEL_MIN_HZ);
    let mel_max = hz_to_mel_htk(MEL_MAX_HZ);
    let mut hz_points = [0.0f64; MEL_BANDS + 2];
    let denom = (MEL_BANDS + 1) as f64;
    for (i, slot) in hz_points.iter_mut().enumerate() {
        let mel = mel_min + (mel_max - mel_min) * (i as f64) / denom;
        *slot = mel_to_hz_htk(mel);
    }

    let bin_hz = (BPM_SR as f64) / (BPM_FFT as f64);
    let mut filters = Vec::with_capacity(MEL_BANDS);
    for b in 0..MEL_BANDS {
        let f_left = hz_points[b];
        let f_center = hz_points[b + 1];
        let f_right = hz_points[b + 2];

        let mut start_bin: Option<usize> = None;
        let mut raw_weights: Vec<f64> = Vec::new();
        let mut sum_w = 0.0f64;

        for k in 0..HALF_FFT_BINS {
            let f_k = (k as f64) * bin_hz;
            if f_k <= f_left || f_k >= f_right {
                continue;
            }
            let w = if f_k <= f_center {
                (f_k - f_left) / (f_center - f_left)
            } else {
                (f_right - f_k) / (f_right - f_center)
            };
            if w > 0.0 {
                if start_bin.is_none() {
                    start_bin = Some(k);
                }
                raw_weights.push(w);
                sum_w += w;
            }
        }

        if let (Some(start), true) = (start_bin, sum_w > 0.0) {
            let weights = raw_weights.into_iter().map(|w| (w / sum_w) as f32).collect();
            filters.push(MelBandFilter {
                start_bin: start,
                weights,
            });
        } else {
            let nearest = (f_center / bin_hz)
                .round()
                .clamp(0.0, (HALF_FFT_BINS - 1) as f64) as usize;
            filters.push(MelBandFilter {
                start_bin: nearest,
                weights: vec![1.0],
            });
        }
    }
    filters
}

fn build_hann_window() -> Vec<f32> {
    let n = BPM_FFT as f32;
    (0..BPM_FFT)
        .map(|i| 0.5 * (1.0 - (2.0 * PI_F32 * (i as f32) / n).cos()))
        .collect()
}

pub struct BpmRawFeatureExtractor {
    resampler: MonoResampler,
    ring: Vec<f32>,
    ring_pos: usize,
    hop_count: usize,
    hann: Vec<f32>,
    mel_filters: Vec<MelBandFilter>,
    fft_re: Vec<f32>,
    fft_im: Vec<f32>,
    power: Vec<f32>,
}

impl Default for BpmRawFeatureExtractor {
    fn default() -> Self {
        Self::new()
    }
}

impl BpmRawFeatureExtractor {
    pub fn new() -> Self {
        Self {
            resampler: MonoResampler::new(),
            ring: vec![0.0; BPM_FFT],
            ring_pos: 0,
            hop_count: 0,
            hann: build_hann_window(),
            mel_filters: build_mel_filterbank(),
            fft_re: vec![0.0; BPM_FFT],
            fft_im: vec![0.0; BPM_FFT],
            power: vec![0.0; HALF_FFT_BINS],
        }
    }

    pub fn reset(&mut self) {
        self.resampler.reset();
        self.ring.fill(0.0);
        self.ring_pos = 0;
        self.hop_count = 0;
    }

    /// Pushes pre-AGC stereo PCM samples and invokes `on_frame` on every 50 Hz hop (`480` samples
    /// at `24 kHz`). Performs zero heap allocations.
    pub fn push_pcm<F: FnMut(RawBpmFrame)>(
        &mut self,
        stereo_pcm: &[[f32; 2]],
        sample_rate: u32,
        on_frame: F,
    ) {
        if sample_rate == 0 || stereo_pcm.is_empty() {
            return;
        }
        self.push_stereo_pcm_f64(stereo_pcm, sample_rate as f64, on_frame);
    }

    /// Pushes stereo PCM at an arbitrary effective sample rate (`f64`) and invokes `on_frame`
    /// on every 50 Hz hop. Performs zero heap allocations.
    pub fn push_stereo_pcm_f64<F: FnMut(RawBpmFrame)>(
        &mut self,
        stereo_pcm: &[[f32; 2]],
        eff_sr: f64,
        mut on_frame: F,
    ) {
        let resampler = &mut self.resampler;
        let ring = &mut self.ring;
        let ring_pos = &mut self.ring_pos;
        let hop_count = &mut self.hop_count;
        let hann = &self.hann;
        let mel_filters = &self.mel_filters;
        let fft_re = &mut self.fft_re;
        let fft_im = &mut self.fft_im;
        let power = &mut self.power;

        resampler.push_stereo(stereo_pcm, eff_sr, |m| {
            ring[*ring_pos] = m;
            *ring_pos = (*ring_pos + 1) & (BPM_FFT - 1);
            *hop_count += 1;
            if *hop_count >= BPM_HOP {
                *hop_count = 0;
                let frame = compute_raw_bpm_frame(
                    ring,
                    *ring_pos,
                    hann,
                    mel_filters,
                    fft_re,
                    fft_im,
                    power,
                );
                on_frame(frame);
            }
        });
    }
}

fn compute_raw_bpm_frame(
    ring: &[f32],
    ring_pos: usize,
    hann: &[f32],
    mel_filters: &[MelBandFilter],
    fft_re: &mut [f32],
    fft_im: &mut [f32],
    power: &mut [f32],
) -> RawBpmFrame {
    let mask = BPM_FFT - 1;
    let mut sum_m2 = 0.0f64;
    for i in 0..BPM_FFT {
        let m = ring[(ring_pos + i) & mask];
        sum_m2 += (m as f64) * (m as f64);
        fft_re[i] = m * hann[i];
        fft_im[i] = 0.0;
    }
    let mean_m2 = sum_m2 / (BPM_FFT as f64);
    let rms_db = (10.0 * (mean_m2 + 1e-10).log10()).clamp(-90.0, 0.0) as f32;

    fft_radix2_in_place(fft_re, fft_im);

    let inv_n2 = 1.0f64 / ((BPM_FFT * BPM_FFT) as f64);
    for k in 0..HALF_FFT_BINS {
        let re = fft_re[k] as f64;
        let im = fft_im[k] as f64;
        power[k] = ((re * re + im * im) * inv_n2) as f32;
    }

    let mut log_mel = [0.0f32; MEL_BANDS];
    for (b, filter) in mel_filters.iter().enumerate() {
        let mut band_power = 0.0f64;
        for (offset, &w) in filter.weights.iter().enumerate() {
            band_power += (power[filter.start_bin + offset] as f64) * (w as f64);
        }
        log_mel[b] = (band_power + LOG_MEL_EPS).ln() as f32;
    }

    RawBpmFrame { log_mel, rms_db }
}

// ============================================================================
// Stage 2: BpmCausalNormalizer (64-dim Strictly Causal Volume-Invariant)
// ============================================================================

pub struct BpmCausalNormalizer {
    audible_frames: u64,
    has_prev_mel: bool,
    prev_log_mel: [f64; MEL_BANDS],
    mu: [f64; NORM_DIM],
    var: [f64; NORM_DIM],
    alpha_long: f64,
}

impl Default for BpmCausalNormalizer {
    fn default() -> Self {
        Self::new()
    }
}

impl BpmCausalNormalizer {
    pub fn new() -> Self {
        Self {
            audible_frames: 0,
            has_prev_mel: false,
            prev_log_mel: [0.0; MEL_BANDS],
            mu: [0.0; NORM_DIM],
            var: [1.0; NORM_DIM],
            alpha_long: 1.0 - (-(BPM_DT_SEC as f64) / NORM_TAU_LONG_SEC).exp(),
        }
    }

    pub fn reset(&mut self) {
        self.audible_frames = 0;
        self.has_prev_mel = false;
        self.prev_log_mel = [0.0; MEL_BANDS];
        self.mu = [0.0; NORM_DIM];
        self.var = [1.0; NORM_DIM];
    }

    /// Normalizes one 50 Hz [`RawBpmFrame`] into 64 strictly causal, volume-invariant features.
    /// Performs zero heap allocations.
    pub fn push_frame(&mut self, frame: &RawBpmFrame) -> [f32; NORM_DIM] {
        if !frame.rms_db.is_finite() || frame.rms_db <= AUDIBLE_RMS_DB_GATE {
            self.has_prev_mel = false;
            return [0.0; NORM_DIM];
        }

        let mut raw = [0.0f64; NORM_DIM];
        for b in 0..MEL_BANDS {
            let v = if frame.log_mel[b].is_finite() {
                frame.log_mel[b] as f64
            } else {
                -46.0
            };
            raw[b] = v;
            raw[MEL_BANDS + b] = if self.has_prev_mel {
                (v - self.prev_log_mel[b]).max(0.0)
            } else {
                0.0
            };
            self.prev_log_mel[b] = v;
        }
        self.has_prev_mel = true;
        self.audible_frames += 1;

        if self.audible_frames == 1 {
            self.mu = raw;
            self.var = [1.0; NORM_DIM];
            return [0.0; NORM_DIM];
        }

        let alpha = self.alpha_long.max(1.0 / (self.audible_frames as f64));
        let one_minus_a = 1.0 - alpha;
        let mut out = [0.0f32; NORM_DIM];
        for j in 0..NORM_DIM {
            let diff = raw[j] - self.mu[j];
            self.mu[j] += alpha * diff;
            self.var[j] = one_minus_a * self.var[j] + alpha * diff * diff;
            let std = (self.var[j] + NORM_VAR_EPS).sqrt();
            out[j] = ((raw[j] - self.mu[j]) / std).clamp(-NORM_CLIP, NORM_CLIP) as f32;
        }
        out
    }
}

// ============================================================================
// Stage 3: AMB1 Binary Weights Loader & Causal TCN + GRU Neural Network
// ============================================================================

struct ByteReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> ByteReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_exact<const N: usize>(&mut self, label: &str) -> Result<[u8; N], String> {
        if self.remaining() < N {
            return Err(format!("AMB1 unexpected EOF while reading {label}"));
        }
        let mut buf = [0u8; N];
        buf.copy_from_slice(&self.data[self.pos..self.pos + N]);
        self.pos += N;
        Ok(buf)
    }

    fn read_u32(&mut self, label: &str) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.read_exact::<4>(label)?))
    }

    fn read_f32_finite(&mut self, label: &str) -> Result<f32, String> {
        let v = f32::from_le_bytes(self.read_exact::<4>(label)?);
        if !v.is_finite() {
            return Err(format!("AMB1 non-finite f32 header field {label}: {v}"));
        }
        Ok(v)
    }

    fn read_f16_vec(&mut self, len: usize, label: &str) -> Result<Vec<f32>, String> {
        let byte_len = len
            .checked_mul(2)
            .ok_or_else(|| format!("AMB1 tensor length overflow for {label}"))?;
        if self.remaining() < byte_len {
            return Err(format!(
                "AMB1 unexpected EOF reading f16[{len}] {label} (remaining={} bytes)",
                self.remaining()
            ));
        }
        let slice = &self.data[self.pos..self.pos + byte_len];
        self.pos += byte_len;
        let mut out = Vec::with_capacity(len);
        for chunk in slice.chunks_exact(2) {
            let v = f16_to_f32(u16::from_le_bytes([chunk[0], chunk[1]]));
            if !v.is_finite() {
                return Err(format!("AMB1 non-finite f16 weight in {label}"));
            }
            out.push(v);
        }
        Ok(out)
    }
}

struct TcnBlockWeights {
    dilation: usize,
    ln_gamma: Vec<f32>,
    ln_beta: Vec<f32>,
    dw_w: Vec<f32>,
    dw_b: Vec<f32>,
    pw_w: Vec<f32>,
    pw_b: Vec<f32>,
}

pub struct BpmWeights {
    in_dim: usize,
    hidden_dim: usize,
    num_bpm_bins: usize,
    fps: u32,
    bpm_min: f32,
    bpm_step: f32,
    temp_beat: f32,
    temp_tempo: f32,
    beat_thresh: f32,
    comb_blend: f32,
    belief_tau_sec: f32,
    stem_w: Vec<f32>,
    stem_b: Vec<f32>,
    stem_ln_gamma: Vec<f32>,
    stem_ln_beta: Vec<f32>,
    tcn_blocks: Vec<TcnBlockWeights>,
    gru_w_ih: Vec<f32>,
    gru_w_hh: Vec<f32>,
    gru_b_ih: Vec<f32>,
    gru_b_hh: Vec<f32>,
    head_ln_gamma: Vec<f32>,
    head_ln_beta: Vec<f32>,
    head_beat_w: Vec<f32>,
    head_beat_b: f32,
    head_tempo_w: Vec<f32>,
    head_tempo_b: Vec<f32>,
}

impl BpmWeights {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let mut r = ByteReader::new(bytes);
        let magic = r.read_exact::<4>("magic")?;
        if magic != AMB1_MAGIC {
            return Err(format!("invalid AMB1 magic: {magic:?}"));
        }
        let version = r.read_u32("version")?;
        if version != AMB1_VERSION {
            return Err(format!("unsupported AMB1 version: {version}"));
        }
        let in_dim = r.read_u32("in_dim")? as usize;
        if in_dim != NORM_DIM {
            return Err(format!("AMB1 expected in_dim={NORM_DIM}, got {in_dim}"));
        }
        let hidden_dim = r.read_u32("hidden_dim")? as usize;
        if !(1..=MAX_HIDDEN_DIM).contains(&hidden_dim) {
            return Err(format!(
                "AMB1 hidden_dim out of range 1..={MAX_HIDDEN_DIM}: {hidden_dim}"
            ));
        }
        let num_blocks = r.read_u32("num_tcn_blocks")? as usize;
        if !(1..=MAX_TCN_BLOCKS).contains(&num_blocks) {
            return Err(format!(
                "AMB1 num_tcn_blocks out of range 1..={MAX_TCN_BLOCKS}: {num_blocks}"
            ));
        }
        let num_bpm_bins = r.read_u32("num_bpm_bins")? as usize;
        if !(2..=MAX_BPM_BINS).contains(&num_bpm_bins) {
            return Err(format!(
                "AMB1 num_bpm_bins out of range 2..={MAX_BPM_BINS}: {num_bpm_bins}"
            ));
        }
        let fps = r.read_u32("fps")?;
        if !(1..=200).contains(&fps) {
            return Err(format!("AMB1 fps out of range 1..=200: {fps}"));
        }

        let mut dilations = Vec::with_capacity(num_blocks);
        for i in 0..num_blocks {
            let d = r.read_u32("dilation")? as usize;
            if !(1..=MAX_DILATION).contains(&d) {
                return Err(format!(
                    "AMB1 dilations[{i}] out of range 1..={MAX_DILATION}: {d}"
                ));
            }
            dilations.push(d);
        }

        let bpm_min = r.read_f32_finite("bpm_min")?;
        let bpm_step = r.read_f32_finite("bpm_step")?;
        let temp_beat = r.read_f32_finite("temp_beat")?;
        let temp_tempo = r.read_f32_finite("temp_tempo")?;
        let beat_thresh = r.read_f32_finite("beat_thresh")?;
        let comb_blend = r.read_f32_finite("comb_blend")?;
        let belief_tau_sec = r.read_f32_finite("belief_tau_sec")?;
        let _reserved = r.read_f32_finite("reserved")?;

        if bpm_min <= 0.0 || bpm_step <= 0.0 {
            return Err(format!(
                "AMB1 invalid bpm grid: bpm_min={bpm_min}, bpm_step={bpm_step}"
            ));
        }
        if temp_beat <= 0.0 || temp_tempo <= 0.0 {
            return Err(format!(
                "AMB1 invalid calibration temperatures: beat={temp_beat}, tempo={temp_tempo}"
            ));
        }
        if !(0.0..=1.0).contains(&beat_thresh) || !(0.0..=1.0).contains(&comb_blend) {
            return Err(format!(
                "AMB1 beat_thresh/comb_blend out of [0, 1]: ({beat_thresh}, {comb_blend})"
            ));
        }
        if belief_tau_sec <= 0.0 {
            return Err(format!("AMB1 non-positive belief_tau_sec: {belief_tau_sec}"));
        }

        let stem_w = r.read_f16_vec(hidden_dim * in_dim, "stem_w")?;
        let stem_b = r.read_f16_vec(hidden_dim, "stem_b")?;
        let stem_ln_gamma = r.read_f16_vec(hidden_dim, "stem_ln_gamma")?;
        let stem_ln_beta = r.read_f16_vec(hidden_dim, "stem_ln_beta")?;

        let mut tcn_blocks = Vec::with_capacity(num_blocks);
        for (idx, d) in dilations.into_iter().enumerate() {
            tcn_blocks.push(TcnBlockWeights {
                dilation: d,
                ln_gamma: r.read_f16_vec(hidden_dim, &format!("tcn[{idx}].ln_gamma"))?,
                ln_beta: r.read_f16_vec(hidden_dim, &format!("tcn[{idx}].ln_beta"))?,
                dw_w: r.read_f16_vec(hidden_dim * 3, &format!("tcn[{idx}].dw_w"))?,
                dw_b: r.read_f16_vec(hidden_dim, &format!("tcn[{idx}].dw_b"))?,
                pw_w: r.read_f16_vec(hidden_dim * hidden_dim, &format!("tcn[{idx}].pw_w"))?,
                pw_b: r.read_f16_vec(hidden_dim, &format!("tcn[{idx}].pw_b"))?,
            });
        }

        let gru_w_ih = r.read_f16_vec(3 * hidden_dim * hidden_dim, "gru_w_ih")?;
        let gru_w_hh = r.read_f16_vec(3 * hidden_dim * hidden_dim, "gru_w_hh")?;
        let gru_b_ih = r.read_f16_vec(3 * hidden_dim, "gru_b_ih")?;
        let gru_b_hh = r.read_f16_vec(3 * hidden_dim, "gru_b_hh")?;

        let head_ln_gamma = r.read_f16_vec(hidden_dim, "head_ln_gamma")?;
        let head_ln_beta = r.read_f16_vec(hidden_dim, "head_ln_beta")?;
        let head_beat_w = r.read_f16_vec(hidden_dim, "head_beat_w")?;
        let head_beat_b = r.read_f16_vec(1, "head_beat_b")?[0];
        let head_tempo_w = r.read_f16_vec(num_bpm_bins * hidden_dim, "head_tempo_w")?;
        let head_tempo_b = r.read_f16_vec(num_bpm_bins, "head_tempo_b")?;

        if r.remaining() != 0 {
            return Err(format!(
                "AMB1 unexpected trailing bytes: {} unread",
                r.remaining()
            ));
        }

        Ok(Self {
            in_dim,
            hidden_dim,
            num_bpm_bins,
            fps,
            bpm_min,
            bpm_step,
            temp_beat,
            temp_tempo,
            beat_thresh,
            comb_blend,
            belief_tau_sec,
            stem_w,
            stem_b,
            stem_ln_gamma,
            stem_ln_beta,
            tcn_blocks,
            gru_w_ih,
            gru_w_hh,
            gru_b_ih,
            gru_b_hh,
            head_ln_gamma,
            head_ln_beta,
            head_beat_w,
            head_beat_b,
            head_tempo_w,
            head_tempo_b,
        })
    }

    pub fn in_dim(&self) -> usize {
        self.in_dim
    }

    pub fn hidden_dim(&self) -> usize {
        self.hidden_dim
    }

    pub fn num_tcn_blocks(&self) -> usize {
        self.tcn_blocks.len()
    }

    pub fn num_bpm_bins(&self) -> usize {
        self.num_bpm_bins
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn dilations(&self) -> Vec<usize> {
        self.tcn_blocks.iter().map(|b| b.dilation).collect()
    }

    pub fn bpm_min(&self) -> f32 {
        self.bpm_min
    }

    pub fn bpm_step(&self) -> f32 {
        self.bpm_step
    }

    pub fn temp_beat(&self) -> f32 {
        self.temp_beat
    }

    pub fn temp_tempo(&self) -> f32 {
        self.temp_tempo
    }

    pub fn beat_thresh(&self) -> f32 {
        self.beat_thresh
    }

    pub fn comb_blend(&self) -> f32 {
        self.comb_blend
    }

    pub fn belief_tau_sec(&self) -> f32 {
        self.belief_tau_sec
    }
}

struct TcnBlockState {
    dilation: usize,
    ring_slots: usize,
    pos: usize,
    ring: Vec<f32>,
}

impl TcnBlockState {
    fn new(dilation: usize, hidden_dim: usize) -> Self {
        let ring_slots = 2 * dilation + 1;
        Self {
            dilation,
            ring_slots,
            pos: 0,
            ring: vec![0.0; ring_slots * hidden_dim],
        }
    }

    fn reset(&mut self) {
        self.pos = 0;
        self.ring.fill(0.0);
    }
}

pub struct NeuralBpmNet {
    weights: Arc<BpmWeights>,
    tcn_states: Vec<TcnBlockState>,
    gru_h: Vec<f32>,
    buf_h: Vec<f32>,
    buf_norm: Vec<f32>,
    buf_dw: Vec<f32>,
    buf_pw: Vec<f32>,
    buf_gi: Vec<f32>,
    buf_gh: Vec<f32>,
    buf_head: Vec<f32>,
    tempo_probs: Vec<f32>,
}

impl NeuralBpmNet {
    pub fn new(weights: Arc<BpmWeights>) -> Self {
        let h = weights.hidden_dim;
        let tcn_states = weights
            .tcn_blocks
            .iter()
            .map(|b| TcnBlockState::new(b.dilation, h))
            .collect();
        let num_bins = weights.num_bpm_bins;
        Self {
            weights,
            tcn_states,
            gru_h: vec![0.0; h],
            buf_h: vec![0.0; h],
            buf_norm: vec![0.0; h],
            buf_dw: vec![0.0; h],
            buf_pw: vec![0.0; h],
            buf_gi: vec![0.0; 3 * h],
            buf_gh: vec![0.0; 3 * h],
            buf_head: vec![0.0; h],
            tempo_probs: vec![0.0; num_bins],
        }
    }

    pub fn weights(&self) -> &BpmWeights {
        &self.weights
    }

    pub fn reset(&mut self) {
        for s in &mut self.tcn_states {
            s.reset();
        }
        self.gru_h.fill(0.0);
        self.buf_h.fill(0.0);
        self.buf_norm.fill(0.0);
        self.buf_dw.fill(0.0);
        self.buf_pw.fill(0.0);
        self.buf_gi.fill(0.0);
        self.buf_gh.fill(0.0);
        self.buf_head.fill(0.0);
        self.tempo_probs.fill(0.0);
    }

    /// Runs one strictly causal neural step (`stem -> 8x TCN -> 1-layer GRU -> dual heads`)
    /// returning `(beat_prob, tempo_probs)`. Performs zero heap allocations.
    pub fn step(&mut self, features: &[f32; NORM_DIM]) -> (f32, &[f32]) {
        let w = &self.weights;
        let h = w.hidden_dim;

        // 1. Stem Linear + LayerNorm + SiLU.
        linear_add(
            features,
            &w.stem_w,
            &w.stem_b,
            &mut self.buf_norm,
            h,
            w.in_dim,
        );
        layer_norm(
            &self.buf_norm,
            &w.stem_ln_gamma,
            &w.stem_ln_beta,
            &mut self.buf_h,
        );
        for v in &mut self.buf_h {
            *v = silu(*v);
        }

        // 2. Causal Pre-Norm Depthwise-Separable TCN blocks.
        for (bw, bs) in w.tcn_blocks.iter().zip(self.tcn_states.iter_mut()) {
            layer_norm(&self.buf_h, &bw.ln_gamma, &bw.ln_beta, &mut self.buf_norm);
            let slots = bs.ring_slots;
            let pos = bs.pos;
            let dst = pos * h;
            bs.ring[dst..dst + h].copy_from_slice(&self.buf_norm);

            let off_t = pos * h;
            let off_td = ((pos + slots - bs.dilation) % slots) * h;
            let off_t2d = ((pos + slots - 2 * bs.dilation) % slots) * h;

            for c in 0..h {
                let kb = c * 3;
                let acc = bw.dw_b[c]
                    + bw.dw_w[kb] * bs.ring[off_t2d + c]
                    + bw.dw_w[kb + 1] * bs.ring[off_td + c]
                    + bw.dw_w[kb + 2] * bs.ring[off_t + c];
                self.buf_dw[c] = silu(acc);
            }
            bs.pos = (pos + 1) % slots;

            linear_add(&self.buf_dw, &bw.pw_w, &bw.pw_b, &mut self.buf_pw, h, h);
            for c in 0..h {
                self.buf_h[c] += self.buf_pw[c];
            }
        }

        // 3. 1-layer PyTorch-compatible GRU (gate order: [r, z, n]).
        linear_add(
            &self.buf_h,
            &w.gru_w_ih,
            &w.gru_b_ih,
            &mut self.buf_gi,
            3 * h,
            h,
        );
        linear_add(
            &self.gru_h,
            &w.gru_w_hh,
            &w.gru_b_hh,
            &mut self.buf_gh,
            3 * h,
            h,
        );
        for c in 0..h {
            let r = sigmoid(self.buf_gi[c] + self.buf_gh[c]);
            let z = sigmoid(self.buf_gi[h + c] + self.buf_gh[h + c]);
            let n = (self.buf_gi[2 * h + c] + r * self.buf_gh[2 * h + c]).tanh();
            self.gru_h[c] = (1.0 - z) * n + z * self.gru_h[c];
        }

        // 4. Head LayerNorm + Beat & Tempo heads.
        layer_norm(
            &self.gru_h,
            &w.head_ln_gamma,
            &w.head_ln_beta,
            &mut self.buf_head,
        );

        let mut beat_logit = w.head_beat_b;
        for c in 0..h {
            beat_logit += w.head_beat_w[c] * self.buf_head[c];
        }
        let beat_prob = sigmoid(beat_logit / w.temp_beat);

        let nb = w.num_bpm_bins;
        let inv_t = 1.0 / w.temp_tempo;
        let mut max_l = f32::NEG_INFINITY;
        for b in 0..nb {
            let row = &w.head_tempo_w[b * h..(b + 1) * h];
            let mut acc = w.head_tempo_b[b];
            for c in 0..h {
                acc += row[c] * self.buf_head[c];
            }
            let v = acc * inv_t;
            self.tempo_probs[b] = v;
            if v > max_l {
                max_l = v;
            }
        }
        let mut sum_e = 0.0f32;
        for v in &mut self.tempo_probs {
            let e = (*v - max_l).exp();
            *v = e;
            sum_e += e;
        }
        let inv_s = 1.0 / sum_e.max(1e-12);
        for v in &mut self.tempo_probs {
            *v *= inv_s;
        }

        (beat_prob, &self.tempo_probs)
    }
}

#[inline]
fn linear_add(x: &[f32], w: &[f32], b: &[f32], out: &mut [f32], out_dim: usize, in_dim: usize) {
    for o in 0..out_dim {
        let row = &w[o * in_dim..(o + 1) * in_dim];
        let mut acc = b[o];
        for i in 0..in_dim {
            acc += row[i] * x[i];
        }
        out[o] = acc;
    }
}

#[inline]
fn layer_norm(x: &[f32], gamma: &[f32], beta: &[f32], out: &mut [f32]) {
    let n = x.len() as f32;
    let mut sum = 0.0f32;
    for &v in x {
        sum += v;
    }
    let mean = sum / n;
    let mut var_sum = 0.0f32;
    for &v in x {
        let d = v - mean;
        var_sum += d * d;
    }
    let inv_std = 1.0 / (var_sum / n + LAYER_NORM_EPS).sqrt();
    for i in 0..x.len() {
        out[i] = (x[i] - mean) * inv_std * gamma[i] + beta[i];
    }
}

#[inline]
fn sigmoid(x: f32) -> f32 {
    if x >= 0.0 {
        1.0 / (1.0 + (-x).exp())
    } else {
        let e = x.exp();
        e / (1.0 + e)
    }
}

#[inline]
fn silu(x: f32) -> f32 {
    x * sigmoid(x)
}

// ============================================================================
// Stage 4: BpmStreamingDecoder, BpmSnapshot & BpmEngine
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BpmSnapshot {
    /// Decoded tempo estimate in BPM (`[55.0, 215.0]`, defaults to `120.0` before lock).
    pub bpm: f32,
    /// Phase-locked beat clock in `[0.0, 1.0)` (`0.0` = beat downbeat).
    pub beat_phase: f32,
    /// Monotonic counter incremented on each causal neural beat peak (`0` before first beat / after reset).
    pub beat_seq: u64,
    /// Latest neural beat activation probability in `[0.0, 1.0]` (`0.0` during silence).
    pub beat_prob: f32,
    /// Smoothed tempo posterior concentration in `[0.0, 1.0]`.
    pub confidence: f32,
    /// `true` once the decoder has completed its initial tempo lock (`>= 0.5 s` of audible audio).
    pub locked: bool,
    /// `true` if a causal neural beat peak fired during the latest step/batch.
    pub beat_triggered: bool,
    /// Emitted causal beat timestamp in seconds (`t * dt`) when `beat_triggered` is `true`.
    pub last_beat_time_sec: Option<f32>,
}

impl Default for BpmSnapshot {
    fn default() -> Self {
        Self {
            bpm: DEFAULT_BPM,
            beat_phase: 0.0,
            beat_seq: 0,
            beat_prob: 0.0,
            confidence: 0.0,
            locked: false,
            beat_triggered: false,
            last_beat_time_sec: None,
        }
    }
}

pub struct BpmStreamingDecoder {
    bpm_min: f64,
    bpm_step: f64,
    num_bins: usize,
    fps: f64,
    frame_dt: f64,
    alpha_steady: f64,
    comb_blend: f64,
    beat_thresh: f64,
    eval_stride: u64,
    beat_hist_cap: usize,
    belief: Vec<f64>,
    s_bel: Vec<f64>,
    beat_hist: Vec<f32>,
    bh_linear: Vec<f64>,
    peaks_scratch: Vec<(f64, usize)>,
    hist_len: usize,
    hist_pos: usize,
    audible_frames: u64,
    cur_bpm: f64,
    has_locked: bool,
    cand_streak_bpm: f64,
    cand_streak_cnt: usize,
    beat_phase: f64,
    fourier_phase_anchor: f64,
    has_fourier_phase: bool,
    p_prev2: f64,
    p_prev1: f64,
    frames_since_beat: usize,
    recent_beat_peak: f64,
    beat_seq: u64,
    confidence: f32,
    t_idx: u64,
    current: BpmSnapshot,
}

impl BpmStreamingDecoder {
    pub fn new(w: &BpmWeights) -> Self {
        let nb = w.num_bpm_bins;
        let cap = DECODER_BEAT_HIST_CAP;
        let fps = w.fps as f64;
        let frame_dt = 1.0 / fps;
        Self {
            bpm_min: w.bpm_min as f64,
            bpm_step: w.bpm_step as f64,
            num_bins: nb,
            fps,
            frame_dt,
            alpha_steady: 1.0 - (-frame_dt / (w.belief_tau_sec as f64).max(0.2)).exp(),
            comb_blend: w.comb_blend as f64,
            beat_thresh: w.beat_thresh as f64,
            eval_stride: DECODER_EVAL_STRIDE,
            beat_hist_cap: cap,
            belief: vec![0.0; nb],
            s_bel: vec![0.0; nb],
            beat_hist: vec![0.0; cap],
            bh_linear: Vec::with_capacity(cap),
            peaks_scratch: Vec::with_capacity(nb),
            hist_len: 0,
            hist_pos: 0,
            audible_frames: 0,
            cur_bpm: DEFAULT_BPM as f64,
            has_locked: false,
            cand_streak_bpm: DEFAULT_BPM as f64,
            cand_streak_cnt: 0,
            beat_phase: 0.0,
            fourier_phase_anchor: 0.0,
            has_fourier_phase: false,
            p_prev2: 0.0,
            p_prev1: 0.0,
            frames_since_beat: 1000,
            recent_beat_peak: 0.0,
            beat_seq: 0,
            confidence: 0.0,
            t_idx: 0,
            current: BpmSnapshot::default(),
        }
    }

    pub fn reset(&mut self) {
        self.belief.fill(0.0);
        self.s_bel.fill(0.0);
        self.beat_hist.fill(0.0);
        self.bh_linear.clear();
        self.peaks_scratch.clear();
        self.hist_len = 0;
        self.hist_pos = 0;
        self.audible_frames = 0;
        self.cur_bpm = DEFAULT_BPM as f64;
        self.has_locked = false;
        self.cand_streak_bpm = DEFAULT_BPM as f64;
        self.cand_streak_cnt = 0;
        self.beat_phase = 0.0;
        self.fourier_phase_anchor = 0.0;
        self.has_fourier_phase = false;
        self.p_prev2 = 0.0;
        self.p_prev1 = 0.0;
        self.frames_since_beat = 1000;
        self.recent_beat_peak = 0.0;
        self.beat_seq = 0;
        self.confidence = 0.0;
        self.t_idx = 0;
        self.current = BpmSnapshot::default();
    }

    #[inline]
    pub fn current(&self) -> BpmSnapshot {
        self.current
    }

    #[inline]
    fn parabolic_peak(&self, idx: usize) -> f64 {
        if idx == 0 || idx + 1 >= self.num_bins {
            return idx as f64;
        }
        let y0 = self.s_bel[idx - 1];
        let y1 = self.s_bel[idx];
        let y2 = self.s_bel[idx + 1];
        let denom = y0 - 2.0 * y1 + y2;
        if denom.abs() > 1e-8 {
            let delta = (0.5 * (y0 - y2) / denom).clamp(-0.5, 0.5);
            (idx as f64) + delta
        } else {
            idx as f64
        }
    }

    #[inline]
    fn interp_sbel(&self, x: f64) -> f64 {
        let xc = x.clamp(0.0, (self.num_bins - 1) as f64);
        let i0 = xc.floor() as usize;
        let i1 = (i0 + 1).min(self.num_bins - 1);
        let frac = xc - (i0 as f64);
        self.s_bel[i0] * (1.0 - frac) + self.s_bel[i1] * frac
    }

    fn comb_fourier(&self, bpm: f64) -> (f64, f64) {
        let m = self.bh_linear.len();
        if m < 40 || bpm <= 20.0 {
            return (0.0, 0.0);
        }
        let inv_m = 1.0 / (m as f64);
        let omega = (2.0 * PI_F64) * (bpm / (self.fps * 60.0));
        let (sin_step, cos_step) = omega.sin_cos();
        let mut c = 1.0f64;
        let mut s = 0.0f64;
        let mut re = 0.0f64;
        let mut im = 0.0f64;
        let mut denom = 0.0f64;
        for (n, &v) in self.bh_linear.iter().enumerate() {
            let w = 0.5 + 0.5 * ((n as f64) * inv_m);
            let wb = w * v;
            denom += wb;
            re += wb * c;
            im -= wb * s;
            let next_c = c * cos_step - s * sin_step;
            let next_s = s * cos_step + c * sin_step;
            c = next_c;
            s = next_s;
        }
        if denom < 1e-4 {
            return (0.0, 0.0);
        }
        let mag = (re.hypot(im) / denom).clamp(0.0, 1.0);
        let phi0 = (-im).atan2(re);
        let tail_phase = (((m as f64) * omega - phi0) / (2.0 * PI_F64)).rem_euclid(1.0);
        (mag, tail_phase)
    }

    /// Advances the causal streaming tempo & beat decoder by one 50 Hz frame.
    /// Performs zero heap allocations.
    pub fn step(&mut self, beat_prob: f32, tempo_probs: &[f32], audible: bool) -> BpmSnapshot {
        let nb = self.num_bins;
        if tempo_probs.len() < nb {
            return self.current;
        }

        let t = self.t_idx;
        let pb = if audible && beat_prob.is_finite() {
            (beat_prob as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.recent_beat_peak = (self.recent_beat_peak * 0.99).max(pb);

        self.beat_hist[self.hist_pos] = pb as f32;
        self.hist_pos = (self.hist_pos + 1) % self.beat_hist_cap;
        if self.hist_len < self.beat_hist_cap {
            self.hist_len += 1;
        }

        let max_bpm_lim = self.bpm_min + ((nb - 1) as f64) * self.bpm_step;
        let inv_nb = 1.0 / (nb as f64);

        if audible {
            self.audible_frames += 1;
            if self.audible_frames == 1 {
                for b in 0..nb {
                    let p = tempo_probs[b];
                    self.belief[b] = if p.is_finite() { p as f64 } else { 0.0 };
                }
            } else {
                let a_base = self.alpha_steady.max(1.0 / (self.audible_frames as f64));
                let a_eff = if self.audible_frames > 100 {
                    let mut max_p = 0.0f64;
                    for &p in &tempo_probs[..nb] {
                        if p.is_finite() && (p as f64) > max_p {
                            max_p = p as f64;
                        }
                    }
                    let sharp = ((max_p - inv_nb) * 12.0).clamp(0.0, 1.0);
                    a_base * (0.25 + 0.75 * sharp)
                } else {
                    a_base
                };
                let om = 1.0 - a_eff;
                for b in 0..nb {
                    let p = tempo_probs[b];
                    let tp = if p.is_finite() { p as f64 } else { 0.0 };
                    self.belief[b] = om * self.belief[b] + a_eff * tp;
                }
            }

            if self.audible_frames >= 25
                && (self.audible_frames % self.eval_stride == 0 || self.audible_frames == 25)
            {
                self.s_bel[0] = self.belief[0];
                self.s_bel[nb - 1] = self.belief[nb - 1];
                for b in 1..nb - 1 {
                    self.s_bel[b] = 0.20 * self.belief[b - 1]
                        + 0.60 * self.belief[b]
                        + 0.20 * self.belief[b + 1];
                }

                self.peaks_scratch.clear();
                for b in 0..nb {
                    let lv = if b > 0 { self.s_bel[b - 1] } else { -1.0 };
                    let rv = if b + 1 < nb { self.s_bel[b + 1] } else { -1.0 };
                    if self.s_bel[b] >= lv && self.s_bel[b] >= rv {
                        self.peaks_scratch.push((self.s_bel[b], b));
                    }
                }
                self.peaks_scratch.sort_by(|a, b| b.0.total_cmp(&a.0));
                if self.peaks_scratch.is_empty() {
                    let mut bi = 0usize;
                    let mut bv = -1.0f64;
                    for (i, &v) in self.s_bel.iter().enumerate() {
                        if v > bv {
                            bv = v;
                            bi = i;
                        }
                    }
                    self.peaks_scratch.push((bv, bi));
                }
                self.peaks_scratch.truncate(3);

                let mut top_indices = [0usize; 3];
                let top_cnt = self.peaks_scratch.len().min(3);
                for (slot, &(_, idx)) in top_indices.iter_mut().zip(self.peaks_scratch.iter()) {
                    *slot = idx;
                }

                let use_comb = self.comb_blend > 0.0 && self.hist_len >= 150;
                let mut best_bpm =
                    self.bpm_min + self.parabolic_peak(top_indices[0]) * self.bpm_step;
                if use_comb {
                    self.bh_linear.clear();
                    if self.hist_len < self.beat_hist_cap {
                        for &v in &self.beat_hist[..self.hist_len] {
                            self.bh_linear.push(v as f64);
                        }
                    } else {
                        for &v in &self.beat_hist[self.hist_pos..] {
                            self.bh_linear.push(v as f64);
                        }
                        for &v in &self.beat_hist[..self.hist_pos] {
                            self.bh_linear.push(v as f64);
                        }
                    }

                    let mut best_sc = -1.0f64;
                    for &idx in &top_indices[..top_cnt] {
                        let bc = self.bpm_min + self.parabolic_peak(idx) * self.bpm_step;
                        let bv = self.interp_sbel((bc - self.bpm_min) / self.bpm_step);
                        let (cmag, _) = self.comb_fourier(bc);
                        let sc = bv * ((1.0 - self.comb_blend) + self.comb_blend * cmag);
                        if sc > best_sc {
                            best_sc = sc;
                            best_bpm = bc;
                        }
                    }

                    let mut fine_best_bpm = best_bpm;
                    let mut fine_best_sc = -1.0f64;
                    let mut fine_phase = self.fourier_phase_anchor;
                    let mut fine_mag = 0.0f64;
                    for step in -12i32..=12 {
                        let bf = (best_bpm + (step as f64) * 0.1).clamp(self.bpm_min, max_bpm_lim);
                        let bv = self.interp_sbel((bf - self.bpm_min) / self.bpm_step);
                        let (cmag, cph) = self.comb_fourier(bf);
                        let sc = bv * ((1.0 - self.comb_blend) + self.comb_blend * cmag);
                        if sc > fine_best_sc {
                            fine_best_sc = sc;
                            fine_best_bpm = bf;
                            fine_phase = cph;
                            fine_mag = cmag;
                        }
                    }
                    best_bpm = fine_best_bpm;
                    self.fourier_phase_anchor = fine_phase;
                    self.has_fourier_phase = fine_mag > 0.22;
                } else {
                    self.has_fourier_phase = false;
                }

                if !self.has_locked || self.audible_frames <= 120 {
                    self.cur_bpm = if !self.has_locked {
                        best_bpm
                    } else {
                        0.55 * self.cur_bpm + 0.45 * best_bpm
                    };
                    self.has_locked = true;
                    self.cand_streak_cnt = 0;
                } else if (best_bpm - self.cur_bpm).abs() <= 3.0 {
                    self.cur_bpm = 0.72 * self.cur_bpm + 0.28 * best_bpm;
                    self.cand_streak_cnt = 0;
                } else {
                    if (best_bpm - self.cand_streak_bpm).abs() <= 3.0 {
                        self.cand_streak_cnt += 1;
                    } else {
                        self.cand_streak_bpm = best_bpm;
                        self.cand_streak_cnt = 1;
                    }
                    if self.cand_streak_cnt >= 2 {
                        self.cur_bpm = best_bpm;
                        self.cand_streak_cnt = 0;
                    }
                }

                let center = ((self.cur_bpm - self.bpm_min) / self.bpm_step)
                    .round()
                    .clamp(0.0, (nb - 1) as f64) as usize;
                let lo = center.saturating_sub(2);
                let hi = (center + 2).min(nb - 1);
                let mut mass = 0.0f64;
                for b in lo..=hi {
                    mass += self.s_bel[b];
                }
                self.confidence = mass.clamp(0.0, 1.0) as f32;
            }
        }

        let base_step = self.frame_dt * (self.cur_bpm / 60.0);
        let tau_frames = self.fps * 60.0 / self.cur_bpm.max(55.0);
        let min_refrac = ((tau_frames * 0.55).round() as usize).max(8);
        self.frames_since_beat = self.frames_since_beat.saturating_add(1);

        let is_neural_peak = t >= 2
            && self.p_prev1 >= self.beat_thresh
            && self.p_prev1 >= self.p_prev2
            && self.p_prev1 > pb
            && self.frames_since_beat >= min_refrac;

        let mut phase_corr = 0.0f64;
        if is_neural_peak {
            let frac = (self.beat_phase - base_step).rem_euclid(1.0);
            let err = if frac > 0.5 { frac - 1.0 } else { frac };
            if err.abs() < 0.35 {
                phase_corr -= err * 0.55;
            } else {
                self.beat_phase = base_step;
                phase_corr = 0.0;
            }
        } else if self.has_fourier_phase && audible {
            let mut ferr = self.beat_phase.rem_euclid(1.0) - self.fourier_phase_anchor;
            if ferr > 0.5 {
                ferr -= 1.0;
            } else if ferr < -0.5 {
                ferr += 1.0;
            }
            phase_corr -= ferr * 0.06;
            self.fourier_phase_anchor = (self.fourier_phase_anchor + base_step).rem_euclid(1.0);
        }

        let step = (base_step + phase_corr).clamp(base_step * 0.5, base_step * 1.6);
        self.beat_phase += step;
        if self.beat_phase >= 1.0 {
            self.beat_phase = self.beat_phase.rem_euclid(1.0);
        }

        let mut emitted_beat = None;
        if is_neural_peak {
            emitted_beat = Some(((t as f64) * self.frame_dt) as f32);
            self.frames_since_beat = 0;
            self.beat_seq = self.beat_seq.wrapping_add(1).max(1);
        }

        self.p_prev2 = self.p_prev1;
        self.p_prev1 = pb;
        self.t_idx = self.t_idx.saturating_add(1);

        let snap = BpmSnapshot {
            bpm: self.cur_bpm as f32,
            beat_phase: self.beat_phase as f32,
            beat_seq: self.beat_seq,
            beat_prob: pb as f32,
            confidence: self.confidence,
            locked: self.has_locked,
            beat_triggered: is_neural_peak,
            last_beat_time_sec: emitted_beat,
        };
        self.current = snap;
        snap
    }
}

pub struct BpmEngine {
    extractor: BpmRawFeatureExtractor,
    normalizer: BpmCausalNormalizer,
    net: NeuralBpmNet,
    decoder: BpmStreamingDecoder,
    current: BpmSnapshot,
}

impl BpmEngine {
    pub fn new_embedded() -> Self {
        Self::new_neural(embedded_bpm_weights())
    }

    pub fn new_neural(weights: Arc<BpmWeights>) -> Self {
        let decoder = BpmStreamingDecoder::new(&weights);
        let net = NeuralBpmNet::new(weights);
        Self {
            extractor: BpmRawFeatureExtractor::new(),
            normalizer: BpmCausalNormalizer::new(),
            net,
            decoder,
            current: BpmSnapshot::default(),
        }
    }

    pub fn weights(&self) -> &BpmWeights {
        self.net.weights()
    }

    pub fn reset(&mut self) {
        self.extractor.reset();
        self.normalizer.reset();
        self.net.reset();
        self.decoder.reset();
        self.current = BpmSnapshot::default();
    }

    #[inline]
    pub fn current(&self) -> BpmSnapshot {
        self.current
    }

    /// Feeds raw pre-AGC stereo PCM samples into the causal neural BPM & beat engine.
    /// Returns `Some(BpmSnapshot)` whenever one or more 50 Hz hops complete in this batch.
    /// Performs zero heap allocations.
    pub fn push_pcm(&mut self, stereo_pcm: &[[f32; 2]], sample_rate: u32) -> Option<BpmSnapshot> {
        let mut latest: Option<BpmSnapshot> = None;
        let mut any_beat = false;
        let mut last_beat_time: Option<f32> = None;

        let normalizer = &mut self.normalizer;
        let net = &mut self.net;
        let decoder = &mut self.decoder;
        let current = &mut self.current;

        self.extractor.push_pcm(stereo_pcm, sample_rate, |frame| {
            let snap = eval_raw_bpm_frame(&frame, normalizer, net, decoder);
            if snap.beat_triggered {
                any_beat = true;
                last_beat_time = snap.last_beat_time_sec;
            }
            *current = snap;
            latest = Some(snap);
        });

        if let Some(mut snap) = latest {
            if any_beat {
                snap.beat_triggered = true;
                snap.last_beat_time_sec = last_beat_time;
            }
            Some(snap)
        } else {
            None
        }
    }

    /// Evaluates one pre-extracted 50 Hz [`RawBpmFrame`] through normalizer, neural net, and decoder.
    /// Performs zero heap allocations.
    pub fn push_raw_frame(&mut self, frame: &RawBpmFrame) -> BpmSnapshot {
        let snap = eval_raw_bpm_frame(frame, &mut self.normalizer, &mut self.net, &mut self.decoder);
        self.current = snap;
        snap
    }
}

#[inline]
fn eval_raw_bpm_frame(
    frame: &RawBpmFrame,
    normalizer: &mut BpmCausalNormalizer,
    net: &mut NeuralBpmNet,
    decoder: &mut BpmStreamingDecoder,
) -> BpmSnapshot {
    let features = normalizer.push_frame(frame);
    let (beat_prob, tempo_probs) = net.step(&features);
    let audible = frame.rms_db.is_finite() && frame.rms_db > AUDIBLE_RMS_DB_GATE;
    decoder.step(beat_prob, tempo_probs, audible)
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    const PRB1_MAGIC: [u8; 4] = *b"PRB1";
    const PRB1_VERSION: u32 = 1;

    /// Synthesizes a deterministic musical 4/4 percussive + bass + chord stereo stream
    /// (kick on beats 0..3, crisp snare on beats 1 & 3, 8th-note hi-hats, sub-bass & chord bed)
    /// at the requested `bpm`, `sample_rate`, `duration_sec`, and linear `gain`.
    fn synth_percussive_music_stereo(
        bpm: f64,
        sample_rate: u32,
        duration_sec: f64,
        gain: f32,
    ) -> Vec<[f32; 2]> {
        let sr = sample_rate as f64;
        let total = (sr * duration_sec).round() as usize;
        let beat_period = 60.0 / bpm;
        let eighth_period = beat_period * 0.5;
        let tau = std::f64::consts::TAU;
        let mut lcg: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut out = Vec::with_capacity(total);

        for i in 0..total {
            let t = (i as f64) / sr;
            let beat_pos = t / beat_period;
            let beat_idx = beat_pos.floor() as u64;
            let within_beat = (beat_pos - beat_pos.floor()) * beat_period;
            let eighth_pos = t / eighth_period;
            let within_eighth = (eighth_pos - eighth_pos.floor()) * eighth_period;

            // Deterministic broadband noise for snare crack & hi-hat shimmer.
            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let n_l = (((lcg >> 33) as f64) / ((1u64 << 31) as f64)) * 2.0 - 1.0;
            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let n_r = (((lcg >> 33) as f64) / ((1u64 << 31) as f64)) * 2.0 - 1.0;

            // Punchy four-on-the-floor kick drum on every beat.
            let kick_env = (-within_beat * 22.0).exp();
            let kick_phase = tau
                * (52.0 * within_beat + (115.0 / 50.0) * (1.0 - (-within_beat * 50.0).exp()));
            let kick = kick_phase.sin() * kick_env * 0.62;

            // Snare body + noise crack on backbeats (beats 1 & 3).
            let (snare_l, snare_r) = if beat_idx % 2 == 1 {
                let s_env = (-within_beat * 26.0).exp();
                let body = (tau * 195.0 * within_beat).sin() * (-within_beat * 34.0).exp() * 0.24;
                (body + n_l * s_env * 0.34, body + n_r * s_env * 0.34)
            } else {
                (0.0, 0.0)
            };

            // Crisp 8th-note closed hi-hat (accented on off-beats).
            let hat_accent = if (eighth_pos.floor() as u64) % 2 == 1 {
                0.15
            } else {
                0.08
            };
            let hat_env = (-within_eighth * 68.0).exp() * hat_accent;
            let hat_l = n_l * hat_env;
            let hat_r = n_r * hat_env;

            // Harmonic bass + stereo synth pad following bar progression.
            let bar = (beat_idx / 4) % 4;
            let root = match bar {
                0 => 110.0,
                1 => 130.81,
                2 => 98.0,
                _ => 87.31,
            };
            let bass_env = 0.45 + 0.55 * (-within_beat * 6.5).exp();
            let bass = (tau * root * t).sin() * 0.16 * bass_env
                + (tau * root * 2.0 * t).sin() * 0.07 * bass_env;
            let pad_l = (tau * root * 4.0 * t).sin() * 0.06
                + (tau * root * 5.0 * t + 0.4).sin() * 0.05
                + (tau * root * 6.0 * t + 1.1).sin() * 0.04;
            let pad_r = (tau * root * 4.01 * t + 0.9).sin() * 0.06
                + (tau * root * 5.01 * t + 1.3).sin() * 0.05
                + (tau * root * 5.99 * t + 2.0).sin() * 0.04;

            let l = ((kick + snare_l + hat_l + bass + pad_l + 0.002 * n_l) as f32) * gain;
            let r = ((kick + snare_r + hat_r + bass + pad_r + 0.002 * n_r) as f32) * gain;
            out.push([l, r]);
        }
        out
    }

    #[test]
    fn embedded_amb1_weights_load_and_validate_header() {
        assert_eq!(EMBEDDED_BPM_WEIGHTS_BYTES.len(), 187_760);
        let w = embedded_bpm_weights();
        assert_eq!(w.in_dim(), NORM_DIM);
        assert_eq!(w.hidden_dim(), 72);
        assert_eq!(w.num_tcn_blocks(), 8);
        assert_eq!(w.dilations(), vec![1, 2, 4, 8, 16, 32, 64, 128]);
        assert_eq!(w.num_bpm_bins(), 161);
        assert_eq!(w.fps(), 50);
        assert!((w.bpm_min() - 55.0).abs() < 1e-6);
        assert!((w.bpm_step() - 1.0).abs() < 1e-6);
        assert!((w.temp_beat() - 1.0).abs() < 1e-6);
        assert!((w.temp_tempo() - 1.0).abs() < 1e-6);
        assert!((w.beat_thresh() - 0.45).abs() < 1e-6);
        assert!((w.comb_blend() - 0.25).abs() < 1e-6);
        assert!((w.belief_tau_sec() - 4.0).abs() < 1e-6);

        // Reject malformed headers / truncated / trailing data.
        assert!(BpmWeights::from_bytes(b"NOPE").is_err());
        let mut bad_ver = EMBEDDED_BPM_WEIGHTS_BYTES.to_vec();
        bad_ver[4..8].copy_from_slice(&2u32.to_le_bytes());
        assert!(BpmWeights::from_bytes(&bad_ver).is_err());
        assert!(
            BpmWeights::from_bytes(&EMBEDDED_BPM_WEIGHTS_BYTES[..EMBEDDED_BPM_WEIGHTS_BYTES.len() - 2])
                .is_err()
        );
        let mut trailing = EMBEDDED_BPM_WEIGHTS_BYTES.to_vec();
        trailing.extend_from_slice(&[0u8; 4]);
        assert!(BpmWeights::from_bytes(&trailing).is_err());
    }

    #[test]
    fn real_held_out_prb1_parity_against_pytorch() {
        let parity_path = std::path::Path::new(r"E:\am-light-bpm\export\parity.bin");
        let Ok(pbytes) = std::fs::read(parity_path) else {
            return;
        };

        let mut pr = ByteReader::new(&pbytes);
        assert_eq!(pr.read_exact::<4>("magic").expect("magic"), PRB1_MAGIC);
        assert_eq!(pr.read_u32("version").expect("version"), PRB1_VERSION);
        let t_len = pr.read_u32("T").expect("T") as usize;
        let mel_dim = pr.read_u32("mel_dim").expect("mel_dim") as usize;
        let norm_dim = pr.read_u32("norm_dim").expect("norm_dim") as usize;
        let num_bins = pr.read_u32("num_bpm_bins").expect("num_bpm_bins") as usize;

        let w = embedded_bpm_weights();
        assert_eq!(mel_dim, MEL_BANDS);
        assert_eq!(norm_dim, NORM_DIM);
        assert_eq!(num_bins, w.num_bpm_bins());

        let read_f32_vec = |r: &mut ByteReader<'_>, len: usize, lbl: &str| -> Vec<f32> {
            let nbytes = len * 4;
            assert!(r.remaining() >= nbytes, "EOF reading f32[{len}] {lbl}");
            let slice = &r.data[r.pos..r.pos + nbytes];
            r.pos += nbytes;
            slice
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect()
        };

        let log_mel = read_f32_vec(&mut pr, t_len * MEL_BANDS, "log_mel");
        let rms_db = read_f32_vec(&mut pr, t_len, "rms_db");
        let ref_norm = read_f32_vec(&mut pr, t_len * NORM_DIM, "ref_norm");
        let ref_beat_prob = read_f32_vec(&mut pr, t_len, "ref_beat_prob");
        let ref_tempo_probs = read_f32_vec(&mut pr, t_len * num_bins, "ref_tempo_probs");
        let ref_decoded_bpm = read_f32_vec(&mut pr, t_len, "ref_decoded_bpm");
        let ref_beat_phase = read_f32_vec(&mut pr, t_len, "ref_beat_phase");
        let n_ref_beats = pr.read_u32("num_beats").expect("num_beats") as usize;
        let ref_beats = read_f32_vec(&mut pr, n_ref_beats, "ref_beats");
        assert_eq!(pr.remaining(), 0, "PRB1 trailing bytes");

        let mut normer = BpmCausalNormalizer::new();
        let mut net = NeuralBpmNet::new(Arc::clone(&w));
        let mut dec = BpmStreamingDecoder::new(&w);
        let mut engine = BpmEngine::new_embedded();

        let mut max_norm_err = 0.0f32;
        let mut max_beat_err = 0.0f32;
        let mut max_tempo_err = 0.0f32;
        let mut max_bpm_err = 0.0f32;
        let mut max_phase_err = 0.0f32;
        let mut rust_beats = Vec::with_capacity(n_ref_beats);

        for t in 0..t_len {
            let mut frame = RawBpmFrame::default();
            frame
                .log_mel
                .copy_from_slice(&log_mel[t * MEL_BANDS..(t + 1) * MEL_BANDS]);
            frame.rms_db = rms_db[t];

            let norm = normer.push_frame(&frame);
            for j in 0..NORM_DIM {
                max_norm_err = max_norm_err.max((norm[j] - ref_norm[t * NORM_DIM + j]).abs());
            }

            let (bp, tp) = net.step(&norm);
            max_beat_err = max_beat_err.max((bp - ref_beat_prob[t]).abs());
            for b in 0..num_bins {
                max_tempo_err =
                    max_tempo_err.max((tp[b] - ref_tempo_probs[t * num_bins + b]).abs());
            }

            let aud = frame.rms_db.is_finite() && frame.rms_db > AUDIBLE_RMS_DB_GATE;
            let snap_dec = dec.step(bp, tp, aud);
            let snap_eng = engine.push_raw_frame(&frame);
            assert_eq!(snap_dec, snap_eng, "BpmEngine must match staged pipeline bit-for-bit at frame {t}");

            max_bpm_err = max_bpm_err.max((snap_dec.bpm - ref_decoded_bpm[t]).abs());
            let ph_diff = (snap_dec.beat_phase - ref_beat_phase[t]).abs();
            max_phase_err = max_phase_err.max(ph_diff.min((1.0 - ph_diff).abs()));
            if let Some(tb) = snap_dec.last_beat_time_sec {
                rust_beats.push(tb);
            }
        }

        assert_eq!(
            rust_beats.len(),
            ref_beats.len(),
            "PRB1 beat count mismatch: rust={} vs py={}",
            rust_beats.len(),
            ref_beats.len()
        );
        for (idx, (&rb, &pb)) in rust_beats.iter().zip(ref_beats.iter()).enumerate() {
            assert!(
                (rb - pb).abs() < 1e-4,
                "PRB1 beat[{idx}] timestamp mismatch: rust={rb}, py={pb}"
            );
        }

        assert!(
            max_norm_err < 1e-4,
            "PRB1 norm max err {max_norm_err:.3e} >= 1e-4"
        );
        assert!(
            max_beat_err < 1e-4,
            "PRB1 beat_prob max err {max_beat_err:.3e} >= 1e-4"
        );
        assert!(
            max_tempo_err < 1e-4,
            "PRB1 tempo_probs max err {max_tempo_err:.3e} >= 1e-4"
        );
        assert!(
            max_bpm_err < 1e-4,
            "PRB1 decoded_bpm max err {max_bpm_err:.3e} >= 1e-4"
        );
        assert!(
            max_phase_err < 1e-4,
            "PRB1 beat_phase max err {max_phase_err:.3e} >= 1e-4"
        );

        eprintln!(
            "PRB1_PARITY_OK frames={t_len} norm={max_norm_err:.3e} beat={max_beat_err:.3e} tempo={max_tempo_err:.3e} bpm={max_bpm_err:.3e} phase={max_phase_err:.3e} beats={}/{}",
            rust_beats.len(),
            ref_beats.len()
        );
    }

    #[test]
    fn streaming_volume_invariance_nan_silence_reset_and_synthetic_bpm_locking() {
        let sr = 48_000u32;
        let chunk = 960usize; // 20 ms chunks @ 48 kHz

        // 1. +20 dB volume invariance (gain 0.70 vs 0.07) & clean reset determinism.
        let pcm_loud = synth_percussive_music_stereo(128.0, sr, 10.0, 0.70);
        let pcm_quiet = synth_percussive_music_stereo(128.0, sr, 10.0, 0.07);

        let mut eng_a = BpmEngine::new_embedded();
        let mut eng_b = BpmEngine::new_embedded();
        let mut snaps_a = Vec::new();
        let mut snaps_b = Vec::new();

        for (ca, cb) in pcm_loud.chunks(chunk).zip(pcm_quiet.chunks(chunk)) {
            if let Some(sa) = eng_a.push_pcm(ca, sr) {
                snaps_a.push(sa);
            }
            if let Some(sb) = eng_b.push_pcm(cb, sr) {
                snaps_b.push(sb);
            }
        }
        assert_eq!(snaps_a.len(), snaps_b.len());
        assert!(snaps_a.len() >= 450);

        let mut max_prob_diff = 0.0f32;
        let mut max_bpm_diff = 0.0f32;
        let mut max_phase_diff = 0.0f32;
        for (sa, sb) in snaps_a.iter().zip(snaps_b.iter()) {
            max_prob_diff = max_prob_diff.max((sa.beat_prob - sb.beat_prob).abs());
            max_bpm_diff = max_bpm_diff.max((sa.bpm - sb.bpm).abs());
            let pd = (sa.beat_phase - sb.beat_phase).abs();
            max_phase_diff = max_phase_diff.max(pd.min((1.0 - pd).abs()));
        }
        assert!(
            max_prob_diff < 1e-4 && max_bpm_diff < 1e-4 && max_phase_diff < 1e-4,
            "+20 dB volume invariance failed: prob_diff={max_prob_diff:.3e}, bpm_diff={max_bpm_diff:.3e}, phase_diff={max_phase_diff:.3e}"
        );
        assert_eq!(
            eng_a.current().beat_seq,
            eng_b.current().beat_seq,
            "+20 dB volume shift must preserve exact beat_seq"
        );

        // 2. NaN / Inf / pure digital silence safety + reset determinism.
        let mut dirty = vec![[f32::NAN, f32::INFINITY]; chunk];
        dirty[0] = [f32::NEG_INFINITY, f32::NAN];
        if let Some(s) = eng_a.push_pcm(&dirty, sr) {
            assert!(s.bpm.is_finite() && s.beat_phase.is_finite() && s.beat_prob.is_finite());
        }
        let silence = vec![[0.0f32; 2]; (sr as usize) * 2];
        eng_a.reset();
        assert_eq!(eng_a.current(), BpmSnapshot::default());
        for cs in silence.chunks(chunk) {
            if let Some(s) = eng_a.push_pcm(cs, sr) {
                assert!(s.bpm.is_finite() && s.beat_phase.is_finite() && s.beat_prob.is_finite());
                assert_eq!(s.beat_prob, 0.0);
                assert!(!s.beat_triggered);
                assert_eq!(s.beat_seq, 0);
                assert!(!s.locked);
            }
        }

        // Re-feeding loud stream after reset must match the first run bit-for-bit.
        eng_a.reset();
        let mut snaps_after_reset = Vec::new();
        for ca in pcm_loud.chunks(chunk) {
            if let Some(sa) = eng_a.push_pcm(ca, sr) {
                snaps_after_reset.push(sa);
            }
        }
        assert_eq!(snaps_a.len(), snaps_after_reset.len());
        for (before, after) in snaps_a.iter().zip(snaps_after_reset.iter()) {
            assert_eq!(before.bpm.to_bits(), after.bpm.to_bits());
            assert_eq!(before.beat_phase.to_bits(), after.beat_phase.to_bits());
            assert_eq!(before.beat_prob.to_bits(), after.beat_prob.to_bits());
            assert_eq!(before.beat_seq, after.beat_seq);
        }

        // 3. Accurate causal BPM locking across slow, mid, and fast synthetic percussive tempos.
        for &target_bpm in &[90.0f64, 128.0, 175.0] {
            let pcm = synth_percussive_music_stereo(target_bpm, sr, 12.0, 0.55);
            let mut eng = BpmEngine::new_embedded();
            for c in pcm.chunks(chunk) {
                let _ = eng.push_pcm(c, sr);
            }
            let snap = eng.current();
            assert!(snap.locked, "BpmEngine must lock on {target_bpm} BPM stream");
            assert!(
                snap.beat_seq >= 8,
                "BpmEngine must trigger causal beats on {target_bpm} BPM stream (got beat_seq={})",
                snap.beat_seq
            );
            let err = (snap.bpm as f64 - target_bpm).abs();
            assert!(
                err <= 2.0,
                "BpmEngine failed to lock onto {target_bpm} BPM: got {:.2} BPM (err={err:.2}, conf={:.3}, beats={})",
                snap.bpm,
                snap.confidence,
                snap.beat_seq
            );
        }
    }
}
