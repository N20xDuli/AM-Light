//! Eased states of the controls on the full lyrics page: hover, press, on/off and the play/pause
//! change, plus the text swap of the title and artist lines.

use super::portrait::{lerp_f32, lerp_rect};
use super::*;
use windows::Win32::Graphics::DirectWrite::IDWriteTextLayout;

/// A control of the lyrics page that reacts to the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LyricsControl {
    Close,
    Fullscreen,
    WinMinimize,
    WinMaximize,
    WinClose,
    More,
    Like,
    Shuffle,
    Prev,
    Play,
    Next,
    Repeat,
    Progress,
    Volume,
    Translate,
    Lyrics,
    Queue,
    Comments,
    Artist,
}

impl LyricsControl {
    const COUNT: usize = 19;

    pub(super) fn of(action: &LyricsHitAction) -> Option<Self> {
        Some(match action {
            LyricsHitAction::CloseLyrics => Self::Close,
            LyricsHitAction::ToggleFullscreen => Self::Fullscreen,
            LyricsHitAction::WinMinimize => Self::WinMinimize,
            LyricsHitAction::WinToggleMaximize => Self::WinMaximize,
            LyricsHitAction::WinClose => Self::WinClose,
            LyricsHitAction::OpenMoreMenu(_) => Self::More,
            LyricsHitAction::ToggleLikeCurrentTrack => Self::Like,
            LyricsHitAction::ToggleShuffle => Self::Shuffle,
            LyricsHitAction::PrevTrack => Self::Prev,
            LyricsHitAction::TogglePlayPause => Self::Play,
            LyricsHitAction::NextTrack => Self::Next,
            LyricsHitAction::ToggleRepeat => Self::Repeat,
            LyricsHitAction::ScrubProgressBar(_) => Self::Progress,
            LyricsHitAction::ScrubVolumeBar(_) => Self::Volume,
            LyricsHitAction::OpenTranslationMenu(_) => Self::Translate,
            LyricsHitAction::ToggleLyricsVisible => Self::Lyrics,
            LyricsHitAction::ToggleLyricsQueue => Self::Queue,
            LyricsHitAction::OpenComments => Self::Comments,
            LyricsHitAction::GoToArtist => Self::Artist,
            _ => return None,
        })
    }

    /// Sliders stay held when the pointer leaves them, buttons let go.
    fn is_slider(self) -> bool {
        matches!(self, Self::Progress | Self::Volume)
    }
}

/// Critically damped: plates and colours must not overshoot.
const fn fade_spring() -> Spring1D {
    Spring1D::paced(0.0, pace::CONTROL)
}

#[derive(Clone, Copy, Debug)]
struct ControlState {
    hover: Spring1D,
    press: Spring1D,
    on: Spring1D,
}

pub(crate) struct LyricsControlFx {
    states: [ControlState; LyricsControl::COUNT],
    /// `0.0` = play glyph, `1.0` = pause glyph.
    playing: Spring1D,
    /// Critically-damped LyricsBlossom progress-bar hover/drag thickness spring (`1.0 -> 2.0`).
    progress_hover_spring: crate::lyrics_blossom::AnalyticSpring,
    held: Option<LyricsControl>,
    forced_held: Option<LyricsControl>,
    was_down: bool,
    primed: bool,
}

impl Default for LyricsControlFx {
    fn default() -> Self {
        let rest = ControlState {
            hover: fade_spring(),
            press: fade_spring(),
            on: fade_spring(),
        };
        let mut progress_hover_spring = crate::lyrics_blossom::AnalyticSpring::new(
            crate::lyrics_blossom::BLOSSOM_PROGRESS_SPRING_DAMPING,
            crate::lyrics_blossom::BLOSSOM_PROGRESS_SPRING_RESPONSE_SEC,
            1.0,
        );
        progress_hover_spring.set_settle_eps(0.002);
        Self {
            states: [rest; LyricsControl::COUNT],
            playing: fade_spring(),
            progress_hover_spring,
            held: None,
            forced_held: None,
            was_down: false,
            primed: false,
        }
    }
}

impl LyricsControlFx {
    fn springs_mut(&mut self) -> impl Iterator<Item = &mut Spring1D> {
        self.states
            .iter_mut()
            .flat_map(|s| [&mut s.hover, &mut s.press, &mut s.on])
            .chain(std::iter::once(&mut self.playing))
    }

    pub(super) fn set_on(&mut self, control: LyricsControl, on: bool) {
        self.states[control as usize].on.target = if on { 1.0 } else { 0.0 };
    }

    pub(super) fn set_playing(&mut self, playing: bool) {
        self.playing.target = if playing { 1.0 } else { 0.0 };
    }

    pub(super) fn set_forced_held(&mut self, ctl: Option<LyricsControl>) {
        self.forced_held = ctl;
    }

    /// The first frame shows every state as it is, without easing into it.
    pub(super) fn prime(&mut self) {
        if !self.primed {
            self.primed = true;
            for sp in self.springs_mut() {
                sp.snap(sp.target);
            }
            let pt = self.progress_hover_spring.target_f64();
            self.progress_hover_spring.snap(pt);
        }
    }

