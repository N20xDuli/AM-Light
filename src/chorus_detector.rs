//! Pure-Rust causal streaming chorus / Kiai detector.
//!
//! Four-stage zero-allocation streaming pipeline:
//! 1. [`RawFeatureExtractor`] — resamples arbitrary stereo PCM to 24 kHz and emits 20 Hz
//!    [`RawChorusFrame`] features (32 log-mel bands, 12-bin chroma, RMS dB, stereo width,
//!    spectral flux, flatness, centroid) over overlapping 85.33 ms Hann windows.
//! 2. [`CausalNormalizer`] — transforms raw frames into 48 strictly causal, volume-invariant
//!    features with multi-timescale EMAs and a 150-second self-similarity ring buffer.
//! 3. [`NeuralChorusWeights`] / [`NeuralChorusState`] — loads 3-head `AMK2` (and legacy
//!    1-head `AMK1`) f16 binary weights and runs a causal depthwise-separable TCN + 1-layer
//!    PyTorch-compatible GRU.
//! 4. [`ChorusHysteresis`] / [`ChorusEngine`] — runs parallel Aggressive and Conservative
//!    hysteresis state machines with zero-hold Snap Gate and single-owner target intensity
//!    for zero-warmup sensitivity switching.

use std::f32::consts::PI as PI_F32;
use std::f64::consts::{PI as PI_F64, SQRT_2};
use std::sync::Arc;

use once_cell::sync::Lazy;

use crate::audio_viz::fft_radix2_in_place;

pub const CHORUS_SR: u32 = 24_000;
pub const CHORUS_HOP: usize = 1_200;
pub const CHORUS_FFT: usize = 2_048;
pub const CHORUS_DT_SEC: f32 = 0.05;
pub const MEL_BANDS: usize = 32;
pub const CHROMA_BINS: usize = 12;
pub const NORM_FEATURE_DIM: usize = 48;
pub const AMK1_MAGIC: [u8; 4] = *b"AMK1";
pub const AMK2_MAGIC: [u8; 4] = *b"AMK2";
pub const EMBEDDED_CHORUS_WEIGHTS_BYTES: &[u8] = include_bytes!("assets/chorus_kiai_v2.bin");

static EMBEDDED_CHORUS_WEIGHTS: Lazy<Arc<NeuralChorusWeights>> = Lazy::new(|| {
    Arc::new(
        NeuralChorusWeights::from_bytes(EMBEDDED_CHORUS_WEIGHTS_BYTES)
            .expect("embedded assets/chorus_kiai_v2.bin must be valid AMK weights"),
    )
});

pub fn embedded_chorus_weights() -> Arc<NeuralChorusWeights> {
    Arc::clone(&EMBEDDED_CHORUS_WEIGHTS)
}

const HALF_FFT_BINS: usize = CHORUS_FFT / 2 + 1;
const LPF_CUTOFF_HZ: f64 = 10_800.0;
const MEL_MIN_HZ: f64 = 40.0;
const MEL_MAX_HZ: f64 = 11_500.0;
const CHROMA_MIN_HZ: f64 = 65.41;
const CHROMA_MAX_HZ: f64 = 2_093.0;
const LOG_MEL_EPS: f64 = 1e-20;
const AUDIBLE_RMS_DB_GATE: f32 = -72.0;

const SIM_WINDOW_FRAMES: usize = 20;
const SIM_EMB_DIM: usize = CHROMA_BINS + 8;
const SIM_STRIDE_FRAMES: u64 = 10;
const SIM_RING_CAP: usize = 300;
const SIM_MIN_AGE_SLOTS: usize = 24;

const AMK1_VERSION: u32 = 1;
const AMK2_VERSION: u32 = 2;
const MAX_HIDDEN_DIM: usize = 256;
const MAX_TCN_BLOCKS: usize = 12;
const AMK1_MAX_DILATION: usize = 4_096;
const AMK2_MAX_DILATION: usize = 128;
const LAYER_NORM_EPS: f32 = 1e-5;

