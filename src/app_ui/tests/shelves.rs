//! Shelves of Home, New and Radio on a real (offscreen) page.
use super::*;
use crate::am_api::{EditorialItem, EditorialShelf, EditorialShelfKind};

const DT: f32 = 1.0 / 60.0;

struct Page {
    ui: AppUi,
    r: D2DRenderer,
    hwnd: windows::Win32::Foundation::HWND,
    com_init: bool,
    _data: crate::paths::ScopedTestDataDir,
}

impl Page {
    fn new(route: PageRoute) -> Self {
        let _data = crate::paths::ScopedTestDataDir::temp_unique("shelves");
        let (hwnd, com_init, mut r) =
            create_offscreen_test_renderer(windows::core::w!("AMLightShelves"));
        r.resize(1280, 820, 1.0);
        let mut ui = AppUi::new(0);
        ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
        ui.settings.motion_artwork_enabled = false;
        ui.route = route;
        ui.route_trans = 1.0;
        ui.sidebar_open_spring.snap(1.0);
        Self {
            ui,
            r,
            hwnd,
            com_init,
            _data,
        }
    }

    fn frame(&mut self) {
        self.ui.step_and_render_ex(&mut self.r, DT, true);
    }

    fn settle(&mut self) {
        for _ in 0..240 {
            self.frame();
            if !self.ui.has_active_ui_motion() {
                return;
            }
        }
        panic!("the page never comes to rest");
    }

    fn hits(&self, want: impl Fn(&UiAction) -> bool) -> Vec<RectF> {
        self.ui
            .hit_regions
            .iter()
            .filter(|h| want(&h.action))
            .map(|h| h.rect)
            .collect()
    }

    /// Pixels of about this colour in an area.
    fn count(&self, area: RectF, wanted: Color) -> u32 {
        let (w, h, px) = self.r.readback_backbuffer_bgra().expect("read back");
        let near = |v: u8, c: f32| (f32::from(v) - c * 255.0).abs() < 28.0;
        let mut n = 0;
        for y in area.y.max(0.0) as u32..(area.bottom() as u32).min(h) {
            for x in area.x.max(0.0) as u32..(area.right() as u32).min(w) {
                let i = ((y * w + x) * 4) as usize;
                n += u32::from(near(px[i], wanted.b) && near(px[i + 1], wanted.g) && near(px[i + 2], wanted.r));
            }
        }
        n
    }

    fn card(&self, wanted: &str) -> Option<RectF> {
        self.hits(|a| matches!(a, UiAction::OpenContainerFromCard { id, .. } if id == wanted))
            .first()
            .copied()
    }

    fn close(self) {
        assert_eq!(self.r.total_d2d_end_draw_errors(), 0);
        drop(self.r);
        destroy_offscreen_test_window(self.hwnd, self.com_init);
    }
}

fn shelf(title: &str, kind: EditorialShelfKind, n: usize) -> EditorialShelf {
    EditorialShelf {
        title: title.to_string(),
        subtitle: String::new(),
        kind,
        items: (0..n)
            .map(|i| EditorialItem {
                id: format!("{title}-{i}"),
                kind: "album".to_string(),
                play_kind: "albums".to_string(),
                title: format!("Album {i}"),
                subtitle: "Artist".to_string(),
                ..Default::default()
            })
            .collect(),
    }
}

fn is_arrow(a: &UiAction, to_the_right: bool) -> bool {
    matches!(a, UiAction::PageShelf { forward, .. } if *forward == to_the_right)
}

