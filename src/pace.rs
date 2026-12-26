//! How fast everything in the interface moves, in one place.
//!
//! Every spring is described as Apple describes its own, by the seconds it seems to take and its
//! bounce (WWDC23, session 10158). What answers a click comes to rest without a swing. A little
//! bounce is left to what grows out of a button and to what is let go again.
use crate::popover_morph::LrSpring;
use std::collections::HashMap;
use std::hash::Hash;

/// A menu grows out of its button, and goes back.
pub const MENU_IN: LrSpring = LrSpring::new(0.28, 0.18);
pub const MENU_OUT: LrSpring = LrSpring::new(0.20, 0.0);
/// The volume capsule grows unhurriedly out of the speaker button, and goes back.
pub const VOLUME_IN: LrSpring = LrSpring::new(0.46, 0.14);
pub const VOLUME_OUT: LrSpring = LrSpring::new(0.32, 0.0);
/// Dialogs and notices.
pub const DIALOG_IN: LrSpring = LrSpring::new(0.34, 0.12);
pub const DIALOG_OUT: LrSpring = LrSpring::new(0.22, 0.0);
/// The lyrics page rises over the window, and goes back into the player bar. Apple gives no
/// numbers. Two projects that rebuild its player, LNPopupController and Apple-Music-UI-Demo, both
/// take 0.5 s without a bounce until all is at rest, which is a spring of 0.34 s. Back is quicker.
pub const SHEET_IN: LrSpring = LrSpring::new(0.34, 0.0);
pub const SHEET_OUT: LrSpring = LrSpring::new(0.30, 0.0);
/// Parts of a page: the sidebar and its sections, sub-pages, rows that make room.
pub const PANEL: LrSpring = LrSpring::new(0.34, 0.0);
/// A row of cards moves on by a page.
pub const CARDS: LrSpring = LrSpring::new(0.42, 0.0);
/// Switches, sliders, and the mark that shows which segment is chosen.
pub const CONTROL: LrSpring = LrSpring::new(0.24, 0.0);
/// The glass over the chosen tab of a narrow window.
pub const LENS: LrSpring = LrSpring::new(0.34, 0.15);
/// What is held and drawn along stays under the finger.
pub const FOLLOW: LrSpring = LrSpring::new(0.10, 0.0);
/// A button gives way under the pointer, and springs back.
pub const PRESS: LrSpring = LrSpring::new(0.18, 0.0);
pub const RELEASE: LrSpring = LrSpring::new(0.30, 0.25);

/// Moves `value` towards `target` and keeps its speed when the target changes. It rests once it is
/// within `near` and too slow to leave again, or was put on its target. Returns whether it still
/// moves.
pub fn glide(
    value: &mut f32,
    velocity: &mut f32,
    target: f32,
    dt: f32,
    pace: LrSpring,
    near: f32,
) -> bool {
    let (left, speed) = pace.solve(*value - target, *velocity, dt.max(0.0));
    let moving = *value != target
        && (left.abs() > near || speed.abs() > near * pace.angular_frequency());
    (*value, *velocity) = if moving { (target + left, speed) } else { (target, 0.0) };
    moving
}

/// The way of a spring without a bounce for moves that are given a fixed time, `t` from 0 to 1.
pub fn settle(t: f32) -> f32 {
    const K: f32 = 8.0;
    let way = |x: f32| 1.0 - (1.0 + K * x) * (-K * x).exp();
    way(t.clamp(0.0, 1.0)) / way(1.0)
}

/// Speeds of values that are kept elsewhere under the same keys.
#[derive(Clone, Debug, Default)]
pub struct Speeds<K: Eq + Hash = u64>(HashMap<K, f32>);

impl<K: Eq + Hash + Clone> Speeds<K> {
    /// [`glide`] for the value under `key`.
    pub fn glide(
        &mut self,
        key: &K,
        value: &mut f32,
        target: f32,
        dt: f32,
        pace: LrSpring,
        near: f32,
    ) -> bool {
        let mut speed = self.0.get(key).copied().unwrap_or(0.0);
        let moving = glide(value, &mut speed, target, dt, pace, near);
        if moving {
            self.0.insert(key.clone(), speed);
        } else {
            self.0.remove(key);
        }
        moving
    }

