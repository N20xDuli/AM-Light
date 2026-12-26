//! Click-free starts, stops and volume changes for the shared-mode output.

use std::thread;
use std::time::Duration;
use windows::Win32::Media::Audio::IAudioClient;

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

/// How long the audio engine takes to fade out a stream after `Stop`.
const ENGINE_FADE_OUT: Duration = Duration::from_millis(20);

/// Stops a running stream that is about to be reset or released in the middle of a song.
///
/// Windows itself fades a stream out on `Stop` and back in on `Start`, so a pause needs nothing
/// else. Resetting or releasing the stream at once would cut that fade off with a click.
pub(super) unsafe fn stop_and_fade(client: &IAudioClient) -> windows::core::Result<()> {
    client.Stop()?;
    thread::sleep(ENGINE_FADE_OUT);
    Ok(())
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
}
