use super::tests::{
    create_offscreen_test_renderer, destroy_offscreen_test_window, test_track,
};
use super::*;
use windows::core::w;

const LEFT: u16 = 0x25;
const RIGHT: u16 = 0x27;
const HOME: u16 = 0x24;
const DELETE: u16 = 0x2E;
const TAB: u16 = 0x09;
const DOWN: u16 = 0x28;

fn local_ui() -> AppUi {
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = PlaybackBackend::Local;
    ui.settings.reduce_motion = true;
    ui
}

fn shuffled_tracks() -> Vec<AgentTrackInput> {
    ["Cedar", "Aspen", "Birch"]
        .iter()
        .enumerate()
        .map(|(i, name)| test_track(&format!("local:{i}"), name, "Artist"))
        .collect()
}

fn frames(ui: &mut AppUi, r: &mut D2DRenderer) {
    for _ in 0..3 {
        ui.step_and_render_ex(r, 0.016, true);
    }
}

/// Every drawn row's own "•••" menu names the song it shows; clicking the row must play that one.
fn assert_rows_play_what_they_show(ui: &AppUi, want: TrackListSource) {
    let mut rows = 0;
    for hit in &ui.hit_regions {
        let UiAction::PlayTrackList { source, index } = &hit.action else {
            continue;
        };
        assert_eq!(std::mem::discriminant(source), std::mem::discriminant(&want));
        let shown = ui
            .hit_regions
            .iter()
            .find_map(|other| match &other.action {
                UiAction::OpenTrackContextMenu { track, .. }
                    if other.rect.center_y() > hit.rect.y
                        && other.rect.center_y() < hit.rect.bottom() =>
                {
                    Some(track.name.clone())
                }
                _ => None,
            })
            .expect("row has a menu button");
        assert_eq!(ui.tracks_for_list_source(*source)[*index].name, shown);
        rows += 1;
    }
    assert_eq!(rows, 3);
}

#[test]
fn compact_rows_play_the_song_they_show() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("compact_rows");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("CompactRows"));
    r.resize(420, 780, 1.0);
    let mut ui = local_ui();
    ui.local_songs = shuffled_tracks();
    ui.local_lib_rev = ui.local_lib_rev.wrapping_add(1);
    ui.route = PageRoute::LocalMusic;
    frames(&mut ui, &mut r);
    assert_rows_play_what_they_show(&ui, TrackListSource::LocalMusicSongs);

    ui.route = PageRoute::ContainerDetail {
        kind: "local-album".into(),
        id: "a".into(),
        title_hint: "A".into(),
    };
    ui.detail_data = Some(ContainerDetailData {
        id: "a".into(),
        kind: "local-album".into(),
        title: "A".into(),
        subtitle: String::new(),
        description: String::new(),
        artwork_url: None,
        motion_video_url: None,
        tracks: shuffled_tracks(),
        related_albums: Vec::new(),
        release_sections: Vec::new(),
    });
    ui.detail_sort_mode.field = DetailSortField::Title;
    ui.detail_data_rev = ui.detail_data_rev.wrapping_add(1);
    frames(&mut ui, &mut r);
    assert_eq!(ui.detail_tracks_sorted()[0].name, "Aspen");
    assert_rows_play_what_they_show(&ui, TrackListSource::DetailTracks);
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn mini_mode_rows_play_the_song_they_show_and_have_a_menu() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("mini_rows");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("MiniRows"));
    r.resize(300, 640, 1.0);
    let mut ui = local_ui();
    ui.local_songs = shuffled_tracks();
    ui.local_lib_rev = ui.local_lib_rev.wrapping_add(1);
    ui.minimal_mode = true;
    ui.execute_action(UiAction::MinimalOpenRoute(PageRoute::LocalMusic));
    frames(&mut ui, &mut r);
    let mut rows: Vec<(f32, RectF, usize)> = ui
        .hit_regions
        .iter()
        .filter_map(|h| match h.action {
            UiAction::PlayTrackList {
                source: TrackListSource::LocalMusicSongs,
                index,
            } => Some((h.rect.y, h.rect, index)),
            _ => None,
        })
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(rows.len(), 3);
    for ((_, rect, _), shown) in rows.iter().zip(["Aspen", "Birch", "Cedar"]) {
        assert!(ui.on_right_click(rect.x + 30.0, rect.center_y()), "{shown}");
        let menu = ui.context_menu.as_ref().unwrap();
        assert!(matches!(&menu.target, ContextMenuTarget::Track(t) if t.name == shown));
        frames(&mut ui, &mut r);
        let menu = ui.context_menu.take().unwrap().menu_rect;
        assert!(menu.x >= 0.0 && menu.right() <= 300.0, "{menu:?}");
        frames(&mut ui, &mut r);
    }
    let drawn = ui.current_local_visible_tracks();
    let played = ui.tracks_for_list_source(TrackListSource::LocalMusicSongs);
    for (_, _, index) in rows {
        assert_eq!(drawn[index].name, played[index].name);
    }
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn stray_text_is_never_saved_as_a_token() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("stray_token");
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
    let texts = [
        "hello world",
        "风の手紙",
        "how to find my media-user-token",
        "https://music.apple.com/us/album/a-very-long-album-name-that-goes-on/1234567890",
    ];
    for route in [PageRoute::LibSongs, PageRoute::LibAlbums, PageRoute::Settings] {
        ui.route = route;
        for text in texts {
            ui.token_box_focused = false;
            ui.on_paste_text(text);
            assert_eq!(ui.settings.user_token, "", "{text}");
        }
    }
    ui.token_box_focused = true;
    ui.banner_text = None;
    assert!(ui.on_paste_text("hello world"));
    assert_eq!(ui.settings.user_token, "");
    assert!(ui.banner_text.as_ref().is_some_and(|b| b.1), "the reason is shown");

    ui.settings.playback_backend = PlaybackBackend::Spotify;
    ui.token_box_focused = false;
    for text in texts.iter().chain(&["Supercalifragilisticexpialidocious"]) {
        ui.on_paste_text(text);
        assert_eq!(ui.settings.spotify_token, "", "{text}");
    }
    assert!(!ui.apply_pasted_spotify_token(texts[3]));

    assert!(am_api::looks_like_media_user_token(&"Ab1+/".repeat(20)));
    assert!(am_api::looks_like_media_user_token("media-user-token=AbC123=="));
    assert!(am_api::could_be_media_user_token(&"Ab1+".repeat(9)));
}

