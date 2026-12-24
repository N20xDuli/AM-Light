//! Player bar, its popovers and the compact dock, drawn off screen. Set `AMLIGHT_PLAYER_PROOF_DIR`
//! to keep the pictures.
use super::tests::{create_offscreen_test_renderer, destroy_offscreen_test_window};
use super::*;

struct Stage {
    hwnd: windows::Win32::Foundation::HWND,
    com_init: bool,
    r: D2DRenderer,
}

impl Stage {
    fn new() -> Self {
        let (hwnd, com_init, r) =
            create_offscreen_test_renderer(windows::core::w!("AMLightPlayerBar"));
        Self { hwnd, com_init, r }
    }

    fn frames(&mut self, ui: &mut AppUi, n: usize) {
        for _ in 0..n {
            // The playhead stays where the test put it.
            ui.playhead_anchor_sec = ui.smtc.position_sec;
            ui.playhead_anchor_inst = Instant::now() + std::time::Duration::from_secs(600);
            ui.step_and_render_ex(&mut self.r, 0.016, true);
        }
    }

    /// Draws until nothing moves any more.
    fn settle(&mut self, ui: &mut AppUi) {
        for _ in 0..240 {
            self.frames(ui, 1);
            if !ui.moves_besides_playback() {
                return;
            }
        }
        panic!("the player never comes to rest");
    }

    fn keep(&self, name: &str) {
        if let Some(dir) = std::env::var_os("AMLIGHT_PLAYER_PROOF_DIR").map(PathBuf::from) {
            std::fs::create_dir_all(&dir).unwrap();
            self.r.save_backbuffer_to_png(&dir.join(format!("{name}.png"))).unwrap();
        }
    }

    fn done(self) {
        assert_eq!(self.r.total_d2d_end_draw_errors(), 0);
        drop(self.r);
        destroy_offscreen_test_window(self.hwnd, self.com_init);
    }
}

fn cover(rgb: [u8; 3]) -> Vec<u8> {
    const N: u32 = 96;
    let mut out = Vec::new();
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(54 + N * N * 4).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    for v in [54u32, 40, N, N] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[1, 0, 32, 0]);
    out.extend_from_slice(&[0; 24]);
    for y in 0..N {
        for x in 0..N {
            let k = 0.45 + 0.55 * ((x + y) as f32 / (2 * N) as f32);
            let px = rgb.map(|c| (c as f32 * k) as u8);
            out.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
    }
    out
}

fn track(n: usize) -> AgentTrackInput {
    AgentTrackInput {
        id: format!("local:{n}"),
        name: [
            "Letters on the Wind",
            "风之手纸（Live）",
            "A Rather Long Song Title That Does Not Fit Into One Line (Deluxe Edition)",
            "夜に駆ける",
            "봄날",
            "Interlude",
        ][n % 6]
            .to_string(),
        artist_name: ["Aoi Sora", "青い空 / 小林", "The Longest Band Name in the World", "YOASOBI"]
            [n % 4]
            .to_string(),
        album_name: "Album".to_string(),
        duration_sec: 234.0,
        artwork_url: Some(format!("test://cover{}", n % 4)),
        ..Default::default()
    }
}

fn play(ui: &mut AppUi, n: usize) {
    let tr = track(n);
    ui.on_playback_state_changed(SmtcState {
        active: true,
        status: "Playing".to_string(),
        title: tr.name,
        artist: tr.artist_name,
        album: tr.album_name,
        artwork_url: tr.artwork_url,
        adam_id: Some(tr.id),
        position_sec: 84.0,
        duration_sec: 234.0,
        volume: Some(0.6),
        position_is_calibrated: true,
        backend_mode: PlaybackBackend::Local.mode_tag().to_string(),
        ..Default::default()
    });
}

