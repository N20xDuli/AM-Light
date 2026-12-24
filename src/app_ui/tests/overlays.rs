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
fn an_open_menu_holds_the_wheel_and_moves_on_right_click() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("menu_wheel");
    let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("MenuWheel"));
    r.resize(1100, 520, 1.0);
    let mut ui = am_ui(3, false);
    ui.settings.reduce_motion = true;
    frames(&mut ui, &mut r, 3);
    let (first, other) = (song_row(&ui, 0), song_row(&ui, 3));
    assert!(ui.on_right_click(first.x + 80.0, first.center_y()));
    frames(&mut ui, &mut r, 3);
    ui.max_scroll_y = 500.0;
    ui.on_mouse_move(other.right() - 90.0, other.center_y());
    ui.on_wheel(-3.0);
    assert_eq!(ui.scroll_target_y, 0.0, "the page under a menu stays");

    assert!(ui.on_right_click(other.right() - 90.0, other.center_y()));
    let cm = ui.context_menu.as_ref().expect("opens where the pointer is now");
    assert!(matches!(&cm.target, ContextMenuTarget::Track(t) if t.name == "Elm"));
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
