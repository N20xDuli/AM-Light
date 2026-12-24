//! The structure of the settings: nothing got lost, search tells the truth, the way back works.

use super::index::SETTINGS;
use super::*;
use crate::app_ui::tests::{
    create_offscreen_test_renderer, destroy_offscreen_test_window, test_track,
};
use crate::app_ui::{page_custom_sources, page_plugins, settings_widgets};
use crate::plugins::{bridge, PluginCapability};
use std::collections::{BTreeMap, BTreeSet};
use windows::core::w;

/// Tall enough for the longest page, so every row is on screen and has its hit region.
const TALL: u32 = 5200;

struct Bench {
    ui: AppUi,
    r: D2DRenderer,
    hwnd: windows::Win32::Foundation::HWND,
    com: bool,
    light: bool,
    language: AppLanguage,
    _sandbox: crate::paths::ScopedTestDataDir,
}

impl Bench {
    fn new(name: &str, w: u32, h: u32) -> Self {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique(name);
        let light = Theme::is_light();
        let language = i18n::active_language();
        i18n::set_active_language(AppLanguage::ZhCn);
        let (hwnd, com, mut r) = create_offscreen_test_renderer(w!("AMLightSettingsStructure"));
        r.resize(w, h, 1.0);
        let mut ui = AppUi::new(0);
        ui.settings.reduce_motion = true;
        ui.settings.playback_backend = PlaybackBackend::Local;
        ui.route = PageRoute::LibSongs;
        Self { ui, r, hwnd, com, light, language, _sandbox }
    }

    fn close(self) {
        assert_eq!(self.r.total_d2d_end_draw_errors(), 0);
        Theme::set_light_mode(self.light);
        i18n::set_active_language(self.language);
        drop(self.ui);
        drop(self.r);
        destroy_offscreen_test_window(self.hwnd, self.com);
    }

    /// Draws every page once and hands each to `see`.
    fn each_page(
        &mut self,
        s: &mut SettingsSurface,
        mut see: impl FnMut(Section, Option<Detail>, &AppUi, &SettingsSurface),
    ) {
        let first = Section::ALL.into_iter().map(|section| (section, None));
        let second = Detail::ALL.into_iter().map(|page| (page.parent(), Some(page)));
        for (section, page) in first.chain(second) {
            self.show(s, section, page);
            see(section, page, &self.ui, s);
        }
    }

    fn show(&mut self, s: &mut SettingsSurface, section: Section, page: Option<Detail>) {
        match page {
            Some(page) => s.select_detail_for_test(&mut self.ui, page),
            None => s.select_section_for_test(&mut self.ui, section),
        }
        s.draw(&mut self.ui, &mut self.r);
    }
}

fn click(s: &mut SettingsSurface, ui: &mut AppUi, rect: RectF) {
    s.motion(ui, rect.center_x(), rect.center_y());
    s.down(ui, rect.center_x(), rect.center_y());
    s.up(ui, rect.center_x(), rect.center_y());
}

fn hit(s: &SettingsSurface, want: impl Fn(&UiAction) -> bool) -> Option<RectF> {
    s.hits.iter().find(|h| want(&h.action)).map(|h| h.rect)
}

fn asks_for(action: &UiAction, want: fn(&UiAction) -> bool) -> bool {
    matches!(action, UiAction::AskBefore(inner) if want(inner))
}

fn action_name(action: &UiAction) -> String {
    let action = match action {
        UiAction::AskBefore(inner) => inner,
        other => other,
    };
    let text = format!("{action:?}");
    text.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("").to_string()
}

/// Every settings action of the base commit (3b8079e).
const BASE_ACTIONS: &str = include_str!("base_actions.txt");

/// Actions that went away on purpose, with their rows.
const REMOVED: &[&str] = &[
    // Pages behind an entry row replace the disclosures and the page for supporters.
    "OpenAboutSupportersPage", "CloseAboutSupportersPage", "ToggleSettingsDisclosure",
    "ToggleAdvancedSpatialDisclosure", "TogglePerfPolicyExpanded",
    // The parameters of 性能策略; one row sets them back while one of them differs.
    "ScrubPerfCpuAmpleCeiling", "ScrubPerfMemPressureThreshold", "SetPerfCpuAmpleCeilingPct",
    "SetPerfDropWindowSec", "SetPerfHwLoadThresholdPct", "SetPerfMemPressureThresholdPct",
    "TogglePerfDegradeDisableGlass", "TogglePerfDegradeLimitHomeMotionSlots",
    "TogglePerfDegradeLyricsBlurDownsample", "TogglePerfHighLoadGuard",
    "TogglePerfMemDisableHomeMotion", "TogglePerfMemDisableLyricsMotion",
    "TogglePerfMemEnableAggressiveTrim", "TogglePerfMemPressureGuard", "TogglePerfWatchCpu",
    "TogglePerfWatchGpu", "TogglePerfWatchRam", "TogglePerfWatchVram",
    // 清空全部 covers the page cache; 恢复默认主题 covers the custom colours.
    "ClearPageCache", "ResetCustomTheme",
];

