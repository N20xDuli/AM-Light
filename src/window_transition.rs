//! Pure, deterministic window transition state machine & compositor math shared between:
//! - Live Windows DirectComposition visual transforms (`IDCompositionScaleTransform`,
//!   `IDCompositionTranslateTransform`, `IDCompositionTransform` group, `IDCompositionEffectGroup`)
//! - Offscreen Direct2D compositor verification mirror (deterministic PNG proof with `EndDraw == 0`)
//!
//! Covers all 4 window lifecycle transitions with zero per-frame `ResizeBuffers`, restrained
//! Apple HIG ease-out curves (zero overshoot/bounce), `reduce_motion` instant snap, and
//! cancel-on-activate/close safety during deferred minimize glide-out.

/// Win32 `WM_SYSCOMMAND` low-4-bit mask (`wParam & 0xFFF0`) required by Microsoft docs because
/// Windows uses the four low-order bits internally.
pub const WM_SYSCOMMAND_MASK: usize = 0xFFF0;
/// Win32 `SC_MINIMIZE` (`0xF020`).
pub const SC_MINIMIZE_CMD: usize = 0xF020;
/// Win32 `SC_MAXIMIZE` (`0xF030`).
pub const SC_MAXIMIZE_CMD: usize = 0xF030;
/// Win32 `SC_CLOSE` (`0xF060`).
pub const SC_CLOSE_CMD: usize = 0xF060;
/// Win32 `SC_RESTORE` (`0xF120`).
pub const SC_RESTORE_CMD: usize = 0xF120;

/// Extracts the masked `WM_SYSCOMMAND` command code (`wparam & 0xFFF0`).
#[inline]
pub const fn syscommand_code(wparam: usize) -> usize {
    wparam & WM_SYSCOMMAND_MASK
}

/// Returns `true` iff `wparam` (after mandatory `& 0xFFF0` masking) is `SC_MINIMIZE`.
#[inline]
pub const fn is_syscommand_minimize(wparam: usize) -> bool {
    syscommand_code(wparam) == SC_MINIMIZE_CMD
}

/// Returns `true` iff `wparam` (after mandatory `& 0xFFF0` masking) is `SC_MAXIMIZE`.
#[inline]
pub const fn is_syscommand_maximize(wparam: usize) -> bool {
    syscommand_code(wparam) == SC_MAXIMIZE_CMD
}

/// Returns `true` iff `wparam` (after mandatory `& 0xFFF0` masking) is `SC_RESTORE`.
#[inline]
pub const fn is_syscommand_restore(wparam: usize) -> bool {
    syscommand_code(wparam) == SC_RESTORE_CMD
}

/// Returns `true` iff `wparam` (after mandatory `& 0xFFF0` masking) is `SC_CLOSE`.
#[inline]
pub const fn is_syscommand_close(wparam: usize) -> bool {
    syscommand_code(wparam) == SC_CLOSE_CMD
}

/// Logical (DIP) desktop window rectangle used to derive geometry-anchored start transforms
/// for Maximize and Restore-from-Maximize transitions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowRectDip {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl WindowRectDip {
    #[inline]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Converts a physical Win32 `RECT` `(left, top, right, bottom)` into logical DIPs.
    #[inline]
    pub fn from_ltrb_px(left: i32, top: i32, right: i32, bottom: i32, dpi_scale: f32) -> Option<Self> {
        let scale = if dpi_scale.is_finite() && dpi_scale > 0.25 {
            dpi_scale
        } else {
            return None;
        };
        let w_px = (right as i64) - (left as i64);
        let h_px = (bottom as i64) - (top as i64);
        if w_px <= 0 || h_px <= 0 {
            return None;
        }
        Some(Self {
            x: (left as f32) / scale,
            y: (top as f32) / scale,
            w: (w_px as f32) / scale,
            h: (h_px as f32) / scale,
        })
    }

    #[inline]
    pub fn center_x(&self) -> f32 {
        self.x + self.w * 0.5
    }

    #[inline]
    pub fn center_y(&self) -> f32 {
        self.y + self.h * 0.5
    }

    #[inline]
    pub fn is_valid(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.w.is_finite()
            && self.h.is_finite()
            && self.w > 1.0
            && self.h > 1.0
    }
}

/// Unified DirectComposition window lifecycle transition kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowTransitionKind {
    /// Normal -> Maximized (~240ms restrained ease-out scale/translate settle into maximized bounds).
    Maximize,
    /// Maximized -> Normal (~240ms restrained ease-out glide back into normal geometry).
    RestoreFromMaximize,
    /// Visible -> Minimized (~155ms scale 1.0->0.88 + downward +36 DIP translate + opacity 1.0->0.0
    /// glide-out followed by bypassed `ShowWindow(SW_MINIMIZE)`).
    Minimize,
    /// Minimized -> Visible (~200ms scale 0.90->1.0 + upward +28->0 DIP glide-in + opacity 0.0->1.0
    /// pre-armed before first restored visible frame paints).
    RestoreFromMinimize,
}