#[test]
fn deleting_a_download_asks_first_and_defaults_to_cancel() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("confirm_delete");
    let mut ui = local_ui();
    ui.execute_action(UiAction::DeleteDownload(r"C:\Music\Artist\song.m4p".into()));
    let prompt = ui.confirm_prompt.clone().expect("asks before deleting");
    assert_eq!(prompt.subject, "song.m4p");
    assert!(ui.close_prompt_open && prompt.destructive);
    assert!(ui.on_char_input('\r'));
    assert!(!ui.close_prompt_open, "Enter is Cancel");

    ui.execute_action(UiAction::DeleteDownload(r"C:\Music\b.m4p".into()));
    assert!(ui.on_char_input(' ') && ui.close_prompt_open);
    ui.search_focused = true;
    assert!(!ui.on_paste_text("behind the prompt") && ui.search_query.is_empty());
    ui.search_focused = false;
    assert!(!ui.trigger_back_navigation() && ui.close_prompt_open);
    assert!(ui.handle_escape_key() && !ui.close_prompt_open);

    // A later window-close question must not show the old one.
    ui.settings.close_window_action = CloseWindowAction::Ask;
    ui.request_close_window_from_wm_close();
    assert!(ui.close_prompt_open && ui.confirm_prompt.is_none());
}

#[test]
fn confirm_prompt_draws_its_two_buttons() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("confirm_draw");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("ConfirmPrompt"));
    let mut ui = local_ui();
    for width in [380, 1100] {
        r.resize(width, 700, 1.0);
        ui.execute_action(UiAction::DeleteDownload(r"C:\Music\Artist\song.m4p".into()));
        frames(&mut ui, &mut r);
        let accept = ui
            .hit_regions
            .iter()
            .find(|h| matches!(h.action, UiAction::ConfirmPromptAccept))
            .expect("confirm button")
            .rect;
        let cancel = ui
            .hit_regions
            .iter()
            .rfind(|h| matches!(h.action, UiAction::ClosePromptCancel))
            .expect("cancel button")
            .rect;
        assert!(cancel.right() < accept.x);
        assert!(!ui
            .hit_regions
            .iter()
            .any(|h| matches!(h.action, UiAction::ClosePromptChoose(_))));
        if let Some(dir) = std::env::var_os("AMLIGHT_INPUT_PROOF_DIR").map(PathBuf::from) {
            r.save_backbuffer_to_png(&dir.join(format!("confirm-{width}.png"))).unwrap();
        }
        ui.on_mouse_down(cancel.center_x(), cancel.center_y());
        ui.on_mouse_up(cancel.center_x(), cancel.center_y());
        assert!(!ui.close_prompt_open);
    }
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn folder_dropped_elsewhere_is_added_after_a_question() {
    let sandbox = crate::paths::ScopedTestDataDir::temp_unique("drop_folder");
    let mut ui = local_ui();
    let dir = std::env::temp_dir().join(format!("am-light-drop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    ui.route = PageRoute::Home;
    let before = ui.settings.local_sources.len();
    ui.handle_dropped_audio_files(vec![dir.clone()]);
    assert!(ui.close_prompt_open);
    assert_eq!(ui.settings.local_sources.len(), before);
    ui.execute_action(UiAction::ConfirmPromptAccept);
    assert_eq!(ui.settings.local_sources.len(), before + 1);
    assert_eq!(
        ui.settings.local_sources[before].path_or_url,
        dir.to_string_lossy()
    );
    ui.execute_action(UiAction::ConfirmPromptAccept);
    assert_eq!(ui.settings.local_sources.len(), before + 1, "accept only works once");
    let _ = std::fs::remove_dir_all(&dir);
    drop(sandbox);
}

#[test]
fn back_closes_what_covers_the_page_before_navigating() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("back_overlays");
    let mut ui = local_ui();
    ui.route = PageRoute::Home;
    ui.navigate_to(PageRoute::LibAlbums);
    assert_eq!(ui.nav_history.len(), 1);

    ui.show_settings_overlay = true;
    assert!(ui.trigger_back_navigation() && !ui.show_settings_overlay);
    ui.comments_modal.open = true;
    assert!(ui.trigger_back_navigation() && !ui.comments_modal.open);
    ui.bili_video_stage.open = true;
    assert!(ui.trigger_back_navigation() && !ui.bili_video_stage.open);
    ui.show_queue_popover = true;
    assert!(ui.trigger_back_navigation() && !ui.show_queue_popover);
    ui.execute_action(UiAction::OpenTrackContextMenu {
        track: test_track("1", "A", "B"),
        anchor: RectF::new(0.0, 0.0, 20.0, 20.0),
    });
    assert!(ui.trigger_back_navigation() && ui.context_menu.is_none());
    assert_eq!(ui.route, PageRoute::LibAlbums);
    assert_eq!(ui.nav_history.len(), 1);
}

#[test]
fn losing_the_mouse_capture_ends_a_slider_drag() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("capture_lost");
    let mut ui = local_ui();
    let bar = RectF::new(100.0, 10.0, 200.0, 10.0);
    ui.hit_regions = vec![HitRegion {
        rect: bar,
        action: UiAction::ScrubWindowCornerRadius(bar),
    }];
    ui.on_mouse_down(150.0, 15.0);
    let held = ui.settings.window_corner_radius;
    assert!(ui.cancel_pointer_drag());
    ui.on_mouse_move(290.0, 15.0);
    assert_eq!(ui.settings.window_corner_radius, held);
    assert!(!ui.mouse_down && !ui.cancel_pointer_drag());
}