    pub(super) fn step(
        &mut self,
        over: Option<LyricsControl>,
        mouse_down: bool,
        dt_sec: f32,
        reduce_motion: bool,
    ) {
        if let Some(forced) = self.forced_held {
            self.held = Some(forced);
        } else if mouse_down && !self.was_down {
            self.held = over;
        } else if !mouse_down {
            self.held = None;
        }
        self.was_down = mouse_down;
        // While one control is held, the others stay calm under the pointer.
        let lit = self.held.or(over.filter(|_| !mouse_down));
        for (i, st) in self.states.iter_mut().enumerate() {
            let is_lit = lit.is_some_and(|c| c as usize == i && (c.is_slider() || over == lit));
            let is_held = self.held.is_some_and(|c| c as usize == i) && is_lit;
            st.hover.target = if is_lit { 1.0 } else { 0.0 };
            // A glyph springs back when it is let go.
            if is_held {
                st.press.aim(1.0, pace::PRESS);
            } else {
                st.press.aim(0.0, pace::RELEASE);
            }
        }
        let snap = reduce_motion || !self.primed;
        self.primed = true;
        for sp in self.springs_mut() {
            if !snap {
                sp.step(dt_sec);
            }
            if snap || sp.is_settled_norm() {
                sp.snap(sp.target);
            }
        }
        let prog_target = if self.forced_held == Some(LyricsControl::Progress)
            || lit == Some(LyricsControl::Progress)
        {
            2.0
        } else {
            1.0
        };
        if snap {
            self.progress_hover_spring.snap(prog_target);
        } else {
            let prog_dt = (dt_sec as f64).clamp(0.001, 0.05);
            self.progress_hover_spring.set_target(prog_target, 0.0);
            self.progress_hover_spring.step(prog_dt);
        }
    }

    pub(super) fn is_moving(&self) -> bool {
        !self.playing.is_settled_norm()
            || !self.progress_hover_spring.is_settled()
            || self.states.iter().any(|s| {
                !s.hover.is_settled_norm() || !s.press.is_settled_norm() || !s.on.is_settled_norm()
            })
    }

    pub(super) fn progress_scale(&self) -> f32 {
        self.progress_hover_spring.value().clamp(1.0, 2.0)
    }

    pub(super) fn hover(&self, control: LyricsControl) -> f32 {
        self.states[control as usize].hover.value.clamp(0.0, 1.0)
    }

    pub(super) fn press(&self, control: LyricsControl) -> f32 {
        self.states[control as usize].press.value.clamp(0.0, 1.0)
    }

    pub(super) fn on(&self, control: LyricsControl) -> f32 {
        self.states[control as usize].on.value.clamp(0.0, 1.0)
    }

    /// Glyph scale: grows a little under the pointer, gives way when pressed.
    pub(super) fn glyph_scale(&self, control: LyricsControl) -> f32 {
        let st = &self.states[control as usize];
        1.0 + 0.07 * st.hover.value.clamp(0.0, 1.0) - 0.17 * st.press.value.clamp(-0.4, 1.2)
    }

    /// Play and pause glyphs, one growing out of the other when playback starts or stops.
    pub(super) fn draw_play_pause(&self, r: &D2DRenderer, rect: RectF, size: f32, color: Color) {
        let t = self.playing.value.clamp(0.0, 1.0);
        for (icon, a) in [(SfIcon::Play, 1.0 - t), (SfIcon::Pause, t)] {
            if a > 0.004 {
                r.draw_icon(
                    icon,
                    centered_square(rect, size * (0.62 + 0.38 * a)),
                    color.with_alpha(color.a * a),
                );
            }
        }
    }

    /// Plate behind a round button.
    pub(super) fn plate_alpha(&self, control: LyricsControl, hover: f32, on: f32, held: f32) -> f32 {
        let base = (hover * self.hover(control)).max(on * self.on(control));
        base + (held - base).max(0.0) * self.press(control)
    }
}

/// Icon box of side `size` centred in `rect`.
pub(super) fn centered_square(rect: RectF, size: f32) -> RectF {
    RectF::new(
        rect.center_x() - size * 0.5,
        rect.center_y() - size * 0.5,
        size,
        size,
    )
}

/// Click target around `rect`, at least `side` in both directions.
pub(super) fn min_target(rect: RectF, side: f32) -> RectF {
    rect.inset(
        ((rect.w - side) * 0.5).min(0.0),
        ((rect.h - side) * 0.5).min(0.0),
    )
}

struct OutgoingLine {
    main_rows: Vec<crate::d2d_renderer::RowShift>,
    /// The readings above the kanji: their layouts and places in the line.
    ruby: Vec<(IDWriteTextLayout, f32, f32)>,
    layouts: Vec<(IDWriteTextLayout, f32, f32)>,
    x: f32,
    y: f32,
    pivot_x: f32,
    pivot_y: f32,
    scale: f32,
    alpha: f32,
}

/// Lyric lines of the previous song on their way out.
pub(crate) struct OutgoingLines {
    lines: Vec<OutgoingLine>,
    clip: RectF,
    /// `1.0 -> 0.0`
    left: f32,
}

impl OutgoingLines {
    const SEC: f32 = 0.24;
}

/// One text line that fades the old text out before the new one comes in.
#[derive(Clone, Debug)]
pub(crate) struct TextSwap {
    pub cur: String,
    pub prev: String,
    t: f32,
}

impl Default for TextSwap {
    fn default() -> Self {
        Self {
            cur: String::new(),
            prev: String::new(),
            t: 1.0,
        }
    }
}

impl TextSwap {
    const SEC: f32 = 0.36;

