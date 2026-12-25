//! Small animated pieces shared by the Bilibili pages: eased values, the player's buttons and seek
//! bar, switches and segmented rows.

use super::page_bili_home::{
    bili_pill_bg, bili_pill_hover, bili_pink_text, bili_text_primary, bili_text_secondary,
    format_bili_duration, BILI_BLUE, BILI_PINK,
};
use super::*;
use crate::bili_sponsorblock::SponsorSegment;
use crate::i18n::ui_label;
use std::borrow::Cow;

/// Speed of the exponential ease, per second. Lands in about a quarter of a second.
const SLIDE_RATE: f32 = 17.0;
/// Text and icons on the video.
pub(in crate::app_ui) const HUD_FG: Color = Color::rgb(245, 246, 250);

/// Distance a value may be from its target and still count as arrived.
pub(in crate::app_ui) mod land {
    /// For 0..1 values and list positions.
    pub const UNIT: f32 = 0.004;
    /// For lengths in DIP.
    pub const DIP: f32 = 0.3;
}

/// Menu labels in the text tables end in a small triangle; the buttons draw their own chevron.
pub(in crate::app_ui) fn without_menu_mark(label: &str) -> Cow<'_, str> {
    match ui_label(label) {
        Cow::Borrowed(s) => Cow::Borrowed(s.trim_end_matches(['▾', '▴']).trim_end()),
        Cow::Owned(s) => Cow::Owned(s.trim_end_matches(['▾', '▴']).trim_end().to_string()),
    }
}

/// Room between the text and the ends of a pill, and for the chevron of a menu pill.
const PILL_PAD: f32 = 22.0;
const PILL_CHEVRON: f32 = 11.0;

/// Width of a pill on the video for `label`, which is already in the interface language.
pub(in crate::app_ui) fn hud_pill_width(
    r: &mut D2DRenderer,
    label: &str,
    size: f32,
    menu: bool,
    min_w: f32,
) -> f32 {
    let extra = if menu { PILL_CHEVRON } else { 0.0 };
    (r.measure_single_line_text_width(label, size, 600).ceil() + PILL_PAD + extra).max(min_w)
}

/// Look of a pill on the video.
#[derive(Clone, Copy, Default)]
pub(in crate::app_ui) struct HudPill {
    /// Coloured when the button stands for something that is on.
    pub tint: Option<Color>,
    /// For a button that opens a menu: whether the menu is open.
    pub menu: Option<bool>,
}

/// Height of the small rounded entries in a player menu, and from one line of them to the next.
pub(in crate::app_ui) const CHIP_H: f32 = 24.0;
pub(in crate::app_ui) const CHIP_PITCH: f32 = 30.0;
const CHIP_GAP: f32 = 6.0;

/// Width of a chip for `label`, which is already in the interface language.
pub(in crate::app_ui) fn hud_chip_width(r: &mut D2DRenderer, label: &str, dot: bool) -> f32 {
    r.measure_single_line_text_width(label, 10.8, 600).ceil() + if dot { 29.0 } else { 18.0 }
}

/// Shares `room` equally, unless a label needs more than its part.
pub(in crate::app_ui) fn choice_widths<const N: usize>(room: f32, need: [f32; N]) -> [f32; N] {
    if need.iter().all(|&w| w <= room / N as f32) {
        return [room / N as f32; N];
    }
    let spare = (room - need.iter().sum::<f32>()) / N as f32;
    need.map(|w| w + spare)
}

/// Places chips in lines no wider than `row_w`: the offset from the left and the line of each.
pub(in crate::app_ui) fn wrap_chips(
    widths: impl Iterator<Item = f32>,
    row_w: f32,
) -> Vec<(f32, usize)> {
    let (mut x, mut line) = (0.0f32, 0usize);
    widths
        .map(|w| {
            if x > 0.0 && x + w > row_w + 0.5 {
                x = 0.0;
                line += 1;
            }
            let at = (x, line);
            x += w + CHIP_GAP;
            at
        })
        .collect()
}