/// Shown by the settings route only, which has a level above the pages.
const ROUTE_ONLY: &[&str] = &["SettingsNavigateRoot", "SettingsJumpSection"];

fn signed_in(ui: &mut AppUi) {
    ui.settings.netease_cookie = "MUSIC_U=demo".into();
    ui.settings.qq_cookie = "qm_keyst=demo".into();
    ui.settings.kugou_cookie = "token=demo".into();
    ui.settings.bili_cookie = "SESSDATA=demo".into();
    ui.settings.spotify_token = "demo".into();
    ui.settings.user_token = "demo-user-token-0123456789".into();
    ui.agent_status.connected = true;
    ui.audio_prefs.dolby_atmos_setting = 20;
    let qr = NetEaseQrState {
        qr_width: 2,
        qr_modules: vec![true, false, false, true],
        status_code: 801,
        ..Default::default()
    };
    ui.netease_qr = Some(qr.clone());
    ui.kugou_qr = Some(qr.clone());
    ui.bili_qr = Some(qr);
    ui.qq_qr_session = Some(Default::default());
}

fn everything_on(ui: &mut AppUi) {
    ui.cache_overview.entries = ["am", "netease", "bili"]
        .map(|id| crate::app_ui::cache_stats::PlatformCacheEntry {
            id,
            label: "封面",
            status_detail: "3 个文件".into(),
            bytes: 4096,
            clearable: true,
            ..Default::default()
        })
        .into();
    ui.cache_overview.scanned_at = Some(Instant::now());
    ui.cache_overview.scanning = false;
    ui.accent_rgb_expanded = true;
    ui.glass_tint_rgb_expanded = true;
    ui.settings.liquid_glass_tint_rgb = Some([90, 120, 200]);
    let s = &mut ui.settings;
    s.am_exclusive_enabled = true;
    s.global_hotkeys_enabled = true;
    s.auto_check_updates = true;
    s.page_cache_enabled = false;
    s.custom_bg_mode = CustomBgMode::SolidColor;
    s.custom_bg_gradient_enabled = true;
    s.lyrics_auto_emphasis = true;
    s.lyrics_audio_quality_badge.enabled = true;
    s.lyrics_audio_quality_badge.show_icon = true;
    s.desktop_lyrics_enabled = true;
    s.desktop_lyrics_glow_enabled = true;
    s.lyrics_fps_cap = FpsCap::Custom;
    s.viz_fps_cap = FpsCap::Custom;
    s.lyrics_library_dirs = vec!["D:\\Lyrics".into()];
    s.local_sources = vec![
        LocalNasSource {
            id: "disk".into(),
            name: "Music".into(),
            path_or_url: "D:\\Music".into(),
            enabled: true,
            ..Default::default()
        },
        LocalNasSource {
            id: "nas".into(),
            name: "NAS".into(),
            kind: LocalSourceKind::WebDav,
            path_or_url: "https://nas.test/dav".into(),
            enabled: true,
            ..Default::default()
        },
    ];
    s.window_corner_radius = 17.0;
    let font = |path: &str| path.to_string();
    s.lyrics_font_style.lyrics_custom_font_path = font("C:\\Fonts\\demo.ttf");
    s.lyrics_font_style.lyrics_custom_font_family = font("Demo");
    s.lyrics_font_style.lyrics_latin_custom_font_path = font("C:\\Fonts\\demo.ttf");
    s.lyrics_font_style.lyrics_latin_custom_font_family = font("Demo");
    s.lyrics_font_style.language_fonts = vec![crate::d2d_renderer::LanguageLyricsFont {
        language_tag: "ja".into(),
        font_path: font("C:\\Fonts\\demo.ttf"),
        font_family: font("Demo"),
    }];
    ui.execute_action(UiAction::ApplyThemePreset(1));
    ui.binaural.active = true;
    ui.nas_editor.open = true;
    ui.custom_source_ui.registry = page_custom_sources::tests::demo_registry();
    let mut tasks = page_custom_sources::tests::demo_tasks();
    let mut failed = tasks[0].clone();
    failed.task_id = 103;
    failed.status = crate::custom_sources::downloader::DownloadTaskStatus::Failed {
        error: "offline".into(),
    };
    tasks.push(failed);
    crate::custom_sources::downloader::set_tasks_for_preview(tasks);
    ui.sync_custom_download_tasks();
    let mut plugins = page_plugins::tests::demo_plugins_fixture();
    for (id, name, capability) in [
        ("demo.theme", "Nord", PluginCapability::Theme),
        ("demo.preset", "Karaoke", PluginCapability::LyricsPreset),
    ] {
        let mut plugin = plugins[0].clone();
        plugin.id = id.into();
        plugin.name = name.into();
        plugin.capabilities = vec![capability];
        plugins.push(plugin);
    }
    let secret = ("com.example.demo".to_string(), "api_token".to_string());
    ui.plugins_ui.apply_snapshot(plugins, Default::default(), [(secret, true)].into());
    for id in ["com.example.demo", "com.example.native-rpc", "com.example.broken"] {
        ui.plugins_ui.expanded_ids.insert(id.into());
    }
    ui.recent_playback_mismatches = vec![crate::am_agent::PlaybackMismatchEvent {
        id: 1,
        kind: "command_error".into(),
        timestamp_display: "14:32:08".into(),
        command_name: "SkipToNextItem".into(),
        command_id: 5007,
        err_code: -50,
        expected_title: "Song A".into(),
        expected_adam_id: "12345".into(),
        actual_title: "Song B".into(),
        actual_adam_id: "67890".into(),
        ..Default::default()
    }];
    ui.latest_release_info = Some(crate::updater::ReleaseUpdateInfo {
        version: "99.0.0".into(),
        tag: "v99.0.0".into(),
        installer_url: "https://example.test/setup.exe".into(),
        ..Default::default()
    });
}