#[test]
fn a_shelf_pages_with_its_arrows_and_lines_up_again() {
    let mut p = Page::new(PageRoute::Home);
    p.ui.home_shelves = vec![
        shelf("recent", EditorialShelfKind::SquareShelf, 12),
        shelf("short", EditorialShelfKind::SquareShelf, 3),
    ];
    // Two rows on a page with few shelves, so give it more of them.
    p.ui.home_shelves.push(shelf("c", EditorialShelfKind::SquareShelf, 3));
    p.ui.home_shelves.push(shelf("d", EditorialShelfKind::SquareShelf, 3));
    p.settle();
    assert!(p.hits(|a| matches!(a, UiAction::PageShelf { .. })).is_empty(), "arrows need the pointer");
    let first = p.card("recent-0").expect("first card");
    let peek = p.card("recent-5").expect("the next card peeks in");
    assert!(peek.w < 20.0 && (peek.right() - 1280.0).abs() < 0.5, "{peek:?}");

    p.ui.on_mouse_move(first.center_x(), first.y + 60.0);
    p.settle();
    assert!(p.hits(|a| is_arrow(a, false)).is_empty(), "nothing to the left yet");
    let right = p.hits(|a| is_arrow(a, true))[0];
    assert!((right.center_x() - (1280.0 - 32.0)).abs() < 1.0, "on the right margin: {right:?}");

    p.ui.on_mouse_move(right.center_x(), right.center_y());
    p.frame();
    p.ui.on_mouse_down(right.center_x(), right.center_y());
    p.ui.on_mouse_up(right.center_x(), right.center_y());
    p.frame();
    p.frame();
    assert!(p.ui.needs_continuous_animation(), "the glide asks for frames");
    p.settle();
    let now_first = p.card("recent-5").expect("next page");
    assert!((now_first.x - first.x).abs() < 0.5 && (now_first.w - first.w).abs() < 0.5);
    // Cards that left the page do not stay clickable below the sidebar.
    assert!(p.ui.hit_regions.iter().all(|h| match &h.action {
        UiAction::OpenContainerFromCard { .. } => h.rect.x >= 264.0,
        _ => true,
    }));
    assert!(!p.hits(|a| is_arrow(a, false)).is_empty(), "now there is a way back");

    // A fresh visit starts at the first card, the wheel moves on by one.
    p.ui.navigate_to(PageRoute::LibRecent);
    p.ui.navigate_to(PageRoute::Home);
    p.settle();
    assert!((p.card("recent-0").expect("reset").x - first.x).abs() < 0.5);
    assert!(!p.ui.shelf_wheel(1.0, 40.0, first.center_y()), "the sidebar is no shelf");
    assert!(p.ui.shelf_wheel(1.0, first.center_x(), first.center_y()));
    p.settle();
    assert!((p.card("recent-1").expect("one card on").x - first.x).abs() < 0.5);
    p.close();
}

#[test]
fn a_heading_opens_the_full_shelf_when_cards_are_hidden() {
    let mut p = Page::new(PageRoute::Home);
    p.ui.home_shelves = vec![
        shelf("long", EditorialShelfKind::HomeTopPicks, 9),
        shelf("short", EditorialShelfKind::SquareShelf, 3),
    ];
    p.settle();
    let toggles = |p: &Page, title: &str| {
        p.hits(|a| matches!(a, UiAction::ToggleHomeShelfExpand(id) if id == title))
    };
    let (link, see_all) = (toggles(&p, "long")[0], toggles(&p, "long")[1]);
    assert!(link.h >= 28.0 && see_all.h >= 28.0);
    assert!(link.x < 300.0 && link.w < 200.0, "only the title itself: {link:?}");
    assert!(toggles(&p, "short").is_empty(), "nothing more to show");
    p.ui.execute_action(UiAction::ToggleHomeShelfExpand("long".to_string()));
    p.settle();
    for i in 0..3 {
        assert!(p.card(&format!("long-{i}")).is_some());
    }
    let (a, b) = (p.card("long-0").unwrap(), p.card("long-3").expect("second row"));
    assert!(b.y > a.y && (b.x - a.x).abs() < 0.5);
    assert_eq!(toggles(&p, "long").len(), 2, "and it closes the same way");
    p.close();
}

#[test]
fn the_song_in_the_player_pauses_from_its_card() {
    let song = |i: usize| AgentTrackInput {
        id: format!("{}", 1000 + i),
        kind: Some("songs".to_string()),
        name: format!("Song {i}"),
        artist_name: "Artist".to_string(),
        duration_sec: 200.0,
        ..Default::default()
    };
    let mut p = Page::new(PageRoute::Home);
    p.ui.home_sections = vec![HomeSection {
        id: "songs".to_string(),
        title: "Songs".to_string(),
        layout: HomeSectionLayout::TrackGrid,
        tracks: (0..20).map(song).collect(),
        ..Default::default()
    }];
    p.ui.smtc.title = "Song 1".to_string();
    p.ui.smtc.artist = "Artist".to_string();
    p.ui.smtc.adam_id = Some("1001".to_string());
    p.ui.smtc.status = "Playing".to_string();
    p.frame();
    p.frame();
    let row = |p: &Page, n: usize| {
        p.hits(|a| matches!(a, UiAction::PlayShelfTrack { track_index, .. } if *track_index == n))[0]
    };
    let (one, two, five) = (row(&p, 0), row(&p, 1), row(&p, 4));
    assert!(two.x == one.x && two.y > one.y, "songs read downwards");
    assert!(five.x > one.x && (five.y - one.y).abs() < 0.5);
    let top_action = |p: &Page, r: RectF| {
        let at = (r.x + 120.0, r.center_y());
        p.ui.hit_regions.iter().rev().find(|h| h.rect.contains(at.0, at.1)).map(|h| h.action.clone())
    };
    assert!(matches!(top_action(&p, two), Some(UiAction::TogglePlayPause)));
    assert!(matches!(top_action(&p, one), Some(UiAction::PlayShelfTrack { .. })));
    // Its menu is still there.
    assert!(p.ui.on_right_click(two.x + 120.0, two.center_y()));
    p.close();
}