impl WindowTransitionKind {
    /// Duration in seconds for each transition kind (tuned to crisp Apple desktop HIG pacing).
    #[inline]
    pub const fn duration_sec(self) -> f32 {
        match self {
            Self::Maximize => 0.240,
            Self::RestoreFromMaximize => 0.240,
            Self::Minimize => 0.155,
            Self::RestoreFromMinimize => 0.200,
        }
    }
}

/// Decision returned when intercepting `WM_SYSCOMMAND` with `SC_MINIMIZE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinimizeCommandDecision {
    /// Start deferred DirectComposition glide-out (`return LRESULT(0)` in `WndProc`).
    AnimateDeferred,
    /// A minimize glide-out is already running; swallow duplicate `SC_MINIMIZE`.
    SwallowDuplicate,
    /// Pass directly through to OS minimize immediately (re-entry bypass, already iconic/hidden,
    /// `reduce_motion == true`, or non-DirectComposition fallback).
    CommitOsImmediately,
}

/// Deterministic compositor transform & opacity sample consumed by BOTH live DirectComposition
/// and the offscreen Direct2D verification compositor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowTransitionSample {
    pub scale_x: f32,
    pub scale_y: f32,
    pub translate_x: f32,
    pub translate_y: f32,
    pub opacity: f32,
    pub done: bool,
}

impl WindowTransitionSample {
    pub const IDENTITY: Self = Self {
        scale_x: 1.0,
        scale_y: 1.0,
        translate_x: 0.0,
        translate_y: 0.0,
        opacity: 1.0,
        done: true,
    };

    /// Returns `true` when transform is identity and opacity is `1.0` (safe for DWM direct flip / MPO).
    #[inline]
    pub fn is_identity(&self) -> bool {
        (self.scale_x - 1.0).abs() < 1e-4
            && (self.scale_y - 1.0).abs() < 1e-4
            && self.translate_x.abs() < 1e-3
            && self.translate_y.abs() < 1e-3
            && (self.opacity - 1.0).abs() < 1e-4
    }

    /// Returns `true` when `IDCompositionEffectGroup::SetOpacity2` is needed (`opacity < 1.0`).
    #[inline]
    pub fn needs_opacity_effect(&self) -> bool {
        self.opacity < 0.9995
    }

    /// Computes the row-vector 2D affine matrix `[m11, m12, m21, m22, m31, m32]` corresponding to:
    /// 1. Scale by `(scale_x, scale_y)` around `(width * 0.5, height * 0.5)`, followed by
    /// 2. Translate by `(translate_x * coord_scale, translate_y * coord_scale)`.
    ///
    /// Pass `width = logical_w, height = logical_h, coord_scale = 1.0` for Direct2D DIP space, or
    /// `width = width_px, height = height_px, coord_scale = dpi_scale` for DirectComposition pixel space.
    #[inline]
    pub fn to_affine_2d(&self, width: f32, height: f32, coord_scale: f32) -> [f32; 6] {
        let cx = width * 0.5;
        let cy = height * 0.5;
        let sx = if self.scale_x.is_finite() {
            self.scale_x.clamp(0.1, 2.0)
        } else {
            1.0
        };
        let sy = if self.scale_y.is_finite() {
            self.scale_y.clamp(0.1, 2.0)
        } else {
            1.0
        };
        let cs = if coord_scale.is_finite() && coord_scale > 0.0 {
            coord_scale
        } else {
            1.0
        };
        let tx = if self.translate_x.is_finite() {
            self.translate_x * cs
        } else {
            0.0
        };
        let ty = if self.translate_y.is_finite() {
            self.translate_y * cs
        } else {
            0.0
        };
        [
            sx,
            0.0,
            0.0,
            sy,
            cx * (1.0 - sx) + tx,
            cy * (1.0 - sy) + ty,
        ]
    }
}

/// Strictly monotonic cubic ease-out (`1 - (1 - t)^3`), zero overshoot/bounce.
#[inline]
fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

/// Strictly monotonic quadratic ease-out (`1 - (1 - t)^2`), zero overshoot/bounce.
#[inline]
fn ease_out_quad(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u
}