#[test]
fn right_click_opens_the_menu_of_the_item_under_the_pointer() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("right_click");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("RightClick"));
    let mut ui = local_ui();
    ui.local_songs = shuffled_tracks();
    ui.local_lib_rev = ui.local_lib_rev.wrapping_add(1);
    ui.route = PageRoute::LocalMusic;
    for width in [420, 1100] {
        r.resize(width, 780, 1.0);
        frames(&mut ui, &mut r);
        let row = ui
            .hit_regions
            .iter()
            .filter(|h| h.rect.w > 200.0)
            .find(|h| {
                matches!(
                    h.action,
                    UiAction::PlayLocalVisibleTracks { index: 1 }
                        | UiAction::PlayTrackList { index: 1, .. }
                )
            })
            .expect("second row")
            .rect;
        let (x, y) = (row.x + 60.0, row.center_y());
        assert!(ui.on_right_click(x, y));
        let menu = ui.context_menu.as_ref().expect("menu");
        assert!(matches!(&menu.target, ContextMenuTarget::Track(t) if t.name == "Birch"));
        frames(&mut ui, &mut r);
        let rect = ui.context_menu.as_ref().unwrap().menu_rect;
        assert!((rect.x - x).abs() < 1.0, "menu starts at the pointer: {rect:?} vs {x}");
        // A second right-click opens the menu again at the pointer, as the system's own menus do.
        assert!(ui.on_right_click(x, y) && ui.context_menu.is_some());
        ui.context_menu = None;
        frames(&mut ui, &mut r);

        ui.show_queue_popover = true;
        assert!(!ui.on_right_click(x, y) && ui.context_menu.is_none());
        ui.show_queue_popover = false;
        ui.show_settings_overlay = true;
        assert!(!ui.on_right_click(x, y) && ui.context_menu.is_none());
        ui.show_settings_overlay = false;
    }
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn right_click_maps_cards_and_ignores_page_buttons() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("right_click_cards");
    let mut ui = local_ui();
    let card = RectF::new(0.0, 0.0, 200.0, 240.0);
    let play = RectF::new(80.0, 80.0, 40.0, 40.0);
    let open = |kind: &str| UiAction::OpenContainerFromCard {
        kind: kind.into(),
        id: "7".into(),
        title_hint: "T".into(),
        artwork_url: None,
        motion_video_url: None,
        card_rect: card,
        card_radius: 8.0,
    };
    for (kind, has_menu) in [("albums", true), ("library-artists", true), ("stations", false)] {
        ui.hit_regions = vec![
            HitRegion {
                rect: card,
                action: open(kind),
            },
            HitRegion {
                rect: play,
                action: UiAction::PlayContainer {
                    kind: kind.into(),
                    id: "7".into(),
                    shuffle: false,
                },
            },
        ];
        assert_eq!(ui.on_right_click(100.0, 100.0), has_menu, "{kind}");
        if has_menu {
            assert!(matches!(
                &ui.context_menu.as_ref().unwrap().target,
                ContextMenuTarget::PlaylistCard { card, .. } if card.kind == kind && card.title == "T"
            ));
        }
        ui.context_menu = None;
    }
    ui.local_songs = shuffled_tracks();
    ui.hit_regions = vec![HitRegion {
        rect: play,
        action: UiAction::PlayLocalVisibleTracks { index: 0 },
    }];
    assert!(!ui.on_right_click(100.0, 100.0), "the page's Play button is not a row");
}

#[test]
fn playback_shortcuts_follow_apple_music_and_stay_out_of_text_fields() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("shortcuts");
    let mut ui = local_ui();
    ui.settings.playback_volume = 0.5;
    ui.smtc.title = "Song".into();
    ui.smtc.album = "Album".into();
    ui.smtc.duration_sec = 200.0;
    ui.smtc.status = "Paused".into();
    ui.set_test_playhead_sec(60.0);
    const UP: u16 = 0x26;

    assert!(ui.on_playback_shortcut(UP, true, false, false, false));
    assert!((ui.settings.playback_volume - 0.55).abs() < 1e-6);
    assert!(ui.on_playback_shortcut(DOWN, true, false, false, true));
    assert!((ui.settings.playback_volume - 0.5).abs() < 1e-6);

    ui.settings.global_hotkeys_enabled = true;
    assert!(
        !ui.on_playback_shortcut(RIGHT, true, true, false, false),
        "Ctrl+Alt+Right is the global Next hotkey while those are on"
    );
    ui.settings.global_hotkeys_enabled = false;
    let before = ui.smtc.position_sec.max(60.0);
    assert!(ui.on_playback_shortcut(RIGHT, true, true, false, false));
    assert!((ui.smtc.position_sec - before - 10.0).abs() < 1.0);
    assert!(ui.on_playback_shortcut(LEFT, true, true, false, false));
    assert!((ui.smtc.position_sec - before).abs() < 1.0);

    assert!(!ui.on_playback_shortcut(b'L' as u16, false, false, false, false));
    assert!(ui.on_playback_shortcut(b'L' as u16, true, false, false, false));
    assert!(!ui.on_playback_shortcut(RIGHT, true, false, true, false), "Shift is not ours");

    ui.search_focused = true;
    assert!(!ui.on_playback_shortcut(RIGHT, true, false, false, false));
    ui.search_focused = false;
    ui.route = PageRoute::LocalMusic;
    ui.local_filter_focused = true;
    assert!(!ui.on_playback_shortcut(UP, true, false, false, false));
    ui.local_filter_focused = false;
    ui.close_prompt_open = true;
    assert!(!ui.on_playback_shortcut(UP, true, false, false, false));
}

#[test]
fn text_fields_edit_at_the_caret() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("field_edit");
    let mut ui = local_ui();
    ui.route = PageRoute::LocalMusic;
    ui.execute_action(UiAction::FocusLocalFilter);
    for ch in "晴天x".chars() {
        assert!(ui.on_char_input(ch));
    }
    let rev = ui.local_lib_rev;
    ui.on_text_key_down(LEFT, false, false);
    ui.on_text_key_down(LEFT, false, false);
    assert_eq!(ui.local_lib_rev, rev, "moving the caret does not refilter");
    assert!(ui.on_char_input('雨'));
    assert_eq!(ui.local_filter_query, "晴雨天x");
    ui.on_text_key_down(HOME, false, false);
    ui.on_text_key_down(DELETE, false, false);
    assert_eq!(ui.local_filter_query, "雨天x");
    assert!(ui.local_lib_rev != rev);
    ui.on_text_key_down(RIGHT, false, true);
    assert_eq!(ui.on_text_key_down(b'C' as u16, true, false).1.as_deref(), Some("雨"));
    assert_eq!(ui.on_text_key_down(b'X' as u16, true, false).1.as_deref(), Some("雨"));
    assert!(ui.on_paste_text("风"));
    assert_eq!(ui.local_filter_query, "风天x");
    ui.on_text_key_down(b'A' as u16, true, false);
    assert!(ui.on_char_input('\u{8}'));
    assert_eq!(ui.local_filter_query, "");

    // Danmaku keeps the site's limit of 100 characters however text arrives.
    ui.bili_video_stage.open = true;
    ui.bili_video_stage.danmaku_focused = true;
    ui.local_filter_focused = false;
    assert!(ui.on_paste_text(&"弹".repeat(130)));
    assert_eq!(ui.bili_video_stage.danmaku_input.chars().count(), 100);
    ui.on_char_input('弹');
    assert_eq!(ui.bili_video_stage.danmaku_input.chars().count(), 100);
}

