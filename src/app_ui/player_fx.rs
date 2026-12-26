//! Small motions of the player bar and the compact dock: button presses, skips, play/pause,
//! shuffle and repeat, volume, and the change from one song to the next.
use super::*;
use crate::lyrics::Spring1D;

/// Values between 0 and 1 that follow a state of the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app_ui) enum Fx {
    PressShuffle,
    PressPrev,
    PressPlay,
    PressNext,
    PressRepeat,
    Shuffle,
    Repeat,
    /// 0 shows the play glyph, 1 the pause glyph.
    Pause,
    /// 1 shows the spinner in place of the glyph.
    Spinner,
    Volume,
    Muted,
    /// Switches of the more popover.
    ExclusiveSwitch,
    DesktopLyricsSwitch,
}

const FX_COUNT: usize = Fx::DesktopLyricsSwitch as usize + 1;
/// Songs that start sooner than this never show a spinner.
const SPINNER_DELAY_SEC: f32 = 0.16;
const SKIP_SEC: f32 = 0.34;
const SONG_SEC: f32 = 0.42;
const COVER_SEC: f32 = 0.34;
/// How long the old cover may stand in for one that is still loading.
const COVER_WAIT_SEC: f32 = 0.6;
/// How far titles slide in and out.
const SONG_SLIDE_DIP: f32 = 18.0;
const VOLUME_NOTE_SEC: f32 = 0.9;
const VOLUME_NOTE_FADE_SEC: f32 = 0.2;

/// What the player looks like now; `PlayerFx::step` moves towards it.
pub(in crate::app_ui) struct FxTargets<'a> {
    pub playing: bool,
    pub loading: bool,
    pub shuffle: bool,
    pub repeat: bool,
    pub volume: f32,
    pub volume_dragged: bool,
    pub exclusive_output: bool,
    pub desktop_lyrics: bool,
    pub title: &'a str,
    pub artist: &'a str,
    pub cover: Option<&'a str>,
    pub cover_ready: bool,
    /// No motion: it is switched off, or the player is out of sight.
    pub snap: bool,
}

pub(in crate::app_ui) struct PlayerFx {
    springs: [Spring1D; FX_COUNT],
    /// Run of the previous and next arrows, 1 at rest.
    skip: [f32; 2],
    loading_sec: f32,
    /// -1 when the user went back, so the titles slide the other way.
    song_dir: f32,
    song: (String, String),
    /// Title and second line as drawn last.
    shown: (String, String),
    leaving: (String, String),
    song_t: f32,
    cover: Option<String>,
    cover_leaving: Option<String>,
    cover_t: f32,
    cover_wait: f32,
    volume_note: f32,
    /// The inline volume control as drawn last (wheel target).
    pub volume_slot: RectF,
    /// Outline of the bar, if this frame has one, and its radius.
    pub bar_slot: Option<(RectF, f32)>,
    /// Place and radius of the cover in the bar, if this frame has one.
    pub cover_slot: Option<(RectF, f32)>,
    /// Where the cover is on its way between the bar and the lyrics page.
    pub cover_away: Option<RectF>,
    /// How far the bar has grown into the lyrics page, 0 to 1. Stays 0 where the page only fades.
    pub grown: f32,
    /// What it grows into: the window and the radius of its corners.
    pub window: (RectF, f32),
}

/// Outline and radius of the player bar on its way (`t` is 0) to filling the window (`t` is 1).
pub(in crate::app_ui) fn grown_bar(bar: (RectF, f32), window: (RectF, f32), t: f32) -> (RectF, f32) {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    let ((from, from_radius), (to, to_radius)) = (bar, window);
    let card = RectF::new(mix(from.x, to.x), mix(from.y, to.y), mix(from.w, to.w), mix(from.h, to.h));
    (card, mix(from_radius, to_radius))
}