/// Paints colored SponsorBlock segment markers over a seek bar rail before the playhead fill/thumb.
fn draw_bili_sponsor_bar_markers(
    r: &mut D2DRenderer,
    pb: RectF,
    duration_sec: f64,
    segments: &[SponsorSegment],
    settings: &AppSettings,
    alpha: f32,
) {
    if !settings.bili_sponsorblock_enabled
        || duration_sec <= 0.5
        || segments.is_empty()
        || alpha <= 0.02
    {
        return;
    }
    let rad = (pb.h * 0.5).max(1.0);
    for seg in segments {
        if !settings.bili_sponsorblock_category_enabled(seg.category) {
            continue;
        }
        let s_frac = (seg.start_sec / duration_sec).clamp(0.0, 1.0) as f32;
        let e_frac = (seg.end_sec / duration_sec).clamp(s_frac as f64, 1.0) as f32;
        let sx = pb.x + pb.w * s_frac;
        let sw = (pb.w * (e_frac - s_frac)).max(2.5).min((pb.right() - sx).max(0.0));
        if sw >= 1.5 {
            r.fill_rounded_rect(
                RectF::new(sx, pb.y, sw, pb.h),
                rad,
                seg.category.bar_color().with_alpha(0.92 * alpha),
            );
        }
    }
}

impl AppUi {
    /// Eases the value kept under `key` towards `target`. The first call starts at the target, so
    /// nothing moves when a page opens. Reports itself while it moves.
    pub(in crate::app_ui) fn eval_bili_slide(&mut self, key: u64, target: f32, land_at: f32) -> f32 {
        let speed = clamp_animation_speed(self.settings.animation_speed);
        let dt = (self.frame_dt * speed).clamp(0.001, 0.1);
        let reduce_motion = self.settings.reduce_motion;
        let value = self.seg_slide_anims.entry(key).or_insert(target);
        if *value == target {
            return target;
        }
        if reduce_motion || (*value - target).abs() <= land_at {
            *value = target;
        } else {
            *value += (target - *value) * (1.0 - (-SLIDE_RATE * dt).exp());
        }
        let now = *value;
        // Also asked for on the landing frame: glass over the page still shows the one before.
        if !reduce_motion {
            self.has_settling_toggle = true;
        }
        self.bili_home.motion_seq = self.bili_home.motion_seq.wrapping_add(1);
        now
    }

    /// 0 while `shown` is false, then eases to 1. Brings content in where a placeholder stood.
    pub(in crate::app_ui) fn eval_bili_reveal(&mut self, key: u64, shown: bool) -> f32 {
        if !shown {
            self.seg_slide_anims.insert(key, 0.0);
            return 0.0;
        }
        self.eval_bili_slide(key, 1.0, 0.01)
    }