/// Strictly monotonic C1 smoothstep (`t^2 * (3 - 2t)`), zero overshoot/bounce.
#[inline]
fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ActiveWindowTransition {
    kind: WindowTransitionKind,
    elapsed_sec: f32,
    duration_sec: f32,
    start_scale_x: f32,
    start_scale_y: f32,
    end_scale_x: f32,
    end_scale_y: f32,
    start_translate_x: f32,
    start_translate_y: f32,
    end_translate_x: f32,
    end_translate_y: f32,
    start_opacity: f32,
    end_opacity: f32,
}

impl ActiveWindowTransition {
    fn new(
        kind: WindowTransitionKind,
        from_rect: Option<WindowRectDip>,
        to_rect: Option<WindowRectDip>,
    ) -> Self {
        let duration_sec = kind.duration_sec();
        match kind {
            WindowTransitionKind::Maximize => {
                let (s_sx, s_sy, s_tx, s_ty) = match (from_rect, to_rect) {
                    (Some(from), Some(to)) if from.is_valid() && to.is_valid() => {
                        let raw_sx = (from.w / to.w).clamp(0.88, 0.94);
                        let raw_sy = (from.h / to.h).clamp(0.88, 0.94);
                        let avg = (raw_sx + raw_sy) * 0.5;
                        let sx = raw_sx.clamp(avg - 0.0125, avg + 0.0125).clamp(0.88, 0.94);
                        let sy = raw_sy.clamp(avg - 0.0125, avg + 0.0125).clamp(0.88, 0.94);
                        let tx = ((from.center_x() - to.center_x()) * 0.22).clamp(-56.0, 56.0);
                        let ty = ((from.center_y() - to.center_y()) * 0.22).clamp(-40.0, 40.0);
                        (sx, sy, tx, ty)
                    }
                    _ => (0.91, 0.91, 0.0, 8.0),
                };
                Self {
                    kind,
                    elapsed_sec: 0.0,
                    duration_sec,
                    start_scale_x: s_sx,
                    start_scale_y: s_sy,
                    end_scale_x: 1.0,
                    end_scale_y: 1.0,
                    start_translate_x: s_tx,
                    start_translate_y: s_ty,
                    end_translate_x: 0.0,
                    end_translate_y: 0.0,
                    start_opacity: 1.0,
                    end_opacity: 1.0,
                }
            }
            WindowTransitionKind::RestoreFromMaximize => {
                let (s_sx, s_sy, s_tx, s_ty) = match (from_rect, to_rect) {
                    (Some(from), Some(to)) if from.is_valid() && to.is_valid() => {
                        let raw_sx = (from.w / to.w).clamp(1.035, 1.065);
                        let raw_sy = (from.h / to.h).clamp(1.035, 1.065);
                        let avg = (raw_sx + raw_sy) * 0.5;
                        let sx = raw_sx.clamp(avg - 0.01, avg + 0.01).clamp(1.035, 1.065);
                        let sy = raw_sy.clamp(avg - 0.01, avg + 0.01).clamp(1.035, 1.065);
                        let tx = ((from.center_x() - to.center_x()) * 0.08).clamp(-24.0, 24.0);
                        let ty = ((from.center_y() - to.center_y()) * 0.08).clamp(-20.0, 20.0);
                        (sx, sy, tx, ty)
                    }
                    _ => (1.045, 1.045, 0.0, -6.0),
                };
                Self {
                    kind,
                    elapsed_sec: 0.0,
                    duration_sec,
                    start_scale_x: s_sx,
                    start_scale_y: s_sy,
                    end_scale_x: 1.0,
                    end_scale_y: 1.0,
                    start_translate_x: s_tx,
                    start_translate_y: s_ty,
                    end_translate_x: 0.0,
                    end_translate_y: 0.0,
                    start_opacity: 1.0,
                    end_opacity: 1.0,
                }
            }
            WindowTransitionKind::Minimize => Self {
                kind,
                elapsed_sec: 0.0,
                duration_sec,
                start_scale_x: 1.0,
                start_scale_y: 1.0,
                end_scale_x: 0.88,
                end_scale_y: 0.88,
                start_translate_x: 0.0,
                start_translate_y: 0.0,
                end_translate_x: 0.0,
                end_translate_y: 36.0,
                start_opacity: 1.0,
                end_opacity: 0.0,
            },
            WindowTransitionKind::RestoreFromMinimize => Self {
                kind,
                elapsed_sec: 0.0,
                duration_sec,
                start_scale_x: 0.90,
                start_scale_y: 0.90,
                end_scale_x: 1.0,
                end_scale_y: 1.0,
                start_translate_x: 0.0,
                start_translate_y: 28.0,
                end_translate_x: 0.0,
                end_translate_y: 0.0,
                start_opacity: 0.0,
                end_opacity: 1.0,
            },
        }
    }