impl Default for PlayerFx {
    fn default() -> Self {
        Self {
            springs: [Spring1D::paced(0.0, pace::CONTROL); FX_COUNT],
            skip: [1.0; 2],
            loading_sec: 0.0,
            song_dir: 1.0,
            song: Default::default(),
            shown: Default::default(),
            leaving: Default::default(),
            song_t: 1.0,
            cover: None,
            cover_leaving: None,
            cover_t: 1.0,
            cover_wait: 0.0,
            volume_note: 0.0,
            volume_slot: RectF::default(),
            bar_slot: None,
            cover_slot: None,
            cover_away: None,
            grown: 0.0,
            window: Default::default(),
        }
    }
}

impl PlayerFx {
    pub fn get(&self, fx: Fx) -> f32 {
        self.springs[fx as usize].value
    }

    fn aim(&mut self, fx: Fx, target: f32, pace: LrSpring) {
        self.springs[fx as usize].aim(target, pace);
    }

    /// Opacity of the lyrics page's background over the glass of the growing bar.
    pub fn page_cover(&self) -> f32 {
        smoothstep(0.03, 0.34, self.grown)
    }

    /// Opacity of what stands on the lyrics page. It is gone before the page is small enough to cut
    /// it off.
    pub fn page_content(&self) -> f32 {
        smoothstep(0.6, 1.0, self.grown)
    }

    /// Opacity of the buttons and texts of the bar, which come once the cover is back among them.
    pub fn bar_content(&self) -> f32 {
        1.0 - smoothstep(0.01, 0.15, self.grown)
    }

    /// Registers the bar for this frame and returns the outline of its glass: on the way to the
    /// lyrics page it grows, and there is none once the page covers it.
    pub fn place_bar(&mut self, rect: RectF, radius: f32) -> Option<(RectF, f32)> {
        self.bar_slot = Some((rect, radius));
        if self.grown <= 0.0 {
            return Some((rect, radius));
        }
        (self.page_cover() < 1.0).then(|| grown_bar((rect, radius), self.window, self.grown))
    }

    /// Glyph size of a button: gives way under the pointer and springs back on release.
    pub fn press_scale(&mut self, fx: Fx, pressed: bool) -> f32 {
        if pressed {
            self.aim(fx, 1.0, pace::PRESS);
        } else {
            self.aim(fx, 0.0, pace::RELEASE);
        }
        1.0 - 0.16 * self.get(fx)
    }

    pub fn skipped(&mut self, forward: bool) {
        self.skip[usize::from(forward)] = 0.0;
        self.song_dir = if forward { 1.0 } else { -1.0 };
    }

    /// Run of the previous / next arrows for `draw_skip_icon`.
    pub fn skip_t(&self, forward: bool) -> f32 {
        pace::settle(self.skip[usize::from(forward)])
    }

    /// Shows the volume in numbers for a moment.
    pub fn note_volume(&mut self) {
        self.volume_note = VOLUME_NOTE_SEC;
    }

    pub fn volume_note_alpha(&self) -> f32 {
        (self.volume_note / VOLUME_NOTE_FADE_SEC).clamp(0.0, 1.0)
    }

    /// Whether loading takes long enough to be worth showing.
    pub fn loading_shown(&self) -> bool {
        self.loading_sec >= SPINNER_DELAY_SEC
    }

    pub fn is_animating(&self) -> bool {
        self.springs.iter().any(|s| s.value != s.target || s.velocity != 0.0)
            || self.skip.iter().any(|&t| t < 1.0)
            || self.song_t < 1.0
            || self.cover_t < 1.0
            || self.cover_wait > 0.0
            || self.volume_note > 0.0
            || (self.loading_sec > 0.0 && !self.loading_shown())
    }