#[test]
fn every_settings_action_of_the_base_is_still_reachable() {
    let mut b = Bench::new("settings_reach", 980, TALL);
    let mut s = SettingsSurface::detached();
    s.open(&mut b.ui);
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let mut collect = |b: &mut Bench, s: &mut SettingsSurface| {
        b.each_page(s, |section, page, ui, s| {
            let at = format!("{section:?}/{page:?} with {:?}", ui.settings.playback_backend);
            for h in &s.hits {
                seen.entry(action_name(&h.action)).or_insert_with(|| at.clone());
            }
        });
    };
    collect(&mut b, &mut s);
    for backend in PlaybackBackend::ALL {
        b.ui.settings.playback_backend = backend;
        collect(&mut b, &mut s);
    }
    signed_in(&mut b.ui);
    everything_on(&mut b.ui);
    bridge::set_active_backends_for_test(true);
    for backend in PlaybackBackend::ALL {
        b.ui.settings.playback_backend = backend;
        collect(&mut b, &mut s);
    }
    b.ui.settings.custom_bg_mode = CustomBgMode::CustomMedia;
    b.ui.settings.custom_bg_path = "C:\\Pictures\\paper.png".into();
    b.ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
    b.ui.settings_nav.lyrics_font_language_picker_open = true;
    for style in [UiSurfaceStyle::LiquidGlass, UiSurfaceStyle::FrostedGlass, UiSurfaceStyle::Solid] {
        b.ui.settings.set_surface_style(style);
        collect(&mut b, &mut s);
    }
    // Opening a page closes the language list, so it is opened on the page itself.
    b.show(&mut s, Section::Lyrics, Some(Detail::Typography));
    b.ui.settings_nav.lyrics_font_language_picker_open = true;
    b.ui.settings_nav.lyrics_font_show_all = true;
    s.draw(&mut b.ui, &mut b.r);
    for h in &s.hits {
        seen.entry(action_name(&h.action)).or_default();
    }
    bridge::set_active_backends_for_test(false);
    let missing: Vec<&str> = BASE_ACTIONS
        .split_whitespace()
        .filter(|name| !REMOVED.contains(name) && !ROUTE_ONLY.contains(name))
        .filter(|name| !seen.contains_key(*name))
        .collect();
    assert!(missing.is_empty(), "no row leads to {missing:?}");
    let revived: Vec<&&str> = REMOVED.iter().filter(|name| seen.contains_key(**name)).collect();
    assert!(revived.is_empty(), "listed as removed but drawn: {revived:?}");
    crate::custom_sources::downloader::set_tasks_for_preview(Vec::new());
    b.close();
}