#[test]
fn nas_password_cannot_be_copied() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("nas_password");
    let mut ui = AppUi::new(0);
    ui.route = PageRoute::Settings;
    ui.execute_action(UiAction::FocusNasField(2));
    assert!(ui.on_paste_text("hunter2"));
    ui.on_text_key_down(b'A' as u16, true, false);
    for key in [b'C', b'X'] {
        assert_eq!(ui.on_text_key_down(key as u16, true, false), (true, None));
    }
    assert_eq!(ui.nas_editor.password, "hunter2");
    ui.execute_action(UiAction::FocusNasField(1));
    assert!(ui.on_paste_text("user"));
    ui.on_text_key_down(b'A' as u16, true, false);
    assert_eq!(ui.on_text_key_down(b'C' as u16, true, false).1.as_deref(), Some("user"));
}

#[test]
fn proxy_field_replaces_the_old_address_and_keeps_edits_on_a_second_click() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("proxy_edit");
    let mut ui = AppUi::new(0);
    ui.route = PageRoute::Settings;
    ui.settings.playback_proxy_url = "http://old:1".into();
    let focus = || UiAction::FocusNetworkProxyUrl(NetworkProxyTarget::Playback);
    ui.execute_action(focus());
    assert!(ui.on_paste_text("http://new:2"));
    ui.execute_action(focus());
    assert_eq!(ui.network_proxy_editor.as_ref().unwrap().1, "http://new:2");
}

#[test]
fn ime_follows_the_focused_field() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("ime_point");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("ImePoint"));
    r.resize(1100, 780, 1.0);
    let mut ui = local_ui();
    ui.local_songs = shuffled_tracks();
    ui.route = PageRoute::LocalMusic;
    frames(&mut ui, &mut r);
    let field = ui.local_filter_rect;
    ui.on_mouse_down(field.center_x(), field.center_y());
    ui.on_mouse_up(field.center_x(), field.center_y());
    frames(&mut ui, &mut r);
    let (x0, y) = ui.ime_caret_point();
    assert!(ui.local_filter_rect.contains(x0, y - 4.0), "{x0},{y} in {:?}", ui.local_filter_rect);
    for ch in "Asp".chars() {
        ui.on_char_input(ch);
    }
    frames(&mut ui, &mut r);
    assert!(ui.ime_caret_point().0 > x0 + 10.0);

    // A click between letters puts the caret there.
    let (end, _) = ui.ime_caret_point();
    ui.on_mouse_down(x0 + 1.0, field.center_y());
    ui.on_mouse_up(x0 + 1.0, field.center_y());
    frames(&mut ui, &mut r);
    assert!(ui.ime_caret_point().0 < end - 5.0);
    ui.on_char_input('Z');
    assert_eq!(ui.local_filter_query, "ZAsp");

    // In the settings overlay the point includes the panel's position.
    ui.local_filter_focused = false;
    ui.open_settings_overlay(None);
    frames(&mut ui, &mut r);
    ui.settings_overlay_focus_search();
    ui.on_char_input('w');
    ui.on_char_input('i');
    frames(&mut ui, &mut r);
    let panel = ui.settings_overlay_rect;
    let (x, y) = ui.ime_caret_point();
    assert!(x > panel.x + 45.0 && x < panel.x + panel.w * 0.3, "{x} in {panel:?}");
    assert!(y > panel.y + 61.0 && y < panel.y + 100.0);
    assert_eq!(ui.on_text_key_down(b'A' as u16, true, false), (true, None));
    assert_eq!(ui.on_text_key_down(b'X' as u16, true, false).1.as_deref(), Some("wi"));
    if let Some(dir) = std::env::var_os("AMLIGHT_INPUT_PROOF_DIR").map(PathBuf::from) {
        ui.on_char_input('w');
        frames(&mut ui, &mut r);
        r.save_backbuffer_to_png(&dir.join("settings-search.png")).unwrap();
    }
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn alt_gr_is_text_and_ctrl_alt_is_a_shortcut() {
    use crate::{is_typed_char, shortcut_modifiers};
    assert_eq!(shortcut_modifiers(true, false, false, true), (false, false));
    assert_eq!(shortcut_modifiers(true, false, true, false), (true, true));
    assert_eq!(shortcut_modifiers(false, true, false, false), (true, false));
    assert_eq!(shortcut_modifiers(false, false, false, true), (false, true));
    let l_stroke = 'ł' as u16;
    assert!(is_typed_char(l_stroke, true, true));
    assert!(!is_typed_char(l_stroke, true, false));
    assert!(!is_typed_char(22, true, true), "Ctrl+V's control code is not text");
    assert!(is_typed_char(13, true, false));
}

#[test]
fn window_placement_survives_settings_and_old_files_load() {
    let mut s = AppSettings::default();
    let mut old = serde_json::to_value(&s).unwrap();
    old.as_object_mut().unwrap().remove("window_placement");
    let loaded: AppSettings = serde_json::from_value(old).unwrap();
    assert!(loaded.window_placement.is_none());
    s.window_placement = Some(crate::window_placement::WindowPlacement {
        x: -1800,
        y: 40,
        w: 1280,
        h: 820,
        maximized: true,
        scale: 1.25,
    });
    let back: AppSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back.window_placement, s.window_placement);
}

#[test]
fn new_prompts_are_translated() {
    use crate::i18n::{translate_ui_text_for, ResolvedLang};
    for text in [
        "打开",
        "添加",
        "打开专辑",
        "打开艺人",
        "将此项目移到回收站？",
        "可从 Windows 回收站还原。",
        "移到回收站",
        "无法移到回收站，文件未删除",
        "添加到本地音乐？",
        "添加后将扫描文件夹中的歌曲。",
        "此文件夹已添加",
        "粘贴的内容不是有效的 Media-User-Token，未保存",
    ] {
        for lang in [ResolvedLang::ZhTw, ResolvedLang::En, ResolvedLang::Ja, ResolvedLang::Ko] {
            assert_ne!(translate_ui_text_for(text, lang), text, "{text}");
        }
    }
}

fn button(x: f32, action: UiAction) -> HitRegion {
    HitRegion {
        rect: RectF::new(x, 100.0, 60.0, 32.0),
        action,
    }
}

