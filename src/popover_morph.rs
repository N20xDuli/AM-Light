//! Analytic damped spring and popover expansion/collapse morph controller ported from
//! `al1h3n/liquid-rust` (`motion.rs` & `scene.rs` `expand_from` / `collapse_into`).
//!
//! Closed-form solutions guarantee identical trajectories at 60 Hz, 120 Hz, or dropped frames,
//! and mid-flight reversals preserve velocity seamlessly.

use std::f32::consts::TAU;

use crate::theme::RectF;

const REST_EPSILON: f32 = 1e-3;
const REST_STEPS: f32 = 16.0;

/// Spring timing in Apple's `duration` / `bounce` terms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LrSpring {
    /// Perceptual settle duration in seconds.
    pub duration: f32,
    /// Bounce in `-1.0..1.0` (`0.0` = critically damped, `>0` = gentle overshoot).
    pub bounce: f32,
}

impl LrSpring {
    /// Smooth popover expansion (~480 ms settle, subtle bounce — matches `liquid-rust` demo menus).
    pub const POPOVER_EXPAND: Self = Self::new(0.48, 0.22);
    /// Smooth popover collapse back into its anchor button (critically damped, zero overshoot).
    pub const POPOVER_COLLAPSE: Self = Self::new(0.38, 0.0);
    /// Soft glass surface fade-in while expanding.
    pub const MATERIALIZE_IN: Self = Self::new(0.28, 0.0);
    /// Soft glass surface fade-out while collapsing.
    pub const MATERIALIZE_OUT: Self = Self::new(0.26, 0.0);

    pub const fn new(duration: f32, bounce: f32) -> Self {
        Self { duration, bounce }
    }

    pub fn without_bounce(self) -> Self {
        Self::new(self.duration * 0.8, self.bounce.min(0.0))
    }

    pub fn angular_frequency(self) -> f32 {
        TAU / self.duration.max(1e-3)
    }

    fn damping_ratio(self) -> f32 {
        let bounce = self.bounce.clamp(-0.95, 0.95);
        if bounce >= 0.0 {
            1.0 - bounce
        } else {
            1.0 / (1.0 + bounce)
        }
    }

    /// Advances displacement `x0` and velocity `v0` by `t` seconds.
    pub fn solve(self, x0: f32, v0: f32, t: f32) -> (f32, f32) {
        let w0 = self.angular_frequency();
        let zeta = self.damping_ratio();
        if zeta < 1.0 {
            let a = zeta * w0;
            let wd = w0 * (1.0 - zeta * zeta).sqrt();
            let (s, c) = (wd * t).sin_cos();
            let e = (-a * t).exp();
            let b = (v0 + a * x0) / wd;
            (e * (x0 * c + b * s), e * (v0 * c - (x0 * wd + a * b) * s))
        } else if zeta == 1.0 {
            let e = (-w0 * t).exp();
            let b = v0 + w0 * x0;
            (e * (x0 + b * t), e * (v0 - w0 * b * t))
        } else {
            let q = (zeta * zeta - 1.0).sqrt();
            let (r1, r2) = (-w0 * (zeta - q), -w0 * (zeta + q));
            let c2 = (v0 - r1 * x0) / (r2 - r1);
            let c1 = x0 - c2;
            let (e1, e2) = ((r1 * t).exp(), (r2 * t).exp());
            (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
        }
    }
}

/// Scalar value driven by an [`LrSpring`] toward `target`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LrAnimated {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub spring: LrSpring,
}