#[test]
fn search_leads_to_a_row_that_is_drawn_or_says_why_not() {
    let mut b = Bench::new("settings_index", 980, TALL);
    let mut s = SettingsSurface::detached();
    s.open(&mut b.ui);
    let mut found: BTreeSet<(&str, &str)> = BTreeSet::new();
    let mut check = |b: &mut Bench, s: &mut SettingsSurface, state: &str| {
        b.each_page(s, |section, page, ui, s| {
            for item in SETTINGS.iter().filter(|i| i.section == section && i.page == page) {
                let drawn = item.anchor(&s.hits).is_some();
                let why = item.unavailable(ui);
                let at = format!("{} on {section:?}/{page:?}, {state}", item.label);
                match why {
                    // The page of a source can be opened while another one is in use.
                    Some(_) if page.is_some() => {}
                    Some(why) => assert!(!drawn, "{at}: drawn although \"{why}\""),
                    None if item.is_page() && !drawn => {}
                    None => assert!(drawn, "{at}: offered but not drawn"),
                }
                if drawn {
                    found.insert((item.label, page.map_or("", Detail::title)));
                }
            }
        });
    };
    for backend in PlaybackBackend::ALL {
        b.ui.settings.playback_backend = backend;
        check(&mut b, &mut s, &format!("{backend:?}"));
    }
    everything_on(&mut b.ui);
    b.ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
    for style in [UiSurfaceStyle::LiquidGlass, UiSurfaceStyle::FrostedGlass, UiSurfaceStyle::Solid] {
        b.ui.settings.set_surface_style(style);
        for mode in [CustomBgMode::Default, CustomBgMode::SolidColor, CustomBgMode::CustomMedia] {
            b.ui.settings.custom_bg_mode = mode;
            check(&mut b, &mut s, &format!("{style:?} {mode:?}"));
        }
    }
    let never: Vec<_> = SETTINGS
        .iter()
        .filter(|i| !i.is_page() && !found.contains(&(i.label, i.page.map_or("", Detail::title))))
        .map(|i| i.label)
        .collect();
    assert!(never.is_empty(), "never drawn: {never:?}");
    crate::custom_sources::downloader::set_tasks_for_preview(Vec::new());
    b.close();
}

#[test]
fn search_results_are_ranked_and_name_their_place() {
    let mut b = Bench::new("settings_search", 980, 720);
    let labels = |query: &str| -> Vec<&'static str> {
        index::results(query).iter().map(|i| i.label).collect()
    };
    let places = |query: &str| -> Vec<String> {
        index::results(query).iter().map(|i| i.place()).collect()
    };
    assert_eq!(labels("性能策略")[0], "性能策略");
    assert_eq!(labels("空间音频")[0], "空间音频");
    // Both 字号 rows come up, and the line below tells them apart.
    assert_eq!(&labels("字号")[..2], ["字号", "字号"]);
    assert_eq!(&places("字号")[..2], ["歌词", "歌词 › 桌面歌词"]);
    // A switch comes before the rows that depend on it.
    let glow = labels("逐字发光");
    assert!(glow.iter().position(|l| *l == "逐字发光") < glow.iter().position(|l| *l == "发光强度"));
    for (query, want) in [
        ("没声音", "音频输出设备"),
        ("NAS", "网络位置"),
        ("dark", "外观模式"),
        ("热键", "全局媒体快捷键"),
        ("清空缓存", "缓存"),
        ("退出登录", "账号"),
    ] {
        assert!(labels(query).contains(&want), "{query}: {:?}", labels(query));
    }
    assert!(index::results("不存在的设置").is_empty());
    // A row that needs something first says so and cannot be clicked.
    let mut s = SettingsSurface::detached();
    s.open(&mut b.ui);
    s.query = "独占硬件缓冲区".into();
    s.draw(&mut b.ui, &mut b.r);
    let targets = |s: &SettingsSurface| {
        s.links.iter().filter(|(_, l)| matches!(l, Link::Target(_))).count()
    };
    assert_eq!(targets(&s), 0);
    b.ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
    let item = index::results("独占硬件缓冲区")[0];
    assert_eq!(item.unavailable(&b.ui).unwrap(), "需开启“WASAPI 独占输出 (绕过 SRC)”");
    b.ui.settings.am_exclusive_enabled = true;
    assert!(item.unavailable(&b.ui).is_none());
    s.draw(&mut b.ui, &mut b.r);
    assert_eq!(targets(&s), 1);
    b.close();
}

#[test]
fn local_with_defaults_has_at_most_forty_first_level_rows() {
    let mut b = Bench::new("settings_rows", 980, TALL);
    b.ui.settings = AppSettings {
        playback_backend: PlaybackBackend::Local,
        reduce_motion: true,
        ..Default::default()
    };
    let mut s = SettingsSurface::detached();
    s.open(&mut b.ui);
    let mut total = 0;
    for section in Section::ALL {
        settings_widgets::DRAWN_ROWS.with(|n| n.set(0));
        b.show(&mut s, section, None);
        let rows = settings_widgets::DRAWN_ROWS.with(|n| n.get());
        println!("{section:?}: {rows}");
        total += rows;
    }
    println!("total: {total}");
    assert!((24..=40).contains(&total), "{total} rows");
    b.close();
}

