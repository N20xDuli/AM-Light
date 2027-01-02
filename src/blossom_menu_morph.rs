//! Exact Rust port of the 16-channel `LyricsBlossom.exe` Liquid Glass menu morph
//! animation system (`AnalyticSpring`, top-left overlapping placement, milestone
//! sub-stepping, mid-flight interruption, and single-icon handoff).

use crate::theme::RectF;

#[inline]
fn clamp(v: f32, lo: f32, hi: f32) -> f32 {
    v.max(lo).min(hi)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Normalizes an anchor rectangle for Blossom menu morphing:
/// - Button anchors (`w > 2 && h > 2`) become a centered `32×32` logical-DIP rect.
/// - Pointer right-click anchors (`w <= 2 || h <= 2`) become a `24×24` rect clamped
///   within `menu_rect` expanded by `12` DIP so menus emerge cleanly from the cursor.
pub fn normalize_anchor_32(anchor: RectF, menu_rect: RectF) -> RectF {
    if anchor.w > 2.0 && anchor.h > 2.0 {
        let size = 32.0;
        let cx = anchor.center_x();
        let cy = anchor.center_y();
        RectF::new(cx - size * 0.5, cy - size * 0.5, size, size)
    } else {
        let size = 24.0;
        let min_x = menu_rect.x - 12.0;
        let max_x = (menu_rect.right() + 12.0).max(min_x);
        let min_y = menu_rect.y - 12.0;
        let max_y = (menu_rect.bottom() + 12.0).max(min_y);
        let cx = clamp(anchor.x, min_x, max_x);
        let cy = clamp(anchor.y, min_y, max_y);
        RectF::new(cx - size * 0.5, cy - size * 0.5, size, size)
    }
}

/// Positions a menu overlapping the centered `32×32` anchor on `btn_rect`,
/// preferring to expand upward and to the left (`top-left`) while clamping inside `bounds`.
pub fn compute_blossom_top_left_placement(
    btn_rect: RectF,
    menu_w: f32,
    menu_h: f32,
    bounds: RectF,
) -> (RectF, RectF) {
    let anchor_size = 32.0;
    let anchor_cx = btn_rect.x + btn_rect.w * 0.5;
    let anchor_cy = btn_rect.y + btn_rect.h * 0.5;
    let anchor_left = anchor_cx - anchor_size * 0.5;
    let anchor_right = anchor_left + anchor_size;
    let anchor_top = anchor_cy - anchor_size * 0.5;
    let anchor_bottom = anchor_top + anchor_size;

    let mut menu_top = if bounds.h <= 0.0 || anchor_bottom - menu_h >= bounds.y + 8.0 {
        anchor_bottom - menu_h
    } else {
        anchor_top
    };
    let mut menu_left = if bounds.w <= 0.0 || anchor_right - menu_w >= bounds.x + 8.0 {
        anchor_right - menu_w
    } else {
        anchor_left
    };

    if bounds.w > 0.0 {
        let max_left = (bounds.right() - menu_w - 8.0).max(bounds.x + 8.0);
        menu_left = clamp(menu_left, bounds.x + 8.0, max_left);
    }
    if bounds.h > 0.0 {
        let max_top = (bounds.bottom() - menu_h - 8.0).max(bounds.y + 8.0);
        menu_top = clamp(menu_top, bounds.y + 8.0, max_top);
    }

    (
        RectF::new(anchor_left, anchor_top, anchor_size, anchor_size),
        RectF::new(menu_left, menu_top, menu_w, menu_h),
    )
}

/// Closed-form analytical damped harmonic oscillator matching `CASpringAnimation` / SwiftUI `Spring`.
#[derive(Clone, Copy, Debug)]
pub struct AnalyticSpring {
    pub target: f32,
    pub x0: f32,
    pub v0: f32,
    pub elapsed: f32,
    pub zeta: f32,
    pub response: f32,
    pub omega: f32,
    pub stiffness: f32,
    pub damping: f32,
    pub value: f32,
    pub velocity: f32,
}

impl AnalyticSpring {
    pub fn new(initial_value: f32, damping_ratio: f32, response: f32) -> Self {
        let mut s = Self {
            target: initial_value,
            x0: initial_value,
            v0: 0.0,
            elapsed: 0.0,
            zeta: 1.0,
            response: 0.35,
            omega: 0.0,
            stiffness: 0.0,
            damping: 0.0,
            value: initial_value,
            velocity: 0.0,
        };
        s.configure(damping_ratio, response);
        s
    }

    pub fn configure(&mut self, damping_ratio: f32, response: f32) {
        let r = response.max(0.001);
        let z = clamp(damping_ratio, 0.0, 2.0);
        self.response = r;
        self.zeta = z;
        self.omega = (2.0 * std::f32::consts::PI) / r;
        self.stiffness = self.omega * self.omega;
        self.damping = 2.0 * z * self.omega;
        self.x0 = self.value;
        self.v0 = self.velocity;
        self.elapsed = 0.0;
    }

    pub fn set_instant(&mut self, val: f32) {
        self.target = val;
        self.x0 = val;
        self.v0 = 0.0;
        self.elapsed = 0.0;
        self.value = val;
        self.velocity = 0.0;
    }

    pub fn retarget(&mut self, new_target: f32, damping_ratio: f32, response: f32) {
        self.retarget_damped(new_target, damping_ratio, response, 1.0);
    }

    pub fn retarget_damped(
        &mut self,
        new_target: f32,
        damping_ratio: f32,
        response: f32,
        oppose_vel_factor: f32,
    ) {
        let (val, mut vel) = self.evaluate_at(self.elapsed);
        self.value = val;
        if oppose_vel_factor < 1.0 {
            let dir = new_target - val;
            if (dir < 0.0 && vel > 0.0) || (dir > 0.0 && vel < 0.0) {
                vel *= oppose_vel_factor;
            }
        }
        self.velocity = vel;
        let r = response.max(0.001);
        let z = clamp(damping_ratio, 0.0, 2.0);
        self.response = r;
        self.zeta = z;
        self.omega = (2.0 * std::f32::consts::PI) / r;
        self.stiffness = self.omega * self.omega;
        self.damping = 2.0 * z * self.omega;
        self.x0 = self.value;
        self.v0 = self.velocity;
        self.target = new_target;
        self.elapsed = 0.0;
    }

    pub fn evaluate_at(&self, t: f32) -> (f32, f32) {
        if t <= 0.0 {
            return (self.x0, self.v0);
        }
        let delta = self.x0 - self.target;
        let w = self.omega;
        let z = self.zeta;

        if z < 1.0 - 1e-6 {
            // Underdamped
            let wd = w * (1.0 - z * z).max(0.0).sqrt();
            let a = delta;
            let b = (self.v0 + z * w * delta) / wd.max(1e-6);
            let decay = (-z * w * t).exp();
            let cos_t = (wd * t).cos();
            let sin_t = (wd * t).sin();
            let disp = decay * (a * cos_t + b * sin_t);
            let vel = decay * ((-z * w * a + wd * b) * cos_t + (-z * w * b - wd * a) * sin_t);
            (self.target + disp, vel)
        } else if (z - 1.0).abs() <= 1e-6 {
            // Critically damped
            let a = delta;
            let b = self.v0 + w * delta;
            let decay = (-w * t).exp();
            let disp = decay * (a + b * t);
            let vel = decay * (b - w * (a + b * t));
            (self.target + disp, vel)
        } else {
            // Overdamped
            let sq = (z * z - 1.0).max(0.0).sqrt();
            let r1 = -w * (z - sq);
            let r2 = -w * (z + sq);
            let denom = r1 - r2;
            let c1 = if denom.abs() > 1e-6 {
                (self.v0 - r2 * delta) / denom
            } else {
                0.0
            };
            let c2 = delta - c1;
            let e1 = (r1 * t).exp();
            let e2 = (r2 * t).exp();
            (self.target + c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
        }
    }

    pub fn advance(&mut self, dt: f32) -> f32 {
        if dt <= 0.0 {
            return self.value;
        }
        self.elapsed += dt;
        let (val, vel) = self.evaluate_at(self.elapsed);
        self.value = val;
        self.velocity = vel;
        self.value
    }

    pub fn is_settled(&self, eps: f32) -> bool {
        (self.value - self.target).abs() < eps && self.velocity.abs() < eps * 10.0
    }
}

/// Center-based rounded platter geometry for rendering.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlossomPlatter {
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
}

impl BlossomPlatter {
    #[inline]
    pub fn to_rect(self) -> RectF {
        RectF::new(self.cx - self.w * 0.5, self.cy - self.h * 0.5, self.w, self.h)
    }
}

/// Auxiliary morph droplet geometry for smooth-union blending.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlossomAux {
    pub cx: f32,
    pub cy: f32,
    pub size: f32,
    pub r: f32,
}

