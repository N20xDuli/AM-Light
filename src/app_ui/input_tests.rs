use super::tests::{
    create_offscreen_test_renderer, destroy_offscreen_test_window, test_track,
};
use super::*;
use windows::core::w;

const LEFT: u16 = 0x25;
const RIGHT: u16 = 0x27;
const HOME: u16 = 0x24;
const DELETE: u16 = 0x2E;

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
        assert!(ui.on_right_click(x, y) && ui.context_menu.is_none());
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
    const DOWN: u16 = 0x28;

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