#[test]
fn back_and_escape_go_one_level_up_and_restore_the_scroll_position() {
    for detached in [true, false] {
        let mut b = Bench::new("settings_back", 760, 420);
        let mut s = if detached { SettingsSurface::detached() } else { SettingsSurface::default() };
        s.open(&mut b.ui);
        b.show(&mut s, Section::Lyrics, None);
        s.wheel(&mut b.ui, -1.0);
        s.draw(&mut b.ui, &mut b.r);
        let scroll = s.scroll;
        assert!(scroll > 20.0, "the page must be scrolled for this test, is {scroll}");
        let entry = |a: &UiAction| matches!(a, UiAction::OpenSettingsDetail(Detail::Typography));
        for by_escape in [true, false] {
            let row = hit(&s, entry).expect("entry row");
            click(&mut s, &mut b.ui, row);
            s.draw(&mut b.ui, &mut b.r);
            assert_eq!(b.ui.settings_nav.active_detail, Some(Detail::Typography));
            assert_eq!(s.scroll, 0.0, "a second-level page starts at its top");
            s.wheel(&mut b.ui, -1.0);
            s.draw(&mut b.ui, &mut b.r);
            if by_escape {
                assert!(s.escape(&mut b.ui));
            } else {
                let back = hit(&s, |a| matches!(a, UiAction::CloseSettingsDetail)).expect("back");
                click(&mut s, &mut b.ui, back);
            }
            s.draw(&mut b.ui, &mut b.r);
            assert_eq!(b.ui.settings_nav.active_detail, None);
            assert_eq!(b.ui.settings_nav.active_subpage, Some(Section::Lyrics));
            assert!((s.scroll - scroll).abs() < 0.5, "{} instead of {scroll}", s.scroll);
        }
        // Nothing left to go back to: the caller closes the window or the overlay.
        assert!(!s.escape(&mut b.ui));
        b.close();
    }
}

#[test]
fn deleting_actions_ask_first_and_cancel_is_the_default() {
    type Case = (Section, Option<Detail>, fn(&UiAction) -> bool);
    let cases: [Case; 6] = [
        (Section::Library, None, |a| matches!(a, UiAction::RemoveLocalSource(_))),
        (Section::Library, None, |a| matches!(a, UiAction::RemoveLyricsLibraryDir(_))),
        (Section::Sources, Some(Detail::CustomSources), |a| {
            matches!(a, UiAction::CustomSourceDelete(_))
        }),
        (Section::Advanced, Some(Detail::Cache), |a| {
            matches!(a, UiAction::ClearPlatformCache("all"))
        }),
        (Section::Advanced, Some(Detail::Plugins), |a| matches!(a, UiAction::PluginRemove(_))),
        (Section::Sources, None, |a| matches!(a, UiAction::ClearNetEaseAuth)),
    ];
    let mut b = Bench::new("settings_ask", 980, TALL);
    signed_in(&mut b.ui);
    everything_on(&mut b.ui);
    b.ui.settings.playback_backend = PlaybackBackend::NetEase;
    let mut s = SettingsSurface::detached();
    s.open(&mut b.ui);
    for (i, (section, page, want)) in cases.into_iter().enumerate() {
        b.show(&mut s, section, page);
        let before = format!("{:?}", b.ui.settings.local_sources);
        let button = hit(&s, |a| asks_for(a, want)).unwrap_or_else(|| panic!("case {i}: no button"));
        assert!(hit(&s, want).is_none(), "case {i}: also reachable without a question");
        click(&mut s, &mut b.ui, button);
        assert!(s.prompt_open, "case {i}");
        assert!(!b.ui.close_prompt_open, "the question belongs to the settings window");
        let prompt = s.prompt.as_ref().unwrap();
        assert!(prompt.destructive && !prompt.note.is_empty(), "case {i}");
        s.draw(&mut b.ui, &mut b.r);
        // The page behind the question does not react.
        let (x, y) = (60.0, 200.0);
        s.down(&mut b.ui, x, y);
        assert_eq!(b.ui.settings_nav.active_subpage, Some(section));
        s.up(&mut b.ui, x, y);
        assert!(!s.prompt_open, "case {i}: a click beside the question cancels it");
        // Enter does what the highlighted button says, which is to cancel.
        click(&mut s, &mut b.ui, button);
        s.draw(&mut b.ui, &mut b.r);
        s.text(&mut b.ui, '\r');
        assert!(!s.prompt_open, "case {i}: Enter");
        s.draw(&mut b.ui, &mut b.r);
        click(&mut s, &mut b.ui, button);
        assert!(s.prompt_open);
        assert!(s.escape(&mut b.ui) && !s.prompt_open, "case {i}: Esc");
        assert_eq!(b.ui.settings_nav.active_detail, page, "Esc closes the question only");
        s.draw(&mut b.ui, &mut b.r);
        assert_eq!(format!("{:?}", b.ui.settings.local_sources), before);
        assert_eq!(b.ui.settings.lyrics_library_dirs.len(), 1);
        assert_eq!(b.ui.custom_source_ui.registry.sources.len(), 2);
        assert!(!b.ui.settings.netease_cookie.is_empty());
    }
    // Accepting does it.
    b.show(&mut s, Section::Library, None);
    let button = hit(&s, |a| asks_for(a, |a| matches!(a, UiAction::RemoveLyricsLibraryDir(_)))).unwrap();
    click(&mut s, &mut b.ui, button);
    s.draw(&mut b.ui, &mut b.r);
    let accept = hit(&s, |a| matches!(a, UiAction::ConfirmPromptAccept)).expect("confirm button");
    click(&mut s, &mut b.ui, accept);
    assert!(!s.prompt_open);
    assert!(b.ui.settings.lyrics_library_dirs.is_empty());
    crate::custom_sources::downloader::set_tasks_for_preview(Vec::new());
    b.close();
}