    /// Returns `true` if `text` is new.
    pub(super) fn set(&mut self, text: &str, animate: bool) -> bool {
        if self.cur == text {
            return false;
        }
        self.prev = std::mem::replace(&mut self.cur, text.to_string());
        self.t = if animate && !self.prev.is_empty() { 0.0 } else { 1.0 };
        true
    }

    pub(super) fn step(&mut self, dt_sec: f32, reduce_motion: bool) {
        if self.t < 1.0 {
            self.t = if reduce_motion {
                1.0
            } else {
                (self.t + dt_sec / Self::SEC).min(1.0)
            };
        }
    }

    pub(super) fn is_moving(&self) -> bool {
        self.t < 1.0
    }

    /// Opacity of the old and of the new text.
    pub(super) fn alphas(&self) -> (f32, f32) {
        let smooth = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        (1.0 - smooth(self.t / 0.42), smooth((self.t - 0.30) / 0.70))
    }
}

/// Opacity of a line that is not sung now. White at the same opacity stands out less from the page
/// of a bright cover, so it gets more there.
pub(super) fn ink_over_cover(alpha: f32, brightness: f32) -> f32 {
    alpha + 0.8 * brightness * alpha * (1.0 - alpha)
}

/// Cover on show, and the one it takes over from.
#[derive(Clone, Debug, Default)]
pub(crate) struct CoverSwap {
    pub cur: String,
    pub prev: String,
    /// Cover that was still fading in over `prev` when `cur` came, and how far it had got.
    pub between: Option<(String, f32)>,
    t: f32,
    shown: bool,
    waiting: bool,
    waited_sec: f32,
}

impl CoverSwap {
    /// From the first frame to the last. Apple Music for macOS 15 lets a cover be seen fading for
    /// 0.78 s, slowly at both ends, which is this curve.
    const SEC: f32 = 0.92;
    /// How long the old cover stays up while the new one loads or is still black.
    const MAX_WAIT_SEC: f32 = 8.0;

    /// `is_ready` tells whether a cover can be drawn now (and is not a near-black placeholder),
    /// `same_art` whether two addresses are the same picture in different sizes, and
    /// `has_active_track` prevents transient empty artwork keys during song switches from
    /// blanking out the currently visible cover.
    pub(super) fn set(
        &mut self,
        want: &str,
        animate: bool,
        has_active_track: bool,
        is_ready: impl Fn(&str) -> bool,
        same_art: impl Fn(&str, &str) -> bool,
    ) {
        self.waiting = false;
        if self.shown && self.cur == want {
            return;
        }
        let same = !self.cur.is_empty() && !want.is_empty() && same_art(&self.cur, want);
        if !self.shown || same {
            self.cur = want.to_string();
            if !same {
                self.prev.clear();
                self.between = None;
                self.t = 1.0;
            }
            self.shown = true;
            return;
        }
        // Hold the previous visible cover whenever the incoming key is unloaded, near-black, or
        // transiently empty while a track is active — even when `reduce_motion` disables crossfade.
        if !self.cur.is_empty()
            && self.waited_sec < Self::MAX_WAIT_SEC
            && ((!want.is_empty() && !is_ready(want)) || (want.is_empty() && has_active_track))
        {
            self.waiting = true;
            return;
        }
        let shown = self.progress();
        let old = std::mem::replace(&mut self.cur, want.to_string());
        if animate && shown < 1.0 && !self.prev.is_empty() {
            // Songs skipped quickly: the new cover starts over the mix that is on show.
            self.between = Some((old, shown));
        } else {
            self.prev = old;
            self.between = None;
        }
        self.t = if animate { 0.0 } else { 1.0 };
        if !animate {
            self.prev.clear();
        }
        self.waited_sec = 0.0;
    }

    pub(super) fn step(&mut self, dt_sec: f32, reduce_motion: bool) {
        self.waited_sec = if self.waiting { self.waited_sec + dt_sec } else { 0.0 };
        if self.t < 1.0 {
            self.t = if reduce_motion { 1.0 } else { (self.t + dt_sec / Self::SEC).min(1.0) };
        }
        if self.t >= 1.0 {
            self.prev.clear();
            self.between = None;
        }
    }

    pub(super) fn is_moving(&self) -> bool {
        self.shown && (self.t < 1.0 || self.waiting)
    }

    /// Eased progress of the new cover over the old one.
    pub(super) fn progress(&self) -> f32 {
        let t = self.t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

fn same_cover_art(a: &str, b: &str) -> bool {
    use crate::viz_support::artwork_canonical_stem;
    artwork_canonical_stem(a) == artwork_canonical_stem(b)
}

fn draw_cover_layer(
    r: &D2DRenderer,
    key: &str,
    rect: RectF,
    radius: f32,
    note: RectF,
    alpha: f32,
    crossfading: bool,
) {
    let drew = if crossfading {
        r.draw_rounded_artwork_flat(key, true, rect, radius, alpha)
    } else {
        r.draw_rounded_artwork_over_glass(key, true, rect, radius, alpha)
    };
    if !drew {
        r.fill_rounded_rect(rect, radius, Color::rgba(255, 255, 255, 0.10 * alpha));
        r.draw_icon(
            SfIcon::MusicNote,
            note,
            Color::rgba(255, 255, 255, 0.45 * alpha),
        );
    }
}

/// The album cover as the lyrics page shows it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StageCover {
    pub rect: RectF,
    pub radius: f32,
    /// The note on the placeholder.
    pub note: RectF,
    pub rim: f32,
    /// Offset, spread and strength of the shadow.
    pub shadow: (f32, f32, f32),
}

impl StageCover {
    /// On its way from the player bar (`t` is 0) to its place on the page (`t` is 1).
    fn between(self, from: (RectF, f32), t: f32) -> Self {
        let rect = lerp_rect(from.0, self.rect, t);
        let (dy, spread, strength) = self.shadow;
        Self {
            rect,
            radius: lerp_f32(from.1, self.radius, t),
            note: rect.inset(rect.w * 0.29, rect.h * 0.29),
            rim: self.rim * t,
            shadow: (dy * t, spread * t, strength * t),
        }
    }
}

impl LyricsViewState {
    /// While the page opens or closes, its cover stays out of the sheet: it flies.
    pub(crate) fn hold_cover(&mut self, held: bool) {
        self.cover_held = held;
        self.held_cover = None;
    }

