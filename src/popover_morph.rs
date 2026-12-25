//! Analytic damped spring ported from `al1h3n/liquid-rust` (`motion.rs`).
//!
//! Closed-form solutions guarantee identical trajectories at 60 Hz, 120 Hz, or dropped frames,
//! and mid-flight reversals preserve velocity seamlessly.

use std::f32::consts::TAU;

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
    pub const fn new(duration: f32, bounce: f32) -> Self {
        Self { duration, bounce }
    }

    pub fn without_bounce(self) -> Self {
        Self::new(self.duration * 0.8, self.bounce.min(0.0))
    }

    pub fn angular_frequency(self) -> f32 {
        TAU / self.duration.max(1e-3)
    }

    /// Stiffness and damping for a mass of 1, for a spring without negative bounce.
    pub const fn constants(self) -> (f32, f32) {
        let omega = TAU / self.duration;
        (omega * omega, 2.0 * (1.0 - self.bounce) * omega)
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
        let at_60 = settle_scalar(LrSpring::new(0.48, 0.22), 12, 1.0 / 60.0).value;
        let at_120 = settle_scalar(LrSpring::new(0.48, 0.22), 24, 1.0 / 120.0).value;
        assert!((at_60 - at_120).abs() < 1e-4, "{at_60} vs {at_120}");
    }
}