#[test]
fn confirmations_in_the_overlay_use_the_prompt_of_the_main_window() {
    let mut b = Bench::new("settings_ask_overlay", 1280, 900);
    b.ui.settings.lyrics_library_dirs = vec!["D:\\Lyrics".into()];
    b.ui.open_settings_overlay(Some(Section::Library));
    b.ui.settings_overlay_open_t = 1.0;
    let find = |ui: &AppUi, want: fn(&UiAction) -> bool| {
        let panel = ui.settings_overlay_rect;
        let s = ui.settings_overlay_surface.as_ref().unwrap();
        hit(s, |a| asks_for(a, want)).map(|r| RectF::new(r.x + panel.x, r.y + panel.y, r.w, r.h))
    };
    let press = |ui: &mut AppUi, rect: RectF| {
        ui.on_mouse_move(rect.center_x(), rect.center_y());
        ui.on_mouse_down(rect.center_x(), rect.center_y());
        ui.on_mouse_up(rect.center_x(), rect.center_y());
    };
    b.ui.step_and_render_ex(&mut b.r, 0.016, true);
    let button = find(&b.ui, |a| matches!(a, UiAction::RemoveLyricsLibraryDir(_))).expect("button");
    press(&mut b.ui, button);
    assert!(b.ui.close_prompt_open && b.ui.confirm_prompt.is_some());
    b.ui.step_and_render_ex(&mut b.r, 0.016, true);
    assert!(b.ui.handle_escape_key());
    assert!(!b.ui.close_prompt_open && b.ui.show_settings_overlay, "Esc closes the question only");
    assert_eq!(b.ui.settings.lyrics_library_dirs.len(), 1);
    b.ui.step_and_render_ex(&mut b.r, 0.016, true);
    press(&mut b.ui, button);
    b.ui.step_and_render_ex(&mut b.r, 0.016, true);
    let accept = b
        .ui
        .hit_regions
        .iter()
        .find(|h| matches!(h.action, UiAction::ConfirmPromptAccept))
        .expect("confirm button")
        .rect;
    press(&mut b.ui, accept);
    assert!(b.ui.settings.lyrics_library_dirs.is_empty());
    assert!(b.ui.show_settings_overlay);
    b.close();
}

