//! Glyphs of the playback controls that move between two states.
use super::*;

/// Loudspeaker outline, in units of half the icon size.
pub(in crate::d2d_renderer) const SPEAKER_BODY: [(f32, f32); 6] = [
    (-0.64, -0.24),
    (-0.32, -0.24),
    (0.06, -0.58),
    (0.06, 0.58),
    (-0.32, 0.24),
    (-0.64, 0.24),
];
/// Half the width of one arrow of the skip glyphs.
const SKIP_ARROW_HALF_W: f32 = 0.37;
/// Volume from which each of the three sound waves lights up.
const SPEAKER_WAVE_FROM: [f32; 3] = [0.005, 0.34, 0.67];

pub(in crate::d2d_renderer) fn skip_arrow(forward: bool) -> [(f32, f32); 3] {
    let d = if forward { 1.0 } else { -1.0 };
    [
        (-SKIP_ARROW_HALF_W * d, -0.52),
        (SKIP_ARROW_HALF_W * d, 0.0),
        (-SKIP_ARROW_HALF_W * d, 0.52),
    ]
}

/// `(centre x, scale)` of the three arrows of a "next" glyph on its way from rest (`t = 0`) to
/// rest (`t = 1`): one grows in at the back, one moves up to the front, one shrinks into its tip.
fn skip_arrows_at(t: f32) -> [(f32, f32); 3] {
    let w = SKIP_ARROW_HALF_W;
    [
        (-0.72 + w * t, t),
        (-0.35 + 2.0 * w * t, 1.0),
        (0.76 - w * (1.0 - t), 1.0 - t),
    ]
}

/// The part of the loudspeaker on one side of the mute slash, with a gap along it.
pub(in crate::d2d_renderer) fn speaker_beside_slash(above: bool) -> Vec<(f32, f32)> {
    const GAP: f32 = 0.19;
    let side = if above { 1.0 } else { -1.0 };
    let dist = |p: (f32, f32)| side * (p.0 - p.1) * std::f32::consts::FRAC_1_SQRT_2 - GAP;
    let mut out = Vec::with_capacity(8);
    for (i, &a) in SPEAKER_BODY.iter().enumerate() {
        let b = SPEAKER_BODY[(i + 1) % SPEAKER_BODY.len()];
        let (da, db) = (dist(a), dist(b));
        if da >= 0.0 {
            out.push(a);
        }
        if (da >= 0.0) != (db >= 0.0) {
            let k = da / (da - db);
            out.push((a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k));
        }
    }
    out
}

impl D2DRenderer {
    /// Runs `paint` once more in black below bright glyphs on live glass, like `draw_icon`.
    fn with_glyph_shadow(&self, rect: RectF, color: Color, paint: impl Fn(f32, Color)) {
        if color.a > 0.45
            && (color.r + color.g + color.b) > 1.75
            && self.is_point_on_live_glass(rect.center_x(), rect.center_y())
        {
            paint(1.0, Color::rgba(0, 0, 0, 0.45 * color.a));
        }
        paint(0.0, color);
    }

    /// Previous / next glyph whose arrows run through once as `t` goes from 0 to 1.
    pub fn draw_skip_icon(&self, rect: RectF, color: Color, forward: bool, t: f32, scale: f32) {
        if t <= 0.0 || t >= 1.0 {
            let icon = if forward { SfIcon::Next } else { SfIcon::Prev };
            self.draw_icon_transformed(icon, rect, color, 0.0, scale);
            return;
        }
        let s = rect.w.min(rect.h) * 0.5 * scale;
        let dir = if forward { 1.0 } else { -1.0 };
        self.with_glyph_shadow(rect, color, |dy, c| {
            for (x, k) in skip_arrows_at(t) {
                self.fill_cached_icon_geom(
                    IconGeomKind::SkipArrow(forward),
                    rect.center_x() + dir * x * s,
                    rect.center_y() + dy,
                    s * k,
                    c,
                );
            }
        });
    }

    /// Crossfades and scales between the play (`pause_t = 0`) and pause (`pause_t = 1`) glyphs.
    pub fn draw_play_pause_icon(&self, rect: RectF, color: Color, pause_t: f32, scale: f32) {
        let p = pause_t.clamp(0.0, 1.0);
        for (icon, a) in [(SfIcon::Play, 1.0 - p), (SfIcon::Pause, p)] {
            if a > 0.0 {
                self.draw_icon_transformed(
                    icon,
                    rect,
                    color.with_alpha(color.a * a),
                    0.0,
                    scale * (0.55 + 0.45 * a),
                );
            }
        }
    }

    /// Loudspeaker with three waves that light up with the volume; `mute_t = 1` strikes it out.
    pub fn draw_speaker_icon(&self, rect: RectF, color: Color, volume: f32, mute_t: f32) {
        let (cx, cy) = (rect.center_x(), rect.center_y());
        let s = rect.w.min(rect.h) * 0.5;
        let sw = (s * 0.15).clamp(1.2, 2.0);
        let m = mute_t.clamp(0.0, 1.0);
        self.with_glyph_shadow(rect, color, |dy, c| {
            let cy = cy + dy;
            let open = c.with_alpha(c.a * (1.0 - m));
            let cut = c.with_alpha(c.a * m);
            self.fill_cached_icon_geom(IconGeomKind::SpeakerBodyFill, cx, cy, s, open);
            for (from, radius) in SPEAKER_WAVE_FROM.into_iter().zip([0.32f32, 0.58, 0.84]) {
                let lit = ((volume - from) / 0.05).clamp(0.0, 1.0);
                // The cached arc has radius 0.42 around x = 0.16.
                let k = s * radius / 0.42;
                self.stroke_cached_icon_geom(
                    IconGeomKind::SpeakerWaveStroke,
                    cx - 0.08 * s - 0.16 * k,
                    cy,
                    k,
                    open.with_alpha(open.a * (0.26 + 0.74 * lit)),
                    sw,
                );
            }
            self.fill_cached_icon_geom(IconGeomKind::SpeakerCutFill, cx, cy, s, cut);
            if cut.a > 0.001 {
                let d = s * 0.64;
                self.draw_line(cx - d, cy - d, cx + d, cy + d, cut, sw);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_arrows_start_and_end_as_the_resting_glyph_and_never_overlap() {
        let edges = |t: f32| {
            skip_arrows_at(t).map(|(x, k)| (x - SKIP_ARROW_HALF_W * k, x + SKIP_ARROW_HALF_W * k))
        };
        for step in 0..=20 {
            let e = edges(step as f32 / 20.0);
            assert!((e[0].1 - e[1].0).abs() < 1e-4 && (e[1].1 - e[2].0).abs() < 1e-4, "{e:?}");
            assert!((e[0].0 + 0.72).abs() < 1e-4 && (e[2].1 - 0.76).abs() < 1e-4, "{e:?}");
        }
        assert_eq!(skip_arrows_at(0.0)[0].1, 0.0);
        assert_eq!(skip_arrows_at(1.0)[2].1, 0.0);
    }

    #[test]
    fn the_mute_slash_leaves_a_gap_on_both_sides() {
        for (above, sign) in [(true, 1.0), (false, -1.0)] {
            let part = speaker_beside_slash(above);
            assert!(part.len() >= 3);
            for (x, y) in part {
                assert!(sign * (x - y) * std::f32::consts::FRAC_1_SQRT_2 >= 0.189, "{x} {y}");
            }
        }
    }
}
