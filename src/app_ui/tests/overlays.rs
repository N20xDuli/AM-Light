//! Context menu and tooltips on a drawn page. With `AMLIGHT_OVERLAY_PROOF_DIR` set, every scene is
//! also saved as a picture there.
use super::*;
use windows::core::w;

const DOWN: u16 = 0x28;
const RIGHT: u16 = 0x27;

fn proof(r: &D2DRenderer, name: &str) {
    if let Some(dir) = std::env::var_os("AMLIGHT_OVERLAY_PROOF_DIR").map(PathBuf::from) {
        r.save_backbuffer_to_png(&dir.join(format!("{name}.png"))).unwrap();
    }
}

fn frames(ui: &mut AppUi, r: &mut D2DRenderer, n: usize) {
    for _ in 0..n {
        ui.step_and_render_ex(r, 1.0 / 60.0, true);
    }
}

fn am_ui(playlists: usize, light: bool) -> AppUi {
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
    ui.settings.theme_mode = if light { AppThemeMode::Light } else { AppThemeMode::Dark };
    ui.route = PageRoute::LibSongs;
    ui.lib_songs = ["Aspen", "Birch", "Cedar", "Elm", "Fir", "Hazel", "Juniper", "Larch"]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let mut t = test_track(&format!("{}", 1001 + i), name, "Kendrick Lamar & SZA");
            t.album_name = "GNX".to_string();
            t
        })
        .collect();
    ui.lib_songs_rev = ui.lib_songs_rev.wrapping_add(1);
    ui.sidebar_playlists = (0..playlists)
        .map(|i| MediaCardItem {
            id: format!("p.{i}"),
            kind: "library-playlists".to_string(),
            title: if i == 1 {
                "A Rather Long Playlist Name for Rainy Sundays".to_string()
            } else {
                format!("Playlist {i}")
            },
            ..Default::default()
        })
        .collect();
    ui
}

fn song_row(ui: &AppUi, index: usize) -> RectF {
    ui.hit_regions
        .iter()
        .find(|h| {
            h.rect.w > 200.0
                && matches!(h.action, UiAction::PlayTrackList { index: i, .. } if i == index)
        })
        .expect("song row")
        .rect
}