#[test]
fn page_behind_the_overlay_stays_still() {
    let mut b = Bench::new("settings_behind", 1280, 560);
    b.ui.settings.reduce_motion = false;
    b.ui.settings.playback_backend = PlaybackBackend::Local;
    b.ui.local_songs = (0..120)
        .map(|i| test_track(&format!("local:{i}"), &format!("Song {i:03}"), "Artist"))
        .collect();
    b.ui.local_lib_rev = b.ui.local_lib_rev.wrapping_add(1);
    b.ui.route = PageRoute::LocalMusic;
    for _ in 0..40 {
        b.ui.step_and_render_ex(&mut b.r, 0.016, true);
    }
    assert!(b.ui.max_scroll_y > 100.0, "the page behind must scroll: {}", b.ui.max_scroll_y);
    b.ui.scroll_y = 60.0;
    b.ui.scroll_target_y = 60.0;
    b.ui.open_settings_overlay(Some(Section::Lyrics));
    for _ in 0..150 {
        b.ui.step_and_render_ex(&mut b.r, 0.016, true);
    }
    let dir = b._sandbox.root().to_path_buf();
    let state = |ui: &AppUi| {
        (
            (ui.scroll_y, ui.scroll_target_y, ui.scroll_vel_y),
            (ui.page_scrollbar.hover_t, ui.page_scrollbar.activity_t),
            ui.hit_regions.iter().map(|h| format!("{:?}", h.rect)).collect::<Vec<_>>(),
            ui.hover_alphas.iter().map(|(k, v)| (*k, *v)).collect::<BTreeMap<u64, f32>>(),
        )
    };
    let shot = |b: &Bench, name: &str| {
        let path = dir.join(name);
        b.r.save_backbuffer_to_png(&path).unwrap();
        let bytes = std::fs::read(path).unwrap();
        // The decoder keeps its COM objects for the life of the thread that called it.
        std::thread::spawn(move || D2DRenderer::decode_artwork_pixels_cpu(&bytes, 4096).unwrap())
            .join()
            .unwrap()
    };
    let before = state(&b.ui);
    let first = shot(&b, "a.png");
    let panel = b.ui.settings_overlay_rect;
    let inner = b.ui.settings_overlay_surface.as_ref().unwrap().scroll_target;
    // Over the panel, down its right edge where the page scrollbar lies behind it, then the wheel.
    for i in 0..60 {
        let t = i as f32 / 59.0;
        let x = if i % 2 == 0 { panel.x + panel.w * t } else { panel.right() - 6.0 };
        b.ui.on_mouse_move(x.min(panel.right() - 2.0), panel.y + 20.0 + (panel.h - 40.0) * t);
        b.ui.step_and_render_ex(&mut b.r, 0.016, true);
        if i % 10 == 0 {
            b.ui.on_wheel(-1.0);
        }
    }
    for _ in 0..150 {
        b.ui.step_and_render_ex(&mut b.r, 0.016, true);
    }
    let s = b.ui.settings_overlay_surface.as_ref().unwrap();
    assert!(s.scroll_target > inner, "the wheel must scroll the settings");
    assert_eq!(state(&b.ui), before);
    let second = shot(&b, "b.png");
    if let Some(out) = std::env::var_os("AM_SETTINGS_SHOTS").map(PathBuf::from) {
        std::fs::create_dir_all(&out).unwrap();
        std::fs::copy(dir.join("a.png"), out.join("4-overlay-Lyrics.png")).unwrap();
    }
    assert_eq!((first.width, first.height), (1280, 560));
    let outside = panel.inset(-3.0, -3.0);
    let mut changed = 0;
    for (i, (a, c)) in first.pixels.chunks_exact(4).zip(second.pixels.chunks_exact(4)).enumerate() {
        let (x, y) = ((i % 1280) as f32, (i / 1280) as f32);
        if !outside.contains(x, y) && a != c {
            changed += 1;
        }
    }
    assert_eq!(changed, 0, "pixels outside the panel changed");
    b.close();
}

#[test]
fn moving_a_setting_never_writes_it() {
    let mut b = Bench::new("settings_unchanged", 980, TALL);
    b.ui.settings.page_cache_enabled = false;
    b.ui.settings.perf_policy.hw_load_threshold_pct = 71;
    b.ui.settings.perf_policy.mode = PerfPolicyMode::MaxVisuals;
    let mut s = SettingsSurface::detached();
    s.open(&mut b.ui);
    let before = serde_json::to_value(&b.ui.settings).unwrap();
    b.each_page(&mut s, |_, _, _, _| {});
    assert_eq!(serde_json::to_value(&b.ui.settings).unwrap(), before);
    // The row for the custom parameters belongs to 自动均衡, the only mode that uses them.
    let reset = |a: &UiAction| matches!(a, UiAction::ResetPerfPolicyParams);
    b.show(&mut s, Section::Advanced, None);
    assert!(hit(&s, reset).is_none());
    assert!(hit(&s, |a| matches!(a, UiAction::TogglePageCache)).is_some());
    b.ui.settings.perf_policy.mode = PerfPolicyMode::AutoBalanced;
    s.draw(&mut b.ui, &mut b.r);
    let row = hit(&s, reset).expect("row for custom parameters");
    click(&mut s, &mut b.ui, row);
    assert_eq!(b.ui.settings.perf_policy, Default::default());
    s.draw(&mut b.ui, &mut b.r);
    assert!(hit(&s, reset).is_none());
    b.close();
}

