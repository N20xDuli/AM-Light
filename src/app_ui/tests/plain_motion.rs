//! Motion that belongs to Liquid Glass stays out of the other two styles.
use super::*;

const PLAIN: [UiSurfaceStyle; 2] = [UiSurfaceStyle::FrostedGlass, UiSurfaceStyle::Solid];

#[test]
fn dialogs_only_grow_out_of_their_button_in_liquid_glass() {
    let _data = crate::paths::ScopedTestDataDir::temp_unique("plain-dialog");
    let mut ui = AppUi::new(0);
    let modal = RectF::new(300.0, 200.0, 400.0, 300.0);
    let button = RectF::new(900.0, 20.0, 34.0, 34.0);

    ui.settings.set_surface_style(UiSurfaceStyle::LiquidGlass);
    assert_eq!(ui.dialog_frame(modal, button, 20.0, 0.0, false).rect, button);
    let alone = ui.dialog_frame(modal, RectF::default(), 20.0, 0.1, false);
    assert!(alone.rect.w > modal.w * 0.93, "a dialog without a button appears in its place");

    for style in PLAIN {
        ui.settings.set_surface_style(style);
        let mut last = 0.0;
        for step in 0..=26 {
            let t = step as f32 * 0.04;
            let f = ui.dialog_frame(modal, button, 20.0, t, false);
            assert!((f.rect.center_x() - modal.center_x()).abs() < 0.01, "{style:?} {t}");
            assert!((f.rect.center_y() - modal.center_y()).abs() < 0.01, "{style:?} {t}");
            assert!(f.rect.w >= modal.w * 0.93 && f.rect.w <= modal.w, "{style:?} {t}: {}", f.rect.w);
            assert!(f.blur_boost == 0.0 && f.radius <= 20.0 && f.alpha >= last);
            last = f.alpha;
        }
        assert_eq!(last, 1.0);
        let closing = ui.dialog_frame(modal, button, 20.0, 0.5, true);
        assert_eq!((closing.rect, closing.alpha), (modal, 0.5));
    }
}

#[test]
fn buttons_and_tabs_neither_swell_nor_bounce_without_glass() {
    let _data = crate::paths::ScopedTestDataDir::temp_unique("plain-tabs");
    let (hwnd, com_init, mut r) = create_offscreen_test_renderer(windows::core::w!("AMLightPlainTabs"));
    r.resize(460, 760, 1.0);
    r.set_surface_style(UiSurfaceStyle::LiquidGlass);
    assert!(r.buttons_swell());
    for style in PLAIN {
        r.set_surface_style(style);
        assert!(!r.buttons_swell(), "{style:?}");
        let mut ui = AppUi::new(0);
        ui.settings.set_surface_style(style);
        ui.route = PageRoute::Home;
        ui.step_and_render_ex(&mut r, 1.0 / 60.0, true);
        let start = ui.compact_tab_x.value;
        ui.navigate_to(PageRoute::Search);
        let mut furthest = start;
        for _ in 0..90 {
            ui.step_and_render_ex(&mut r, 1.0 / 60.0, true);
            furthest = furthest.max(ui.compact_tab_x.value);
        }
        let end = ui.compact_tab_x.target;
        assert!(end > start + 100.0, "{style:?}: {start} -> {end}");
        assert!(furthest <= end + 0.05, "{style:?} swings past the tab: {furthest} > {end}");
    }
    drop(r);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn a_page_without_a_cover_lets_the_colour_before_it_go() {
    let _data = crate::paths::ScopedTestDataDir::temp_unique("no-cover");
    let (hwnd, com_init, mut r) = create_offscreen_test_renderer(windows::core::w!("AMLightNoCover"));
    r.resize(1200, 760, 1.0);
    let red = [Color::rgb(200, 30, 40); 4];
    for (url, failed) in [(None, false), (Some("https://example.invalid/none.jpg"), true)] {
        let mut ui = AppUi::new(0);
        ui.route = PageRoute::ContainerDetail {
            kind: "albums".into(),
            id: "b".into(),
            title_hint: "B".into(),
        };
        ui.detail_data = Some(ContainerDetailData {
            id: "b".into(),
            kind: "albums".into(),
            title: "B".into(),
            subtitle: String::new(),
            description: String::new(),
            artwork_url: url.map(str::to_string),
            motion_video_url: None,
            tracks: Vec::new(),
            related_albums: Vec::new(),
            release_sections: Vec::new(),
        });
        if failed {
            let stem = am_api::artwork_canonical_stem_ref(url.unwrap());
            for size in ["true:1200", "false:480", "true:640", "true:800"] {
                ui.failed_art.insert(format!("{size}:{stem}"));
            }
        }
        let derived = d2d_renderer::DerivedAlbumBackdrop::from_palette(&red);
        ui.album_bg_expand = Some(AlbumBgExpandState {
            target_id: "b".into(),
            artwork_url: None,
            origin_rect: RectF::new(400.0, 300.0, 180.0, 180.0),
            origin_radius: 10.0,
            origin_from_card: true,
            palette: red,
            derived,
            derived_palette_tag: red,
            palette_resolved: false,
            strength: 0.0,
            underlay_palette: Some(red),
            underlay_derived: Some(derived),
            palette_transitioning: false,
            is_closing: false,
        });
        ui.frame_dt = 1.0 / 60.0;
        ui.update_album_bg_expand_palette(&mut r);
        let ab = ui.album_bg_expand.as_ref().unwrap();
        assert!(ab.underlay_derived.is_none() && ab.strength > 0.5, "it fades, it does not jump");
        for _ in 0..90 {
            ui.update_album_bg_expand_palette(&mut r);
        }
        let ab = ui.album_bg_expand.as_ref().unwrap();
        assert!(ab.strength <= 0.0 && !ab.palette_transitioning, "{url:?}: {}", ab.strength);
    }
    drop(r);
    destroy_offscreen_test_window(hwnd, com_init);
}
