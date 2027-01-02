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

        // A title that fits, so that no marquee starts while the frames are drawn.
        ui.player_fx.skipped(true);
        play(&mut ui, 3);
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
        // The glass of the bar may differ by a few steps of 255, too little to see.
        assert!(worst <= 8, "{name}: {worst}");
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
    let artist = hit(&ui, |a| {
        matches!(
            a,
            UiAction::GoToArtistByName(_) | UiAction::OpenArtistMenu { .. }
        )
    })
    .expect("artist");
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
    assert!(hit(&ui, |a| {
        matches!(
            a,
            UiAction::GoToArtistByName(_) | UiAction::OpenArtistMenu { .. }
        )
    })
    .is_none());
    st.done();
}

#[test]
fn the_queue_shows_covers_and_makes_room_while_a_song_is_dragged() {
    for light in [false, true] {
        let name = if light { "light" } else { "dark" };
        let (mut st, mut ui) = stage_with(light, 24);
        ui.hybrid_queue_index = 3;
        play(&mut ui, 3);
        st.r.resize(1280, 760, 1.5);
        st.settle(&mut ui);
        ui.execute_action(UiAction::ToggleQueuePopover);
        st.settle(&mut ui);
        st.keep(&format!("queue_{name}"));
        // Opens at the current song, with the past ones above.
        let top = ui.queue_popover_rect.y + 40.0;
        assert!((ui.queue_row_y(3) - top).abs() < 30.0);
        assert!(ui.queue_row_y(4) - ui.queue_row_y(3) > ui.queue_row_y(5) - ui.queue_row_y(4));

        let x = ui.queue_popover_rect.x + 120.0;
        let (from, to) = (ui.queue_row_y(4) + 20.0, ui.queue_row_y(6) + 20.0);
        ui.on_mouse_down(x, from);
        ui.on_mouse_move(x, from + 30.0);
        st.frames(&mut ui, 3);
        assert!(ui.moves_besides_playback());
        ui.on_mouse_move(x, to);
        st.settle(&mut ui);
        st.keep(&format!("queue_{name}_drag"));
        ui.on_mouse_up(x, to);
        let ids: Vec<&str> = ui.hybrid_queue[4..7].iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["local:5", "local:6", "local:4"]);
        st.settle(&mut ui);

        // Held at the lower edge the list scrolls on by itself, also while paused.
        ui.smtc.status = "Paused".to_string();
        let y = ui.queue_row_y(5) + 20.0;
        ui.on_mouse_down(x, y);
        ui.on_mouse_move(x, ui.queue_popover_rect.bottom() - 6.0);
        let before = ui.queue_scroll_y;
        for _ in 0..30 {
            st.frames(&mut ui, 1);
            assert!(ui.needs_continuous_animation());
        }
        assert!(ui.queue_scroll_y > before + 150.0, "{before} {}", ui.queue_scroll_y);
        ui.cancel_pointer_drag();
        st.settle(&mut ui);

        // Removing a song closes the gap and comes to rest.
        ui.on_mouse_move(x, ui.queue_popover_rect.y + 120.0);
        st.settle(&mut ui);
        let row = ui
            .hit_regions
            .iter()
            .find_map(|h| match h.action {
                UiAction::RemoveQueueIndex(i) => Some(i),
                _ => None,
            })
            .expect("remove button");
        let len = ui.hybrid_queue.len();
        ui.execute_action(UiAction::RemoveQueueIndex(row));
        assert_eq!(ui.hybrid_queue.len(), len - 1);
        st.frames(&mut ui, 1);
        assert!(ui.moves_besides_playback());
        st.settle(&mut ui);
        st.done();
    }
}

#[test]
fn an_empty_queue_says_what_belongs_there() {
    let (mut st, mut ui) = stage_with(true, 0);
    st.r.resize(1100, 700, 1.0);
    ui.execute_action(UiAction::ToggleQueuePopover);
    st.settle(&mut ui);
    st.keep("queue_empty");
    st.done();
}