    pub fn step(&mut self, dt: f32, to: &FxTargets) {
        self.loading_sec = match (to.loading, to.snap) {
            (false, _) => 0.0,
            (true, true) => SPINNER_DELAY_SEC,
            (true, false) => (self.loading_sec + dt).min(SPINNER_DELAY_SEC),
        };
        let on = |b: bool| if b { 1.0 } else { 0.0 };
        for (fx, target) in [
            (Fx::Shuffle, on(to.shuffle)),
            (Fx::Repeat, on(to.repeat)),
            (Fx::Pause, on(to.playing)),
            (Fx::Spinner, on(self.loading_shown())),
            (Fx::Muted, on(to.volume <= 0.005)),
            (Fx::ExclusiveSwitch, on(to.exclusive_output)),
            (Fx::DesktopLyricsSwitch, on(to.desktop_lyrics)),
        ] {
            self.aim(fx, target, pace::CONTROL);
        }
        self.aim(Fx::Volume, to.volume, pace::CONTROL);
        if to.volume_dragged {
            self.springs[Fx::Volume as usize].snap(to.volume);
        }
        for s in &mut self.springs {
            if to.snap {
                s.snap(s.target);
            } else {
                s.step(dt);
                if (s.value - s.target).abs() < 0.002 && s.velocity.abs() < 0.03 {
                    s.snap(s.target);
                }
            }
        }
        for t in &mut self.skip {
            *t = if to.snap { 1.0 } else { (*t + dt / SKIP_SEC).min(1.0) };
        }
        self.volume_note = (self.volume_note - dt).max(0.0);

        if self.song.0 != to.title || self.song.1 != to.artist {
            self.song = (to.title.to_string(), to.artist.to_string());
            self.leaving = std::mem::take(&mut self.shown);
            self.song_t = 0.0;
        }
        self.song_t = if to.snap { 1.0 } else { (self.song_t + dt / SONG_SEC).min(1.0) };
        if self.song_t >= 1.0 {
            self.song_dir = 1.0;
        }

        self.cover_t = (self.cover_t + dt / COVER_SEC).min(1.0);
        if self.cover.as_deref() == to.cover {
            self.cover_wait = 0.0;
        } else {
            self.cover_wait += dt;
            if to.snap || to.cover_ready || self.cover_wait >= COVER_WAIT_SEC {
                self.cover_leaving = std::mem::replace(&mut self.cover, to.cover.map(str::to_string));
                self.cover_t = 0.0;
                self.cover_wait = 0.0;
            }
        }
        if to.snap {
            self.cover_t = 1.0;
        }
        if self.cover_t >= 1.0 {
            self.cover_leaving = None;
        }
    }
}

impl AppUi {
    pub(in crate::app_ui) fn current_volume(&self) -> f32 {
        self.smtc
            .volume
            .unwrap_or(self.settings.playback_volume)
            .clamp(0.0, 1.0) as f32
    }

    pub(in crate::app_ui) fn step_player_fx(&mut self, r: &D2DRenderer, dt: f32) {
        let out_of_sight = self.minimal_mode
            || self.is_window_minimized
            || self.bili_video_stage.open
            || (self.show_lyrics_overlay && self.lyrics_open_spring.value >= 0.996);
        let cover = self.smtc.artwork_url.as_deref().filter(|u| !u.is_empty());
        let to = FxTargets {
            playing: self.smtc.status == "Playing",
            loading: self.playback_loading,
            shuffle: self.shuffle_on,
            repeat: self.repeat_mode.is_active() || self.repeat_on,
            volume: self.current_volume(),
            volume_dragged: matches!(
                self.active_drag,
                Some(
                    ActiveDrag::PopoverVolume(_)
                        | ActiveDrag::VerticalVolume(_)
                        | ActiveDrag::LyricsVolume(_)
                )
            ),
            exclusive_output: if self.is_am_exclusive_ui_eligible() {
                self.settings.am_exclusive_enabled
            } else {
                self.settings.local_bitperfect_enabled
            },
            desktop_lyrics: self.settings.desktop_lyrics_enabled,
            title: &self.smtc.title,
            artist: &self.smtc.artist,
            cover,
            cover_ready: cover.is_none_or(|u| r.has_artwork(u, false)),
            snap: self.settings.reduce_motion || out_of_sight,
        };
        self.player_fx.step(dt, &to);
        if !self.show_queue_popover && self.queue_popover_anim_t <= 0.008 {
            // The next time it opens at the current song again.
            self.queue_fx = QueueFx::default();
        }
    }

