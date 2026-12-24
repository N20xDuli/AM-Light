//! Click-free starts, stops and volume changes for the shared-mode output.

use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::{IAudioClient, IAudioStreamVolume};

/// Volume slider position to linear gain (perceptual curve, like the Apple Music slider).
pub(super) fn volume_gain(vol: f32) -> f32 {
    vol.clamp(0.0, 1.0).powf(1.35)
}

/// Per-sample linear ramp towards the wanted gain, so a volume change or a cold start in the
/// middle of a song never makes the waveform jump.
pub(super) struct GainRamp {
    cur: f32,
    target: f32,
    step: f32,
}

impl GainRamp {
    const RAMP_SEC: f32 = 0.012;

    pub(super) fn new(gain: f32) -> Self {
        Self {
            cur: gain,
            target: gain,
            step: 0.0,
        }
    }

    pub(super) fn set_target(&mut self, gain: f32, sample_rate: u32) {
        if gain != self.target {
            self.target = gain;
            self.step = (gain - self.cur) / (sample_rate.max(1) as f32 * Self::RAMP_SEC).max(1.0);
        }
    }

    /// The next buffer follows silence: rise from zero, or start at full level when `from_top`
    /// (the first note of a song keeps its attack).
    pub(super) fn restart(&mut self, gain: f32, from_top: bool, sample_rate: u32) {
        *self = Self::new(if from_top { gain } else { 0.0 });
        self.set_target(gain, sample_rate);
    }

    #[inline]
    pub(super) fn next(&mut self) -> f32 {
        if self.cur != self.target {
            self.cur += self.step;
            if (self.target - self.cur) * self.step <= 0.0 {
                self.cur = self.target;
            }
        }
        self.cur
    }
}

/// Writes `next_frame` for every frame of `out`: stereo on the front pair, mono folded down,
/// other channels silent.
pub(super) fn render_frames(
    out: &mut [f32],
    out_ch: usize,
    gain: &mut GainRamp,
    mut next_frame: impl FnMut() -> [f32; 2],
) {
    for frame in out.chunks_exact_mut(out_ch.max(1)) {
        let [l, r] = next_frame();
        let g = gain.next();
        match frame {
            [mono] => *mono = (l + r) * 0.5 * g,
            [front_l, front_r, rest @ ..] => {
                *front_l = l * g;
                *front_r = r * g;
                rest.fill(0.0);
            }
            [] => {}
        }
    }
}

/// Fades what is already queued on the device, which the app can no longer rewrite.
pub(super) struct StreamFade {
    volume: Option<IAudioStreamVolume>,
    levels: Vec<f32>,
    fading_in_since: Option<Instant>,
}

impl StreamFade {
    /// The shared engine picks up a new level once per period.
    const ENGINE_PERIOD: Duration = Duration::from_millis(10);
    const FADE_IN: Duration = Duration::from_millis(50);

    pub(super) unsafe fn of_client(client: &IAudioClient) -> Self {
        let volume = client.GetService::<IAudioStreamVolume>().ok();
        let channels = volume
            .as_ref()
            .and_then(|v| v.GetChannelCount().ok())
            .unwrap_or(0);
        Self {
            volume: volume.filter(|_| channels > 0),
            levels: vec![1.0; channels as usize],
            fading_in_since: None,
        }
    }

    unsafe fn set_level(&mut self, level: f32) -> bool {
        self.levels.fill(level);
        self.volume
            .as_ref()
            .is_some_and(|v| v.SetAllVolumes(&self.levels).is_ok())
    }

    /// Call right before stopping a running stream mid-song; returns once the device is silent.
    pub(super) unsafe fn fade_out(&mut self) {
        self.fading_in_since = None;
        for level in [0.8, 0.6, 0.4, 0.2, 0.0] {
            if !self.set_level(level) {
                return;
            }
            thread::sleep(Self::ENGINE_PERIOD);
        }
    }

    /// Call right before starting the stream. `queued_audio`: it resumes inside a buffer written
    /// before the stop, so the rise has to happen here rather than in the samples.
    pub(super) unsafe fn before_start(&mut self, queued_audio: bool) {
        let start_silent = queued_audio && self.set_level(0.0);
        self.fading_in_since = start_silent.then(Instant::now);
        if !start_silent && self.levels.first().is_some_and(|&l| l != 1.0) {
            self.set_level(1.0);
        }
    }

    /// Advances a running fade-in; costs nothing otherwise.
    pub(super) unsafe fn tick(&mut self) {
        let Some(since) = self.fading_in_since else {
            return;
        };
        let level = fade_in_level(since.elapsed(), Self::FADE_IN);
        if level >= 1.0 || !self.set_level(level) {
            self.fading_in_since = None;
            self.set_level(1.0);
        }
    }
}

fn fade_in_level(elapsed: Duration, length: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / length.as_secs_f32()).min(1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(ramp: &mut GainRamp, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; frames * 2];
        render_frames(&mut out, 2, ramp, || [1.0, 1.0]);
        out.chunks(2).map(|f| f[0]).collect()
    }

    fn largest_jump(from: f32, samples: &[f32]) -> f32 {
        samples
            .iter()
            .fold((from, 0.0f32), |(prev, max), &s| (s, max.max((s - prev).abs())))
            .1
    }

    #[test]
    fn volume_changes_glide_and_land_exactly() {
        let mut ramp = GainRamp::new(1.0);
        ramp.set_target(0.2, 48_000);
        let down = run(&mut ramp, 700);
        assert!(largest_jump(1.0, &down) < 0.002);
        assert_eq!(*down.last().unwrap(), 0.2);
        // Turned round half way: it goes on from where it is.
        ramp.set_target(1.0, 48_000);
        let up = run(&mut ramp, 200);
        ramp.set_target(0.0, 48_000);
        let back = run(&mut ramp, 700);
        assert!(largest_jump(0.2, &up) < 0.002);
        assert!(largest_jump(*up.last().unwrap(), &back) < 0.002);
        assert_eq!(*back.last().unwrap(), 0.0);
    }

    #[test]
    fn a_song_starts_at_full_level_and_a_seek_rises_from_silence() {
        let mut ramp = GainRamp::new(0.3);
        ramp.restart(0.8, true, 44_100);
        assert_eq!(run(&mut ramp, 1), [0.8]);
        ramp.restart(0.8, false, 44_100);
        let rise = run(&mut ramp, 600);
        assert!(largest_jump(0.0, &rise) < 0.002);
        assert_eq!(*rise.last().unwrap(), 0.8);
    }

    #[test]
    fn frames_land_on_the_front_pair_of_any_layout() {
        for (ch, want) in [
            (1usize, vec![0.5f32]),
            (2, vec![1.0, 0.0]),
            (6, vec![1.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ] {
            let mut out = vec![9.0f32; ch];
            render_frames(&mut out, ch, &mut GainRamp::new(1.0), || [1.0, 0.0]);
            assert_eq!(out, want);
        }
    }

    #[test]
    fn fade_in_level_rises_from_zero_to_one() {
        let len = Duration::from_millis(30);
        assert_eq!(fade_in_level(Duration::ZERO, len), 0.0);
        assert!((fade_in_level(Duration::from_millis(15), len) - 0.5).abs() < 1e-6);
        assert_eq!(fade_in_level(Duration::from_millis(80), len), 1.0);
    }
}