#[test]
fn song_menu_offers_every_playlist_beside_it() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("song_menu");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("SongMenu"));
    for (light, w, h) in [(false, 1200, 760), (true, 1200, 760), (false, 640, 480)] {
        r.resize(w, h, 1.0);
        let mut ui = am_ui(30, light);
        frames(&mut ui, &mut r, 60);
        let row = song_row(&ui, 1);
        let (x, y) = (row.x + 120.0, row.center_y());
        ui.on_mouse_move(x, y);
        assert!(ui.on_right_click(x, y));
        frames(&mut ui, &mut r, 60);
        proof(&r, &format!("song-menu-{light}-{w}"));

        let actions: Vec<u8> =
            ui.menu_nav.rows.iter().map(|row| menu_nav::group(&row.action)).collect();
        assert!(actions.windows(2).all(|p| p[0] <= p[1]), "{actions:?}");

        // Pointing at the row opens the submenu, a click on it does not close it again.
        let parent = ui.context_menu.as_ref().unwrap().playlist_row_rect;
        ui.on_mouse_move(parent.center_x(), parent.center_y());
        frames(&mut ui, &mut r, 40);
        ui.on_mouse_down(parent.center_x(), parent.center_y());
        ui.on_mouse_up(parent.center_x(), parent.center_y());
        frames(&mut ui, &mut r, 20);
        let cm = ui.context_menu.as_ref().unwrap();
        assert!(cm.show_playlist_submenu);
        assert_eq!(ui.menu_nav.sub_rows.len(), 30);
        let (menu, sub) = (cm.menu_rect, cm.submenu_rect);
        assert!(sub.x >= 0.0 && sub.y >= 0.0, "{sub:?}");
        assert!(sub.right() <= w as f32 && sub.bottom() <= h as f32, "{sub:?}");
        if w > 1000 {
            assert!(sub.x >= menu.right() || sub.right() <= menu.x);
        }
        assert!(cm.submenu_max_scroll_y > 100.0);
        proof(&r, &format!("song-menu-playlists-{light}-{w}"));

        // The keyboard reaches the last one.
        ui.menu_nav.hot = Some((true, 28));
        assert!(ui.on_menu_key_down(DOWN));
        frames(&mut ui, &mut r, 20);
        let cm = ui.context_menu.as_ref().unwrap();
        assert_eq!(cm.submenu_scroll_y, cm.submenu_max_scroll_y);
        let last = ui.menu_nav.sub_rows[29].rect;
        assert!(last.y >= sub.y && last.bottom() <= sub.bottom());
        proof(&r, &format!("song-menu-last-playlist-{light}-{w}"));
        assert_eq!(r.total_d2d_end_draw_errors(), 0);
    }
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn the_source_menu_is_one_column_and_answers_to_the_keyboard() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("source_menu");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("SourceMenu"));
    let styles = [UiSurfaceStyle::LiquidGlass, UiSurfaceStyle::FrostedGlass, UiSurfaceStyle::Solid];
    for (style, (w, h)) in styles.into_iter().flat_map(|s| [(s, (1200, 760)), (s, (1000, 600))]) {
        r.resize(w, h, 1.0);
        let mut ui = am_ui(3, false);
        ui.settings.ui_surface_style = style;
        ui.playback_mismatch_unread_count = 2;
        frames(&mut ui, &mut r, 60);
        ui.execute_action(UiAction::ToggleSidebarFooterPopover);
        frames(&mut ui, &mut r, 60);
        proof(&r, &format!("source-menu-{style:?}-{h}"));

        let pop = ui.sidebar_footer_popover_rect;
        assert!(pop.y >= 0.0 && pop.bottom() <= ui.sidebar_footer_popover_anchor.y, "{pop:?}");
        let rows = &ui.menu_nav.rows;
        assert_eq!(rows.len(), PlaybackBackend::ALL.len() + 2);
        for pair in rows.windows(2) {
            assert_eq!(pair[0].rect.x, pair[1].rect.x);
            assert!(pair[1].rect.y >= pair[0].rect.bottom());
        }
        assert!(rows.last().unwrap().rect.bottom() <= pop.bottom());

        for row in 0..2 {
            assert!(ui.on_menu_key_down(DOWN));
            frames(&mut ui, &mut r, 3);
            assert_eq!(ui.menu_nav.hot, Some((false, row)), "the row stays lit");
        }
        let under = ui.sidebar_scroll_target_y;
        ui.mouse_pos = (60.0, 300.0);
        ui.on_wheel(-3.0);
        assert_eq!(ui.sidebar_scroll_target_y, under, "nothing moves below the menu");
        let UiAction::SetPlaybackBackend(second) = ui.menu_nav.rows[1].action else {
            panic!("a source")
        };
        ui.menu_char_input('\r');
        assert_eq!(ui.settings.playback_backend, second);
        assert!(!ui.show_sidebar_footer_popover, "a choice closes the menu");
        assert!(!ui.on_menu_key_down(DOWN), "the page gets the keys back");

        ui.execute_action(UiAction::ToggleSidebarFooterPopover);
        frames(&mut ui, &mut r, 3);
        assert!(ui.show_sidebar_footer_popover);
        r.resize(800, h, 1.0);
        frames(&mut ui, &mut r, 3);
        assert!(!ui.show_sidebar_footer_popover, "it leaves with the sidebar");
        assert_eq!(r.total_d2d_end_draw_errors(), 0);
    }
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn the_offset_row_keeps_its_label_clear_of_the_buttons() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("offset_row");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("OffsetRow"));
    r.resize(1200, 820, 1.0);
    for lang in [AppLanguage::ZhCn, AppLanguage::En, AppLanguage::Ja] {
        i18n::set_active_language(lang);
        let mut ui = am_ui(3, false);
        ui.settings.language = lang;
        ui.smtc.title = "Aspen".into();
        ui.smtc.album = "A Rather Long Album Name for Rainy Sundays and Other Days".into();
        ui.context_menu = Some(ContextMenuState::new(
            RectF::new(700.0, 60.0, 32.0, 32.0),
            ContextMenuTarget::NowPlaying,
            true,
        ));
        ui.execute_action(UiAction::ToggleContextLyricsSubmenu);
        frames(&mut ui, &mut r, 60);
        proof(&r, &format!("offset-row-{lang:?}"));
        let menu = ui.context_menu.as_ref().unwrap().menu_rect;
        let minus = ui
            .hit_regions
            .iter()
            .find(|h| matches!(h.action, UiAction::NudgeLyricsOffset(d) if d < 0.0))
            .expect("minus")
            .rect;
        let label = i18n::translate_ui_text("歌词偏移");
        let w = r.measure_single_line_text_width(label.as_ref(), 13.0, 500);
        assert!(menu.x + 66.0 + w < minus.x, "{lang:?}: {w} wide, minus at {}", minus.x - menu.x);
    }
    i18n::set_active_language(AppLanguage::ZhCn);
    assert_eq!(r.total_d2d_end_draw_errors(), 0);
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn an_open_menu_holds_the_wheel_and_moves_on_right_click() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("menu_wheel");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("MenuWheel"));
    r.resize(1100, 520, 1.0);
    let mut ui = am_ui(3, false);
    ui.settings.reduce_motion = true;
    frames(&mut ui, &mut r, 3);
    let (first, other) = (song_row(&ui, 0), song_row(&ui, 2));
    assert!(ui.on_right_click(first.x + 80.0, first.center_y()));
    frames(&mut ui, &mut r, 3);
    ui.max_scroll_y = 500.0;
    ui.on_mouse_move(other.right() - 90.0, other.center_y());
    ui.on_wheel(-3.0);
    assert_eq!(ui.scroll_target_y, 0.0, "the page under a menu stays");

    assert!(ui.on_right_click(other.right() - 90.0, other.center_y()));
    let cm = ui.context_menu.as_ref().expect("opens where the pointer is now");
    assert!(matches!(&cm.target, ContextMenuTarget::Track(t) if t.name == "Cedar"));
    frames(&mut ui, &mut r, 3);
    ui.on_menu_key_down(DOWN);
    ui.on_menu_key_down(DOWN);
    ui.on_menu_key_down(RIGHT);
    frames(&mut ui, &mut r, 3);
    proof(&r, "menu-keyboard");
    assert!(ui.on_right_click(20.0, 500.0), "nothing there: the menu closes");
    assert!(ui.context_menu.is_none());
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn resting_on_an_icon_button_names_it() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("tooltip_draw");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("Tooltip"));
    r.resize(1200, 760, 1.0);
    for light in [false, true] {
        let mut ui = am_ui(6, light);
        ui.smtc.title = "Aspen".into();
        ui.smtc.artist = "Kendrick Lamar".into();
        frames(&mut ui, &mut r, 60);
        for (name, find) in [
            ("next", UiAction::NextTrack),
            ("queue", UiAction::ToggleQueuePopover),
            ("sidebar", UiAction::ToggleSidebar),
        ] {
            let is_same = |a: &UiAction| std::mem::discriminant(a) == std::mem::discriminant(&find);
            let at = ui
                .hit_regions
                .iter()
                .rev()
                .find(|h| is_same(&h.action))
                .unwrap_or_else(|| panic!("{name}"))
                .rect;
            ui.on_mouse_move(at.center_x(), at.center_y());
            frames(&mut ui, &mut r, 1);
            assert!(!ui.tooltip.is_visible());
            std::thread::sleep(std::time::Duration::from_millis(620));
            frames(&mut ui, &mut r, 12);
            assert!(ui.tooltip.is_visible() && !ui.tooltip.needs_frame(), "{name}");
            proof(&r, &format!("tooltip-{name}-{light}"));
            ui.on_mouse_move(600.0, 300.0);
            std::thread::sleep(std::time::Duration::from_millis(20));
            frames(&mut ui, &mut r, 12);
            assert!(!ui.tooltip.is_visible(), "{name} goes away");
            std::thread::sleep(std::time::Duration::from_millis(450));
        }
    }
    assert_eq!(r.total_d2d_end_draw_errors(), 0);
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

