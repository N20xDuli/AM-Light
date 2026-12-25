//! Motion that belongs to Liquid Glass stays out of the other two styles.
use super::*;

const PLAIN: [UiSurfaceStyle; 2] = [UiSurfaceStyle::FrostedGlass, UiSurfaceStyle::Solid];

#[test]
fn dialogs_only_form_like_a_drop_in_liquid_glass() {
    let _data = crate::paths::ScopedTestDataDir::temp_unique("plain-dialog");
    let mut ui = AppUi::new(0);
    let modal = RectF::new(300.0, 200.0, 400.0, 300.0);
    let button = RectF::new(900.0, 20.0, 34.0, 34.0);

    ui.settings.set_surface_style(UiSurfaceStyle::LiquidGlass);
    let drop = ui.dialog_frame(modal, button, 20.0, 0.3, false);
    assert!(drop.rect.w < modal.w * 0.9 && drop.rect.center_x() > modal.center_x() + 1.0);
    assert!(ui.dialog_frame(modal, button, 20.0, 1.04, false).rect.w > modal.w);

    for style in PLAIN {
        ui.settings.set_surface_style(style);
        let mut last = 0.0;
        for step in 0..=26 {
            let t = step as f32 * 0.04;
            let f = ui.dialog_frame(modal, button, 20.0, t, false);
            assert!((f.rect.center_x() - modal.center_x()).abs() < 0.01, "{style:?} {t}");
            assert!((f.rect.center_y() - modal.center_y()).abs() < 0.01, "{style:?} {t}");
            assert!(f.rect.w >= modal.w * 0.93 && f.rect.w <= modal.w, "{style:?} {t}: {}", f.rect.w);
            assert!(f.blur_boost == 0.0 && f.radius == 20.0 && f.glass_alpha >= last);
            last = f.glass_alpha;
        }
        assert_eq!(last, 1.0);
        let closing = ui.dialog_frame(modal, button, 20.0, 0.5, true);
        assert_eq!((closing.rect, closing.glass_alpha), (modal, 0.5));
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