#[test]
fn a_click_counts_only_where_it_began() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("press_target");
    let mut ui = local_ui();
    ui.hit_regions = vec![
        button(300.0, UiAction::ToggleSidebarEdit),
        button(400.0, UiAction::ToggleQueuePopover),
    ];
    let mut click = |from: f32, to: f32| {
        ui.on_mouse_down(from, 110.0);
        ui.on_mouse_up(to, 110.0);
        (ui.sidebar_edit_mode, ui.show_queue_popover)
    };
    assert_eq!(click(310.0, 340.0), (true, false), "a small slip stays a click");
    assert_eq!(click(310.0, 410.0), (true, false), "let go on another button");
    assert_eq!(click(310.0, 700.0), (true, false), "let go beside it");
    assert_eq!(click(700.0, 410.0), (true, false), "pressed beside it");
    assert_eq!(click(410.0, 410.0), (true, true));
    // A list that moves under a held button must not play a different song.
    ui.show_queue_popover = false;
    let row = |id: &str| button(300.0, UiAction::RunSearchQuery(id.into()));
    ui.hit_regions = vec![row("a")];
    ui.on_mouse_down(310.0, 110.0);
    ui.hit_regions = vec![row("b")];
    ui.on_mouse_up(310.0, 110.0);
    assert!(ui.search_query.is_empty());
}

#[test]
fn menus_do_not_stay_behind_another_window() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("menu_window");
    let mut ui = local_ui();
    ui.wake_hwnd = 1;
    ui.show_lyrics_overlay = true;
    ui.lyrics_open_spring.snap(1.0);
    let menu = || {
        let button = RectF::new(300.0, 100.0, 40.0, 40.0);
        Some(ContextMenuState::new(button, ContextMenuTarget::NowPlaying, true))
    };
    ui.context_menu = menu();
    ui.navigate_to(PageRoute::Settings);
    assert!(ui.context_menu.is_none() && ui.show_lyrics_overlay, "the settings have their own window");

    ui.context_menu = menu();
    ui.show_more_popover = true;
    ui.show_queue_popover = true;
    ui.on_window_focus_lost();
    assert!(ui.context_menu.is_none() && !ui.show_more_popover);
    assert!(ui.show_queue_popover, "the queue is no menu");
}

#[test]
fn a_menu_opens_and_closes_when_the_button_goes_down() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("menu_press");
    let mut ui = local_ui();
    ui.hit_regions = vec![
        button(300.0, UiAction::ToggleMorePopover),
        button(400.0, UiAction::ToggleQueuePopover),
        button(500.0, UiAction::RunSearchQuery("a".into())),
    ];
    for open in [true, false] {
        ui.on_mouse_down(310.0, 110.0);
        assert_eq!(ui.show_more_popover, open, "the press counts");
        // The menu may have come under the pointer by now.
        ui.on_mouse_up(if open { 510.0 } else { 310.0 }, 110.0);
        assert_eq!(ui.show_more_popover, open, "letting go does nothing more");
        assert!(ui.search_query.is_empty() && !ui.mouse_down);
    }
    ui.on_mouse_down(410.0, 110.0);
    assert!(!ui.show_queue_popover, "other buttons wait for the whole click");
    ui.on_mouse_up(410.0, 110.0);
    assert!(ui.show_queue_popover);
    ui.show_queue_popover = false;

    // Like any press beside a text field, it ends the typing there.
    ui.search_focused = true;
    ui.local_filter_focused = true;
    ui.on_mouse_down(310.0, 110.0);
    assert!(!ui.text_input_active() && ui.show_more_popover);
    ui.on_mouse_up(310.0, 110.0);
    ui.show_more_popover = false;

    // A press that is taken away does not swallow the next click.
    ui.on_mouse_down(310.0, 110.0);
    assert!(ui.cancel_pointer_drag());
    ui.show_more_popover = false;
    ui.on_mouse_down(510.0, 110.0);
    ui.on_mouse_up(510.0, 110.0);
    assert_eq!(ui.search_query, "a");

    // Nothing opens beneath a question.
    ui.close_prompt_open = true;
    ui.on_mouse_down(310.0, 110.0);
    ui.on_mouse_up(310.0, 110.0);
    assert!(!ui.show_more_popover);
    ui.close_prompt_open = false;

    // On the lyrics page.
    ui.show_lyrics_overlay = true;
    let dots = RectF::new(300.0, 100.0, 40.0, 40.0);
    ui.lyrics_view.hit_zones = vec![crate::lyrics_view::LyricsHitZone {
        rect: dots,
        action: LyricsHitAction::OpenMoreMenu(dots),
        line_idx: None,
    }];
    ui.on_mouse_down(310.0, 110.0);
    assert!(ui.context_menu.is_some());
    ui.on_mouse_up(310.0, 110.0);
    assert!(ui.context_menu.is_some());
}

#[test]
fn app_shortcuts_lead_around_the_app() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("app_shortcuts");
    let mut ui = local_ui();
    ui.route = PageRoute::Home;
    let ctrl = |ui: &mut AppUi, key: u8| ui.on_app_shortcut(key.into(), true, false, false, false);
    assert!(ctrl(&mut ui, b'2'));
    assert_eq!(ui.route, PageRoute::Browse);
    assert!(ctrl(&mut ui, b'7'));
    assert_eq!(ui.route, PageRoute::LibAlbums);
    assert!(ctrl(&mut ui, b'7'));
    assert!(!ui.albums_cover_flow, "the same page again must not switch Cover Flow on");
    ui.settings.hidden_sidebar_keys = vec!["browse".into()];
    assert!(ctrl(&mut ui, b'2'));
    assert_eq!(ui.route, PageRoute::Radio, "hidden entries are not counted");

    // Back and forward, by key and as a mouse button would.
    ui.scroll_y = 120.0;
    assert!(ui.on_app_shortcut(0xDB, true, false, false, false));
    assert_eq!(ui.route, PageRoute::LibAlbums);
    assert!(ui.trigger_back_navigation());
    assert_eq!(ui.route, PageRoute::Browse);
    assert!(ui.on_app_shortcut(RIGHT, false, true, false, false));
    assert!(ui.on_app_shortcut(0xDD, true, false, false, false));
    assert_eq!((ui.route.clone(), ui.scroll_y), (PageRoute::Radio, 120.0));
    assert!(!ui.trigger_forward_navigation());
    assert!(ui.trigger_back_navigation());
    ui.execute_action(UiAction::Navigate(PageRoute::LibSongs));
    assert!(!ui.trigger_forward_navigation(), "a new page ends the way forward");

    // Mute brings the old volume back.
    ui.execute_action(UiAction::SetVolumeRatio(0.4));
    assert!(ui.on_playback_shortcut(DOWN, true, true, false, false));
    assert_eq!(ui.settings.playback_volume, 0.0);
    assert!(ui.on_playback_shortcut(DOWN, true, true, false, true));
    assert_eq!(ui.settings.playback_volume, 0.0, "a held key mutes once");
    assert!(ui.on_playback_shortcut(DOWN, true, true, false, false));
    assert!((ui.settings.playback_volume - 0.4).abs() < 1e-6);

    assert!(ui.on_app_shortcut(b'U'.into(), true, true, false, false));
    assert!(ui.show_queue_popover);
    ui.close_prompt_open = true;
    assert!(!ctrl(&mut ui, b'1'), "a question comes first");
    assert_eq!(ui.route, PageRoute::LibSongs);
}