/// Immutable per-frame snapshot consumed by the D3D11 CASDFGlass & foreground lensing passes.
#[derive(Clone, Copy, Debug)]
pub struct BlossomMenuSnapshot {
    pub is_open: bool,
    pub has_opened_once: bool,
    pub t: f32,
    pub progress: f32,
    pub platter: BlossomPlatter,
    pub aux: BlossomAux,
    pub aux_weight: f32,
    pub union_opacity: f32,
    pub aux_close_push: f32,
    pub bounce_y: f32,
    pub bounce_sign: f32,
    pub platter_offset_y: f32,
    pub aux_offset_y: f32,
    pub smooth_factor: f32,
    pub smooth_k: f32,
    pub lens: f32,
    pub content_blur: f32,
    pub content_scale: f32,
    pub glyph_alpha: f32,
    pub glyph_blur: f32,
    pub glass_vis: f32,
    pub fg_lens_strength: f32,
    pub fg_blur_pt: f32,
    pub settled_open: bool,
    pub settled_closed: bool,
}

impl BlossomMenuSnapshot {
    /// Returns a settled open snapshot (used by static callers of `draw_liquid_glass_more_popover`).
    pub fn settled(rect: RectF, radius: f32) -> Self {
        let w = rect.w.max(0.0);
        let h = rect.h.max(0.0);
        let r = clamp(radius, 0.0, w.min(h) * 0.5);
        let cx = rect.center_x();
        let cy = rect.center_y();
        Self {
            is_open: true,
            has_opened_once: true,
            t: 1.0,
            progress: 1.0,
            platter: BlossomPlatter { cx, cy, w, h, r },
            aux: BlossomAux { cx, cy, size: 0.0, r: 0.0 },
            aux_weight: 0.0,
            union_opacity: 0.0,
            aux_close_push: 0.0,
            bounce_y: 0.0,
            bounce_sign: 1.0,
            platter_offset_y: 0.0,
            aux_offset_y: 0.0,
            smooth_factor: 0.0,
            smooth_k: 0.0,
            lens: 0.0,
            content_blur: 0.0,
            content_scale: 1.0,
            glyph_alpha: 0.0,
            glyph_blur: 0.0,
            glass_vis: 1.0,
            fg_lens_strength: 0.0,
            fg_blur_pt: 0.0,
            settled_open: true,
            settled_closed: false,
        }
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.has_opened_once && !self.settled_closed
    }
}

/// 16-channel `LyricsBlossom.exe` Liquid Glass menu state machine.
#[derive(Clone, Debug)]
pub struct BlossomMenuState {
    pub anchor_rect: RectF,
    pub menu_rect: RectF,
    pub target_corner_radius: f32,
    pub is_open: bool,
    pub has_opened_once: bool,
    pub phase_time: f32,

    fired_070: bool,
    fired_084: bool,
    fired_105: bool,
    fired_210: bool,
    bounce_sign: f32,

    pub platter_x: AnalyticSpring,
    pub platter_y: AnalyticSpring,
    pub platter_w: AnalyticSpring,
    pub platter_h: AnalyticSpring,
    pub platter_r: AnalyticSpring,