    #[inline]
    fn progress(&self) -> f32 {
        if self.duration_sec <= 1e-6 {
            1.0
        } else {
            (self.elapsed_sec / self.duration_sec).clamp(0.0, 1.0)
        }
    }

    fn sample(&self) -> WindowTransitionSample {
        let p = self.progress();
        if p >= 1.0 - 1e-5 {
            return WindowTransitionSample {
                scale_x: self.end_scale_x,
                scale_y: self.end_scale_y,
                translate_x: self.end_translate_x,
                translate_y: self.end_translate_y,
                opacity: self.end_opacity,
                done: true,
            };
        }
        let ease_geom = ease_out_cubic(p);
        let ease_alpha = match self.kind {
            WindowTransitionKind::Minimize => smoothstep(p),
            WindowTransitionKind::RestoreFromMinimize => ease_out_quad(p),
            WindowTransitionKind::Maximize | WindowTransitionKind::RestoreFromMaximize => ease_geom,
        };
        WindowTransitionSample {
            scale_x: lerp(self.start_scale_x, self.end_scale_x, ease_geom),
            scale_y: lerp(self.start_scale_y, self.end_scale_y, ease_geom),
            translate_x: lerp(self.start_translate_x, self.end_translate_x, ease_geom),
            translate_y: lerp(self.start_translate_y, self.end_translate_y, ease_geom),
            opacity: lerp(self.start_opacity, self.end_opacity, ease_alpha).clamp(0.0, 1.0),
            done: false,
        }
    }
}

/// Pure, unit-testable state machine governing all 4 DirectComposition window transitions,
/// deferred OS minimize commit, cancel-on-activate/close safety, and zero-overhead settle cleanup.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowTransitionState {
    active: Option<ActiveWindowTransition>,
    needs_dcomp_reset_at_rest: bool,
    pending_os_minimize: bool,
    holding_minimized_visual: bool,
}

impl WindowTransitionState {
    pub const fn new() -> Self {
        Self {
            active: None,
            needs_dcomp_reset_at_rest: false,
            pending_os_minimize: false,
            holding_minimized_visual: false,
        }
    }

    /// Returns `true` while any window transition animation is actively running.
    #[inline]
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Returns the currently active transition kind, if any.
    #[inline]
    pub fn active_kind(&self) -> Option<WindowTransitionKind> {
        self.active.map(|a| a.kind)
    }

    /// Returns `true` if the active transition matches `kind`.
    #[inline]
    pub fn is_kind(&self, kind: WindowTransitionKind) -> bool {
        self.active.is_some_and(|a| a.kind == kind)
    }

    /// Returns `true` while a deferred `Minimize` glide-out is running or waiting to issue `SW_MINIMIZE`.
    #[inline]
    pub fn is_minimizing(&self) -> bool {
        self.is_kind(WindowTransitionKind::Minimize)
            || self.pending_os_minimize
            || self.holding_minimized_visual
    }

    /// Returns `true` when the visual must hold `opacity = 0.0` until `ShowWindow(SW_MINIMIZE)` runs.
    #[inline]
    pub fn is_holding_minimized_visual(&self) -> bool {
        self.holding_minimized_visual
    }

    /// Returns `true` when the compositor must issue `SetTransform(None)` + `SetEffect(None)` + `Commit()`.
    #[inline]
    pub fn needs_dcomp_reset_at_rest(&self) -> bool {
        self.needs_dcomp_reset_at_rest
    }

    /// Consumes and clears the `needs_dcomp_reset_at_rest` flag once the compositor has reset & committed.
    #[inline]
    pub fn take_needs_dcomp_reset(&mut self) -> bool {
        std::mem::replace(&mut self.needs_dcomp_reset_at_rest, false)
    }

    /// Returns `true` when a deferred `Minimize` glide-out has reached `done` and `ShowWindow(SW_MINIMIZE)`
    /// must now be issued with the internal bypass guard.
    #[inline]
    pub fn has_pending_os_minimize(&self) -> bool {
        self.pending_os_minimize
    }

    /// Consumes the pending OS minimize trigger (returns `true` once).
    #[inline]
    pub fn take_pending_os_minimize(&mut self) -> bool {
        std::mem::replace(&mut self.pending_os_minimize, false)
    }

    /// Called right after `ShowWindow(hwnd, SW_MINIMIZE)` returns so DComp transform/effect can
    /// be cleared cleanly back to `(None, None)` for normal DWM taskbar thumbnails.
    pub fn finish_os_minimize_commit(&mut self) {
        self.active = None;
        self.pending_os_minimize = false;
        self.holding_minimized_visual = false;
        self.needs_dcomp_reset_at_rest = true;
    }

