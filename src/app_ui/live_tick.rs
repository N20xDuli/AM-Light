//! While music plays and nothing else moves, only the spectrum icons and the progress line are
//! repainted. Everything else keeps the pixels of the last full frame.
use super::*;

/// A full frame at least this often, in case something changed without asking for one.
const FULL_FRAME_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

#[derive(Default)]
pub(in crate::app_ui) struct LiveTick {
    /// Set by the main loop before a frame: `true` when no input or message came in since the
    /// last one. Without it every frame is drawn in full.
    pub hint: Option<bool>,
    pub progress: Option<MiniProgress>,
    scene: u64,
    full_at: Option<Instant>,
    drawn_levels: [f32; 5],
    drawn_progress: (i32, i32),
}

/// Progress line of the player bar with the times on both ends.
#[derive(Clone, Copy)]
pub(in crate::app_ui) struct MiniProgress {
    pub bar: RectF,
    pub labels: Option<(RectF, RectF)>,
    pub track_col: Color,
    pub fill_col: Color,
    /// 0 = thin line, 1 = thick line with a knob (under the pointer or being dragged).
    pub grow: f32,
}

const PROGRESS_KNOB_R: f32 = 5.0;

impl MiniProgress {
    fn center_y(&self) -> f32 {
        // Moves up a little so that the knob stays inside the bar.
        self.bar.center_y() - 1.5 * self.grow
    }

    /// Lower edge for a time label that never touches what `draw` repaints.
    pub fn bubble_bottom(&self) -> f32 {
        self.center_y().min(self.area().y) - 2.0
    }

    fn area(&self) -> RectF {
        let mut a = self.bar;
        if let Some((l, t)) = self.labels {
            a = RectF::new(l.x, l.y, t.right() - l.x, l.h);
        }
        let knob = PROGRESS_KNOB_R * self.grow;
        a.inset(-2.0 - knob, -2.0 - knob * 0.8)
    }

    pub fn draw(&self, r: &mut D2DRenderer, position_sec: f64, duration_sec: f64) {
        if let Some((left, right)) = self.labels {
            let elapsed = position_sec.clamp(0.0, duration_sec).floor();
            let remaining = format!("-{}", format_dur(duration_sec.floor() - elapsed));
            for (label, rect, align) in [
                (format_dur(elapsed), left, TextAlign::Left),
                (remaining, right, TextAlign::Right),
            ] {
                r.draw_mono_text_volatile(
                    &label,
                    rect,
                    9.5,
                    500,
                    Theme::text_secondary(),
                    align,
                    true,
                );
            }
        }
        let h = self.bar.h + 2.5 * self.grow;
        let bar = RectF::new(self.bar.x, self.center_y() - h * 0.5, self.bar.w, h);
        r.fill_rounded_rect(bar, h * 0.5, self.track_col);
        let frac = (position_sec / duration_sec).clamp(0.0, 1.0) as f32;
        crate::lyrics_view::draw_smooth_progress_fill(r, bar, frac, self.fill_col);
        if self.grow > 0.01 {
            r.fill_circle(
                bar.x + bar.w * frac,
                self.center_y(),
                PROGRESS_KNOB_R * self.grow,
                self.fill_col.with_alpha(1.0),
            );
        }
    }
}

impl AppUi {
    /// Tells the next frame whether anything happened since the last one.
    pub fn hint_live_tick(&mut self, untouched: bool) {
        self.live.hint = Some(untouched);
    }

    /// Whether playback is the only thing moving on the current page.
    pub(in crate::app_ui) fn fits_live_tick(&self) -> bool {
        self.smtc.status == "Playing"
            && !self.minimal_mode
            && !self.show_lyrics_overlay
            && self.route != PageRoute::Visualizer
            && !self.bili_video_stage.open
            && !self.narrow_sidebar_overlay_open
            && !self.local_more_menu_open
            && self.local_anim.more_popover_t <= 0.012
            && self.local_anim.playlist_popover_t <= 0.012
            && !self.show_volume_popover
            && self.volume_popover_anim_t <= 0.008
            && !self.local_batch.playlist_menu_open
            && self.local_folder_modal.is_none()
            && self.rendered_home_motion_cards.is_empty()
            && self.last_detail_motion_url.is_none()
            && !self.has_active_mini_player_marquee()
            && !self.moves_besides_playback()
    }

