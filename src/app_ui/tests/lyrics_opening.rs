//! The player bar grows into the lyrics page, its cover into the one of the page, and back.
use super::*;

const DT: f32 = 1.0 / 60.0;
const ART: &str = "https://example.invalid/opening.jpg";

fn playing(r: &mut D2DRenderer) -> AppUi {
    let mut ui = AppUi::new(0);
    ui.settings.set_surface_style(UiSurfaceStyle::LiquidGlass);
    ui.route = PageRoute::Home;
    ui.is_window_focused = true;
    ui.sidebar_open_spring.snap(1.0);
    ui.smtc.active = true;
    ui.smtc.title = "Opening".into();
    ui.smtc.artist = "Test".into();
    ui.smtc.status = "Paused".into();
    ui.smtc.artwork_url = Some(ART.into());
    for hero in [true, false] {
        let art = d2d_renderer::DecodedArtworkCpu {
            pixels: [40, 90, 200, 255].repeat(64 * 64),
            width: 64,
            height: 64,
            palette: [Color::rgb(200, 90, 40); 4],
        };
        r.upload_decoded_artwork(ART.into(), art, hero);
    }
    for _ in 0..30 {
        ui.step_and_render_ex(r, DT, true);
    }
    ui
}

/// Steps until the page rests and returns every place of the flying cover.
fn flight(ui: &mut AppUi, r: &mut D2DRenderer, frames: usize) -> Vec<RectF> {
    let mut places = Vec::new();
    for _ in 0..frames {
        ui.step_and_render_ex(r, DT, true);
        places.extend(ui.player_fx.cover_away);
    }
    places
}

fn near(a: RectF, b: RectF, by: f32) -> bool {
    (a.x - b.x).abs() < by && (a.y - b.y).abs() < by && (a.w - b.w).abs() < by
}

#[test]
fn cover_flies_from_the_bar_to_the_lyrics_page_and_back() {
    let _data = crate::paths::ScopedTestDataDir::temp_unique("lyrics-opening");
    let (hwnd, com_init, mut r) = create_offscreen_test_renderer(windows::core::w!("AMLightLyricsOpening"));
    for (w, h) in [(1280, 820), (460, 760)] {
        r.resize(w, h, 1.0);
        let mut ui = playing(&mut r);
        let bar = ui.player_fx.cover_slot.expect("the bar has a cover").0;
        let window = RectF::new(0.0, 0.0, w as f32, h as f32);
        let outline = ui.player_fx.bar_slot.expect("the bar is on screen");
        let page_at = |t: f32| player_fx::grown_bar(outline, (window, 12.0), t);
        assert_eq!((page_at(0.0), page_at(1.0)), (outline, (window, 12.0)));

        ui.execute_action(UiAction::ToggleLyricsOverlay);
        let there = flight(&mut ui, &mut r, 60);
        let page = ui.lyrics_view.last_draw_cover_rect_for_test();
        assert!(near(there[0], bar, 60.0), "{w}: starts at the bar, not at {:?}", there[0]);
        assert!(near(*there.last().unwrap(), page, 6.0), "{w}: ends at {page:?}, not at {:?}", there.last());
        assert!(there.windows(2).all(|p| p[1].w >= p[0].w - 0.01), "{w}: only grows");
        for i in 0..=20 {
            let t = i as f32 / 20.0;
            let mix = |a: f32, b: f32| a + (b - a) * t;
            let cover = RectF::new(mix(bar.x, page.x), mix(bar.y, page.y), mix(bar.w, page.w), mix(bar.h, page.h));
            let sheet = page_at(t).0;
            assert!(sheet.x <= cover.x && sheet.right() >= cover.right(), "{w}: the cover stays on the page");
            assert!(sheet.y <= cover.y && sheet.bottom() >= cover.bottom(), "{w}: the cover stays on the page");
            // What stands below the cover rises with the page and never runs into it.
            assert!(sheet.y + page.bottom() >= cover.bottom() - 0.01, "{w}: at {t}");
        }
        assert_eq!(ui.player_fx.cover_away, None, "{w}: rests on the page");

        ui.execute_action(UiAction::ToggleLyricsOverlay);
        let back = flight(&mut ui, &mut r, 60);
        assert!(near(back[0], page, 60.0) && near(*back.last().unwrap(), bar, 8.0), "{w}: {back:?}");
        assert_eq!(ui.player_fx.cover_away, None);
        assert!(ui.player_fx.cover_slot.is_some(), "{w}: the bar shows it again");

        // Closed half way, it turns round without a jump.
        ui.execute_action(UiAction::ToggleLyricsOverlay);
        let mut path = flight(&mut ui, &mut r, 8);
        ui.execute_action(UiAction::ToggleLyricsOverlay);
        path.extend(flight(&mut ui, &mut r, 60));
        let step = (page.w - bar.w) * 0.12;
        assert!(path.windows(2).all(|p| (p[1].w - p[0].w).abs() < step), "{w}: {path:?}");
        assert!(near(*path.last().unwrap(), bar, 8.0), "{w}");
    }

    r.resize(1280, 820, 1.0);
    let mut ui = playing(&mut r);
    ui.settings.reduce_motion = true;
    ui.execute_action(UiAction::ToggleLyricsOverlay);
    assert!(flight(&mut ui, &mut r, 20).is_empty(), "only fades with reduced motion");

    let mut ui = playing(&mut r);
    ui.smtc.artwork_url = None;
    ui.execute_action(UiAction::ToggleLyricsOverlay);
    assert!(flight(&mut ui, &mut r, 60).is_empty(), "nothing flies without a cover");

    drop(ui);
    drop(r);
    destroy_offscreen_test_window(hwnd, com_init);
}