fn set_language(ui: &mut AppUi, lang: AppLanguage) {
    ui.settings.language = lang;
    i18n::set_active_language(lang);
}

fn update_modal() -> UpdateAvailableModalState {
    UpdateAvailableModalState {
        info: ReleaseUpdateInfo {
            tag: "v9.9.9".into(),
            ..Default::default()
        },
        notes_lines: vec![
            "• Labels for every icon button, with their shortcuts".into(),
            "• A line that is long enough to need a second row in every window that people use"
                .into(),
            "• Fixes".into(),
        ],
        downloading: false,
        download_progress: 0.0,
        downloaded_bytes: 0,
        total_bytes: None,
        staged_installer_path: None,
        error_msg: None,
        status_text: None,
    }
}

fn transfer_modal(ui: &AppUi) -> PlaylistTransferState {
    PlaylistTransferState {
        source_title: "Rainy Sundays".into(),
        source_kind: "playlists".into(),
        source_tracks: ui.lib_songs.clone(),
        target_backend: PlaybackBackend::NetEase,
        fallback_download_to_am_library: false,
        fallback_download_to_netease_cloud: true,
        running: false,
        done: false,
        completed: 0,
        matched: 0,
        fallback_imported: 0,
        fallback_failed: 0,
        fallback_cloud_uploaded: 0,
        used_fallback_sync: false,
        total: 8,
        phase_label: String::new(),
        current_track_name: String::new(),
        result_msg: None,
        error_msg: None,
        created_playlist_id: None,
        matched_tracks: Vec::new(),
        unmatched_tracks: Vec::new(),
        unmatched_scroll_y: 0.0,
        unmatched_max_scroll_y: 0.0,
    }
}