    /// Draws the cover that [`Self::hold_cover`] kept out of the sheet between the player bar and
    /// the page, and says where. `None` if the page shows no cover.
    pub(crate) fn draw_flying_cover(
        &mut self,
        r: &mut D2DRenderer,
        motion: Option<&MotionFrameSnapshot>,
        from: (RectF, f32),
        t: f32,
    ) -> Option<RectF> {
        let cover = self.held_cover.take()?.between(from, t);
        self.paint_cover(r, motion, cover, 1.0);
        Some(cover.rect)
    }

    /// Pins the held slider control from the host app's authoritative drag state so fast drags
    /// leaving the hit zone never collapse the expanded scrubber mid-drag.
    pub fn set_active_drag(&mut self, drag_seek: bool, drag_volume: bool) {
        let ctl = if drag_seek {
            Some(LyricsControl::Progress)
        } else if drag_volume {
            Some(LyricsControl::Volume)
        } else {
            None
        };
        self.controls.set_forced_held(ctl);
    }

    /// Advances the eased controls and the cover, title and artist changes. Runs once per frame,
    /// before `draw`, against the hit zones of the frame on screen.
    #[allow(clippy::too_many_arguments)]
    pub fn step_controls(
        &mut self,
        pointer: (f32, f32),
        mouse_down: bool,
        shuffle_on: bool,
        repeat_on: bool,
        is_playing: bool,
        dt_sec: f32,
        reduce_motion: bool,
    ) {
        let dt = if dt_sec.is_finite() {
            dt_sec.clamp(0.001, 0.10)
        } else {
            1.0 / 60.0
        };
        let over = self
            .hit_zones
            .iter()
            .rev()
            .find(|hz| hz.rect.contains(pointer.0, pointer.1))
            .and_then(|hz| LyricsControl::of(&hz.action));
        self.sync_control_targets(shuffle_on, repeat_on, is_playing);
        self.controls.step(over, mouse_down, dt, reduce_motion);
        self.cover_swap.step(dt, reduce_motion);
        self.title_swap.step(dt, reduce_motion);
        self.artist_swap.step(dt, reduce_motion);
        if let Some(out) = self.outgoing_lines.as_mut() {
            out.left -= dt / OutgoingLines::SEC;
            if out.left <= 0.0 || reduce_motion {
                self.outgoing_lines = None;
            }
        }
        self.rows.step(dt, reduce_motion);
    }

    pub(super) fn sync_control_targets(&mut self, shuffle_on: bool, repeat_on: bool, is_playing: bool) {
        let repeat = effective_lyrics_repeat_mode(self.repeat_mode, repeat_on).is_active();
        let lyrics_ready = self.lyrics_available();
        let lyrics_on = lyrics_ready && self.show_lyrics && !self.show_queue;
        let extra_text_on =
            lyrics_ready && (self.effective_show_translation() || self.show_romaji);
        let show_queue = self.show_queue;
        let fx = &mut self.controls;
        fx.set_on(LyricsControl::Shuffle, shuffle_on);
        fx.set_on(LyricsControl::Repeat, repeat);
        fx.set_on(LyricsControl::Lyrics, lyrics_on);
        fx.set_on(LyricsControl::Translate, extra_text_on);
        fx.set_on(LyricsControl::Queue, show_queue);
        fx.set_playing(is_playing);
    }

    /// The page was closed: whatever it shows next is there at once.
    pub(super) fn reset_page_fx(&mut self) {
        self.controls = LyricsControlFx::default();
        self.cover_swap = CoverSwap::default();
        self.title_swap = TextSwap::default();
        self.artist_swap = TextSwap::default();
        self.page_fresh = true;
        self.aurora_fading = false;
        self.outgoing_lines = None;
        self.lines_on_screen = false;
        self.blossom_marquee.reset();
    }