#[test]
fn escape_closes_the_sidebar_drawer_and_edit_mode() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("esc_drawer");
    let mut ui = local_ui();
    ui.last_win_w = 700.0;
    ui.sidebar_edit_mode = true;
    ui.narrow_sidebar_overlay_open = true;
    ui.navigate_to(PageRoute::LibSongs);
    ui.narrow_sidebar_overlay_open = true;
    assert!(ui.trigger_back_navigation());
    assert!(!ui.narrow_sidebar_overlay_open);
    assert_eq!(ui.route, PageRoute::LibSongs, "the drawer covers the page");
    assert!(ui.handle_escape_key());
    assert!(!ui.sidebar_edit_mode);
    assert!(!ui.handle_escape_key());
}

#[test]
fn search_shortcut_always_shows_the_box_it_types_into() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("search_key");
    let mut ui = local_ui();
    // A window too narrow for the sidebar: the drawer opens and stays while typing.
    ui.last_win_w = 700.0;
    ui.search_from_shortcut();
    assert!(ui.search_focused && ui.narrow_sidebar_overlay_open);
    assert_eq!(ui.route, PageRoute::Search);
    ui.on_char_input('a');
    assert!(ui.narrow_sidebar_overlay_open);
    ui.on_char_input('\r');
    assert!(!ui.narrow_sidebar_overlay_open, "Enter uncovers the results");
    assert!(!ui.search_focused);
    // A wide window whose sidebar is hidden, with the lyrics in front.
    ui.last_win_w = 1200.0;
    ui.settings.sidebar_collapsed = true;
    ui.show_lyrics_overlay = true;
    ui.search_from_shortcut();
    assert!(!ui.settings.sidebar_collapsed && !ui.show_lyrics_overlay && ui.search_focused);
    assert_eq!(ui.search_selected_text().as_deref(), Some("a"));
}

#[test]
fn pointer_shapes_follow_what_lies_on_top() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("cursor");
    let mut ui = local_ui();
    (ui.last_win_w, ui.last_win_h) = (1200.0, 800.0);
    ui.hit_regions = vec![
        button(300.0, UiAction::TogglePlayPause),
        button(400.0, UiAction::FocusLocalFilter),
        button(500.0, UiAction::WindowToggleMaximize),
    ];
    assert!(ui.wants_hand_cursor_at(310.0, 110.0));
    assert!(ui.is_text_cursor_at(410.0, 110.0));
    assert!(ui.is_maximize_button_at(510.0, 110.0));
    assert!(!ui.wants_hand_cursor_at(700.0, 110.0));
    ui.hit_regions.push(HitRegion {
        rect: RectF::new(0.0, 0.0, 1200.0, 800.0),
        action: UiAction::CloseContextMenu,
    });
    assert!(!ui.wants_hand_cursor_at(310.0, 110.0), "a dialog covers the button");
    assert!(!ui.is_maximize_button_at(510.0, 110.0));
}

#[test]
fn space_acts_once_on_the_video_page() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("video_space");
    let mut ui = local_ui();
    ui.bili_video_stage.open = true;
    ui.smtc.status = "Paused".into();
    ui.smtc.title = "Song".into();
    assert!(ui.on_bili_video_key_down(0x20, false, false, false, false));
    let after_key = ui.smtc.status.clone();
    assert!(ui.on_char_input(' '), "Windows sends the character as well");
    assert_eq!(ui.smtc.status, after_key);
}

/// Draws a few frames, checks that the window has come to rest, and keeps a picture if asked to.
fn settle(ui: &mut AppUi, r: &mut D2DRenderer, name: &str) {
    frames(ui, r);
    assert!(!ui.key_focus.is_waiting(), "{name}: still waiting");
    if let Some(dir) = std::env::var_os("AMLIGHT_INPUT_PROOF_DIR").map(PathBuf::from) {
        r.save_backbuffer_to_png(&dir.join(format!("{name}.png"))).unwrap();
    }
}

fn press(ui: &mut AppUi, vk: u16) -> bool {
    ui.on_focus_key(vk, false, false, false, false)
}

fn focused(ui: &AppUi) -> String {
    ui.focused_action().map(|a| format!("{a:?}")).unwrap_or_default()
}

/// Presses Tab until it comes round, and names each stop.
fn tab_round(ui: &mut AppUi, r: &mut D2DRenderer, name: &str) -> Vec<String> {
    let mut stops: Vec<String> = Vec::new();
    let mut places = Vec::new();
    for i in 0..60 {
        assert!(press(ui, TAB));
        settle(ui, r, &format!("{name}-tab-{i:02}"));
        let at = focused(ui);
        assert!(!at.is_empty(), "stop {i} is lost");
        let place = (at.clone(), ui.key_focus.rect_for_test().x as i32);
        if places.first() == Some(&place) {
            println!("{name}: {stops:#?}");
            return stops;
        }
        places.push(place);
        stops.push(at);
    }
    panic!("Tab does not come round: {stops:#?}");
}