#[test]
fn the_compact_dock_follows_the_player() {
    for (songs, name) in [(6, "dock"), (0, "dock_idle")] {
        let (mut st, mut ui) = stage_with(songs == 0, songs);
        st.r.resize(440, 780, 1.5);
        st.settle(&mut ui);
        st.keep(name);
        if songs > 0 {
            ui.execute_action(UiAction::NextTrack);
            st.frames(&mut ui, 7);
            st.keep("dock_change");
            assert!(ui.moves_besides_playback());
        }
        st.done();
    }
}

#[test]
fn the_output_device_is_chosen_from_the_player_bar() {
    let (mut st, mut ui) = stage_with(true, 6);
    ui.devices = [("a", "Speakers (Realtek(R) Audio)", true), ("b", "耳机 (AirPods Pro)", false)]
        .map(|(id, name, is_default)| AudioOutputDevice {
            id: id.to_string(),
            name: name.to_string(),
            sample_rate: 48_000,
            bit_depth: 24,
            is_default,
            ..Default::default()
        })
        .to_vec();
    st.r.resize(1280, 760, 1.25);
    ui.execute_action(UiAction::ToggleMorePopover);
    st.settle(&mut ui);
    let row = hit(&ui, |a| matches!(a, UiAction::ToggleMorePopoverDevicesSubmenu)).expect("row");
    assert!(ui.more_popover_rect.y > 0.0 && row.h >= 40.0);
    ui.on_mouse_move(row.center_x(), row.center_y());
    st.settle(&mut ui);
    st.keep("more_devices");
    let device =
        hit(&ui, |a| matches!(a, UiAction::SelectOutputDevice(id) if id == "b")).expect("device");
    ui.on_mouse_move(device.center_x(), device.center_y());
    st.settle(&mut ui);
    ui.on_mouse_down(device.center_x(), device.center_y());
    ui.on_mouse_up(device.center_x(), device.center_y());
    assert!(!ui.settings.follow_system_default_output);
    assert_eq!(ui.settings.preferred_output_device_id, "b");
    st.settle(&mut ui);
    st.keep("more_devices_chosen");
    assert!(ui.show_more_popover, "the menu stays open to show the choice");
    ui.execute_action(UiAction::SelectFollowSystemDefaultOutput);
    st.done();
}

#[test]
fn reduced_motion_marks_the_playing_song_with_still_bars() {
    let (mut st, mut ui) = stage_with(false, 6);
    ui.settings.reduce_motion = true;
    st.r.resize(1100, 700, 1.0);
    st.frames(&mut ui, 2);
    let bars = ui.eq_bars_smooth;
    assert!(bars.iter().all(|&v| v > 0.3));
    st.frames(&mut ui, 5);
    assert_eq!(ui.eq_bars_smooth, bars);
    ui.smtc.status = "Paused".to_string();
    st.frames(&mut ui, 1);
    assert_eq!(ui.eq_bars_smooth, [0.0; 5]);
    assert!(!ui.needs_continuous_animation());
    st.done();
}

#[test]
fn multi_artist_link_opens_a_compact_artist_menu() {
    let (mut st, mut ui) = stage_with(false, 6);
    ui.smtc.artist = "周杰伦 & 温岚".to_string();
    st.r.resize(1280, 760, 1.0);
    st.settle(&mut ui);
    let link = hit(&ui, |a| matches!(a, UiAction::OpenArtistMenu { .. }))
        .expect("multi-artist link");
    ui.player_bar_artist_hit = link;
    ui.on_mouse_down(link.center_x(), link.center_y());
    ui.on_mouse_up(link.center_x(), link.center_y());
    st.frames(&mut ui, 2);
    assert!(ui.show_more_popover);
    assert_eq!(ui.more_popover_artists_only, ["周杰伦", "温岚"]);
    assert!(ui.artist_picker_modal.is_none(), "player bar uses a popover, not the modal");
    st.settle(&mut ui);
    st.keep("more_artist_menu");
    let pop = ui.more_popover_rect;
    assert!(
        (pop.center_x() - link.center_x()).abs() <= 60.0,
        "artist menu should sit near the clicked artist: pop={pop:?} link={link:?}"
    );
    let row = hit(&ui, |a| matches!(a, UiAction::GoToArtistExact(name) if name == "周杰伦"))
        .expect("artist row");
    ui.on_mouse_down(row.center_x(), row.center_y());
    ui.on_mouse_up(row.center_x(), row.center_y());
    st.settle(&mut ui);
    assert!(!ui.show_more_popover);
    assert_eq!(ui.test_artist_lookup.as_deref(), Some("周杰伦"));
    st.done();
}