// ============================================================================
// Stage 1: RawFeatureExtractor
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RawChorusFrame {
    pub log_mel: [f32; MEL_BANDS],
    pub chroma: [f32; CHROMA_BINS],
    pub rms_db: f32,
    pub stereo_width: f32,
    pub flux: f32,
    pub flatness: f32,
    pub centroid: f32,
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
struct StereoResampler {
    input_sr: u32,
    use_lpf: bool,
    step: f64,
    phase: f64,
    has_prev: bool,
    prev: [f64; 2],
    lpf_l: BiquadLowpass,
    lpf_r: BiquadLowpass,
}

impl StereoResampler {
    fn new() -> Self {
        Self {
            input_sr: 0,
            use_lpf: false,
            step: 1.0,
            phase: 0.0,
            has_prev: false,
            prev: [0.0; 2],
            lpf_l: BiquadLowpass::identity(),
            lpf_r: BiquadLowpass::identity(),
        }
    }

    fn reset(&mut self) {
        self.input_sr = 0;
        self.use_lpf = false;
        self.step = 1.0;
        self.phase = 0.0;
        self.has_prev = false;
        self.prev = [0.0; 2];
        self.lpf_l.reset();
        self.lpf_r.reset();
    }

    fn configure(&mut self, sample_rate: u32) {
        if self.input_sr == sample_rate {
            return;
        }
        self.input_sr = sample_rate;
        self.phase = 0.0;
        self.has_prev = false;
        self.prev = [0.0; 2];
        self.step = (sample_rate as f64) / (CHORUS_SR as f64);
        if sample_rate > CHORUS_SR {
            let lpf = BiquadLowpass::butterworth_lowpass(LPF_CUTOFF_HZ, sample_rate as f64);
            self.lpf_l = lpf;
            self.lpf_r = lpf;
            self.use_lpf = true;
        } else {
            self.lpf_l = BiquadLowpass::identity();
            self.lpf_r = BiquadLowpass::identity();
            self.use_lpf = false;
        }
    }

    #[inline]
    fn push<F: FnMut(f32, f32)>(&mut self, stereo_pcm: &[[f32; 2]], sample_rate: u32, mut emit: F) {
        if sample_rate == 0 || stereo_pcm.is_empty() {
            return;
        }
        self.configure(sample_rate);

        if sample_rate == CHORUS_SR {
            for &[raw_l, raw_r] in stereo_pcm {
                let l = if raw_l.is_finite() { raw_l } else { 0.0 };
                let r = if raw_r.is_finite() { raw_r } else { 0.0 };
                emit(l, r);
            }
            return;
        }

        for &[raw_l, raw_r] in stereo_pcm {
            let in_l = if raw_l.is_finite() { raw_l as f64 } else { 0.0 };
            let in_r = if raw_r.is_finite() { raw_r as f64 } else { 0.0 };
            let (cur_l, cur_r) = if self.use_lpf {
                (self.lpf_l.process(in_l), self.lpf_r.process(in_r))
            } else {
                (in_l, in_r)
            };

            if !self.has_prev {
                self.prev = [cur_l, cur_r];
                self.has_prev = true;
                self.phase = 0.0;
                continue;
            }

            let prev_l = self.prev[0];
            let prev_r = self.prev[1];
            let dl = cur_l - prev_l;
            let dr = cur_r - prev_r;

            while self.phase < 1.0 {
                let out_l = (prev_l + dl * self.phase) as f32;
                let out_r = (prev_r + dr * self.phase) as f32;
                emit(out_l, out_r);
                self.phase += self.step;
            }

            self.phase -= 1.0;
            self.prev = [cur_l, cur_r];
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

    let bin_hz = (CHORUS_SR as f64) / (CHORUS_FFT as f64);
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

fn build_chroma_bins() -> Vec<(usize, usize)> {
    let bin_hz = (CHORUS_SR as f64) / (CHORUS_FFT as f64);
    let mut map = Vec::new();
    for k in 1..HALF_FFT_BINS {
        let freq_hz = (k as f64) * bin_hz;
        if (CHROMA_MIN_HZ..=CHROMA_MAX_HZ).contains(&freq_hz) {
            let pc = ((12.0 * (freq_hz / 440.0).log2() + 69.0).round() as i32).rem_euclid(12)
                as usize;
            map.push((k, pc));
        }
    }
    map
}

fn build_hann_window() -> Vec<f32> {
    let n = CHORUS_FFT as f32;
    (0..CHORUS_FFT)
        .map(|i| 0.5 * (1.0 - (2.0 * PI_F32 * (i as f32) / n).cos()))
        .collect()
}

pub struct RawFeatureExtractor {
    resampler: StereoResampler,
    ring_l: Vec<f32>,
    ring_r: Vec<f32>,
    ring_pos: usize,
    hop_count: usize,
    hann: Vec<f32>,
    mel_filters: Vec<MelBandFilter>,
    chroma_bins: Vec<(usize, usize)>,
    fft_re: Vec<f32>,
    fft_im: Vec<f32>,
    power: Vec<f32>,
    has_prev_mel: bool,
    prev_log_mel: [f32; MEL_BANDS],
}

impl Default for RawFeatureExtractor {
    fn default() -> Self {
        Self::new()
    }
}

impl RawFeatureExtractor {
    pub fn new() -> Self {
        Self {
            resampler: StereoResampler::new(),
            ring_l: vec![0.0; CHORUS_FFT],
            ring_r: vec![0.0; CHORUS_FFT],
            ring_pos: 0,
            hop_count: 0,
            hann: build_hann_window(),
            mel_filters: build_mel_filterbank(),
            chroma_bins: build_chroma_bins(),
            fft_re: vec![0.0; CHORUS_FFT],
            fft_im: vec![0.0; CHORUS_FFT],
            power: vec![0.0; HALF_FFT_BINS],
            has_prev_mel: false,
            prev_log_mel: [0.0; MEL_BANDS],
        }
    }

    pub fn reset(&mut self) {
        self.resampler.reset();
        self.ring_l.fill(0.0);
        self.ring_r.fill(0.0);
        self.ring_pos = 0;
        self.hop_count = 0;
        self.has_prev_mel = false;
        self.prev_log_mel = [0.0; MEL_BANDS];
    }

    pub fn push_pcm<F: FnMut(RawChorusFrame)>(
        &mut self,
        stereo_pcm: &[[f32; 2]],
        sample_rate: u32,
        mut on_frame: F,
    ) {
        let resampler = &mut self.resampler;
        let ring_l = &mut self.ring_l;
        let ring_r = &mut self.ring_r;
        let ring_pos = &mut self.ring_pos;
        let hop_count = &mut self.hop_count;
        let hann = &self.hann;
        let mel_filters = &self.mel_filters;
        let chroma_bins = &self.chroma_bins;
        let fft_re = &mut self.fft_re;
        let fft_im = &mut self.fft_im;
        let power = &mut self.power;
        let has_prev_mel = &mut self.has_prev_mel;
        let prev_log_mel = &mut self.prev_log_mel;

        resampler.push(stereo_pcm, sample_rate, |l, r| {
            ring_l[*ring_pos] = l;
            ring_r[*ring_pos] = r;
            *ring_pos = (*ring_pos + 1) & (CHORUS_FFT - 1);
            *hop_count += 1;

            if *hop_count >= CHORUS_HOP {
                *hop_count = 0;
                let frame = compute_raw_frame(
                    ring_l,
                    ring_r,
                    *ring_pos,
                    hann,
                    mel_filters,
                    chroma_bins,
                    fft_re,
                    fft_im,
                    power,
                    has_prev_mel,
                    prev_log_mel,
                );
                on_frame(frame);
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_raw_frame(
    ring_l: &[f32],
    ring_r: &[f32],
    ring_pos: usize,
    hann: &[f32],
    mel_filters: &[MelBandFilter],
    chroma_bins: &[(usize, usize)],
    fft_re: &mut [f32],
    fft_im: &mut [f32],
    power: &mut [f32],
    has_prev_mel: &mut bool,
    prev_log_mel: &mut [f32; MEL_BANDS],
) -> RawChorusFrame {
    let mask = CHORUS_FFT - 1;
    let mut sum_m2 = 0.0f64;
    let mut sum_s2 = 0.0f64;

    for i in 0..CHORUS_FFT {
        let idx = (ring_pos + i) & mask;
        let l = ring_l[idx];
        let r = ring_r[idx];
        let m = 0.5 * (l + r);
        let s = 0.5 * (l - r);
        sum_m2 += (m as f64) * (m as f64);
        sum_s2 += (s as f64) * (s as f64);
        fft_re[i] = m * hann[i];
        fft_im[i] = 0.0;
    }

    let mean_m2 = sum_m2 / (CHORUS_FFT as f64);
    let rms_db = (10.0 * (mean_m2 + 1e-10).log10()).clamp(-90.0, 0.0) as f32;
    let total_ms = sum_m2 + sum_s2;
    let stereo_width = if total_ms > 1e-24 {
        (sum_s2 / total_ms).sqrt().clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    fft_radix2_in_place(fft_re, fft_im);

    let inv_n2 = 1.0f64 / ((CHORUS_FFT * CHORUS_FFT) as f64);
    for k in 0..HALF_FFT_BINS {
        let re = fft_re[k] as f64;
        let im = fft_im[k] as f64;
        power[k] = ((re * re + im * im) * inv_n2) as f32;
    }

    let mut log_mel = [0.0f32; MEL_BANDS];
    let mut sum_log_mel = 0.0f64;
    let mut max_log_mel = f64::NEG_INFINITY;
    for (b, filter) in mel_filters.iter().enumerate() {
        let mut band_power = 0.0f64;
        for (offset, &w) in filter.weights.iter().enumerate() {
            band_power += (power[filter.start_bin + offset] as f64) * (w as f64);
        }
        let lm = (band_power + LOG_MEL_EPS).ln();
        log_mel[b] = lm as f32;
        sum_log_mel += lm;
        if lm > max_log_mel {
            max_log_mel = lm;
        }
    }

    let mut chroma = [0.0f32; CHROMA_BINS];
    for &(bin, pc) in chroma_bins {
        chroma[pc] += power[bin].sqrt();
    }
    let chroma_norm = chroma.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>().sqrt() as f32;
    if chroma_norm > 1e-8 {
        let inv = 1.0 / chroma_norm;
        for v in &mut chroma {
            *v *= inv;
        }
    } else {
        chroma = [0.0; CHROMA_BINS];
    }

    let flux = if !*has_prev_mel {
        *has_prev_mel = true;
        0.0
    } else {
        let mut acc = 0.0f32;
        for b in 0..MEL_BANDS {
            acc += (log_mel[b] - prev_log_mel[b]).max(0.0);
        }
        acc / (MEL_BANDS as f32)
    };
    *prev_log_mel = log_mel;

    // Shift-invariant forms of geometric/arithmetic mean ratio and spectral centroid
    // so arbitrary playback gain cancels cleanly without underflow.
    let mean_lm = sum_log_mel / (MEL_BANDS as f64);
    let mut shifted_exp_mean = 0.0f64;
    for &lm in &log_mel {
        shifted_exp_mean += ((lm as f64) - mean_lm).exp();
    }
    shifted_exp_mean /= MEL_BANDS as f64;
    let flatness = if shifted_exp_mean > 0.0 {
        (1.0 / shifted_exp_mean).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    let mut num_c = 0.0f64;
    let mut den_c = 0.0f64;
    let inv_bands_m1 = 1.0 / ((MEL_BANDS - 1) as f64);
    for (b, &lm) in log_mel.iter().enumerate() {
        let e = ((lm as f64) - max_log_mel).exp();
        num_c += ((b as f64) * inv_bands_m1) * e;
        den_c += e;
    }
    let centroid = if den_c > 0.0 {
        (num_c / den_c).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    RawChorusFrame {
        log_mel,
        chroma,
        rms_db,
        stereo_width,
        flux,
        flatness,
        centroid,
    }
}

// ============================================================================
// Stage 2: CausalNormalizer
// ============================================================================

#[inline]
fn ema_alpha(tau_sec: f32) -> f32 {
    1.0 - (-CHORUS_DT_SEC / tau_sec).exp()
}

pub struct CausalNormalizer {
    audible_frames: u64,
    e_fast: f32,
    e_mid: f32,
    e_slow: f32,
    e_song: f32,
    mel_ema_30s: [f32; MEL_BANDS],
    flux_ema_20s: f32,
    width_ema_20s: f32,
    centroid_ema_20s: f32,
    sim_win: [[f32; SIM_EMB_DIM]; SIM_WINDOW_FRAMES],
    sim_win_pos: usize,
    sim_win_len: usize,
    sim_hist: Vec<[f32; SIM_EMB_DIM]>,
    sim_hist_head: usize,
    sim_hist_len: usize,
}

impl Default for CausalNormalizer {
    fn default() -> Self {
        Self::new()
    }
}

impl CausalNormalizer {
    pub fn new() -> Self {
        Self {
            audible_frames: 0,
            e_fast: 0.0,
            e_mid: 0.0,
            e_slow: 0.0,
            e_song: 0.0,
            mel_ema_30s: [0.0; MEL_BANDS],
            flux_ema_20s: 0.0,
            width_ema_20s: 0.0,
            centroid_ema_20s: 0.0,
            sim_win: [[0.0; SIM_EMB_DIM]; SIM_WINDOW_FRAMES],
            sim_win_pos: 0,
            sim_win_len: 0,
            sim_hist: vec![[0.0; SIM_EMB_DIM]; SIM_RING_CAP],
            sim_hist_head: 0,
            sim_hist_len: 0,
        }
    }

    pub fn reset(&mut self) {
        self.audible_frames = 0;
        self.e_fast = 0.0;
        self.e_mid = 0.0;
        self.e_slow = 0.0;
        self.e_song = 0.0;
        self.mel_ema_30s = [0.0; MEL_BANDS];
        self.flux_ema_20s = 0.0;
        self.width_ema_20s = 0.0;
        self.centroid_ema_20s = 0.0;
        self.sim_win = [[0.0; SIM_EMB_DIM]; SIM_WINDOW_FRAMES];
        self.sim_win_pos = 0;
        self.sim_win_len = 0;
        self.sim_hist.fill([0.0; SIM_EMB_DIM]);
        self.sim_hist_head = 0;
        self.sim_hist_len = 0;
    }

    pub fn push_frame(&mut self, frame: &RawChorusFrame) -> [f32; NORM_FEATURE_DIM] {
        if !frame.rms_db.is_finite() || frame.rms_db <= AUDIBLE_RMS_DB_GATE {
            return [0.0; NORM_FEATURE_DIM];
        }

        let mean_log_mel = frame.log_mel.iter().sum::<f32>() / (MEL_BANDS as f32);

        if self.audible_frames == 0 {
            self.e_fast = mean_log_mel;
            self.e_mid = mean_log_mel;
            self.e_slow = mean_log_mel;
            self.e_song = mean_log_mel;
            self.mel_ema_30s = frame.log_mel;
            self.flux_ema_20s = frame.flux;
            self.width_ema_20s = frame.stereo_width;
            self.centroid_ema_20s = frame.centroid;
            self.audible_frames = 1;
        } else {
            self.audible_frames += 1;
            let a_fast = ema_alpha(0.12);
            let a_mid = ema_alpha(12.0);
            let a_slow = ema_alpha(45.0);
            let a_mel30 = ema_alpha(30.0);
            let a_20 = ema_alpha(20.0);

            self.e_fast += a_fast * (mean_log_mel - self.e_fast);
            self.e_mid += a_mid * (mean_log_mel - self.e_mid);
            self.e_slow += a_slow * (mean_log_mel - self.e_slow);

            let n = (self.audible_frames as f32).min(3_600.0);
            self.e_song += (mean_log_mel - self.e_song) / n;

            for b in 0..MEL_BANDS {
                self.mel_ema_30s[b] += a_mel30 * (frame.log_mel[b] - self.mel_ema_30s[b]);
            }
            self.flux_ema_20s += a_20 * (frame.flux - self.flux_ema_20s);
            self.width_ema_20s += a_20 * (frame.stereo_width - self.width_ema_20s);
            self.centroid_ema_20s += a_20 * (frame.centroid - self.centroid_ema_20s);
        }

        // Update 1.0s rolling raw embedding window (20 frames at 20 Hz).
        let mut emb = [0.0f32; SIM_EMB_DIM];
        emb[..CHROMA_BINS].copy_from_slice(&frame.chroma);
        for j in 0..8 {
            let base = j * 4;
            let band_mean = 0.25
                * (frame.log_mel[base]
                    + frame.log_mel[base + 1]
                    + frame.log_mel[base + 2]
                    + frame.log_mel[base + 3]);
            emb[CHROMA_BINS + j] = ((band_mean - mean_log_mel) * 0.25).clamp(-2.0, 2.0);
        }
        self.sim_win[self.sim_win_pos] = emb;
        self.sim_win_pos = (self.sim_win_pos + 1) % SIM_WINDOW_FRAMES;
        if self.sim_win_len < SIM_WINDOW_FRAMES {
            self.sim_win_len += 1;
        }

        let mut cur_u = [0.0f32; SIM_EMB_DIM];
        let inv_win = 1.0 / (self.sim_win_len as f32);
        for slot in &self.sim_win[..self.sim_win_len] {
            for i in 0..SIM_EMB_DIM {
                cur_u[i] += slot[i];
            }
        }
        for v in &mut cur_u {
            *v *= inv_win;
        }
        let cur_norm = cur_u.iter().map(|&v| v * v).sum::<f32>().sqrt();
        if cur_norm > 1e-8 {
            let inv = 1.0 / cur_norm;
            for v in &mut cur_u {
                *v *= inv;
            }
        } else {
            cur_u = [0.0; SIM_EMB_DIM];
        }

        if self.audible_frames % SIM_STRIDE_FRAMES == 0 {
            self.sim_hist[self.sim_hist_head] = cur_u;
            self.sim_hist_head = (self.sim_hist_head + 1) % SIM_RING_CAP;
            if self.sim_hist_len < SIM_RING_CAP {
                self.sim_hist_len += 1;
            }
        }

        // Query stored history slots with age >= 24 slots (12 seconds) up to 300 slots (150 seconds).
        let (sim_max, sim_mean, sim_contrast) = if self.sim_hist_len > SIM_MIN_AGE_SLOTS {
            let mut max_dot = 0.0f32;
            let mut sum_dot = 0.0f32;
            let count = self.sim_hist_len - SIM_MIN_AGE_SLOTS;
            for age in SIM_MIN_AGE_SLOTS..self.sim_hist_len {
                let idx = (self.sim_hist_head + SIM_RING_CAP - 1 - age) % SIM_RING_CAP;
                let hist = &self.sim_hist[idx];
                let mut dot = 0.0f32;
                for i in 0..SIM_EMB_DIM {
                    dot += cur_u[i] * hist[i];
                }
                if dot > max_dot {
                    max_dot = dot;
                }
                sum_dot += dot;
            }
            let s_max = max_dot.clamp(0.0, 1.0);
            let s_mean = (sum_dot / (count as f32)).clamp(0.0, 1.0);
            let s_contrast = ((s_max - s_mean).max(0.0) * 3.0).clamp(0.0, 1.0);
            (s_max, s_mean, s_contrast)
        } else {
            (0.0, 0.0, 0.0)
        };

        let mut out = [0.0f32; NORM_FEATURE_DIM];
        for b in 0..MEL_BANDS {
            out[b] = ((frame.log_mel[b] - self.e_mid) * 0.25).clamp(-4.0, 4.0);
        }
        out[32] = ((self.e_fast - self.e_mid) * 0.5).clamp(-3.0, 3.0);
        out[33] = ((self.e_fast - self.e_slow) * 0.5).clamp(-3.0, 3.0);
        out[34] = ((self.e_fast - self.e_song) * 0.5).clamp(-3.0, 3.0);
        out[35] = ((slice_mean(&frame.log_mel[0..8]) - slice_mean(&self.mel_ema_30s[0..8])) * 0.35)
            .clamp(-3.0, 3.0);
        out[36] =
            ((slice_mean(&frame.log_mel[8..22]) - slice_mean(&self.mel_ema_30s[8..22])) * 0.35)
                .clamp(-3.0, 3.0);
        out[37] = ((slice_mean(&frame.log_mel[22..32]) - slice_mean(&self.mel_ema_30s[22..32]))
            * 0.35)
            .clamp(-3.0, 3.0);
        out[38] = (frame.flux - self.flux_ema_20s).clamp(-2.0, 4.0);
        out[39] = frame.flux.clamp(0.0, 4.0) * 0.5;
        out[40] = frame.stereo_width;
        out[41] = ((frame.stereo_width - self.width_ema_20s) * 4.0).clamp(-3.0, 3.0);
        out[42] = frame.flatness;
        out[43] = ((frame.centroid - self.centroid_ema_20s) * 4.0).clamp(-3.0, 3.0);
        out[44] = sim_max;
        out[45] = sim_mean;
        out[46] = sim_contrast;
        out[47] = ((self.audible_frames as f32) / 300.0).min(1.0);
        out
    }
}

#[inline]
fn slice_mean(xs: &[f32]) -> f32 {
    xs.iter().sum::<f32>() / (xs.len() as f32)
}

// ============================================================================
// Stage 3: IEEE-754 f16, AMK1/AMK2 Weights Loader & Streaming TCN + GRU
// ============================================================================

/// Pure-Rust IEEE-754 binary16 (`u16`) to `f32` conversion.
#[inline]
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) as u32) << 31;
    let exp = ((bits >> 10) & 0x1F) as u32;
    let mant = (bits & 0x03FF) as u32;

    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e: u32 = 127 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7F80_0000 | (mant << 13)
    } else {
        let f32_exp = exp + (127 - 15);
        sign | (f32_exp << 23) | (mant << 13)
    };
    f32::from_bits(f32_bits)
}

/// Pure-Rust `f32` to IEEE-754 binary16 (`u16`) conversion (round-to-nearest-even).
#[inline]
pub fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let mant = bits & 0x007F_FFFF;

    if exp == 0xFF {
        if mant == 0 {
            return sign | 0x7C00;
        }
        let payload = ((mant >> 13) as u16) | 0x0200;
        return sign | 0x7C00 | payload;
    }

    let unbiased = exp - 127;
    if unbiased > 15 {
        return sign | 0x7C00;
    }
    if unbiased >= -14 {
        let f16_exp = (unbiased + 15) as u32;
        let half_mant = mant >> 13;
        let rem = mant & 0x1FFF;
        let round_up = rem > 0x1000 || (rem == 0x1000 && (half_mant & 1) != 0);
        let assembled = (f16_exp << 10) | half_mant;
        return sign | ((assembled + u32::from(round_up)) as u16);
    }
    if unbiased >= -25 {
        let sig = mant | 0x0080_0000;
        let shift = (-1 - unbiased) as u32; // 14..=24
        let sub = sig >> shift;
        let rem = sig & ((1u32 << shift) - 1);
        let half = 1u32 << (shift - 1);
        let round_up = rem > half || (rem == half && (sub & 1) != 0);
        return sign | ((sub + u32::from(round_up)) as u16);
    }

    sign
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum ChorusSensitivity {
    #[default]
    Aggressive = 0,
    Conservative = 1,
}

impl ChorusSensitivity {
    pub const fn toggle(self) -> Self {
        match self {
            Self::Aggressive => Self::Conservative,
            Self::Conservative => Self::Aggressive,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Conservative,
            _ => Self::Aggressive,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Aggressive => "激进",
            Self::Conservative => "保守",
        }
    }

    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::Aggressive => "响应 · 激进",
            Self::Conservative => "响应 · 保守",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NeuralStepOutput {
    pub kiai_prob: f32,
    pub onset_prob: f32,
    pub offset_prob: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HysteresisConfig {
    pub enter_prob: f32,
    pub exit_prob: f32,
    pub fast_enter_prob: f32,
    pub fast_exit_prob: f32,
    pub enter_hold_sec: f32,
    pub exit_hold_sec: f32,
    pub tau_up_sec: f32,
    pub tau_down_sec: f32,
    pub onset_snap_thresh: f32,
    pub onset_min_kiai: f32,
    pub offset_snap_thresh: f32,
    pub offset_max_kiai: f32,
    pub delta_enter_jump: f32,
    pub delta_enter_min_kiai: f32,
    pub pre_glow_start: f32,
    pub pre_glow_max: f32,
    pub active_floor: f32,
}

impl HysteresisConfig {
    pub fn for_sensitivity(
        base_enter: f32,
        base_exit: f32,
        onset_thresh: f32,
        offset_thresh: f32,
        sensitivity: ChorusSensitivity,
    ) -> Self {
        match sensitivity {
            ChorusSensitivity::Aggressive => {
                let enter_prob = (base_enter - 0.05).clamp(0.32, 0.72);
                let exit_prob = (base_exit - 0.04).clamp(0.18, enter_prob - 0.06);
                let fast_enter_prob = (enter_prob + 0.16).clamp(0.56, 0.85);
                let fast_exit_prob = (exit_prob - 0.14).clamp(0.10, exit_prob - 0.04);
                Self {
                    enter_prob,
                    exit_prob,
                    fast_enter_prob,
                    fast_exit_prob,
                    enter_hold_sec: 0.05,
                    exit_hold_sec: 0.15,
                    tau_up_sec: 0.03,
                    tau_down_sec: 0.08,
                    onset_snap_thresh: onset_thresh,
                    onset_min_kiai: (enter_prob - 0.10).clamp(0.25, 0.50),
                    offset_snap_thresh: offset_thresh,
                    offset_max_kiai: (exit_prob + 0.12).clamp(0.35, 0.65),
                    delta_enter_jump: 0.20,
                    delta_enter_min_kiai: (enter_prob - 0.04).clamp(0.30, 0.55),
                    pre_glow_start: 0.28,
                    pre_glow_max: 0.25,
                    active_floor: 0.70,
                }
            }
            ChorusSensitivity::Conservative => {
                let enter_prob = (base_enter + 0.07).clamp(0.45, 0.82);
                let exit_prob = (base_exit - 0.02).clamp(0.20, enter_prob - 0.10);
                let fast_enter_prob = (enter_prob + 0.20).clamp(0.72, 0.92);
                let fast_exit_prob = (exit_prob - 0.18).clamp(0.08, exit_prob - 0.06);
                let onset_snap_thresh = if onset_thresh > 1.0 {
                    onset_thresh
                } else {
                    (onset_thresh + 0.15).min(0.95)
                };
                let offset_snap_thresh = if offset_thresh > 1.0 {
                    offset_thresh
                } else {
                    (offset_thresh + 0.15).min(0.95)
                };
                Self {
                    enter_prob,
                    exit_prob,
                    fast_enter_prob,
                    fast_exit_prob,
                    enter_hold_sec: 0.20,
                    exit_hold_sec: 0.45,
                    tau_up_sec: 0.08,
                    tau_down_sec: 0.18,
                    onset_snap_thresh,
                    onset_min_kiai: enter_prob,
                    offset_snap_thresh,
                    offset_max_kiai: exit_prob,
                    delta_enter_jump: 0.35,
                    delta_enter_min_kiai: enter_prob,
                    pre_glow_start: 1.0,
                    pre_glow_max: 0.0,
                    active_floor: 0.65,
                }
            }
        }
    }
}

impl Default for HysteresisConfig {
    fn default() -> Self {
        Self::for_sensitivity(0.60, 0.40, 0.55, 0.55, ChorusSensitivity::Aggressive)
    }
}

#[derive(Clone, Debug)]
struct TcnBlockWeights {
    dilation: usize,
    ln_gamma: Vec<f32>,
    ln_beta: Vec<f32>,
    dw_w: Vec<f32>, // [hidden * 3], channel-major [t-2d, t-d, t]
    dw_b: Vec<f32>, // [hidden]
    pw_w: Vec<f32>, // [hidden * hidden], row-major [out, in]
    pw_b: Vec<f32>, // [hidden]
}

#[derive(Clone, Debug)]
pub struct NeuralChorusWeights {
    in_dim: usize,
    hidden_dim: usize,
    has_edge_heads: bool,
    temp_kiai: f32,
    temp_onset: f32,
    temp_offset: f32,
    base_enter_prob: f32,
    base_exit_prob: f32,
    onset_thresh: f32,
    offset_thresh: f32,
    stem_w: Vec<f32>, // [hidden * in_dim], row-major [out, in]
    stem_b: Vec<f32>,
    stem_ln_gamma: Vec<f32>,
    stem_ln_beta: Vec<f32>,
    tcn_blocks: Vec<TcnBlockWeights>,
    gru_w_ih: Vec<f32>, // [3 * hidden * hidden], row-major [3*H, H]
    gru_w_hh: Vec<f32>, // [3 * hidden * hidden], row-major [3*H, H]
    gru_b_ih: Vec<f32>, // [3 * hidden]
    gru_b_hh: Vec<f32>, // [3 * hidden]
    head_ln_gamma: Vec<f32>,
    head_ln_beta: Vec<f32>,
    head_kiai_w: Vec<f32>, // [hidden]
    head_kiai_b: f32,
    head_onset_w: Vec<f32>, // [hidden]
    head_onset_b: f32,
    head_offset_w: Vec<f32>, // [hidden]
    head_offset_b: f32,
}

struct ByteReader<'a> {
    data: &'a [u8],
    pos: usize,
    tag: &'static str,
}

impl<'a> ByteReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            tag: "AMK",
        }
    }

    fn set_tag(&mut self, tag: &'static str) {
        self.tag = tag;
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_exact<const N: usize>(&mut self, label: &str) -> Result<[u8; N], String> {
        if self.remaining() < N {
            return Err(format!(
                "{} truncated while reading {label}: need {N} bytes, {} remaining",
                self.tag,
                self.remaining()
            ));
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
            return Err(format!("{} non-finite header field {label}: {v}", self.tag));
        }
        Ok(v)
    }

    fn read_positive_temp(&mut self, label: &str) -> Result<f32, String> {
        let raw = self.read_f32_finite(label)?;
        if raw <= 0.0 {
            return Err(format!(
                "{} non-positive {label}: {raw} (expected > 0)",
                self.tag
            ));
        }
        Ok(raw.max(1e-3))
    }

    fn read_f16_vec(&mut self, len: usize, label: &str) -> Result<Vec<f32>, String> {
        let byte_len = len
            .checked_mul(2)
            .ok_or_else(|| format!("{} tensor {label} size overflow", self.tag))?;
        if self.remaining() < byte_len {
            return Err(format!(
                "{} truncated while reading tensor {label}: need {byte_len} bytes, {} remaining",
                self.tag,
                self.remaining()
            ));
        }
        let slice = &self.data[self.pos..self.pos + byte_len];
        self.pos += byte_len;

        let mut out = Vec::with_capacity(len);
        for (idx, chunk) in slice.chunks_exact(2).enumerate() {
            let bits = u16::from_le_bytes([chunk[0], chunk[1]]);
            let val = f16_to_f32(bits);
            if !val.is_finite() {
                return Err(format!(
                    "{} non-finite f16 weight in {label}[{idx}] (bits=0x{bits:04X})",
                    self.tag
                ));
            }
            out.push(val);
        }
        Ok(out)
    }
}

impl NeuralChorusWeights {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let mut reader = ByteReader::new(bytes);

        let magic = reader.read_exact::<4>("magic")?;
        let has_edge_heads = match magic {
            AMK1_MAGIC => {
                reader.set_tag("AMK1");
                false
            }
            AMK2_MAGIC => {
                reader.set_tag("AMK2");
                true
            }
            _ => return Err(format!("AMK invalid magic: {magic:?}")),
        };

        let expected_version = if has_edge_heads {
            AMK2_VERSION
        } else {
            AMK1_VERSION
        };
        let version = reader.read_u32("version")?;
        if version != expected_version {
            return Err(format!(
                "{} unsupported version {version} (expected {expected_version})",
                reader.tag
            ));
        }

        let in_dim = reader.read_u32("in_dim")? as usize;
        if in_dim != NORM_FEATURE_DIM {
            return Err(format!(
                "{} in_dim mismatch: got {in_dim}, expected {NORM_FEATURE_DIM}",
                reader.tag
            ));
        }

        let hidden_dim = reader.read_u32("hidden_dim")? as usize;
        if !(1..=MAX_HIDDEN_DIM).contains(&hidden_dim) {
            return Err(format!(
                "{} hidden_dim out of range 1..={MAX_HIDDEN_DIM}: {hidden_dim}",
                reader.tag
            ));
        }

        let num_tcn_blocks = reader.read_u32("num_tcn_blocks")? as usize;
        if num_tcn_blocks > MAX_TCN_BLOCKS {
            return Err(format!(
                "{} num_tcn_blocks out of range 0..={MAX_TCN_BLOCKS}: {num_tcn_blocks}",
                reader.tag
            ));
        }

        let max_dilation = if has_edge_heads {
            AMK2_MAX_DILATION
        } else {
            AMK1_MAX_DILATION
        };
        let mut dilations = Vec::with_capacity(num_tcn_blocks);
        for i in 0..num_tcn_blocks {
            let d = reader.read_u32("dilation")? as usize;
            if !(1..=max_dilation).contains(&d) {
                return Err(format!(
                    "{} dilations[{i}] out of range 1..={max_dilation}: {d}",
                    reader.tag
                ));
            }
            dilations.push(d);
        }

        let (
            temp_kiai,
            temp_onset,
            temp_offset,
            enter_prob,
            exit_prob,
            enter_hold_sec,
            exit_hold_sec,
            onset_thresh,
            offset_thresh,
        ) = if has_edge_heads {
            let temp_kiai = reader.read_positive_temp("temp_kiai")?;
            let temp_onset = reader.read_positive_temp("temp_onset")?;
            let temp_offset = reader.read_positive_temp("temp_offset")?;
            let enter_prob = reader.read_f32_finite("enter_prob")?;
            let exit_prob = reader.read_f32_finite("exit_prob")?;
            let enter_hold_sec = reader.read_f32_finite("enter_hold_sec")?;
            let exit_hold_sec = reader.read_f32_finite("exit_hold_sec")?;
            let onset_thresh = reader.read_f32_finite("onset_thresh")?;
            let offset_thresh = reader.read_f32_finite("offset_thresh")?;
            let _reserved_pad = reader.read_f32_finite("reserved_pad")?;

            if !(0.0..=1.0).contains(&onset_thresh) || !(0.0..=1.0).contains(&offset_thresh) {
                return Err(format!(
                    "AMK2 onset_thresh/offset_thresh out of [0, 1]: ({onset_thresh}, {offset_thresh})"
                ));
            }
            (
                temp_kiai,
                temp_onset,
                temp_offset,
                enter_prob,
                exit_prob,
                enter_hold_sec,
                exit_hold_sec,
                onset_thresh,
                offset_thresh,
            )
        } else {
            let temp_kiai = reader.read_positive_temp("temperature")?;
            let enter_prob = reader.read_f32_finite("enter_prob")?;
            let exit_prob = reader.read_f32_finite("exit_prob")?;
            let enter_hold_sec = reader.read_f32_finite("enter_hold_sec")?;
            let exit_hold_sec = reader.read_f32_finite("exit_hold_sec")?;
            (
                temp_kiai,
                1.0,
                1.0,
                enter_prob,
                exit_prob,
                enter_hold_sec,
                exit_hold_sec,
                1.1,
                1.1,
            )
        };

        if !(0.0..=1.0).contains(&enter_prob) || !(0.0..=1.0).contains(&exit_prob) {
            return Err(format!(
                "{} enter_prob/exit_prob out of [0, 1]: ({enter_prob}, {exit_prob})",
                reader.tag
            ));
        }
        if exit_prob >= enter_prob {
            return Err(format!(
                "{} requires exit_prob < enter_prob: ({exit_prob}, {enter_prob})",
                reader.tag
            ));
        }
        if enter_hold_sec < 0.0 || exit_hold_sec < 0.0 {
            return Err(format!(
                "{} negative hold duration: ({enter_hold_sec}, {exit_hold_sec})",
                reader.tag
            ));
        }

        let stem_w = reader.read_f16_vec(hidden_dim * in_dim, "stem_w")?;
        let stem_b = reader.read_f16_vec(hidden_dim, "stem_b")?;
        let stem_ln_gamma = reader.read_f16_vec(hidden_dim, "stem_ln_gamma")?;
        let stem_ln_beta = reader.read_f16_vec(hidden_dim, "stem_ln_beta")?;

        let mut tcn_blocks = Vec::with_capacity(num_tcn_blocks);
        for (idx, dilation) in dilations.into_iter().enumerate() {
            let ln_gamma = reader.read_f16_vec(hidden_dim, &format!("tcn[{idx}].ln_gamma"))?;
            let ln_beta = reader.read_f16_vec(hidden_dim, &format!("tcn[{idx}].ln_beta"))?;
            let dw_w = reader.read_f16_vec(hidden_dim * 3, &format!("tcn[{idx}].dw_w"))?;
            let dw_b = reader.read_f16_vec(hidden_dim, &format!("tcn[{idx}].dw_b"))?;
            let pw_w = reader.read_f16_vec(hidden_dim * hidden_dim, &format!("tcn[{idx}].pw_w"))?;
            let pw_b = reader.read_f16_vec(hidden_dim, &format!("tcn[{idx}].pw_b"))?;
            tcn_blocks.push(TcnBlockWeights {
                dilation,
                ln_gamma,
                ln_beta,
                dw_w,
                dw_b,
                pw_w,
                pw_b,
            });
        }

        let gru_w_ih = reader.read_f16_vec(3 * hidden_dim * hidden_dim, "gru_w_ih")?;
        let gru_w_hh = reader.read_f16_vec(3 * hidden_dim * hidden_dim, "gru_w_hh")?;
        let gru_b_ih = reader.read_f16_vec(3 * hidden_dim, "gru_b_ih")?;
        let gru_b_hh = reader.read_f16_vec(3 * hidden_dim, "gru_b_hh")?;

        let head_ln_gamma = reader.read_f16_vec(hidden_dim, "head_ln_gamma")?;
        let head_ln_beta = reader.read_f16_vec(hidden_dim, "head_ln_beta")?;
        let head_kiai_w = reader.read_f16_vec(hidden_dim, "head_kiai_w")?;
        let head_kiai_b_vec = reader.read_f16_vec(1, "head_kiai_b")?;

        let (head_onset_w, head_onset_b, head_offset_w, head_offset_b) = if has_edge_heads {
            let onset_w = reader.read_f16_vec(hidden_dim, "head_onset_w")?;
            let onset_b = reader.read_f16_vec(1, "head_onset_b")?;
            let offset_w = reader.read_f16_vec(hidden_dim, "head_offset_w")?;
            let offset_b = reader.read_f16_vec(1, "head_offset_b")?;
            (onset_w, onset_b[0], offset_w, offset_b[0])
        } else {
            (vec![0.0; hidden_dim], 0.0, vec![0.0; hidden_dim], 0.0)
        };

        if reader.remaining() != 0 {
            return Err(format!(
                "{} unexpected trailing bytes: {} unread",
                reader.tag,
                reader.remaining()
            ));
        }

        Ok(Self {
            in_dim,
            hidden_dim,
            has_edge_heads,
            temp_kiai,
            temp_onset,
            temp_offset,
            base_enter_prob: enter_prob,
            base_exit_prob: exit_prob,
            onset_thresh,
            offset_thresh,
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
            head_kiai_w,
            head_kiai_b: head_kiai_b_vec[0],
            head_onset_w,
            head_onset_b,
            head_offset_w,
            head_offset_b,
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

    pub fn dilations(&self) -> Vec<usize> {
        self.tcn_blocks.iter().map(|b| b.dilation).collect()
    }

    pub fn has_edge_heads(&self) -> bool {
        self.has_edge_heads
    }

    pub fn temperature(&self) -> f32 {
        self.temp_kiai
    }

    pub fn temp_onset(&self) -> f32 {
        self.temp_onset
    }

    pub fn temp_offset(&self) -> f32 {
        self.temp_offset
    }

    pub fn onset_thresh(&self) -> f32 {
        self.onset_thresh
    }

    pub fn offset_thresh(&self) -> f32 {
        self.offset_thresh
    }

    pub fn hysteresis_config(&self) -> HysteresisConfig {
        self.hysteresis_config_for(ChorusSensitivity::default())
    }

    pub fn hysteresis_config_for(&self, sensitivity: ChorusSensitivity) -> HysteresisConfig {
        HysteresisConfig::for_sensitivity(
            self.base_enter_prob,
            self.base_exit_prob,
            self.onset_thresh,
            self.offset_thresh,
            sensitivity,
        )
    }
}

struct TcnBlockState {
    dilation: usize,
    ring_slots: usize,
    pos: usize,
    // Flat ring buffer of shape [ring_slots, hidden_dim].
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

pub struct NeuralChorusState {
    weights: Arc<NeuralChorusWeights>,
    tcn_states: Vec<TcnBlockState>,
    gru_h: Vec<f32>,
    // Pre-allocated scratch buffers so step() performs zero heap allocations.
    buf_h: Vec<f32>,
    buf_norm: Vec<f32>,
    buf_dw: Vec<f32>,
    buf_pw: Vec<f32>,
    buf_gi: Vec<f32>,
    buf_gh: Vec<f32>,
}

impl NeuralChorusState {
    pub fn new(weights: Arc<NeuralChorusWeights>) -> Self {
        let h = weights.hidden_dim;
        let tcn_states = weights
            .tcn_blocks
            .iter()
            .map(|b| TcnBlockState::new(b.dilation, h))
            .collect();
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
        }
    }

    pub fn reset(&mut self) {
        for st in &mut self.tcn_states {
            st.reset();
        }
        self.gru_h.fill(0.0);
        self.buf_h.fill(0.0);
        self.buf_norm.fill(0.0);
        self.buf_dw.fill(0.0);
        self.buf_pw.fill(0.0);
        self.buf_gi.fill(0.0);
        self.buf_gh.fill(0.0);
    }

    /// Runs one causal streaming step and returns the calibrated chorus probability in `(0, 1)`.
    /// Performs zero heap allocations.
    pub fn step(&mut self, features: &[f32; NORM_FEATURE_DIM]) -> f32 {
        self.step_all(features).kiai_prob
    }

    /// Runs one causal streaming step across the shared backbone and all three heads
    /// (`kiai`, `onset`, `offset`). For legacy `AMK1` weights (`has_edge_heads == false`),
    /// `onset_prob` and `offset_prob` are `0.0`. Performs zero heap allocations.
    pub fn step_all(&mut self, features: &[f32; NORM_FEATURE_DIM]) -> NeuralStepOutput {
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
        for (block_w, block_s) in w.tcn_blocks.iter().zip(self.tcn_states.iter_mut()) {
            layer_norm(
                &self.buf_h,
                &block_w.ln_gamma,
                &block_w.ln_beta,
                &mut self.buf_norm,
            );

            let slots = block_s.ring_slots;
            let pos = block_s.pos;
            let dst_off = pos * h;
            block_s.ring[dst_off..dst_off + h].copy_from_slice(&self.buf_norm);

            let idx_t = pos;
            let idx_td = (pos + slots - block_s.dilation) % slots;
            let idx_t2d = (pos + slots - 2 * block_s.dilation) % slots;
            let off_t = idx_t * h;
            let off_td = idx_td * h;
            let off_t2d = idx_t2d * h;

            for c in 0..h {
                let k_base = c * 3;
                let acc = block_w.dw_b[c]
                    + block_w.dw_w[k_base] * block_s.ring[off_t2d + c]
                    + block_w.dw_w[k_base + 1] * block_s.ring[off_td + c]
                    + block_w.dw_w[k_base + 2] * block_s.ring[off_t + c];
                self.buf_dw[c] = silu(acc);
            }

            block_s.pos = (pos + 1) % slots;

            linear_add(
                &self.buf_dw,
                &block_w.pw_w,
                &block_w.pw_b,
                &mut self.buf_pw,
                h,
                h,
            );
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

        // 4. Shared Head LayerNorm + Kiai / Onset / Offset linear heads.
        layer_norm(
            &self.gru_h,
            &w.head_ln_gamma,
            &w.head_ln_beta,
            &mut self.buf_norm,
        );
        let mut kiai_logit = w.head_kiai_b;
        for c in 0..h {
            kiai_logit += w.head_kiai_w[c] * self.buf_norm[c];
        }
        let kiai_prob = sigmoid(kiai_logit / w.temp_kiai);

        let (onset_prob, offset_prob) = if w.has_edge_heads {
            let mut onset_logit = w.head_onset_b;
            let mut offset_logit = w.head_offset_b;
            for c in 0..h {
                let x = self.buf_norm[c];
                onset_logit += w.head_onset_w[c] * x;
                offset_logit += w.head_offset_w[c] * x;
            }
            (
                sigmoid(onset_logit / w.temp_onset),
                sigmoid(offset_logit / w.temp_offset),
            )
        } else {
            (0.0, 0.0)
        };

        NeuralStepOutput {
            kiai_prob,
            onset_prob,
            offset_prob,
        }
    }
}

#[inline]
fn linear_add(x: &[f32], w: &[f32], b: &[f32], out: &mut [f32], out_dim: usize, in_dim: usize) {
    for row in 0..out_dim {
        let w_row = &w[row * in_dim..(row + 1) * in_dim];
        let mut acc = b[row];
        for col in 0..in_dim {
            acc += w_row[col] * x[col];
        }
        out[row] = acc;
    }
}

#[inline]
fn layer_norm(x: &[f32], gamma: &[f32], beta: &[f32], out: &mut [f32]) {
    let n = x.len() as f32;
    let mean = x.iter().sum::<f32>() / n;
    let var = x
        .iter()
        .map(|&v| {
            let d = v - mean;
            d * d
        })
        .sum::<f32>()
        / n;
    let inv_std = 1.0 / (var + LAYER_NORM_EPS).sqrt();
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
// Stage 4: ChorusHysteresis, ChorusOutput, ChorusDualOutput & ChorusEngine
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChorusOutput {
    pub active: bool,
    pub probability: f32,
    pub intensity: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChorusDualOutput {
    pub aggressive: ChorusOutput,
    pub conservative: ChorusOutput,
    pub raw: NeuralStepOutput,
}

impl ChorusDualOutput {
    pub fn output_for(self, sensitivity: ChorusSensitivity) -> ChorusOutput {
        match sensitivity {
            ChorusSensitivity::Aggressive => self.aggressive,
            ChorusSensitivity::Conservative => self.conservative,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ChorusPhase {
    Verse { enter_hold_sec: f32 },
    Chorus { exit_hold_sec: f32 },
}

#[derive(Clone, Copy, Debug)]
pub struct ChorusHysteresis {
    config: HysteresisConfig,
    phase: ChorusPhase,
    smooth_prob: f32,
    prev_raw_prob: f32,
}

impl Default for ChorusHysteresis {
    fn default() -> Self {
        Self::new(HysteresisConfig::default())
    }
}

impl ChorusHysteresis {
    pub fn new(config: HysteresisConfig) -> Self {
        Self {
            config,
            phase: ChorusPhase::Verse {
                enter_hold_sec: 0.0,
            },
            smooth_prob: 0.0,
            prev_raw_prob: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.phase = ChorusPhase::Verse {
            enter_hold_sec: 0.0,
        };
        self.smooth_prob = 0.0;
        self.prev_raw_prob = 0.0;
    }

    pub fn config(&self) -> HysteresisConfig {
        self.config
    }

    pub fn update(&mut self, raw_prob: f32, dt_sec: f32) -> ChorusOutput {
        self.update_step(
            NeuralStepOutput {
                kiai_prob: raw_prob,
                onset_prob: 0.0,
                offset_prob: 0.0,
            },
            dt_sec,
        )
    }

    pub fn update_step(&mut self, step: NeuralStepOutput, dt_sec: f32) -> ChorusOutput {
        let p = if step.kiai_prob.is_finite() {
            step.kiai_prob.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let onset = if step.onset_prob.is_finite() {
            step.onset_prob.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let offset = if step.offset_prob.is_finite() {
            step.offset_prob.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dt = if dt_sec.is_finite() && dt_sec > 0.0 {
            dt_sec
        } else {
            0.0
        };

        let delta_p = p - self.prev_raw_prob;
        self.prev_raw_prob = p;

        let prob_tau = if p >= self.smooth_prob {
            self.config.tau_up_sec
        } else {
            self.config.tau_down_sec
        };
        let prob_alpha = if prob_tau <= 1e-6 {
            1.0
        } else {
            1.0 - (-dt / prob_tau).exp()
        };
        self.smooth_prob = (self.smooth_prob + prob_alpha * (p - self.smooth_prob)).clamp(0.0, 1.0);

        self.phase = match self.phase {
            ChorusPhase::Verse { enter_hold_sec } => {
                let fast_enter = p >= self.config.fast_enter_prob
                    || (onset >= self.config.onset_snap_thresh && p >= self.config.onset_min_kiai)
                    || (delta_p >= self.config.delta_enter_jump
                        && p >= self.config.delta_enter_min_kiai);
                if fast_enter {
                    self.smooth_prob = self.smooth_prob.max(p);
                    ChorusPhase::Chorus { exit_hold_sec: 0.0 }
                } else if self.smooth_prob >= self.config.enter_prob {
                    let next_hold = enter_hold_sec + dt;
                    if next_hold + 1e-5 >= self.config.enter_hold_sec {
                        ChorusPhase::Chorus { exit_hold_sec: 0.0 }
                    } else {
                        ChorusPhase::Verse {
                            enter_hold_sec: next_hold,
                        }
                    }
                } else {
                    ChorusPhase::Verse {
                        enter_hold_sec: 0.0,
                    }
                }
            }
            ChorusPhase::Chorus { exit_hold_sec } => {
                let fast_exit = p <= self.config.fast_exit_prob
                    || (offset >= self.config.offset_snap_thresh
                        && p <= self.config.offset_max_kiai);
                if fast_exit {
                    self.smooth_prob = self.smooth_prob.min(p);
                    ChorusPhase::Verse {
                        enter_hold_sec: 0.0,
                    }
                } else if self.smooth_prob <= self.config.exit_prob {
                    let next_hold = exit_hold_sec + dt;
                    if next_hold + 1e-5 >= self.config.exit_hold_sec {
                        ChorusPhase::Verse {
                            enter_hold_sec: 0.0,
                        }
                    } else {
                        ChorusPhase::Chorus {
                            exit_hold_sec: next_hold,
                        }
                    }
                } else {
                    ChorusPhase::Chorus { exit_hold_sec: 0.0 }
                }
            }
        };

        let active = matches!(self.phase, ChorusPhase::Chorus { .. });
        let intensity = if active {
            let span = (1.0 - self.config.exit_prob).max(1e-3);
            let norm_p = ((self.smooth_prob - self.config.exit_prob) / span).clamp(0.0, 1.0);
            (self.config.active_floor + (1.0 - self.config.active_floor) * norm_p).clamp(0.0, 1.0)
        } else if self.config.pre_glow_max > 0.0 && self.smooth_prob > self.config.pre_glow_start {
            let span = (self.config.enter_prob - self.config.pre_glow_start).max(1e-3);
            let norm_pre =
                ((self.smooth_prob - self.config.pre_glow_start) / span).clamp(0.0, 1.0);
            (self.config.pre_glow_max * norm_pre).clamp(0.0, 1.0)
        } else {
            0.0
        };

        ChorusOutput {
            active,
            probability: self.smooth_prob,
            intensity,
        }
    }
}

enum ChorusBackend {
    Neural(NeuralChorusState),
}

impl ChorusBackend {
    fn reset(&mut self) {
        match self {
            ChorusBackend::Neural(state) => state.reset(),
        }
    }

    fn step_all(&mut self, features: &[f32; NORM_FEATURE_DIM]) -> NeuralStepOutput {
        match self {
            ChorusBackend::Neural(state) => state.step_all(features),
        }
    }
}

pub struct ChorusEngine {
    extractor: RawFeatureExtractor,
    normalizer: CausalNormalizer,
    backend: ChorusBackend,
    hysteresis_aggressive: ChorusHysteresis,
    hysteresis_conservative: ChorusHysteresis,
    current: ChorusDualOutput,
}

impl ChorusEngine {
    pub fn new_embedded() -> Self {
        Self::new_neural(embedded_chorus_weights())
    }

    pub fn new_neural(weights: Arc<NeuralChorusWeights>) -> Self {
        let aggressive_cfg = weights.hysteresis_config_for(ChorusSensitivity::Aggressive);
        let conservative_cfg = weights.hysteresis_config_for(ChorusSensitivity::Conservative);
        Self {
            extractor: RawFeatureExtractor::new(),
            normalizer: CausalNormalizer::new(),
            backend: ChorusBackend::Neural(NeuralChorusState::new(weights)),
            hysteresis_aggressive: ChorusHysteresis::new(aggressive_cfg),
            hysteresis_conservative: ChorusHysteresis::new(conservative_cfg),
            current: ChorusDualOutput::default(),
        }
    }

    pub fn push_pcm(&mut self, stereo_pcm: &[[f32; 2]], sample_rate: u32) -> Option<ChorusOutput> {
        self.push_pcm_dual(stereo_pcm, sample_rate)
            .map(|dual| dual.aggressive)
    }

    pub fn push_pcm_dual(
        &mut self,
        stereo_pcm: &[[f32; 2]],
        sample_rate: u32,
    ) -> Option<ChorusDualOutput> {
        let mut latest: Option<ChorusDualOutput> = None;
        let normalizer = &mut self.normalizer;
        let backend = &mut self.backend;
        let hysteresis_aggressive = &mut self.hysteresis_aggressive;
        let hysteresis_conservative = &mut self.hysteresis_conservative;
        let current = &mut self.current;

        self.extractor.push_pcm(stereo_pcm, sample_rate, |frame| {
            let dual = eval_raw_frame(
                &frame,
                normalizer,
                backend,
                hysteresis_aggressive,
                hysteresis_conservative,
            );
            *current = dual;
            latest = Some(dual);
        });
        latest
    }

    pub fn push_raw_frame(&mut self, frame: &RawChorusFrame) -> ChorusOutput {
        self.push_raw_frame_dual(frame).aggressive
    }

    pub fn push_raw_frame_dual(&mut self, frame: &RawChorusFrame) -> ChorusDualOutput {
        let dual = eval_raw_frame(
            frame,
            &mut self.normalizer,
            &mut self.backend,
            &mut self.hysteresis_aggressive,
            &mut self.hysteresis_conservative,
        );
        self.current = dual;
        dual
    }

    pub fn reset(&mut self) {
        self.extractor.reset();
        self.normalizer.reset();
        self.backend.reset();
        self.hysteresis_aggressive.reset();
        self.hysteresis_conservative.reset();
        self.current = ChorusDualOutput::default();
    }

    pub fn current(&self) -> ChorusOutput {
        self.current.aggressive
    }

    pub fn current_dual(&self) -> ChorusDualOutput {
        self.current
    }

    pub fn output_for(&self, sensitivity: ChorusSensitivity) -> ChorusOutput {
        self.current.output_for(sensitivity)
    }
}

fn eval_raw_frame(
    frame: &RawChorusFrame,
    normalizer: &mut CausalNormalizer,
    backend: &mut ChorusBackend,
    hysteresis_aggressive: &mut ChorusHysteresis,
    hysteresis_conservative: &mut ChorusHysteresis,
) -> ChorusDualOutput {
    let raw = if !frame.rms_db.is_finite() || frame.rms_db <= AUDIBLE_RMS_DB_GATE {
        NeuralStepOutput::default()
    } else {
        let features = normalizer.push_frame(frame);
        backend.step_all(&features)
    };
    let aggressive = hysteresis_aggressive.update_step(raw, CHORUS_DT_SEC);
    let conservative = hysteresis_conservative.update_step(raw, CHORUS_DT_SEC);
    ChorusDualOutput {
        aggressive,
        conservative,
        raw,
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn synth_multi_section_stereo(sample_rate: u32, duration_sec: usize, gain: f32) -> Vec<[f32; 2]> {
        let sr = sample_rate as f64;
        let total_samples = (sample_rate as usize) * duration_sec;
        let mut pcm = Vec::with_capacity(total_samples);
        // Deterministic broadband texture so all mel bands stay well above numeric noise.
        let mut lcg: u64 = 0x1234_5678_9ABC_DEF1;

        for i in 0..total_samples {
            let t = (i as f64) / sr;
            lcg = lcg.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let noise = (((lcg >> 33) as f64) / ((1u64 << 31) as f64)) * 2.0 - 1.0;

            let (l, r) = if t < 6.0 {
                // Section 1: quiet narrow verse
                let base = 0.08 * (2.0 * PI_F64 * 220.0 * t).sin()
                    + 0.05 * (2.0 * PI_F64 * 330.0 * t).sin()
                    + 0.03 * (2.0 * PI_F64 * 660.0 * t).sin()
                    + 0.015 * noise;
                (base, base * 0.96)
            } else if t < 14.0 {
                // Section 2: wide loud harmonic chorus
                let common = 0.25 * (2.0 * PI_F64 * 110.0 * t).sin()
                    + 0.20 * (2.0 * PI_F64 * 440.0 * t).sin()
                    + 0.16 * (2.0 * PI_F64 * 554.37 * t).sin()
                    + 0.14 * (2.0 * PI_F64 * 659.25 * t).sin()
                    + 0.10 * (2.0 * PI_F64 * 1760.0 * t).sin()
                    + 0.06 * noise;
                let side = 0.16 * (2.0 * PI_F64 * 880.0 * t).sin()
                    + 0.10 * (2.0 * PI_F64 * 1318.5 * t).sin();
                (common + side, common - side)
            } else {
                // Section 3: return to quiet verse
                let base = 0.09 * (2.0 * PI_F64 * 196.0 * t).sin()
                    + 0.05 * (2.0 * PI_F64 * 293.66 * t).sin()
                    + 0.015 * noise;
                (base, base * 0.98)
            };

            pcm.push([(l as f32) * gain, (r as f32) * gain]);
        }
        pcm
    }

    fn build_test_amk1_bytes(
        hidden_dim: usize,
        dilations: &[usize],
        temperature: f32,
        enter_prob: f32,
        exit_prob: f32,
        enter_hold_sec: f32,
        exit_hold_sec: f32,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&AMK1_MAGIC);
        out.extend_from_slice(&AMK1_VERSION.to_le_bytes());
        out.extend_from_slice(&(NORM_FEATURE_DIM as u32).to_le_bytes());
        out.extend_from_slice(&(hidden_dim as u32).to_le_bytes());
        out.extend_from_slice(&(dilations.len() as u32).to_le_bytes());
        for &d in dilations {
            out.extend_from_slice(&(d as u32).to_le_bytes());
        }
        out.extend_from_slice(&temperature.to_le_bytes());
        out.extend_from_slice(&enter_prob.to_le_bytes());
        out.extend_from_slice(&exit_prob.to_le_bytes());
        out.extend_from_slice(&enter_hold_sec.to_le_bytes());
        out.extend_from_slice(&exit_hold_sec.to_le_bytes());

        let mut seed: u64 = 0xCAFE_BABE_1029_3847;
        let mut push_weights = |buf: &mut Vec<u8>, count: usize, scale: f32, bias_offset: f32| {
            for _ in 0..count {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let u = (((seed >> 33) as f32) / ((1u64 << 31) as f32)) * 2.0 - 1.0;
                let v = u * scale + bias_offset;
                buf.extend_from_slice(&f32_to_f16(v).to_le_bytes());
            }
        };

        // Stem linear + LN
        push_weights(&mut out, hidden_dim * NORM_FEATURE_DIM, 0.15, 0.0);
        push_weights(&mut out, hidden_dim, 0.05, 0.0);
        push_weights(&mut out, hidden_dim, 0.10, 1.0);
        push_weights(&mut out, hidden_dim, 0.05, 0.0);

        // TCN blocks
        for _ in dilations {
            push_weights(&mut out, hidden_dim, 0.10, 1.0); // ln_gamma
            push_weights(&mut out, hidden_dim, 0.05, 0.0); // ln_beta
            push_weights(&mut out, hidden_dim * 3, 0.25, 0.0); // dw_w
            push_weights(&mut out, hidden_dim, 0.05, 0.0); // dw_b
            push_weights(&mut out, hidden_dim * hidden_dim, 0.15, 0.0); // pw_w
            push_weights(&mut out, hidden_dim, 0.05, 0.0); // pw_b
        }

        // GRU
        push_weights(&mut out, 3 * hidden_dim * hidden_dim, 0.15, 0.0);
        push_weights(&mut out, 3 * hidden_dim * hidden_dim, 0.15, 0.0);
        push_weights(&mut out, 3 * hidden_dim, 0.05, 0.0);
        push_weights(&mut out, 3 * hidden_dim, 0.05, 0.0);

        // Head LN + Linear
        push_weights(&mut out, hidden_dim, 0.10, 1.0);
        push_weights(&mut out, hidden_dim, 0.05, 0.0);
        push_weights(&mut out, hidden_dim, 0.25, 0.0);
        push_weights(&mut out, 1, 0.10, 0.0);

        out
    }

    fn build_test_amk2_bytes(
        hidden_dim: usize,
        dilations: &[usize],
        temp_kiai: f32,
        temp_onset: f32,
        temp_offset: f32,
        enter_prob: f32,
        exit_prob: f32,
        enter_hold_sec: f32,
        exit_hold_sec: f32,
        onset_thresh: f32,
        offset_thresh: f32,
        reserved_pad: f32,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&AMK2_MAGIC);
        out.extend_from_slice(&AMK2_VERSION.to_le_bytes());
        out.extend_from_slice(&(NORM_FEATURE_DIM as u32).to_le_bytes());
        out.extend_from_slice(&(hidden_dim as u32).to_le_bytes());
        out.extend_from_slice(&(dilations.len() as u32).to_le_bytes());
        for &d in dilations {
            out.extend_from_slice(&(d as u32).to_le_bytes());
        }
        out.extend_from_slice(&temp_kiai.to_le_bytes());
        out.extend_from_slice(&temp_onset.to_le_bytes());
        out.extend_from_slice(&temp_offset.to_le_bytes());
        out.extend_from_slice(&enter_prob.to_le_bytes());
        out.extend_from_slice(&exit_prob.to_le_bytes());
        out.extend_from_slice(&enter_hold_sec.to_le_bytes());
        out.extend_from_slice(&exit_hold_sec.to_le_bytes());
        out.extend_from_slice(&onset_thresh.to_le_bytes());
        out.extend_from_slice(&offset_thresh.to_le_bytes());
        out.extend_from_slice(&reserved_pad.to_le_bytes());

        let mut seed: u64 = 0xDEAD_BEEF_9182_7364;
        let mut push_weights = |buf: &mut Vec<u8>, count: usize, scale: f32, bias_offset: f32| {
            for _ in 0..count {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let u = (((seed >> 33) as f32) / ((1u64 << 31) as f32)) * 2.0 - 1.0;
                let v = u * scale + bias_offset;
                buf.extend_from_slice(&f32_to_f16(v).to_le_bytes());
            }
        };

        // Stem linear + LN
        push_weights(&mut out, hidden_dim * NORM_FEATURE_DIM, 0.15, 0.0);
        push_weights(&mut out, hidden_dim, 0.05, 0.0);
        push_weights(&mut out, hidden_dim, 0.10, 1.0);
        push_weights(&mut out, hidden_dim, 0.05, 0.0);

        // TCN blocks
        for _ in dilations {
            push_weights(&mut out, hidden_dim, 0.10, 1.0); // ln_gamma
            push_weights(&mut out, hidden_dim, 0.05, 0.0); // ln_beta
            push_weights(&mut out, hidden_dim * 3, 0.25, 0.0); // dw_w
            push_weights(&mut out, hidden_dim, 0.05, 0.0); // dw_b
            push_weights(&mut out, hidden_dim * hidden_dim, 0.15, 0.0); // pw_w
            push_weights(&mut out, hidden_dim, 0.05, 0.0); // pw_b
        }

        // GRU
        push_weights(&mut out, 3 * hidden_dim * hidden_dim, 0.15, 0.0);
        push_weights(&mut out, 3 * hidden_dim * hidden_dim, 0.15, 0.0);
        push_weights(&mut out, 3 * hidden_dim, 0.05, 0.0);
        push_weights(&mut out, 3 * hidden_dim, 0.05, 0.0);

        // Head LN + Kiai + Onset + Offset
        push_weights(&mut out, hidden_dim, 0.10, 1.0);
        push_weights(&mut out, hidden_dim, 0.05, 0.0);
        push_weights(&mut out, hidden_dim, 0.25, 0.0);
        push_weights(&mut out, 1, 0.10, 0.0);
        push_weights(&mut out, hidden_dim, 0.25, 0.0);
        push_weights(&mut out, 1, 0.10, -0.3);
        push_weights(&mut out, hidden_dim, 0.25, 0.0);
        push_weights(&mut out, 1, 0.10, 0.2);

        out
    }

    fn offline_batch_reference(
        weights: &NeuralChorusWeights,
        seq: &[[f32; NORM_FEATURE_DIM]],
    ) -> Vec<NeuralStepOutput> {
        let hidden = weights.hidden_dim;
        let t_len = seq.len();
        let mut seq_h = vec![vec![0.0f32; hidden]; t_len];
        for t in 0..t_len {
            let mut lin = vec![0.0f32; hidden];
            linear_add(
                &seq[t],
                &weights.stem_w,
                &weights.stem_b,
                &mut lin,
                hidden,
                NORM_FEATURE_DIM,
            );
            layer_norm(
                &lin,
                &weights.stem_ln_gamma,
                &weights.stem_ln_beta,
                &mut seq_h[t],
            );
            for v in &mut seq_h[t] {
                *v = silu(*v);
            }
        }
        for block in &weights.tcn_blocks {
            let mut normed = vec![vec![0.0f32; hidden]; t_len];
            for t in 0..t_len {
                layer_norm(&seq_h[t], &block.ln_gamma, &block.ln_beta, &mut normed[t]);
            }
            let d = block.dilation;
            for t in 0..t_len {
                let mut dw = vec![0.0f32; hidden];
                for c in 0..hidden {
                    let x_t2d = if t >= 2 * d { normed[t - 2 * d][c] } else { 0.0 };
                    let x_td = if t >= d { normed[t - d][c] } else { 0.0 };
                    let x_t = normed[t][c];
                    let k = c * 3;
                    dw[c] = silu(
                        block.dw_b[c]
                            + block.dw_w[k] * x_t2d
                            + block.dw_w[k + 1] * x_td
                            + block.dw_w[k + 2] * x_t,
                    );
                }
                let mut pw = vec![0.0f32; hidden];
                linear_add(&dw, &block.pw_w, &block.pw_b, &mut pw, hidden, hidden);
                for c in 0..hidden {
                    seq_h[t][c] += pw[c];
                }
            }
        }
        let mut ref_h = vec![0.0f32; hidden];
        let mut outputs = Vec::with_capacity(t_len);
        for t in 0..t_len {
            let mut gi = vec![0.0f32; 3 * hidden];
            let mut gh = vec![0.0f32; 3 * hidden];
            linear_add(
                &seq_h[t],
                &weights.gru_w_ih,
                &weights.gru_b_ih,
                &mut gi,
                3 * hidden,
                hidden,
            );
            linear_add(
                &ref_h,
                &weights.gru_w_hh,
                &weights.gru_b_hh,
                &mut gh,
                3 * hidden,
                hidden,
            );
            for c in 0..hidden {
                let r = sigmoid(gi[c] + gh[c]);
                let z = sigmoid(gi[hidden + c] + gh[hidden + c]);
                let n = (gi[2 * hidden + c] + r * gh[2 * hidden + c]).tanh();
                ref_h[c] = (1.0 - z) * n + z * ref_h[c];
            }
            let mut head_in = vec![0.0f32; hidden];
            layer_norm(
                &ref_h,
                &weights.head_ln_gamma,
                &weights.head_ln_beta,
                &mut head_in,
            );
            let kiai_logit: f32 = weights.head_kiai_b
                + weights
                    .head_kiai_w
                    .iter()
                    .zip(head_in.iter())
                    .map(|(a, b)| a * b)
                    .sum::<f32>();
            let kiai_prob = sigmoid(kiai_logit / weights.temp_kiai);
            let (onset_prob, offset_prob) = if weights.has_edge_heads {
                let onset_logit: f32 = weights.head_onset_b
                    + weights
                        .head_onset_w
                        .iter()
                        .zip(head_in.iter())
                        .map(|(a, b)| a * b)
                        .sum::<f32>();
                let offset_logit: f32 = weights.head_offset_b
                    + weights
                        .head_offset_w
                        .iter()
                        .zip(head_in.iter())
                        .map(|(a, b)| a * b)
                        .sum::<f32>();
                (
                    sigmoid(onset_logit / weights.temp_onset),
                    sigmoid(offset_logit / weights.temp_offset),
                )
            } else {
                (0.0, 0.0)
            };
            outputs.push(NeuralStepOutput {
                kiai_prob,
                onset_prob,
                offset_prob,
            });
        }
        outputs
    }

    #[test]
    fn f16_roundtrip_accuracy() {
        assert_eq!(f16_to_f32(f32_to_f16(0.0)).to_bits(), 0.0f32.to_bits());
        assert_eq!(f16_to_f32(f32_to_f16(-0.0)).to_bits(), (-0.0f32).to_bits());
        assert_eq!(f16_to_f32(f32_to_f16(1.0)), 1.0);
        assert_eq!(f16_to_f32(f32_to_f16(-1.0)), -1.0);
        assert_eq!(f16_to_f32(f32_to_f16(65504.0)), 65504.0);
        assert_eq!(f16_to_f32(f32_to_f16(-65504.0)), -65504.0);
        assert!(f16_to_f32(f32_to_f16(f32::INFINITY)).is_infinite());
        assert!(f16_to_f32(f32_to_f16(f32::NEG_INFINITY)).is_infinite());
        assert!(f16_to_f32(f32_to_f16(f32::NAN)).is_nan());

        // Subnormals: smallest positive binary16 = 2^-24, largest subnormal = 1023 * 2^-24.
        let min_sub = 2.0f32.powi(-24);
        assert_eq!(f32_to_f16(min_sub), 0x0001);
        assert_eq!(f16_to_f32(0x0001), min_sub);
        let max_sub = 1023.0 * min_sub;
        assert_eq!(f32_to_f16(max_sub), 0x03FF);
        assert_eq!(f16_to_f32(0x03FF), max_sub);
        let neg_sub = -42.0 * min_sub;
        assert_eq!(f16_to_f32(f32_to_f16(neg_sub)), neg_sub);

        // Exhaustive roundtrip across all finite u16 bit patterns.
        for bits in 0u16..=u16::MAX {
            let f = f16_to_f32(bits);
            if f.is_nan() {
                assert!(f16_to_f32(f32_to_f16(f)).is_nan());
            } else {
                assert_eq!(
                    f32_to_f16(f),
                    bits,
                    "roundtrip mismatch for f16 bits 0x{bits:04X} ({f})"
                );
            }
        }

        // Typical neural weight precision (< 1e-3 relative error).
        for &val in &[-2.75f32, -0.314159, -0.01234, 0.0005, 0.123456, 3.14159] {
            let rt = f16_to_f32(f32_to_f16(val));
            let rel_err = (rt - val).abs() / val.abs().max(1e-6);
            assert!(
                rel_err < 1e-3,
                "f16 weight precision error too large for {val}: got {rt} (rel={rel_err})"
            );
        }
    }

    #[test]
    fn system_volume_invariance_at_minus_26db() {
        for &sr in &[24_000u32, 48_000u32] {
            let pcm_loud = synth_multi_section_stereo(sr, 20, 1.0);
            let pcm_quiet = synth_multi_section_stereo(sr, 20, 0.05);

            let mut ext_loud = RawFeatureExtractor::new();
            let mut norm_loud = CausalNormalizer::new();
            let mut feats_loud = Vec::new();
            ext_loud.push_pcm(&pcm_loud, sr, |frame| {
                feats_loud.push(norm_loud.push_frame(&frame));
            });

            let mut ext_quiet = RawFeatureExtractor::new();
            let mut norm_quiet = CausalNormalizer::new();
            let mut feats_quiet = Vec::new();
            ext_quiet.push_pcm(&pcm_quiet, sr, |frame| {
                feats_quiet.push(norm_quiet.push_frame(&frame));
            });

            assert_eq!(feats_loud.len(), feats_quiet.len());
            assert!(
                feats_loud.len() >= 390,
                "expected ~400 frames at 20 Hz for 20s, got {}",
                feats_loud.len()
            );

            let mut max_diff = 0.0f32;
            for (t, (fl, fq)) in feats_loud.iter().zip(feats_quiet.iter()).enumerate() {
                for d in 0..NORM_FEATURE_DIM {
                    assert!(fl[d].is_finite() && fq[d].is_finite());
                    let diff = (fl[d] - fq[d]).abs();
                    if diff > max_diff {
                        max_diff = diff;
                    }
                    assert!(
                        diff < 1e-4,
                        "sr={sr} frame={t} dim={d}: loud={} quiet={} diff={diff}",
                        fl[d],
                        fq[d]
                    );
                }
            }
            assert!(max_diff < 1e-4, "sr={sr} max_diff={max_diff}");
        }
    }

    #[test]
    fn self_similarity_recurrence_detects_repeating_block() {
        let sr = CHORUS_SR;
        let duration_sec = 25usize;
        let total = (sr as usize) * duration_sec;
        let mut pcm = Vec::with_capacity(total);

        let synth_hook = |local_t: f64| -> [f32; 2] {
            // 4-second harmonic melody block (2 chords across 4s).
            let (f1, f2, f3) = if local_t < 2.0 {
                (261.63, 329.63, 392.00) // C major
            } else {
                (293.66, 369.99, 440.00) // D major
            };
            let s = 0.22 * (2.0 * PI_F64 * f1 * local_t).sin()
                + 0.18 * (2.0 * PI_F64 * f2 * local_t).sin()
                + 0.15 * (2.0 * PI_F64 * f3 * local_t).sin()
                + 0.08 * (2.0 * PI_F64 * (f1 * 2.0) * local_t).sin();
            [s as f32, (s * 0.9) as f32]
        };

        for i in 0..total {
            let t = (i as f64) / (sr as f64);
            let sample = if t < 4.0 {
                synth_hook(t)
            } else if t < 20.0 {
                // Distinct non-repeating bridge harmony (F# / G# / B).
                let f_shift = 1.0 + 0.03 * (t - 4.0);
                let s = 0.18 * (2.0 * PI_F64 * 185.0 * f_shift * t).sin()
                    + 0.14 * (2.0 * PI_F64 * 233.08 * f_shift * t).sin()
                    + 0.10 * (2.0 * PI_F64 * 311.13 * t).sin();
                [s as f32, s as f32]
            } else if t < 24.0 {
                // Exact repeat of the 4-second hook at t = 20..24s.
                synth_hook(t - 20.0)
            } else {
                synth_hook(3.99)
            };
            pcm.push(sample);
        }

        let mut ext = RawFeatureExtractor::new();
        let mut norm = CausalNormalizer::new();
        let mut sim_max_series = Vec::new();
        let mut warmup_series = Vec::new();
        ext.push_pcm(&pcm, sr, |frame| {
            let feat = norm.push_frame(&frame);
            sim_max_series.push(feat[44]);
            warmup_series.push(feat[47]);
        });

        assert_eq!(sim_max_series.len(), 500);
        // Warmup feature reaches 1.0 at 300 audible frames (15.0s at 20 Hz).
        assert!((warmup_series[149] - 0.5).abs() < 1e-6);
        assert_eq!(warmup_series[299], 1.0);
        // Strictly zero before 12.5s (no history slot has age >= 24 slots yet at 0.5s stride).
        for (idx, &val) in sim_max_series[..240].iter().enumerate() {
            assert_eq!(val, 0.0, "expected 0.0 similarity before 12s at frame {idx}");
        }
        // With 1.0s rolling window at 20 Hz, t = 21.0s (frame 419, covering 20.0s..21.0s)
        // matches t = 0.0s..1.0s (stored at t = 1.0s, age = 40 slots >= 24).
        let sim_at_21s = sim_max_series[419];
        assert!(
            sim_at_21s > 0.85,
            "expected sim_max > 0.85 at t=21.0s (1.0s window), got {sim_at_21s}"
        );
        let sim_at_22s = sim_max_series[439];
        assert!(
            sim_at_22s > 0.85,
            "expected sim_max > 0.85 at t=22.0s, got {sim_at_22s}"
        );
    }

    #[test]
    fn amk1_roundtrip_and_streaming_tcn_gru_exactness() {
        let hidden = 16;
        let dilations = [1usize, 2, 4];
        let blob = build_test_amk1_bytes(hidden, &dilations, 1.25, 0.62, 0.38, 0.5, 0.9);
        let weights = Arc::new(NeuralChorusWeights::from_bytes(&blob).expect("valid AMK1"));

        assert_eq!(weights.in_dim(), NORM_FEATURE_DIM);
        assert_eq!(weights.hidden_dim(), hidden);
        assert_eq!(weights.num_tcn_blocks(), 3);
        assert!(!weights.has_edge_heads());
        assert!((weights.temperature() - 1.25).abs() < 1e-6);
        assert!(weights.onset_thresh() > 1.0);
        assert!(weights.offset_thresh() > 1.0);
        assert!(
            weights
                .hysteresis_config_for(ChorusSensitivity::Aggressive)
                .onset_snap_thresh
                > 1.0
        );
        assert!(
            weights
                .hysteresis_config_for(ChorusSensitivity::Conservative)
                .onset_snap_thresh
                > 1.0
        );

        let mut seq = Vec::new();
        for t in 0..20usize {
            let mut x = [0.0f32; NORM_FEATURE_DIM];
            for (d, slot) in x.iter_mut().enumerate() {
                *slot = (((t * 31 + d * 17) as f32) * 0.13).sin() * 0.8;
            }
            seq.push(x);
        }

        let mut state = NeuralChorusState::new(Arc::clone(&weights));
        let mut outs_run1 = Vec::new();
        for x in &seq {
            let o = state.step_all(x);
            assert!(o.kiai_prob.is_finite() && o.kiai_prob > 0.0 && o.kiai_prob < 1.0);
            assert_eq!(o.onset_prob, 0.0);
            assert_eq!(o.offset_prob, 0.0);
            outs_run1.push(o);
        }

        // Exact bit-identical determinism after reset(), and step() matches step_all().kiai_prob.
        state.reset();
        for (t, x) in seq.iter().enumerate() {
            let p = state.step(x);
            assert_eq!(
                outs_run1[t].kiai_prob.to_bits(),
                p.to_bits(),
                "reset / step() mismatch at step {t}"
            );
        }

        let ref_outs = offline_batch_reference(&weights, &seq);
        for (t, (s, r)) in outs_run1.iter().zip(ref_outs.iter()).enumerate() {
            assert!(
                (s.kiai_prob - r.kiai_prob).abs() < 1e-6,
                "AMK1 streaming vs batch mismatch at t={t}: stream={} ref={}",
                s.kiai_prob,
                r.kiai_prob
            );
        }
    }

    #[test]
    fn amk2_roundtrip_and_three_head_streaming_exactness() {
        let hidden = 16;
        let dilations = [1usize, 2, 4, 8];
        let blob = build_test_amk2_bytes(
            hidden, &dilations, 1.25, 0.85, 1.40, 0.62, 0.38, 0.05, 0.15, 0.52, 0.48, 0.0,
        );
        let weights = Arc::new(NeuralChorusWeights::from_bytes(&blob).expect("valid AMK2"));

        assert_eq!(weights.in_dim(), NORM_FEATURE_DIM);
        assert_eq!(weights.hidden_dim(), hidden);
        assert_eq!(weights.num_tcn_blocks(), 4);
        assert_eq!(weights.dilations(), dilations);
        assert!(weights.has_edge_heads());
        assert!((weights.temperature() - 1.25).abs() < 1e-6);
        assert!((weights.temp_onset() - 0.85).abs() < 1e-6);
        assert!((weights.temp_offset() - 1.40).abs() < 1e-6);
        assert!((weights.onset_thresh() - 0.52).abs() < 1e-6);
        assert!((weights.offset_thresh() - 0.48).abs() < 1e-6);

        let mut seq = Vec::new();
        for t in 0..24usize {
            let mut x = [0.0f32; NORM_FEATURE_DIM];
            for (d, slot) in x.iter_mut().enumerate() {
                *slot = (((t * 29 + d * 13) as f32) * 0.11).cos() * 0.75;
            }
            seq.push(x);
        }

        let mut state = NeuralChorusState::new(Arc::clone(&weights));
        let mut outs_run1 = Vec::new();
        for x in &seq {
            let o = state.step_all(x);
            assert!(o.kiai_prob.is_finite() && o.kiai_prob > 0.0 && o.kiai_prob < 1.0);
            assert!(o.onset_prob.is_finite() && o.onset_prob > 0.0 && o.onset_prob < 1.0);
            assert!(o.offset_prob.is_finite() && o.offset_prob > 0.0 && o.offset_prob < 1.0);
            outs_run1.push(o);
        }

        // Exact bit-identical determinism across all 3 heads after reset().
        state.reset();
        for (t, x) in seq.iter().enumerate() {
            let o2 = state.step_all(x);
            assert_eq!(outs_run1[t].kiai_prob.to_bits(), o2.kiai_prob.to_bits());
            assert_eq!(outs_run1[t].onset_prob.to_bits(), o2.onset_prob.to_bits());
            assert_eq!(outs_run1[t].offset_prob.to_bits(), o2.offset_prob.to_bits());
        }

        // Compare all 3 heads against independent offline causal batch reference.
        let ref_outs = offline_batch_reference(&weights, &seq);
        for (t, (s, r)) in outs_run1.iter().zip(ref_outs.iter()).enumerate() {
            assert!(
                (s.kiai_prob - r.kiai_prob).abs() < 1e-6,
                "AMK2 kiai mismatch at t={t}: stream={} ref={}",
                s.kiai_prob,
                r.kiai_prob
            );
            assert!(
                (s.onset_prob - r.onset_prob).abs() < 1e-6,
                "AMK2 onset mismatch at t={t}: stream={} ref={}",
                s.onset_prob,
                r.onset_prob
            );
            assert!(
                (s.offset_prob - r.offset_prob).abs() < 1e-6,
                "AMK2 offset mismatch at t={t}: stream={} ref={}",
                s.offset_prob,
                r.offset_prob
            );
        }
    }

    #[test]
    fn amk1_rejects_corrupt_and_truncated_bytes() {
        let valid = build_test_amk1_bytes(8, &[1, 2], 1.0, 0.6, 0.4, 0.5, 1.0);

        // Bad magic
        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert!(NeuralChorusWeights::from_bytes(&bad_magic).is_err());

        // Bad version
        let mut bad_ver = valid.clone();
        bad_ver[4..8].copy_from_slice(&2u32.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&bad_ver).is_err());

        // Bad in_dim
        let mut bad_in = valid.clone();
        bad_in[8..12].copy_from_slice(&32u32.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&bad_in).is_err());

        // Bad hidden_dim (0 and >256)
        let mut bad_h0 = valid.clone();
        bad_h0[12..16].copy_from_slice(&0u32.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&bad_h0).is_err());
        let mut bad_hbig = valid.clone();
        bad_hbig[12..16].copy_from_slice(&512u32.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&bad_hbig).is_err());

        // Bad dilation (0)
        let mut bad_dil = valid.clone();
        bad_dil[20..24].copy_from_slice(&0u32.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&bad_dil).is_err());

        // Truncated payload
        let truncated = &valid[..valid.len() - 2];
        assert!(NeuralChorusWeights::from_bytes(truncated).is_err());

        // Extra trailing bytes
        let mut trailing = valid.clone();
        trailing.push(0);
        assert!(NeuralChorusWeights::from_bytes(&trailing).is_err());

        // NaN weight in payload (last 2 bytes = head_kiai_b)
        let mut nan_weight = valid.clone();
        let len = nan_weight.len();
        nan_weight[len - 2..len].copy_from_slice(&0x7E00u16.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&nan_weight).is_err());
    }

    #[test]
    fn amk2_rejects_invalid_headers_and_truncated_bytes() {
        let valid = build_test_amk2_bytes(
            8,
            &[1, 2],
            1.0,
            1.1,
            0.9,
            0.60,
            0.40,
            0.05,
            0.15,
            0.55,
            0.55,
            0.0,
        );
        assert!(NeuralChorusWeights::from_bytes(&valid).is_ok());

        // Tail starts at byte 20 + 2 * 4 = 28.
        let tail_off = 28usize;

        // Wrong version for AMK2
        let mut bad_ver = valid.clone();
        bad_ver[4..8].copy_from_slice(&1u32.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&bad_ver).is_err());

        // Dilation out of 1..=128 range
        let mut bad_dil_zero = valid.clone();
        bad_dil_zero[20..24].copy_from_slice(&0u32.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&bad_dil_zero).is_err());
        let mut bad_dil_hi = valid.clone();
        bad_dil_hi[20..24].copy_from_slice(&129u32.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&bad_dil_hi).is_err());

        // Non-positive temperatures (kiai, onset, offset)
        for temp_idx in 0..3usize {
            let off = tail_off + temp_idx * 4;
            let mut zero_t = valid.clone();
            zero_t[off..off + 4].copy_from_slice(&0.0f32.to_le_bytes());
            assert!(NeuralChorusWeights::from_bytes(&zero_t).is_err());
            let mut neg_t = valid.clone();
            neg_t[off..off + 4].copy_from_slice(&(-0.5f32).to_le_bytes());
            assert!(NeuralChorusWeights::from_bytes(&neg_t).is_err());
        }

        // exit_prob >= enter_prob (equal and greater)
        let mut eq_prob = valid.clone();
        eq_prob[tail_off + 16..tail_off + 20].copy_from_slice(&0.60f32.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&eq_prob).is_err());
        let mut inv_prob = valid.clone();
        inv_prob[tail_off + 16..tail_off + 20].copy_from_slice(&0.70f32.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&inv_prob).is_err());

        // Negative hold duration
        let mut neg_hold = valid.clone();
        neg_hold[tail_off + 20..tail_off + 24].copy_from_slice(&(-0.01f32).to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&neg_hold).is_err());

        // Out-of-range onset/offset thresholds
        let mut bad_onset_t = valid.clone();
        bad_onset_t[tail_off + 28..tail_off + 32].copy_from_slice(&1.05f32.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&bad_onset_t).is_err());
        let mut bad_offset_t = valid.clone();
        bad_offset_t[tail_off + 32..tail_off + 36].copy_from_slice(&(-0.1f32).to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&bad_offset_t).is_err());

        // Non-finite reserved_pad
        let mut nan_pad = valid.clone();
        nan_pad[tail_off + 36..tail_off + 40].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&nan_pad).is_err());

        // Truncated (missing last 2 bytes of head_offset_b) and extra trailing byte
        assert!(NeuralChorusWeights::from_bytes(&valid[..valid.len() - 2]).is_err());
        let mut trailing = valid.clone();
        trailing.push(0);
        assert!(NeuralChorusWeights::from_bytes(&trailing).is_err());

        // NaN weight in offset head
        let mut nan_w = valid.clone();
        let len = nan_w.len();
        nan_w[len - 2..len].copy_from_slice(&0x7E00u16.to_le_bytes());
        assert!(NeuralChorusWeights::from_bytes(&nan_w).is_err());
    }

    #[test]
    fn hysteresis_snap_gate_single_owner_and_dual_sensitivity() {
        // Sensitivity enum helpers and serde roundtrip.
        assert_eq!(ChorusSensitivity::default(), ChorusSensitivity::Aggressive);
        assert_eq!(
            ChorusSensitivity::Aggressive.toggle(),
            ChorusSensitivity::Conservative
        );
        assert_eq!(
            ChorusSensitivity::Conservative.toggle(),
            ChorusSensitivity::Aggressive
        );
        assert_eq!(ChorusSensitivity::from_u8(0), ChorusSensitivity::Aggressive);
        assert_eq!(ChorusSensitivity::from_u8(1), ChorusSensitivity::Conservative);
        assert_eq!(ChorusSensitivity::from_u8(99), ChorusSensitivity::Aggressive);
        assert_eq!(ChorusSensitivity::Aggressive.label(), "激进");
        assert_eq!(ChorusSensitivity::Conservative.label(), "保守");
        assert_eq!(ChorusSensitivity::Aggressive.badge_label(), "响应 · 激进");
        assert_eq!(ChorusSensitivity::Conservative.badge_label(), "响应 · 保守");
        let serialized = serde_json::to_string(&ChorusSensitivity::Conservative).expect("json");
        let decoded: ChorusSensitivity = serde_json::from_str(&serialized).expect("json");
        assert_eq!(decoded, ChorusSensitivity::Conservative);

        let agg_cfg = HysteresisConfig::for_sensitivity(
            0.60,
            0.40,
            0.55,
            0.55,
            ChorusSensitivity::Aggressive,
        );
        let con_cfg = HysteresisConfig::for_sensitivity(
            0.60,
            0.40,
            0.55,
            0.55,
            ChorusSensitivity::Conservative,
        );

        // 1. Snap Gate instant entry (0 ms hold) via high confidence (p >= fast_enter_prob),
        //    and single-owner intensity reaches >= active_floor on the exact transition frame.
        let mut h = ChorusHysteresis::new(agg_cfg);
        let out = h.update(0.85, CHORUS_DT_SEC);
        assert!(out.active, "high confidence must snap enter on frame 0");
        assert!(out.probability >= 0.85);
        assert!(
            out.intensity >= agg_cfg.active_floor,
            "single-owner intensity must reach active_floor immediately, got {}",
            out.intensity
        );

        // 2. Snap Gate instant exit (0 ms hold) via cliff drop (p <= fast_exit_prob),
        //    with intensity dropping straight to 0.0 (no duplicate intensity EMA lag).
        let out_exit = h.update(0.10, CHORUS_DT_SEC);
        assert!(!out_exit.active, "cliff drop must snap exit on frame 0");
        assert!(out_exit.probability <= 0.10);
        assert_eq!(out_exit.intensity, 0.0);

        // 3. Snap Gate instant entry via onset head (and negative check when kiai < onset_min_kiai).
        h.reset();
        let _ = h.update(0.35, CHORUS_DT_SEC);
        // High onset_prob with kiai_prob below onset_min_kiai must NOT snap enter.
        let blocked = h.update_step(
            NeuralStepOutput {
                kiai_prob: agg_cfg.onset_min_kiai - 0.05,
                onset_prob: 0.90,
                offset_prob: 0.0,
            },
            CHORUS_DT_SEC,
        );
        assert!(!blocked.active);
        // High onset_prob with kiai_prob >= onset_min_kiai (still below enter_prob) snaps immediately.
        let snapped = h.update_step(
            NeuralStepOutput {
                kiai_prob: (agg_cfg.onset_min_kiai + agg_cfg.enter_prob) * 0.5,
                onset_prob: agg_cfg.onset_snap_thresh + 0.05,
                offset_prob: 0.0,
            },
            CHORUS_DT_SEC,
        );
        assert!(snapped.active, "onset head must snap enter when kiai >= onset_min_kiai");
        assert!(snapped.intensity >= agg_cfg.active_floor);

        // 4. Snap Gate instant exit via offset head (and negative check when kiai > offset_max_kiai).
        let _ = h.update(0.85, CHORUS_DT_SEC);
        let stay_active = h.update_step(
            NeuralStepOutput {
                kiai_prob: agg_cfg.offset_max_kiai + 0.10,
                onset_prob: 0.0,
                offset_prob: 0.95,
            },
            CHORUS_DT_SEC,
        );
        assert!(stay_active.active, "offset head must not exit while kiai > offset_max_kiai");
        let snapped_exit = h.update_step(
            NeuralStepOutput {
                kiai_prob: (agg_cfg.exit_prob + agg_cfg.offset_max_kiai) * 0.5,
                onset_prob: 0.0,
                offset_prob: agg_cfg.offset_snap_thresh + 0.05,
            },
            CHORUS_DT_SEC,
        );
        assert!(!snapped_exit.active, "offset head must snap exit when kiai <= offset_max_kiai");

        // 5. Snap Gate instant entry via positive jump (delta_p >= delta_enter_jump).
        h.reset();
        let _ = h.update(0.20, CHORUS_DT_SEC);
        let jumped = h.update(agg_cfg.delta_enter_min_kiai + 0.02, CHORUS_DT_SEC);
        assert!(jumped.active, "large positive jump must snap enter immediately");

        // 6. Pre-chorus glow exists in Aggressive Verse, strictly 0.0 in Conservative Verse.
        let mut h_agg = ChorusHysteresis::new(agg_cfg);
        let mut h_con = ChorusHysteresis::new(con_cfg);
        let mut pre_agg = ChorusOutput::default();
        let mut pre_con = ChorusOutput::default();
        for &p in &[0.20, 0.30, 0.40, 0.44] {
            pre_agg = h_agg.update(p, CHORUS_DT_SEC);
            pre_con = h_con.update(p, CHORUS_DT_SEC);
        }
        assert!(!pre_agg.active);
        assert!(
            pre_agg.intensity > 0.0 && pre_agg.intensity <= agg_cfg.pre_glow_max,
            "expected pre-chorus glow in (0, {}], got {}",
            agg_cfg.pre_glow_max,
            pre_agg.intensity
        );
        assert!(!pre_con.active);
        assert_eq!(pre_con.intensity, 0.0);

        // 7. Aggressive vs Conservative divergence on borderline signal (0.60 sustained for 0.15s)
        //    and gray-zone hold protection in Conservative.
        h_agg.reset();
        h_con.reset();
        // Gentle ramp avoids delta_enter_jump while staying below fast_enter_prob.
        for &p in &[0.30, 0.45, 0.58, 0.60, 0.60, 0.60] {
            pre_agg = h_agg.update(p, CHORUS_DT_SEC);
            pre_con = h_con.update(p, CHORUS_DT_SEC);
        }
        assert!(
            pre_agg.active,
            "Aggressive must enter on borderline 0.60 signal"
        );
        assert!(
            !pre_con.active,
            "Conservative must stay in Verse on borderline 0.60 signal"
        );

        // Conservative enters once gray-zone probability exceeds enter_prob for enter_hold_sec (0.20s),
        // and resists a brief dip below exit_prob (above fast_exit_prob) shorter than exit_hold_sec (0.45s).
        for &p in &[0.70, 0.72, 0.72, 0.72, 0.72, 0.72] {
            pre_con = h_con.update(p, CHORUS_DT_SEC);
        }
        assert!(pre_con.active, "Conservative should enter after sustained gray-zone hold");
        let brief_dip = h_con.update(0.32, CHORUS_DT_SEC);
        assert!(brief_dip.active, "brief gray-zone dip must not exit Conservative");
        for _ in 0..15 {
            pre_con = h_con.update(0.32, CHORUS_DT_SEC);
        }
        assert!(!pre_con.active, "sustained gray-zone drop must exit Conservative");
    }

    #[test]
    fn engine_chunk_invariance_and_zero_warmup_dual_output() {
        let blob = build_test_amk2_bytes(
            8,
            &[1, 2],
            1.0,
            1.0,
            1.0,
            0.60,
            0.40,
            0.05,
            0.15,
            0.55,
            0.55,
            0.0,
        );
        let weights = Arc::new(NeuralChorusWeights::from_bytes(&blob).expect("valid AMK2"));
        let pcm = synth_multi_section_stereo(44_100, 3, 0.5);

        let mut eng_bulk = ChorusEngine::new_neural(Arc::clone(&weights));
        let bulk_dual = eng_bulk
            .push_pcm_dual(&pcm, 44_100)
            .expect("frames emitted");

        assert_eq!(eng_bulk.current_dual(), bulk_dual);
        assert_eq!(eng_bulk.current(), bulk_dual.aggressive);
        assert_eq!(
            eng_bulk.output_for(ChorusSensitivity::Aggressive),
            bulk_dual.aggressive
        );
        assert_eq!(
            eng_bulk.output_for(ChorusSensitivity::Conservative),
            bulk_dual.conservative
        );
        assert!(bulk_dual.raw.kiai_prob > 0.0 && bulk_dual.raw.kiai_prob < 1.0);
        assert!(bulk_dual.raw.onset_prob > 0.0 && bulk_dual.raw.onset_prob < 1.0);
        assert!(bulk_dual.raw.offset_prob > 0.0 && bulk_dual.raw.offset_prob < 1.0);

        // Streaming chunk-size invariance across bulk vs 137-sample chunks for BOTH profiles & all 3 heads.
        let mut eng_chunked = ChorusEngine::new_neural(weights);
        let mut last_chunked = None;
        for chunk in pcm.chunks(137) {
            if let Some(o) = eng_chunked.push_pcm_dual(chunk, 44_100) {
                last_chunked = Some(o);
            }
        }
        let chunked_dual = last_chunked.expect("frames emitted");
        assert_eq!(bulk_dual.aggressive.active, chunked_dual.aggressive.active);
        assert_eq!(
            bulk_dual.aggressive.probability.to_bits(),
            chunked_dual.aggressive.probability.to_bits()
        );
        assert_eq!(
            bulk_dual.aggressive.intensity.to_bits(),
            chunked_dual.aggressive.intensity.to_bits()
        );
        assert_eq!(
            bulk_dual.conservative.active,
            chunked_dual.conservative.active
        );
        assert_eq!(
            bulk_dual.conservative.probability.to_bits(),
            chunked_dual.conservative.probability.to_bits()
        );
        assert_eq!(
            bulk_dual.conservative.intensity.to_bits(),
            chunked_dual.conservative.intensity.to_bits()
        );
        assert_eq!(
            bulk_dual.raw.kiai_prob.to_bits(),
            chunked_dual.raw.kiai_prob.to_bits()
        );
        assert_eq!(
            bulk_dual.raw.onset_prob.to_bits(),
            chunked_dual.raw.onset_prob.to_bits()
        );
        assert_eq!(
            bulk_dual.raw.offset_prob.to_bits(),
            chunked_dual.raw.offset_prob.to_bits()
        );
    }

    #[test]
    fn upsampling_rate_switch_nan_sanitization_and_silence_gate() {
        // 16 kHz upsampling + sample-rate switch + non-finite PCM sanitization.
        let mut pcm_16k = synth_multi_section_stereo(16_000, 1, 0.5);
        pcm_16k[10] = [f32::NAN, f32::INFINITY];
        pcm_16k[11] = [f32::NEG_INFINITY, 0.25];
        let pcm_48k = synth_multi_section_stereo(48_000, 1, 0.5);

        let mut ext = RawFeatureExtractor::new();
        let mut frames = Vec::new();
        ext.push_pcm(&pcm_16k, 16_000, |f| frames.push(f));
        ext.push_pcm(&pcm_48k, 48_000, |f| frames.push(f));

        assert!(
            frames.len() >= 36,
            "expected ~40 frames at 20 Hz for 2s, got {}",
            frames.len()
        );
        for f in &frames {
            assert!(f.rms_db.is_finite() && f.stereo_width.is_finite());
            assert!(f.flux.is_finite() && f.flatness.is_finite() && f.centroid.is_finite());
            assert!(f.log_mel.iter().all(|v| v.is_finite()));
            assert!(f.chroma.iter().all(|v| v.is_finite()));
        }

        // Audible gate: inserting silent frames between identical audible sequences must not
        // corrupt running baselines or advance audible_frames.
        let mut norm_clean = CausalNormalizer::new();
        let mut norm_gapped = CausalNormalizer::new();
        let silent = RawChorusFrame {
            rms_db: -85.0,
            ..RawChorusFrame::default()
        };

        for (i, f) in frames.iter().enumerate() {
            if i == 5 {
                for _ in 0..10 {
                    assert_eq!(norm_gapped.push_frame(&silent), [0.0; NORM_FEATURE_DIM]);
                }
            }
            let a = norm_clean.push_frame(f);
            let b = norm_gapped.push_frame(f);
            assert_eq!(a, b, "silence gate perturbed baselines at frame {i}");
        }
    }

    #[test]
    fn embedded_amk2_weights_load_and_volume_invariance() {
        let weights = embedded_chorus_weights();
        assert_eq!(weights.in_dim(), 48);
        assert_eq!(weights.hidden_dim(), 64);
        assert_eq!(weights.dilations(), [1, 2, 4, 8, 16, 32, 64]);
        assert!(weights.has_edge_heads());

        let sr = 48_000u32;
        let pcm_loud = synth_multi_section_stereo(sr, 20, 1.0);
        let pcm_quiet = synth_multi_section_stereo(sr, 20, 0.05);

        let mut eng_loud = ChorusEngine::new_embedded();
        let mut eng_quiet = ChorusEngine::new_embedded();

        let mut hop_count = 0usize;
        let mut max_prob_diff = 0.0f32;
        for (chunk_l, chunk_q) in pcm_loud.chunks(1_200).zip(pcm_quiet.chunks(1_200)) {
            let out_l = eng_loud.push_pcm_dual(chunk_l, sr);
            let out_q = eng_quiet.push_pcm_dual(chunk_q, sr);
            assert_eq!(out_l.is_some(), out_q.is_some());
            if let (Some(ol), Some(oq)) = (out_l, out_q) {
                assert!(ol.raw.onset_prob.is_finite() && (0.0..=1.0).contains(&ol.raw.onset_prob));
                assert!(ol.raw.offset_prob.is_finite() && (0.0..=1.0).contains(&ol.raw.offset_prob));
                assert!(ol.aggressive.probability.is_finite() && oq.aggressive.probability.is_finite());
                assert!(ol.conservative.probability.is_finite() && oq.conservative.probability.is_finite());
                assert!(ol.aggressive.intensity.is_finite() && oq.aggressive.intensity.is_finite());
                assert!(
                    ol.conservative.intensity.is_finite() && oq.conservative.intensity.is_finite()
                );
                let diff_agg = (ol.aggressive.probability - oq.aggressive.probability).abs();
                let diff_con = (ol.conservative.probability - oq.conservative.probability).abs();
                let diff_on = (ol.raw.onset_prob - oq.raw.onset_prob).abs();
                let diff_off = (ol.raw.offset_prob - oq.raw.offset_prob).abs();
                let diff = diff_agg.max(diff_con).max(diff_on).max(diff_off);
                if diff > max_prob_diff {
                    max_prob_diff = diff;
                }
                assert!(
                    diff < 1e-3,
                    "hop {hop_count}: agg=({}, {}) con=({}, {}) on=({}, {}) off=({}, {}) diff={diff}",
                    ol.aggressive.probability,
                    oq.aggressive.probability,
                    ol.conservative.probability,
                    oq.conservative.probability,
                    ol.raw.onset_prob,
                    oq.raw.onset_prob,
                    ol.raw.offset_prob,
                    oq.raw.offset_prob,
                );
                hop_count += 1;
            }
        }
        assert!(hop_count >= 390, "expected >= 390 hops at 20 Hz, got {hop_count}");
        assert!(max_prob_diff < 1e-3, "max_prob_diff={max_prob_diff}");
    }
}