impl LrAnimated {
    pub const fn new(value: f32, spring: LrSpring) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            spring,
        }
    }

    pub fn animate_to(&mut self, target: f32, spring: LrSpring) {
        self.target = target;
        self.spring = spring;
    }

    pub fn launch_to(&mut self, target: f32, spring: LrSpring, launch: f32) {
        let speed = (target - self.value) * spring.angular_frequency() * launch.max(0.0);
        let faster = self.velocity * speed > 0.0 && self.velocity.abs() > speed.abs();
        if !faster {
            self.velocity = speed;
        }
        self.animate_to(target, spring);
    }

    pub fn snap(&mut self, value: f32) {
        *self = Self::new(value, self.spring);
    }

    pub fn step(&mut self, dt: f32) -> bool {
        if self.is_at_rest() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        let (x, v) = self.spring.solve(self.value - self.target, self.velocity, dt);
        if !(x.is_finite() && v.is_finite()) {
            if !self.target.is_finite() {
                self.target = if self.value.is_finite() {
                    self.value
                } else {
                    0.0
                };
            }
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        let value = self.target + x;
        if dt > 0.0 && value == self.value && x.abs() <= self.stall_distance(dt) {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        self.value = value;
        self.velocity = v;
        true
    }

    pub fn is_at_rest(&self) -> bool {
        let offset = self.value - self.target;
        if offset.abs() < REST_EPSILON && self.velocity.abs() < REST_EPSILON {
            return true;
        }
        let limit = REST_STEPS * self.float_step();
        offset.abs() <= limit
            && offset.hypot(self.velocity / self.spring.angular_frequency()) <= limit
    }

    #[inline]
    fn float_step(&self) -> f32 {
        self.target.abs().max(1.0) * f32::EPSILON
    }

    #[inline]
    fn stall_distance(&self, dt: f32) -> f32 {
        let creep_per_offset =
            self.spring.angular_frequency() / (2.0 * self.spring.damping_ratio());
        self.float_step() / (creep_per_offset * dt.max(1e-3))
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Instantaneous animated pose for a Liquid Rust popover morph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LrPopoverPose {
    pub rect: RectF,
    pub radius: f32,
    pub alpha: f32,
    pub content_alpha: f32,
    pub shadow_scale: f32,
    pub blur_boost: f32,
    pub is_settled: bool,
}

/// Per-edge `liquid-rust` popover expand/collapse state machine matching `Scene::expand_from`
/// and `Scene::collapse_into` with smooth velocity-preserving springs.
#[derive(Clone, Copy, Debug)]
pub struct LrPopoverMorph {
    pub x: LrAnimated,
    pub y: LrAnimated,
    pub w: LrAnimated,
    pub h: LrAnimated,
    pub radius: LrAnimated,
    pub presence: LrAnimated,
    pub from_rect: RectF,
    pub from_radius: f32,
    pub target_rect: RectF,
    pub target_radius: f32,
    pub is_open: bool,
    pub active: bool,
}

impl Default for LrPopoverMorph {
    fn default() -> Self {
        Self::new()
    }
}

impl LrPopoverMorph {
    pub const fn new() -> Self {
        Self {
            x: LrAnimated::new(0.0, LrSpring::POPOVER_EXPAND),
            y: LrAnimated::new(0.0, LrSpring::POPOVER_EXPAND),
            w: LrAnimated::new(0.0, LrSpring::POPOVER_EXPAND),
            h: LrAnimated::new(0.0, LrSpring::POPOVER_EXPAND),
            radius: LrAnimated::new(0.0, LrSpring::POPOVER_EXPAND),
            presence: LrAnimated::new(0.0, LrSpring::MATERIALIZE_IN),
            from_rect: RectF::new(0.0, 0.0, 0.0, 0.0),
            from_radius: 10.0,
            target_rect: RectF::new(0.0, 0.0, 0.0, 0.0),
            target_radius: 22.0,
            is_open: false,
            active: false,
        }
    }

    pub fn expand_from(
        &mut self,
        source: RectF,
        source_radius: f32,
        target: RectF,
        target_radius: f32,
        reduce_motion: bool,
    ) {
        self.from_rect = source;
        self.from_radius = source_radius.max(0.0);
        self.target_rect = target;
        self.target_radius = target_radius.max(0.0);
        self.is_open = true;

        if reduce_motion {
            self.x.snap(target.x);
            self.y.snap(target.y);
            self.w.snap(target.w);
            self.h.snap(target.h);
            self.radius.snap(self.target_radius);
            self.presence.snap(1.0);
            self.active = true;
            return;
        }

        if !self.active {
            self.x.snap(source.x);
            self.y.snap(source.y);
            self.w.snap(source.w);
            self.h.snap(source.h);
            self.radius.snap(self.from_radius);
            self.presence.snap(0.0);
            self.active = true;
        }
        let s = LrSpring::POPOVER_EXPAND;
        self.x.animate_to(target.x, s);
        self.y.animate_to(target.y, s);
        self.w.animate_to(target.w, s);
        self.h.animate_to(target.h, s);
        self.radius.animate_to(self.target_radius, s);
        self.presence.animate_to(1.0, LrSpring::MATERIALIZE_IN);
    }

    pub fn collapse_into(
        &mut self,
        source: RectF,
        source_radius: f32,
        reduce_motion: bool,
    ) {
        self.from_rect = source;
        self.from_radius = source_radius.max(0.0);
        self.is_open = false;

        if reduce_motion || !self.active {
            self.x.snap(source.x);
            self.y.snap(source.y);
            self.w.snap(source.w);
            self.h.snap(source.h);
            self.radius.snap(self.from_radius);
            self.presence.snap(0.0);
            self.active = false;
            return;
        }

        let s = LrSpring::POPOVER_COLLAPSE;
        self.x.animate_to(source.x, s);
        self.y.animate_to(source.y, s);
        self.w.animate_to(source.w, s);
        self.h.animate_to(source.h, s);
        self.radius.animate_to(self.from_radius, s);
        self.presence.animate_to(0.0, LrSpring::MATERIALIZE_OUT);
    }

    /// Adjusts open target geometry seamlessly on window resize without restarting expansion.
    pub fn retarget_layout(&mut self, target: RectF, target_radius: f32) {
        self.target_rect = target;
        self.target_radius = target_radius.max(0.0);
        if !self.is_open || !self.active {
            return;
        }
        if self.all_at_rest() {
            self.x.snap(target.x);
            self.y.snap(target.y);
            self.w.snap(target.w);
            self.h.snap(target.h);
            self.radius.snap(self.target_radius);
        } else {
            let s = LrSpring::POPOVER_EXPAND;
            self.x.animate_to(target.x, s);
            self.y.animate_to(target.y, s);
            self.w.animate_to(target.w, s);
            self.h.animate_to(target.h, s);
            self.radius.animate_to(self.target_radius, s);
        }
    }

    pub fn all_at_rest(&self) -> bool {
        self.x.is_at_rest()
            && self.y.is_at_rest()
            && self.w.is_at_rest()
            && self.h.is_at_rest()
            && self.radius.is_at_rest()
            && self.presence.is_at_rest()
    }

    pub fn step(&mut self, dt: f32) -> bool {
        if !self.active {
            return false;
        }
        let step_dt = if dt.is_finite() && dt > 0.0 {
            dt.min(0.05)
        } else {
            0.0
        };
        let mut moving = false;
        moving |= self.x.step(step_dt);
        moving |= self.y.step(step_dt);
        moving |= self.w.step(step_dt);
        moving |= self.h.step(step_dt);
        moving |= self.radius.step(step_dt);
        moving |= self.presence.step(step_dt);

        if !self.is_open {
            let faded = self.presence.target <= 0.0 && self.presence.value < 0.01;
            let near = |a: &LrAnimated, tol: f32| {
                (a.value - a.target).abs() < tol && a.velocity.abs() < tol * 10.0
            };
            let merged = near(&self.x, 0.5)
                && near(&self.y, 0.5)
                && near(&self.w, 0.5)
                && near(&self.h, 0.5)
                && near(&self.presence, 0.02);
            if faded || merged {
                self.active = false;
                return false;
            }
        }
        moving
    }

    #[inline]
    pub fn is_visible(&self) -> bool {
        self.active && self.presence.value > 0.008
    }

    #[inline]
    pub fn is_animating(&self, reduce_motion: bool) -> bool {
        !reduce_motion && self.active && !(self.is_open && self.all_at_rest())
    }

    pub fn pose(&self) -> Option<LrPopoverPose> {
        if !self.is_visible() {
            return None;
        }
        let w = self.w.value.max(8.0);
        let h = self.h.value.max(8.0);
        let rect = RectF::new(self.x.value, self.y.value, w, h);
        let radius = self.radius.value.clamp(0.0, w.min(h) * 0.5);
        let p = self.presence.value.clamp(0.0, 1.0);
        let alpha = smoothstep(0.0, 0.22, p);
        let content_alpha = smoothstep(0.16, 0.72, p);
        let settled = self.is_open && self.all_at_rest();
        Some(LrPopoverPose {
            rect,
            radius,
            alpha: if settled { 1.0 } else { alpha },
            content_alpha: if settled { 1.0 } else { content_alpha },
            shadow_scale: if settled {
                1.0
            } else {
                (0.25 + 0.75 * p) * alpha
            },
            blur_boost: if settled { 0.0 } else { (1.0 - p) * 1.15 },
            is_settled: settled,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle_scalar(spring: LrSpring, steps: usize, dt: f32) -> LrAnimated {
        let mut a = LrAnimated::new(0.0, spring);
        a.animate_to(1.0, spring);
        for _ in 0..steps {
            a.step(dt);
        }
        a
    }

    #[test]
    fn spring_is_frame_rate_independent() {
        let at_60 = settle_scalar(LrSpring::POPOVER_EXPAND, 12, 1.0 / 60.0).value;
        let at_120 = settle_scalar(LrSpring::POPOVER_EXPAND, 24, 1.0 / 120.0).value;
        assert!((at_60 - at_120).abs() < 1e-4, "{at_60} vs {at_120}");
    }

    #[test]
    fn popover_expand_is_smooth_unhurried_and_gentle_bounce() {
        let src = RectF::new(8.0, 748.0, 248.0, 44.0);
        let dst = RectF::new(8.0, 420.0, 248.0, 320.0);
        let mut m = LrPopoverMorph::new();
        m.expand_from(src, 10.0, dst, 22.0, false);

        for _ in 0..8 {
            m.step(0.01);
        }
        let prog_80ms = (m.h.value - src.h) / (dst.h - src.h);
        assert!(
            prog_80ms > 0.15 && prog_80ms < 0.55,
            "at 80ms expansion must feel unhurried & responsive, got {prog_80ms:.3}"
        );

        let mut peak_prog = prog_80ms;
        for _ in 0..17 {
            m.step(0.01);
            peak_prog = peak_prog.max((m.h.value - src.h) / (dst.h - src.h));
        }
        let prog_250ms = (m.h.value - src.h) / (dst.h - src.h);
        assert!(
            prog_250ms > 0.80,
            "at 250ms expansion must approach target, got {prog_250ms:.3}"
        );

        for _ in 0..95 {
            m.step(0.01);
            peak_prog = peak_prog.max((m.h.value - src.h) / (dst.h - src.h));
        }
        assert!(
            (1.004..=1.06).contains(&peak_prog),
            "POPOVER_EXPAND must produce a gentle organic overshoot, got {peak_prog:.4}"
        );
        assert!(
            (m.h.value - dst.h).abs() < 0.1 && (m.y.value - dst.y).abs() < 0.1,
            "popover must be visually settled by 1.2s (dh={}, dy={})",
            (m.h.value - dst.h).abs(),
            (m.y.value - dst.y).abs()
        );
        for _ in 0..40 {
            m.step(0.01);
        }
        assert!(
            m.all_at_rest() && m.pose().is_some_and(|p| p.is_settled),
            "popover must reach exact rest by 1.6s"
        );
    }

    #[test]
    fn popover_collapse_has_zero_overshoot_and_hides_cleanly() {
        let src = RectF::new(8.0, 748.0, 248.0, 44.0);
        let dst = RectF::new(8.0, 420.0, 248.0, 320.0);
        let mut m = LrPopoverMorph::new();
        m.expand_from(src, 10.0, dst, 22.0, true);
        assert!(m.pose().is_some_and(|p| p.is_settled));

        m.collapse_into(src, 10.0, false);
        let mut min_h = dst.h;
        for _ in 0..120 {
            m.step(1.0 / 60.0);
            min_h = min_h.min(m.h.value);
        }
        assert!(min_h >= src.h - 0.1, "collapse must never undershoot anchor: {min_h}");
        assert!(!m.is_visible(), "collapse must finish hidden");
    }

    #[test]
    fn mid_flight_reversal_and_reduce_motion() {
        let src = RectF::new(8.0, 748.0, 248.0, 44.0);
        let dst = RectF::new(8.0, 420.0, 248.0, 320.0);
        let mut m = LrPopoverMorph::new();
        m.expand_from(src, 10.0, dst, 22.0, false);
        for _ in 0..8 {
            m.step(1.0 / 60.0);
        }
        let h_mid = m.h.value;
        assert!(h_mid > src.h + 20.0 && h_mid < dst.h - 20.0);
        m.collapse_into(src, 10.0, false);
        // Preserves current height on reversal (zero teleport)
        assert!((m.h.value - h_mid).abs() < 1e-3);
        for _ in 0..120 {
            m.step(1.0 / 60.0);
        }
        assert!(!m.is_visible());

        m.expand_from(src, 10.0, dst, 22.0, true);
        assert!(m.pose().is_some_and(|p| p.is_settled && p.rect == dst));
        m.collapse_into(src, 10.0, true);
        assert!(!m.is_visible());
    }
}