    pub aux_x: AnalyticSpring,
    pub aux_y: AnalyticSpring,
    pub aux_size: AnalyticSpring,

    pub aux_close_push: AnalyticSpring,
    pub aux_weight: AnalyticSpring,
    pub bounce_y: AnalyticSpring,
    pub lens: AnalyticSpring,
    pub smooth_union: AnalyticSpring,
    pub progress: AnalyticSpring,
    pub container_blur: AnalyticSpring,
    pub content_scale: AnalyticSpring,
}

impl BlossomMenuState {
    pub fn new(anchor_rect: RectF, menu_rect: RectF, target_corner_radius: f32) -> Self {
        let acx = anchor_rect.center_x();
        let acy = anchor_rect.center_y();
        let a_min = anchor_rect.w.min(anchor_rect.h).max(1.0);
        let bounce_sign = compute_bounce_sign(anchor_rect, menu_rect);
        Self {
            anchor_rect,
            menu_rect,
            target_corner_radius,
            is_open: false,
            has_opened_once: false,
            phase_time: 0.0,
            fired_070: true,
            fired_084: true,
            fired_105: true,
            fired_210: true,
            bounce_sign,
            platter_x: AnalyticSpring::new(acx, 0.80, 0.49),
            platter_y: AnalyticSpring::new(acy, 0.80, 0.49),
            platter_w: AnalyticSpring::new(10.0, 0.80, 0.49),
            platter_h: AnalyticSpring::new(10.0, 0.80, 0.49),
            platter_r: AnalyticSpring::new(5.0, 0.80, 0.49),
            aux_x: AnalyticSpring::new(acx, 0.80, 0.49),
            aux_y: AnalyticSpring::new(acy, 0.80, 0.49),
            aux_size: AnalyticSpring::new(a_min, 0.80, 0.49),
            aux_close_push: AnalyticSpring::new(0.0, 0.80, 0.49),
            aux_weight: AnalyticSpring::new(1.0, 0.80, 0.49),
            bounce_y: AnalyticSpring::new(0.0, 1.0, 0.14),
            lens: AnalyticSpring::new(0.0, 1.0, 0.14),
            smooth_union: AnalyticSpring::new(0.0, 1.0, 0.07),
            progress: AnalyticSpring::new(0.0, 1.0, 0.28),
            container_blur: AnalyticSpring::new(0.0, 0.80, 0.315),
            content_scale: AnalyticSpring::new(1.0, 0.80, 0.315),
        }
    }

    fn advance_all(&mut self, seg: f32) {
        self.platter_x.advance(seg);
        self.platter_y.advance(seg);
        self.platter_w.advance(seg);
        self.platter_h.advance(seg);
        self.platter_r.advance(seg);
        self.aux_x.advance(seg);
        self.aux_y.advance(seg);
        self.aux_size.advance(seg);
        self.aux_close_push.advance(seg);
        self.aux_weight.advance(seg);
        self.bounce_y.advance(seg);
        self.lens.advance(seg);
        self.smooth_union.advance(seg);
        self.progress.advance(seg);
        self.container_blur.advance(seg);
        self.content_scale.advance(seg);
    }

    fn content_scale_target(&self) -> f32 {
        let t = clamp((self.menu_rect.h - 215.0) / 305.0, 0.0, 1.0);
        lerp(1.65, 1.20, t)
    }

    fn compute_open_aux_target(&self) -> (f32, f32, f32) {
        let a = self.anchor_rect;
        let m = self.menu_rect;
        let a_min = a.w.min(a.h).max(1.0);
        let acx = a.center_x();
        let acy = a.center_y();
        let mcx = m.center_x();
        let mcy = m.center_y();
        let pad = a_min * 0.125;
        let raw_x = acx + (mcx - acx) * 0.25;
        let raw_y = acy + (mcy - acy) * 0.25;
        let cx = if m.w > pad * 2.0 {
            clamp(raw_x, m.x + pad, m.x + m.w - pad)
        } else {
            raw_x
        };
        let cy = if m.h > pad * 2.0 {
            clamp(raw_y, m.y + pad, m.y + m.h - pad)
        } else {
            raw_y
        };
        (cx, cy, a_min * 0.25)
    }

    pub fn update_layout(&mut self, anchor_rect: RectF, menu_rect: RectF) {
        let dx = menu_rect.x - self.menu_rect.x;
        let dy = menu_rect.y - self.menu_rect.y;
        self.anchor_rect = anchor_rect;
        self.menu_rect = menu_rect;
        self.bounce_sign = compute_bounce_sign(anchor_rect, menu_rect);

        let acx = anchor_rect.center_x();
        let acy = anchor_rect.center_y();
        let a_min = anchor_rect.w.min(anchor_rect.h).max(1.0);

        if self.is_open {
            let mcx = menu_rect.center_x();
            let mcy = menu_rect.center_y();
            self.platter_x.target = mcx;
            self.platter_y.target = mcy;
            self.platter_x.x0 += dx;
            self.platter_x.value += dx;
            self.platter_y.x0 += dy;
            self.platter_y.value += dy;

            self.platter_w.target = menu_rect.w;
            self.platter_h.target = menu_rect.h;
            let pill_r = menu_rect.w.min(menu_rect.h) * 0.5;
            self.platter_r.target = if self.fired_070 {
                pill_r.min(self.target_corner_radius)
            } else {
                pill_r
            };

            let (aux_cx, aux_cy, aux_sz) = self.compute_open_aux_target();
            self.aux_x.target = aux_cx;
            self.aux_y.target = aux_cy;
            self.aux_size.target = aux_sz;
            self.aux_x.x0 += dx;
            self.aux_x.value += dx;
            self.aux_y.x0 += dy;
            self.aux_y.value += dy;
        } else if !self.has_opened_once || self.is_settled_closed() {
            self.platter_x.set_instant(acx);
            self.platter_y.set_instant(acy);
            self.platter_w.set_instant(10.0);
            self.platter_h.set_instant(10.0);
            self.platter_r.set_instant(5.0);
            self.aux_x.set_instant(acx);
            self.aux_y.set_instant(acy);
            self.aux_size.set_instant(a_min);
        } else {
            self.platter_x.target = acx;
            self.platter_y.target = acy;
            self.aux_x.target = acx;
            self.aux_y.target = acy;
            self.aux_size.target = a_min;
        }
    }