    /// The value under `key` was put somewhere else.
    pub fn stop(&mut self, key: &K) {
        self.0.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [LrSpring; 15] = [
        MENU_IN, MENU_OUT, VOLUME_IN, VOLUME_OUT, DIALOG_IN, DIALOG_OUT, SHEET_IN, SHEET_OUT,
        PANEL, CARDS, CONTROL, LENS, FOLLOW, PRESS, RELEASE,
    ];

    /// Every value after each frame, until it rests.
    fn path(pace: LrSpring, hz: f32) -> Vec<f32> {
        let (mut value, mut speed, mut path) = (0.0, 0.0, Vec::new());
        while glide(&mut value, &mut speed, 1.0, 1.0 / hz, pace, 0.0015) {
            path.push(value);
            assert!(path.len() < 1000);
        }
        assert_eq!((value, speed), (1.0, 0.0));
        path
    }

    #[test]
    fn everything_starts_gently_and_comes_to_rest_softly() {
        for pace in ALL {
            assert!(pace.bounce <= 0.3 && pace.duration < 0.5, "{pace:?}");
            for hz in [60.0, 144.0, 240.0] {
                let path = path(pace, hz);
                let step = |i: usize| path[i] - if i == 0 { 0.0 } else { path[i - 1] };
                let fastest = (0..path.len()).map(step).fold(0.0, f32::max);
                assert!(hz < 100.0 || step(0) < 0.6 * fastest, "{pace:?} at {hz} Hz starts with a jerk");
                // The last step is too small to be seen.
                assert!((1.0 - path[path.len() - 1]).abs() < 0.004, "{pace:?} at {hz} Hz");
                let top = path.iter().copied().fold(0.0, f32::max);
                assert!(top < 1.03 && (pace.bounce > 0.0 || top <= 1.0), "{pace:?}: {top}");
            }
            let at = |hz: f32| path(pace, hz)[(hz * 0.1) as usize - 1];
            assert!((at(60.0) - at(240.0)).abs() < 1e-3, "{pace:?} depends on the refresh rate");
        }
    }

    #[test]
    fn moves_of_a_fixed_time_start_and_end_as_softly() {
        assert_eq!((settle(-1.0), settle(0.0), settle(1.0), settle(2.0)), (0.0, 0.0, 1.0, 1.0));
        let steps: Vec<f32> =
            (0..100).map(|i| settle((i + 1) as f32 / 100.0) - settle(i as f32 / 100.0)).collect();
        let fastest = steps.iter().copied().fold(0.0, f32::max);
        assert!(steps[0] < 0.2 * fastest && steps[99] < 0.02 * fastest);
        assert!(steps.iter().all(|s| *s >= 0.0), "never back");
    }

    #[test]
    fn a_new_target_keeps_the_speed() {
        let mut speeds = Speeds::<u64>::default();
        let mut value = 0.0;
        for _ in 0..5 {
            speeds.glide(&7, &mut value, 1.0, 1.0 / 60.0, CONTROL, 0.001);
        }
        let before = value;
        speeds.glide(&7, &mut value, 0.0, 1.0 / 240.0, CONTROL, 0.001);
        assert!(value > before, "it does not stop dead");
        while speeds.glide(&7, &mut value, 0.0, 1.0 / 60.0, CONTROL, 0.001) {}
        assert_eq!(value, 0.0);
        assert!(speeds.0.is_empty(), "nothing is kept for a value at rest");
        speeds.glide(&7, &mut value, 1.0, 1.0 / 60.0, CONTROL, 0.001);
        value = 1.0;
        assert!(!speeds.glide(&7, &mut value, 1.0, 1.0 / 60.0, CONTROL, 0.001));
        assert!(value == 1.0 && speeds.0.is_empty(), "put on its target, it stays there");
    }
}