#[test]
fn more_popover_centres_on_the_dots_and_opens_its_submenu_to_the_right() {
    let (mut st, mut ui) = stage_with(false, 6);
    ui.smtc.artist = "周杰伦 & 温岚".to_string();
    st.r.resize(1280, 760, 1.0);
    st.settle(&mut ui);
    let more_btn = hit(&ui, |a| matches!(a, UiAction::ToggleMorePopover)).expect("more");
    ui.execute_action(UiAction::ToggleMorePopover);
    st.settle(&mut ui);
    let pop = ui.more_popover_rect;
    assert!(pop.center_x() <= more_btn.center_x() + 2.0);
    assert!(more_btn.center_x() - pop.center_x() <= pop.w);
    hit(&ui, |a| matches!(a, UiAction::ToggleMorePopoverGotoSubmenu))
        .expect("go to row");
    ui.execute_action(UiAction::ToggleMorePopoverGotoSubmenu);
    st.settle(&mut ui);
    st.keep("more_popover_centred");
    let sub = ui.more_popover_submenu_rect;
    assert!(sub.w > 100.0 && sub.h > 40.0);
    assert!(
        sub.x >= pop.right() - 1.0,
        "submenu must open to the right matching its chevron: pop={pop:?} sub={sub:?}"
    );
    st.done();
}

#[test]
fn player_bar_toggles_share_the_active_style_and_the_glow_option() {
    for glow in [false, true] {
        let (mut st, mut ui) = stage_with(false, 6);
        st.r.resize(1280, 760, 1.0);
        ui.settings.desktop_lyrics_enabled = true;
        ui.settings.player_bar_toggle_glow = glow;
        ui.execute_action(UiAction::ToggleShuffleMode);
        st.settle(&mut ui);
        let dl = hit(&ui, |a| matches!(a, UiAction::ToggleDesktopLyrics))
            .expect("desktop lyrics button");
        assert!(dl.w >= 32.0 && dl.h >= 32.0);
        let before = ui.settings.player_bar_toggle_glow;
        ui.execute_action(UiAction::TogglePlayerBarToggleGlow);
        assert_ne!(ui.settings.player_bar_toggle_glow, before);
        ui.execute_action(UiAction::TogglePlayerBarToggleGlow);
        assert_eq!(ui.settings.player_bar_toggle_glow, before);
        st.settle(&mut ui);
        st.keep(if glow { "bar_toggles_glow" } else { "bar_toggles_accent" });
        st.done();
    }
}

#[test]
fn sidebar_search_row_opens_the_search_page_with_a_centred_search_bar() {
    let (mut st, mut ui) = stage_with(false, 6);
    st.r.resize(1280, 760, 1.0);
    st.settle(&mut ui);
    let search_row = hit(&ui, |a| matches!(a, UiAction::FocusSearch)).expect("search nav row");
    let home_row = hit(&ui, |a| matches!(a, UiAction::Navigate(PageRoute::Home)))
        .expect("home nav row");
    assert!((search_row.x - home_row.x).abs() < 0.5);
    assert!((search_row.w - home_row.w).abs() < 0.5);
    assert!((search_row.h - home_row.h).abs() < 0.5);
    assert!(search_row.bottom() <= home_row.y + 0.5);
    ui.on_mouse_down(search_row.center_x(), search_row.center_y());
    ui.on_mouse_up(search_row.center_x(), search_row.center_y());
    st.settle(&mut ui);
    assert_eq!(ui.route, PageRoute::Search);
    assert!(ui.search_focused);
    let bar = ui.search_box_rect;
    assert!(bar.h >= 40.0 && bar.w >= 320.0, "search bar {bar:?}");
    assert!(bar.y < 160.0, "search bar should sit at the upper part: {bar:?}");
    let area_center = Theme::SIDEBAR_WIDTH + (1280.0 - Theme::SIDEBAR_WIDTH) * 0.5;
    assert!(
        (bar.center_x() - area_center).abs() < 3.0,
        "search bar should be horizontally centred: {bar:?} vs {area_center}"
    );
    st.keep("search_page_bar");
    st.done();
}