    pub fn open(&mut self) {
        let a = self.anchor_rect;
        let m = self.menu_rect;
        let acx = a.center_x();
        let acy = a.center_y();
        let a_min = a.w.min(a.h).max(1.0);
        let mcx = m.center_x();
        let mcy = m.center_y();
        let mid_flight = self.has_opened_once && !self.is_settled_closed();

        self.is_open = true;
        self.has_opened_once = true;
        self.phase_time = 0.0;

        self.fired_070 = false;
        self.fired_084 = false;
        self.fired_105 = true;
        self.fired_210 = false;

        if !mid_flight {
            self.platter_x.set_instant(acx);
            self.platter_y.set_instant(acy);
            self.platter_w.set_instant(10.0);
            self.platter_h.set_instant(10.0);
            self.platter_r.set_instant(5.0);

            self.aux_x.set_instant(acx);
            self.aux_y.set_instant(acy);
            self.aux_size.set_instant(a_min);

            self.aux_close_push.set_instant(0.0);
            self.aux_weight.set_instant(1.0);
            self.bounce_y.set_instant(0.0);
            self.lens.set_instant(0.0);
            self.smooth_union.set_instant(0.0);
            self.progress.set_instant(0.0);
            self.container_blur.set_instant(0.0);
            self.content_scale.set_instant(1.0);
        }

        self.bounce_sign = compute_bounce_sign(a, m);
        let (aux_cx, aux_cy, aux_sz) = self.compute_open_aux_target();
        let scale_target = self.content_scale_target();
        let pill_r = m.w.min(m.h) * 0.5;

        if !mid_flight {
            let open_z = 0.75;
            let open_r = 0.35;

            self.platter_x.retarget(mcx, open_z, open_r);
            self.platter_y.retarget(mcy, open_z, open_r);
            self.platter_w.retarget(m.w, open_z, open_r);
            self.platter_h.retarget(m.h, open_z, open_r);
            self.platter_r.retarget(pill_r, open_z, open_r);

            self.aux_x.retarget(aux_cx, open_z, open_r);
            self.aux_y.retarget(aux_cy, open_z, open_r);
            self.aux_size.retarget(aux_sz, open_z, open_r);

            self.aux_close_push.retarget(0.0, open_z, open_r);
            self.aux_weight.retarget(0.0, open_z, open_r);
            self.bounce_y.retarget(1.0, 1.0, 0.14);
            self.lens.retarget(1.0, 1.0, 0.14);
            self.smooth_union.retarget(1.0, 1.0, 0.07);
            self.progress.retarget(1.0, 1.0, 0.28);
            self.container_blur.retarget(4.0, 0.80, 0.315);
            self.content_scale.retarget(scale_target, 0.80, 0.315);
        } else {
            let closed_frac = clamp(1.0 - self.progress.value, 0.0, 1.0);
            let open_z = 0.78;
            let open_r = 0.34;
            let final_r = pill_r.min(self.target_corner_radius);

            self.platter_x.retarget_damped(mcx, open_z, open_r, 0.20);
            self.platter_y.retarget_damped(mcy, open_z, open_r, 0.20);
            self.platter_w.retarget_damped(m.w, open_z, open_r, 0.20);
            self.platter_h.retarget_damped(m.h, open_z, open_r, 0.20);
            self.platter_r
                .retarget(lerp(final_r, pill_r, closed_frac), open_z, open_r);

            self.aux_x.retarget(aux_cx, open_z, open_r);
            self.aux_y.retarget(aux_cy, open_z, open_r);
            self.aux_size.retarget(aux_sz, open_z, open_r);

            self.aux_close_push.retarget_damped(0.0, 0.90, 0.24, 0.20);
            self.aux_weight.retarget(0.0, open_z, open_r);
            self.bounce_y
                .retarget_damped(clamp(closed_frac, 0.20, 1.0), 1.0, 0.14, 0.20);
            self.lens
                .retarget(clamp(0.35 + 0.65 * closed_frac, 0.35, 1.0), 1.0, 0.14);
            self.smooth_union
                .retarget(clamp(closed_frac, 0.25, 1.0), 1.0, 0.07);
            self.progress
                .retarget_damped(1.0, 1.0, lerp(0.18, 0.28, closed_frac), 0.20);
            self.container_blur.retarget(4.0 * closed_frac, 0.80, 0.315);
            self.content_scale
                .retarget(lerp(1.0, scale_target, closed_frac), 0.80, 0.315);
        }
    }