    /// Keeps the lines of the last frame, so that they can fade out after their song is gone.
    pub(super) fn capture_outgoing_lines(&mut self, reduce_motion: bool) {
        if reduce_motion {
            return;
        }
        let max_w = f32::from(self.cached_layout_key.max_w_q);
        let mut lines = Vec::with_capacity(self.visible_lines_scratch.len());
        for slot in self.visible_lines_scratch.drain(..) {
            let Some(cl) = self.cached_line_layouts.get(slot.idx) else {
                continue;
            };
            let extra = [
                (&cl.bg_layout, cl.bg_dy, 0.72),
                (&cl.romaji_layout, cl.romaji_dy, 0.58 * cl.fade[2]),
                (&cl.trans_layout, cl.tr_dy, 0.68 * cl.fade[3]),
            ];
            let mut layouts = vec![(cl.main_layout.clone(), 0.0, 1.0)];
            layouts.extend(
                extra
                    .into_iter()
                    .filter_map(|(lay, dy, a)| lay.clone().map(|lay| (lay, dy, a))),
            );
            // The far lines were blurred and are drawn sharp here, so keep them fainter.
            let rest = slot.rest_alpha * if slot.render_sigma > 0.5 { 0.6 } else { 1.0 };
            lines.push(OutgoingLine {
                main_rows: cl.main_rows.clone(),
                ruby: cl.ruby.iter().map(|x| (x.layout.clone(), x.x, x.y)).collect(),
                layouts,
                x: slot.origin_x,
                y: slot.screen_y,
                pivot_x: if cl.align == TextAlign::Right {
                    slot.origin_x + max_w
                } else {
                    slot.origin_x
                },
                pivot_y: slot.screen_y + cl.main_h * 0.5,
                scale: slot.scale,
                alpha: rest + (0.99 - rest) * slot.active_w,
            });
        }
        self.outgoing_lines = (!lines.is_empty()).then_some(OutgoingLines {
            lines,
            clip: self.last_lines_clip,
            left: 1.0,
        });
    }

    pub(super) fn draw_outgoing_lines(&self, r: &mut D2DRenderer, alpha: f32) {
        let Some(out) = self.outgoing_lines.as_ref() else {
            return;
        };
        let t = out.left.clamp(0.0, 1.0);
        let alpha = t * t * (3.0 - 2.0 * t) * alpha;
        if alpha <= 0.004 {
            return;
        }
        let (top, bot) = lyric_fade_bands(out.clip.h);
        r.set_lyrics_subpixel_text_mode(true);
        r.push_clip(out.clip);
        let faded = r.push_vertical_fade_layer(out.clip, top, bot);
        for line in &out.lines {
            r.set_transform(&scale_about(line.scale, line.pivot_x, line.pivot_y));
            for (i, (layout, dy, mul)) in line.layouts.iter().enumerate() {
                let rows = if i == 0 { &line.main_rows[..] } else { &[] };
                let color = Color::rgba(255, 255, 255, line.alpha * mul * alpha);
                r.draw_text_layout_rows(layout, line.x, line.y + dy, color, rows);
            }
            let color = Color::rgba(255, 255, 255, line.alpha * 0.92 * alpha);
            for (layout, x, y) in &line.ruby {
                r.draw_text_layout_subpixel(layout, line.x + x, line.y + y, color);
            }
        }
        r.reset_transform();
        if faded {
            r.pop_layer();
        }
        r.pop_clip();
        r.set_lyrics_subpixel_text_mode(false);
    }

    /// `false` once it is known that the song on show has no lyrics.
    pub fn lyrics_available(&self) -> bool {
        self.last_step_has_synced_lyrics || self.last_step_lyrics_loading
    }

    pub(super) fn has_active_control_motion(&self) -> bool {
        self.controls.is_moving()
            || self.cover_swap.is_moving()
            || self.title_swap.is_moving()
            || self.artist_swap.is_moving()
            || self.rows.is_moving()
            || self.aurora_fading
            || self.backdrop_style_fading
            || self.outgoing_lines.is_some()
    }

    /// Album cover with its shadow and rim. A new song's cover fades in over the old one.
    pub(super) fn draw_stage_cover(
        &mut self,
        r: &mut D2DRenderer,
        artwork: Option<&str>,
        motion: Option<&MotionFrameSnapshot>,
        cover: StageCover,
        reduce_motion: bool,
        sa: f32,
    ) {
        let has_active_track = self.last_has_active_track;
        self.cover_swap.set(
            artwork.unwrap_or(""),
            !reduce_motion,
            has_active_track,
            |key| r.has_artwork(key, false) && !r.is_artwork_near_black(key, false),
            same_cover_art,
        );
        self.last_draw_cover_rect = cover.rect;
        if self.cover_held {
            self.held_cover = Some(cover);
            return;
        }
        self.paint_cover(r, motion.filter(|_| !reduce_motion), cover, sa);
    }

    fn paint_cover(
        &mut self,
        r: &mut D2DRenderer,
        motion: Option<&MotionFrameSnapshot>,
        cover: StageCover,
        sa: f32,
    ) {
        let StageCover { rect, radius, note, rim, shadow } = cover;
        r.draw_soft_cover_shadow(rect, radius, shadow.0, shadow.1, shadow.2 * sa);
        self.last_draw_had_motion_cover =
            motion.is_some_and(|mf| r.draw_motion_artwork(mf, rect, radius, sa));
        if !self.last_draw_had_motion_cover {
            let swap = &self.cover_swap;
            let t = swap.progress();
            if t < 1.0 {
                // A drawable non-black cover hides the old one by itself; the placeholder is see-through.
                let cur_covers = r.has_artwork(&swap.cur, false)
                    && !r.is_artwork_near_black(&swap.cur, false);
                let prev_alpha = if cur_covers { 1.0 } else { 1.0 - t };
                draw_cover_layer(r, &swap.prev, rect, radius, note, prev_alpha * sa, true);
                if let Some((key, shown)) = &swap.between {
                    draw_cover_layer(r, key, rect, radius, note, shown * prev_alpha * sa, true);
                }
                draw_cover_layer(r, &swap.cur, rect, radius, note, t * sa, true);
            } else {
                draw_cover_layer(r, &swap.cur, rect, radius, note, sa, false);
            }
        }
        r.stroke_rounded_rect(rect, radius, Color::rgba(255, 255, 255, rim * sa), 1.0);
    }