    /// Normalized `[0.0, 1.0]` progress (`1.0` when idle/settled), mirroring legacy `win_max_trans`.
    #[inline]
    pub fn compat_progress(&self) -> f32 {
        self.active.map(|a| a.progress()).unwrap_or(1.0)
    }

    /// Starts a transition of `kind`, or snaps immediately at rest if `reduce_motion == true`.
    pub fn start(
        &mut self,
        kind: WindowTransitionKind,
        from_rect: Option<WindowRectDip>,
        to_rect: Option<WindowRectDip>,
        reduce_motion: bool,
    ) -> WindowTransitionSample {
        self.pending_os_minimize = false;
        self.holding_minimized_visual = false;
        if reduce_motion {
            self.active = None;
            self.needs_dcomp_reset_at_rest = true;
            return WindowTransitionSample::IDENTITY;
        }
        let act = ActiveWindowTransition::new(kind, from_rect, to_rect);
        let sample = act.sample();
        self.active = Some(act);
        self.needs_dcomp_reset_at_rest = false;
        sample
    }

    /// Evaluates the current compositor sample without advancing time.
    /// Returns `Some(sample)` while active or while holding the final `opacity = 0.0` minimize frame.
    pub fn current_sample(&self) -> Option<WindowTransitionSample> {
        if let Some(act) = self.active {
            Some(act.sample())
        } else if self.holding_minimized_visual {
            Some(WindowTransitionSample {
                scale_x: 0.88,
                scale_y: 0.88,
                translate_x: 0.0,
                translate_y: 36.0,
                opacity: 0.0,
                done: true,
            })
        } else {
            None
        }
    }

    /// Advances the active transition by `dt_sec` seconds and returns the sampled transform/opacity.
    ///
    /// - When `reduce_motion == true`: immediately snaps to rest and marks `needs_dcomp_reset_at_rest`
    ///   (if a `Minimize` glide-out was mid-flight, commits `pending_os_minimize` immediately).
    /// - On normal settle: clears `active` and marks `needs_dcomp_reset_at_rest = true` (or arms
    ///   `pending_os_minimize + holding_minimized_visual` for `Minimize`).
    pub fn step(&mut self, dt_sec: f32, reduce_motion: bool) -> Option<WindowTransitionSample> {
        let Some(mut act) = self.active else {
            return self.current_sample();
        };
        if reduce_motion {
            self.active = None;
            if act.kind == WindowTransitionKind::Minimize {
                self.pending_os_minimize = true;
                self.holding_minimized_visual = false;
            }
            self.needs_dcomp_reset_at_rest = true;
            return Some(WindowTransitionSample::IDENTITY);
        }
        let dt = if dt_sec.is_finite() {
            dt_sec.max(0.0)
        } else {
            0.0
        };
        act.elapsed_sec = (act.elapsed_sec + dt).min(act.duration_sec);
        let sample = act.sample();
        if sample.done {
            self.active = None;
            if act.kind == WindowTransitionKind::Minimize {
                self.pending_os_minimize = true;
                self.holding_minimized_visual = true;
                self.needs_dcomp_reset_at_rest = false;
            } else {
                self.holding_minimized_visual = false;
                self.needs_dcomp_reset_at_rest = true;
            }
        } else {
            self.active = Some(act);
        }
        Some(sample)
    }

    /// Evaluates `WM_SYSCOMMAND(SC_MINIMIZE)` routing:
    /// - Immediately commits OS minimize (`CommitOsImmediately`) when `bypass_reentry`, already
    ///   minimized/hidden, non-DComp fallback, or `reduce_motion == true`.
    /// - Swallows duplicate `SC_MINIMIZE` while a minimize glide-out is already active.
    /// - Otherwise arms the ~155ms `Minimize` glide-out and returns `AnimateDeferred`.
    pub fn decide_syscommand_minimize(
        &mut self,
        bypass_reentry: bool,
        already_minimized_or_hidden: bool,
        dcomp_available: bool,
        reduce_motion: bool,
    ) -> MinimizeCommandDecision {
        if bypass_reentry || already_minimized_or_hidden || !dcomp_available || reduce_motion {
            self.active = None;
            self.pending_os_minimize = false;
            self.holding_minimized_visual = false;
            self.needs_dcomp_reset_at_rest = true;
            return MinimizeCommandDecision::CommitOsImmediately;
        }
        if self.is_minimizing() {
            return MinimizeCommandDecision::SwallowDuplicate;
        }
        let _ = self.start(WindowTransitionKind::Minimize, None, None, false);
        MinimizeCommandDecision::AnimateDeferred
    }