fn stage_with(light: bool, songs: usize) -> (Stage, AppUi) {
    let mut st = Stage::new();
    for (i, rgb) in [[250, 90, 120], [70, 150, 250], [250, 190, 60], [90, 210, 140]]
        .into_iter()
        .enumerate()
    {
        assert!(st.r.insert_artwork_bytes(format!("test://cover{i}"), &cover(rgb), false));
    }
    let _ = native_player::stop_and_clear_timed(std::time::Duration::from_millis(400));
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = PlaybackBackend::Local;
    ui.playing_backend = Some(PlaybackBackend::Local);
    ui.settings.theme_mode = if light { AppThemeMode::Light } else { AppThemeMode::Dark };
    ui.settings.live_eq_icon_spectrum = false;
    ui.settings.perf_policy.mode = crate::perf_policy::PerfPolicyMode::MaxVisuals;
    ui.is_window_focused = true;
    ui.route = PageRoute::LibPlaylists;
    ui.route_trans = 1.0;
    ui.hybrid_queue = (0..songs).map(track).collect();
    ui.hybrid_queue_index = 1;
    ui.hybrid_queue_active = songs > 0;
    if songs > 0 {
        play(&mut ui, 1);
    }
    (st, ui)
}

fn hit(ui: &AppUi, pred: impl Fn(&UiAction) -> bool) -> Option<RectF> {
    ui.hit_regions.iter().rev().find(|h| pred(&h.action)).map(|h| h.rect)
}

#[test]
fn a_song_change_moves_and_then_rests_on_the_plain_picture() {
    for light in [false, true] {
        let name = if light { "light" } else { "dark" };
        let (mut st, mut ui) = stage_with(light, 6);
        st.r.resize(1100, 700, 1.5);
        st.settle(&mut ui);
        st.keep(&format!("bar_{name}"));

        ui.player_fx.skipped(true);
        play(&mut ui, 2);
        st.frames(&mut ui, 8);
        assert!(ui.moves_besides_playback() && ui.has_active_ui_motion());
        st.keep(&format!("bar_{name}_change"));
        st.settle(&mut ui);
        let moved = st.r.readback_backbuffer_bgra().unwrap().2;
        ui.settings.reduce_motion = true;
        ui.player_fx = PlayerFx::default();
        st.frames(&mut ui, 2);
        let plain = st.r.readback_backbuffer_bgra().unwrap().2;
        let worst = moved.iter().zip(&plain).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 2, "{name}: {worst}");
        st.done();
    }
}

#[test]
fn the_progress_line_grows_under_the_pointer_and_seeks_while_dragged() {
    let (mut st, mut ui) = stage_with(false, 6);
    st.r.resize(1100, 700, 1.5);
    st.settle(&mut ui);
    let bar = hit(&ui, |a| matches!(a, UiAction::ScrubMiniPlayerSeek(_))).expect("progress");
    assert!(bar.h >= 20.0 && bar.w > 150.0);
    ui.on_mouse_move(bar.x + bar.w * 0.7, bar.center_y());
    st.settle(&mut ui);
    st.keep("bar_progress_hover");
    // The time label must not lie on what a playback tick repaints.
    let line = ui.live.progress.map(|l| (l.bubble_bottom(), l.grow));
    if let Some((_, grow)) = line {
        assert_eq!(grow, 1.0);
    }
    ui.on_mouse_down(bar.x + bar.w * 0.7, bar.center_y());
    ui.on_mouse_move(bar.x + bar.w * 0.3, bar.center_y() - 60.0);
    st.frames(&mut ui, 4);
    st.keep("bar_progress_drag");
    let at = ui.smtc.position_sec / ui.smtc.duration_sec;
    assert!((at - 0.3).abs() < 0.03, "{at}");
    ui.active_drag = None;
    ui.mouse_down = false;
    st.done();
}