    pub fn close(&mut self) {
        let a = self.anchor_rect;
        let m = self.menu_rect;
        let acx = a.center_x();
        let acy = a.center_y();
        let a_min = a.w.min(a.h).max(1.0);
        let was_settled_open = self.is_settled_open();

        self.is_open = false;
        self.phase_time = 0.0;

        if was_settled_open {
            self.fired_070 = false;
            self.fired_084 = false;
            self.fired_105 = false;
            self.fired_210 = false;

            let close_z = 0.80;
            let close_r = 0.49;

            self.platter_x.retarget(acx, close_z, close_r);
            self.platter_y.retarget(acy, close_z, close_r);
            self.platter_w.retarget(10.0, close_z, close_r);
            self.platter_h.retarget(10.0, close_z, close_r);
            self.platter_r.retarget(m.w.min(m.h) * 0.5, close_z, close_r);

            self.aux_x.retarget(acx, close_z, close_r);
            self.aux_y.retarget(acy, close_z, close_r);
            self.aux_size.retarget(a_min, close_z, close_r);

            self.aux_close_push.retarget(1.0, close_z, close_r);
            self.aux_weight.retarget(1.0, close_z, close_r);
            self.bounce_y.retarget(1.0, 1.0, 0.14);
            self.lens.retarget(1.0, 1.0, 0.14);
            self.smooth_union.retarget(1.0, 1.0, 0.07);
            self.progress.retarget(0.0, 1.0, 0.28);
            self.container_blur.retarget(4.0, 0.80, 0.315);
            self.content_scale
                .retarget(self.content_scale_target(), 0.80, 0.315);
            return;
        }

        // Mid-open interruption: direct smooth reversal back to resting button
        let open_frac = clamp(self.progress.value, 0.0, 1.0);
        self.fired_070 = true;
        self.fired_084 = true;
        self.fired_105 = true;
        self.fired_210 = true;

        let rev_z = lerp(0.95, 0.86, open_frac);
        let rev_r = lerp(0.24, 0.36, open_frac);

        self.platter_x.retarget_damped(acx, rev_z, rev_r, 0.15);
        self.platter_y.retarget_damped(acy, rev_z, rev_r, 0.15);
        self.platter_w.retarget_damped(10.0, rev_z, rev_r, 0.12);
        self.platter_h.retarget_damped(10.0, rev_z, rev_r, 0.12);
        self.platter_r.retarget_damped(5.0, rev_z, rev_r, 0.15);

        self.aux_x.retarget_damped(acx, rev_z, rev_r, 0.15);
        self.aux_y.retarget_damped(acy, rev_z, rev_r, 0.15);
        self.aux_size.retarget_damped(a_min, rev_z, rev_r, 0.15);

        self.aux_close_push.retarget_damped(0.0, 0.92, 0.24, 0.15);
        self.aux_weight.retarget_damped(1.0, rev_z, rev_r, 0.15);
        self.bounce_y
            .retarget_damped(0.0, 0.92, lerp(0.20, 0.28, open_frac), 0.12);
        self.lens
            .retarget_damped(0.0, 1.0, lerp(0.18, 0.26, open_frac), 0.15);
        self.smooth_union.retarget_damped(0.0, 1.0, 0.24, 0.15);
        self.progress
            .retarget_damped(0.0, 1.0, lerp(0.18, 0.24, open_frac), 0.12);
        self.container_blur.retarget_damped(0.0, 1.0, 0.20, 0.15);
        self.content_scale.retarget_damped(1.0, 1.0, 0.20, 0.15);
    }

    pub fn snap_open(&mut self) {
        let m = self.menu_rect;
        let final_r = (m.w.min(m.h) * 0.5).min(self.target_corner_radius);
        let (aux_cx, aux_cy, aux_sz) = self.compute_open_aux_target();
        self.is_open = true;
        self.has_opened_once = true;
        self.phase_time = 1.0;
        self.fired_070 = true;
        self.fired_084 = true;
        self.fired_105 = true;
        self.fired_210 = true;
        self.bounce_sign = compute_bounce_sign(self.anchor_rect, m);

        self.platter_x.set_instant(m.center_x());
        self.platter_y.set_instant(m.center_y());
        self.platter_w.set_instant(m.w);
        self.platter_h.set_instant(m.h);
        self.platter_r.set_instant(final_r);
        self.aux_x.set_instant(aux_cx);
        self.aux_y.set_instant(aux_cy);
        self.aux_size.set_instant(aux_sz);
        self.aux_close_push.set_instant(0.0);
        self.aux_weight.set_instant(0.0);
        self.bounce_y.set_instant(0.0);
        self.lens.set_instant(0.0);
        self.smooth_union.set_instant(0.0);
        self.progress.set_instant(1.0);
        self.container_blur.set_instant(0.0);
        self.content_scale.set_instant(1.0);
    }

    pub fn snap_closed(&mut self) {
        let a = self.anchor_rect;
        let acx = a.center_x();
        let acy = a.center_y();
        let a_min = a.w.min(a.h).max(1.0);
        self.is_open = false;
        self.phase_time = 1.0;
        self.fired_070 = true;
        self.fired_084 = true;
        self.fired_105 = true;
        self.fired_210 = true;

        self.platter_x.set_instant(acx);
        self.platter_y.set_instant(acy);
        self.platter_w.set_instant(10.0);
        self.platter_h.set_instant(10.0);
        self.platter_r.set_instant(5.0);
        self.aux_x.set_instant(acx);
        self.aux_y.set_instant(acy);
        self.aux_size.set_instant(a_min);
        self.aux_close_push.set_instant(0.0);
        self.aux_weight.set_instant(1.0);
        self.bounce_y.set_instant(0.0);
        self.lens.set_instant(0.0);
        self.smooth_union.set_instant(0.0);
        self.progress.set_instant(0.0);
        self.container_blur.set_instant(0.0);
        self.content_scale.set_instant(1.0);
    }

    fn apply_milestones(&mut self) {
        let t = self.phase_time;
        let is_open = self.is_open;
        let min_dim = self.menu_rect.w.min(self.menu_rect.h);

        if !self.fired_070 && t >= 0.070 - 1e-7 {
            if is_open {
                let final_r = (min_dim * 0.5).min(self.target_corner_radius);
                self.platter_r.retarget(final_r, 0.75, 0.35);
            }
            self.bounce_y.retarget(
                0.0,
                if is_open { 0.75 } else { 0.80 },
                if is_open { 0.245 } else { 0.343 },
            );
            self.fired_070 = true;
        }

        let settle_time = if is_open { 0.084 } else { 0.070 };
        if !self.fired_084 && t >= settle_time - 1e-7 {
            self.lens.retarget(0.0, 1.0, if is_open { 0.42 } else { 0.28 });
            self.content_scale.retarget(1.0, 1.0, 0.21);
            self.container_blur.retarget(0.0, 1.0, 0.21);
            self.fired_084 = true;
        }

        if !is_open && !self.fired_105 && t >= 0.105 - 1e-7 {
            self.aux_close_push.retarget(0.0, 0.80, 0.49);
            self.fired_105 = true;
        }

        let smooth_time = if is_open { 0.210 } else { 0.070 };
        if !self.fired_210 && t >= smooth_time - 1e-7 {
            self.smooth_union.retarget(0.0, 1.0, 0.42);
            self.fired_210 = true;
        }
    }