    /// Immediately cancels an in-flight or pending `Minimize` glide-out (e.g. on `WM_ACTIVATE` active,
    /// `WM_LBUTTONDOWN`, `WM_CLOSE`, `SC_RESTORE`, tray restore, or fullscreen/minimal toggle) and
    /// marks `needs_dcomp_reset_at_rest = true` so the window snaps back to identity/1.0 opacity.
    pub fn cancel_pending_minimize(&mut self) -> bool {
        if self.is_minimizing() {
            self.active = None;
            self.pending_os_minimize = false;
            self.holding_minimized_visual = false;
            self.needs_dcomp_reset_at_rest = true;
            true
        } else {
            false
        }
    }

    /// Cancels ANY active transition or pending minimize and flags DComp reset to identity/1.0.
    pub fn cancel_all(&mut self) -> bool {
        let had_any =
            self.active.is_some() || self.pending_os_minimize || self.holding_minimized_visual;
        self.active = None;
        self.pending_os_minimize = false;
        self.holding_minimized_visual = false;
        if had_any {
            self.needs_dcomp_reset_at_rest = true;
        }
        had_any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syscommand_masking_handles_low_4_bit_metadata() {
        // Windows packs internal hit-test/origin bits into the low 4 bits of WM_SYSCOMMAND wParam!
        for low_bits in 0..=0x000Fusize {
            assert!(is_syscommand_minimize(SC_MINIMIZE_CMD | low_bits));
            assert!(!is_syscommand_maximize(SC_MINIMIZE_CMD | low_bits));
            assert!(!is_syscommand_restore(SC_MINIMIZE_CMD | low_bits));
            assert!(!is_syscommand_close(SC_MINIMIZE_CMD | low_bits));

            assert!(is_syscommand_maximize(SC_MAXIMIZE_CMD | low_bits));
            assert!(!is_syscommand_minimize(SC_MAXIMIZE_CMD | low_bits));

            assert!(is_syscommand_restore(SC_RESTORE_CMD | low_bits));
            assert!(!is_syscommand_minimize(SC_RESTORE_CMD | low_bits));

            assert!(is_syscommand_close(SC_CLOSE_CMD | low_bits));
            assert!(!is_syscommand_minimize(SC_CLOSE_CMD | low_bits));
        }
        // Unrelated command codes must never false-trigger minimize
        assert!(!is_syscommand_minimize(0xF010)); // SC_MOVE
        assert!(!is_syscommand_minimize(0xF000)); // SC_SIZE
        assert!(!is_syscommand_minimize(0x0000));
    }

    #[test]
    fn all_four_transitions_have_monotonic_curves_boundaries_and_settle_cleanup() {
        let from_normal = Some(WindowRectDip::new(80.0, 90.0, 1100.0, 700.0));
        let to_max = Some(WindowRectDip::new(0.0, 0.0, 1920.0, 1040.0));

        // 1. Maximize: 220..=260ms, scale monotonically increases <1.0 -> 1.0, zero overshoot, opacity == 1.0
        let max_dur = WindowTransitionKind::Maximize.duration_sec();
        assert!((0.220..=0.260).contains(&max_dur));
        let mut st = WindowTransitionState::new();
        let s0 = st.start(WindowTransitionKind::Maximize, from_normal, to_max, false);
        assert!(!s0.done);
        assert!(s0.scale_x >= 0.88 && s0.scale_x <= 0.94);
        assert!(s0.scale_y >= 0.88 && s0.scale_y <= 0.94);
        assert!((s0.scale_x - s0.scale_y).abs() <= 0.026);
        assert!(s0.translate_x < 0.0, "left-of-center window starts shifted left");
        assert_eq!(s0.opacity, 1.0);
        assert!(!st.needs_dcomp_reset_at_rest());

        let mut prev = s0;
        for _ in 0..24 {
            if let Some(cur) = st.step(max_dur / 20.0, false) {
                assert!(cur.scale_x >= prev.scale_x - 1e-6 && cur.scale_x <= 1.0 + 1e-6);
                assert!(cur.scale_y >= prev.scale_y - 1e-6 && cur.scale_y <= 1.0 + 1e-6);
                assert!(cur.translate_x >= prev.translate_x - 1e-5 && cur.translate_x <= 1e-5);
                assert_eq!(cur.opacity, 1.0);
                prev = cur;
            }
        }
        assert!(prev.done && prev.is_identity());
        assert!(!st.is_active());
        assert!(st.needs_dcomp_reset_at_rest());
        assert!(st.take_needs_dcomp_reset());
        assert!(!st.needs_dcomp_reset_at_rest());

        // 2. RestoreFromMaximize: 220..=260ms, scale monotonically decreases >1.0 -> 1.0, zero undershoot
        let unmax_dur = WindowTransitionKind::RestoreFromMaximize.duration_sec();
        assert!((0.220..=0.260).contains(&unmax_dur));
        let s0 = st.start(WindowTransitionKind::RestoreFromMaximize, to_max, from_normal, false);
        assert!(!s0.done);
        assert!(s0.scale_x >= 1.035 && s0.scale_x <= 1.065);
        assert!(s0.scale_y >= 1.035 && s0.scale_y <= 1.065);
        assert_eq!(s0.opacity, 1.0);

        let mut prev = s0;
        for _ in 0..24 {
            if let Some(cur) = st.step(unmax_dur / 20.0, false) {
                assert!(cur.scale_x <= prev.scale_x + 1e-6 && cur.scale_x >= 1.0 - 1e-6);
                assert!(cur.scale_y <= prev.scale_y + 1e-6 && cur.scale_y >= 1.0 - 1e-6);
                assert_eq!(cur.opacity, 1.0);
                prev = cur;
            }
        }
        assert!(prev.done && prev.is_identity());
        assert!(!st.is_active());
        assert!(st.take_needs_dcomp_reset());

        // 3. Minimize: 140..=170ms, scale 1.0 -> 0.88, translate_y 0 -> +36 DIP, opacity 1.0 -> 0.0
        let min_dur = WindowTransitionKind::Minimize.duration_sec();
        assert!((0.140..=0.170).contains(&min_dur));
        let s0 = st.start(WindowTransitionKind::Minimize, None, None, false);
        assert!(!s0.done);
        assert_eq!(s0.scale_x, 1.0);
        assert_eq!(s0.translate_y, 0.0);
        assert_eq!(s0.opacity, 1.0);

        let mut prev = s0;
        for _ in 0..20 {
            if let Some(cur) = st.step(min_dur / 16.0, false) {
                assert!(cur.scale_x <= prev.scale_x + 1e-6 && cur.scale_x >= 0.88 - 1e-5);
                assert!(cur.scale_y <= prev.scale_y + 1e-6 && cur.scale_y >= 0.88 - 1e-5);
                assert!(cur.translate_y >= prev.translate_y - 1e-5 && cur.translate_y <= 36.0 + 1e-4);
                assert!(cur.opacity <= prev.opacity + 1e-6 && cur.opacity >= -1e-6);
                prev = cur;
            }
        }
        assert!(prev.done);
        assert!((prev.scale_x - 0.88).abs() < 1e-4);
        assert!((prev.translate_y - 36.0).abs() < 1e-3);
        assert!(prev.opacity.abs() < 1e-4);
        assert!(st.has_pending_os_minimize());
        assert!(st.is_holding_minimized_visual());
        assert!(st.take_pending_os_minimize());
        assert!(!st.take_pending_os_minimize());
        st.finish_os_minimize_commit();
        assert!(!st.is_holding_minimized_visual());
        assert!(st.take_needs_dcomp_reset());

        // 4. RestoreFromMinimize: 180..=220ms, scale 0.90 -> 1.0, translate_y +28 -> 0 DIP, opacity 0.0 -> 1.0
        let res_dur = WindowTransitionKind::RestoreFromMinimize.duration_sec();
        assert!((0.180..=0.220).contains(&res_dur));
        let s0 = st.start(WindowTransitionKind::RestoreFromMinimize, None, None, false);
        assert!(!s0.done);
        assert!((s0.scale_x - 0.90).abs() < 1e-4);
        assert!((s0.translate_y - 28.0).abs() < 1e-3);
        assert_eq!(s0.opacity, 0.0, "frame 0 must start at opacity 0.0 for zero 1-frame flash");

        let mut prev = s0;
        for _ in 0..22 {
            if let Some(cur) = st.step(res_dur / 18.0, false) {
                assert!(cur.scale_x >= prev.scale_x - 1e-6 && cur.scale_x <= 1.0 + 1e-6);
                assert!(cur.scale_y >= prev.scale_y - 1e-6 && cur.scale_y <= 1.0 + 1e-6);
                assert!(cur.translate_y <= prev.translate_y + 1e-5 && cur.translate_y >= -1e-4);
                assert!(cur.opacity >= prev.opacity - 1e-6 && cur.opacity <= 1.0 + 1e-6);
                prev = cur;
            }
        }
        assert!(prev.done && prev.is_identity());
        assert!(!st.is_active());
        assert!(st.take_needs_dcomp_reset());
    }

    #[test]
    fn deferred_minimize_reentry_guard_duplicate_swallow_and_cancel_safety() {
        let mut st = WindowTransitionState::new();

        // Normal SC_MINIMIZE starts deferred animation
        assert_eq!(
            st.decide_syscommand_minimize(false, false, true, false),
            MinimizeCommandDecision::AnimateDeferred
        );
        assert!(st.is_minimizing());
        assert!(st.is_active());

        // Advance mid-flight (~75ms)
        let mid = st.step(0.075, false).expect("mid minimize sample");
        assert!(!mid.done);
        assert!(mid.scale_x < 1.0 && mid.scale_x > 0.88);
        assert!(mid.translate_y > 0.0 && mid.translate_y < 36.0);
        assert!(mid.opacity > 0.0 && mid.opacity < 1.0);

        // Duplicate SC_MINIMIZE while gliding out must be swallowed without restarting timer
        assert_eq!(
            st.decide_syscommand_minimize(false, false, true, false),
            MinimizeCommandDecision::SwallowDuplicate
        );
        let after_dup = st.current_sample().expect("still active");
        assert!((after_dup.opacity - mid.opacity).abs() < 1e-5);

        // Cancel-on-activate / click / close safety: aborts immediately & schedules DComp reset
        assert!(st.cancel_pending_minimize());
        assert!(!st.is_active());
        assert!(!st.is_minimizing());
        assert!(!st.has_pending_os_minimize());
        assert!(!st.is_holding_minimized_visual());
        assert!(st.take_needs_dcomp_reset());

        // Cancelling again when not minimizing is a clean no-op
        assert!(!st.cancel_pending_minimize());

        // Re-entry bypass flag commits immediately and never loops
        assert_eq!(
            st.decide_syscommand_minimize(true, false, true, false),
            MinimizeCommandDecision::CommitOsImmediately
        );
        assert!(!st.is_active());
        assert!(st.take_needs_dcomp_reset());

        // Already iconic/hidden or non-DComp fallback commits immediately
        assert_eq!(
            st.decide_syscommand_minimize(false, true, true, false),
            MinimizeCommandDecision::CommitOsImmediately
        );
        assert_eq!(
            st.decide_syscommand_minimize(false, false, false, false),
            MinimizeCommandDecision::CommitOsImmediately
        );
    }

    #[test]
    fn reduce_motion_snaps_all_four_transitions_and_commits_minimize_immediately() {
        let mut st = WindowTransitionState::new();
        for kind in [
            WindowTransitionKind::Maximize,
            WindowTransitionKind::RestoreFromMaximize,
            WindowTransitionKind::Minimize,
            WindowTransitionKind::RestoreFromMinimize,
        ] {
            let sample = st.start(kind, None, None, true);
            assert_eq!(sample, WindowTransitionSample::IDENTITY);
            assert!(!st.is_active());
            assert!(st.take_needs_dcomp_reset());
        }

        // WM_SYSCOMMAND(SC_MINIMIZE) under reduce_motion commits immediately with NO 155ms deferral
        assert_eq!(
            st.decide_syscommand_minimize(false, false, true, true),
            MinimizeCommandDecision::CommitOsImmediately
        );
        assert!(!st.is_active());
        assert!(!st.has_pending_os_minimize());
        assert!(st.take_needs_dcomp_reset());

        // Enabling reduce_motion mid-flight snaps immediately & triggers reset
        let _ = st.start(WindowTransitionKind::Maximize, None, None, false);
        assert!(st.is_active());
        let snapped = st.step(0.016, true).expect("snapped sample");
        assert_eq!(snapped, WindowTransitionSample::IDENTITY);
        assert!(!st.is_active());
        assert!(st.take_needs_dcomp_reset());
    }

    #[test]
    fn affine_2d_transform_matches_between_dip_and_scaled_physical_pixels() {
        let sample = WindowTransitionSample {
            scale_x: 0.90,
            scale_y: 0.92,
            translate_x: -14.0,
            translate_y: 28.0,
            opacity: 0.65,
            done: false,
        };
        let dpi = 1.5f32;
        let lw = 1280.0f32;
        let lh = 820.0f32;
        let m_dip = sample.to_affine_2d(lw, lh, 1.0);
        let m_px = sample.to_affine_2d(lw * dpi, lh * dpi, dpi);
        assert!((m_dip[0] - m_px[0]).abs() < 1e-5);
        assert!((m_dip[3] - m_px[3]).abs() < 1e-5);
        assert!((m_dip[4] * dpi - m_px[4]).abs() < 1e-3);
        assert!((m_dip[5] * dpi - m_px[5]).abs() < 1e-3);
    }
}