    /// Play/pause glyph, or the spinner while a song is loading.
    pub(in crate::app_ui) fn draw_play_state(
        &self,
        r: &D2DRenderer,
        glyph: RectF,
        spinner_radius: f32,
        color: Color,
        scale: f32,
    ) {
        let wait = self.player_fx.get(Fx::Spinner).clamp(0.0, 1.0);
        if wait > 0.004 {
            r.draw_loading_spinner(
                glyph.center_x(),
                glyph.center_y(),
                spinner_radius * (0.7 + 0.3 * wait),
                self.spinner_phase,
                color.with_alpha(color.a * wait),
            );
        }
        r.draw_play_pause_icon(
            glyph,
            color.with_alpha(color.a * (1.0 - wait)),
            self.player_fx.get(Fx::Pause),
            scale * (1.0 - 0.4 * wait),
        );
    }

    /// Cover of the current song; the one before it fades away underneath.
    pub(in crate::app_ui) fn draw_player_cover(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        radius: f32,
    ) {
        if let Some(u) = self.smtc.artwork_url.clone() {
            self.request_artwork_sized(r, &u, false, 160);
        }
        self.player_fx.cover_slot = Some((rect, radius));
        // The lyrics page takes the cover along from its first frame on.
        let taken = self.player_fx.grown > 0.0
            && self
                .smtc
                .artwork_url
                .as_deref()
                .is_some_and(|k| r.has_artwork(k, true) || r.has_artwork(k, false));
        if taken || self.player_fx.cover_away.is_some() {
            return;
        }
        let fx = &self.player_fx;
        let t = pace::settle(fx.cover_t);
        let paint = |r: &D2DRenderer, url: Option<&str>, alpha: f32| {
            if alpha > 0.004
                && !url.is_some_and(|u| r.draw_rounded_artwork(u, false, rect, radius, alpha))
            {
                let fill = Theme::control_fill();
                r.fill_rounded_rect(rect, radius, fill.with_alpha(fill.a * alpha));
                let ink = Theme::text_muted();
                r.draw_icon(
                    SfIcon::MusicNote,
                    rect.inset(rect.w * 0.26, rect.h * 0.26),
                    ink.with_alpha(ink.a * alpha),
                );
            }
        };
        if t < 1.0 {
            // A new cover covers the old one; a placeholder is see-through, so the old one leaves.
            let covers = fx.cover.as_deref().is_some_and(|u| r.has_artwork(u, false));
            paint(r, fx.cover_leaving.as_deref(), if covers { 1.0 } else { 1.0 - t });
        }
        paint(r, fx.cover.as_deref(), t);
    }

    /// Offset and opacity of the arriving song's texts; the leaving ones are drawn here.
    /// Remembers `title` and `sub` for the next change.
    pub(in crate::app_ui) fn draw_leaving_song(
        &mut self,
        r: &mut D2DRenderer,
        title: (&str, RectF, f32, u16),
        sub: (&str, RectF, f32),
    ) -> (f32, f32) {
        let fx = &mut self.player_fx;
        if fx.shown.0 != title.0 || fx.shown.1 != sub.0 {
            fx.shown = (title.0.to_string(), sub.0.to_string());
        }
        if fx.song_t >= 1.0 {
            return (0.0, 1.0);
        }
        let e = pace::settle(fx.song_t);
        let gone = (fx.song_t / 0.32).min(1.0);
        if gone < 1.0 {
            let dx = -fx.song_dir * SONG_SLIDE_DIP * e;
            let at = |rect: RectF| RectF::new(rect.x + dx, rect.y, rect.w, rect.h);
            let fade = |c: Color| c.with_alpha(c.a * (1.0 - gone));
            r.draw_text_raw(
                &fx.leaving.0,
                at(title.1),
                title.2,
                title.3,
                fade(Theme::text_primary()),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                &fx.leaving.1,
                at(sub.1),
                sub.2,
                400,
                fade(Theme::text_secondary()),
                TextAlign::Left,
                true,
                false,
            );
        }
        let here = ((fx.song_t - 0.18) / 0.62).clamp(0.0, 1.0);
        (fx.song_dir * SONG_SLIDE_DIP * (1.0 - e), here)
    }