    /// Song title: scrolls with a left-edge fade gutter when it is too long, fades over on track
    /// change, and bypasses `plusLighter` (`SOURCE_OVER`) so primary text stays razor-crisp.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_stage_title(
        &mut self,
        r: &mut D2DRenderer,
        raw_title: &str,
        rect: RectF,
        size: f32,
        ctrl_scale: f32,
        alpha: f32,
        reduce_motion: bool,
    ) {
        let title = if raw_title.is_empty() {
            crate::i18n::translate_ui_text("未在播放")
        } else {
            raw_title.into()
        };
        let geom = crate::lyrics_blossom::BlossomMarqueeGeometry::from_column(rect, ctrl_scale);
        self.last_draw_title_rect = geom.container_rect;
        if self.title_swap.set(&title, !reduce_motion) {
            self.marquee_start_time = std::time::Instant::now();
        }
        self.marquee_reduce_motion = reduce_motion;
        let now_sec = self.marquee_epoch_start.elapsed().as_secs_f64();
        let text_w = r.measure_single_line_text_width(&title, size, 700);
        self.marquee_overflow_dims =
            (text_w > geom.avail_width + 0.5).then_some((text_w, geom.avail_width));
        self.blossom_marquee.sync_slot(
            crate::lyrics_blossom::BlossomMarqueeSyncGroup::TITLE,
            &title,
            text_w,
            geom.avail_width,
            now_sec,
            reduce_motion,
        );
        self.blossom_marquee.step(now_sec, reduce_motion);
        let (offset_dip, is_overflowing) = self
            .blossom_marquee
            .slot_state(crate::lyrics_blossom::BlossomMarqueeSyncGroup::TITLE);
        let title_base_a = if self.blossom_cfg.enabled { 0.88 } else { 1.0 };
        let (old_a, new_a) = self.title_swap.alphas();
        if old_a > 0.004 {
            r.draw_text_raw(
                &self.title_swap.prev,
                rect,
                size,
                700,
                Theme::TEXT_PRIMARY.with_alpha(old_a * alpha * title_base_a),
                TextAlign::Left,
                true,
                false,
            );
        }
        r.draw_blossom_marquee_text(
            crate::lyrics_blossom::BlossomMarqueeSyncGroup::TITLE,
            &title,
            geom,
            size,
            700,
            Color::rgba(255, 255, 255, new_a * alpha * title_base_a),
            true,
            offset_dip,
            is_overflowing,
        );
    }