#[test]
fn placeholders_move_and_a_failed_page_offers_another_try() {
    let mut p = Page::new(PageRoute::Home);
    p.ui.home_in_flight.store(1, std::sync::atomic::Ordering::Release);
    p.frame();
    assert!(p.ui.needs_continuous_animation());
    let phase = p.ui.spinner_phase;
    p.frame();
    assert!(p.ui.spinner_phase > phase);
    p.ui.settings.reduce_motion = true;
    p.frame();
    p.frame();
    assert!(!p.ui.needs_continuous_animation(), "still placeholders cost nothing");
    p.ui.settings.reduce_motion = false;

    // The content fades in where they were.
    p.ui.home_in_flight.store(0, std::sync::atomic::Ordering::Release);
    p.ui.home_shelves = vec![shelf("a", EditorialShelfKind::SquareShelf, 3)];
    p.frame();
    assert!(p.ui.shelves.is_revealing());
    p.settle();
    assert!(!p.ui.shelves.is_revealing());

    p.ui.home_shelves.clear();
    p.settle();
    let retry = p.hits(|a| matches!(a, UiAction::RefreshCurrentView));
    let centred = |r: &&RectF| (r.center_x() - (264.0 + (1280.0 - 264.0) * 0.5)).abs() < 1.0;
    assert!(retry.iter().any(|r| centred(&r)), "{retry:?}");
    p.close();
}

/// Links, the song in the player and the top three keep the accent the user chose, whatever the
/// music comes from.
#[test]
fn home_highlights_in_the_accent_and_not_in_the_colour_of_the_source() {
    let mut p = Page::new(PageRoute::Home);
    let song = |i: usize| AgentTrackInput {
        id: format!("{}", 1000 + i),
        kind: Some("songs".to_string()),
        name: format!("Song {i}"),
        artist_name: "Artist".to_string(),
        duration_sec: 200.0,
        ..Default::default()
    };
    let shelf = |id: &str, layout: HomeSectionLayout| HomeSection {
        id: id.to_string(),
        title: id.to_string(),
        layout,
        tracks: (0..20).map(song).collect(),
        ..Default::default()
    };
    p.ui.settings.playback_backend = PlaybackBackend::Local;
    p.ui.settings.theme_mode = AppThemeMode::Light;
    p.ui.settings.custom_accent_rgb = Some([14, 108, 224]);
    p.ui.home_sections = vec![
        shelf("songs", HomeSectionLayout::TrackGrid),
        shelf("ranking", HomeSectionLayout::RankedTracks),
    ];
    p.ui.smtc.title = "Song 1".to_string();
    p.ui.smtc.artist = "Artist".to_string();
    p.ui.smtc.adam_id = Some("1001".to_string());
    p.ui.smtc.status = "Playing".to_string();
    // The menu button of a row shows its colour under the pointer.
    p.frame();
    p.frame();
    let row = p.hits(|a| matches!(a, UiAction::PlayShelfTrack { track_index: 0, .. }))[0];
    p.ui.on_mouse_move(row.right() - 20.0, row.center_y());
    for _ in 0..40 {
        p.frame();
    }
    let see_all = p.hits(|a| matches!(a, UiAction::ToggleHomeShelfExpand(id) if id == "songs"))[1];

    let accent = Color::rgb(14, 108, 224);
    assert!(p.count(see_all, accent) > 20, "the link has the accent");
    // The sidebar still names the source in its colour.
    let source = PlaybackBackend::Local.accent_color();
    let page = RectF::new(270.0, 0.0, 1010.0, 820.0);
    assert_eq!(p.count(page, source), 0);
    assert!(p.count(RectF::new(0.0, 700.0, 264.0, 120.0), source) > 20);

    // The same goes for the listening history, the sleep timer and its countdown.
    let deadline = Instant::now() + std::time::Duration::from_secs(900);
    p.ui.sleep_timer = SleepTimerMode::Minutes { total_minutes: 15, deadline };
    p.ui.show_more_popover = true;
    for _ in 0..60 {
        p.frame();
    }
    assert!(p.count(p.ui.more_popover_rect, accent) > 100, "the chosen time has the accent");
    assert_eq!(p.count(page, source), 0);
    p.ui.show_more_popover = false;
    for i in 0..6 {
        p.ui.play_history_store.record_play(PlaybackBackend::Local, song(i), 1_700_000_000, Some(9.0));
    }
    p.ui.route = PageRoute::LibRecent;
    for _ in 0..90 {
        p.frame();
    }
    assert!(p.count(page, accent) > 100, "the history has the accent");
    assert_eq!(p.count(page, source), 0);

    p.ui.settings.custom_accent_rgb = None;
    p.ui.settings.sync_theme_globals();
    p.close();
}