#[test]
fn the_keyboard_walks_a_long_list_and_its_menu() {
    const APPS: u16 = 0x5D;
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("key_walk");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("KeyWalk"));
    r.resize(1200, 800, 1.0);
    let mut ui = local_ui();
    ui.local_songs = (0..60)
        .map(|i| test_track(&format!("local:{i}"), &format!("Song {i:02}"), "Artist"))
        .collect();
    ui.local_lib_rev = ui.local_lib_rev.wrapping_add(1);
    ui.route = PageRoute::LocalMusic;
    ui.smtc.title = "Song 00".into();
    ui.smtc.artist = "Artist".into();
    ui.smtc.duration_sec = 200.0;
    frames(&mut ui, &mut r);

    let stops = tab_round(&mut ui, &mut r, "songs");
    let count = |what: &str| stops.iter().filter(|s| s.starts_with(what)).count();
    assert_eq!(count("Navigate(LocalMusic)"), 1, "the sidebar is entered at the open page");
    assert_eq!(count("TogglePlayPause"), 1);
    assert_eq!(count("PlayLocalVisibleTracks"), 2, "the Play button, and the list once");
    assert_eq!(count("OpenLocalVisibleTrackContextMenu"), 0);

    while !(focused(&ui).starts_with("PlayLocalVisibleTracks")
        && ui.key_focus.rect_for_test().w > 300.0)
    {
        press(&mut ui, TAB);
        frames(&mut ui, &mut r);
    }
    for i in 1..=30 {
        press(&mut ui, DOWN);
        settle(&mut ui, &mut r, &format!("songs-down-{i:02}"));
        let rect = ui.key_focus.rect_for_test();
        assert!(rect.y >= TOP_BAR_GUARD_H && rect.bottom() <= 710.0, "row {i} at {rect:?}");
    }
    assert!(focused(&ui).contains("index: 30"), "{}", focused(&ui));
    assert!(press(&mut ui, APPS));
    settle(&mut ui, &mut r, "songs-menu");
    assert!(ui.context_menu.is_some());
    press(&mut ui, DOWN);
    settle(&mut ui, &mut r, "songs-menu-down");
    assert!(ui.handle_escape_key());
    settle(&mut ui, &mut r, "songs-menu-closed");
    assert!(focused(&ui).contains("index: 30"), "back on the song: {}", focused(&ui));
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn the_keyboard_opens_an_album_and_comes_back_to_its_card() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("key_album");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("KeyAlbum"));
    r.resize(1200, 800, 1.0);
    let mut ui = local_ui();
    let cards = (0..24)
        .map(|i| MediaCardItem {
            id: format!("album{i}"),
            kind: "local-album".into(),
            title: format!("Album {i:02}"),
            subtitle: "Artist".into(),
            ..Default::default()
        })
        .collect();
    ui.lib_cards.insert("albums".into(), cards);
    ui.lib_route_fetched_at.insert(
        AppUi::lib_route_cache_key(PlaybackBackend::Local, "albums"),
        Instant::now(),
    );
    ui.route = PageRoute::LibAlbums;
    frames(&mut ui, &mut r);
    let stops = tab_round(&mut ui, &mut r, "albums");
    let cards = stops.iter().filter(|s| s.starts_with("OpenContainerFromCard")).count();
    assert_eq!(cards, 1, "the grid is one stop: {stops:#?}");
    while !focused(&ui).starts_with("OpenContainerFromCard") {
        press(&mut ui, TAB);
        frames(&mut ui, &mut r);
    }
    press(&mut ui, RIGHT);
    assert!(focused(&ui).contains("album1\""), "{}", focused(&ui));
    for i in 0..3 {
        press(&mut ui, DOWN);
        settle(&mut ui, &mut r, &format!("albums-down-{i}"));
    }
    let card = focused(&ui);
    assert!(card.starts_with("OpenContainerFromCard"), "{card}");
    assert!(ui.scroll_y > 100.0, "the page follows the ring");
    ui.on_focus_key(0x0D, false, false, false, false);
    assert!(ui.on_char_input('\r'));
    assert!(matches!(ui.route, PageRoute::ContainerDetail { .. }));
    settle(&mut ui, &mut r, "albums-opened");
    assert!(ui.trigger_back_navigation());
    settle(&mut ui, &mut r, "albums-back");
    let same = |s: &str| s.split("card_rect").next().map(str::to_string);
    assert_eq!(same(&focused(&ui)), same(&card), "back on the card");
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

fn ui_with_songs() -> AppUi {
    let mut ui = local_ui();
    ui.local_songs = (0..20)
        .map(|i| test_track(&format!("local:{i}"), &format!("Song {i:02}"), "Artist"))
        .collect();
    ui.local_lib_rev = ui.local_lib_rev.wrapping_add(1);
    ui.route = PageRoute::LocalMusic;
    ui.smtc.title = "Song 00".to_string();
    ui.smtc.artist = "Artist".to_string();
    ui.smtc.duration_sec = 200.0;
    ui
}

#[test]
fn enter_chooses_the_highlighted_menu_row() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("menu_enter");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("AMLightMenuEnter"));
    r.resize(1200, 800, 1.0);
    let mut ui = ui_with_songs();
    frames(&mut ui, &mut r);
    let on_a_song = |ui: &AppUi| {
        focused(ui).starts_with("PlayLocalVisibleTracks") && ui.key_focus.rect_for_test().w > 300.0
    };
    for _ in 0..90 {
        if on_a_song(&ui) {
            break;
        }
        press(&mut ui, TAB);
        frames(&mut ui, &mut r);
    }
    assert!(on_a_song(&ui));
    let row = focused(&ui);

    const MENU_KEY: u16 = 0x5D;
    assert!(press(&mut ui, MENU_KEY));
    frames(&mut ui, &mut r);
    assert_eq!(ui.menu_nav.hot, Some((false, 0)), "the keyboard starts on the first row");
    let to = ui
        .menu_nav
        .rows
        .iter()
        .position(|m| matches!(m.action, UiAction::GoToArtistExact(_)))
        .expect("a song's menu leads to its artist");
    for _ in 0..to {
        assert!(ui.on_menu_key_down(DOWN));
        frames(&mut ui, &mut r);
    }
    assert_eq!(ui.menu_nav.hot, Some((false, to)));
    assert_eq!(focused(&ui), row, "the song below keeps its place");
    let seq = ui.play_start_seq;
    assert!(ui.on_char_input('\r'));
    assert!(ui.context_menu.is_none());
    assert_eq!(ui.play_start_seq, seq, "nothing was played");
    assert_eq!(ui.test_artist_lookup.as_deref(), Some("Artist"), "the artist opens");
    drop(ui);
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn every_destructive_question_starts_on_cancel() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("prompt_focus");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("AMLightPromptFocus"));
    r.resize(1200, 800, 1.0);
    let mut ui = ui_with_songs();
    frames(&mut ui, &mut r);
    press(&mut ui, TAB);
    frames(&mut ui, &mut r);
    let ask = |ui: &mut AppUi| {
        ui.open_confirm_prompt(ConfirmPrompt {
            title: "清空缓存",
            subject: String::new(),
            note: "",
            confirm_label: "清空",
            destructive: true,
            action: ConfirmAction::Run(Box::new(UiAction::ToggleShuffleMode)),
        });
    };
    for round in 0..3 {
        // The last one takes the place of a question that is still open.
        ask(&mut ui);
        frames(&mut ui, &mut r);
        assert_eq!(focused(&ui), "ClosePromptCancel", "question {round}");
        press(&mut ui, TAB);
        frames(&mut ui, &mut r);
        assert_eq!(focused(&ui), "ConfirmPromptAccept");
        if round == 1 {
            continue;
        }
        let before = ui.shuffle_on;
        assert!(ui.on_char_input('\r'));
        assert!(!ui.close_prompt_open && ui.shuffle_on != before);
        for _ in 0..10 {
            frames(&mut ui, &mut r);
        }
    }
    drop(ui);
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn a_held_key_answers_no_question() {
    use crate::repeat_may_type;
    assert!(!repeat_may_type('\r', true), "not even in the dialog that names a playlist");
    assert!(!repeat_may_type('\r', false));
    assert!(!repeat_may_type(' ', false));
    assert!(repeat_may_type(' ', true) && repeat_may_type('a', true));
    assert!(repeat_may_type('\u{8}', true), "Backspace deletes as long as it is held");
}