#[test]
fn custom_bg_transform_and_sidebar_transparency_actions() {
    use crate::custom_bg::{compute_custom_bg_rect, CustomBgConfig, CustomBgFitMode};
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("custom-bg-transform");
    let mut ui = AppUi::new(0);
    ui.settings.custom_bg_mode = CustomBgMode::CustomMedia;
    ui.settings.custom_bg_path = "C:\\wall\\image.png".to_string();
    let fp0 = ui.custom_bg_config().fingerprint();
    ui.execute_action(UiAction::SetCustomBgFitMode(CustomBgFitMode::Stretch));
    assert_eq!(ui.settings.custom_bg_fit_mode, CustomBgFitMode::Stretch);
    assert_ne!(ui.custom_bg_config().fingerprint(), fp0);
    ui.mouse_pos = (50.0, 5.0);
    ui.execute_action(UiAction::ScrubCustomBgScale(RectF::new(0.0, 0.0, 100.0, 10.0)));
    assert!((ui.settings.custom_bg_scale - 1.75).abs() < 0.03, "{}", ui.settings.custom_bg_scale);
    ui.mouse_pos = (75.0, 5.0);
    ui.execute_action(UiAction::ScrubCustomBgOffsetX(RectF::new(0.0, 0.0, 100.0, 10.0)));
    ui.execute_action(UiAction::ScrubCustomBgOffsetY(RectF::new(0.0, 0.0, 100.0, 10.0)));
    assert!((ui.settings.custom_bg_offset_x - 0.5).abs() < 0.03);
    assert!((ui.settings.custom_bg_offset_y - 0.5).abs() < 0.03);
    ui.mouse_pos = (25.0, 5.0);
    ui.execute_action(UiAction::ScrubSidebarTransparency(RectF::new(0.0, 0.0, 100.0, 10.0)));
    assert!((ui.settings.sidebar_transparency - 0.25).abs() < 0.03);

    let area = RectF::new(100.0, 50.0, 400.0, 200.0);
    let mut cfg = CustomBgConfig {
        fit_mode: CustomBgFitMode::Stretch,
        ..CustomBgConfig::default()
    };
    assert_eq!(compute_custom_bg_rect(200.0, 200.0, area, &cfg), area);
    cfg.fit_mode = CustomBgFitMode::Original;
    let cover = compute_custom_bg_rect(200.0, 200.0, area, &cfg);
    assert!((cover.w - 400.0).abs() < 0.1 && (cover.h - 400.0).abs() < 0.1);
    assert!((cover.center_x() - area.center_x()).abs() < 0.1);
    assert!((cover.center_y() - area.center_y()).abs() < 0.1);
    cfg.scale = 2.0;
    cfg.offset_x = 0.25;
    let moved = compute_custom_bg_rect(200.0, 200.0, area, &cfg);
    assert!((moved.w - 800.0).abs() < 0.1 && (moved.h - 800.0).abs() < 0.1);
    assert!((moved.center_x() - (area.center_x() + 100.0)).abs() < 0.1);
}