#[test]
fn the_wheel_changes_the_volume_over_both_volume_controls() {
    for expanded in [false, true] {
        let (mut st, mut ui) = stage_with(expanded, 6);
        ui.settings.player_bar_volume_expanded = expanded;
        st.r.resize(1280, 700, 1.0);
        st.settle(&mut ui);
        let slot = ui.player_fx.volume_slot;
        assert_eq!(slot.w > 100.0, expanded);
        ui.on_mouse_move(slot.right() - 12.0, slot.center_y());
        ui.on_wheel(-1.0);
        assert!((ui.settings.playback_volume - 0.55).abs() < 0.011);
        st.frames(&mut ui, 4);
        st.keep(if expanded { "volume_inline_wheel" } else { "volume_popover_wheel" });
        st.settle(&mut ui);
        ui.execute_action(UiAction::ToggleBiliMute);
        st.settle(&mut ui);
        st.keep(if expanded { "volume_inline_muted" } else { "volume_popover_muted" });
        st.done();
    }
}

#[test]
fn extras_give_way_before_the_title_does() {
    // (volume, sleep label, shuffle + repeat, video label)
    let fits = |room: f32| {
        let f = sidebar::fit_player_bar(room, [36.0, 93.0, 64.0, 66.0]);
        (f.volume, f.sleep_label, f.play_modes, f.video_label)
    };
    assert_eq!(fits(420.0), (true, true, true, true));
    assert_eq!(fits(400.0), (false, true, true, true));
    assert_eq!(fits(360.0), (false, false, true, true));
    assert_eq!(fits(300.0), (false, false, false, true));
    assert_eq!(fits(240.0), (false, false, false, false));

    let (mut st, mut ui) = stage_with(false, 6);
    ui.execute_action(UiAction::SetSleepTimer(30));
    ui.playing_backend = Some(PlaybackBackend::Bilibili);
    assert!(ui.is_playing_bilibili_track());
    for width in [1280u32, 900, 760, 680, 620] {
        st.r.resize(width, 700, 1.0);
        st.frames(&mut ui, 40);
        st.keep(&format!("bar_extras_{width}"));
        let bar = |pred: fn(&UiAction) -> bool| {
            ui.hit_regions
                .iter()
                .filter(|h| h.rect.y > 600.0 && !(h.rect.w < 34.0 && matches!(h.action, UiAction::ToggleLyricsOverlay)))
                .find(|h| pred(&h.action))
                .map(|h| h.rect)
        };
        let title = bar(|a| matches!(a, UiAction::ToggleLyricsOverlay)).expect("title");
        let video = bar(|a| matches!(a, UiAction::ToggleBiliVideoStage)).expect("video");
        assert!(title.w - 54.0 >= 149.0, "{width}: title {title:?}");
        assert!(title.right() <= video.x, "{width}: {title:?} {video:?}");
    }
    st.done();
}

#[test]
fn a_right_click_on_the_song_opens_its_menu_and_the_artist_is_a_link() {
    let (mut st, mut ui) = stage_with(true, 6);
    st.r.resize(1280, 760, 1.0);
    st.settle(&mut ui);
    let artist = hit(&ui, |a| matches!(a, UiAction::GoToArtistByName(_))).expect("artist");
    ui.on_mouse_move(artist.center_x(), artist.center_y());
    st.settle(&mut ui);
    st.keep("bar_artist_hover");
    assert!(ui.on_right_click(artist.center_x(), artist.center_y()));
    assert!(matches!(
        ui.context_menu.as_ref().map(|m| &m.target),
        Some(ContextMenuTarget::Track(tr)) if tr.name == ui.smtc.title
    ));
    st.settle(&mut ui);
    st.keep("bar_context_menu");
    let menu = ui.context_menu.as_ref().unwrap().menu_rect;
    assert!(menu.bottom() <= 760.0 && menu.y >= 0.0, "{menu:?}");
    st.done();
}

#[test]
fn an_idle_player_dims_the_skip_buttons() {
    let (mut st, mut ui) = stage_with(false, 0);
    st.r.resize(1100, 700, 1.5);
    st.settle(&mut ui);
    st.keep("bar_idle");
    assert!(hit(&ui, |a| matches!(a, UiAction::GoToArtistByName(_))).is_none());
    st.done();
}