    /// Small switch of the more popover.
    pub(in crate::app_ui) fn draw_menu_switch(&self, r: &D2DRenderer, rect: RectF, fx: Fx) {
        let t = self.player_fx.get(fx).clamp(0.0, 1.0);
        let on = Theme::signal_green().with_alpha(0.92);
        r.fill_rounded_rect(rect, rect.h * 0.5, Theme::ink(0.18).lerp(on, t));
        let pad = rect.h * 0.5;
        let x = rect.x + pad + (rect.w - 2.0 * pad) * t;
        r.fill_circle(x, rect.center_y(), pad - 2.5, Color::rgb(255, 255, 255));
    }

    /// Small label above a slider's knob. `bottom` is its lower edge; it stays within `span`.
    pub(in crate::app_ui) fn draw_value_bubble(
        r: &mut D2DRenderer,
        text: &str,
        cx: f32,
        bottom: f32,
        span: (f32, f32),
        alpha: f32,
    ) {
        if alpha <= 0.01 {
            return;
        }
        let w = text.len() as f32 * 6.6 + 14.0;
        let x = (cx - w * 0.5).clamp(span.0, (span.1 - w).max(span.0));
        let rect = RectF::new(x, bottom - 20.0, w, 20.0);
        let (fill, rim) = if Theme::is_light() {
            (Color::rgb(255, 255, 255), Color::rgba(0, 0, 0, 0.12))
        } else {
            (Color::rgb(68, 68, 72), Color::rgba(255, 255, 255, 0.16))
        };
        r.fill_rounded_rect(rect, 10.0, fill.with_alpha(alpha));
        r.stroke_rounded_rect_inset(rect, 10.0, rim.with_alpha(rim.a * alpha), 1.0);
        let ink = Theme::text_primary();
        r.draw_mono_text_volatile(
            text,
            rect,
            10.8,
            600,
            ink.with_alpha(ink.a * alpha),
            TextAlign::Center,
            true,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song<'a>(title: &'a str, cover: Option<&'a str>) -> FxTargets<'a> {
        FxTargets {
            playing: true,
            loading: false,
            shuffle: true,
            repeat: false,
            volume: 0.5,
            volume_dragged: false,
            exclusive_output: false,
            desktop_lyrics: true,
            title,
            artist: "Artist",
            cover,
            cover_ready: true,
            snap: false,
        }
    }

    fn settle(fx: &mut PlayerFx, to: &FxTargets, dt: f32) -> f32 {
        let mut sec = 0.0;
        loop {
            fx.step(dt, to);
            sec += dt;
            if !fx.is_animating() {
                return sec;
            }
            assert!(sec < 1.5, "never comes to rest at dt {dt}");
        }
    }

    #[test]
    fn every_motion_ends_exactly_on_its_state_at_any_frame_rate() {
        for hz in [30.0f32, 60.0, 120.0, 144.0, 240.0] {
            let dt = 1.0 / hz;
            let mut fx = PlayerFx::default();
            settle(&mut fx, &song("A", Some("a")), dt);
            assert_eq!(fx.get(Fx::Pause), 1.0);
            assert_eq!(fx.get(Fx::Shuffle), 1.0);
            assert_eq!(fx.get(Fx::Volume), 0.5);
            fx.skipped(true);
            fx.note_volume();
            assert!(fx.press_scale(Fx::PressNext, true) == 1.0 && fx.is_animating());
            settle(&mut fx, &song("B", Some("b")), dt);
            assert!((fx.press_scale(Fx::PressNext, true) - 0.84).abs() < 1e-6);
            fx.press_scale(Fx::PressNext, false);
            settle(&mut fx, &song("B", Some("b")), dt);
            assert_eq!(fx.press_scale(Fx::PressNext, false), 1.0);
            assert_eq!((fx.skip_t(true), fx.song_t, fx.cover_t), (1.0, 1.0, 1.0));
            assert!(fx.cover_leaving.is_none());
        }
    }

    #[test]
    fn page_and_bar_never_show_their_texts_over_each_other() {
        let mut fx = PlayerFx::default();
        for i in 0..=100 {
            fx.grown = i as f32 / 100.0;
            assert!(fx.bar_content() == 0.0 || fx.page_cover() < 1.0, "at {i} %");
            assert!(fx.page_content() == 0.0 || (fx.bar_content(), fx.page_cover()) == (0.0, 1.0));
        }
        assert_eq!(fx.page_content(), 1.0);
        fx.grown = 0.0;
        assert_eq!((fx.bar_content(), fx.page_cover(), fx.page_content()), (1.0, 0.0, 0.0));

        // One outline of glass: the bar's own, then the growing one, then the page covers it.
        let bar = (RectF::new(300.0, 740.0, 700.0, 56.0), 28.0);
        fx.window = (RectF::new(0.0, 0.0, 1280.0, 820.0), 12.0);
        assert_eq!(fx.place_bar(bar.0, bar.1), Some(bar));
        fx.grown = 0.1;
        assert!(fx.place_bar(bar.0, bar.1).is_some_and(|(r, _)| r.w > bar.0.w && r.h > bar.0.h));
        fx.grown = 0.5;
        assert_eq!(fx.place_bar(bar.0, bar.1), None);
        assert_eq!(fx.bar_slot, Some(bar), "the way back is known");
    }

    #[test]
    fn a_short_load_shows_no_spinner_and_a_long_one_does() {
        let mut fx = PlayerFx::default();
        settle(&mut fx, &song("A", None), 0.016);
        let loading = FxTargets { loading: true, ..song("A", None) };
        for _ in 0..6 {
            fx.step(0.016, &loading);
            assert!(fx.is_animating(), "waiting for the spinner must keep frames coming");
        }
        assert_eq!(fx.get(Fx::Spinner), 0.0);
        settle(&mut fx, &loading, 0.016);
        assert_eq!(fx.get(Fx::Spinner), 1.0);
    }

    #[test]
    fn the_old_cover_stays_until_the_new_one_is_there_but_not_for_ever() {
        let mut fx = PlayerFx::default();
        settle(&mut fx, &song("A", Some("a")), 0.016);
        let waiting = FxTargets { cover_ready: false, ..song("B", Some("b")) };
        fx.step(0.1, &waiting);
        assert_eq!(fx.cover.as_deref(), Some("a"));
        fx.step(0.016, &song("B", Some("b")));
        assert_eq!((fx.cover.as_deref(), fx.cover_leaving.as_deref()), (Some("b"), Some("a")));
        settle(&mut fx, &song("B", Some("b")), 0.016);
        settle(&mut fx, &FxTargets { cover_ready: false, ..song("C", Some("c")) }, 0.016);
        assert_eq!(fx.cover.as_deref(), Some("c"));
    }

    #[test]
    fn reduced_motion_and_hidden_players_move_at_once() {
        let mut fx = PlayerFx::default();
        fx.step(0.016, &FxTargets { snap: true, loading: true, ..song("A", Some("a")) });
        assert!(!fx.is_animating());
        assert_eq!((fx.get(Fx::Pause), fx.get(Fx::Spinner)), (1.0, 1.0));
    }
}