#[test]
fn player_bar_masks_hover_on_underlying_cards_behind_it() {
    let (mut st, mut ui) = stage_with(false, 6);
    st.r.resize(1280, 760, 1.0);
    ui.route = PageRoute::LibAlbums;
    ui.settings.playback_backend = PlaybackBackend::Local;
    let cards: Vec<MediaCardItem> = (0..30)
        .map(|i| MediaCardItem {
            id: format!("alb:{i}"),
            kind: "albums".to_string(),
            title: format!("Album {i}"),
            subtitle: "Artist".to_string(),
            artwork_url: Some(format!("test://cover{}", i % 4)),
            ..Default::default()
        })
        .collect();
    ui.lib_cards.insert("albums".to_string(), cards);
    ui.scroll_y = 0.0;
    ui.scroll_target_y = 0.0;
    st.settle(&mut ui);

    let play_btn =
        hit(&ui, |a| matches!(a, UiAction::TogglePlayPause)).expect("player bar TogglePlayPause");
    let content_area_w = 1280.0 - Theme::SIDEBAR_WIDTH;
    let pill_w = (content_area_w - 48.0).clamp(380.0, Theme::MINI_PLAYER_MAX_WIDTH);
    let pill_x = Theme::SIDEBAR_WIDTH + (content_area_w - pill_w) * 0.5;
    let pill_y = 760.0 - Theme::MINI_PLAYER_HEIGHT - Theme::MINI_PLAYER_BOTTOM_MARGIN;
    let mini_pill = RectF::new(pill_x, pill_y, pill_w, Theme::MINI_PLAYER_HEIGHT);
    let covered_card = ui
        .hit_regions
        .iter()
        .find(|h| {
            matches!(&h.action, UiAction::OpenContainerFromCard { id, .. } if id.starts_with("alb:"))
                && h.rect.y <= play_btn.center_y()
                && h.rect.bottom() >= play_btn.center_y()
                && h.rect.right() > mini_pill.x + 12.0
                && h.rect.x < mini_pill.right() - 12.0
        })
        .map(|h| h.rect);

    // Move pointer over a clear upper card first to prove hover tracking is active.
    let clear_card = ui
        .hit_regions
        .iter()
        .find(|h| {
            matches!(&h.action, UiAction::OpenContainerFromCard { id, .. } if id.starts_with("alb:"))
                && h.rect.bottom() < mini_pill.y - 40.0
        })
        .map(|h| h.rect)
        .expect("visible album card above mini player");
    ui.mouse_pos = (clear_card.center_x(), clear_card.center_y());
    st.frames(&mut ui, 2);
    assert!(ui.hover_card_seen_this_frame, "card above player bar should report hover");

    // Pick a point strictly inside BOTH the floating mini player bar AND an underlying card.
    let probe = if let Some(rc) = covered_card {
        let px = (rc.x.max(mini_pill.x + 8.0) + rc.right().min(mini_pill.right() - 8.0)) * 0.5;
        (px, play_btn.center_y())
    } else {
        ui.scroll_y = (clear_card.center_y() - play_btn.center_y()).max(0.0);
        ui.scroll_target_y = ui.scroll_y;
        st.frames(&mut ui, 2);
        let rc = ui
            .hit_regions
            .iter()
            .find(|h| {
                matches!(&h.action, UiAction::OpenContainerFromCard { id, .. } if id.starts_with("alb:"))
                    && h.rect.y <= play_btn.center_y()
                    && h.rect.bottom() >= play_btn.center_y()
                    && h.rect.right() > mini_pill.x + 12.0
                    && h.rect.x < mini_pill.right() - 12.0
            })
            .map(|h| h.rect)
            .expect("scrolled album card behind player bar");
        let px = (rc.x.max(mini_pill.x + 8.0) + rc.right().min(mini_pill.right() - 8.0)) * 0.5;
        (px, play_btn.center_y())
    };
    assert!(mini_pill.contains(probe.0, probe.1), "probe {probe:?} must sit inside {mini_pill:?}");
    ui.mouse_pos = probe;
    st.frames(&mut ui, 2);
    assert!(
        !ui.hover_card_seen_this_frame,
        "hover over player bar at {probe:?} must not highlight underlying card"
    );
    assert!(hit(&ui, |a| matches!(a, UiAction::TogglePlayPause)).is_some());
    st.done();
}