    fn live_scene(&self, r: &D2DRenderer) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (r.width_px, r.height_px, r.dpi_scale.to_bits()).hash(&mut h);
        (Theme::is_light(), self.surface_style().as_u8()).hash(&mut h);
        (self.is_window_focused, self.is_window_maximized, self.is_window_fullscreen).hash(&mut h);
        (self.scroll_y.to_bits(), self.sidebar_scroll_y.to_bits()).hash(&mut h);
        (self.mouse_pos.0.to_bits(), self.mouse_pos.1.to_bits(), self.mouse_down).hash(&mut h);
        self.smtc.adam_id.hash(&mut h);
        self.smtc.duration_sec.to_bits().hash(&mut h);
        (
            self.settings.player_bar_show_progress_time,
            self.settings.player_bar_volume_expanded,
        )
            .hash(&mut h);
        self.sleep_timer.short_badge().hash(&mut h);
        // At rest the sidebar shows the plain icon instead of the bars.
        self.eq_bars_smooth.iter().any(|&v| v > 0.02).hash(&mut h);
        h.finish()
    }

    /// Repaints only the moving parts. `false` asks for a full frame.
    pub(in crate::app_ui) fn try_live_tick(
        &mut self,
        r: &mut D2DRenderer,
        progress: (i32, i32),
    ) -> bool {
        if !r.live_ready()
            || self.live.full_at.is_none_or(|t| t.elapsed() >= FULL_FRAME_EVERY)
            || self.live.scene != self.live_scene(r)
        {
            return false;
        }
        let levels = self.eq_bars_smooth;
        let still = levels
            .iter()
            .zip(&self.live.drawn_levels)
            .all(|(a, b)| (a - b).abs() <= 0.004);
        if still && self.live.drawn_progress == progress {
            return true;
        }
        if !r.begin_live_tick() {
            return false;
        }
        self.draw_live_parts(r);
        r.present_live_tick();
        self.live.drawn_progress = progress;
        self.last_progress_pixel_bucket = progress.0;
        self.last_progress_sec_bucket = progress.1;
        true
    }

    /// End of a full frame: keeps what lies below the moving parts, then draws them.
    pub(in crate::app_ui) fn finish_live_frame(&mut self, r: &mut D2DRenderer) {
        r.finish_live_collect(self.live.progress.map(|p| p.area()));
        self.draw_live_parts(r);
        self.live.scene = self.live_scene(r);
        self.live.full_at = Some(Instant::now());
        self.live.drawn_progress = (-2, -2);
    }

    fn draw_live_parts(&mut self, r: &mut D2DRenderer) {
        r.draw_live_bars(&self.eq_bars_smooth);
        self.live.drawn_levels = self.eq_bars_smooth;
        if let Some(line) = self.live.progress {
            line.draw(r, self.smtc.position_sec, self.smtc.duration_sec);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_ui::tests::{create_offscreen_test_renderer, destroy_offscreen_test_window};

    fn playing_ui(route: PageRoute, style: UiSurfaceStyle) -> AppUi {
        let mut ui = AppUi::new(0);
        ui.settings.playback_backend = PlaybackBackend::Local;
        ui.playing_backend = Some(PlaybackBackend::Local);
        ui.settings.theme_mode = AppThemeMode::Light;
        ui.settings.ui_surface_style = style;
        // The live spectrum would follow whatever this computer is playing.
        ui.settings.live_eq_icon_spectrum = false;
        // Otherwise the glass fades out while the computer is busy.
        ui.settings.perf_policy.mode = crate::perf_policy::PerfPolicyMode::MaxVisuals;
        ui.is_window_focused = true;
        let songs: Vec<AgentTrackInput> = (0..60)
            .map(|i| AgentTrackInput {
                id: format!("local:{i}"),
                name: format!("Song {i}"),
                artist_name: "Artist".to_string(),
                ..Default::default()
            })
            .collect();
        ui.local_songs = songs.clone();
        ui.local_lib_rev = ui.local_lib_rev.wrapping_add(1);
        ui.lib_songs = songs;
        ui.on_playback_state_changed(SmtcState {
            active: true,
            status: "Playing".to_string(),
            title: "Song 1".to_string(),
            artist: "Artist".to_string(),
            adam_id: Some("local:1".to_string()),
            position_sec: 60.0,
            duration_sec: 240.0,
            position_is_calibrated: true,
            backend_mode: PlaybackBackend::Local.mode_tag().to_string(),
            ..Default::default()
        });
        ui.route = route;
        ui
    }

    /// One frame at exactly 1:00.5, so the bars come to rest and frames can be compared.
    fn frame(ui: &mut AppUi, r: &mut D2DRenderer, hint: Option<bool>) {
        ui.playhead_anchor_sec = 60.5;
        // Ahead of now, so the position does not depend on how long the frame takes.
        ui.playhead_anchor_inst = Instant::now() + std::time::Duration::from_secs(600);
        ui.live.hint = hint;
        ui.step_and_render_ex(r, 0.05, true);
    }

    fn pixels(r: &D2DRenderer) -> Vec<u8> {
        r.readback_backbuffer_bgra().expect("readback").2
    }

    fn largest_difference(a: &[u8], b: &[u8]) -> u8 {
        assert_eq!(a.len(), b.len());
        a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
    }

    #[test]
    fn ticks_during_playback_leave_the_same_picture_as_full_frames() {
        let (hwnd, com_init, small) =
            create_offscreen_test_renderer(windows::core::w!("AMLightLiveTick"));
        drop(small);
        let mut r = D2DRenderer::new(hwnd, 1500, 1000, 1.25).expect("D2DRenderer::new");
        for style in [
            UiSurfaceStyle::FrostedGlass,
            UiSurfaceStyle::LiquidGlass,
            UiSurfaceStyle::Solid,
        ] {
            for route in [
                PageRoute::LocalMusic,
                PageRoute::LibSongs,
                PageRoute::Settings,
                PageRoute::Home,
            ] {
                let what = format!("{style:?} {route:?}");
                let mut ui = playing_ui(route, style);
                for _ in 0..120 {
                    frame(&mut ui, &mut r, None);
                }
                assert!(ui.fits_live_tick(), "{what}: page should be at rest");
                frame(&mut ui, &mut r, None);
                let plain = pixels(&r);

                frame(&mut ui, &mut r, Some(true));
                assert!(r.live_ready(), "{what}: parts were not collected");
                let kept = pixels(&r);
                let d = largest_difference(&plain, &kept);
                assert!(d <= 1, "{what}: parts drawn last look different ({d})");

                // Every buffer of the chain gets other bars, then the first ones again.
                let (levels, at) = (ui.eq_bars_smooth, ui.smtc.position_sec);
                let before = r.frame_stats();
                for (n, scale) in [0.3f32, 0.9, 0.5, 0.2, 1.0].into_iter().enumerate() {
                    ui.eq_bars_smooth = levels.map(|v| (v * scale).max(0.05));
                    ui.smtc.position_sec = if scale == 1.0 { at } else { 90.0 + n as f64 };
                    ui.live.scene = ui.live_scene(&r);
                    ui.live.full_at = Some(Instant::now());
                    assert!(ui.try_live_tick(&mut r, (n as i32, 0)), "{what}: tick {n}");
                    if n == 0 {
                        assert_ne!(kept, pixels(&r), "{what}: tick changed nothing");
                    }
                }
                let after = r.frame_stats();
                assert_eq!(after.live_ticks - before.live_ticks, 5, "{what}");
                assert_eq!(after.present_full_frames, before.present_full_frames, "{what}");
                let d = largest_difference(&kept, &pixels(&r));
                assert!(d <= 1, "{what}: a tick left something behind ({d})");
            }
        }
        assert_eq!(r.total_d2d_end_draw_errors(), 0);
        drop(r);
        destroy_offscreen_test_window(hwnd, com_init);
    }

    #[test]
    fn input_and_overlays_bring_back_full_frames() {
        let (hwnd, com_init, small) =
            create_offscreen_test_renderer(windows::core::w!("AMLightLiveTickInput"));
        drop(small);
        let mut r = D2DRenderer::new(hwnd, 1500, 1000, 1.25).expect("D2DRenderer::new");
        let mut ui = playing_ui(PageRoute::LocalMusic, UiSurfaceStyle::FrostedGlass);
        for _ in 0..120 {
            frame(&mut ui, &mut r, None);
        }
        frame(&mut ui, &mut r, Some(true));
        let full = |r: &D2DRenderer| r.frame_stats().present_full_frames;
        let mut at = full(&r);
        let mut expect = |ui: &mut AppUi, r: &mut D2DRenderer, untouched, drawn, what: &str| {
            ui.live.full_at = Some(Instant::now());
            frame(ui, r, Some(untouched));
            assert_eq!(full(r) - at, drawn, "{what}");
            at = full(r);
        };
        expect(&mut ui, &mut r, true, 0, "nothing happened");
        expect(&mut ui, &mut r, false, 1, "a message came in");
        expect(&mut ui, &mut r, true, 0, "at rest again");
        ui.mouse_pos = (700.0, 500.0);
        expect(&mut ui, &mut r, true, 1, "the pointer moved");
        ui.set_banner("x".to_string(), false);
        expect(&mut ui, &mut r, true, 1, "a banner is open");
        drop(ui);
        drop(r);
        destroy_offscreen_test_window(hwnd, com_init);
    }

    #[test]
    fn a_position_report_alone_is_no_visible_change() {
        let (hwnd, com_init, mut r) =
            create_offscreen_test_renderer(windows::core::w!("AMLightPositionReport"));
        let mut ui = playing_ui(PageRoute::LocalMusic, UiSurfaceStyle::FrostedGlass);
        while ui.drain_messages(&mut r) {}
        let mut report = ui.smtc.clone();
        let send = |ui: &mut AppUi, r: &mut D2DRenderer, st: &crate::smtc::SmtcState| {
            let _ = ui.tx.send(AsyncMsg::PlaybackUpdated(st.clone()));
            ui.drain_messages(r)
        };
        // The first report may settle details such as the volume.
        send(&mut ui, &mut r, &report);
        report.position_sec += 0.4;
        assert!(!send(&mut ui, &mut r, &report), "only the position moved");
        report.title = "Another song".to_string();
        assert!(send(&mut ui, &mut r, &report), "a new song shows");
        report.status = "Paused".to_string();
        assert!(send(&mut ui, &mut r, &report), "pausing shows");
        drop(ui);
        drop(r);
        destroy_offscreen_test_window(hwnd, com_init);
    }

    #[test]
    fn empty_live_patches_skip_live_tick_without_present_errors() {
        let (hwnd, com_init, small) =
            create_offscreen_test_renderer(windows::core::w!("AMLightLiveTickEmpty"));
        drop(small);
        let mut r = D2DRenderer::new(hwnd, 1500, 1000, 1.25).expect("D2DRenderer::new");
        let mut ui = playing_ui(PageRoute::Settings, UiSurfaceStyle::Solid);
        ui.smtc.duration_sec = 0.0;
        ui.settings.sidebar_collapsed = true;
        ui.sidebar_open_spring.value = 0.0;
        ui.sidebar_open_spring.target = 0.0;
        ui.sidebar_open_spring.velocity = 0.0;
        for _ in 0..60 {
            frame(&mut ui, &mut r, None);
        }
        assert!(ui.fits_live_tick(), "settings page should be eligible for live tick");
        frame(&mut ui, &mut r, Some(true));
        assert!(!r.live_ready(), "empty live patches must not arm live tick");
        ui.eq_bars_smooth = [0.2, 0.4, 0.6, 0.4, 0.2];
        frame(&mut ui, &mut r, Some(true));
        assert_eq!(r.frame_stats().live_ticks, 0);
        assert_eq!(r.total_d2d_end_draw_errors(), 0);
        drop(ui);
        drop(r);
        destroy_offscreen_test_window(hwnd, com_init);
    }
}