#[test]
fn enter_answers_the_marked_button_when_a_playlist_is_deleted() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("playlist_delete_keys");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("AMLightPlaylistDelete"));
    r.resize(1200, 800, 1.0);
    let mut ui = ui_with_songs();
    let _ = local_media::update_user_library(|lib| lib.create_playlist("Mix", &[]));
    let id = local_media::user_library().playlists[0].id.clone();
    let playlists = || local_media::user_library().playlists.len();
    frames(&mut ui, &mut r);
    press(&mut ui, TAB);
    frames(&mut ui, &mut r);
    ui.handle_local_playlist_action(LocalPlaylistAction::Delete(id.clone()));
    frames(&mut ui, &mut r);
    assert!(focused(&ui).contains("Cancel"), "{}", focused(&ui));
    assert!(ui.on_char_input('\r'));
    assert!(ui.local_playlist_dialog.is_none());
    assert_eq!(playlists(), 1, "Cancel was marked");

    for _ in 0..10 {
        frames(&mut ui, &mut r);
    }
    ui.handle_local_playlist_action(LocalPlaylistAction::Delete(id));
    frames(&mut ui, &mut r);
    assert!(press(&mut ui, TAB));
    frames(&mut ui, &mut r);
    assert!(focused(&ui).contains("Confirm"), "{}", focused(&ui));
    assert!(ui.on_char_input('\r'));
    assert_eq!(playlists(), 0);
    drop(ui);
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn settings_do_not_open_below_a_question() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("settings_below_question");
    let mut ui = local_ui();
    ui.route = PageRoute::LibAlbums;
    ui.close_prompt_open = true;
    ui.settings_from_shortcut();
    assert!(ui.route == PageRoute::LibAlbums && !ui.show_settings_overlay);
    ui.close_prompt_open = false;
    ui.settings_from_shortcut();
    assert!(ui.route == PageRoute::Settings || ui.show_settings_overlay);
}

#[test]
fn forward_waits_for_the_page_before_it_scrolls() {
    let mut ui = local_ui();
    ui.navigate_to(PageRoute::LibAlbums);
    ui.scroll_y = 900.0;
    assert!(ui.trigger_back_navigation());
    assert!(ui.trigger_forward_navigation());
    assert_eq!((ui.route.clone(), ui.scroll_y), (PageRoute::LibAlbums, 900.0));
    assert!(ui.scroll_restore.is_some(), "a page that is still loading is too short for it");
}

#[test]
fn an_empty_bilibili_result_page_has_a_way_back() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("bili_empty_page");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("AMLightBiliEmptyPage"));
    r.resize(1200, 800, 1.0);
    let mut ui = local_ui();
    ui.settings.playback_backend = PlaybackBackend::Bilibili;
    ui.route = PageRoute::Search;
    for field in [&mut ui.search_query, &mut ui.search_completed_query, &mut ui.last_dispatched_query] {
        *field = "night".to_string();
    }
    (ui.search_page, ui.search_num_pages) = (3, 3);
    frames(&mut ui, &mut r);
    let actions: Vec<String> = ui.hit_regions.iter().map(|h| format!("{:?}", h.action)).collect();
    assert!(actions.iter().any(|a| a == "SearchPrevPage"), "{actions:#?}");
    drop(ui);
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn the_cover_of_the_current_library_song_pauses_it() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("library_song_pause");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("AMLightLibrarySongPause"));
    r.resize(1200, 800, 1.0);
    let mut ui = ui_with_songs();
    ui.lib_songs = ui.local_songs.clone();
    ui.lib_songs_rev = ui.lib_songs_rev.wrapping_add(1);
    ui.route = PageRoute::LibSongs;
    ui.smtc.adam_id = Some("local:3".to_string());
    ui.smtc.status = "Playing".to_string();
    frames(&mut ui, &mut r);
    let row = |index: usize| {
        let is_row = |a: &UiAction| matches!(a, UiAction::PlayTrackList { index: i, .. } if *i == index);
        ui.hit_regions.iter().find(|h| is_row(&h.action)).expect("row is drawn").rect
    };
    let hit = |x: f32, y: f32| {
        let top = ui.hit_regions.iter().rev().find(|h| h.rect.contains(x, y)).unwrap();
        matches!(top.action, UiAction::TogglePlayPause)
    };
    let (current, other) = (row(3), row(4));
    assert!(hit(current.x + 25.0, current.center_y()), "the cover shows a pause sign");
    assert!(!hit(current.x + 160.0, current.center_y()), "its title starts the song again");
    assert!(!hit(other.x + 25.0, other.center_y()));
    drop(ui);
    drop(r);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn another_version_of_the_song_that_plays_is_not_the_current_one() {
    let mut ui = local_ui();
    ui.smtc.title = "Song".to_string();
    ui.smtc.artist = "Artist".to_string();
    ui.smtc.status = "Playing".to_string();
    let mut state = |playing: &str, id: &str| {
        ui.smtc.adam_id = Some(playing.to_string());
        ui.current_track_state(&test_track(id, "Song", "Artist"))
    };
    assert_eq!(state("100", "100"), Some(true));
    assert_eq!(state("100", "200"), None, "the live version");
    assert_eq!(state("ne:1", "ne:2"), None);
    assert_eq!(state("100", "i.abc"), Some(true), "the library names songs of the catalog anew");
    assert_eq!(state("", "200"), Some(true));
}