/// Pictures of every page for a look by eye: set `AM_SETTINGS_SHOTS` to a folder.
#[test]
fn settings_pages_draw_in_both_themes_and_sizes() {
    let dir = std::env::var_os("AM_SETTINGS_SHOTS").map(PathBuf::from);
    if let Some(dir) = &dir {
        std::fs::create_dir_all(dir).unwrap();
    }
    let mut b = Bench::new("settings_shots", 980, 720);
    let mut s = SettingsSurface::detached();
    s.open(&mut b.ui);
    let save = |b: &mut Bench, s: &mut SettingsSurface, name: String| {
        for (w, h) in [(980, 720), (760, 560)] {
            b.r.resize(w, h, 1.0);
            for light in [true, false] {
                b.ui.settings.theme_mode = if light { AppThemeMode::Light } else { AppThemeMode::Dark };
                Theme::set_light_mode(light);
                for _ in 0..3 {
                    s.draw(&mut b.ui, &mut b.r);
                }
                let mut part = 0;
                while let Some(dir) = &dir {
                    let theme = if light { "light" } else { "dark" };
                    let file = format!("{name}-{w}x{h}-{theme}-{part}.png");
                    b.r.save_backbuffer_to_png(&dir.join(file)).unwrap();
                    if s.scroll >= s.max_scroll - 1.0 {
                        break;
                    }
                    part += 1;
                    s.scroll_target = (s.scroll + h as f32 - 100.0).min(s.max_scroll);
                    s.draw(&mut b.ui, &mut b.r);
                }
                s.reset_scroll();
            }
        }
    };
    for language in [AppLanguage::ZhCn, AppLanguage::En, AppLanguage::Ja] {
        i18n::set_active_language(language);
        for section in Section::ALL {
            b.show(&mut s, section, None);
            save(&mut b, &mut s, format!("1-{language:?}-{section:?}"));
        }
    }
    for language in [AppLanguage::ZhCn, AppLanguage::En] {
        i18n::set_active_language(language);
        everything_on(&mut b.ui);
        b.ui.settings.set_surface_style(UiSurfaceStyle::LiquidGlass);
        for page in Detail::ALL {
            b.ui.settings.playback_backend = match page {
                Detail::BiliPlayback => PlaybackBackend::Bilibili,
                Detail::Diagnostics | Detail::RefreshRates => PlaybackBackend::AppleMusicNative,
                _ => PlaybackBackend::Local,
            };
            b.show(&mut s, page.parent(), Some(page));
            save(&mut b, &mut s, format!("2-{language:?}-{page:?}"));
        }
        for backend in PlaybackBackend::ALL {
            b.ui.settings.playback_backend = backend;
            b.show(&mut s, Section::Sources, None);
            save(&mut b, &mut s, format!("3-{language:?}-Sources-{backend:?}"));
        }
        b.ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
        for section in [Section::Audio, Section::Library, Section::Advanced] {
            b.show(&mut s, section, None);
            save(&mut b, &mut s, format!("3-{language:?}-{section:?}-full"));
        }
        b.ui.settings.custom_bg_mode = CustomBgMode::CustomMedia;
        b.ui.settings.custom_bg_path = "C:\\Pictures\\paper.png".into();
        b.show(&mut s, Section::Appearance, Some(Detail::AppBackground));
        save(&mut b, &mut s, format!("3-{language:?}-AppBackground-file"));
        b.ui.settings.custom_bg_mode = CustomBgMode::Default;
        b.ui.settings.set_surface_style(UiSurfaceStyle::FrostedGlass);
        b.show(&mut s, Section::Appearance, Some(Detail::Material));
        save(&mut b, &mut s, format!("3-{language:?}-Material-frosted"));
    }
    crate::custom_sources::downloader::set_tasks_for_preview(Vec::new());
    b.close();
}

#[test]
fn a_plugin_text_field_keeps_its_text_unless_esc_drops_it() {
    let mut ui = AppUi::new(0);
    let mut s = SettingsSurface::detached();
    s.open(&mut ui);
    let id = ("plugin".to_string(), "name".to_string());
    let field = || PluginFocusedInput::TextField { plugin_id: id.0.clone(), key: id.1.clone() };
    let saved = |ui: &AppUi| ui.plugins_ui.configs.get("plugin").and_then(|m| m.get("name")).cloned();

    s.plugin_focus = Some(field());
    ui.plugins_ui.text_drafts.insert(id.clone(), "dropped".to_string());
    let page = ui.settings_nav.active_subpage;
    assert!(s.escape(&mut ui));
    assert!(s.plugin_focus.is_none() && ui.plugins_ui.text_drafts.is_empty());
    assert_eq!(saved(&ui), None);
    assert_eq!(ui.settings_nav.active_subpage, page, "Esc leaves the field only");

    s.plugin_focus = Some(field());
    ui.plugins_ui.text_drafts.insert(id.clone(), "kept".to_string());
    s.select_section_for_test(&mut ui, Section::Advanced);
    assert!(s.plugin_focus.is_none() && ui.plugins_ui.text_drafts.is_empty());
    assert_eq!(saved(&ui).and_then(|v| v.as_str().map(str::to_string)), Some("kept".to_string()));
}

#[test]
fn a_page_opened_from_the_settings_shows_in_the_main_window() {
    let mut ui = AppUi::new(0);
    ui.route = PageRoute::Home;
    ui.show_settings_overlay = true;
    let mut s = SettingsSurface::default();
    s.open(&mut ui);
    let rect = RectF::new(10.0, 10.0, 80.0, 30.0);
    s.links.clear();
    s.hits = vec![HitRegion { rect, action: UiAction::Navigate(PageRoute::Visualizer) }];
    s.pressed = true;
    s.up(&mut ui, 20.0, 20.0);
    assert_eq!(ui.route, PageRoute::Visualizer);
    assert!(!ui.show_settings_overlay);
}