    /// Exact milestone sub-stepped frame advance.
    pub fn step(&mut self, dt: f32) {
        let clamped_dt = clamp(dt, 0.0, 0.1);
        if clamped_dt == 0.0 {
            return;
        }

        let t_end = self.phase_time + clamped_dt;
        let mut raw_events = [
            0.070,
            if self.is_open { 0.084 } else { 0.070 },
            0.105,
            if self.is_open { 0.210 } else { 0.070 },
        ];
        raw_events.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

        let mut events = [0.0f32; 4];
        let mut count = 0usize;
        for ev in raw_events {
            if count == 0 || ev > events[count - 1] + 1e-6 {
                events[count] = ev;
                count += 1;
            }
        }

        for &ev in &events[..count] {
            if ev > self.phase_time && ev <= t_end {
                let seg = ev - self.phase_time;
                self.advance_all(seg);
                self.phase_time = ev;
                self.apply_milestones();
            }
        }

        let rem = t_end - self.phase_time;
        if rem > 0.0 {
            self.advance_all(rem);
            self.phase_time = t_end;
            self.apply_milestones();
        }
    }

    pub fn is_settled_open(&self) -> bool {
        if !self.is_open {
            return false;
        }
        if self.phase_time > 1.6 {
            return true;
        }
        self.progress.value > 0.992
            && (self.platter_w.value - self.menu_rect.w).abs() < 3.0
            && (self.platter_h.value - self.menu_rect.h).abs() < 4.5
            && self.bounce_y.value.abs() < 0.015
            && self.lens.value < 0.08
    }

    pub fn is_settled_closed(&self) -> bool {
        if self.is_open {
            return false;
        }
        if !self.has_opened_once || self.phase_time > 1.6 {
            return true;
        }
        let acx = self.anchor_rect.center_x();
        let acy = self.anchor_rect.center_y();
        let height_factor = clamp((self.menu_rect.h - 60.0) / 140.0, 0.5, 1.0);
        let aux_offset_y = 40.0 * height_factor * self.bounce_sign * self.aux_close_push.value;
        let aux_err = (self.aux_x.value - acx).hypot(self.aux_y.value + aux_offset_y - acy);
        self.progress.value < 0.002
            && self.lens.value < 0.005
            && self.platter_w.value < 10.6
            && self.platter_h.value < 10.6
            && self.bounce_y.value.abs() < 0.004
            && self.aux_close_push.value.abs() < 0.008
            && aux_err < 0.45
            && (self.content_scale.value - 1.0).abs() < 0.01
            && self.phase_time > 0.20
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.has_opened_once && !self.is_settled_closed()
    }

    #[inline]
    pub fn is_animating(&self) -> bool {
        self.is_active() && !(self.is_open && self.is_settled_open())
    }

    pub fn snapshot(&self, smooth_k_base: f32) -> BlossomMenuSnapshot {
        let m = self.menu_rect;
        let height_factor = clamp((m.h - 60.0) / 140.0, 0.5, 1.0);

        let platter_offset_y = -80.0 * height_factor * self.bounce_sign * self.bounce_y.value;
        let aux_offset_y = 40.0 * height_factor * self.bounce_sign * self.aux_close_push.value;

        let pw = self.platter_w.value.max(0.0);
        let ph = self.platter_h.value.max(0.0);
        let pr = clamp(self.platter_r.value, 0.0, pw.min(ph) * 0.5);
        let px = self.platter_x.value;
        let py = self.platter_y.value + platter_offset_y;

        let aux_sz = self.aux_size.value.max(0.0);
        let aux_r = aux_sz * 0.5;
        let ax = self.aux_x.value;
        let ay = self.aux_y.value + aux_offset_y;

        let aux_weight = clamp(self.aux_weight.value, 0.0, 1.0);
        let progress = clamp(self.progress.value, 0.0, 1.0);
        let smooth_factor = clamp(self.smooth_union.value, 0.0, 1.0);
        let smooth_k = smooth_k_base * smooth_factor;
        let lens = clamp(self.lens.value, 0.0, 1.0);

        let container_blur_val = self.container_blur.value.max(0.0);
        let content_blur = container_blur_val + 4.0 * (1.0 - progress);
        let content_scale = self.content_scale.value.max(0.5);

        let glyph_alpha = clamp(aux_weight / 0.65, 0.0, 1.0)
            .min(clamp(1.0 - progress * 1.8, 0.0, 1.0));
        let glyph_blur = container_blur_val;
        let settled_open = self.is_settled_open();
        let settled_closed = self.is_settled_closed();
        let is_active = self.has_opened_once && !settled_closed;
        let glass_vis = if is_active {
            clamp(progress * 2.2 + lens * 0.4, 0.0, 1.0)
        } else {
            0.0
        };
        let min_dim_raw = pw.min(ph);
        let fg_lens_strength = clamp(min_dim_raw / 250.0, 0.0, 1.0) * lens;
        let fg_blur_pt = glyph_blur + 4.0 * (1.0 - progress) * clamp(progress * 3.0, 0.0, 1.0);

        BlossomMenuSnapshot {
            is_open: self.is_open,
            has_opened_once: self.has_opened_once,
            t: self.phase_time,
            progress,
            platter: BlossomPlatter { cx: px, cy: py, w: pw, h: ph, r: pr },
            aux: BlossomAux { cx: ax, cy: ay, size: aux_sz, r: aux_r },
            aux_weight,
            union_opacity: aux_weight,
            aux_close_push: self.aux_close_push.value,
            bounce_y: self.bounce_y.value,
            bounce_sign: self.bounce_sign,
            platter_offset_y,
            aux_offset_y,
            smooth_factor,
            smooth_k,
            lens,
            content_blur,
            content_scale,
            glyph_alpha,
            glyph_blur,
            glass_vis,
            fg_lens_strength,
            fg_blur_pt,
            settled_open,
            settled_closed,
        }
    }
}