#[test]
fn apple_music_player_bar_hides_favorite_and_more_popover_folds_goto_addto_sleep() {
    for backend in [PlaybackBackend::AppleMusicNative, PlaybackBackend::AppleMusicWeb] {
        let (mut st, mut ui) = stage_with(false, 6);
        ui.settings.playback_backend = backend;
        ui.playing_backend = Some(backend);
        ui.smtc.adam_id = Some("1440857781".to_string());
        ui.smtc.title = "Night".to_string();
        ui.smtc.artist = "周杰伦 & 温岚".to_string();
        ui.smtc.album = "依然范特西".to_string();
        ui.sidebar_playlists.push(MediaCardItem {
            id: "p.demo1".to_string(),
            kind: "library-playlists".to_string(),
            title: "深夜循环".to_string(),
            ..Default::default()
        });
        st.r.resize(1280, 760, 1.0);
        st.settle(&mut ui);

        // 1. Favorite button must be removed from the Apple Music bottom player bar.
        assert!(
            hit(&ui, |a| matches!(a, UiAction::LikeCurrentTrack)).is_none(),
            "{backend:?} bottom player bar must not draw a direct favorite button"
        );

        // 2. Open More popover: Go To, Add To, and Sleep Timer are folded submenu rows.
        ui.execute_action(UiAction::ToggleMorePopover);
        st.settle(&mut ui);
        assert!(hit(&ui, |a| matches!(a, UiAction::ToggleMorePopoverGotoSubmenu)).is_some());
        assert!(hit(&ui, |a| matches!(a, UiAction::ToggleMorePopoverAddToSubmenu)).is_some());
        assert!(hit(&ui, |a| matches!(a, UiAction::ToggleMorePopoverSleepSubmenu)).is_some());
        assert!(
            hit(&ui, |a| matches!(a, UiAction::SetSleepTimer(_))).is_none(),
            "sleep timer durations must stay folded until SleepTimer submenu opens"
        );

        // 3. Go To submenu contains Album, Artists, and Playlist.
        ui.execute_action(UiAction::ToggleMorePopoverGotoSubmenu);
        st.settle(&mut ui);
        assert!(hit(&ui, |a| matches!(a, UiAction::GoToAlbumByName { .. })).is_some());
        assert!(hit(&ui, |a| matches!(a, UiAction::GoToArtistExact(n) if n == "周杰伦")).is_some());
        assert!(hit(&ui, |a| matches!(a, UiAction::GoToPlayingSourcePlaylist)).is_some());

        // 4. Add To submenu contains Favorite, Add to Library, and writable playlists.
        ui.execute_action(UiAction::ToggleMorePopoverAddToSubmenu);
        st.settle(&mut ui);
        assert!(hit(&ui, |a| matches!(a, UiAction::LikeCurrentTrack)).is_some());
        assert!(hit(&ui, |a| matches!(a, UiAction::AddSongToLibrary(id) if id == "1440857781")).is_some());
        assert!(
            hit(&ui, |a| matches!(a, UiAction::AddTrackToPlaylist { playlist_id, .. } if playlist_id == "p.demo1"))
                .is_some()
        );

        // 5. Sleep Timer submenu exposes all presets.
        ui.execute_action(UiAction::ToggleMorePopoverSleepSubmenu);
        st.settle(&mut ui);
        for code in [0u32, 15, 30, 45, 60, 999] {
            assert!(
                hit(&ui, |a| matches!(a, UiAction::SetSleepTimer(c) if *c == code)).is_some(),
                "sleep timer submenu missing preset {code}"
            );
        }
        st.done();
    }

    // NetEase still keeps its direct like button on the player bar.
    let (mut st, mut ui) = stage_with(false, 6);
    ui.settings.playback_backend = PlaybackBackend::NetEase;
    ui.playing_backend = Some(PlaybackBackend::NetEase);
    ui.smtc.adam_id = Some("ne:12345".to_string());
    ui.smtc.title = "稻香".to_string();
    st.r.resize(1280, 760, 1.0);
    st.settle(&mut ui);
    assert!(
        hit(&ui, |a| matches!(a, UiAction::LikeCurrentTrack)).is_some(),
        "NetEase bottom player bar keeps its direct heart button"
    );
    st.done();
}