    /// Artist line under the title, empty if the song names none. Artist names are never
    /// translated. Scrolls in lockstep with Title via `BlossomMarqueeSyncGroup` and renders
    /// through `plusLighter` (`D2D1_PRIMITIVE_BLEND_ADD`) when Blossom vibrancy is enabled.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_stage_artist(
        &mut self,
        r: &mut D2DRenderer,
        raw_artist: &str,
        playback_loading: bool,
        rect: RectF,
        size: f32,
        ctrl_scale: f32,
        alpha: f32,
        reduce_motion: bool,
    ) {
        let artist = if playback_loading {
            crate::i18n::translate_ui_text("正在加载…")
        } else {
            raw_artist.into()
        };
        let geom = crate::lyrics_blossom::BlossomMarqueeGeometry::from_column(rect, ctrl_scale);
        self.last_draw_artist_rect = geom.container_rect;
        self.artist_swap.set(&artist, !reduce_motion);
        // The name leads to the artist's page.
        let hov = self.controls.hover(LyricsControl::Artist);
        let eff_alpha = if self.blossom_cfg.enabled {
            0.44 * alpha + (0.90 - 0.44 * alpha).max(0.0) * hov
        } else {
            alpha + (0.96 - alpha).max(0.0) * hov
        };
        let now_sec = self.marquee_epoch_start.elapsed().as_secs_f64();
        let text_w = r.measure_single_line_text_width(&artist, size, 500);
        if !playback_loading && !artist.is_empty() {
            self.hit_zones.push(LyricsHitZone {
                rect: RectF::new(rect.x, rect.y - 2.0, text_w.min(rect.w), rect.h.max(28.0)),
                action: LyricsHitAction::GoToArtist,
                line_idx: None,
            });
        }
        self.blossom_marquee.sync_slot(
            crate::lyrics_blossom::BlossomMarqueeSyncGroup::ARTIST,
            &artist,
            text_w,
            geom.avail_width,
            now_sec,
            reduce_motion,
        );
        self.blossom_marquee.step(now_sec, reduce_motion);
        let (offset_dip, is_overflowing) = self
            .blossom_marquee
            .slot_state(crate::lyrics_blossom::BlossomMarqueeSyncGroup::ARTIST);
        let (old_a, new_a) = self.artist_swap.alphas();
        let plus_on = self.blossom_cfg.enabled;
        r.with_plus_lighter(plus_on, |r| {
            if old_a > 0.004 && !self.artist_swap.prev.is_empty() {
                r.draw_text_raw(
                    &self.artist_swap.prev,
                    rect,
                    size,
                    500,
                    Color::rgba(255, 255, 255, old_a * eff_alpha),
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            if new_a > 0.004 && !self.artist_swap.cur.is_empty() {
                r.draw_blossom_marquee_text(
                    crate::lyrics_blossom::BlossomMarqueeSyncGroup::ARTIST,
                    &self.artist_swap.cur,
                    geom,
                    size,
                    500,
                    Color::rgba(255, 255, 255, new_a * eff_alpha),
                    true,
                    offset_dip,
                    is_overflowing,
                );
            }
        });
    }

    /// Hover plate of a top-bar button. Returns the glyph colour to go with it.
    pub(super) fn draw_top_bar_plate(
        &self,
        r: &D2DRenderer,
        control: LyricsControl,
        rect: RectF,
    ) -> Color {
        let hov = self.controls.hover(control);
        let held = self.controls.press(control);
        if hov > 0.004 {
            let plate = if control == LyricsControl::WinClose {
                Color::rgba(232, 17, 35, 0.80 * hov + 0.12 * held)
            } else {
                Color::rgba(255, 255, 255, 0.14 * hov + 0.16 * held)
            };
            r.fill_rounded_rect(rect, rect.h * 0.5, plate);
        }
        Color::rgba(255, 255, 255, 0.90 + 0.10 * hov)
    }

    pub(super) fn draw_top_bar_button(
        &self,
        r: &D2DRenderer,
        control: LyricsControl,
        icon: SfIcon,
        rect: RectF,
        size: f32,
    ) {
        let color = self.draw_top_bar_plate(r, control, rect);
        let size = size * (1.0 - 0.10 * self.controls.press(control));
        r.draw_icon(icon, centered_square(rect, size), color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    fn settle(fx: &mut LyricsControlFx, over: Option<LyricsControl>, down: bool) -> usize {
        let mut frames = 0;
        fx.step(over, down, DT, false);
        while fx.is_moving() && frames < 240 {
            fx.step(over, down, DT, false);
            frames += 1;
        }
        frames
    }

    #[test]
    fn a_press_belongs_to_the_button_it_started_on() {
        let mut fx = LyricsControlFx::default();
        fx.prime();
        settle(&mut fx, Some(LyricsControl::Next), false);
        assert_eq!(fx.hover(LyricsControl::Next), 1.0);

        settle(&mut fx, Some(LyricsControl::Next), true);
        assert_eq!(fx.press(LyricsControl::Next), 1.0);
        assert!(fx.glyph_scale(LyricsControl::Next) < 0.93);

        // Sliding on to another button with the mouse held lights neither.
        settle(&mut fx, Some(LyricsControl::Repeat), true);
        for c in [LyricsControl::Next, LyricsControl::Repeat] {
            assert_eq!((fx.hover(c), fx.press(c)), (0.0, 0.0), "{c:?}");
        }
        settle(&mut fx, Some(LyricsControl::Repeat), false);
        assert_eq!(fx.hover(LyricsControl::Repeat), 1.0);
    }

    #[test]
    fn a_slider_stays_held_when_the_pointer_leaves_it() {
        let mut fx = LyricsControlFx::default();
        fx.prime();
        settle(&mut fx, Some(LyricsControl::Progress), true);
        settle(&mut fx, None, true);
        assert_eq!(fx.press(LyricsControl::Progress), 1.0);
        settle(&mut fx, None, false);
        assert_eq!(fx.press(LyricsControl::Progress), 0.0);
        assert_eq!(fx.hover(LyricsControl::Progress), 0.0);
    }

    #[test]
    fn control_springs_come_to_rest_and_snap_under_reduce_motion() {
        let mut fx = LyricsControlFx::default();
        fx.prime();
        fx.set_playing(true);
        fx.set_on(LyricsControl::Shuffle, true);
        assert!(fx.is_moving());
        let frames = settle(&mut fx, Some(LyricsControl::Play), false);
        assert!((5..120).contains(&frames), "settled after {frames} frames");
        assert_eq!(fx.on(LyricsControl::Shuffle), 1.0);
        assert_eq!(fx.playing.value, 1.0);

        fx.set_playing(false);
        fx.step(None, false, DT, true);
        assert!(!fx.is_moving());
        assert_eq!(fx.playing.value, 0.0);
        assert_eq!(fx.hover(LyricsControl::Play), 0.0);
    }

    #[test]
    fn the_old_cover_stays_until_the_new_one_can_be_drawn() {
        let mut swap = CoverSwap::default();
        let never_same = |_: &str, _: &str| false;
        swap.set("a", true, true, |_| true, never_same);
        assert!(!swap.is_moving(), "the first cover needs no fade");

        for _ in 0..30 {
            swap.set("b", true, true, |_| false, never_same);
            swap.step(DT, false);
        }
        assert_eq!(swap.cur, "a");
        assert!(swap.is_moving());

        swap.set("b", true, true, |_| true, never_same);
        assert_eq!((swap.cur.as_str(), swap.prev.as_str()), ("b", "a"));
        assert_eq!(swap.progress(), 0.0);
        for _ in 0..60 {
            swap.set("b", true, true, |_| true, never_same);
            swap.step(DT, false);
        }
        assert!(!swap.is_moving());
        assert_eq!(swap.progress(), 1.0);
        assert!(swap.prev.is_empty());

        // Transient empty artwork while a track is active keeps the previous cover up.
        for _ in 0..30 {
            swap.set("", true, true, |_| false, never_same);
            swap.step(DT, false);
        }
        assert_eq!(swap.cur, "b");
        assert!(swap.is_moving());

        // A cover that never arrives (or stays black past MAX_WAIT_SEC) gives way eventually.
        for _ in 0..600 {
            swap.set("c", true, true, |_| false, never_same);
            swap.step(DT, false);
        }
        assert_eq!(swap.cur, "c");
        assert!(!swap.is_moving());
    }

    #[test]
    fn a_cover_fades_as_long_as_in_apple_music_and_a_quick_skip_does_not_jump() {
        let never_same = |_: &str, _: &str| false;
        let mut swap = CoverSwap::default();
        swap.set("a", true, true, |_| true, never_same);
        swap.set("b", true, true, |_| true, never_same);
        let (mut all, mut middle) = (0.0, 0.0);
        while swap.is_moving() {
            swap.step(0.001, false);
            let p = swap.progress();
            all += if (0.02..0.98).contains(&p) { 0.001 } else { 0.0 };
            middle += if (0.10..0.90).contains(&p) { 0.001 } else { 0.0 };
        }
        assert!((all - 0.775f32).abs() < 0.02, "{all}");
        assert!((middle - 0.55f32).abs() < 0.02, "{middle}");
        assert!(swap.prev.is_empty());

        swap.set("c", true, true, |_| true, never_same);
        swap.step(0.46, false);
        swap.set("d", true, true, |_| true, never_same);
        assert_eq!((swap.prev.as_str(), swap.cur.as_str(), swap.progress()), ("b", "d", 0.0));
        let (key, shown) = swap.between.clone().expect("still half on show");
        assert!(key == "c" && (shown - 0.5).abs() < 0.01, "{key} {shown}");
        swap.step(1.0, false);
        assert!(!swap.is_moving() && swap.between.is_none() && swap.prev.is_empty());
    }

    #[test]
    fn lines_not_sung_stand_out_more_over_a_bright_cover() {
        for a in [0.14, 0.34, 0.46, 0.92] {
            assert_eq!(ink_over_cover(a, 0.0), a);
            assert!(ink_over_cover(a, 1.0) > a && ink_over_cover(a, 1.0) < 1.0);
        }
        assert_eq!((ink_over_cover(0.0, 1.0), ink_over_cover(1.0, 1.0)), (0.0, 1.0));
    }

    #[test]
    fn a_larger_copy_of_the_same_cover_replaces_it_without_a_fade() {
        let mut swap = CoverSwap::default();
        swap.set("art@160", true, true, |_| true, |_, _| true);
        swap.set("art@1200", true, true, |_| true, |_, _| true);
        assert_eq!(swap.cur, "art@1200");
        assert!(!swap.is_moving());
    }

    #[test]
    fn text_swap_never_shows_both_lines_at_full_strength() {
        let mut swap = TextSwap::default();
        assert!(swap.set("one", true));
        assert_eq!(swap.alphas(), (0.0, 1.0));
        assert!(swap.set("two", true));
        assert_eq!(swap.alphas(), (1.0, 0.0));
        while swap.is_moving() {
            let (old, new) = swap.alphas();
            assert!(old + new < 1.05, "{old} + {new}");
            swap.step(DT, false);
        }
        assert_eq!(swap.alphas(), (0.0, 1.0));
        swap.set("three", false);
        assert_eq!(swap.alphas(), (0.0, 1.0));
    }

    #[test]
    fn progress_hover_spring_expands_critically_damped_to_2x_without_overshoot() {
        let mut fx = LyricsControlFx::default();
        fx.prime();
        assert!((fx.progress_scale() - 1.0).abs() < 1e-4);

        let mut max_seen = 1.0f32;
        for _ in 0..90 {
            fx.step(Some(LyricsControl::Progress), false, DT, false);
            max_seen = max_seen.max(fx.progress_scale());
        }
        assert!(fx.progress_scale() > 1.98, "scale={}", fx.progress_scale());
        assert!(max_seen <= 2.001, "critically damped must not overshoot: {max_seen}");

        // Dragging outside remains expanded at 2.0 until released.
        fx.step(Some(LyricsControl::Progress), true, DT, false);
        fx.step(None, true, DT, false);
        assert!(fx.progress_scale() > 1.98);

        for _ in 0..90 {
            fx.step(None, false, DT, false);
        }
        assert!((fx.progress_scale() - 1.0).abs() < 0.02);

        // `reduce_motion` snaps immediately.
        fx.step(Some(LyricsControl::Progress), false, DT, true);
        assert!((fx.progress_scale() - 2.0).abs() < 1e-4);
    }

    #[test]
    fn forced_held_progress_keeps_scale_expanded_when_pointer_outside() {
        let mut fx = LyricsControlFx::default();
        fx.prime();
        fx.set_forced_held(Some(LyricsControl::Progress));
        for _ in 0..90 {
            fx.step(None, true, DT, false);
        }
        assert!(
            fx.progress_scale() > 1.98,
            "forced drag must stay expanded even with over=None: scale={}",
            fx.progress_scale()
        );
        fx.set_forced_held(None);
        for _ in 0..90 {
            fx.step(None, false, DT, false);
        }
        assert!((fx.progress_scale() - 1.0).abs() < 0.02);
    }
}