fn compute_bounce_sign(anchor_rect: RectF, menu_rect: RectF) -> f32 {
    let acy = anchor_rect.center_y();
    let rel_y = if menu_rect.h > 0.0 {
        clamp((acy - menu_rect.y) / menu_rect.h, 0.0, 1.0)
    } else {
        0.5
    };
    rel_y * 2.0 - 1.0
}

/// Manages a single AM-Light popover's `BlossomMenuState` across `step_tick` and `sync_draw`.
#[derive(Clone, Debug)]
pub struct BlossomMenuSlot {
    pub state: BlossomMenuState,
    initialized: bool,
    last_anchor_center: (f32, f32),
    pending_dt: f32,
    was_open_at_draw: bool,
}

impl Default for BlossomMenuSlot {
    fn default() -> Self {
        let zero = RectF::new(0.0, 0.0, 32.0, 32.0);
        Self {
            state: BlossomMenuState::new(zero, zero, 32.0),
            initialized: false,
            last_anchor_center: (0.0, 0.0),
            pending_dt: 0.0,
            was_open_at_draw: false,
        }
    }
}

impl BlossomMenuSlot {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.initialized && self.state.is_active()
    }

    #[inline]
    pub fn is_animating(&self) -> bool {
        self.initialized && self.state.is_animating()
    }

    #[inline]
    pub fn is_settled_open(&self) -> bool {
        self.initialized && self.state.is_settled_open()
    }

    #[inline]
    pub fn was_open_at_draw(&self) -> bool {
        self.was_open_at_draw
    }

    /// Advances the spring simulation during `render_loop` / `page_local` ticking.
    pub fn step_tick(&mut self, want_open: bool, dt: f32, reduce_motion: bool, plain: bool) {
        if plain {
            if self.initialized {
                self.reset();
            }
            return;
        }
        if reduce_motion {
            if !want_open {
                if self.initialized {
                    self.state.snap_closed();
                }
                self.was_open_at_draw = false;
            } else if self.initialized {
                self.state.snap_open();
            }
            self.pending_dt = 0.0;
            return;
        }

        if !want_open && self.initialized && self.state.is_open {
            self.state.close();
        }
        if self.initialized && self.state.is_active() && !(want_open && !self.state.is_open) {
            self.state.step(dt);
        }
        self.pending_dt = clamp(dt, 0.0, 0.05);
    }

    /// Synchronizes layout & open/close intent during the draw pass and returns the frame snapshot.
    pub fn sync_draw(
        &mut self,
        want_open: bool,
        instant_settled: bool,
        anchor: RectF,
        menu_rect: RectF,
        target_radius: f32,
    ) -> BlossomMenuSnapshot {
        let anc = normalize_anchor_32(anchor, menu_rect);
        let ac = (anc.center_x(), anc.center_y());
        let anchor_jumped = self.initialized
            && (ac.0 - self.last_anchor_center.0).hypot(ac.1 - self.last_anchor_center.1) > 28.0;

        if !self.initialized || (want_open && anchor_jumped) {
            self.state = BlossomMenuState::new(anc, menu_rect, target_radius);
            self.initialized = true;
            if want_open {
                if instant_settled {
                    self.state.snap_open();
                } else {
                    self.state.open();
                    if self.pending_dt > 0.0 {
                        self.state.step(self.pending_dt);
                    }
                }
            }
        } else {
            self.state.target_corner_radius = target_radius;
            self.state.update_layout(anc, menu_rect);
            if want_open && !self.state.is_open {
                if instant_settled {
                    self.state.snap_open();
                } else {
                    self.state.open();
                    if self.pending_dt > 0.0 {
                        self.state.step(self.pending_dt);
                    }
                }
            } else if want_open && instant_settled && !self.state.is_settled_open() {
                self.state.snap_open();
            } else if !want_open && self.state.is_open {
                if instant_settled {
                    self.state.snap_closed();
                } else {
                    self.state.close();
                    if self.pending_dt > 0.0 {
                        self.state.step(self.pending_dt);
                    }
                }
            } else if !want_open && instant_settled && !self.state.is_settled_closed() {
                self.state.snap_closed();
            }
        }

        self.last_anchor_center = ac;
        self.was_open_at_draw = want_open;
        self.pending_dt = 0.0;
        self.state.snapshot(20.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step_ms(state: &mut BlossomMenuState, total_ms: f32) {
        let mut rem = total_ms / 1000.0;
        while rem > 1e-6 {
            let chunk = rem.min(0.01);
            state.step(chunk);
            rem -= chunk;
        }
    }

    #[test]
    fn milestone_progression_and_settle_open_close() {
        let (anc, menu) = compute_blossom_top_left_placement(
            RectF::new(500.0, 620.0, 30.0, 30.0),
            242.0,
            302.0,
            RectF::new(0.0, 0.0, 1280.0, 800.0),
        );
        let mut s = BlossomMenuState::new(anc, menu, 32.0);
        assert!(!s.is_active());
        assert!(s.is_settled_closed());

        s.open();
        assert!(s.is_active());
        assert!(!s.is_settled_open());

        let t0 = s.snapshot(20.0);
        assert!((t0.platter.w - 10.0).abs() < 0.01);
        assert!(t0.glyph_alpha > 0.99);

        step_ms(&mut s, 45.0);
        let t45 = s.snapshot(20.0);
        assert!(t45.platter.w > 40.0 && t45.platter.w < menu.w);
        assert!(t45.bounce_y > 0.05);
        assert!(t45.platter_offset_y < 0.0, "bottom anchor bounces upward");
        assert!(t45.smooth_k > 1.0);
        assert!(!s.fired_070);

        step_ms(&mut s, 25.0); // 70ms
        assert!(s.fired_070);
        step_ms(&mut s, 14.0); // 84ms
        assert!(s.fired_084);
        step_ms(&mut s, 126.0); // 210ms
        assert!(s.fired_210);
        let t210 = s.snapshot(20.0);
        assert!(t210.glyph_alpha < 0.001, "glyph fully dissolved by 210ms");

        step_ms(&mut s, 700.0); // 910ms
        assert!(s.is_settled_open(), "snap={:?}", s.snapshot(20.0));
        assert!(s.is_active());
        assert!(!s.is_animating());

        s.close();
        assert!(s.is_active());
        step_ms(&mut s, 105.0);
        assert!(s.fired_105);
        step_ms(&mut s, 135.0); // 240ms
        let tc240 = s.snapshot(20.0);
        assert!(tc240.glyph_alpha > 0.01, "glyph re-emerges during close");
        assert!(s.is_active(), "must remain active until settled_closed for single-icon handoff");

        step_ms(&mut s, 760.0); // 1000ms
        assert!(s.is_settled_closed(), "snap={:?}", s.snapshot(20.0));
        assert!(!s.is_active());
        assert!(!s.is_animating());
    }

    #[test]
    fn mid_open_reversal_shrinks_without_extra_bounce_and_settles_closed() {
        let (anc, menu) = compute_blossom_top_left_placement(
            RectF::new(500.0, 620.0, 30.0, 30.0),
            242.0,
            302.0,
            RectF::new(0.0, 0.0, 1280.0, 800.0),
        );
        let mut s = BlossomMenuState::new(anc, menu, 32.0);
        s.open();
        step_ms(&mut s, 90.0);
        let w_at_rev = s.platter_w.value;
        let b_at_rev = s.bounce_y.value;

        s.close();
        assert!(s.fired_070 && s.fired_084 && s.fired_105 && s.fired_210);
        let mut max_w = w_at_rev;
        let mut max_b = b_at_rev;
        for _ in 0..80 {
            s.step(0.01);
            max_w = max_w.max(s.platter_w.value);
            max_b = max_b.max(s.bounce_y.value);
        }
        assert!(
            max_w <= w_at_rev + 12.0,
            "mid-open reversal must not reinflate significantly: {w_at_rev} -> {max_w}"
        );
        assert!(
            max_b <= b_at_rev + 0.06,
            "mid-open reversal must not add extra bounce spike: {b_at_rev} -> {max_b}"
        );
        step_ms(&mut s, 400.0);
        assert!(s.is_settled_closed(), "snap={:?}", s.snapshot(20.0));
    }

    #[test]
    fn mid_close_reopen_preserves_state_and_settles_open() {
        let (anc, menu) = compute_blossom_top_left_placement(
            RectF::new(500.0, 620.0, 30.0, 30.0),
            242.0,
            302.0,
            RectF::new(0.0, 0.0, 1280.0, 800.0),
        );
        let mut s = BlossomMenuState::new(anc, menu, 32.0);
        s.open();
        step_ms(&mut s, 900.0);
        assert!(s.is_settled_open());

        s.close();
        step_ms(&mut s, 200.0);
        let w_mid = s.platter_w.value;
        assert!(w_mid > 20.0 && w_mid < menu.w - 5.0);

        s.open();
        assert!(
            (s.platter_w.value - w_mid).abs() < 0.01,
            "mid-close reopen must keep current platter width"
        );
        step_ms(&mut s, 900.0);
        assert!(s.is_settled_open(), "snap={:?}", s.snapshot(20.0));
    }

    #[test]
    fn top_left_placement_overlaps_bottom_right_and_flips_near_top() {
        let bounds = RectF::new(0.0, 0.0, 1280.0, 800.0);
        let (anc, menu) = compute_blossom_top_left_placement(
            RectF::new(500.0, 620.0, 30.0, 30.0),
            242.0,
            302.0,
            bounds,
        );
        assert_eq!(anc.w, 32.0);
        assert_eq!(anc.h, 32.0);
        assert!((menu.right() - anc.right()).abs() < 0.01);
        assert!((menu.bottom() - anc.bottom()).abs() < 0.01);

        let (anc_top, menu_top) = compute_blossom_top_left_placement(
            RectF::new(700.0, 60.0, 30.0, 30.0),
            242.0,
            302.0,
            bounds,
        );
        assert!((menu_top.y - anc_top.y).abs() < 0.01, "near top edge flips downward");
        assert!((menu_top.right() - anc_top.right()).abs() < 0.01);
    }

    #[test]
    fn slot_handoff_keeps_active_until_settled_closed() {
        let mut slot = BlossomMenuSlot::default();
        let anchor = RectF::new(500.0, 620.0, 30.0, 30.0);
        let (_, menu) = compute_blossom_top_left_placement(
            anchor,
            242.0,
            302.0,
            RectF::new(0.0, 0.0, 1280.0, 800.0),
        );
        slot.step_tick(true, 1.0 / 60.0, false, false);
        let s0 = slot.sync_draw(true, false, anchor, menu, 32.0);
        assert!(s0.is_active());
        assert!(slot.is_active());
        for _ in 0..60 {
            slot.step_tick(true, 1.0 / 60.0, false, false);
        }
        assert!(slot.is_settled_open());
        assert!(slot.is_active());
        // Begin closing
        slot.step_tick(false, 1.0 / 60.0, false, false);
        assert!(slot.is_active(), "button icon stays hidden immediately on close");
        for _ in 0..15 {
            slot.step_tick(false, 1.0 / 60.0, false, false);
        }
        assert!(slot.is_active(), "button icon stays hidden mid-close");
        let snap_mid = slot.state.snapshot(20.0);
        assert!(snap_mid.glyph_alpha > 0.01);
        for _ in 0..60 {
            slot.step_tick(false, 1.0 / 60.0, false, false);
        }
        assert!(!slot.is_active(), "button icon returns once settled_closed");
    }
}