#[test]
fn per_platform_download_quality_settings_are_independent_and_persisted() {
    let mut ui = AppUi::new(0);
    ui.execute_action(UiAction::SetDownloadAppleMusicQuality(
        crate::backends::AppleMusicDownloadQuality::HiRes,
    ));
    ui.execute_action(UiAction::SetDownloadNetEaseQuality(NetEaseQuality::JyMaster));
    ui.execute_action(UiAction::SetDownloadQQQuality(QQQuality::Master));
    ui.execute_action(UiAction::SetDownloadKuGouQuality(KuGouQuality::HiRes));
    ui.execute_action(UiAction::SetDownloadBiliQuality(BilibiliQuality::High192k));
    ui.execute_action(UiAction::SetDownloadSpotifyQuality(SpotifyQuality::Standard128));
    ui.execute_action(UiAction::SetDownloadCustomSourceQuality(
        "flac24bit".to_string(),
    ));
    ui.execute_action(UiAction::SetCustomSourcePlatformQuality(
        "wy".to_string(),
        Some("jymaster".to_string()),
    ));
    ui.execute_action(UiAction::SetDownloadCustomSourcePlatformQuality(
        "tx".to_string(),
        Some("atmos_plus".to_string()),
    ));

    // Changing streaming quality must not overwrite independent download quality.
    ui.execute_action(UiAction::SetNetEaseQuality(NetEaseQuality::Standard));
    ui.execute_action(UiAction::SetQQQuality(QQQuality::Mp3_128));

    let json = serde_json::to_string(&ui.settings).expect("serialize settings");
    let roundtrip: AppSettings = serde_json::from_str(&json).expect("deserialize settings");
    assert_eq!(
        roundtrip.download_apple_music_quality,
        crate::backends::AppleMusicDownloadQuality::HiRes
    );
    assert_eq!(roundtrip.download_netease_quality, NetEaseQuality::JyMaster);
    assert_eq!(roundtrip.download_qq_quality, QQQuality::Master);
    assert_eq!(roundtrip.download_kugou_quality, KuGouQuality::HiRes);
    assert_eq!(roundtrip.download_bili_quality, BilibiliQuality::High192k);
    assert_eq!(roundtrip.download_spotify_quality, SpotifyQuality::Standard128);
    assert_eq!(roundtrip.download_custom_source_quality, "flac24bit");
    assert_eq!(
        roundtrip.effective_custom_source_playback_quality("netease"),
        "jymaster"
    );
    assert_eq!(
        roundtrip.effective_custom_source_playback_quality("tx"),
        roundtrip.custom_source_quality
    );
    assert_eq!(
        roundtrip.effective_custom_source_download_quality("qq"),
        "atmos_plus"
    );
    assert_eq!(
        roundtrip.effective_custom_source_download_quality("kg"),
        "flac24bit"
    );
    assert_eq!(roundtrip.netease_quality, NetEaseQuality::Standard);
    assert_eq!(roundtrip.qq_quality, QQQuality::Mp3_128);

    // Legacy closed-enum JSON migrates losslessly to dynamic string keys.
    let legacy_json = json
        .replace(r#""download_custom_source_quality":"flac24bit""#, r#""download_custom_source_quality":"Flac24Bit""#)
        .replace(r#""custom_source_quality":"320k""#, r#""custom_source_quality":"K128""#);
    let migrated: AppSettings = serde_json::from_str(&legacy_json).expect("migrate legacy json");
    assert_eq!(migrated.download_custom_source_quality, "flac24bit");
    assert_eq!(migrated.custom_source_quality, "128k");
}