#[test]
fn dialogs_keep_their_buttons_apart_and_inside_in_every_language() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("dialogs");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("Dialogs"));
    let langs = [
        ("zh", AppLanguage::ZhCn),
        ("tw", AppLanguage::ZhTw),
        ("en", AppLanguage::En),
        ("ja", AppLanguage::Ja),
        ("ko", AppLanguage::Ko),
    ];
    for (w, h, minimal) in [(1100, 760, false), (420, 600, false), (264, 264, true)] {
        r.resize(w, h, 1.0);
        for (tag, lang) in langs {
            if w == 1100 && tag != "en" {
                continue;
            }
            for dialog in ["update", "close", "confirm", "transfer", "running", "folder", "delete"] {
                if minimal && matches!(dialog, "transfer" | "running" | "folder") {
                    continue;
                }
                let mut ui = am_ui(3, tag == "ko");
                ui.settings.reduce_motion = true;
                ui.minimal_mode = minimal;
                set_language(&mut ui, lang);
                match dialog {
                    "update" => ui.update_modal = Some(update_modal()),
                    "close" => {
                        ui.settings.close_window_action = CloseWindowAction::Ask;
                        ui.request_close_window_from_wm_close();
                    }
                    "confirm" => ui.execute_action(UiAction::DeleteDownload(
                        r"C:\Music\Artist\A rather long file name for a song.m4p".into(),
                    )),
                    "transfer" => ui.transfer_modal = Some(transfer_modal(&ui)),
                    "running" => {
                        ui.transfer_modal =
                            Some(PlaylistTransferState { running: true, ..transfer_modal(&ui) });
                    }
                    "folder" => ui.execute_action(UiAction::OpenLocalFolderPickerModal),
                    _ => {
                        ui.execute_action(UiAction::LocalPlaylist(LocalPlaylistAction::New(
                            Vec::new(),
                        )));
                    }
                }
                frames(&mut ui, &mut r, 3);
                proof(&r, &format!("dialog-{dialog}-{tag}-{w}"));
                let sheet = ui
                    .hit_regions
                    .iter()
                    .rposition(|h| matches!(h.action, UiAction::SwallowClick))
                    .unwrap_or_else(|| panic!("{dialog} is open"));
                let panel = ui.hit_regions[sheet].rect;
                let window = RectF::new(0.0, 0.0, w as f32, h as f32);
                let what = format!("{dialog} {tag} {w}");
                assert!(
                    panel.x >= 0.0
                        && panel.y >= 0.0
                        && panel.right() <= window.w
                        && panel.bottom() <= window.h,
                    "{what}: {panel:?}"
                );
                let buttons: Vec<RectF> =
                    ui.hit_regions[sheet + 1..].iter().map(|h| h.rect).collect();
                assert!(buttons.len() >= 2, "{what}");
                for (i, a) in buttons.iter().enumerate() {
                    assert!(
                        a.x >= panel.x
                            && a.right() <= panel.right()
                            && a.y >= panel.y
                            && a.bottom() <= panel.bottom(),
                        "{what}: {a:?} outside {panel:?}"
                    );
                    for b in &buttons[i + 1..] {
                        let apart = a.right() <= b.x + 0.01
                            || b.right() <= a.x + 0.01
                            || a.bottom() <= b.y + 0.01
                            || b.bottom() <= a.y + 0.01;
                        assert!(apart, "{what}: {a:?} {b:?}");
                    }
                }
            }
        }
    }
    i18n::set_active_language(AppLanguage::ZhCn);
    assert_eq!(r.total_d2d_end_draw_errors(), 0);
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn a_toast_fits_its_text_and_glides_to_the_next_one() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("toast");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("Toast"));
    r.resize(1100, 760, 1.0);
    for light in [false, true] {
        let mut ui = am_ui(3, light);
        frames(&mut ui, &mut r, 60);
        ui.set_banner("已添加 3 首歌曲到待播清单".into(), false);
        frames(&mut ui, &mut r, 60);
        proof(&r, &format!("toast-done-{light}"));
        let first = ui.banner_toast_rect;
        assert!(!ui.has_active_overlay_motion());
        ui.set_banner("剪贴板为空".into(), true);
        assert!(ui.has_active_overlay_motion());
        frames(&mut ui, &mut r, 4);
        let between = ui.banner_toast_rect;
        frames(&mut ui, &mut r, 60);
        proof(&r, &format!("toast-error-{light}"));
        let last = ui.banner_toast_rect;
        assert!(last.w < between.w && between.w < first.w, "{first:?} {between:?} {last:?}");
        assert!(!ui.has_active_overlay_motion());
        // It goes away by itself, also when nothing else wakes the window.
        assert!(ui.next_idle_wake_ms().is_some_and(|ms| ms <= BANNER_DEFAULT_DURATION_MS as u32));
        ui.on_mouse_move(last.center_x(), last.center_y());
        ui.on_mouse_down(last.center_x(), last.center_y());
        ui.on_mouse_up(last.center_x(), last.center_y());
        assert!(ui.banner_text.is_none());
    }
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn every_menu_shows_its_labels_whole_in_every_language() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("menu_fit");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("MenuFit"));
    r.resize(1100, 760, 1.0);
    let anchor = RectF::new(420.0, 60.0, 28.0, 28.0);
    for (tag, lang) in [("en", AppLanguage::En), ("ja", AppLanguage::Ja), ("ko", AppLanguage::Ko)] {
        for menu in ["playing", "translate", "album", "playlist", "card", "song"] {
            let mut ui = am_ui(3, tag == "ko");
            ui.settings.reduce_motion = true;
            set_language(&mut ui, lang);
            ui.smtc.title = "Aspen".into();
            ui.smtc.artist = "Kendrick Lamar & SZA".into();
            ui.smtc.album = "GNX".into();
            ui.smtc.adam_id = Some("1001".into());
            // A song that has all that the lyrics menu can show.
            ui.current_lyrics = Some(ParsedLyrics {
                lines: vec![crate::lyrics::LyricLine {
                    text: "明日の空".into(),
                    translation: Some("Tomorrow's sky".into()),
                    romaji: Some("ashita no sora".into()),
                    ..Default::default()
                }],
                ..Default::default()
            });
            let tracks: std::sync::Arc<[AgentTrackInput]> = ui.lib_songs.clone().into();
            let container = |kind: &str| ContextMenuTarget::Container {
                kind: kind.into(),
                id: "7".into(),
                title: "GNX".into(),
                subtitle: "Kendrick Lamar & SZA · 2026".into(),
                artwork_url: None,
                tracks: tracks.clone(),
            };
            let target = match menu {
                "playing" => ContextMenuTarget::NowPlaying,
                "translate" => ContextMenuTarget::LyricsTranslate,
                "album" => container("albums"),
                "playlist" => container("playlists"),
                "card" => ContextMenuTarget::PlaylistCard {
                    backend: PlaybackBackend::AppleMusicNative,
                    card: ui.sidebar_playlists[0].clone(),
                },
                _ => ContextMenuTarget::Track(ui.lib_songs[0].clone()),
            };
            ui.context_menu = Some(ContextMenuState::new(anchor, target, false));
            frames(&mut ui, &mut r, 3);
            let sub = match menu {
                "playing" => 3,
                "album" | "playlist" => 1,
                _ => 0,
            };
            if sub != 0 {
                ui.open_context_submenu(sub);
                frames(&mut ui, &mut r, 3);
            }
            proof(&r, &format!("menu-{menu}-{tag}"));
            let np = matches!(menu, "playing" | "translate");
            let rows: Vec<(String, f32, bool)> = ui
                .menu_nav
                .rows
                .iter()
                .map(|row| (row.label.clone(), row.rect.w, np))
                .chain(ui.menu_nav.sub_rows.iter().map(|row| {
                    (row.label.clone(), row.rect.w, menu == "playing")
                }))
                .collect();
            assert!(rows.len() >= if menu == "translate" { 4 } else { 3 }, "{menu} {tag}");
            for (label, width, bold) in rows {
                let (size, weight) = if bold { (13.4, 600) } else { (13.0, 500) };
                let text = r.measure_single_line_text_width(&label, size, weight);
                assert!(text <= width - 36.0 - 10.0, "{menu} {tag}: {label} ({text} in {width})");
            }
        }
    }
    i18n::set_active_language(AppLanguage::ZhCn);
    assert_eq!(r.total_d2d_end_draw_errors(), 0);
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn buttons_of_the_lyrics_page_are_named_too() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("tooltip_lyrics");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("TooltipLyrics"));
    r.resize(1200, 760, 1.0);
    let mut ui = am_ui(3, true);
    ui.settings.reduce_motion = true;
    ui.smtc.title = "Aspen".into();
    ui.smtc.artist = "Kendrick Lamar".into();
    ui.smtc.duration_sec = 200.0;
    ui.show_lyrics_overlay = true;
    frames(&mut ui, &mut r, 5);
    let zones = ui.lyrics_view.hit_zones.clone();
    let mut named = 0;
    for zone in zones {
        let at = (zone.rect.center_x(), zone.rect.center_y());
        ui.on_mouse_move(at.0, at.1);
        frames(&mut ui, &mut r, 2);
        std::thread::sleep(std::time::Duration::from_millis(620));
        frames(&mut ui, &mut r, 2);
        if ui.tooltip.is_visible() {
            proof(&r, &format!("tooltip-lyrics-{named}"));
            named += 1;
        }
    }
    assert!(named >= 6, "{named}");
    assert_eq!(r.total_d2d_end_draw_errors(), 0);
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}
