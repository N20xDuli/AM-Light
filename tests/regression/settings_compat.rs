//! Golden Serde backward-compatibility fixtures for `settings_v2.json` and
//! compile-time public API re-export contract checks for `am_light_lib::*`.

#[cfg(target_os = "windows")]
#[test]
fn settings_v2_legacy_minimal_json_deserializes_with_safe_defaults() {
    use am_light_lib::app_ui::{AppSettings, CloseWindowAction, FpsCap, LyricsCoverClarityMode};
    use am_light_lib::backends::PlaybackBackend;
    use am_light_lib::custom_bg::CustomBgMode;
    use am_light_lib::i18n::AppLanguage;
    use am_light_lib::lyrics::LyricsLiftDistance;

    // 1. Bare empty JSON object (earliest possible v0.2.x settings_v2.json)
    let from_empty: AppSettings = serde_json::from_str("{}").expect("empty JSON must deserialize");
    assert_eq!(from_empty.viz_fps_cap, FpsCap::VSync);
    assert_eq!(from_empty.lyrics_fps_cap, FpsCap::VSync);
    assert_eq!(from_empty.playback_backend, PlaybackBackend::AppleMusicNative);
    assert_eq!(from_empty.language, AppLanguage::Auto);
    assert_eq!(from_empty.close_window_action, CloseWindowAction::Ask);
    assert_eq!(from_empty.lyrics_lift_distance, LyricsLiftDistance::Large);
    assert_eq!(from_empty.lyrics_cover_clarity, LyricsCoverClarityMode::Auto);
    assert_eq!(from_empty.custom_bg_mode, CustomBgMode::Default);
    assert!(from_empty.liquid_glass_enabled);
    assert!(from_empty.lyrics_latin_by_word);
    assert!(!from_empty.lyrics_auto_emphasis);

    // 2. Representative legacy v0.2.10 JSON with custom fields and legacy fps cap migration (`Hz120` -> `Custom`)
    let legacy_json = r#"{
        "storefront": "cn",
        "storefront_customized": true,
        "user_token": "legacy_tok_123",
        "viz_fps_cap": "Hz60",
        "lyrics_fps_cap": "Hz120",
        "playback_volume": 0.42,
        "window_corner_radius": 12.0,
        "unknown_future_or_removed_field": "must_be_ignored"
    }"#;
    let legacy: AppSettings =
        serde_json::from_str(legacy_json).expect("legacy v0.2.x JSON must deserialize");
    assert_eq!(legacy.storefront, "cn");
    assert!(legacy.storefront_customized);
    assert_eq!(legacy.user_token, "legacy_tok_123");
    assert_eq!(legacy.viz_fps_cap, FpsCap::Hz60);
    assert_eq!(legacy.lyrics_fps_cap, FpsCap::Custom);
    assert!((legacy.playback_volume - 0.42).abs() < 1e-6);
    assert!((legacy.window_corner_radius - 12.0).abs() < 1e-6);
    assert!(!legacy.liquid_glass_v2_migrated);

    // 3. Sandboxed save_to_paths -> load_from_paths round-trip (zero %APPDATA% writes)
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_settings_compat_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&tmp_dir).expect("create sandbox dir");
    let paths = vec![
        tmp_dir.join("roaming_settings_v2.json"),
        tmp_dir.join("local_settings_v2.json"),
    ];
    legacy.save_to_paths(&paths);
    let reloaded = AppSettings::load_from_paths(&paths).expect("reload sandbox settings");
    assert_eq!(reloaded.storefront, "cn");
    assert!(
        reloaded.user_token.is_empty(),
        "Media-User-Token must stay memory-only and never be serialized to settings"
    );
    let saved_text = std::fs::read_to_string(&paths[0]).expect("read saved settings");
    assert!(!saved_text.contains("user_token"));
    assert!(!saved_text.contains("TopSecretLegacyToken"));
    assert!(
        reloaded.liquid_glass_v2_migrated && reloaded.liquid_glass_enabled,
        "load_from_paths must apply one-time liquid glass v2 migration"
    );
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[cfg(target_os = "windows")]
#[test]
fn public_reexport_surface_contract_compiles() {
    // Compile-time contract ensuring modular refactors preserve all `am_light_lib::*` public paths.
    use am_light_lib::am_agent::{
        AgentStatus, AgentTrackInput, AudioPrefs, CachedTrackMeta, PlaybackMismatchEvent,
    };
    use am_light_lib::app_ui::{
        AppSettings, AppUi, AsyncMsg, CloseWindowAction, ContainerDetailData, ContextMenuState,
        ContextMenuTarget, FpsCap, HitRegion, LyricsCoverClarityMode, MediaCardItem,
        MinimalNavPage, PageRoute, PlayHistoryDiskStore, PlaylistDiskCache, UiAction,
        AM_LIBRARY_ARTISTS_PATH, APP_VERSION, TOP_BAR_GUARD_H, WM_APP_SYNC_MINIMAL_WINDOW,
        WM_APP_TRAY_FORCE_EXIT, WM_APP_TRAY_HIDE_WINDOW, WM_APP_TRAY_RESTORE_WINDOW,
        WM_APP_TRAY_UPDATE_TOOLTIP,
    };
    use am_light_lib::backends::{PlaybackBackend, RepeatMode};
    use am_light_lib::d2d_renderer::{
        ArtworkSizeTier, D2DRenderer, DirtyFramePlan, DirtyRectPx, GlassBtnVariant,
        LyricsBackdropConfig, LyricsFontStyle, LyricsFontWeightPreset, LyricsLatinLetterSpacing,
        RenderFrameStats, SfIcon, TextAlign,
    };

    // Touch sizes / constants to avoid unused-import warnings while proving symbols remain public
    let _ = (
        APP_VERSION,
        TOP_BAR_GUARD_H,
        AM_LIBRARY_ARTISTS_PATH,
        WM_APP_SYNC_MINIMAL_WINDOW,
        WM_APP_TRAY_HIDE_WINDOW,
        WM_APP_TRAY_FORCE_EXIT,
        WM_APP_TRAY_UPDATE_TOOLTIP,
        WM_APP_TRAY_RESTORE_WINDOW,
        std::mem::size_of::<AppSettings>(),
        std::mem::size_of::<AppUi>(),
        std::mem::size_of::<AsyncMsg>(),
        std::mem::size_of::<CloseWindowAction>(),
        std::mem::size_of::<ContainerDetailData>(),
        std::mem::size_of::<ContextMenuState>(),
        std::mem::size_of::<ContextMenuTarget>(),
        std::mem::size_of::<FpsCap>(),
        std::mem::size_of::<HitRegion>(),
        std::mem::size_of::<LyricsCoverClarityMode>(),
        std::mem::size_of::<MediaCardItem>(),
        std::mem::size_of::<MinimalNavPage>(),
        std::mem::size_of::<PageRoute>(),
        std::mem::size_of::<PlayHistoryDiskStore>(),
        std::mem::size_of::<PlaylistDiskCache>(),
        std::mem::size_of::<UiAction>(),
        std::mem::size_of::<PlaybackBackend>(),
        std::mem::size_of::<RepeatMode>(),
        std::mem::size_of::<AgentStatus>(),
        std::mem::size_of::<AgentTrackInput>(),
        std::mem::size_of::<AudioPrefs>(),
        std::mem::size_of::<CachedTrackMeta>(),
        std::mem::size_of::<PlaybackMismatchEvent>(),
        std::mem::size_of::<ArtworkSizeTier>(),
        std::mem::size_of::<D2DRenderer>(),
        std::mem::size_of::<DirtyFramePlan>(),
        std::mem::size_of::<DirtyRectPx>(),
        std::mem::size_of::<GlassBtnVariant>(),
        std::mem::size_of::<LyricsBackdropConfig>(),
        std::mem::size_of::<LyricsFontStyle>(),
        std::mem::size_of::<LyricsFontWeightPreset>(),
        std::mem::size_of::<LyricsLatinLetterSpacing>(),
        std::mem::size_of::<RenderFrameStats>(),
        std::mem::size_of::<SfIcon>(),
        std::mem::size_of::<TextAlign>(),
    );
}