    /// Round icon button on the video; `open` is the colour while its menu is open.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_bili_hud_button(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        key: &str,
        icon: SfIcon,
        icon_inset: f32,
        open: Option<Color>,
        action: UiAction,
    ) {
        let hit = rect.inset(-2.0, -2.0);
        let hov = hit.contains(self.mouse_pos.0, self.mouse_pos.1);
        let t = self.eval_hover_alpha(fnv1a_hover_key("bv_hud", key), hov || open.is_some());
        if t > 0.005 {
            let bg = match open {
                Some(tint) => tint.with_alpha(0.36 * t),
                None => Color::rgba(255, 255, 255, 0.16 * t),
            };
            r.fill_circle(rect.center_x(), rect.center_y(), rect.w * 0.5, bg);
        }
        let inset = icon_inset + if hov && self.mouse_down { 1.2 } else { 0.0 };
        r.draw_icon(icon, rect.inset(inset, inset), HUD_FG);
        self.hit_regions.push(HitRegion { rect: hit, action });
    }

    /// Previous, play or pause, and next. Returns the right edge.
    pub(in crate::app_ui) fn draw_bili_transport(
        &mut self,
        r: &mut D2DRenderer,
        x: f32,
        cy: f32,
        side: f32,
        play: f32,
        icon_inset: f32,
        is_playing: bool,
    ) -> f32 {
        let prev_r = RectF::new(x, cy - side * 0.5, side, side);
        let play_r = RectF::new(prev_r.right() + 6.0, cy - play * 0.5, play, play);
        let next_r = RectF::new(play_r.right() + 6.0, cy - side * 0.5, side, side);
        self.draw_bili_hud_button(r, prev_r, "prev", SfIcon::Prev, icon_inset, None, UiAction::PrevTrack);
        self.draw_bili_hud_button(r, next_r, "next", SfIcon::Next, icon_inset, None, UiAction::NextTrack);

        // The two glyphs change places by fading and growing.
        let hit = play_r.inset(-2.0, -2.0);
        let hov = hit.contains(self.mouse_pos.0, self.mouse_pos.1);
        let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bv_hud", "play"), hov);
        if hov_t > 0.005 {
            r.fill_circle(play_r.center_x(), cy, play * 0.5, Color::rgba(255, 255, 255, 0.16 * hov_t));
        }
        let target = if is_playing { 1.0 } else { 0.0 };
        let t = self.eval_bili_slide(fnv1a_hover_key("bv_hud", "play_glyph"), target, 0.01);
        let press = if hov && self.mouse_down { 0.90 } else { 1.0 };
        for (icon, shown) in [(SfIcon::Play, 1.0 - t), (SfIcon::Pause, t)] {
            if shown <= 0.02 {
                continue;
            }
            let half = (play * 0.5 - icon_inset) * (0.72 + 0.28 * shown) * press;
            r.draw_icon(
                icon,
                RectF::new(play_r.center_x() - half, cy - half, half * 2.0, half * 2.0),
                HUD_FG.with_alpha(shown),
            );
        }
        self.hit_regions.push(HitRegion { rect: hit, action: UiAction::TogglePlayPause });
        next_r.right()
    }

    /// Text button on the video. `label` is already in the interface language.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_bili_hud_pill(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        key: &str,
        label: &str,
        size: f32,
        look: HudPill,
        action: UiAction,
    ) {
        let hit = rect.inset(-1.0, -2.0);
        let hov = hit.contains(self.mouse_pos.0, self.mouse_pos.1);
        let open = look.menu.unwrap_or(false);
        let t = self.eval_hover_alpha(fnv1a_hover_key("bv_pill", key), hov || open);
        let on = if look.tint.is_some() || open { 1.0 } else { 0.0 };
        let on_t = self.eval_bili_slide(fnv1a_hover_key("bv_pill_on", key), on, 0.01);
        let tint = look.tint.unwrap_or(BILI_PINK);
        let bg = Color::rgba(255, 255, 255, 0.12 + 0.10 * t)
            .lerp(tint.with_alpha(0.30 + 0.12 * t), on_t);
        r.fill_rounded_rect(rect, rect.h * 0.5, bg);
        let mut text_r = rect;
        if look.menu.is_some() {
            text_r.w -= PILL_CHEVRON;
            text_r.x += 1.0;
            // Points down, and up towards the menu while it is open.
            let open_t = self.eval_bili_slide(
                fnv1a_hover_key("bv_pill_chev", key),
                if open { 1.0 } else { 0.0 },
                0.01,
            );
            let (cx, cy) = (rect.right() - 13.0, rect.center_y());
            let dy = 1.6 * (1.0 - 2.0 * open_t);
            let col = HUD_FG.with_alpha(0.72);
            r.draw_line(cx - 3.0, cy - dy, cx, cy + dy, col, 1.4);
            r.draw_line(cx, cy + dy, cx + 3.0, cy - dy, col, 1.4);
        }
        r.draw_text_raw(label, text_r, size, 600, HUD_FG, TextAlign::Center, true, false);
        self.hit_regions.push(HitRegion { rect: hit, action });
    }

    /// Seek bar of the player. It thickens under the pointer and while dragged, and shows the time
    /// at the pointer in a small bubble that stays within `bounds`.
    pub(in crate::app_ui) fn draw_bili_seek_bar(
        &mut self,
        r: &mut D2DRenderer,
        rest: RectF,
        bounds: RectF,
    ) {
        let duration = self.smtc.duration_sec;
        if duration <= 0.5 {
            r.fill_rounded_rect(rest, rest.h * 0.5, Color::rgba(255, 255, 255, 0.24));
            return;
        }
        let (mx, my) = self.mouse_pos;
        let hit = RectF::new(rest.x - 6.0, rest.center_y() - 14.0, rest.w + 12.0, 21.0);
        let dragging = matches!(self.active_drag, Some(ActiveDrag::MiniPlayerSeek(_)));
        let over = self.bili_video_stage.active_popover.is_none() && hit.contains(mx, my);
        let t = self.eval_hover_alpha(fnv1a_hover_key("bv_hud", "seek"), over || dragging);

        let h = rest.h + 2.6 * t;
        let bar = RectF::new(rest.x, rest.center_y() - h * 0.5, rest.w, h);
        let rad = h * 0.5;
        r.fill_rounded_rect(bar, rad, Color::rgba(255, 255, 255, 0.24 + 0.08 * t));
        let at_x = mx.clamp(bar.x, bar.right());
        if t > 0.01 && !dragging && over {
            let ahead = RectF::new(bar.x, bar.y, at_x - bar.x, bar.h);
            if ahead.w > bar.h {
                r.fill_rounded_rect(ahead, rad, Color::rgba(255, 255, 255, 0.22 * t));
            }
        }
        draw_bili_sponsor_bar_markers(
            r,
            bar,
            duration,
            &self.bili_video_stage.sponsor_segments,
            &self.settings,
            1.0,
        );
        let played = (self.smtc.position_sec / duration).clamp(0.0, 1.0) as f32;
        let fill_w = bar.w * played;
        if fill_w > 0.5 {
            r.fill_rounded_rect(RectF::new(bar.x, bar.y, fill_w.max(bar.h), bar.h), rad, BILI_PINK);
        }
        let knob = 4.5 + 2.2 * t;
        let knob_x = bar.x + fill_w;
        r.fill_circle(knob_x, bar.center_y() + 0.5, knob + 0.8, Color::rgba(0, 0, 0, 0.22));
        r.fill_circle(knob_x, bar.center_y(), knob, Color::rgb(255, 255, 255));

        if t > 0.02 && (over || dragging) {
            let sec = if dragging {
                self.smtc.position_sec
            } else {
                duration * ((at_x - bar.x) / bar.w.max(1.0)) as f64
            };
            let tip_x = if dragging { knob_x } else { at_x };
            let text = format_bili_duration(sec);
            let tw = r.measure_single_line_text_width(&text, 11.6, 600).ceil() + 18.0;
            let min_x = bounds.x + 8.0;
            let tip = RectF::new(
                (tip_x - tw * 0.5).clamp(min_x, (bounds.right() - tw - 8.0).max(min_x)),
                bar.y - 31.0 + 3.0 * (1.0 - t),
                tw,
                22.0,
            );
            r.fill_rounded_rect(tip, 7.0, Color::rgba(14, 16, 22, 0.88 * t));
            r.stroke_rounded_rect(tip, 7.0, Color::rgba(255, 255, 255, 0.14 * t), 0.7);
            r.draw_mono_text(&text, tip, 11.6, 600, HUD_FG.with_alpha(t), TextAlign::Center, true);
        }
        self.hit_regions.push(HitRegion {
            rect: hit,
            action: UiAction::ScrubMiniPlayerSeek(rest),
        });
    }

    /// Rounded button of the video page around the player. `label` is already in the interface
    /// language; `clip` is the scrolling column it lies in.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_bili_page_pill(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        clip: RectF,
        key: &str,
        icon: Option<SfIcon>,
        label: &str,
        size: f32,
        on: bool,
        action: UiAction,
    ) {
        let is_light = Theme::is_light();
        let hit = intersect_rect(rect.inset(0.0, -2.0), clip);
        let hov = hit.is_some_and(|h| h.contains(self.mouse_pos.0, self.mouse_pos.1));
        let t = self.eval_hover_alpha(fnv1a_hover_key("bv_page", key), hov);
        let on_t = self.eval_bili_slide(
            fnv1a_hover_key("bv_page_on", key),
            if on { 1.0 } else { 0.0 },
            0.01,
        );
        let bg = bili_pill_bg(is_light)
            .lerp(bili_pill_hover(is_light), t)
            .lerp(BILI_PINK.with_alpha(if is_light { 0.14 } else { 0.22 } + 0.08 * t), on_t);
        let fg = bili_text_secondary(is_light)
            .lerp(bili_text_primary(is_light), 0.55 + 0.45 * t)
            .lerp(bili_pink_text(is_light), on_t);
        r.fill_rounded_rect(rect, rect.h * 0.5, bg);
        if let Some(icon) = icon {
            let s = if label.is_empty() { 14.0 } else { 12.0 };
            let text_w = r.measure_single_line_text_width(label, size, 600);
            let gap = if label.is_empty() { 0.0 } else { 4.0 };
            let x = rect.center_x() - (s + gap + text_w) * 0.5;
            r.draw_icon(icon, RectF::new(x, rect.center_y() - s * 0.5, s, s), fg);
            let text_r = RectF::new(x + s + gap, rect.y, (rect.right() - x - s - gap).max(1.0), rect.h);
            r.draw_text_raw(label, text_r, size, 600, fg, TextAlign::Left, true, false);
        } else {
            let text_r = rect.inset(5.0, 0.0);
            r.draw_text_raw(label, text_r, size, 600, fg, TextAlign::Center, true, false);
        }
        if let Some(rect) = hit {
            self.hit_regions.push(HitRegion { rect, action });
        }
    }

    /// Row behind an entry of a player menu: tinted for the current choice, lighter under the
    /// pointer.
    pub(in crate::app_ui) fn draw_bili_menu_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        key: u64,
        current: Option<Color>,
        action: UiAction,
    ) {
        let hov = row.contains(self.mouse_pos.0, self.mouse_pos.1);
        let t = self.eval_hover_alpha(key, hov);
        if let Some(accent) = current {
            r.fill_rounded_rect(row, 7.0, accent.with_alpha(0.22 + 0.06 * t));
        } else if t > 0.01 {
            r.fill_rounded_rect(row, 7.0, Color::rgba(255, 255, 255, 0.10 * t));
        }
        self.hit_regions.push(HitRegion { rect: row, action });
    }

    /// Small on/off switch whose knob slides.
    pub(in crate::app_ui) fn draw_bili_mini_switch(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        key: &str,
        on: bool,
    ) {
        let target = if on { 1.0 } else { 0.0 };
        let t = self.eval_bili_slide(fnv1a_hover_key("bv_switch", key), target, 0.01);
        let rad = rect.h * 0.5;
        r.fill_rounded_rect(rect, rad, Color::rgba(255, 255, 255, 0.22).lerp(BILI_BLUE, t));
        let knob_x = rect.x + rad + (rect.w - rad * 2.0) * t;
        r.fill_circle(knob_x, rect.center_y() + 0.5, rad - 2.0, Color::rgba(0, 0, 0, 0.18));
        r.fill_circle(knob_x, rect.center_y(), rad - 2.3, Color::rgb(255, 255, 255));
    }

    /// Row of choices in a player menu, equally wide unless a label needs more room. The highlight
    /// slides to the chosen one.
    pub(in crate::app_ui) fn draw_bili_choice_row<const N: usize>(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        key: &str,
        accent: Color,
        choices: [(Cow<'_, str>, bool, UiAction); N],
    ) {
        const GAP: f32 = 6.0;
        let need = choices
            .each_ref()
            .map(|c| r.measure_single_line_text_width(&c.0, 11.0, 600).ceil() + 8.0);
        let widths = choice_widths(row.w - GAP * (N as f32 - 1.0), need);
        let cell = |at: f32| {
            let i = (at.max(0.0) as usize).min(N - 1);
            let x = row.x + widths[..i].iter().sum::<f32>() + i as f32 * GAP;
            let t = at - i as f32;
            let next = widths[(i + 1).min(N - 1)];
            RectF::new(x + t * (widths[i] + GAP), row.y, widths[i] + (next - widths[i]) * t, row.h)
        };
        let (mx, my) = self.mouse_pos;
        for i in 0..N {
            let id = fnv1a_hover_key("bv_choice", key) ^ (i as u64 + 1);
            let t = self.eval_hover_alpha(id, cell(i as f32).contains(mx, my));
            r.fill_rounded_rect(cell(i as f32), 7.0, Color::rgba(255, 255, 255, 0.08 + 0.06 * t));
        }
        let slide_key = fnv1a_hover_key("bv_choice_sel", key);
        if let Some(sel) = choices.iter().position(|c| c.1) {
            let at = cell(self.eval_bili_slide(slide_key, sel as f32, land::UNIT));
            r.fill_rounded_rect(at, 7.0, accent.with_alpha(0.28));
            r.stroke_rounded_rect(at, 7.0, accent.with_alpha(0.55), 0.8);
        } else {
            self.seg_slide_anims.remove(&slide_key);
        }
        for (i, (label, on, action)) in choices.into_iter().enumerate() {
            let rect = cell(i as f32);
            r.draw_text_raw(
                &label,
                rect.inset(3.0, 0.0),
                11.0,
                600,
                if on { accent } else { HUD_FG },
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion { rect, action });
        }
    }

    /// Small entry of a player menu that is on or off, or that a click removes.
    pub(in crate::app_ui) fn draw_bili_hud_chip(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        label: &str,
        dot: Option<Color>,
        on: bool,
        action: UiAction,
    ) {
        let key = fnv1a_hover_key("bv_chip", label);
        let hov_t = self.eval_hover_alpha(key, rect.contains(self.mouse_pos.0, self.mouse_pos.1));
        let on_t = self.eval_bili_slide(key, if on { 1.0 } else { 0.0 }, land::UNIT);
        let accent = dot.unwrap_or(BILI_BLUE);
        let bg = Color::rgba(255, 255, 255, 0.08 + 0.06 * hov_t)
            .lerp(accent.with_alpha(0.22 + 0.08 * hov_t), on_t);
        r.fill_rounded_rect(rect, 7.0, bg);
        let mut text_r = rect.inset(8.0, 0.0);
        if let Some(dot) = dot {
            r.fill_circle(rect.x + 11.0, rect.center_y(), 3.2, dot.with_alpha(0.45 + 0.55 * on_t));
            text_r = RectF::new(rect.x + 20.0, rect.y, (rect.w - 26.0).max(8.0), rect.h);
        }
        let fg = HUD_FG.with_alpha(0.62).lerp(HUD_FG, on_t.max(hov_t));
        r.draw_text_raw(label, text_r, 10.8, 600, fg, TextAlign::Left, true, false);
        self.hit_regions.push(HitRegion { rect, action });
    }

    /// Words and patterns that hide a danmaku, with the switch for them and the import from the
    /// Bilibili account.
    pub(in crate::app_ui) fn draw_bili_danmaku_blocklist(&mut self, r: &mut D2DRenderer, area: RectF) {
        let busy = self.bili_video_stage.dm_cloud_sync_busy;
        let sync_lbl = ui_label(if busy { "同步中…" } else { "同步云端" });
        let sync_w = r.measure_single_line_text_width(&sync_lbl, 10.8, 600).ceil() + 22.0;
        let sync_r = RectF::new(area.right() - sync_w, area.y, sync_w, 26.0);
        let action = (!busy).then_some(UiAction::SyncBiliDanmakuCloudFilters);
        self.draw_bili_menu_button(r, sync_r, "sync", &sync_lbl, action);

        let on = self.settings.bili_danmaku_blocklist_enabled;
        let sw_r = RectF::new(area.x, area.y, sync_r.x - area.x - 12.0, 26.0);
        r.draw_text(
            "启用弹幕屏蔽",
            RectF::new(sw_r.x, sw_r.y, sw_r.w - 36.0, sw_r.h),
            11.2,
            500,
            HUD_FG,
            TextAlign::Left,
            true,
            false,
        );
        let sw = RectF::new(sw_r.right() - 30.0, sw_r.center_y() - 8.5, 30.0, 17.0);
        self.draw_bili_mini_switch(r, sw, "blocklist", on);
        self.hit_regions.push(HitRegion {
            rect: sw_r,
            action: UiAction::ToggleBiliDanmakuBlocklist,
        });

        let y = area.y + 36.0;
        let add_lbl = ui_label("添加");
        let add_w = (r.measure_single_line_text_width(&add_lbl, 10.8, 600).ceil() + 22.0).max(50.0);
        let add_r = RectF::new(area.right() - add_w, y, add_w, 28.0);
        self.draw_bili_menu_button(r, add_r, "add", &add_lbl, Some(UiAction::AddBiliDanmakuBlockRule));

        let field = RectF::new(area.x, y, add_r.x - area.x - 6.0, 28.0);
        let focused = self.bili_video_stage.dm_block_focused;
        self.bili_video_stage.dm_block_input_rect = field;
        r.fill_rounded_rect(field, 7.0, Color::rgba(255, 255, 255, 0.08));
        let (edge, edge_w) = if focused {
            (BILI_BLUE, 1.3)
        } else {
            (Color::rgba(255, 255, 255, 0.16), 0.9)
        };
        r.stroke_rounded_rect(field, 7.0, edge, edge_w);
        let text_r = field.inset(8.0, 0.0);
        r.push_clip(text_r);
        if focused {
            let style = FieldTextStyle {
                size: 11.4,
                weight: 400,
                color: HUD_FG,
                accent: BILI_BLUE,
                mono: false,
            };
            self.draw_focused_text_field(r, TextFieldId::DanmakuBlocklistInput, text_r, style);
        }
        let typed = &self.bili_video_stage.dm_block_input;
        if typed.is_empty() {
            let hint = Color::rgba(235, 235, 245, 0.44);
            r.draw_text("关键词 或 /正则/", text_r, 11.4, 400, hint, TextAlign::Left, true, false);
        } else if !focused {
            r.draw_text_raw(typed, text_r, 11.4, 400, HUD_FG, TextAlign::Left, true, false);
        }
        r.pop_clip();
        self.hit_regions.push(HitRegion {
            rect: field,
            action: UiAction::FocusBiliDanmakuBlockInput,
        });

        let y = y + 38.0;
        let rules: Vec<String> =
            self.settings.bili_danmaku_blocklist.iter().map(|rule| format!("{rule}  ×")).collect();
        if rules.is_empty() {
            let rect = RectF::new(area.x, y + 28.0, area.w, 24.0);
            let col = Color::rgba(235, 235, 245, 0.45);
            r.draw_text("暂无屏蔽词", rect, 11.8, 400, col, TextAlign::Center, true, false);
            return;
        }
        // Those that fit, and how many more there are.
        let lines = (((area.bottom() - y - CHIP_H) / CHIP_PITCH).floor().max(0.0)) as usize + 1;
        let fits = lines * 12;
        let widths: Vec<f32> =
            rules.iter().take(fits).map(|t| hud_chip_width(r, t, false).min(area.w)).collect();
        let places = wrap_chips(widths.iter().copied(), area.w);
        let all_fit = rules.len() <= fits && places.last().is_some_and(|at| at.1 < lines);
        let last_line = if all_fit { lines } else { lines.saturating_sub(1).max(1) };
        let mut drawn = 0;
        for (i, ((dx, line), w)) in places.into_iter().zip(widths).enumerate() {
            if line >= last_line {
                break;
            }
            let rect = RectF::new(area.x + dx, y + line as f32 * CHIP_PITCH, w, CHIP_H);
            let action = UiAction::RemoveBiliDanmakuBlockRule(i);
            self.draw_bili_hud_chip(r, rect, &rules[i], None, on, action);
            drawn += 1;
        }
        if drawn < rules.len() {
            r.draw_mono_text(
                &format!("+{}", rules.len() - drawn),
                RectF::new(area.x, area.bottom() - 16.0, area.w, 16.0),
                10.8,
                500,
                Color::rgba(235, 235, 245, 0.62),
                TextAlign::Right,
                true,
            );
        }
    }

    /// Small push button in a player menu; without an action it is dimmed.
    fn draw_bili_menu_button(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        key: &str,
        label: &str,
        action: Option<UiAction>,
    ) {
        let hov = action.is_some() && rect.contains(self.mouse_pos.0, self.mouse_pos.1);
        let t = self.eval_hover_alpha(fnv1a_hover_key("bv_menu_btn", key), hov);
        r.fill_rounded_rect(rect, 7.0, Color::rgba(255, 255, 255, 0.10 + 0.08 * t));
        let fg = HUD_FG.with_alpha(if action.is_some() { 0.90 } else { 0.55 });
        r.draw_text_raw(label, rect.inset(3.0, 0.0), 10.8, 600, fg, TextAlign::Center, true, false);
        if let Some(action) = action {
            self.hit_regions.push(HitRegion { rect, action });
        }
    }
}
