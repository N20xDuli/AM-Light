use super::*;

/// Name of a saved account, or its ID while the name is unknown.
fn saved_account_name(name: &str, id_kind: &str, id: impl std::fmt::Display) -> String {
    if name.trim().is_empty() {
        format!("{id_kind} {id}")
    } else {
        name.to_string()
    }
}

impl AppUi {
    pub fn new(wake_hwnd: usize) -> Self {
        let (mut settings, official_account) = if wake_hwnd == 0 {
            (
                AppSettings::default(),
                am_api::OfficialClientAccountInfo::default(),
            )
        } else {
            (
                AppSettings::load_fast(),
                am_api::OfficialClientAccountInfo::default(),
            )
        };
        if wake_hwnd != 0 {
            let _ = crate::http_client::configure_network_proxies(
                crate::http_client::NetworkProxySettings {
                    playback_enabled: settings.playback_proxy_enabled,
                    playback_url: settings.playback_proxy_url.clone(),
                    update_enabled: settings.update_proxy_enabled,
                    update_url: settings.update_proxy_url.clone(),
                },
            );
        }
        // Avoid auto-connecting AMPLibraryAgent on External SMTC lookups unless built-in playback is active/loading
        lyrics::set_builtin_agent_lyrics_enabled(false);
        // 4-worker + max-32 blocking pool with 2 MB virtual stacks (Windows lazily commits stack pages
        // on demand -> zero extra RAM unless needed, while preventing WIC/SMTC/COM/TLS pool starvation!)
        let rt = ManagedRuntime::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .max_blocking_threads(32)
                .thread_stack_size(2 * 1024 * 1024)
                .enable_all()
                .build()
                .expect("tokio runtime"),
        );
        let (tx, rx) = mpsc::channel();

        let mut viz_state = VisualizerState::default();
        viz_state.style = settings.viz_default_style;
        viz_state.set_osu_tri_audiolink(settings.osu_tri_audiolink);
        crate::audio_viz::set_kiai_detector_mode(settings.kiai_detector_mode);
        crate::audio_viz::set_kiai_sensitivity(settings.kiai_sensitivity);

        let mut perf_window = crate::perf_window::PerfWindowBridge::default();
        if settings.perf_monitor_overlay_enabled && wake_hwnd != 0 {
            perf_window.set_visible(wake_hwnd, true, settings.language);
        }
        crate::perf_monitor::set_enabled(settings.perf_monitor_overlay_enabled && wake_hwnd != 0);
        let mut lyrics_view = LyricsViewState::default();
        lyrics_view.backdrop_style = settings.lyrics_backdrop_style;
        lyrics_view.backdrop_config = settings.lyrics_backdrop.clamped();
        lyrics_view.audiolink_enabled = settings.lyrics_backdrop.audio_reactivity;
        lyrics_view.immersive_mode = settings.lyrics_immersive_mode;
        lyrics_view.left_enlarged = settings.lyrics_left_enlarged;
        lyrics_view.center_axis = settings.lyrics_center_axis;
        lyrics_view.cjk_wave_shear = settings.lyrics_cjk_wave_shear;
        lyrics_view.latin_long_word_float = settings.lyrics_latin_long_word_float;
        lyrics_view.latin_letter_spacing = settings.lyrics_latin_letter_spacing;
        lyrics_view.remembered_offsets = settings.lyrics_offsets.clone();
        lyrics_view.lift_distance = settings.lyrics_lift_distance;
        lyrics_view.tagged_emphasis_fx = settings.lyrics_tagged_emphasis_fx;
        lyrics_view.audio_quality_badge_cfg = settings.lyrics_audio_quality_badge;
        lyrics_view.auto_emphasis_fx = settings.lyrics_auto_emphasis_fx;
        lyrics_view.animator.lift_distance_scale = settings.lyrics_lift_distance.scale();
        lyrics_view.animator.latin_by_word = settings.lyrics_latin_by_word;
        lyrics_view.animator.disable_blur = settings.lyrics_disable_blur;
        lyrics_view.auto_hide_trad_zh_translation = settings.lyrics_auto_hide_trad_zh_translation;
        lyrics_view.show_translation = settings.lyrics_show_translation;
        lyrics_view.show_romaji = settings.lyrics_show_romaji;
        lyrics_view.show_furigana = settings.lyrics_show_furigana;

        let init_sb = if settings.sidebar_collapsed { 0.0 } else { 1.0 };
        let sec_open = |key: &str| !settings.sidebar_closed_sections.iter().any(|k| k == key);
        let (lib_open, pls_open, seasons_open, ne_sub_open) = (
            sec_open("library"),
            sec_open("playlists"),
            sec_open("bili_seasons"),
            sec_open("ne_sub_playlists"),
        );
        let sec_spring =
            |open: bool| lyrics::Spring1D::paced(if open { 1.0 } else { 0.0 }, pace::PANEL);
        let now = Instant::now();
        if wake_hwnd != 0 {
            let _ = native_am_login::prime_stored_native_account_flag();
        }
        let playlist_cache = if wake_hwnd != 0 {
            PlaylistDiskCache::load()
        } else {
            PlaylistDiskCache::default()
        };
        let initial_sidebar_pls = Self::restore_sidebar_playlists_from_cache(
            &settings,
            &playlist_cache,
            settings.playback_backend,
        );
        let has_ne_cookie = netease_api::has_music_u_cookie(&settings.netease_cookie);
        let init_ne_account = netease_api::NetEaseAccountInfo {
            logged_in: has_ne_cookie,
            uid: settings.netease_uid,
            nickname: settings.netease_nickname.clone(),
            avatar_url: settings.netease_avatar_url.clone(),
            vip_type: if settings.netease_is_vip { 11 } else { 0 },
            vip_level: settings.netease_vip_level,
            vip_label: settings.netease_vip_label.clone(),
            is_vip: settings.netease_is_vip,
            message: if has_ne_cookie && settings.netease_uid > 0 {
                let name = saved_account_name(&settings.netease_nickname, "UID", settings.netease_uid);
                if !settings.netease_vip_label.is_empty() {
                    format!("{name} · {}", settings.netease_vip_label)
                } else {
                    name
                }
            } else if has_ne_cookie {
                "正在同步账号…".to_string()
            } else {
                "未登录时可播放免费歌曲".to_string()
            },
        };
        let qq_cookie_diag = qq_api::inspect_qq_cookie(&settings.qq_cookie);
        let qq_logged_in = !settings.qq_uin.is_empty() && qq_cookie_diag.has_keyst;
        let init_qq_account = qq_api::QQAccountInfo {
            logged_in: qq_logged_in,
            uin: settings.qq_uin.clone(),
            nickname: settings.qq_nickname.clone(),
            avatar_url: (!settings.qq_avatar_url.trim().is_empty())
                .then(|| settings.qq_avatar_url.clone()),
            message: if qq_logged_in {
                saved_account_name(&settings.qq_nickname, "QQ", &settings.qq_uin)
            } else if !settings.qq_cookie.trim().is_empty() && !qq_cookie_diag.has_keyst {
                "Cookie 缺少 qm_keyst，请重新登录".to_string()
            } else {
                "未登录时可播放免费歌曲".to_string()
            },
        };
        let init_kg_auth = kugou_api::parse_kugou_cookie(&settings.kugou_cookie);
        let kg_logged_in = settings.kugou_uid > 0 && init_kg_auth.has_auth();
        let init_kg_account = kugou_api::KuGouAccountInfo {
            logged_in: kg_logged_in,
            uid: settings.kugou_uid,
            nickname: settings.kugou_nickname.clone(),
            avatar_url: settings.kugou_avatar_url.clone(),
            message: if kg_logged_in {
                saved_account_name(&settings.kugou_nickname, "UID", settings.kugou_uid)
            } else {
                "未登录时可播放免费歌曲".to_string()
            },
            dfid: settings.kugou_dfid.clone(),
            mid: settings.kugou_mid.clone(),
            ..Default::default()
        };
        let init_bili_account = bilibili_api::BiliAccountInfo {
            logged_in: settings.bili_uid > 0 && !settings.bili_cookie.is_empty(),
            uid: settings.bili_uid,
            nickname: settings.bili_nickname.clone(),
            is_vip: false,
            vip_label: String::new(),
            avatar_url: (!settings.bili_avatar_url.trim().is_empty())
                .then(|| settings.bili_avatar_url.clone()),
            message: if settings.bili_uid > 0 && !settings.bili_cookie.is_empty() {
                saved_account_name(&settings.bili_nickname, "UID", settings.bili_uid)
            } else {
                "未登录时可播放 192 kbps 音频，大会员可播放无损".to_string()
            },
        };
        let init_spotify_account =
            if !settings.spotify_token.trim().is_empty() || spotify_api::has_saved_session() {
                Some(spotify_api::SpotifyAccountInfo {
                    logged_in: !settings.spotify_display_name.trim().is_empty(),
                    user_id: settings.spotify_user_id.clone(),
                    display_name: settings.spotify_display_name.clone(),
                    avatar_url: (!settings.spotify_avatar_url.trim().is_empty())
                        .then(|| settings.spotify_avatar_url.clone()),
                    product: if settings.spotify_is_premium {
                        "premium".to_string()
                    } else {
                        String::new()
                    },
                    is_premium: settings.spotify_is_premium,
                    country: String::new(),
                    message: if !settings.spotify_display_name.trim().is_empty() {
                        settings.spotify_display_name.clone()
                    } else {
                        "已保存登录信息，尚未验证".to_string()
                    },
                })
            } else {
                None
            };
        let init_nas_editor = NasEditorState {
            kind: LocalSourceKind::SmbShare,
            ..Default::default()
        };
        let (init_pending_sync, init_virtual_playlists) = if wake_hwnd != 0 {
            (
                am_import::load_pending_sync_entries(),
                am_import::load_virtual_playlists(),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        sync_am_pending_runtime_paths(&init_pending_sync);
        let init_volume = settings.playback_volume.clamp(0.0, 1.0);
        if init_volume > 0.01 {
            settings.unmuted_volume = init_volume;
        }
        let init_local_sort_mode = settings.local_music_sort_mode;
        let init_recent_searches = settings.recent_searches.clone();
        let init_latched_uncompressed = should_disable_lyrics_cover_compression(
            settings.lyrics_cover_clarity,
            (1920, 1080),
        );
        set_active_playing_backend(settings.playback_backend);
        Theme::set_light_mode(settings.theme_mode.resolve_is_light());
        Theme::set_high_contrast(crate::theme::detect_system_high_contrast());
        Theme::set_accent_rgb(settings.custom_accent_rgb);
        // AMP Media-User-Token is memory-only; never hydrate from disk.
        runtime_ctx::set_native_media_token(None);
        let init_audio_prefs = if wake_hwnd != 0 {
            runtime_ctx::load_saved_audio_prefs().unwrap_or_default()
        } else {
            AudioPrefs::default()
        };
        runtime_ctx::set_audio_prefs(&init_audio_prefs);
        let mut ui = Self {
            settings,
            rt,
            tx,
            rx,
            wake_hwnd,
            route: PageRoute::Home,
            nav_history: Vec::new(),
            nav_forward: Vec::new(),
            detail_history_cache: Vec::with_capacity(16),
            route_trans: 1.0,
            route_trans_dir: 1.0,
            page_fade_t: 0.0,
            page_fade_pending: false,
            page_stretch: PageStretch::default(),
            scroll_restore: None,
            lyrics_open_spring: lyrics::Spring1D::paced(0.0, pace::SHEET_IN),
            scroll_y: 0.0,
            scroll_target_y: 0.0,
            scroll_vel_y: 0.0,
            max_scroll_y: 0.0,
            page_scrollbar: PageScrollbarState::default(),
            alpha_index: AlphaIndexState::default(),
            detail_load_fx: DetailLoadTransition::default(),
            sidebar_scroll_y: 0.0,
            sidebar_scroll_target_y: 0.0,
            sidebar_scroll_vel_y: 0.0,
            sidebar_max_scroll_y: 0.0,
            sidebar_scrollbar: PageScrollbarState::default(),
            wheel: WheelState::default(),
            wheel_glide: WheelGlide::default(),
            sidebar_nav_rect: RectF::default(),
            sidebar_edit_mode: false,
            sec_library_open: lib_open,
            sec_playlists_open: pls_open,
            sec_bili_seasons_open: seasons_open,
            sec_ne_sub_playlists_open: ne_sub_open,
            sidebar_open_spring: lyrics::Spring1D::paced(init_sb, pace::PANEL),
            sec_library_spring: sec_spring(lib_open),
            sec_playlists_spring: sec_spring(pls_open),
            sec_bili_seasons_spring: sec_spring(seasons_open),
            sec_ne_sub_playlists_spring: sec_spring(ne_sub_open),
            sidebar_edit_spring: lyrics::Spring1D::paced(0.0, pace::PANEL),
            sidebar_sel_y_spring: lyrics::Spring1D::paced(0.0, pace::CONTROL),
            sidebar_sel_alpha_spring: lyrics::Spring1D::paced(1.0, pace::CONTROL),
            sidebar_sel_initialized: false,
            sidebar_sel_key: 0,
            last_hovered_interactive: false,
            last_comments_hover_hit: None,
            minimal_mode: false,
            minimal_nav_stack: vec![MinimalNavPage::Root],
            minimal_scroll_stack: Vec::new(),
            minimal_sec_discover_open: false,
            minimal_sec_library_open: false,
            minimal_sec_playlists_open: true,
            minimal_sec_bili_seasons_open: true,
            minimal_sec_ne_sub_playlists_open: true,
            minimal_sec_discover_spring: lyrics::Spring1D::paced(0.0, pace::PANEL),
            minimal_sec_library_spring: lyrics::Spring1D::paced(0.0, pace::PANEL),
            minimal_sec_playlists_spring: lyrics::Spring1D::paced(1.0, pace::PANEL),
            minimal_sec_bili_seasons_spring: lyrics::Spring1D::paced(1.0, pace::PANEL),
            minimal_sec_ne_sub_playlists_spring: lyrics::Spring1D::paced(1.0, pace::PANEL),
            minimal_scroll_y: 0.0,
            minimal_scroll_target_y: 0.0,
            minimal_scroll_vel_y: 0.0,
            minimal_max_scroll_y: 0.0,
            minimal_list_rect: RectF::default(),
            minimal_pill_rect: RectF::default(),
            search_focused: false,
            search_query: String::new(),
            search_cursor: 0,
            search_sel_anchor: None,
            search_scroll_x: 0.0,
            search_char_xs: vec![(0, 0.0)],
            search_char_xs_query: String::new(),
            search_caret_screen_x: 0.0,
            search_last_click_at: None,
            field_edit: Default::default(),
            search_filter: 0,
            last_search_typed: None,
            typed_search_route: None,
            last_dispatched_query: String::new(),
            search_loading: false,
            search_error: None,
            search_req_seq: 0,
            search_completed_query: String::new(),
            search_recent_queries: init_recent_searches,
            search_cache: HashMap::with_capacity(32),
            search_debounce_gen: 0,
            search_debounce_abort: None,
            search_task_abort: None,
            home_albums: Vec::new(),
            home_playlists: Vec::new(),
            home_songs: Vec::new(),
            radio_cards: Vec::new(),
            home_shelves: Vec::new(),
            browse_shelves: Vec::new(),
            browse_category_filter: 0,
            ne_browse_cat_cards: HashMap::new(),
            radio_shelves: Vec::new(),
            home_sections: Vec::new(),
            browse_sections: Vec::new(),
            expanded_shelf_ids: HashSet::new(),
            shelves: shelf::Shelves::default(),
            expanded_shelves_rev: 0,
            recent_history_bundle: PlayHistoryBundle::default(),
            active_history_tab: PlayHistoryTab::RecentTracks,
            recent_history_rev: 0,
            cached_merged_recent_key: None,
            cached_merged_recent_tracks: Vec::new(),
            cached_recent_containers_key: None,
            cached_recent_containers: Vec::new(),
            play_history_store: PlayHistoryDiskStore::default(),
            play_history_save_gen: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            play_history_dirty: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            pending_play_history_disk: std::sync::Arc::new(std::sync::Mutex::new(None)),
            active_play_session: None,
            detail_initial_track_index: None,
            detail_creator: None,
            detail_extra_tags: Vec::new(),
            detail_is_subscribed: None,
            search_artists: Vec::new(),
            search_albums: Vec::new(),
            search_playlists: Vec::new(),
            search_songs: Vec::new(),
            search_page: 1,
            search_num_pages: 1,
            search_total_results: 0,
            search_has_more: false,
            search_local_cards: Vec::new(),
            search_local_songs: Vec::new(),
            lib_cards: HashMap::new(),
            lib_songs: Vec::new(),
            sidebar_playlists: initial_sidebar_pls,
            sidebar_epoch: 0,
            sidebar_playlists_refreshing: false,
            last_manual_playlist_refresh: None,
            last_manual_detail_refresh: None,
            detail_refresh_anim: RefreshBtnAnim::default(),
            detail_refresh_target_id: None,
            sidebar_refresh_anim: RefreshBtnAnim::default(),
            last_detail_play_pill_layout: None,
            last_detail_hb_pill_layout: None,
            spotify_auth_epoch: 0,
            detail_data: None,
            detail_ui: DetailPageUi::default(),
            detail_loading: false,
            detail_error: None,
            artist_release_tab: 0,
            detail_sort_mode: DetailSortMode::default(),
            detail_sort_overrides: HashMap::new(),
            home_shelves_rev: 0,
            browse_shelves_rev: 0,
            radio_shelves_rev: 0,
            home_fallback_rev: 0,
            radio_cards_rev: 0,
            detail_data_rev: 0,
            lib_cards_rev: 0,
            lib_songs_rev: 0,
            search_results_rev: 0,
            downloads_rev: 0,
            detail_task_abort: None,
            track_motion_task_abort: None,
            home_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),
            browse_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),
            radio_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),
            lib_in_flight: [
                ("recent", std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0))),
                ("artists", std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0))),
                ("albums", std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0))),
                ("songs", std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0))),
                ("foryou", std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0))),
                ("playlists", std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0))),
            ]
            .into_iter()
            .collect(),
            detail_mem_cache: HashMap::with_capacity(32),
            detail_mem_meta_cache: HashMap::with_capacity(32),
            lib_route_fetched_at: HashMap::with_capacity(16),
            detail_mem_lru: HashMap::with_capacity(32),
            detail_mem_lru_seq: 0,
            lyrics_queue_version: 1,
            lyrics_queue_sync_epoch: 0,
            last_lyrics_queue_sig: (u8::MAX, 0, 0, 0, 0, false, 0, 0),
            last_queue_backend: None,
            downloads_info: DownloadsOverview::default(),
            downloads_paused: false,
            playing_backend: None,
            hybrid_queue: Vec::new(),
            hybrid_original_queue: Vec::new(),
            hybrid_queue_index: 0,
            hybrid_queue_active: false,
            hybrid_queue_ver: 0,
            smtc: SmtcState {
                volume: Some(init_volume),
                ..Default::default()
            },
            agent_status: AgentStatus::default(),
            audio_prefs: init_audio_prefs,
            devices: Vec::new(),
            am_exclusive_status: crate::am_exclusive::status_snapshot(),
            last_am_exclusive_rev: crate::am_exclusive::state_rev(),
            shuffle_on: false,
            repeat_on: false,
            repeat_mode: RepeatMode::Off,
            show_lyrics_overlay: false,
            show_queue_popover: false,
            show_more_popover: false,
            show_sidebar_footer_popover: false,
            show_settings_overlay: false,
            settings_overlay_open_t: 0.0,
            settings_overlay_vel: 0.0,
            settings_overlay_rect: RectF::default(),
            settings_overlay_surface: Some(Box::new(SettingsSurface::default())),
            apple_park_preview_rect: RectF::default(),
            apple_park_preview_scroll_y: 0.0,
            apple_park_preview_scroll_target_y: 0.0,
            apple_park_preview_scroll_vel_y: 0.0,
            apple_park_preview_max_scroll_y: 0.0,
            cache_overview: CacheOverviewSnapshot::default(),
            cache_scan_in_flight: false,
            supporters: SupportersState {
                items: crate::supporters::builtin_donors(),
                ..Default::default()
            },
            accent_rgb_expanded: false,
            glass_tint_rgb_expanded: false,
            active_theme_role: ThemeColorRole::Accent,
            active_custom_bg_stop: CustomBgGradientStop::Start,
            dl_sung_rgb_expanded: false,
            dl_unsung_rgb_expanded: false,
            viz_state,
            immersive_viz_hud_alpha: 1.0,
            latest_viz_snap: LiveVisualizerSnapshot::default(),
            playing_source_playlist: None,
            lyrics_view,
            desktop_lyrics: crate::desktop_lyrics::DesktopLyricsBridge::default(),
            perf_window,
            current_lyrics_key: String::new(),
            current_lyrics: None,
            current_lyrics_rev: 0,
            lyrics_loading: false,
            auth_result: None,
            official_account,
            netease_account: init_ne_account,
            netease_qr: None,
            netease_qr_seq: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            qq_account: init_qq_account,
            qq_qr_session: None,
            qq_qr_poll_in_flight: false,
            qq_qr_last_poll: now,
            qq_qr_art_key: None,
            qq_qr_art_seq: 0,
            qq_qr_create_seq: 0,
            kugou_account: init_kg_account,
            kugou_qr: None,
            kugou_qr_seq: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            kugou_qr_mode: kugou_api::KuGouQrLoginMode::Standard,
            local_home_summary: String::new(),
            local_scanning: false,
            local_rescan_queued: false,
            local_songs: Vec::new(),
            local_track_file_sizes: HashMap::new(),
            local_track_folder_paths: HashMap::new(),
            local_albums: Vec::new(),
            local_artists: Vec::new(),
            local_folders: Vec::new(),
            local_playlists: Vec::new(),
            local_filter_query: String::new(),
            local_filter_focused: false,
            local_filter_rect: RectF::default(),
            local_music_subtab: LocalMusicSubTab::Songs,
            local_selected_artist_key: None,
            local_selected_album_key: None,
            local_selected_folder_key: None,
            local_master_scroll_y: 0.0,
            local_master_scroll_target_y: 0.0,
            local_master_scroll_vel_y: 0.0,
            local_master_max_scroll_y: 0.0,
            local_master_rect: RectF::default(),
            local_more_menu_open: false,
            local_more_menu_first: 0,
            local_more_btn_rect: RectF::default(),
            local_more_menu_rect: RectF::default(),
            local_sort_mode: init_local_sort_mode,
            local_batch: LocalBatchState::default(),
            local_anim: LocalUiAnimState::default(),
            local_cover_match_running: false,
            local_folder_modal: None,
            comments_modal: CommentsModalState::default(),
            bili_home: page_bili_home::BiliHomeUiState::default(),
            bili_social: page_bili_social::BiliSocialUiState::default(),
            bili_pending_parts: None,
            bili_video_stage: BiliVideoStageState::default(),
            bili_video_engine: crate::bili_video::BiliVideoEngine::new(),
            local_lyrics_indexed_count: 0,
            local_lib_rev: 0,
            local_sources_panel_open: false,
            local_viewport_cover_pending: std::collections::VecDeque::with_capacity(32),
            local_viewport_cover_enqueued: HashSet::with_capacity(64),
            local_viewport_cover_last_flush: now,
            local_viewport_cover_inflight: false,
            nas_editor: init_nas_editor,
            bili_account: init_bili_account,
            bili_qr: None,
            bili_qr_seq: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            qr_zoom_open: false,
            sleep_timer: SleepTimerMode::Off,
            sleep_timer_gen: 0,
            sleep_timer_abort: None,
            web_am_status: web_am_player::get_status(),
            native_am_login: native_am_login::NativeAmLoginUi::initial(),
            metadata_editor: None,
            closing_metadata_editor: None,
            metadata_editor_open_spring: lyrics::Spring1D::paced(0.0, pace::DIALOG_IN),
            metadata_editor_rev: 0,
            spotify_status: spotify_player::SpotifyWebStatus::default(),
            spotify_account: init_spotify_account,
            spotify_token_box_focused: false,
            token_box_focused: false,
            token_box_rect: RectF::default(),
            pending_art: HashSet::new(),
            failed_art: HashSet::new(),
            art_attempted_dims: HashMap::with_capacity(64),
            art_epoch: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1)),
            pending_art_uploads: std::collections::VecDeque::with_capacity(16),
            pending_art_bytes: std::collections::VecDeque::with_capacity(8),
            enriched_adam_ids: HashSet::new(),
            smtc_catalog_cache: HashMap::new(),
            settings_save_gen: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            settings_dirty: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            pending_settings_disk: std::sync::Arc::new(std::sync::Mutex::new(None)),
            playlist_cache_save_gen: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            playlist_cache_dirty: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            pending_playlist_cache_disk: std::sync::Arc::new(std::sync::Mutex::new(None)),
            play_next_queue_ver: 0,
            loading_replaces: None,
            play_start_seq: 0,
            newest_start: Default::default(),
            auto_starting: false,
            consecutive_play_failures: 0,
            last_user_nav: None,
            skipped_from: None,
            pending_hybrid_start: None,
            resume_seek_sec: None,
            restored_list_start: None,
            paused_by_user: false,
            queue_drag_track: None,
            queue_saver: queue_session::QueueSaver::default(),
            cached_queue_upcoming_at: 0,
            cached_queue_sig: (u8::MAX, 0, 0, 0, 0, false, 0, 0),
            cached_queue_tracks: std::sync::Arc::from(Vec::<AgentTrackInput>::new()),
            cached_lib_songs_hybrid: std::cell::RefCell::new(CachedLibSongsHybrid::default()),
            cached_detail_tracks_hybrid: std::cell::RefCell::new(CachedDetailTracksHybrid::default()),
            cached_detail_tracks_sorted: std::cell::RefCell::new(CachedDetailTracksSorted::default()),
            cached_local_search: std::cell::RefCell::new(LocalSearchCache::default()),
            hover_prefetch_candidate: None,
            hover_prefetch_in_flight: None,
            hover_card_seen_this_frame: false,
            last_home_scroll_at: now - std::time::Duration::from_secs(10),
            banner_text: None,
            banner_duration_ms: BANNER_DEFAULT_DURATION_MS,
            banner_toast_rect: RectF::default(),
            banner_hovered: false,
            banner_can_expand: false,
            banner_hover_last_at: None,
            banner_swap_t: 1.0,
            banner_swap_from_w: 0.0,
            playback_loading: false,
            playback_loading_started: None,
            playback_loading_track_id: None,
            playback_loading_container_id: None,
            loading_cmd_epoch: am_agent::current_play_cmd_epoch(),
            last_agent_seq: am_agent::state_seq(),
            last_native_seq: native_player::state_seq(),
            last_spotify_seq: spotify_player::state_seq(),
            last_smtc_event_seq: smtc::smtc_event_seq(),
            smtc_event_pull_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                false,
            )),
            smtc_pub_thumb_key: String::new(),
            spinner_phase: 0.0,
            is_window_maximized: false,
            is_window_fullscreen: false,
            is_window_focused: true,
            is_window_minimized: false,
            current_monitor_hz: 60,
            current_monitor_phys_size: (1920, 1080),
            latched_lyrics_uncompressed: init_latched_uncompressed,
            latched_lyrics_clarity_track_key: String::new(),
            mouse_pos: (-100.0, -100.0),
            mouse_down: false,
            press_target: None,
            menu_press: false,
            wheel_h_left: 0.0,
            key_focus: key_focus::KeyFocus::default(),
            active_drag: None,
            last_drag_ipc: now - std::time::Duration::from_secs(1),
            last_repeat_trigger: None,
            hit_regions: Vec::with_capacity(128),
            search_box_rect: RectF::new(16.0, 58.0, 232.0, 36.0),
            measured_fps: 0.0,
            fps_frames: 0,
            fps_window_start: now,
            playhead_anchor_sec: 0.0,
            playhead_anchor_inst: now,
            playhead_startup_floor_sec: 0.0,
            track_started_at: None,
            pending_open_lyrics_after_minimal_exit: false,
            last_smtc_timeline_univ: 0,
            smtc_stale_prev_univ: None,
            smtc_anchor_calibrated: false,
            smtc_optimistic_seek: None,
            seek_antibounce_lock: None,
            optimistic_pause_until: None,
            post_resume_sync_until: None,
            control_dispatch_seq: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            play_pause_lane: Default::default(),
            smtc_seek_pre_univ: 0,
            native_seek_wait_seq: 0,
            lyrics_fetched_with_dur: 0.0,
            lyrics_manual_override_key: String::new(),
            lyrics_req_seq: 0,
            lyrics_task_abort: None,
            eq_bars_smooth: [0.0; 5],
            hover_alphas: HashMap::with_capacity(64),
            hover_backdrop_bands: HashMap::with_capacity(64),
            visited_hover_keys: HashSet::with_capacity(64),
            has_settling_hover: false,
            drawing_sidebar: false,
            narrow_sidebar_overlay_open: false,
            sidebar_drawer_used: false,
            last_win_w: 1280.0,
            last_win_h: 820.0,
            last_sb_right_x: Theme::SIDEBAR_WIDTH,
            motion_art: MotionArtManager::new(),
            visible_home_motion_urls: Vec::with_capacity(MAX_VIEWPORT_SLOTS),
            visible_home_motion_targets: Vec::with_capacity(MAX_VIEWPORT_SLOTS),
            prefetch_home_motion_targets: Vec::with_capacity(32),
            rendered_home_motion_urls: Vec::with_capacity(MAX_VIEWPORT_SLOTS),
            rendered_home_motion_cards: Vec::with_capacity(MAX_VIEWPORT_SLOTS),
            motion_fade_alphas: HashMap::with_capacity(28),
            visited_motion_fade_urls: HashSet::with_capacity(28),
            detail_motion_fade: (String::new(), 0.0),
            has_settling_motion_fade: false,
            track_motion_urls: HashMap::with_capacity(16),
            pending_motion_tracks: HashSet::with_capacity(16),
            last_lyrics_motion_url: None,
            last_detail_motion_url: None,
            last_rendered_motion_seq: 0,
            last_card_motion_seqs: HashMap::with_capacity(28),
            drawn_home_motion_seqs: HashMap::with_capacity(28),
            last_progress_pixel_bucket: -1,
            last_progress_sec_bucket: -1,
            home_eq_cadence_accum_sec: 0.0,
            last_sidebar_eq_rect: None,
            live: Default::default(),
            tooltip: Default::default(),
            last_visible_playing_row_rect: None,
            last_detail_hero_rect: None,
            last_detail_hero_radius: 14.0,
            last_detail_hero_id: String::new(),
            last_detail_hero_kind: String::new(),
            last_detail_hero_artwork: None,
            last_detail_hero_fallback_artwork: None,
            last_detail_hero_is_artist: false,
            last_detail_dots_btn_rect: None,
            live_ctx_anchor_this_frame: None,
            last_home_scene_fp: 0,
            settled_home_baseline_valid: false,
            last_dirty_plan: DirtyFramePlan::default(),
            cadence_stats: CadenceStats::default(),
            update_checking: false,
            update_status_msg: None,
            update_latest_url: None,
            latest_release_info: None,
            update_modal: None,
            whats_new_modal: None,
            update_download_tag: None,
            update_download_auto_launch: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                false,
            )),
            update_download_cancel: None,
            update_download_abort: None,
            startup_tasks_started: false,
            art_fading_until: None,
            frame_dt: 1.0 / 60.0,
            playlist_cache,
            playlist_diff_anim: None,
            playlist_sync_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            drm_diag: DrmDiagReport::default(),
            drm_repair_running: false,
            amp_compat: None,
            amp_compat_checking: false,
            playback_mismatch_toast_count: 0,
            playback_mismatch_unread_count: 0,
            recent_playback_mismatches: Vec::new(),
            settings_scroll_to_local_nas: false,
            settings_nav: settings_nav::SettingsNavState::new(),
            settings_window_view: false,
            settings_locating: false,
            settings_controls: Default::default(),
            settings_hwnd: 0,
            pending_settings_section: None,
            pending_settings_detail: None,
            detail_req_seq: 0,
            detail_desc_scroll_y: 0.0,
            detail_desc_scroll_target_y: 0.0,
            detail_desc_scroll_vel_y: 0.0,
            detail_desc_max_scroll_y: 0.0,
            detail_desc_rect: RectF::default(),
            albums_cover_flow: false,
            cover_flow_index: 0.0,
            cover_flow_vel: 0.0,
            cover_flow_target: 0,
            playlists_cover_flow: false,
            playlists_cover_flow_index: 0.0,
            playlists_cover_flow_vel: 0.0,
            playlists_cover_flow_target: 0,
            cover_launch_anim: None,
            cover_return_anim: None,
            last_clicked_hit_rect: None,
            win_max_trans: 1.0,
            win_max_going_max: false,
            window_transition: WindowTransitionState::new(),
            last_mem_trim_at: now
                .checked_sub(std::time::Duration::from_secs(60))
                .unwrap_or(now),
            pending_route_mem_trim: false,
            pending_heavy_mem_trim: false,
            prev_route: PageRoute::Home,
            prev_window_minimized: false,
            lightweight_mem_trim_count: 0,
            heavy_mem_trim_count: 0,
            pending_detail_id: String::new(),
            pending_detail_title: String::new(),
            pending_detail_artwork: None,
            pending_detail_motion_url: None,
            artist_name_id_cache: HashMap::new(),
            context_menu: None,
            menu_nav: Default::default(),
            artist_picker_modal: None,
            transfer_modal: None,
            bg_playlist_transfer: None,
            playlist_transfer_abort: None,
            playlist_transfer_cancel: None,
            playlist_transfer_gen: 0,
            am_auto_add_pending_count: 0,
            local_am_upload_running: false,
            am_pending_sync: init_pending_sync,
            am_virtual_playlists: init_virtual_playlists,
            am_sync_running: false,
            am_sync_status_text: None,
            am_sync_last_report: None,
            am_sync_abort: None,
            am_sync_cancel: None,
            listen_together: ListenTogetherUiState::default(),
            ne_inbox: netease_inbox::NetEaseInboxUiState::default(),
            ne_inbox_btn_anchor: RectF::default(),
            mini_marquee_title_key: String::new(),
            mini_marquee_start: now,
            mini_marquee_text_w: 0.0,
            mini_marquee_box_w: 0.0,
            player_fx: PlayerFx::default(),
            queue_fx: QueueFx::default(),
            queue_popover_rect: RectF::default(),
            queue_scroll_y: 0.0,
            queue_scroll_target_y: 0.0,
            queue_scroll_vel_y: 0.0,
            queue_max_scroll_y: 0.0,
            play_next_queue: std::collections::VecDeque::new(),
            #[cfg(test)]
            test_base_queue: None,
            #[cfg(test)]
            test_artist_lookup: None,
            last_mouse_move_at: now,
            last_user_interaction_at: now,
            has_active_glass_motion: false,
            last_glass_refraction_blend: 1.0,
            has_active_custom_bg_animation: false,
            last_custom_bg_active: false,
            toggle_slide_anims: HashMap::with_capacity(24),
            seg_slide_anims: HashMap::with_capacity(24),
            toggle_speeds: Default::default(),
            seg_speeds: Default::default(),
            has_settling_toggle: false,
            #[cfg(test)]
            seen_toggle_ids_this_frame: std::collections::HashSet::new(),
            queue_popover_anchor: RectF::default(),
            more_popover_anchor: RectF::default(),
            bar_volume_visible: false,
            show_volume_popover: false,
            volume_popover_anchor: RectF::default(),
            volume_popover_rect: RectF::default(),
            volume_popover_open_spring: lyrics::Spring1D::paced(0.0, pace::MENU_IN),
            volume_popover_anim_t: 0.0,
            volume_popover_leave_sec: 0.0,
            more_popover_rect: RectF::default(),
            sidebar_footer_popover_anchor: RectF::default(),
            sidebar_footer_popover_rect: RectF::default(),
            more_popover_artist_submenu_open: false,
            more_popover_artist_row_rect: RectF::default(),
            more_popover_artists_only: Vec::new(),
            player_bar_artist_hit: RectF::default(),
            more_popover_submenu_kind: MorePopoverSubmenu::GoTo,
            more_popover_submenu_devices: false,
            more_popover_goto_artists_expanded: false,
            more_popover_devices_row_rect: RectF::default(),
            more_popover_sleep_row_rect: RectF::default(),
            more_popover_add_to_row_rect: RectF::default(),
            more_popover_submenu_rect: RectF::default(),
            more_popover_submenu_scroll_y: 0.0,
            more_popover_submenu_max_scroll_y: 0.0,
            download_quality_settings_backend: None,
            lt_btn_anchor: RectF::default(),
            context_menu_open_spring: lyrics::Spring1D::paced(0.0, pace::MENU_IN),
            context_submenu_open_spring: lyrics::Spring1D::paced(0.0, pace::MENU_IN),
            queue_popover_open_spring: lyrics::Spring1D::paced(0.0, pace::MENU_IN),
            more_popover_open_spring: lyrics::Spring1D::paced(0.0, pace::MENU_IN),
            sidebar_footer_popover_t: 0.0,
            compact_tab_x: crate::popover_morph::LrAnimated::new(
                0.0,
                pace::LENS,
            ),
            compact_tab_w: crate::popover_morph::LrAnimated::new(
                0.0,
                pace::LENS,
            ),
            compact_tab_init: false,
            compact_tab_drag_lift: crate::popover_morph::LrAnimated::new(
                0.0,
                pace::LENS,
            ),
            compact_tab_drag_active: false,
            compact_tab_drag_x: None,
            last_sidebar_footer_click_at: None,
            theme_crossfade_t: 0.0,
            theme_crossfade_pending_capture: false,
            more_popover_submenu_open_spring: lyrics::Spring1D::paced(0.0, pace::MENU_IN),
            more_popover_anim_t: 0.0,
            queue_popover_anim_t: 0.0,
            output_device_popover_anim_t: 0.0,
            context_menu_anim_t: 0.0,
            menu_turns: MenuTurns::default(),
            blossom_menus: BlossomMenus::default(),
            lt_modal_open_spring: lyrics::Spring1D::paced(0.0, pace::DIALOG_IN),
            transfer_modal_open_spring: lyrics::Spring1D::paced(0.0, pace::DIALOG_IN),
            update_modal_open_spring: lyrics::Spring1D::paced(0.0, pace::DIALOG_IN),
            whats_new_modal_open_spring: lyrics::Spring1D::paced(0.0, pace::DIALOG_IN),
            artist_picker_modal_open_spring: lyrics::Spring1D::paced(0.0, pace::DIALOG_IN),
            close_prompt_open_spring: lyrics::Spring1D::paced(0.0, pace::DIALOG_IN),
            banner_toast_spring: lyrics::Spring1D::paced(0.0, pace::DIALOG_IN),
            banner_expand_spring: lyrics::Spring1D::paced(0.0, pace::PANEL),
            closing_context_menu: None,
            closing_local_folder_modal: None,
            local_folder_open_spring: lyrics::Spring1D::paced(0.0, pace::DIALOG_IN),
            closing_transfer_modal: None,
            closing_update_modal: None,
            closing_whats_new_modal: None,
            closing_artist_picker_modal: None,
            closing_banner_toast: None,
            album_bg_expand: None,
            album_bg_expand_spring: lyrics::Spring1D::paced(0.0, pace::PANEL),
            backdrop_fp: BackdropFingerprint::default(),
            am_native_guide_expanded: false,
            perf_policy_engine: PerfPolicyEngine::new(),
            perf_directives: EffectivePerfDirectives::default(),
            perf_telemetry_monitor: None,
            perf_telemetry_override: None,
            last_vram_poll_at: now - std::time::Duration::from_secs(2),
            last_perf_frame_ms: 0.0,
            perf_vram_sampled_at: None,
            last_perf_telemetry: PerfTelemetrySnapshot::default(),
            last_perf_target_hz: 0,
            last_perf_was_animating: false,
            last_perf_sync_interval: 0,
            perf_high_hz_streak: 0,
            close_prompt_open: false,
            local_playlist_dialog: None,
            closing_local_playlist_dialog: None,
            local_playlist_dialog_spring: lyrics::Spring1D::paced(0.0, pace::DIALOG_IN),
            confirm_prompt: None,
            close_prompt_remember: true,
            last_tray_tooltip_title: String::new(),
            show_output_device_popover: false,
            output_device_popover_anchor: RectF::default(),
            output_device_popover_rect: RectF::default(),
            output_device_scroll_y: 0.0,
            output_device_scroll_target_y: 0.0,
            output_device_scroll_vel_y: 0.0,
            output_device_max_scroll_y: 0.0,
            output_device_popover_open_spring: lyrics::Spring1D::paced(0.0, pace::MENU_IN),
            last_devices_refreshed_at: None,
            recording_global_hotkey: None,
            global_hotkey_conflicts: [false; GlobalHotkeySlot::COUNT],
            global_hotkey_fallback_active: [false; GlobalHotkeySlot::COUNT],
            selected_global_hotkey: GlobalHotkeySlot::PlayPause,
            global_hotkey_editor_layer: HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT,
            prev_lyr_open_visible: false,
            liked_track_ids_optimistic: std::collections::HashSet::new(),
            netease_liked_ids: std::collections::HashSet::new(),
            am_favorited_ids: std::collections::HashSet::new(),
            am_favorite_queried_ids: std::collections::HashSet::new(),
            netease_personal_fm_active: false,
            netease_personal_fm_seen_ids: std::collections::VecDeque::new(),
            netease_personal_fm_refilling: false,
            netease_personal_fm_gen: 0,
            netease_personal_fm_last_err_at: None,
            netease_personal_fm_checked_rev: None,
            custom_source_ui: page_custom_sources::CustomSourceUiState {
                registry: if wake_hwnd != 0 {
                    crate::custom_sources::load_registry()
                } else {
                    crate::custom_sources::CustomSourceRegistry::default()
                },
                ..Default::default()
            },
            network_proxy_editor: None,
            plugins_ui: page_plugins::PluginsUiState::new(),
            ui_layout: crate::plugins::ui_layout::UiLayoutManager::new_in_memory(),
            lyrics_canvas_host: crate::plugins::lyrics_canvas::LyricsCanvasHost::new(),
            lyrics_webview_host: crate::plugins::lyrics_webview::LyricsWebViewHost::new(),
            webview_last_plugin_id: String::new(),
            webview_last_track_key: String::new(),
            webview_last_lyrics_key: String::new(),
            webview_last_cover_url: String::new(),
            webview_last_theme_fp: 0,
            webview_last_clock_push: None,
            webview_last_audio_push: None,
            webview_fallback_notified: None,
        };

        if wake_hwnd != 0 {
            ui.rt.spawn_blocking(|| {
                local_media::user_library();
            });
            if !crate::paths::is_test_sandbox() {
                ui.ensure_plugins_loaded();
                let safe_mode = crate::plugins::safe_mode_policy().bypass_third_party_plugins;
                ui.ui_layout
                    .attach_file(crate::paths::ui_layout_path(), safe_mode, true, wake_hwnd);
            }
            ui.motion_art.set_wake_hwnd(wake_hwnd);
            ui.bili_video_engine.set_wake_hwnd(wake_hwnd);
            ui.bili_video_engine.set_decode_preferences(
                ui.settings.bili_video_hw_accel,
                ui.settings.bili_video_codec_pref,
                ui.settings.bili_video_max_height,
            );
            native_player::set_wake_hwnd(wake_hwnd);
            spotify_player::set_wake_hwnd(wake_hwnd);
            // Wire seamless queue auto-advance & next/prev for all native streaming backends
            // (NetEase / QQ Music / Local & NAS / Bilibili / AM Pending local playback)
            let rt_handle = ui.rt.handle().clone();
            let warm_rt = rt_handle.clone();
            native_player::set_next_song_callback(std::sync::Arc::new(move |tag, track, gen| {
                warm_rt.spawn(async move { prepare_next_native_track(&tag, &track, gen).await });
            }));
            let renew_rt = rt_handle.clone();
            native_player::set_stream_renew_callback(std::sync::Arc::new(move |tag, track| {
                let (found, address) = tokio::sync::oneshot::channel();
                renew_rt.spawn(async move {
                    if let Some(stream) = renew_native_stream(&tag, &track).await {
                        let _ = found.send(stream);
                    }
                });
                address
            }));
            let adv_tx = ui.tx.clone();
            let adv_hwnd = wake_hwnd;
            native_player::set_auto_advance_gen_callback(std::sync::Arc::new(
                move |tag, idx, track, expected_gen| {
                    let expected_be = native_tag_to_backend(&tag);
                    if get_active_playing_backend() != expected_be {
                        return;
                    }
                    let tx_i = adv_tx.clone();
                    let hwnd_i = adv_hwnd;
                    rt_handle.spawn(async move {
                        if get_active_playing_backend() != expected_be {
                            return;
                        }
                        let resolve_timeout_secs = if tag == "web-am" { 120 } else { 25 };
                        let res = tokio::time::timeout(
                            std::time::Duration::from_secs(resolve_timeout_secs),
                            resolve_and_start_native_track(
                                &tag,
                                None,
                                Some(idx),
                                &track,
                                Some(expected_gen),
                            ),
                        )
                        .await;
                        if get_active_playing_backend() != expected_be {
                            let _ = tokio::task::spawn_blocking(|| {
                                let _ = native_player::stop_and_clear_timed(
                                    std::time::Duration::from_millis(400),
                                );
                            })
                            .await;
                            return;
                        }
                        match res {
                            Ok(Ok(st)) => {
                                let _ = tx_i.send(AsyncMsg::PlaybackUpdated(st));
                            }
                            Ok(Err(e)) => {
                                if !native_player::is_download_cancelled_err(&e) {
                                    fail_native_start(expected_gen).await;
                                    let _ = tx_i.send(AsyncMsg::TrackStartFailed {
                                        request: StartRequest::Native(expected_gen),
                                        error: e,
                                        auto: native_player::is_auto_start(expected_gen),
                                    });
                                }
                            }
                            Err(_) => {
                                crate::logger::error(
                                    "playback",
                                    "auto_advance_gen_cb timed out after 25s",
                                );
                                fail_native_start(expected_gen).await;
                                let _ = tx_i.send(AsyncMsg::TrackStartFailed {
                                    request: StartRequest::Native(expected_gen),
                                    error: "播放超时，请重试"
                                        .to_string(),
                                    auto: native_player::is_auto_start(expected_gen),
                                });
                            }
                        }
                        Self::post_ui_wake(hwnd_i);
                    });
                },
            ));
            ui.fetch_initial_data();
            if let Some(arg_os) = std::env::args_os().nth(1) {
                let p = PathBuf::from(arg_os);
                let is_lyr = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "ttml" | "lrc" | "yrc"));
                if is_lyr && p.is_file() {
                    let _ = ui.import_lyrics_from_path(&p);
                }
            }
        }
        ui
    }

    pub(crate) fn post_ui_wake(hwnd_val: usize) {
        Self::post_wake_message(hwnd_val, 0);
    }

    fn post_wake_message(hwnd_val: usize, kind: usize) {
        if hwnd_val != 0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(windows::Win32::Foundation::HWND(hwnd_val as *mut std::ffi::c_void)),
                    audio_viz::WM_APP_AUDIO_WAKE,
                    windows::Win32::Foundation::WPARAM(kind),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
        }
    }

    /// Runtime startup tasks called ONLY from the real Win32 app entry (`lib.rs::run_native_app`),
    /// never during unit tests (`AppUi::new(0)`):
    /// 1. Consumes any post-update summary (`just_updated_summary.json` or version bump) and opens What's New.
    /// 2. If `auto_check_updates` is enabled (and `--no-auto-update` is not set), checks GitHub Releases asynchronously.
    pub fn start_startup_tasks(&mut self) {
        if self.wake_hwnd == 0 || self.startup_tasks_started {
            return;
        }
        self.startup_tasks_started = true;
        let no_auto_update = std::env::args().any(|a| a.eq_ignore_ascii_case("--no-auto-update"));

        if let Some(summary) =
            updater::load_and_consume_post_update_summary(APP_VERSION, &self.settings.last_seen_version)
        {
            self.open_whats_new_modal(summary);
        } else if self.settings.last_seen_version.is_empty() {
            self.settings.last_seen_version = APP_VERSION.to_string();
            self.save_settings();
        }

        if !no_auto_update && self.settings.auto_check_updates {
            self.trigger_update_check_async(false);
        }

        if self.perf_telemetry_monitor.is_none() {
            self.perf_telemetry_monitor = Some(PerfTelemetryMonitor::start());
        }

        let last_seen_diag = self.settings.last_seen_diag_log_mtime;
        let tx_diag = self.tx.clone();
        let hwnd_diag = self.wake_hwnd;
        self.rt.spawn(async move {
            if let Ok(Some((_path, mtime, is_hang))) = tokio::task::spawn_blocking(move || {
                crate::logger::has_unseen_crash_or_hang_log(last_seen_diag)
            })
            .await
            {
                let _ = tx_diag.send(AsyncMsg::UnseenDiagLogDetected { mtime, is_hang });
                Self::post_ui_wake(hwnd_diag);
            }
        });

        // Unconditionally initialize standalone local library scan, lyrics library index,
        // and real-time directory watcher regardless of active streaming playback backend!
        sync_backend_runtime_globals(&self.settings);
        let token_tx = self.tx.clone();
        let token_hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let mut retry_delay = 0u64;
            let mut retry_attempts = 0u32;
            let mut last_warning: Option<String> = None;
            loop {
                if !runtime_ctx::get_active_playback_backend().is_apple_music() {
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                    continue;
                }
                let epoch = runtime_ctx::am_account_epoch();
                let account_id = native_am_login::preferred_native_account_id();
                let before = runtime_ctx::native_media_token();
                match native_am_login::refresh_active_store_media_token_result().await {
                    native_am_login::MediaTokenRefreshResult::Updated {
                        epoch: ev_epoch,
                        account_id: ev_account,
                        token,
                        warning,
                        retryable,
                    } => {
                        let same_identity =
                            ev_epoch == epoch && ev_account == account_id;
                        let changed = token != before;
                        let has_warning = warning.is_some();
                        let warning_changed =
                            has_warning && warning != last_warning;
                        let warning_cleared =
                            last_warning.is_some() && !has_warning;
                        if same_identity
                            && (changed || warning_changed || warning_cleared)
                        {
                            last_warning = warning.clone();
                            let _ = token_tx.send(AsyncMsg::NativeAmMediaTokenUpdated {
                                epoch: ev_epoch,
                                account_id: ev_account,
                                token,
                                warning,
                            });
                            Self::post_ui_wake(token_hwnd);
                        } else if !same_identity {
                            last_warning = None;
                        }
                        if !has_warning {
                            retry_delay = 0;
                            retry_attempts = 0;
                        } else if retryable && retry_attempts < 5 {
                            retry_attempts += 1;
                            retry_delay = if retry_delay == 0 {
                                5
                            } else {
                                (retry_delay * 2).min(60)
                            };
                        } else {
                            retry_delay = 0;
                            retry_attempts = 0;
                        }
                    }
                    native_am_login::MediaTokenRefreshResult::Idle => {
                        retry_delay = 0;
                        retry_attempts = 0;
                        last_warning = None;
                    }
                    native_am_login::MediaTokenRefreshResult::Stale => {
                        retry_delay = if retry_delay == 0 {
                            5
                        } else {
                            (retry_delay * 2).min(60)
                        };
                    }
                }
                let delay = if retry_delay == 0 { 3600 } else { retry_delay };
                tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
            }
        });
        self.sync_am_exclusive_config();
        self.load_saved_queue_async();
        self.sync_local_library_watcher_and_lyrics_index();
        if !self.settings.local_sources.is_empty() {
            self.scan_local_library(false);
        }
        self.sync_desktop_lyrics();
        self.sync_companion_gateway();
    }

    pub(in crate::app_ui) fn resolve_or_create_companion_token(
        &mut self,
    ) -> Result<(String, bool), String> {
        use crate::plugins::companion_gateway as gw;
        if let Some(enc) = self.settings.companion_gateway_token_enc.as_deref() {
            if let Ok(tok) = gw::unprotect_token(enc) {
                if !tok.trim().is_empty() {
                    self.plugins_ui.companion_token_masked = Some(gw::mask_token(&tok));
                    return Ok((tok, false));
                }
            }
        }
        let tok = gw::generate_token();
        let enc = gw::protect_token(&tok)?;
        self.settings.companion_gateway_token_enc = Some(enc);
        self.plugins_ui.companion_token_masked = Some(gw::mask_token(&tok));
        Ok((tok, true))
    }

    pub(in crate::app_ui) fn sync_companion_gateway(&mut self) {
        use crate::plugins::companion_gateway as gw;
        if self.wake_hwnd == 0 || crate::paths::is_test_sandbox() || self.plugins_ui.test_only {
            return;
        }
        if !self.settings.companion_gateway_enabled {
            gw::stop();
            self.plugins_ui.companion_error = None;
            if self.plugins_ui.companion_token_masked.is_none() {
                if let Some(enc) = self.settings.companion_gateway_token_enc.as_deref() {
                    if let Ok(mut tok) = gw::unprotect_token(enc) {
                        self.plugins_ui.companion_token_masked = Some(gw::mask_token(&tok));
                        unsafe {
                            crate::plugins::secret_store::zeroize_bytes(tok.as_bytes_mut());
                        }
                    }
                }
            }
            self.plugins_ui.bump_rev();
            return;
        }
        let (tok, created) = match self.resolve_or_create_companion_token() {
            Ok(v) => v,
            Err(err) => {
                self.plugins_ui.companion_error = Some(err);
                self.plugins_ui.bump_rev();
                return;
            }
        };
        if created {
            self.save_settings();
        }
        let port = if self.settings.companion_gateway_port == 0 {
            gw::DEFAULT_COMPANION_PORT
        } else {
            self.settings.companion_gateway_port
        };
        match gw::start_with_handle(self.rt.handle(), port, tok) {
            Ok(_addr) => {
                self.plugins_ui.companion_error = None;
                let playing = self.smtc.active && self.smtc.status == "Playing";
                let paused = self.smtc.active && self.smtc.status == "Paused";
                gw::publish_playback_if_running(
                    &self.smtc.title,
                    &self.smtc.artist,
                    &self.smtc.album,
                    playing,
                    paused,
                    self.smtc.position_sec,
                    self.smtc.duration_sec,
                    &self.smtc.backend_mode,
                );
            }
            Err(err) => {
                self.plugins_ui.companion_error = Some(format!("端口 {port} 启动失败：{err}"));
            }
        }
        self.plugins_ui.bump_rev();
    }

    #[inline]
    pub fn effective_light_theme(&self) -> bool {
        self.settings.theme_mode.resolve_is_light()
    }

    #[inline]
    pub fn is_am_exclusive_ui_eligible(&self) -> bool {
        self.settings.playback_backend == PlaybackBackend::AppleMusicNative
            || self.effective_playing_backend() == PlaybackBackend::AppleMusicNative
    }

    #[inline]
    pub fn is_local_bitperfect_ui_eligible(&self) -> bool {
        matches!(
            self.effective_playing_backend(),
            PlaybackBackend::NetEase
                | PlaybackBackend::QQMusic
                | PlaybackBackend::KuGou
                | PlaybackBackend::Bilibili
                | PlaybackBackend::AppleMusicWeb
                | PlaybackBackend::Local
                | PlaybackBackend::CustomSource
                | PlaybackBackend::ApplePodcasts
        )
    }

    /// What there is to say about the direct output, empty while it is off or simply works.
    pub fn local_bitperfect_status_summary(&self) -> (String, Color) {
        if crate::native_player::is_dolby_exclusive_active() {
            return (
                crate::i18n::translate_ui_text("当前由杜比输出模式接管（仅对非杜比/双耳生效）")
                    .into_owned(),
                Theme::text_muted(),
            );
        }
        if !self.settings.local_bitperfect_enabled {
            return (String::new(), Theme::text_muted());
        }
        let s = crate::native_player::bitperfect_status_text();
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return (String::new(), Theme::text_muted());
        }
        let is_err = trimmed.contains("失败")
            || trimmed.contains("无法")
            || trimmed.contains("不可用")
            || trimmed.contains("拒绝")
            || trimmed.contains("占用")
            || trimmed.contains("不支持");
        if is_err {
            (trimmed.to_string(), Theme::accent())
        } else {
            (trimmed.to_string(), Theme::signal_green())
        }
    }

    pub fn sync_am_exclusive_config(&mut self) {
        let is_am_native = self.effective_playing_backend() == PlaybackBackend::AppleMusicNative;
        crate::am_exclusive::sync_config(
            self.settings.am_exclusive_enabled,
            is_am_native,
            self.settings.am_exclusive_hardware_buffer_ms,
            self.settings.am_exclusive_allow_resampling,
        );
        self.am_exclusive_status = crate::am_exclusive::status_snapshot();
        self.last_am_exclusive_rev = crate::am_exclusive::state_rev();
    }

    pub fn am_exclusive_status_summary(&self) -> (String, Color) {
        use crate::am_exclusive::ExclusiveRuntimePhase;
        let st = &self.am_exclusive_status;
        if !self.settings.am_exclusive_enabled {
            return (
                "绕过 Windows 混音器直出音频硬件".to_string(),
                Theme::text_muted(),
            );
        }
        match st.phase {
            ExclusiveRuntimePhase::Active => {
                let fmt = st.format_text.trim();
                let txt = if fmt.is_empty() {
                    if st.external_broker {
                        "独占输出中（AMExclusive）".to_string()
                    } else {
                        "独占输出中".to_string()
                    }
                } else if matches!(
                    st.mode_detail.to_ascii_lowercase().as_str(),
                    "compatible" | "converted" | "resampled" | "requantized" | "resampled-requantized"
                ) {
                    format!("独占输出中 · {fmt}（已转换）")
                } else {
                    format!("独占输出中 · {fmt}")
                };
                (txt, Theme::signal_green())
            }
            ExclusiveRuntimePhase::FailedOff => {
                let msg = if !st.last_error_text.trim().is_empty() {
                    st.last_error_text.clone()
                } else {
                    "独占输出失败，已使用共享模式".to_string()
                };
                (msg, Theme::accent())
            }
            ExclusiveRuntimePhase::DisablePending => {
                ("正在释放设备…".to_string(), Theme::text_muted())
            }
            ExclusiveRuntimePhase::WaitingForAgent => {
                if !st.last_error_text.trim().is_empty() {
                    (st.last_error_text.clone(), Theme::signal_amber())
                } else {
                    (
                        "等待连接 Apple Music".to_string(),
                        Theme::signal_amber(),
                    )
                }
            }
            ExclusiveRuntimePhase::Connecting
            | ExclusiveRuntimePhase::WaitingForStream => {
                if !st.last_error_text.trim().is_empty() {
                    (st.last_error_text.clone(), Theme::signal_amber())
                } else {
                    (
                        "等待播放".to_string(),
                        Theme::signal_amber(),
                    )
                }
            }
            ExclusiveRuntimePhase::Probing
            | ExclusiveRuntimePhase::Initializing
            | ExclusiveRuntimePhase::AlignRetry => (
                "正在启动独占输出…".to_string(),
                Theme::signal_amber(),
            ),
            ExclusiveRuntimePhase::Off => (
                "仅用于 Apple Music 原生".to_string(),
                Theme::text_muted(),
            ),
        }
    }

    pub fn apply_theme_mode(&mut self, mode: AppThemeMode) {
        let prev_light = Theme::is_light();
        self.settings.theme_mode = mode;
        let is_light = mode.resolve_is_light();
        Theme::set_light_mode(is_light);
        self.settings.sync_theme_globals();
        if is_light != prev_light {
            self.fade_whole_window();
        }
        self.backdrop_fp.valid = false;
        self.settled_home_baseline_valid = false;
        if self.wake_hwnd != 0 {
            self.save_settings();
            Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_WINDOW_THEME);
        }
    }

    /// Reads the wheel speed and "Animation effects" of Windows. Returns whether the interface
    /// has to be drawn again.
    pub fn refresh_windows_motion_settings(&mut self) -> bool {
        refresh_wheel_lines();
        let changed = self
            .settings
            .follow_windows_animations(windows_animations_on());
        if changed {
            self.sync_desktop_lyrics();
        }
        changed
    }

    /// Re-evaluates Windows `AppsUseLightTheme` when `theme_mode == AppThemeMode::System`.
    /// Returns `true` when the active effective theme changed.
    pub fn refresh_system_theme(&mut self) -> bool {
        if self.settings.theme_mode != AppThemeMode::System {
            return false;
        }
        let next_light = crate::theme::detect_system_light_theme();
        let prev_light = Theme::is_light();
        Theme::set_light_mode(next_light);
        self.settings.sync_theme_globals();
        if next_light != prev_light {
            self.fade_whole_window();
            self.backdrop_fp.valid = false;
            self.settled_home_baseline_valid = false;
            true
        } else {
            false
        }
    }

    /// Follows a Windows contrast theme being switched on or off. Returns `true` on a change.
    pub fn refresh_system_contrast(&mut self) -> bool {
        let on = crate::theme::detect_system_high_contrast();
        if on == Theme::is_high_contrast() {
            return false;
        }
        Theme::set_high_contrast(on);
        self.settings.sync_theme_globals();
        self.backdrop_fp.valid = false;
        self.settled_home_baseline_valid = false;
        true
    }

    pub fn sync_local_library_watcher_and_lyrics_index(&self) {
        if self.wake_hwnd == 0 {
            return;
        }
        let sources = self.settings.local_sources.clone();
        let lyrics_dirs = self.settings.lyrics_library_dirs.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        local_media::set_device_notify_window(hwnd as isize);
        self.rt.spawn(async move {
            let sources_idx = sources.clone();
            let lyrics_idx = lyrics_dirs.clone();
            let count = tokio::task::spawn_blocking(move || {
                lyrics::refresh_lyrics_library_index(&sources_idx, &lyrics_idx)
            })
            .await
            .unwrap_or(0);
            let _ = tx.send(AsyncMsg::LyricsLibraryIndexed {
                count,
                refetch_playing: false,
            });
            Self::post_ui_wake(hwnd);

            let tx_watch = tx.clone();
            let _ = tokio::task::spawn_blocking(move || {
                local_media::start_or_update_watcher(
                    &sources,
                    &lyrics_dirs,
                    std::sync::Arc::new(move |ev| {
                        let _ = tx_watch.send(AsyncMsg::LocalLibraryWatchTriggered(ev));
                        Self::post_ui_wake(hwnd);
                    }),
                );
            })
            .await;
        });
    }

    /// Has everything that failed while the internet was away loaded again once it is back. The
    /// name lookup can lag a little behind the connection, hence the second look.
    fn watch_internet(&self) {
        let (tx, hwnd, rt) = (self.tx.clone(), self.wake_hwnd, self.rt.handle().clone());
        crate::win_compat::watch_internet(move || {
            let tx = tx.clone();
            rt.spawn(async move {
                for wait_sec in [2, 8] {
                    tokio::time::sleep(std::time::Duration::from_secs(wait_sec)).await;
                    let _ = tx.send(AsyncMsg::BackOnline);
                    Self::post_ui_wake(hwnd);
                }
            });
        });
    }

    /// Loads what is missing. Pages that have content are left alone.
    pub(in crate::app_ui) fn on_back_online(&mut self) {
        self.failed_art.clear();
        let backend = self.settings.playback_backend;
        match backend {
            PlaybackBackend::NetEase if !self.settings.netease_cookie.is_empty() => {
                self.verify_netease_account_async(self.settings.netease_cookie.clone());
            }
            PlaybackBackend::QQMusic
                if !self.qq_account.logged_in && !self.settings.qq_cookie.is_empty() =>
            {
                self.verify_qq_account_async(self.settings.qq_cookie.clone(), false);
            }
            PlaybackBackend::KuGou
                if !self.kugou_account.logged_in && !self.settings.kugou_cookie.is_empty() =>
            {
                self.verify_kugou_account_async(self.settings.kugou_cookie.clone(), false);
            }
            PlaybackBackend::Bilibili
                if !self.bili_account.logged_in && !self.settings.bili_cookie.is_empty() =>
            {
                self.verify_bili_account_async(self.settings.bili_cookie.clone(), false);
            }
            PlaybackBackend::Spotify
                if !self.spotify_account.as_ref().is_some_and(|a| a.logged_in)
                    && (!self.settings.spotify_token.trim().is_empty()
                        || spotify_api::has_saved_session()) =>
            {
                self.verify_spotify_account_async(self.settings.spotify_token.clone(), false);
            }
            _ => {}
        }
        if backend != PlaybackBackend::Local {
            if self.home_albums.is_empty()
                && self.home_playlists.is_empty()
                && self.home_sections.is_empty()
                && !Self::is_counter_active(&self.home_in_flight)
            {
                self.fetch_home_charts();
            }
            if self.sidebar_playlists.is_empty() {
                self.fetch_sidebar_playlists();
            }
        } else if !self.local_scanning && local_media::has_unreached_server() {
            self.start_local_scan(local_media::LocalScan::Folders);
        }
        let page_failed = match &self.route {
            PageRoute::ContainerDetail { .. } => self.detail_error.is_some() && !self.detail_loading,
            PageRoute::Search => self.search_error.is_some() && !self.search_loading,
            PageRoute::Radio => self.radio_shelves.is_empty() && self.radio_cards.is_empty(),
            PageRoute::LibSongs => self.lib_songs.is_empty(),
            route => Self::route_to_lib_key(route)
                .is_some_and(|key| self.lib_cards.get(key).is_none_or(Vec::is_empty)),
        };
        if page_failed && !self.is_showing_loading_skeleton() {
            self.execute_action(UiAction::RefreshCurrentView);
        }
    }

    /// A drive was plugged in. Songs on it may have changed, and nobody watches its folders yet.
    pub fn on_drives_added(&mut self, drive_mask: u32) {
        if !local_media::has_source_on_drives(&self.settings.local_sources, drive_mask) {
            return;
        }
        if self.local_scanning {
            self.local_rescan_queued = true;
        } else {
            self.start_local_scan(local_media::LocalScan::Folders);
        }
        self.sync_local_library_watcher_and_lyrics_index();
    }

    /// Stops watching all folders so that a drive can be ejected, and watches those that are still
    /// there a little later.
    pub fn release_drive(&self) {
        let (tx, hwnd) = (self.tx.clone(), self.wake_hwnd);
        self.rt.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            let _ = tx.send(AsyncMsg::LocalFoldersUnwatched);
            Self::post_ui_wake(hwnd);
        });
    }

    /// Cancels all active background playlist transfer & update download tasks on window exit.
    pub fn abort_background_tasks_on_exit(&mut self) {
        if self.wake_hwnd != 0 {
            self.save_queue_on_exit();
        }
        self.cancel_playlist_transfer();
        self.cancel_update_download();
        self.cancel_am_library_sync(false);
        if let Some(h) = self.sleep_timer_abort.take() {
            h.abort();
        }
        if let Some(mut mon) = self.perf_telemetry_monitor.take() {
            mon.stop();
        }
        local_media::stop_watcher();
        self.ui_layout.stop_watching();
        self.perf_window.shutdown();
        self.lyrics_webview_host.shutdown();
        self.unmount_lyrics_webview();
        crate::plugins::bridge::shutdown_rpc_plugins();
        crate::plugins::companion_gateway::stop();
    }

    pub fn cancel_am_library_sync(&mut self, show_banner: bool) {
        if let Some(flag) = self.am_sync_cancel.take() {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
        if let Some(handle) = self.am_sync_abort.take() {
            handle.abort();
        }
        let was_running = self.am_sync_running;
        self.am_sync_running = false;
        self.am_sync_status_text = None;
        for ent in &mut self.am_pending_sync {
            if ent.status == am_import::AmSyncVerifyStatus::Syncing {
                ent.status = am_import::AmSyncVerifyStatus::PendingLocal;
            }
        }
        if was_running {
            self.save_pending_sync_if_live();
            self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
            self.lib_songs_rev = self.lib_songs_rev.wrapping_add(1);
            self.downloads_rev = self.downloads_rev.wrapping_add(1);
            if show_banner {
                self.am_sync_last_report =
                    Some(("已取消同步".to_string(), false));
                self.set_banner("已取消同步".to_string(), false);
            }
        }
    }

    /// Immediately aborts any in-flight cross-platform playlist transfer orchestrator and all
    /// its spawned 6-way worker tasks (`JoinSet` drop on `AbortHandle::abort()` + `AtomicBool`).
    pub fn cancel_playlist_transfer(&mut self) {
        self.playlist_transfer_gen = self.playlist_transfer_gen.wrapping_add(1);
        if let Some(cancel) = self.playlist_transfer_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        if let Some(handle) = self.playlist_transfer_abort.take() {
            handle.abort();
        }
        if let Some(ref mut tm) = self.transfer_modal {
            tm.running = false;
        }
        self.bg_playlist_transfer = None;
    }

    pub fn is_playlist_transfer_in_flight(&self) -> bool {
        self.playlist_transfer_abort.is_some()
    }

    /// Returns `(progress_0_to_1, accent_color)` whenever a cross-platform playlist transfer
    /// is actively running (either visible in modal or minimized in background).
    pub fn active_playlist_transfer_progress(&self) -> Option<(f32, Color)> {
        let tm = self
            .transfer_modal
            .as_ref()
            .filter(|t| t.running)
            .or_else(|| self.bg_playlist_transfer.as_ref().filter(|t| t.running))?;
        let denom = tm.total.max(1) as f32;
        let num = tm.completed.min(tm.total.max(1)) as f32;
        Some(((num / denom).clamp(0.0, 1.0), tm.target_backend.accent_color()))
    }

    pub fn cancel_update_download(&mut self) {
        if let Some(cancel) = self.update_download_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        if let Some(handle) = self.update_download_abort.take() {
            handle.abort();
        }
        self.update_download_tag = None;
        self.update_download_auto_launch
            .store(false, std::sync::atomic::Ordering::Release);
        if let Some(ref mut m) = self.update_modal {
            m.downloading = false;
        }
    }

    pub fn open_whats_new_modal(&mut self, summary: PostUpdateSummary) {
        let ver = if summary.version.trim().is_empty() {
            APP_VERSION.to_string()
        } else {
            updater::normalize_version(&summary.version)
        };
        let notes_src = if summary.notes.trim().is_empty() {
            updater::embedded_changelog_summary(&ver)
        } else {
            summary.notes
        };
        let sections = updater::parse_structured_changelog(&notes_src);
        self.whats_new_modal = Some(WhatsNewModalState {
            version: ver,
            summary_lines: format_release_notes_preview(&notes_src, 64),
            sections,
            show_history: false,
            version_blocks: Vec::new(),
            scroll_y: 0.0,
            max_scroll_y: 0.0,
        });
    }

    pub fn open_whats_new_history_modal(&mut self) {
        let blocks = updater::embedded_changelog_history_after_041(APP_VERSION);
        let cur_notes = updater::embedded_changelog_summary(APP_VERSION);
        let cur_sections = blocks
            .first()
            .map(|b| b.sections.clone())
            .unwrap_or_else(|| updater::parse_structured_changelog(&cur_notes));
        self.whats_new_modal = Some(WhatsNewModalState {
            version: updater::normalize_version(APP_VERSION),
            summary_lines: format_release_notes_preview(&cur_notes, 64),
            sections: cur_sections,
            show_history: true,
            version_blocks: blocks,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
        });
    }

    /// Processes a completed GitHub release check result (used by both async startup/manual
    /// checks and offline unit tests).
    pub fn handle_update_check_result(
        &mut self,
        release_info: Option<ReleaseUpdateInfo>,
        latest_tag: Option<String>,
        release_url: Option<String>,
        message: String,
        is_newer: bool,
        manual: bool,
    ) {
        self.update_checking = false;
        let _ = latest_tag;
        self.update_status_msg = Some(message);
        self.update_latest_url = if is_newer { release_url } else { None };
        if !is_newer {
            self.latest_release_info = None;
            return;
        }
        let Some(info) = release_info else {
            return;
        };
        self.latest_release_info = Some(info.clone());

        let staged = if self.wake_hwnd != 0 {
            updater::find_staged_installer_for_version(&info.version)
        } else {
            None
        };

        let is_skipped = !manual
            && updater::is_skipped_version(&self.settings.skipped_update_version, &info.tag);

        // Silent background pre-download for next-launch install when enabled!
        if !manual
            && !is_skipped
            && self.settings.auto_download_silent_install
            && staged.is_none()
            && self.wake_hwnd != 0
            && !info.installer_url.is_empty()
        {
            self.start_update_download_async(info.clone(), false);
        }

        if !is_skipped {
            let notes_lines = format_release_notes_preview(&info.notes, 6);
            let status_text = if staged.is_some() {
                Some("已下载就绪，点击「自动更新」立即静默安装".to_string())
            } else {
                None
            };
            self.update_modal = Some(UpdateAvailableModalState {
                info,
                notes_lines,
                downloading: false,
                download_progress: if staged.is_some() { 1.0 } else { 0.0 },
                downloaded_bytes: 0,
                total_bytes: None,
                staged_installer_path: staged,
                error_msg: None,
                status_text,
            });
        }
    }

    pub(in crate::app_ui) fn trigger_update_check_async(&mut self, manual: bool) {
        if self.update_checking || self.wake_hwnd == 0 {
            return;
        }
        self.update_checking = true;
        if manual {
            self.update_status_msg = Some("正在检查 GitHub 最新版本...".to_string());
        }
        let channel = self.settings.update_channel;
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            if !manual {
                tokio::time::sleep(std::time::Duration::from_millis(1400)).await;
            }
            match updater::fetch_latest_release_info_for_channel(channel).await {
                Ok(info) => {
                    let newer = updater::is_newer_version_for_channel(
                        APP_VERSION,
                        updater::BUILD_CHANNEL,
                        updater::BUILD_TIME,
                        &info.tag,
                        &info.version,
                        channel,
                    );
                    let remote_label = if info.tag.eq_ignore_ascii_case("dev") {
                        format!("v{}", info.version)
                    } else {
                        info.tag.clone()
                    };
                    let msg = if newer {
                        format!(
                            "发现新版本 {}（当前 {}）",
                            remote_label,
                            updater::current_display_version()
                        )
                    } else {
                        format!(
                            "已是最新版本（{}，远程 {}）",
                            updater::current_display_version(),
                            remote_label
                        )
                    };
                    let _ = tx.send(AsyncMsg::UpdateCheckResult {
                        latest_tag: Some(info.tag.clone()),
                        release_url: info.release_url.clone(),
                        release_info: Some(info),
                        message: msg,
                        is_newer: newer,
                        manual,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AsyncMsg::UpdateCheckResult {
                        latest_tag: None,
                        release_url: None,
                        release_info: None,
                        message: format!("检查更新失败: {e}"),
                        is_newer: false,
                        manual,
                    });
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn start_update_download_async(&mut self, info: ReleaseUpdateInfo, auto_launch: bool) {
        if self.wake_hwnd == 0 {
            return;
        }
        if self.update_download_abort.is_some()
            && self.update_download_tag.as_deref() == Some(info.tag.as_str())
        {
            if auto_launch {
                self.update_download_auto_launch
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            return;
        }
        self.cancel_update_download();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.update_download_cancel = Some(std::sync::Arc::clone(&cancel));
        self.update_download_tag = Some(info.tag.clone());
        self.update_download_auto_launch
            .store(auto_launch, std::sync::atomic::Ordering::Release);

        let auto_launch_flag = std::sync::Arc::clone(&self.update_download_auto_launch);
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let tag = info.tag.clone();
        let info_clone = info.clone();
        let handle = self.rt.spawn(async move {
            let tx_p = tx.clone();
            let tag_p = tag.clone();
            let mut last_emit = Instant::now() - std::time::Duration::from_secs(1);
            let res = updater::download_installer_for_silent_update(
                &info_clone,
                move |downloaded, total| {
                    let done = total.is_some_and(|t| downloaded >= t);
                    if done || last_emit.elapsed() >= std::time::Duration::from_millis(80) {
                        last_emit = Instant::now();
                        let _ = tx_p.send(AsyncMsg::UpdateDownloadProgress {
                            tag: tag_p.clone(),
                            downloaded,
                            total,
                        });
                        Self::post_ui_wake(hwnd);
                    }
                },
                Some(cancel),
            )
            .await;
            let should_launch = auto_launch_flag.load(std::sync::atomic::Ordering::Acquire);
            let _ = tx.send(AsyncMsg::UpdateDownloadFinished {
                tag,
                info: info_clone,
                auto_launch: should_launch,
                result: res,
            });
            Self::post_ui_wake(hwnd);
        });
        self.update_download_abort = Some(handle.abort_handle());
    }

    /// Returns `true` when the Lyrics page dynamic cover (`lyrics_cover`) should stay actively
    /// decoded & rendered. Unfocused windows KEEP playback active; ONLY minimizing (`IsIconic`),
    /// user motion/reduce-motion settings, or Adaptive Performance Policy Rule B (`disable_lyrics_motion`) pause it.
    pub fn should_play_lyrics_motion_cover(&self) -> bool {
        self.effective_lyrics_motion_enabled()
            && self.can_use_track_motion_artwork()
            && (self.show_lyrics_overlay || self.lyrics_open_spring.value > 0.01)
    }

    #[inline]
    pub fn effective_home_motion_slot_cap(&self) -> usize {
        self.perf_directives
            .home_motion_slot_cap
            .unwrap_or(MAX_VIEWPORT_SLOTS)
            .clamp(1, MAX_VIEWPORT_SLOTS)
    }

    #[inline]
    pub fn effective_home_motion_enabled(&self) -> bool {
        self.settings.motion_artwork_enabled
            && !self.settings.reduce_motion
            && !self.is_window_minimized
            && !self.perf_directives.disable_home_motion
    }

    #[inline]
    pub fn effective_lyrics_motion_enabled(&self) -> bool {
        self.settings.motion_artwork_enabled
            && !self.settings.reduce_motion
            && !self.is_window_minimized
            && !self.perf_directives.disable_lyrics_motion
    }

    #[inline]
    pub fn effective_lyrics_blur_downsample(&self) -> bool {
        self.settings.lyrics_blur_downsample || self.perf_directives.force_lyrics_blur_downsample
    }

    #[inline]
    pub fn is_aggressive_memory_trim_enabled(&self) -> bool {
        self.settings.aggressive_memory_release || self.perf_directives.rule_b_active
    }

    #[inline]
    pub fn note_user_interaction(&mut self) {
        self.last_user_interaction_at = Instant::now();
    }

    /// Deterministic test helper for P1-6: shifts `last_user_interaction_at` backwards by `elapsed`.
    pub fn set_last_user_interaction_elapsed_for_test(&mut self, elapsed: std::time::Duration) {
        let now = Instant::now();
        self.last_user_interaction_at = now.checked_sub(elapsed).unwrap_or(now);
    }

    #[inline]
    pub fn has_pending_heavy_mem_trim(&self) -> bool {
        self.pending_heavy_mem_trim || self.perf_policy_engine.is_heavy_trim_pending()
    }

    #[inline]
    pub fn lightweight_mem_trim_count(&self) -> u64 {
        self.lightweight_mem_trim_count
    }

    #[inline]
    pub fn heavy_mem_trim_count(&self) -> u64 {
        self.heavy_mem_trim_count
    }

    /// P1-6: Zero-stall lightweight cache shrink executed once when Rule B enters active state
    /// (never invokes `SetProcessWorkingSetSize` or `IDXGIDevice3::Trim()` during active playback/scrolling).
    pub fn run_lightweight_memory_trim(&mut self, r: &mut D2DRenderer) {
        r.trim_gpu_caches_lightweight();
        self.motion_art.trim_warm_slots();
        if self.art_attempted_dims.len() > 256 {
            self.art_attempted_dims.clear();
        }
        self.lightweight_mem_trim_count = self.lightweight_mem_trim_count.saturating_add(1);
    }

    /// P1-6: Heavy process working-set + DXGI driver trim — strictly restricted to window minimize,
    /// page route switches, or >=30s of zero user interaction/scrolling.
    pub fn run_aggressive_memory_trim(&mut self, r: &mut D2DRenderer) {
        r.perform_aggressive_memory_trim(self.show_lyrics_overlay);
        self.motion_art.trim_warm_slots();
        r.trim_gpu_memory();
        self.heavy_mem_trim_count = self.heavy_mem_trim_count.saturating_add(1);
    }

    pub fn run_heavy_memory_trim_on_minimize(&mut self, r: &mut D2DRenderer) {
        let _ = self.perf_policy_engine.poll_heavy_trim_due(true);
        self.pending_route_mem_trim = false;
        self.pending_heavy_mem_trim = false;
        self.last_mem_trim_at = Instant::now();
        self.run_aggressive_memory_trim(r);
    }

    #[inline]
    pub(in crate::app_ui) fn has_active_scroll_or_drag(&self) -> bool {
        self.active_drag.is_some()
            || self.page_scroll_is_moving()
            || self.side_scrolls_are_moving()
            || self.shelves.is_animating()
            || self.has_active_queue_popover_scroll()
            || self.has_active_listen_together_scroll()
            || self.bili_video_stage.has_active_scroll()
            || self.lyrics_view.has_active_queue_scroll()
            || self.lyrics_view.animator.user_scroll_offset.abs() > 0.25
            || self.lyrics_view.animator.user_scroll_vel.abs() > 0.5
    }

    #[inline]
    pub fn perf_directives(&self) -> EffectivePerfDirectives {
        self.perf_directives
    }

    #[inline]
    pub fn last_perf_directives(&self) -> EffectivePerfDirectives {
        self.perf_directives
    }

    #[inline]
    pub fn last_perf_telemetry(&self) -> PerfTelemetrySnapshot {
        self.last_perf_telemetry
    }

    #[inline]
    pub fn last_perf_frame_ms(&self) -> f32 {
        self.last_perf_frame_ms
    }

    #[cfg(test)]
    pub fn set_test_playhead_sec(&mut self, sec: f64) {
        self.smtc.position_sec = sec;
        self.playhead_anchor_sec = sec;
        self.playhead_anchor_inst = Instant::now();
    }

    /// Test hook for Hard Gate 1: injects a deterministic telemetry snapshot directly into the
    /// real `AppUi::step_and_render_ex` loop without bypassing the render loop.
    pub fn set_perf_telemetry_override_for_test(&mut self, snap: Option<PerfTelemetrySnapshot>) {
        self.perf_telemetry_override = snap;
    }

    /// P0-3: Pure frame-cost input calculation for `PerfPolicyEngine::tick`.
    /// - Never feeds sleep-containing `dt_sec * 1000.0` at power-saving cadences (`4/8/24/30 Hz`),
    ///   when waking from idle/low-Hz, or across refresh-rate/pacing transitions.
    /// - Uses true measured CPU+GPU single-frame render duration (`last_render_ms`), supplemented
    ///   by VSync frame period deviation ONLY during steady continuous high-refresh (`>= 50 Hz`)
    ///   hardware-VSync animation (`sync_interval > 0` with identical previous cadence and streak >= 2).
    pub fn compute_policy_frame_ms(
        animating: bool,
        target_hz: u32,
        sync_interval: u32,
        prev_animating: bool,
        prev_target_hz: u32,
        prev_sync_interval: u32,
        high_hz_streak: u32,
        last_render_ms: f32,
        dt_sec: f32,
    ) -> f32 {
        if !animating {
            return 0.0;
        }
        let render_ms = if last_render_ms.is_finite() && last_render_ms > 0.0 {
            last_render_ms
        } else {
            0.0
        };
        let steady_high_hz = target_hz >= 50
            && prev_animating
            && prev_target_hz == target_hz
            && high_hz_streak >= 2;
        if steady_high_hz && sync_interval > 0 && prev_sync_interval == sync_interval {
            let dt_ms = if dt_sec.is_finite() && dt_sec > 0.0 {
                dt_sec * 1000.0
            } else {
                0.0
            };
            render_ms.max(dt_ms)
        } else {
            render_ms
        }
    }

    #[inline]
    pub fn is_seek_antibounce_active(&self) -> bool {
        self.seek_antibounce_lock.is_some_and(|(_, t)| {
            t.elapsed() < std::time::Duration::from_millis(UNIFIED_SEEK_ANTIBOUNCE_MS)
        })
    }

    #[inline]
    pub fn seek_antibounce_target(&self) -> Option<f64> {
        self.seek_antibounce_lock.and_then(|(sec, t)| {
            (t.elapsed() < std::time::Duration::from_millis(UNIFIED_SEEK_ANTIBOUNCE_MS))
                .then_some(sec)
        })
    }

    /// Offline deterministic hook to drive `PerfPolicyEngine` and apply directives to `AppUi` / `MotionArtManager`.
    pub fn tick_perf_policy_for_test(
        &mut self,
        dt_sec: f32,
        frame_ms: f32,
        budget_ms: f32,
        telemetry: PerfTelemetrySnapshot,
    ) -> EffectivePerfDirectives {
        self.last_perf_telemetry = telemetry;
        let d = self.perf_policy_engine.tick(
            dt_sec,
            frame_ms,
            budget_ms,
            telemetry,
            &self.settings.perf_policy,
        );
        self.perf_directives = d;
        self.motion_art.set_viewport_slot_cap(d.home_motion_slot_cap);
        if d.request_lightweight_trim || d.request_aggressive_trim {
            self.motion_art.trim_warm_slots();
        }
        d
    }

    /// Steps critically-damped smooth scroll for bottom `queue_popover`, Output Device popover, and Listen Together modal.
    pub fn step_popover_and_modal_scrolls(&mut self, dt: f32) {
        self.queue_scroll_target_y = self
            .queue_scroll_target_y
            .clamp(0.0, self.queue_max_scroll_y);
        self.output_device_scroll_target_y = self
            .output_device_scroll_target_y
            .clamp(0.0, self.output_device_max_scroll_y);
        self.listen_together.modal_scroll_target_y = self
            .listen_together
            .modal_scroll_target_y
            .clamp(0.0, self.listen_together.modal_max_scroll_y);
        if self.settings.reduce_motion {
            self.queue_scroll_y = self.queue_scroll_target_y;
            self.queue_scroll_vel_y = 0.0;
            self.output_device_scroll_y = self.output_device_scroll_target_y;
            self.output_device_scroll_vel_y = 0.0;
            self.listen_together.modal_scroll_y = self.listen_together.modal_scroll_target_y;
            self.listen_together.modal_scroll_vel_y = 0.0;
        } else {
            let omega = self.wheel.omega();
            step_scroll(
                &mut self.queue_scroll_y,
                &mut self.queue_scroll_vel_y,
                self.queue_scroll_target_y,
                dt,
                omega,
            );
            step_scroll(
                &mut self.output_device_scroll_y,
                &mut self.output_device_scroll_vel_y,
                self.output_device_scroll_target_y,
                dt,
                omega,
            );
            step_scroll(
                &mut self.listen_together.modal_scroll_y,
                &mut self.listen_together.modal_scroll_vel_y,
                self.listen_together.modal_scroll_target_y,
                dt,
                omega,
            );
        }
        self.step_wheel_glide(dt);
        if self
            .plugins_ui
            .step_animations(dt, self.settings.reduce_motion)
        {
            self.has_settling_toggle = true;
        }
    }

    /// Sidebar, the left pane of Local Music and the description box of a detail page.
    fn side_scrolls_are_moving(&self) -> bool {
        scroll_is_moving(
            self.sidebar_scroll_y,
            self.sidebar_scroll_vel_y,
            self.sidebar_scroll_target_y,
        ) || scroll_is_moving(
            self.local_master_scroll_y,
            self.local_master_scroll_vel_y,
            self.local_master_scroll_target_y,
        ) || scroll_is_moving(
            self.detail_desc_scroll_y,
            self.detail_desc_scroll_vel_y,
            self.detail_desc_scroll_target_y,
        )
    }

    #[inline]
    pub fn has_active_queue_popover_scroll(&self) -> bool {
        self.show_queue_popover
            && scroll_is_moving(
                self.queue_scroll_y,
                self.queue_scroll_vel_y,
                self.queue_scroll_target_y,
            )
    }

    #[inline]
    pub fn has_active_output_device_popover_scroll(&self) -> bool {
        self.output_device_popover_visible_in_main()
            && scroll_is_moving(
                self.output_device_scroll_y,
                self.output_device_scroll_vel_y,
                self.output_device_scroll_target_y,
            )
    }

    #[inline]
    pub fn has_active_listen_together_scroll(&self) -> bool {
        self.listen_together.modal_open
            && scroll_is_moving(
                self.listen_together.modal_scroll_y,
                self.listen_together.modal_scroll_vel_y,
                self.listen_together.modal_scroll_target_y,
            )
    }

    pub fn set_test_lyrics_motion_url(&mut self, url: Option<String>) {
        self.last_lyrics_motion_url = url;
    }

    pub fn has_active_mini_player_marquee(&self) -> bool {
        if self.settings.reduce_motion || self.show_lyrics_overlay || self.is_window_minimized {
            return false;
        }
        if self.mini_marquee_text_w <= self.mini_marquee_box_w || self.mini_marquee_box_w <= 1.0 {
            return false;
        }
        let elapsed = self.mini_marquee_start.elapsed().as_secs_f32();
        crate::d2d_renderer::eval_marquee_scroll(
            elapsed,
            self.mini_marquee_text_w,
            self.mini_marquee_box_w,
            crate::d2d_renderer::MARQUEE_DEFAULT_SPEED_DIP_S,
            crate::d2d_renderer::MARQUEE_DEFAULT_GAP_DIP,
            crate::d2d_renderer::MARQUEE_DEFAULT_PAUSE_SEC,
        )
        .1
    }

    /// Returns milliseconds until something moves by itself again (when idle): the next marquee
    /// cycle after its 3-second pause, or the next slide of the Bilibili carousel. `lib.rs` can so
    /// sleep at 0% CPU in `GetMessageW` and wake cleanly via a one-shot Win32 timer.
    pub fn marquee_next_wake_ms(&self) -> Option<u32> {
        if self.settings.reduce_motion || self.is_window_minimized {
            return None;
        }
        let marquee = self.marquee_wake_ms();
        match self.bili_carousel_wake_ms() {
            Some(ms) => Some(marquee.map_or(ms, |m| m.min(ms))),
            None => marquee,
        }
    }

    fn marquee_wake_ms(&self) -> Option<u32> {
        if self.show_lyrics_overlay {
            return self
                .lyrics_view
                .marquee_pause_remaining_sec()
                .and_then(|s| (s > 0.0).then(|| ((s * 1000.0).ceil() as u32).clamp(16, 4000)));
        }
        if self.mini_marquee_text_w <= self.mini_marquee_box_w || self.mini_marquee_box_w <= 1.0 {
            return None;
        }
        let elapsed = self.mini_marquee_start.elapsed().as_secs_f32();
        crate::d2d_renderer::eval_marquee_next_wake_sec(
            elapsed,
            self.mini_marquee_text_w,
            self.mini_marquee_box_w,
            crate::d2d_renderer::MARQUEE_DEFAULT_SPEED_DIP_S,
            crate::d2d_renderer::MARQUEE_DEFAULT_GAP_DIP,
            crate::d2d_renderer::MARQUEE_DEFAULT_PAUSE_SEC,
        )
        .and_then(|s| (s > 0.0).then(|| ((s * 1000.0).ceil() as u32).clamp(16, 4000)))
    }

    /// Milliseconds until something at rest wants a frame by itself, for the timer of `lib.rs`.
    pub fn next_idle_wake_ms(&self) -> Option<u32> {
        let banner_ends = self
            .banner_text
            .as_ref()
            .filter(|_| !self.banner_hovered && !self.is_window_minimized)
            .map(|(_, _, shown_at)| {
                let left = self.banner_duration_ms.max(1500) as u128;
                left.saturating_sub(shown_at.elapsed().as_millis()) as u32 + 1
            });
        [self.marquee_next_wake_ms(), self.tooltip.wake_ms(), banner_ends]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn set_test_mini_player_marquee_metrics(
        &mut self,
        title: &str,
        text_w: f32,
        box_w: f32,
        elapsed_sec: f32,
    ) {
        self.mini_marquee_title_key = title.to_string();
        self.mini_marquee_text_w = text_w;
        self.mini_marquee_box_w = box_w;
        let dur = std::time::Duration::from_secs_f32(elapsed_sec.max(0.0));
        self.mini_marquee_start = Instant::now()
            .checked_sub(dur)
            .unwrap_or_else(Instant::now);
    }

    /// Updates active runtime globals immediately and persists `settings_v2.json` atomically to disk
    /// via a coalesced 250ms background debounce (eliminates ~7ms synchronous `FlushFileBuffers` UI
    /// stalls on clicks & volume drags!). Guarded on `wake_hwnd != 0` so unit tests NEVER overwrite
    /// the real user's saved NetEase/QQ/Apple credentials in `%APPDATA%\AMLight\settings_v2.json`!
    pub fn save_settings(&self) {
        am_agent::set_active_storefront(&self.settings.storefront);
        i18n::set_active_language(self.settings.language);
        sync_backend_runtime_globals(&self.settings);
        if self.wake_hwnd == 0 {
            return;
        }
        if let Err(error) = crate::http_client::configure_network_proxies(
            crate::http_client::NetworkProxySettings {
                playback_enabled: self.settings.playback_proxy_enabled,
                playback_url: self.settings.playback_proxy_url.clone(),
                update_enabled: self.settings.update_proxy_enabled,
                update_url: self.settings.update_proxy_url.clone(),
            },
        ) {
            crate::logger::warn("NetworkProxy", &error);
        }
        let gen = self
            .settings_save_gen
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        if let Ok(mut guard) = self.pending_settings_disk.lock() {
            let mut sanitized = self.settings.clone();
            // Never serialize plaintext `sp_dc` cookies (incl. bare `AQ...` tokens) to settings_v2.json
            if Self::is_spotify_cookie_secret(&sanitized.spotify_token) {
                sanitized.spotify_token.clear();
            }
            *guard = Some(sanitized);
        }
        self.settings_dirty
            .store(true, std::sync::atomic::Ordering::Release);
        let gen_arc = std::sync::Arc::clone(&self.settings_save_gen);
        let dirty_arc = std::sync::Arc::clone(&self.settings_dirty);
        let snap_arc = std::sync::Arc::clone(&self.pending_settings_disk);
        self.rt.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            if gen_arc.load(std::sync::atomic::Ordering::Acquire) != gen {
                return;
            }
            let _ = tokio::task::spawn_blocking(move || {
                AppSettings::write_pending(&dirty_arc, &snap_arc, |cfg| {
                    cfg.save_to_paths(&AppSettings::config_paths());
                });
            })
            .await;
        });
    }

    pub(in crate::app_ui) fn apply_network_proxy_settings(&self) -> Result<(), String> {
        let settings = crate::http_client::NetworkProxySettings {
            playback_enabled: self.settings.playback_proxy_enabled,
            playback_url: self.settings.playback_proxy_url.clone(),
            update_enabled: self.settings.update_proxy_enabled,
            update_url: self.settings.update_proxy_url.clone(),
        };
        if self.wake_hwnd == 0 {
            crate::http_client::validate_network_proxies(&settings)
        } else {
            crate::http_client::configure_network_proxies(settings)
        }
    }

    pub(in crate::app_ui) fn settings_have_sidebar_playlist_credentials(
        settings: &AppSettings,
        backend: PlaybackBackend,
    ) -> bool {
        match backend {
            PlaybackBackend::NetEase => {
                settings.netease_uid > 0
                    && netease_api::has_music_u_cookie(&settings.netease_cookie)
            }
            PlaybackBackend::QQMusic => !settings.qq_cookie.trim().is_empty(),
            PlaybackBackend::KuGou => {
                kugou_api::parse_kugou_cookie(&settings.kugou_cookie).has_auth()
            }
            PlaybackBackend::Bilibili => !settings.bili_cookie.trim().is_empty(),
            PlaybackBackend::Spotify => {
                !settings.spotify_token.trim().is_empty() || spotify_api::has_saved_session()
            }
            PlaybackBackend::Local => !settings.local_sources.is_empty(),
            PlaybackBackend::AppleMusicNative => {
                !settings.user_token.trim().is_empty() || runtime_ctx::native_media_token().is_some()
            }
            PlaybackBackend::AppleMusicWeb => {
                runtime_ctx::native_media_token().is_some()
                    || native_am_login::has_stored_native_account()
            }
            PlaybackBackend::CustomSource => false,
            PlaybackBackend::ApplePodcasts => true,
            PlaybackBackend::ExternalSmtc => false,
        }
    }

    pub(in crate::app_ui) fn has_sidebar_playlist_credentials(
        &self,
        backend: PlaybackBackend,
    ) -> bool {
        Self::settings_have_sidebar_playlist_credentials(&self.settings, backend)
    }

    pub(in crate::app_ui) fn restore_sidebar_playlists_from_cache(
        settings: &AppSettings,
        playlist_cache: &PlaylistDiskCache,
        backend: PlaybackBackend,
    ) -> Vec<MediaCardItem> {
        if Self::settings_have_sidebar_playlist_credentials(settings, backend) {
            playlist_cache.sidebar_for(backend)
        } else {
            Vec::new()
        }
    }

    pub(in crate::app_ui) fn bump_sidebar_epoch(&mut self) -> u64 {
        self.sidebar_epoch = self.sidebar_epoch.wrapping_add(1);
        self.sidebar_playlists_refreshing = false;
        self.sidebar_refresh_anim.reset();
        self.detail_refresh_anim.reset();
        self.detail_refresh_target_id = None;
        self.sidebar_epoch
    }

    /// Renders a refresh button's icon using its `Idle -> Spinning -> Checkmark -> Idle` state machine,
    /// rotating `SfIcon::Refresh` smoothly clockwise while refreshing and settling into `SfIcon::Check`
    /// upon completion (respecting `reduce_motion`).
    pub(in crate::app_ui) fn draw_refresh_icon_animated(
        &self,
        r: &D2DRenderer,
        anim: &RefreshBtnAnim,
        icon_rect: RectF,
        idle_color: Color,
        fallback_spinning: bool,
    ) {
        let rm = self.settings.reduce_motion;
        match anim.phase {
            RefreshBtnPhase::Spinning => {
                let angle = if rm { 0.0 } else { anim.angle_rad };
                r.draw_icon_transformed(SfIcon::Refresh, icon_rect, Theme::accent(), angle, 1.0);
            }
            RefreshBtnPhase::Checkmark => {
                let check_col = Theme::signal_green();
                if rm {
                    r.draw_icon(SfIcon::Check, icon_rect, check_col);
                } else {
                    let el = anim.check_elapsed;
                    if el < 0.16 {
                        let t = (el / 0.16).clamp(0.0, 1.0);
                        let ease = pace::settle(t);
                        let scale = 0.76 + 0.24 * ease;
                        let alpha = (t / 0.65).clamp(0.0, 1.0);
                        r.draw_icon_transformed(
                            SfIcon::Check,
                            icon_rect,
                            check_col.with_alpha(check_col.a * alpha),
                            0.0,
                            scale,
                        );
                    } else if el > REFRESH_BTN_CHECK_HOLD_SEC - 0.18 {
                        let t = ((el - (REFRESH_BTN_CHECK_HOLD_SEC - 0.18)) / 0.18).clamp(0.0, 1.0);
                        let check_alpha = 1.0 - t;
                        let check_scale = 1.0 - 0.14 * t;
                        if check_alpha > 0.01 {
                            r.draw_icon_transformed(
                                SfIcon::Check,
                                icon_rect,
                                check_col.with_alpha(check_col.a * check_alpha),
                                0.0,
                                check_scale,
                            );
                        }
                        if t > 0.01 {
                            r.draw_icon(
                                SfIcon::Refresh,
                                icon_rect,
                                idle_color.with_alpha(idle_color.a * t),
                            );
                        }
                    } else {
                        r.draw_icon(SfIcon::Check, icon_rect, check_col);
                    }
                }
            }
            RefreshBtnPhase::Idle => {
                if fallback_spinning {
                    let angle = if rm {
                        0.0
                    } else {
                        (self.spinner_phase * std::f32::consts::TAU) % std::f32::consts::TAU
                    };
                    r.draw_icon_transformed(
                        SfIcon::Refresh,
                        icon_rect,
                        Theme::accent(),
                        angle,
                        1.0,
                    );
                } else {
                    r.draw_icon(SfIcon::Refresh, icon_rect, idle_color);
                }
            }
        }
    }

    /// Synchronously flushes any debounced `settings_v2.json` and `playlist_cache` writes before window exit
    /// so closing the app immediately after changing a setting or signing in NEVER loses data!
    pub fn flush_pending_disk_writes_sync(&self) {
        if self.wake_hwnd == 0 {
            return;
        }
        AppSettings::write_pending(&self.settings_dirty, &self.pending_settings_disk, |cfg| {
            cfg.save_to_paths(&AppSettings::config_paths());
        });
        if let Some(path) = PlaylistDiskCache::cache_path() {
            AppSettings::write_pending(
                &self.playlist_cache_dirty,
                &self.pending_playlist_cache_disk,
                |cache| cache.save_to_path(&path),
            );
        }
        if PENDING_SYNC_DIRTY.swap(false, std::sync::atomic::Ordering::AcqRel) {
            PENDING_SYNC_SAVE_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            let _guard = runtime_ctx::lock_pending_sync_disk("app_ui::flush_pending_sync");
            am_import::save_pending_sync_entries(&self.am_pending_sync);
        }
        if VIRTUAL_PL_DIRTY.swap(false, std::sync::atomic::Ordering::AcqRel) {
            VIRTUAL_PL_SAVE_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            let _guard = runtime_ctx::lock_virtual_pl_disk("app_ui::flush_virtual_playlists");
            am_import::save_virtual_playlists(&self.am_virtual_playlists);
        }
        local_media::save_user_library_blocking();
        if let Some(path) = PlayHistoryDiskStore::cache_path() {
            AppSettings::write_pending(
                &self.play_history_dirty,
                &self.pending_play_history_disk,
                |store| store.save_to_path(&path),
            );
        }
    }

    pub fn fetch_initial_data(&mut self) {
        // Detect official Apple Music desktop account & legacy credentials asynchronously
        // off the UI thread so cold start never blocks on `%LOCALAPPDATA%\...\INetCache` walks!
        if self.wake_hwnd != 0 {
            self.watch_internet();
            let tx_hist = self.tx.clone();
            let hwnd_hist = self.wake_hwnd;
            self.rt.spawn(async move {
                let store = tokio::task::spawn_blocking(PlayHistoryDiskStore::load)
                    .await
                    .unwrap_or_default();
                let _ = tx_hist.send(AsyncMsg::LocalPlayHistoryLoaded(store));
                Self::post_ui_wake(hwnd_hist);
            });
            let need_legacy = !self.has_am_user_token() && !self.settings.token_cleared_by_user;
            let tx_off = self.tx.clone();
            let hwnd_off = self.wake_hwnd;
            self.rt.spawn(async move {
                let (official, legacy_token, legacy_storefront) =
                    tokio::task::spawn_blocking(move || {
                        let off = am_api::detect_official_am_account();
                        let (ltok, lsf) = if need_legacy {
                            let leg = am_api::import_legacy_amlight_credentials();
                            (leg.user_token, leg.storefront)
                        } else {
                            (None, None)
                        };
                        (off, ltok, lsf)
                    })
                    .await
                    .unwrap_or_default();
                let _ = tx_off.send(AsyncMsg::OfficialAccountDetected {
                    official,
                    legacy_token,
                    legacy_storefront,
                    show_banner: false,
                });
                Self::post_ui_wake(hwnd_off);
            });
        }
        self.fetch_home_charts();
        self.refresh_devices_and_prefs(false);
        self.refresh_drm_health_async(false);
        self.refresh_am_auto_add_pending_count_async();
        if self.settings.playback_backend == PlaybackBackend::AppleMusicNative {
            self.refresh_amp_compat_async(false);
        }
        // Always refresh saved NetEase / QQ account info & VIP level on startup regardless of active backend!
        if netease_api::has_music_u_cookie(&self.settings.netease_cookie) {
            self.verify_netease_account_async(self.settings.netease_cookie.clone());
        }
        if !self.settings.qq_cookie.is_empty() {
            self.verify_qq_account_async(self.settings.qq_cookie.clone(), false);
        }
        if kugou_api::parse_kugou_cookie(&self.settings.kugou_cookie).has_auth() {
            self.verify_kugou_account_async(self.settings.kugou_cookie.clone(), false);
        }
        if !self.settings.bili_cookie.is_empty() {
            self.verify_bili_account_async(self.settings.bili_cookie.clone(), false);
        }
        if self.settings.playback_backend == PlaybackBackend::Spotify
            && (!self.settings.spotify_token.trim().is_empty() || spotify_api::has_saved_session())
        {
            self.verify_spotify_account_async(self.settings.spotify_token.clone(), false);
        }
        match self.settings.playback_backend {
            PlaybackBackend::AppleMusicNative | PlaybackBackend::AppleMusicWeb => {
                if self.has_am_user_token() {
                    self.dispatch_background_playlist_sync();
                }
            }
            PlaybackBackend::NetEase => {
                self.fetch_sidebar_playlists();
            }
            PlaybackBackend::QQMusic => {
                self.fetch_sidebar_playlists();
            }
            PlaybackBackend::KuGou => {
                self.fetch_sidebar_playlists();
            }
            PlaybackBackend::Local => {
                self.fetch_sidebar_playlists();
            }
            PlaybackBackend::Bilibili => {
                self.fetch_sidebar_playlists();
            }
            PlaybackBackend::Spotify => {
                self.fetch_sidebar_playlists();
            }
            PlaybackBackend::CustomSource => {
                self.reload_custom_source_registry();
            }
            PlaybackBackend::ApplePodcasts => {
                self.fetch_sidebar_playlists();
            }
            PlaybackBackend::ExternalSmtc => {}
        }
        self.schedule_background_prewarm();
        // Background 2-hour auto-sync ticker (0% idle CPU while sleeping, wakes via PostMessage!)
        let sync_tx = self.tx.clone();
        let sync_hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let mut interval =
                tokio::time::interval(std::time::Duration::from_secs(7200));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval.tick().await; // skip immediate first tick (startup handles it)
            loop {
                interval.tick().await;
                let _ = sync_tx.send(AsyncMsg::PeriodicPlaylistSyncDue);
                Self::post_ui_wake(sync_hwnd);
            }
        });
        // Start calm background playback-state monitor (event-driven wake ONLY when state changes!)
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let mut prev: Option<SmtcState> = None;
            let mut last_active_be = get_active_playing_backend();
            let mut last_reset_seq = SMTC_POLL_RESET_SEQ.load(std::sync::atomic::Ordering::Acquire);
            loop {
                let active_be = get_active_playing_backend();
                let cur_reset_seq = SMTC_POLL_RESET_SEQ.load(std::sync::atomic::Ordering::Acquire);
                if active_be != last_active_be || cur_reset_seq != last_reset_seq {
                    prev = None;
                    last_active_be = active_be;
                    last_reset_seq = cur_reset_seq;
                }
                let browse_be = get_active_playback_backend();
                let sp_running = spotify_player::is_active() || spotify_player::get_status().running;
                let mut status_pushed = false;
                let state = if active_be == PlaybackBackend::Spotify && sp_running {
                    let polled = spotify_player::poll_and_sync_state()
                        .await
                        .unwrap_or_else(|_| spotify_player::get_playback_state());
                    if let Some(ss) = spotify_player::take_status_if_changed() {
                        let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(ss));
                        status_pushed = true;
                    }
                    polled
                } else {
                    if browse_be == PlaybackBackend::Spotify && sp_running {
                        let _ = spotify_player::poll_and_sync_state().await;
                        if let Some(ss) = spotify_player::take_status_if_changed() {
                            let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(ss));
                            status_pushed = true;
                        }
                    }
                    tokio::task::spawn_blocking(unified_playback_snapshot)
                        .await
                        .unwrap_or_default()
                };
                let is_playing = state.status == "Playing";
                crate::plugins::companion_gateway::publish_monitored_state(&state);
                if prev.as_ref() != Some(&state) {
                    let _ = tx.send(AsyncMsg::PlaybackUpdated(state.clone()));
                    prev = Some(state);
                    status_pushed = true;
                }
                if status_pushed {
                    // While playing this comes with every position report.
                    Self::post_wake_message(hwnd, audio_viz::WAKE_DRAIN_ONLY);
                }
                // Sleep deeply (1.4s) when idle/silent so CPU is ~0.00%, 360ms when actively playing!
                let sleep_ms = if is_playing { 360 } else { 1400 };
                tokio::time::sleep(std::time::Duration::from_millis(sleep_ms)).await;
            }
        });
    }

    pub fn update_viz_subscription(&self) {
        // 3-tier WASAPI loopback subscription:
        // - FullVisualizer (2): on Visualizer page (full forensic FFT + TempoTracker + audio sessions).
        // - MiniBars5 (1): playing on browsing pages with 5-bar spectrum icon enabled (ring buffer only, 90x-135x lighter!).
        // - Off (0): paused or Lyrics overlay open (0% CPU Condvar sleep).
        let on_viz = !self.is_window_minimized
            && self.route == PageRoute::Visualizer
            && !self.show_lyrics_overlay;
        let want_icon_fft = !self.is_window_minimized
            && self.settings.live_eq_icon_spectrum
            && !self.settings.reduce_motion
            && self.smtc.status == "Playing"
            && !self.show_lyrics_overlay;
        let lyr_style = self.settings.lyrics_backdrop_style;
        let want_lyrics_audiolink = !self.is_window_minimized
            && self.show_lyrics_overlay
            && lyr_style != LyricsBackdropStyle::Lightweight
            && self.settings.lyrics_backdrop.audio_reactivity
            && !(self.settings.reduce_motion
                || (lyr_style == LyricsBackdropStyle::Blossom
                    && self.settings.lyrics_backdrop.reduce_motion))
            && self.smtc.status == "Playing";
        let mode = if on_viz {
            audio_viz::VizSubMode::FullVisualizer
        } else if want_icon_fft || want_lyrics_audiolink {
            audio_viz::VizSubMode::MiniBars5
        } else {
            audio_viz::VizSubMode::Off
        };
        audio_viz::set_viz_sub_mode(mode);
    }

    pub fn on_window_maximize_toggled(&mut self, going_maximized: bool) {
        self.on_window_maximize_toggled_with_rects(going_maximized, None, None);
    }

    /// Arms a DirectComposition Maximize or RestoreFromMaximize transition using optional
    /// pre/post window rectangles in DIPs. Suppressed automatically during borderless fullscreen.
    pub fn on_window_maximize_toggled_with_rects(
        &mut self,
        going_maximized: bool,
        from_rect: Option<WindowRectDip>,
        to_rect: Option<WindowRectDip>,
    ) {
        self.win_max_going_max = going_maximized;
        if self.is_window_fullscreen {
            self.win_max_trans = 1.0;
            return;
        }
        let kind = if going_maximized {
            WindowTransitionKind::Maximize
        } else {
            WindowTransitionKind::RestoreFromMaximize
        };
        let sample =
            self.window_transition
                .start(kind, from_rect, to_rect, self.settings.reduce_motion);
        self.win_max_trans = if sample.done { 1.0 } else { 0.0 };
    }

    /// Evaluates `WM_SYSCOMMAND(SC_MINIMIZE)` against `reduce_motion`, re-entry bypass, and
    /// DirectComposition availability.
    pub fn handle_syscommand_minimize(
        &mut self,
        bypass_reentry: bool,
        already_minimized_or_hidden: bool,
        dcomp_available: bool,
    ) -> MinimizeCommandDecision {
        let decision = self.window_transition.decide_syscommand_minimize(
            bypass_reentry,
            already_minimized_or_hidden,
            dcomp_available,
            self.settings.reduce_motion,
        );
        self.win_max_trans = self.window_transition.compat_progress();
        decision
    }

    /// Arms a `RestoreFromMinimize` glide-in (`scale 0.90->1.0`, `translate_y +28->0 DIP`,
    /// `opacity 0.0->1.0`), or snaps immediately to identity when `reduce_motion == true`.
    pub fn arm_restore_from_minimize_transition(&mut self) -> WindowTransitionSample {
        let sample = self.window_transition.start(
            WindowTransitionKind::RestoreFromMinimize,
            None,
            None,
            self.settings.reduce_motion,
        );
        self.win_max_trans = self.window_transition.compat_progress();
        sample
    }

    /// Cancels an in-flight or pending deferred `Minimize` glide-out (e.g. user activated,
    /// clicked, restored, toggled fullscreen/minimal, or closed the window during the ~155ms glide).
    pub fn cancel_pending_minimize_transition(&mut self) -> bool {
        let canceled = self.window_transition.cancel_pending_minimize();
        if canceled {
            self.win_max_trans = self.window_transition.compat_progress();
        }
        canceled
    }

    /// Cancels any active window transition and requests DirectComposition reset to identity/1.0.
    pub fn cancel_window_transition(&mut self) -> bool {
        let canceled = self.window_transition.cancel_all();
        if canceled {
            self.win_max_trans = 1.0;
        }
        canceled
    }

    /// Consumes the pending OS `ShowWindow(SW_MINIMIZE)` trigger once the glide-out completes.
    pub fn take_pending_os_minimize(&mut self) -> bool {
        self.window_transition.take_pending_os_minimize()
    }

    /// Marks the deferred `ShowWindow(SW_MINIMIZE)` complete and requests DComp visual reset.
    pub fn finish_os_minimize_commit(&mut self) {
        self.window_transition.finish_os_minimize_commit();
        self.win_max_trans = 1.0;
    }

    pub fn on_key_down(&mut self, vk: u16) -> bool {
        self.note_user_interaction();
        // VK_F5 (0x74): force-refresh current view (bypassing SWR staleness check)
        if vk == 0x74 {
            self.execute_action(UiAction::RefreshCurrentView);
            return true;
        }
        self.on_cover_flow_key(vk)
    }

    pub fn on_cover_flow_key(&mut self, vk: u16) -> bool {
        self.note_user_interaction();
        if self.route == PageRoute::LibAlbums && self.albums_cover_flow {
            let count = self.lib_cards.get("albums").map(|v| v.len()).unwrap_or(0);
            if count == 0 {
                return false;
            }
            let max_i = (count - 1) as i32;
            return match vk {
                0x25 => {
                    self.cover_flow_target = (self.cover_flow_target - 1).clamp(0, max_i);
                    if self.settings.reduce_motion {
                        self.cover_flow_index = self.cover_flow_target as f32;
                    }
                    true
                }
                0x27 => {
                    self.cover_flow_target = (self.cover_flow_target + 1).clamp(0, max_i);
                    if self.settings.reduce_motion {
                        self.cover_flow_index = self.cover_flow_target as f32;
                    }
                    true
                }
                0x0D => {
                    let idx = (self.cover_flow_target.clamp(0, max_i)) as usize;
                    if let Some(item) = self
                        .lib_cards
                        .get("albums")
                        .and_then(|v| v.get(idx))
                        .cloned()
                    {
                        let cx = (self.last_win_w * 0.5).max(320.0);
                        let hero_r = RectF::new(cx - 120.0, 210.0, 240.0, 240.0);
                        self.execute_action(UiAction::OpenContainerFromCard {
                            kind: item.kind,
                            id: item.id,
                            title_hint: item.title,
                            artwork_url: item.artwork_url,
                            motion_video_url: None,
                            card_rect: hero_r,
                            card_radius: 12.0,
                        });
                        return true;
                    }
                    false
                }
                _ => false,
            };
        }
        if self.route == PageRoute::LibPlaylists && self.playlists_cover_flow {
            let items = self.playlist_cover_flow_items();
            let count = items.len();
            if count == 0 {
                return false;
            }
            let max_i = (count - 1) as i32;
            return match vk {
                0x25 => {
                    self.playlists_cover_flow_target =
                        (self.playlists_cover_flow_target - 1).clamp(0, max_i);
                    if self.settings.reduce_motion {
                        self.playlists_cover_flow_index =
                            self.playlists_cover_flow_target as f32;
                    }
                    true
                }
                0x27 => {
                    self.playlists_cover_flow_target =
                        (self.playlists_cover_flow_target + 1).clamp(0, max_i);
                    if self.settings.reduce_motion {
                        self.playlists_cover_flow_index =
                            self.playlists_cover_flow_target as f32;
                    }
                    true
                }
                0x0D => {
                    let idx = (self.playlists_cover_flow_target.clamp(0, max_i)) as usize;
                    if let Some(item) = items.get(idx).cloned() {
                        let cx = (self.last_win_w * 0.5).max(320.0);
                        let hero_r = RectF::new(cx - 120.0, 210.0, 240.0, 240.0);
                        self.execute_action(UiAction::OpenContainerFromCard {
                            kind: item.kind,
                            id: item.id,
                            title_hint: item.title,
                            artwork_url: item.artwork_url,
                            motion_video_url: None,
                            card_rect: hero_r,
                            card_radius: 12.0,
                        });
                        return true;
                    }
                    false
                }
                _ => false,
            };
        }
        false
    }

    /// Snappy hover enter time constant (`45ms`).
    pub(in crate::app_ui) const HOVER_TAU_IN_SEC: f32 = 0.045;
    /// Silky ease-out hover fade time constant (`115ms`).
    pub(in crate::app_ui) const HOVER_TAU_OUT_SEC: f32 = 0.115;
    /// Clean zero snap threshold so settled hover entries prune immediately for 0% idle CPU.
    pub(in crate::app_ui) const HOVER_EPS_ZERO: f32 = 0.004;

    pub(in crate::app_ui) fn eval_hover_alpha(&mut self, key_id: u64, is_hovered: bool) -> f32 {
        if self.settings.reduce_motion {
            if is_hovered {
                self.visited_hover_keys.insert(key_id);
                self.hover_alphas.insert(key_id, 1.0);
                return 1.0;
            } else {
                self.hover_alphas.remove(&key_id);
                return 0.0;
            }
        }
        self.visited_hover_keys.insert(key_id);
        let cur = self.hover_alphas.get(&key_id).copied().unwrap_or(0.0);
        let dt = self.frame_dt.clamp(0.001, 0.05);
        if is_hovered {
            let bands = if self.drawing_sidebar {
                0u8
            } else {
                let (mx, my) = self.mouse_pos;
                let win_h = self.last_win_h.max(320.0);
                let mut b = 0u8;
                if my < 78.0 + 220.0 {
                    b |= HOVER_BAND_TOP;
                }
                if my > (win_h - 106.0 - 220.0).max(0.0) {
                    b |= HOVER_BAND_BOTTOM;
                }
                if mx < self.last_sb_right_x + 260.0 {
                    b |= HOVER_BAND_SIDEBAR_REFL;
                }
                b
            };
            self.hover_backdrop_bands.insert(key_id, bands);
            let next = cur + (1.0 - cur) * (1.0 - (-dt / Self::HOVER_TAU_IN_SEC).exp());
            if next >= 0.996 {
                self.hover_alphas.insert(key_id, 1.0);
                1.0
            } else {
                self.has_settling_hover = true;
                self.hover_alphas.insert(key_id, next);
                next
            }
        } else {
            if cur <= Self::HOVER_EPS_ZERO {
                self.hover_alphas.remove(&key_id);
                self.hover_backdrop_bands.remove(&key_id);
                return 0.0;
            }
            let next = cur * (-dt / Self::HOVER_TAU_OUT_SEC).exp();
            if next < Self::HOVER_EPS_ZERO {
                self.hover_alphas.remove(&key_id);
                self.hover_backdrop_bands.remove(&key_id);
                0.0
            } else {
                self.has_settling_hover = true;
                self.hover_alphas.insert(key_id, next);
                next
            }
        }
    }

    /// Decays any hover entries that were not visited this frame (scrolled offscreen, hidden by
    /// route change, or occluded) using the exact same `HOVER_TAU_OUT_SEC` curve and prunes entries
    /// once they drop below `HOVER_EPS_ZERO` so idle CPU drops immediately to 0%.
    pub(in crate::app_ui) fn decay_unvisited_hover_alphas(&mut self, dt: f32) {
        if self.hover_alphas.is_empty() {
            return;
        }
        if self.settings.reduce_motion {
            let visited = &self.visited_hover_keys;
            let bands = &mut self.hover_backdrop_bands;
            self.hover_alphas.retain(|k, _| {
                let keep = visited.contains(k);
                if !keep {
                    bands.remove(k);
                }
                keep
            });
            return;
        }
        let decay = (-dt.clamp(0.001, 0.05) / Self::HOVER_TAU_OUT_SEC).exp();
        let visited = &self.visited_hover_keys;
        let bands = &mut self.hover_backdrop_bands;
        let mut offscreen_settling = false;
        self.hover_alphas.retain(|k, v| {
            if !visited.contains(k) {
                *v *= decay;
                if *v >= Self::HOVER_EPS_ZERO {
                    offscreen_settling = true;
                    true
                } else {
                    bands.remove(k);
                    false
                }
            } else {
                true
            }
        });
        if offscreen_settling {
            self.has_settling_hover = true;
        }
    }

    #[inline]
    pub fn has_settling_hover(&self) -> bool {
        self.has_settling_hover
    }

    #[inline]
    pub fn active_hover_count(&self) -> usize {
        self.hover_alphas.len()
    }

    #[inline]
    pub fn surface_style(&self) -> UiSurfaceStyle {
        self.settings.effective_surface_style()
    }

    #[inline]
    pub fn glass_off(&self) -> bool {
        self.surface_style() != UiSurfaceStyle::LiquidGlass
    }

    pub fn custom_bg_config(&self) -> CustomBgConfig {
        CustomBgConfig {
            mode: self.settings.custom_bg_mode,
            color_rgb: self.settings.custom_bg_color,
            solid_gradient_enabled: self.settings.custom_bg_gradient_enabled,
            solid_gradient_end_rgb: self.settings.custom_bg_gradient_end_color,
            solid_gradient_mid_rgb: self.settings.custom_bg_gradient_mid_color,
            solid_gradient_angle_deg: self.settings.custom_bg_gradient_angle_deg,
            media_path: self.settings.custom_bg_path.clone(),
            dim: self.settings.custom_bg_dim,
            blur_dip: self.settings.custom_bg_blur,
            fit_mode: self.settings.custom_bg_fit_mode,
            scale: self.settings.custom_bg_scale,
            offset_x: self.settings.custom_bg_offset_x,
            offset_y: self.settings.custom_bg_offset_y,
        }
        .sanitized()
    }

    pub fn attach_dxgi_device_manager(
        &mut self,
        mgr: Option<IMFDXGIDeviceManager>,
        d3d_dev: Option<ID3D11Device>,
    ) {
        self.bili_video_engine
            .set_dxgi_device_manager(mgr.clone(), d3d_dev.clone());
        self.motion_art.set_dxgi_device_manager(mgr, d3d_dev);
    }

    pub fn cadence_stats(&self) -> CadenceStats {
        self.cadence_stats
    }

    pub fn reset_cadence_stats(&mut self) {
        self.cadence_stats = CadenceStats::default();
    }

    pub fn motion_telemetry(&self) -> MotionTelemetry {
        self.motion_art.telemetry_snapshot()
    }

    /// Returns `true` when Apple Music editorial motion cover artwork may be fetched/shown
    /// for the currently playing track (Apple Music backends, or External SMTC with a
    /// verified numeric Apple Music catalog `adam_id` — NEVER for NetEase or QQ Music!).
    pub(in crate::app_ui) fn can_use_track_motion_artwork(&self) -> bool {
        let playing_be = self.effective_playing_backend();
        if playing_be.supports_motion_artwork() {
            return true;
        }
        playing_be == PlaybackBackend::ExternalSmtc
            && self
                .smtc
                .adam_id
                .as_deref()
                .is_some_and(|a| !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()))
    }

    pub fn motion_art_manager(&self) -> &MotionArtManager {
        &self.motion_art
    }

    pub fn visible_home_motion_urls(&self) -> &[String] {
        &self.visible_home_motion_urls
    }

    pub fn visible_home_motion_targets(&self) -> &[(String, u32)] {
        &self.visible_home_motion_targets
    }

    pub fn prefetch_home_motion_targets(&self) -> &[(String, u32)] {
        &self.prefetch_home_motion_targets
    }

    pub fn active_motion_slot_urls(&self) -> Vec<String> {
        self.motion_art.active_slot_urls()
    }

    pub fn motion_crossfade_alpha(&self, url: &str) -> f32 {
        let raw = self.motion_fade_alphas.get(url).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        raw * raw * (3.0 - 2.0 * raw)
    }

    pub fn last_dirty_plan(&self) -> &DirtyFramePlan {
        &self.last_dirty_plan
    }

    pub fn rendered_home_motion_urls(&self) -> &[String] {
        &self.rendered_home_motion_urls
    }

    pub fn rendered_home_motion_cards(&self) -> &[(String, RectF)] {
        &self.rendered_home_motion_cards
    }

    /// Advances a Home motion cover's 180 ms opacity crossfade (`0.0 -> 1.0`) and returns smoothstep alpha.
    pub(in crate::app_ui) fn advance_motion_crossfade(&mut self, url: &str) -> f32 {
        self.visited_motion_fade_urls.insert(url.to_string());
        if self.settings.reduce_motion {
            self.motion_fade_alphas.insert(url.to_string(), 1.0);
            return 1.0;
        }
        let step = (self.frame_dt / 0.18).clamp(0.005, 1.0);
        let next = if let Some(v) = self.motion_fade_alphas.get_mut(url) {
            *v = (*v + step).min(1.0);
            *v
        } else {
            self.motion_fade_alphas.insert(url.to_string(), step);
            step
        };
        if next < 0.995 {
            self.has_settling_motion_fade = true;
        }
        next * next * (3.0 - 2.0 * next)
    }

    /// Advances the Container Detail hero motion cover's 180 ms opacity crossfade (`0.0 -> 1.0`).
    pub(in crate::app_ui) fn advance_detail_motion_crossfade(&mut self, url: &str) -> f32 {
        if self.settings.reduce_motion {
            self.detail_motion_fade = (url.to_string(), 1.0);
            return 1.0;
        }
        let step = (self.frame_dt / 0.18).clamp(0.005, 1.0);
        let next = if self.detail_motion_fade.0 == url {
            self.detail_motion_fade.1 = (self.detail_motion_fade.1 + step).min(1.0);
            self.detail_motion_fade.1
        } else {
            self.detail_motion_fade = (url.to_string(), step);
            step
        };
        if next < 0.995 {
            self.has_settling_motion_fade = true;
        }
        next * next * (3.0 - 2.0 * next)
    }

    #[inline]
    pub(in crate::app_ui) fn hash_shelves_o1<H: std::hash::Hasher>(shelves: &[EditorialShelf], rev: u64, h: &mut H) {
        use std::hash::Hash;
        rev.hash(h);
        shelves.len().hash(h);
        (shelves.as_ptr() as usize).hash(h);
        if let Some(first) = shelves.first() {
            first.title.len().hash(h);
            (first.title.as_ptr() as usize).hash(h);
            first.subtitle.len().hash(h);
            std::mem::discriminant(&first.kind).hash(h);
            first.items.len().hash(h);
            (first.items.as_ptr() as usize).hash(h);
            if let Some(it) = first.items.first() {
                it.id.len().hash(h);
                (it.id.as_ptr() as usize).hash(h);
                it.title.len().hash(h);
                it.motion_video_url.is_some().hash(h);
                it.motion_tall_video_url.is_some().hash(h);
            }
            if let Some(it) = first.items.last() {
                it.id.len().hash(h);
                (it.id.as_ptr() as usize).hash(h);
                it.title.len().hash(h);
            }
        }
        if shelves.len() > 1 {
            if let Some(last) = shelves.last() {
                last.title.len().hash(h);
                (last.title.as_ptr() as usize).hash(h);
                std::mem::discriminant(&last.kind).hash(h);
                last.items.len().hash(h);
                (last.items.as_ptr() as usize).hash(h);
                if let Some(it) = last.items.last() {
                    it.id.len().hash(h);
                    (it.id.as_ptr() as usize).hash(h);
                    it.title.len().hash(h);
                }
            }
        }
    }

    #[inline]
    pub(in crate::app_ui) fn hash_track_meta_o1<H: std::hash::Hasher>(t: &AgentTrackInput, h: &mut H) {
        use std::hash::Hash;
        (t.id.as_ptr() as usize).hash(h);
        t.id.len().hash(h);
        (t.name.as_ptr() as usize).hash(h);
        t.name.len().hash(h);
        t.name.as_bytes().first().copied().hash(h);
        t.name.as_bytes().last().copied().hash(h);
        (t.artist_name.as_ptr() as usize).hash(h);
        t.artist_name.len().hash(h);
        t.artwork_url
            .as_ref()
            .map(|s| (s.as_ptr() as usize, s.len()))
            .hash(h);
    }

    #[inline]
    pub(in crate::app_ui) fn hash_tracks_o1<H: std::hash::Hasher>(
        tracks: &[AgentTrackInput],
        rev: u64,
        scroll_y: f32,
        win_h: f32,
        h: &mut H,
    ) {
        use std::hash::Hash;
        rev.hash(h);
        tracks.len().hash(h);
        (tracks.as_ptr() as usize).hash(h);
        if let Some(first) = tracks.first() {
            Self::hash_track_meta_o1(first, h);
        }
        if tracks.len() > 1 {
            if let Some(last) = tracks.last() {
                Self::hash_track_meta_o1(last, h);
            }
        }
        if !tracks.is_empty() {
            // Bounded visible viewport window (<= 36 rows, strictly O(1) even on 10,000-track playlists,
            // zero full-string SipHash!) so in-place mutations of visible tracks always refresh glass!
            let row_h = Theme::TRACK_ROW_HEIGHT.max(1.0);
            let lo = ((scroll_y - 420.0) / row_h).floor().max(0.0) as usize;
            let raw_hi = (((scroll_y + win_h + 220.0) / row_h).ceil().max(0.0) as usize)
                .min(tracks.len());
            let start = lo.min(tracks.len());
            let end = raw_hi.min(start.saturating_add(36));
            for t in &tracks[start..end] {
                Self::hash_track_meta_o1(t, h);
            }
        }
    }

    #[inline]
    pub(in crate::app_ui) fn hash_card_meta_o1<H: std::hash::Hasher>(c: &MediaCardItem, h: &mut H) {
        use std::hash::Hash;
        (c.id.as_ptr() as usize).hash(h);
        c.id.len().hash(h);
        (c.title.as_ptr() as usize).hash(h);
        c.title.len().hash(h);
        c.artwork_url
            .as_ref()
            .map(|s| (s.as_ptr() as usize, s.len()))
            .hash(h);
    }

    #[inline]
    pub(in crate::app_ui) fn hash_cards_o1<H: std::hash::Hasher>(
        cards: &[MediaCardItem],
        rev: u64,
        scroll_y: f32,
        win_h: f32,
        h: &mut H,
    ) {
        use std::hash::Hash;
        rev.hash(h);
        cards.len().hash(h);
        (cards.as_ptr() as usize).hash(h);
        if let Some(first) = cards.first() {
            Self::hash_card_meta_o1(first, h);
        }
        if cards.len() > 1 {
            if let Some(last) = cards.last() {
                Self::hash_card_meta_o1(last, h);
            }
        }
        if !cards.is_empty() {
            let lo = (((scroll_y - 480.0) / 240.0).floor().max(0.0) as usize * 2)
                .min(cards.len());
            let raw_hi = ((((scroll_y + win_h + 320.0) / 180.0).ceil().max(0.0) as usize) * 5)
                .min(cards.len());
            let end = raw_hi.min(lo.saturating_add(28));
            for c in &cards[lo..end] {
                Self::hash_card_meta_o1(c, h);
            }
        }
    }

    /// Exposes O(1) content revision counters `(home_shelves_rev, detail_data_rev, lib_cards_rev, search_results_rev)`
    /// for performance regression verification.
    pub fn content_revision_snapshot(&self) -> (u64, u64, u64, u64) {
        (
            self.home_shelves_rev,
            self.detail_data_rev,
            self.lib_cards_rev,
            self.search_results_rev,
        )
    }

    /// Fast O(1) pre-draw fingerprint of Home UI state excluding motion video frame sequences,
    /// MiniPlayer playback progress position, and EQ bar amplitudes.
    pub(in crate::app_ui) fn compute_home_settled_scene_fp(
        &self,
        r: &D2DRenderer,
        sb_layout_w: f32,
    ) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut h = DefaultHasher::new();
        r.width_px.hash(&mut h);
        r.height_px.hash(&mut h);
        r.dpi_scale.to_bits().hash(&mut h);
        self.is_window_maximized.hash(&mut h);
        self.is_window_fullscreen.hash(&mut h);
        self.is_window_focused.hash(&mut h);
        self.scroll_y.to_bits().hash(&mut h);
        self.sidebar_scroll_y.to_bits().hash(&mut h);
        ((self.page_scrollbar.activity_t.clamp(0.0, 1.0) * 255.0).round() as u32).hash(&mut h);
        ((self.sidebar_scrollbar.activity_t.clamp(0.0, 1.0) * 255.0).round() as u32).hash(&mut h);
        ((self.page_scrollbar.hover_t.clamp(0.0, 1.0) * 255.0).round() as u32).hash(&mut h);
        sb_layout_w.to_bits().hash(&mut h);
        self.mouse_pos.0.to_bits().hash(&mut h);
        self.mouse_pos.1.to_bits().hash(&mut h);
        self.mouse_down.hash(&mut h);
        self.key_focus.hash_view(&mut h);
        let mut hover_fold = 0u64;
        for (&k, &v) in &self.hover_alphas {
            let bands = self.hover_backdrop_bands.get(&k).copied().unwrap_or(0);
            if (bands & HOVER_BAND_SIDEBAR_REFL) == 0 {
                continue;
            }
            let q = (v.clamp(0.0, 1.0) * 255.0).round() as u64;
            hover_fold ^= k.rotate_left((q & 31) as u32) ^ (q << 40);
        }
        hover_fold.hash(&mut h);
        self.smtc.status.hash(&mut h);
        self.smtc.title.hash(&mut h);
        self.smtc.artist.hash(&mut h);
        self.smtc.artwork_url.hash(&mut h);
        self.smtc.adam_id.hash(&mut h);
        self.smtc.duration_sec.to_bits().hash(&mut h);
        self.smtc.volume.map(f64::to_bits).hash(&mut h);
        self.settings.playback_volume.to_bits().hash(&mut h);
        self.shuffle_on.hash(&mut h);
        self.repeat_on.hash(&mut h);
        self.repeat_mode.to_u8().hash(&mut h);
        self.settings.desktop_lyrics_enabled.hash(&mut h);
        self.settings.desktop_lyrics_locked.hash(&mut h);
        self.settings.desktop_lyrics_above_taskbar.hash(&mut h);
        self.settings.lyrics_backdrop_style.hash(&mut h);
        self.settings.lyrics_backdrop.fingerprint().hash(&mut h);
        self.search_focused.hash(&mut h);
        self.search_query.hash(&mut h);
        self.search_cursor.hash(&mut h);
        self.search_sel_anchor.hash(&mut h);
        self.sidebar_edit_mode.hash(&mut h);
        self.sec_library_open.hash(&mut h);
        self.sec_playlists_open.hash(&mut h);
        self.sec_bili_seasons_open.hash(&mut h);
        self.sec_ne_sub_playlists_open.hash(&mut h);
        self.minimal_sec_bili_seasons_open.hash(&mut h);
        self.minimal_sec_ne_sub_playlists_open.hash(&mut h);
        self.sidebar_playlists.len().hash(&mut h);
        self.settings.hidden_sidebar_keys.hash(&mut h);
        self.settings.liquid_glass_enabled.hash(&mut h);
        self.surface_style().as_u8().hash(&mut h);
        (self.settings.frosted_glass_opacity * 100.0).round().to_bits().hash(&mut h);
        (self.settings.frosted_glass_resolution * 100.0).round().to_bits().hash(&mut h);
        self.settings.frosted_glass_border_light_in_dark.hash(&mut h);
        self.settings.frosted_glass_border_light_in_light.hash(&mut h);
        self.settings.liquid_glass_style.as_u8().hash(&mut h);
        (self.settings.liquid_glass_refraction * 100.0).round().to_bits().hash(&mut h);
        (self.settings.liquid_glass_dispersion * 100.0).round().to_bits().hash(&mut h);
        (self.settings.liquid_glass_opacity * 100.0).round().to_bits().hash(&mut h);
        (self.settings.liquid_glass_blur * 100.0).round().to_bits().hash(&mut h);
        self.settings.liquid_glass_scatter.hash(&mut h);
        self.settings.custom_accent_rgb.hash(&mut h);
        self.settings.custom_theme_dark.hash(&mut h);
        self.settings.custom_theme_light.hash(&mut h);
        self.settings.liquid_glass_tint_rgb.hash(&mut h);
        (self.settings.liquid_glass_tint_alpha * 100.0).round().to_bits().hash(&mut h);
        self.custom_bg_config().fingerprint().hash(&mut h);
        ((r.glass_refraction_blend().clamp(0.0, 1.0) * 255.0).round() as u32).hash(&mut h);
        self.settings.reduce_transparency.hash(&mut h);
        self.settings.reduce_motion.hash(&mut h);
        self.settings.motion_artwork_enabled.hash(&mut h);
        self.settings.live_eq_icon_spectrum.hash(&mut h);
        self.settings.window_corner_radius.to_bits().hash(&mut h);
        self.settings.language.hash(&mut h);
        Theme::is_light().hash(&mut h);
        backend_to_u8(self.settings.playback_backend).hash(&mut h);
        self.settings.bili_ui_mode.hash(&mut h);
        self.settings.bili_video_aspect_mode.hash(&mut h);
        self.settings.bili_danmaku_opacity.to_bits().hash(&mut h);
        self.settings.bili_danmaku_font_scale.to_bits().hash(&mut h);
        self.settings.bili_danmaku_area.to_bits().hash(&mut h);
        self.settings.bili_danmaku_speed.to_bits().hash(&mut h);
        self.settings.bili_danmaku_max_visible.hash(&mut h);
        backend_to_u8(self.effective_playing_backend()).hash(&mut h);
        self.am_auto_add_pending_count.hash(&mut h);
        self.local_am_upload_running.hash(&mut h);
        self.pending_am_sync_count().hash(&mut h);
        self.am_virtual_playlists.len().hash(&mut h);
        self.am_sync_running.hash(&mut h);
        self.nav_history.is_empty().hash(&mut h);
        self.listen_together.in_room.hash(&mut h);
        self.listen_together.room_id.hash(&mut h);
        self.listen_together.users.len().hash(&mut h);
        self.playback_mismatch_unread_count.hash(&mut h);
        for c in &self.lyrics_view.smooth_palette[..2] {
            c.r.to_bits().hash(&mut h);
            c.g.to_bits().hash(&mut h);
            c.b.to_bits().hash(&mut h);
        }
        Self::hash_shelves_o1(&self.home_shelves, self.home_shelves_rev, &mut h);
        self.expanded_shelves_rev.hash(&mut h);
        self.shelves.fingerprint().hash(&mut h);
        self.home_sections.len().hash(&mut h);
        let sp_guest_cta_fp = self.settings.playback_backend == PlaybackBackend::Spotify
            && !self.spotify_account.as_ref().is_some_and(|a| a.logged_in)
            && !self.spotify_status.logged_in
            && self.settings.spotify_token.trim().is_empty()
            && !spotify_api::has_saved_session();
        sp_guest_cta_fp.hash(&mut h);
        self.home_fallback_rev.hash(&mut h);
        self.home_playlists.len().hash(&mut h);
        self.home_albums.len().hash(&mut h);
        self.home_songs.len().hash(&mut h);
        h.finish()
    }

    pub(in crate::app_ui) fn compute_backdrop_dirty_mask(
        &mut self,
        r: &D2DRenderer,
        sb_layout_w: f32,
        trans_dy: f32,
        max_trans_active: bool,
        lyr_open_t: f32,
        top_bar_solid_bg_active: bool,
    ) -> u32 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let dynamic_dirty = r.has_active_artwork_fade()
            || !self.pending_art_uploads.is_empty()
            || !self.pending_art_bytes.is_empty()
            || self.art_fading_until.is_some_and(|t| Instant::now() < t)
            || (!self.settings.reduce_motion && self.is_showing_loading_skeleton())
            || self.shelves.is_revealing()
            || self.playlist_diff_anim.is_some()
            || self.cover_launch_anim.is_some()
            || self.cover_return_anim.is_some()
            || self.has_active_album_bg_motion()
            || self.has_active_custom_bg_animation
            || (self.route == PageRoute::Settings && self.settings_nav.is_animating())
            || self.library_page_anim_active()
            || self.route == PageRoute::Visualizer
            || lyr_open_t > 0.004
            || max_trans_active;

        if dynamic_dirty {
            self.backdrop_fp.valid = false;
            return BACKDROP_DIRTY_ALL;
        }

        let mut rh = DefaultHasher::new();
        std::mem::discriminant(&self.route).hash(&mut rh);
        Theme::is_light().hash(&mut rh);
        match &self.route {
            PageRoute::ContainerDetail {
                id,
                kind,
                title_hint,
            } => {
                id.hash(&mut rh);
                kind.hash(&mut rh);
                title_hint.hash(&mut rh);
                self.artist_release_tab.hash(&mut rh);
                self.detail_sort_mode.hash(&mut rh);
                self.detail_desc_scroll_y.to_bits().hash(&mut rh);
                self.detail_ui.hash_view(&mut rh);
            }
            PageRoute::Search => {
                self.search_query.hash(&mut rh);
                self.search_completed_query.hash(&mut rh);
                self.search_filter.hash(&mut rh);
                self.last_search_typed.is_some().hash(&mut rh);
            }
            PageRoute::LocalMusic => {
                self.local_music_subtab.hash(&mut rh);
                self.local_filter_query.hash(&mut rh);
                self.local_filter_focused.hash(&mut rh);
                self.field_edit.hash_view(&mut rh);
                self.local_sources_panel_open.hash(&mut rh);
                self.local_selected_artist_key.hash(&mut rh);
                self.local_selected_album_key.hash(&mut rh);
                self.local_selected_folder_key.hash(&mut rh);
                self.local_master_scroll_y.to_bits().hash(&mut rh);
                self.local_more_menu_open.hash(&mut rh);
                self.local_more_menu_first.hash(&mut rh);
                self.local_sort_mode.hash(&mut rh);
                self.local_batch.active.hash(&mut rh);
                self.local_batch.selected_ids.len().hash(&mut rh);
                self.local_batch.playlist_menu_open.hash(&mut rh);
                self.local_anim.batch_t.to_bits().hash(&mut rh);
                self.local_anim.tab_pill_x.to_bits().hash(&mut rh);
                self.local_anim.tab_pill_w.to_bits().hash(&mut rh);
                self.local_anim.sort_reveal_t.to_bits().hash(&mut rh);
                self.local_anim.more_popover_t.to_bits().hash(&mut rh);
                self.local_anim.playlist_popover_t.to_bits().hash(&mut rh);
                self.local_anim.search_focus_t.to_bits().hash(&mut rh);
                self.local_anim.search_w.to_bits().hash(&mut rh);
                self.local_folder_modal.is_some().hash(&mut rh);
            }
            PageRoute::Home if self.is_bili_video_mode() => {
                self.bili_home.active_tab.hash(&mut rh);
                self.bili_home.feed_items.len().hash(&mut rh);
                self.bili_home.carousel_idx.hash(&mut rh);
                self.bili_home.motion_seq.hash(&mut rh);
                self.bili_home.feed_loading.hash(&mut rh);
                self.bili_social.unread.total().hash(&mut rh);
            }
            PageRoute::BiliDynamic => {
                self.bili_social.dyn_filter.hash(&mut rh);
                self.bili_social.dyn_selected_mid.hash(&mut rh);
                self.bili_home.motion_seq.hash(&mut rh);
                self.bili_social.dyn_items.len().hash(&mut rh);
                self.bili_social.dyn_loading.hash(&mut rh);
            }
            PageRoute::BiliMessages => {
                self.bili_social.msg_tab.hash(&mut rh);
                self.bili_home.motion_seq.hash(&mut rh);
                self.bili_social.msg_items.len().hash(&mut rh);
                self.bili_social.msg_loading.hash(&mut rh);
                self.bili_social.unread.total().hash(&mut rh);
            }
            PageRoute::BiliFavorites => {
                self.bili_social.fav_selected_id.hash(&mut rh);
                self.bili_home.motion_seq.hash(&mut rh);
                self.bili_social.fav_folders.len().hash(&mut rh);
                self.bili_social.fav_tracks.len().hash(&mut rh);
                self.bili_social.fav_loading.hash(&mut rh);
                self.bili_social.fav_next_page.hash(&mut rh);
            }
            PageRoute::LibAlbums => {
                self.albums_cover_flow.hash(&mut rh);
                self.cover_flow_index.to_bits().hash(&mut rh);
            }
            PageRoute::LibPlaylists => {
                self.playlists_cover_flow.hash(&mut rh);
                self.playlists_cover_flow_index.to_bits().hash(&mut rh);
            }
            _ => {}
        }
        self.detail_loading.hash(&mut rh);
        self.search_loading.hash(&mut rh);
        top_bar_solid_bg_active.hash(&mut rh);
        let route_hash = rh.finish();

        let win_h = r.logical_height();
        let scroll_y = self.scroll_y;
        let mut ch = DefaultHasher::new();
        let sp_has_auth = !self.settings.spotify_token.trim().is_empty()
            || spotify_api::has_saved_session();
        let sp_guest_cta = self.settings.playback_backend == PlaybackBackend::Spotify
            && !self.spotify_account.as_ref().is_some_and(|a| a.logged_in)
            && !self.spotify_status.logged_in
            && !sp_has_auth;
        match &self.route {
            PageRoute::Home if self.is_bili_video_mode() => {
                self.bili_account.logged_in.hash(&mut ch);
                self.bili_home.active_tab.hash(&mut ch);
                self.bili_home.feed_items.len().hash(&mut ch);
                self.bili_home.carousel_idx.hash(&mut ch);
                self.bili_home.feed_loading.hash(&mut ch);
                self.bili_home.feed_error.hash(&mut ch);
                self.bili_social.unread.total().hash(&mut ch);
                self.home_shelves_rev.hash(&mut ch);
                self.home_sections.len().hash(&mut ch);
            }
            PageRoute::Home => {
                sp_guest_cta.hash(&mut ch);
                self.expanded_shelves_rev.hash(&mut ch);
                if !self.home_sections.is_empty() {
                    self.home_shelves_rev.hash(&mut ch);
                    self.home_sections.len().hash(&mut ch);
                } else if !self.home_shelves.is_empty() {
                    Self::hash_shelves_o1(&self.home_shelves, self.home_shelves_rev, &mut ch);
                } else {
                    Self::is_counter_active(&self.home_in_flight).hash(&mut ch);
                    Self::hash_cards_o1(&self.home_playlists, self.home_fallback_rev, scroll_y, win_h, &mut ch);
                    Self::hash_cards_o1(&self.home_albums, self.home_fallback_rev, scroll_y, win_h, &mut ch);
                    Self::hash_tracks_o1(&self.home_songs, self.home_fallback_rev, scroll_y, win_h, &mut ch);
                }
            }
            PageRoute::Browse => {
                sp_guest_cta.hash(&mut ch);
                self.browse_category_filter.hash(&mut ch);
                self.expanded_shelves_rev.hash(&mut ch);
                if !self.browse_sections.is_empty() {
                    self.browse_shelves_rev.hash(&mut ch);
                    self.browse_sections.len().hash(&mut ch);
                } else if !self.browse_shelves.is_empty() {
                    Self::hash_shelves_o1(&self.browse_shelves, self.browse_shelves_rev, &mut ch);
                } else if !self.home_sections.is_empty() {
                    self.home_shelves_rev.hash(&mut ch);
                    self.home_sections.len().hash(&mut ch);
                } else if !self.home_shelves.is_empty() {
                    Self::hash_shelves_o1(&self.home_shelves, self.home_shelves_rev, &mut ch);
                } else {
                    (Self::is_counter_active(&self.browse_in_flight)
                        || Self::is_counter_active(&self.home_in_flight))
                    .hash(&mut ch);
                    Self::hash_cards_o1(&self.home_playlists, self.home_fallback_rev, scroll_y, win_h, &mut ch);
                    Self::hash_cards_o1(&self.home_albums, self.home_fallback_rev, scroll_y, win_h, &mut ch);
                    Self::hash_tracks_o1(&self.home_songs, self.home_fallback_rev, scroll_y, win_h, &mut ch);
                }
            }
            PageRoute::Radio => {
                if !self.radio_shelves.is_empty() {
                    Self::hash_shelves_o1(&self.radio_shelves, self.radio_shelves_rev, &mut ch);
                } else {
                    Self::is_counter_active(&self.radio_in_flight).hash(&mut ch);
                    Self::hash_cards_o1(&self.radio_cards, self.radio_cards_rev, scroll_y, win_h, &mut ch);
                }
            }
            PageRoute::ContainerDetail { .. } => {
                self.detail_data_rev.hash(&mut ch);
                self.artist_release_tab.hash(&mut ch);
                self.detail_sort_mode.hash(&mut ch);
                self.detail_desc_scroll_y.to_bits().hash(&mut ch);
                self.detail_ui.hash_view(&mut ch);
                if self.detail_loading {
                    self.pending_detail_id.hash(&mut ch);
                    self.pending_detail_title.hash(&mut ch);
                    self.pending_detail_artwork.hash(&mut ch);
                    self.pending_detail_motion_url.hash(&mut ch);
                } else if let Some(ref d) = self.detail_data {
                    d.id.hash(&mut ch);
                    d.kind.hash(&mut ch);
                    d.title.len().hash(&mut ch);
                    d.artwork_url.as_ref().map(|s| s.len()).hash(&mut ch);
                    d.motion_video_url.as_ref().map(|s| s.len()).hash(&mut ch);
                    Self::hash_tracks_o1(&d.tracks, self.detail_data_rev, scroll_y, win_h, &mut ch);
                    Self::hash_cards_o1(&d.related_albums, self.detail_data_rev, scroll_y, win_h, &mut ch);
                    d.release_sections.len().hash(&mut ch);
                    for sec in &d.release_sections {
                        sec.key.hash(&mut ch);
                        sec.title.len().hash(&mut ch);
                        Self::hash_cards_o1(&sec.items, self.detail_data_rev, scroll_y, win_h, &mut ch);
                    }
                }
            }
            PageRoute::Search => {
                self.search_results_rev.hash(&mut ch);
                self.search_error.hash(&mut ch);
                self.search_recent_queries.len().hash(&mut ch);
                Self::hash_tracks_o1(&self.search_local_songs, self.search_results_rev, scroll_y, win_h, &mut ch);
                Self::hash_cards_o1(&self.search_local_cards, self.search_results_rev, scroll_y, win_h, &mut ch);
                Self::hash_tracks_o1(&self.search_songs, self.search_results_rev, scroll_y, win_h, &mut ch);
                Self::hash_cards_o1(&self.search_albums, self.search_results_rev, scroll_y, win_h, &mut ch);
                Self::hash_cards_o1(&self.search_playlists, self.search_results_rev, scroll_y, win_h, &mut ch);
                Self::hash_cards_o1(&self.search_artists, self.search_results_rev, scroll_y, win_h, &mut ch);
            }
            PageRoute::LibSongs => {
                self.netease_account.logged_in.hash(&mut ch);
                self.qq_account.logged_in.hash(&mut ch);
                self.kugou_account.logged_in.hash(&mut ch);
                self.bili_account.logged_in.hash(&mut ch);
                self.settings.local_sources.len().hash(&mut ch);
                sp_has_auth.hash(&mut ch);
                self.spotify_account
                    .as_ref()
                    .is_some_and(|a| a.logged_in)
                    .hash(&mut ch);
                self.spotify_status.logged_in.hash(&mut ch);
                self.settings.user_token.is_empty().hash(&mut ch);
                self.lib_in_flight
                    .get("songs")
                    .is_some_and(|c| Self::is_counter_active(c))
                    .hash(&mut ch);
                Self::hash_tracks_o1(&self.lib_songs, self.lib_songs_rev, scroll_y, win_h, &mut ch);
            }
            PageRoute::LocalMusic => {
                self.local_lib_rev.hash(&mut ch);
                self.local_scanning.hash(&mut ch);
                self.local_cover_match_running.hash(&mut ch);
                self.local_viewport_cover_inflight.hash(&mut ch);
                self.local_music_subtab.hash(&mut ch);
                self.local_filter_query.hash(&mut ch);
                self.local_filter_focused.hash(&mut ch);
                self.field_edit.hash_view(&mut ch);
                self.local_lyrics_indexed_count.hash(&mut ch);
                self.local_sources_panel_open.hash(&mut ch);
                self.local_selected_artist_key.hash(&mut ch);
                self.local_selected_album_key.hash(&mut ch);
                self.local_selected_folder_key.hash(&mut ch);
                self.local_master_scroll_y.to_bits().hash(&mut ch);
                self.local_more_menu_open.hash(&mut ch);
                self.local_more_menu_first.hash(&mut ch);
                self.local_sort_mode.hash(&mut ch);
                self.local_batch.active.hash(&mut ch);
                self.local_batch.selected_ids.len().hash(&mut ch);
                self.local_batch.playlist_menu_open.hash(&mut ch);
                for id in &self.local_batch.selected_ids {
                    id.hash(&mut ch);
                }
                self.local_anim.batch_t.to_bits().hash(&mut ch);
                self.local_anim.tab_pill_x.to_bits().hash(&mut ch);
                self.local_anim.tab_pill_w.to_bits().hash(&mut ch);
                self.local_anim.sort_reveal_t.to_bits().hash(&mut ch);
                self.local_anim.more_popover_t.to_bits().hash(&mut ch);
                self.local_anim.playlist_popover_t.to_bits().hash(&mut ch);
                self.local_anim.search_focus_t.to_bits().hash(&mut ch);
                self.local_anim.search_w.to_bits().hash(&mut ch);
                self.local_track_file_sizes.len().hash(&mut ch);
                self.local_track_folder_paths.len().hash(&mut ch);
                if let Some(ref fm) = self.local_folder_modal {
                    fm.entries.len().hash(&mut ch);
                    fm.scroll_y.to_bits().hash(&mut ch);
                    for e in &fm.entries {
                        e.checked.hash(&mut ch);
                    }
                }
                self.settings.local_sources.len().hash(&mut ch);
                self.settings.lyrics_library_dirs.len().hash(&mut ch);
                Self::hash_tracks_o1(
                    &self.local_songs,
                    self.local_lib_rev,
                    scroll_y,
                    win_h,
                    &mut ch,
                );
                Self::hash_cards_o1(
                    &self.local_albums,
                    self.local_lib_rev,
                    scroll_y,
                    win_h,
                    &mut ch,
                );
                Self::hash_cards_o1(
                    &self.local_artists,
                    self.local_lib_rev,
                    scroll_y,
                    win_h,
                    &mut ch,
                );
                Self::hash_cards_o1(
                    &self.local_folders,
                    self.local_lib_rev,
                    scroll_y,
                    win_h,
                    &mut ch,
                );
                Self::hash_cards_o1(
                    &self.local_playlists,
                    self.local_lib_rev,
                    scroll_y,
                    win_h,
                    &mut ch,
                );
            }
            PageRoute::LibDownloads => {
                self.downloads_rev.hash(&mut ch);
                self.downloads_paused.hash(&mut ch);
                self.downloads_info.folder_exists.hash(&mut ch);
                self.downloads_info.total_bytes.hash(&mut ch);
                self.downloads_info.complete_count.hash(&mut ch);
                self.downloads_info.partial_count.hash(&mut ch);
                let items = &self.downloads_info.items;
                items.len().hash(&mut ch);
                (items.as_ptr() as usize).hash(&mut ch);
                if !items.is_empty() {
                    let row_h = Theme::TRACK_ROW_HEIGHT.max(1.0);
                    let lo = ((scroll_y - 420.0) / row_h).floor().max(0.0) as usize;
                    let raw_hi = (((scroll_y + win_h + 220.0) / row_h).ceil().max(0.0) as usize)
                        .min(items.len());
                    let start = lo.min(items.len());
                    let end = raw_hi.min(start.saturating_add(36));
                    for it in &items[start..end] {
                        (it.title.as_ptr() as usize).hash(&mut ch);
                        it.title.len().hash(&mut ch);
                        it.size_bytes.hash(&mut ch);
                        it.complete.hash(&mut ch);
                    }
                }
            }
            PageRoute::LibRecent => {
                self.settings.user_token.is_empty().hash(&mut ch);
                self.netease_account.logged_in.hash(&mut ch);
                self.qq_account.logged_in.hash(&mut ch);
                self.kugou_account.logged_in.hash(&mut ch);
                self.bili_account.logged_in.hash(&mut ch);
                self.settings.local_sources.len().hash(&mut ch);
                sp_has_auth.hash(&mut ch);
                self.spotify_account
                    .as_ref()
                    .is_some_and(|a| a.logged_in)
                    .hash(&mut ch);
                self.spotify_status.logged_in.hash(&mut ch);
                self.active_history_tab.hash(&mut ch);
                self.recent_history_rev.hash(&mut ch);
                self.lib_in_flight
                    .get("recent")
                    .is_some_and(|c| Self::is_counter_active(c))
                    .hash(&mut ch);
                if let Some(cards) = self.lib_cards.get("recent") {
                    Self::hash_cards_o1(cards, self.lib_cards_rev, scroll_y, win_h, &mut ch);
                }
            }
            PageRoute::LibAlbums
            | PageRoute::LibArtists
            | PageRoute::LibPlaylists
            | PageRoute::LibForYou => {
                self.settings.user_token.is_empty().hash(&mut ch);
                self.netease_account.logged_in.hash(&mut ch);
                self.qq_account.logged_in.hash(&mut ch);
                self.kugou_account.logged_in.hash(&mut ch);
                self.bili_account.logged_in.hash(&mut ch);
                self.settings.local_sources.len().hash(&mut ch);
                sp_has_auth.hash(&mut ch);
                self.spotify_account
                    .as_ref()
                    .is_some_and(|a| a.logged_in)
                    .hash(&mut ch);
                self.spotify_status.logged_in.hash(&mut ch);
                if let Some(rkey) = Self::route_to_lib_key(&self.route) {
                    self.lib_in_flight
                        .get(rkey)
                        .is_some_and(|c| Self::is_counter_active(c))
                        .hash(&mut ch);
                    if let Some(cards) = self.lib_cards.get(rkey) {
                        Self::hash_cards_o1(cards, self.lib_cards_rev, scroll_y, win_h, &mut ch);
                    }
                }
            }
            PageRoute::Settings => {
                self.settings.liquid_glass_enabled.hash(&mut ch);
                self.surface_style().as_u8().hash(&mut ch);
                (self.settings.frosted_glass_opacity * 100.0).round().to_bits().hash(&mut ch);
                (self.settings.frosted_glass_resolution * 100.0).round().to_bits().hash(&mut ch);
                self.settings.frosted_glass_border_light_in_dark.hash(&mut ch);
                self.settings.frosted_glass_border_light_in_light.hash(&mut ch);
                self.settings.liquid_glass_style.as_u8().hash(&mut ch);
                (self.settings.liquid_glass_refraction * 100.0).round().to_bits().hash(&mut ch);
                (self.settings.liquid_glass_dispersion * 100.0).round().to_bits().hash(&mut ch);
                (self.settings.liquid_glass_opacity * 100.0).round().to_bits().hash(&mut ch);
                (self.settings.liquid_glass_blur * 100.0).round().to_bits().hash(&mut ch);
                self.settings.liquid_glass_scatter.hash(&mut ch);
                self.settings.custom_accent_rgb.hash(&mut ch);
                self.settings.custom_theme_dark.hash(&mut ch);
                self.settings.bili_video_hw_accel.hash(&mut ch);
                self.settings.bili_video_codec_pref.hash(&mut ch);
                self.settings.bili_video_max_height.hash(&mut ch);
                self.settings.custom_theme_light.hash(&mut ch);
                self.active_theme_role.hash(&mut ch);
                std::mem::discriminant(&self.active_custom_bg_stop).hash(&mut ch);
                self.settings.liquid_glass_tint_rgb.hash(&mut ch);
                (self.settings.liquid_glass_tint_alpha * 100.0).round().to_bits().hash(&mut ch);
                self.accent_rgb_expanded.hash(&mut ch);
                self.glass_tint_rgb_expanded.hash(&mut ch);
                self.dl_sung_rgb_expanded.hash(&mut ch);
                self.dl_unsung_rgb_expanded.hash(&mut ch);
                self.settings.desktop_lyrics_above_taskbar.hash(&mut ch);
                self.settings.desktop_lyrics_float_enabled.hash(&mut ch);
                self.settings.desktop_lyrics_glow_enabled.hash(&mut ch);
                (self.settings.desktop_lyrics_glow_intensity * 100.0)
                    .round()
                    .to_bits()
                    .hash(&mut ch);
                self.settings.desktop_lyrics_multi_vocal_enabled.hash(&mut ch);
                self.settings.desktop_lyrics_single_line.hash(&mut ch);
                self.settings.desktop_lyrics_align.hash(&mut ch);
                self.settings.desktop_lyrics_font_weight.hash(&mut ch);
                (self.settings.desktop_lyrics_opacity * 100.0)
                    .round()
                    .to_bits()
                    .hash(&mut ch);
                self.settings.desktop_lyrics_show_translation.hash(&mut ch);
                self.settings.desktop_lyrics_outline_enabled.hash(&mut ch);
                self.settings.desktop_lyrics_line_transition.hash(&mut ch);
                self.settings.desktop_lyrics_sung_color.hash(&mut ch);
                self.settings.desktop_lyrics_unsung_color.hash(&mut ch);
                self.settings.desktop_lyrics_font_size.to_bits().hash(&mut ch);
                self.settings.desktop_lyrics_pos.hash(&mut ch);
                self.settings.liquid_glass_shadow_enabled.hash(&mut ch);
                self.settings.liquid_glass_button_hover_enabled.hash(&mut ch);
                self.settings.sidebar_buttons_recessed.hash(&mut ch);
                self.settings.search_bar_glass_enabled.hash(&mut ch);
                self.settings.search_bar_recessed.hash(&mut ch);
                self.cache_overview.total_bytes.hash(&mut ch);
                self.cache_overview.total_files.hash(&mut ch);
                self.cache_overview.scanning.hash(&mut ch);
                self.settings.reduce_transparency.hash(&mut ch);
                self.settings.window_corner_radius.to_bits().hash(&mut ch);
                self.settings.am_exclusive_enabled.hash(&mut ch);
                self.settings.am_exclusive_hardware_buffer_ms.hash(&mut ch);
                self.settings.am_exclusive_allow_resampling.hash(&mut ch);
                self.settings.local_bitperfect_enabled.hash(&mut ch);
                crate::native_player::bitperfect_status_rev().hash(&mut ch);
                self.settings.web_am_dolby_binaural.hash(&mut ch);
                self.settings.web_am_dolby_speaker_mode.hash(&mut ch);
                self.settings.web_am_dolby_passthrough.hash(&mut ch);
                self.settings.web_am_dolby_headphone_spatial.hash(&mut ch);
                crate::native_player::dolby_status_rev().hash(&mut ch);
                self.settings.global_hotkeys_enabled.hash(&mut ch);
                self.settings.global_hotkey_play_pause.hash(&mut ch);
                self.settings.global_hotkey_next.hash(&mut ch);
                self.settings.global_hotkey_prev.hash(&mut ch);
                self.recording_global_hotkey.hash(&mut ch);
                self.global_hotkey_conflicts.hash(&mut ch);
                self.global_hotkey_fallback_active.hash(&mut ch);
                std::mem::discriminant(&self.am_exclusive_status.phase).hash(&mut ch);
                self.am_exclusive_status.format_text.hash(&mut ch);
                self.am_exclusive_status.last_error_code.hash(&mut ch);
                std::mem::discriminant(&self.settings.close_window_action).hash(&mut ch);
                self.am_native_guide_expanded.hash(&mut ch);
                self.settings_nav.active_detail.hash(&mut ch);
                self.settings_nav.active_subpage.hash(&mut ch);
                (self.settings_nav.subpage_trans_spring.value.clamp(0.0, 1.0) * 255.0)
                    .round()
                    .to_bits()
                    .hash(&mut ch);
                self.settings.visual_render_tier.as_u8().hash(&mut ch);
                self.settings.lyrics_auto_emphasis.hash(&mut ch);
                self.settings.lyrics_tagged_emphasis_fx.to_bits().hash(&mut ch);
                self.settings.lyrics_auto_emphasis_fx.to_bits().hash(&mut ch);
                std::mem::discriminant(&self.settings.perf_policy.mode).hash(&mut ch);
                self.settings.follow_system_default_output.hash(&mut ch);
                self.settings.preferred_output_device_id.hash(&mut ch);
                self.settings.page_cache_enabled.hash(&mut ch);
                self.settings.aggressive_memory_release.hash(&mut ch);
                self.settings.live_eq_icon_spectrum.hash(&mut ch);
                self.settings.lyrics_backdrop_style.hash(&mut ch);
                self.settings.lyrics_backdrop.fingerprint().hash(&mut ch);
                self.settings.perf_monitor_overlay_enabled.hash(&mut ch);
                self.settings.lyrics_immersive_mode.hash(&mut ch);
                self.settings.lyrics_disable_blur.hash(&mut ch);
                self.settings.lyrics_blur_downsample.hash(&mut ch);
                self.settings.lyrics_show_translation.hash(&mut ch);
                self.settings.lyrics_auto_hide_trad_zh_translation.hash(&mut ch);
                self.settings.desktop_lyrics_enabled.hash(&mut ch);
                self.settings.desktop_lyrics_locked.hash(&mut ch);
                self.settings.desktop_lyrics_font_size.to_bits().hash(&mut ch);
                self.settings.desktop_lyrics_opacity.to_bits().hash(&mut ch);
                self.settings.desktop_lyrics_show_translation.hash(&mut ch);
                self.settings.desktop_lyrics_pos.hash(&mut ch);
                self.nas_editor.open.hash(&mut ch);
                self.token_box_focused.hash(&mut ch);
                self.has_settling_toggle.hash(&mut ch);
                let mut tog_fold = self.toggle_slide_anims.len() as u64;
                for (&k, &v) in &self.toggle_slide_anims {
                    let q = (v.clamp(0.0, 1.0) * 255.0).round() as u64;
                    tog_fold ^= k.rotate_left((q & 31) as u32) ^ (q << 40);
                }
                tog_fold.hash(&mut ch);
                let mut seg_fold = self.seg_slide_anims.len() as u64;
                for (&k, &v) in &self.seg_slide_anims {
                    let q = (v.clamp(0.0, 16.0) * 255.0).round() as u64;
                    seg_fold ^= k.rotate_left((q & 31) as u32) ^ (q << 36);
                }
                seg_fold.hash(&mut ch);
                self.settings.companion_gateway_enabled.hash(&mut ch);
                self.settings.companion_gateway_port.hash(&mut ch);
                self.plugins_ui.hash_fingerprint(&mut ch);
            }
            PageRoute::BiliDynamic => {
                self.bili_account.logged_in.hash(&mut ch);
                self.bili_social.dyn_filter.hash(&mut ch);
                self.bili_social.dyn_selected_mid.hash(&mut ch);
                self.bili_social.dyn_items.len().hash(&mut ch);
                self.bili_social.dyn_loading.hash(&mut ch);
                self.bili_social.dyn_error.hash(&mut ch);
            }
            PageRoute::BiliMessages => {
                self.bili_account.logged_in.hash(&mut ch);
                self.bili_social.msg_tab.hash(&mut ch);
                self.bili_social.msg_items.len().hash(&mut ch);
                self.bili_social.msg_loading.hash(&mut ch);
                self.bili_social.msg_error.hash(&mut ch);
                self.bili_social.unread.total().hash(&mut ch);
            }
            PageRoute::BiliFavorites => {
                self.bili_account.logged_in.hash(&mut ch);
                self.bili_social.fav_selected_id.hash(&mut ch);
                self.bili_social.fav_folders.len().hash(&mut ch);
                self.bili_social.fav_tracks.len().hash(&mut ch);
                self.bili_social.fav_loading.hash(&mut ch);
                self.bili_social.fav_next_page.hash(&mut ch);
                self.bili_social.fav_error.hash(&mut ch);
            }
            PageRoute::Visualizer => {}
        }
        self.shelves.fingerprint().hash(&mut ch);
        self.custom_bg_config().fingerprint().hash(&mut ch);
        if let Some(ref ab) = self.album_bg_expand {
            ab.target_id.hash(&mut ch);
            ab.palette_resolved.hash(&mut ch);
            ab.strength.to_bits().hash(&mut ch);
            ab.underlay_palette.is_some().hash(&mut ch);
            ab.palette_transitioning.hash(&mut ch);
            ab.is_closing.hash(&mut ch);
            for c in ab.palette {
                c.r.to_bits().hash(&mut ch);
                c.g.to_bits().hash(&mut ch);
                c.b.to_bits().hash(&mut ch);
            }
        }
        self.smtc.status.hash(&mut ch);
        self.smtc.title.hash(&mut ch);
        self.smtc.adam_id.hash(&mut ch);
        backend_to_u8(self.settings.playback_backend).hash(&mut ch);
        backend_to_u8(self.effective_playing_backend()).hash(&mut ch);
        self.am_auto_add_pending_count.hash(&mut ch);
        self.local_am_upload_running.hash(&mut ch);
        self.pending_am_sync_count().hash(&mut ch);
        self.am_virtual_playlists.len().hash(&mut ch);
        self.am_sync_running.hash(&mut ch);
        self.settings.language.hash(&mut ch);
        self.settings
            .lyrics_font_style
            .lyrics_font_scale
            .to_bits()
            .hash(&mut ch);
        self.settings
            .lyrics_font_style
            .lyrics_font_weight
            .hash(&mut ch);
        self.settings
            .lyrics_font_style
            .lyrics_font_italic
            .hash(&mut ch);
        self.settings
            .lyrics_font_style
            .lyrics_custom_font_path
            .hash(&mut ch);
        self.settings
            .lyrics_font_style
            .lyrics_custom_font_family
            .hash(&mut ch);
        self.settings
            .lyrics_font_style
            .lyrics_latin_custom_font_path
            .hash(&mut ch);
        self.settings
            .lyrics_font_style
            .lyrics_latin_custom_font_family
            .hash(&mut ch);
        for profile in &self.settings.lyrics_font_style.language_fonts {
            profile.language_tag.hash(&mut ch);
            profile.font_path.hash(&mut ch);
            profile.font_family.hash(&mut ch);
        }
        self.settings.motion_artwork_enabled.hash(&mut ch);
        self.surface_style().as_u8().hash(&mut ch);
        (self.settings.frosted_glass_resolution * 100.0)
            .round()
            .to_bits()
            .hash(&mut ch);
        self.settings.frosted_glass_border_light_in_dark.hash(&mut ch);
        self.settings.frosted_glass_border_light_in_light.hash(&mut ch);
        self.settings.reduce_motion.hash(&mut ch);
        self.playback_loading.hash(&mut ch);
        self.playback_loading_track_id.hash(&mut ch);
        self.playback_loading_container_id.hash(&mut ch);
        self.playback_mismatch_unread_count.hash(&mut ch);
        self.sidebar_playlists_refreshing.hash(&mut ch);
        self.detail_refresh_anim.fingerprint_hash().hash(&mut ch);
        self.sidebar_refresh_anim.fingerprint_hash().hash(&mut ch);
        if self.playback_loading
            || self.sidebar_playlists_refreshing
            || (self.route == PageRoute::Search && self.search_loading)
            || (self.route == PageRoute::LocalMusic && self.local_scanning)
        {
            ((self.spinner_phase * 256.0).round() as u32).hash(&mut ch);
        }
        let content_hash = ch.finish();

        let mut hover_top_hash = 0u64;
        let mut hover_bottom_hash = 0u64;
        for (&k, &v) in &self.hover_alphas {
            let bands = self.hover_backdrop_bands.get(&k).copied().unwrap_or(0);
            if bands == 0 {
                continue;
            }
            let q = (v.clamp(0.0, 1.0) * 255.0).round() as u64;
            let mix = k.rotate_left((q & 31) as u32) ^ (q << 40);
            if (bands & HOVER_BAND_TOP) != 0 {
                hover_top_hash ^= mix;
            }
            if (bands & HOVER_BAND_BOTTOM) != 0 {
                hover_bottom_hash ^= mix;
            }
        }

        let top_overlap_y = 78.0f32;
        let bot_overlap_y = (win_h - 106.0).max(0.0);
        let motion_on = self.settings.motion_artwork_enabled && !self.settings.reduce_motion;
        let (motion_top_hash, motion_bottom_hash) = if motion_on && !self.show_lyrics_overlay {
            if self.route == PageRoute::Home {
                // Only invalidate top (< 78 DIP) or bottom (> win_h - 106 DIP) glass strips when
                // a motion cover ACTUALLY overlaps that strip (including during 180ms crossfade).
                let mut th = DefaultHasher::new();
                let mut bh = DefaultHasher::new();
                let mut top_cnt = 0usize;
                let mut bot_cnt = 0usize;
                for (u, rect) in &self.rendered_home_motion_cards {
                    let touches_top = rect.y < top_overlap_y && rect.bottom() > 0.0;
                    let touches_bot = rect.bottom() > bot_overlap_y && rect.y < win_h;
                    if !touches_top && !touches_bot {
                        continue;
                    }
                    let seq = self
                        .drawn_home_motion_seqs
                        .get(u)
                        .copied()
                        .unwrap_or_else(|| {
                            self.motion_art
                                .latest_frame_for_url(u)
                                .map(|f| f.frame_seq)
                                .unwrap_or(0)
                        });
                    let fade_q = (self
                        .motion_fade_alphas
                        .get(u)
                        .copied()
                        .unwrap_or(0.0)
                        .clamp(0.0, 1.0)
                        * 255.0)
                        .round() as u16;
                    if touches_top {
                        top_cnt += 1;
                        u.hash(&mut th);
                        seq.hash(&mut th);
                        fade_q.hash(&mut th);
                    }
                    if touches_bot {
                        bot_cnt += 1;
                        u.hash(&mut bh);
                        seq.hash(&mut bh);
                        fade_q.hash(&mut bh);
                    }
                }
                top_cnt.hash(&mut th);
                bot_cnt.hash(&mut bh);
                (
                    if top_cnt > 0 { th.finish() } else { 0 },
                    if bot_cnt > 0 { bh.finish() } else { 0 },
                )
            } else if matches!(self.route, PageRoute::ContainerDetail { .. }) {
                // Only dirty top/bottom glass strips when the detail hero cover ACTUALLY overlaps
                // the top (< 78 DIP) or bottom (> win_h - 106 DIP) glass bands!
                let hero_rect = self.last_detail_hero_rect.unwrap_or_else(|| {
                    RectF::new(0.0, 62.0 - self.scroll_y + trans_dy, 228.0, 228.0)
                });
                let touches_top = hero_rect.y < top_overlap_y && hero_rect.bottom() > 0.0;
                let touches_bot = hero_rect.bottom() > bot_overlap_y && hero_rect.y < win_h;
                if (touches_top || touches_bot)
                    && self
                        .detail_data
                        .as_ref()
                        .and_then(|d| d.motion_video_url.as_deref())
                        .or(self.pending_detail_motion_url.as_deref())
                        .is_some()
                {
                    let u = self
                        .detail_data
                        .as_ref()
                        .and_then(|d| d.motion_video_url.as_deref())
                        .or(self.pending_detail_motion_url.as_deref())
                        .unwrap_or("");
                    let mut dh = DefaultHasher::new();
                    u.hash(&mut dh);
                    let seq = self
                        .motion_art
                        .latest_frame("detail_hero", Some(u))
                        .map(|f| f.frame_seq)
                        .unwrap_or(0);
                    seq.hash(&mut dh);
                    let fade_q = if self.detail_motion_fade.0 == u {
                        (self.detail_motion_fade.1.clamp(0.0, 1.0) * 255.0).round() as u16
                    } else {
                        0
                    };
                    fade_q.hash(&mut dh);
                    let h = dh.finish();
                    (
                        if touches_top { h } else { 0 },
                        if touches_bot { h } else { 0 },
                    )
                } else {
                    (0, 0)
                }
            } else {
                (0, 0)
            }
        } else {
            (0, 0)
        };

        // Only dirty the specific top/bottom glass strip that the visible playing track row overlaps!
        let (mut eq_top_hash, mut eq_bottom_hash) = (0u64, 0u64);
        if self.eq_bars_smooth.iter().any(|&v| v > 0.02) {
            let mut eh = DefaultHasher::new();
            for b in self.eq_bars_smooth {
                ((b.clamp(0.0, 1.0) * 255.0).round() as u8).hash(&mut eh);
            }
            let h = eh.finish();
            for row in self.last_visible_playing_row_rect.iter().chain(&self.shelves.bars) {
                if row.y < top_overlap_y && row.bottom() > 0.0 {
                    eq_top_hash = h;
                }
                if row.bottom() > bot_overlap_y && row.y < win_h {
                    eq_bottom_hash = h;
                }
            }
        }

        let next = BackdropFingerprint {
            valid: true,
            width_px: r.width_px,
            height_px: r.height_px,
            dpi_bits: r.dpi_scale.to_bits(),
            route_hash,
            scroll_y_bits: if self.scroll_y == 0.0 {
                0
            } else {
                self.scroll_y.to_bits()
            },
            sb_layout_w_bits: if sb_layout_w == 0.0 {
                0
            } else {
                sb_layout_w.to_bits()
            },
            trans_dy_bits: if trans_dy.abs() < 0.001 {
                0
            } else {
                trans_dy.to_bits()
            },
            content_hash,
            hover_top_hash,
            hover_bottom_hash,
            motion_top_hash,
            motion_bottom_hash,
            eq_top_hash,
            eq_bottom_hash,
        };

        let prev = self.backdrop_fp;
        self.backdrop_fp = next;

        if !prev.valid
            || prev.width_px != next.width_px
            || prev.height_px != next.height_px
            || prev.dpi_bits != next.dpi_bits
            || prev.route_hash != next.route_hash
            || prev.scroll_y_bits != next.scroll_y_bits
            || prev.sb_layout_w_bits != next.sb_layout_w_bits
            || prev.trans_dy_bits != next.trans_dy_bits
            || prev.content_hash != next.content_hash
        {
            return BACKDROP_DIRTY_ALL;
        }
        let mut mask = 0u32;
        if prev.hover_top_hash != next.hover_top_hash
            || prev.motion_top_hash != next.motion_top_hash
            || prev.eq_top_hash != next.eq_top_hash
        {
            mask |= BACKDROP_DIRTY_TOP;
        }
        if prev.hover_bottom_hash != next.hover_bottom_hash
            || prev.motion_bottom_hash != next.motion_bottom_hash
            || prev.eq_bottom_hash != next.eq_bottom_hash
        {
            mask |= BACKDROP_DIRTY_BOTTOM;
        }
        mask
    }

    #[inline]
    pub(in crate::app_ui) fn trigger_open_spring(spring: &mut lyrics::Spring1D, reduce_motion: bool) {
        if reduce_motion {
            spring.snap(1.0);
        } else {
            // Preserve partial progress if re-opening mid-close so reversal is continuous!
            if spring.value <= 0.02 {
                spring.snap(0.0);
            }
            spring.target = 1.0;
        }
    }

    /// [`Self::step_overlay_spring`] of a menu that opens on a spring.
    pub(in crate::app_ui) fn step_menu_spring(
        spring: &mut lyrics::Spring1D,
        open: bool,
        dt: f32,
        reduce_motion: bool,
    ) -> bool {
        Self::step_overlay_spring(spring, open, pace::MENU_IN, pace::MENU_OUT, dt, reduce_motion)
    }

    /// [`Self::step_overlay_spring`] of a dialog.
    pub(in crate::app_ui) fn step_dialog_spring(
        spring: &mut lyrics::Spring1D,
        open: bool,
        dt: f32,
        reduce_motion: bool,
    ) -> bool {
        Self::step_overlay_spring(spring, open, pace::DIALOG_IN, pace::DIALOG_OUT, dt, reduce_motion)
    }

    #[inline]
    pub(in crate::app_ui) fn step_overlay_spring(
        spring: &mut lyrics::Spring1D,
        want_open: bool,
        opens: LrSpring,
        shuts: LrSpring,
        dt: f32,
        reduce_motion: bool,
    ) -> bool {
        if reduce_motion {
            spring.snap(if want_open { 1.0 } else { 0.0 });
            return want_open;
        }
        if want_open {
            spring.aim(1.0, opens);
            if !spring.is_settled_norm() {
                spring.step(dt);
                if spring.is_settled_norm() {
                    spring.snap(1.0);
                }
            }
            true
        } else if spring.value > 0.012 || spring.velocity.abs() > 0.015 {
            spring.aim(0.0, shuts);
            spring.step(dt);
            if spring.value <= 0.012 && spring.velocity <= 0.02 {
                spring.snap(0.0);
                false
            } else {
                true
            }
        } else {
            spring.snap(0.0);
            false
        }
    }

    /// Moves the clock of one menu on. A menu whose spring was put at its end opens at once.
    pub(in crate::app_ui) fn step_menu_clock(
        turn: &mut motion::MenuTurn,
        t: &mut f32,
        spring: &lyrics::Spring1D,
        open: bool,
        dt: f32,
        reduce_motion: bool,
    ) {
        let at_end = open && spring.value >= 0.998 && spring.velocity.abs() < 0.001 && *t == 0.0;
        if reduce_motion || at_end {
            turn.follow(t, !open, dt);
            turn.jump(t, open);
        } else {
            turn.tick(t, open, dt);
        }
    }

    #[inline]
    pub(in crate::app_ui) fn overlay_spring_is_animating(
        spring: &lyrics::Spring1D,
        is_open: bool,
        has_closing_snapshot: bool,
        reduce_motion: bool,
    ) -> bool {
        if reduce_motion {
            return false;
        }
        if is_open {
            (spring.value - 1.0).abs() > 0.002 || spring.velocity.abs() > 0.012
        } else {
            has_closing_snapshot && (spring.value > 0.012 || spring.velocity.abs() > 0.015)
        }
    }

    pub(in crate::app_ui) fn has_active_overlay_motion(&self) -> bool {
        let rm = self.settings.reduce_motion;
        if !rm && self.menu_turns.is_blending() {
            return true;
        }
        if !rm && !self.glass_off() && self.blossom_menus.any_animating() {
            return true;
        }
        let want_out_pop = self.output_device_popover_visible_in_main();
        // A menu rests at exactly 0 or 1.
        let menu_moves = !rm
            && [
                (self.context_menu_anim_t, self.context_menu.is_some()),
                (self.more_popover_anim_t, self.show_more_popover),
                (self.queue_popover_anim_t, self.show_queue_popover),
                (self.output_device_popover_anim_t, want_out_pop),
                (self.volume_popover_anim_t, self.show_volume_popover),
                (self.sidebar_footer_popover_t, self.show_sidebar_footer_popover),
            ]
            .iter()
            .any(|&(t, open)| t != f32::from(open));
        menu_moves
            || (!rm && self.volume_popover_leave_sec > 0.0)
            || self.tooltip.needs_frame()
            || self.menu_nav.is_aiming()
            || self.banner_swap_t < 1.0
            || Self::overlay_spring_is_animating(
                &self.context_menu_open_spring,
                self.context_menu.is_some(),
                self.closing_context_menu.is_some(),
                rm,
            )
            || Self::overlay_spring_is_animating(
            &self.context_submenu_open_spring,
            self.context_menu
                .as_ref()
                .is_some_and(ContextMenuState::has_floating_submenu),
            self.context_menu
                .as_ref()
                .or(self.closing_context_menu.as_ref())
                .is_some_and(|c| c.last_floating_submenu != 0),
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.queue_popover_open_spring,
            self.show_queue_popover,
            true,
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.more_popover_open_spring,
            self.show_more_popover,
            true,
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.more_popover_submenu_open_spring,
            self.show_more_popover && self.more_popover_artist_submenu_open,
            true,
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.output_device_popover_open_spring,
            want_out_pop,
            true,
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.volume_popover_open_spring,
            self.show_volume_popover,
            true,
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.lt_modal_open_spring,
            self.listen_together.modal_open,
            true,
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.transfer_modal_open_spring,
            self.transfer_modal.is_some(),
            self.closing_transfer_modal.is_some(),
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.update_modal_open_spring,
            self.update_modal.is_some() && self.whats_new_modal.is_none(),
            self.closing_update_modal.is_some(),
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.whats_new_modal_open_spring,
            self.whats_new_modal.is_some(),
            self.closing_whats_new_modal.is_some(),
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.metadata_editor_open_spring,
            self.metadata_editor.is_some(),
            self.closing_metadata_editor.is_some(),
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.artist_picker_modal_open_spring,
            self.artist_picker_modal.is_some(),
            self.closing_artist_picker_modal.is_some(),
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.local_folder_open_spring,
            self.local_folder_modal.is_some(),
            self.closing_local_folder_modal.is_some(),
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.local_playlist_dialog_spring,
            self.local_playlist_dialog.is_some(),
            self.closing_local_playlist_dialog.is_some(),
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.close_prompt_open_spring,
            self.close_prompt_open,
            true,
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.banner_toast_spring,
            self.banner_text.is_some(),
            self.closing_banner_toast.is_some(),
            rm,
        ) || Self::overlay_spring_is_animating(
            &self.banner_expand_spring,
            self.banner_text.is_some() && self.banner_hovered && self.banner_can_expand,
            self.banner_text.is_some() || self.closing_banner_toast.is_some(),
            rm,
        )
    }

    pub(in crate::app_ui) fn has_active_album_bg_motion(&self) -> bool {
        if self.settings.reduce_motion {
            return false;
        }
        if let Some(ref st) = self.album_bg_expand {
            st.palette_transitioning
                || Self::overlay_spring_is_animating(
                    &self.album_bg_expand_spring,
                    !st.is_closing,
                    true,
                    false,
                )
        } else {
            false
        }
    }

    /// Returns `true` when hover effects (scale, highlight, tint, caustics) on Liquid Glass buttons
    /// are enabled for the active surface style.
    #[inline]
    pub(in crate::app_ui) fn liquid_glass_button_hover_allowed(&self) -> bool {
        self.surface_style() != UiSurfaceStyle::LiquidGlass
            || self.settings.liquid_glass_button_hover_enabled
    }

    #[inline]
    pub(in crate::app_ui) fn output_device_popover_visible_in_main(&self) -> bool {
        self.show_output_device_popover
            && (self.route == PageRoute::Settings || self.show_settings_overlay)
    }

    /// Returns `true` when any secondary floating overlay, modal dialog, or popover sits above
    /// the primary window content and must block background hover highlights & caustics.
    #[inline]
    pub(in crate::app_ui) fn has_blocking_secondary_overlay(&self) -> bool {
        self.show_settings_overlay
            || self.settings_overlay_open_t > 0.008
            || self.transfer_modal.is_some()
            || self.closing_transfer_modal.is_some()
            || self.center_prompt_open()
            || self.artist_picker_modal.is_some()
            || self.local_folder_modal.is_some()
            || self.comments_modal.open
            || self.listen_together.modal_open
            || self.update_modal.is_some()
            || self.whats_new_modal.is_some()
            || self.show_more_popover
            || self.show_queue_popover
            || self.output_device_popover_visible_in_main()
            || self.show_sidebar_footer_popover
            || self.context_menu.is_some()
            || self.local_more_menu_open
            || self.local_batch.playlist_menu_open
            || self.narrow_sidebar_overlay_open
    }

    /// Returns `true` when a secondary modal or popover sits above Lyrics or Minimal Mode.
    #[inline]
    pub(in crate::app_ui) fn has_blocking_modal_above_lyrics(&self) -> bool {
        self.context_menu.is_some()
            || self.listen_together.modal_open
            || self.comments_modal.open
            || self.update_modal.is_some()
            || self.whats_new_modal.is_some()
            || self.artist_picker_modal.is_some()
            || self.center_prompt_open()
            || self.native_am_login.open
            || self.metadata_editor.is_some()
            || self.transfer_modal.is_some()
    }

    pub(in crate::app_ui) fn has_any_visible_overlay_or_closing(&self) -> bool {
        self.show_settings_overlay
            || self.settings_overlay_open_t > 0.012
            || self.show_queue_popover
            || self.queue_popover_open_spring.value > 0.012
            || self.queue_popover_anim_t > 0.008
            || self.show_more_popover
            || self.more_popover_open_spring.value > 0.012
            || self.more_popover_anim_t > 0.008
            || self.output_device_popover_visible_in_main()
            || self.output_device_popover_open_spring.value > 0.012
            || self.output_device_popover_anim_t > 0.008
            || self.show_volume_popover
            || self.volume_popover_open_spring.value > 0.012
            || self.volume_popover_anim_t > 0.008
            || self.show_sidebar_footer_popover
            || self.sidebar_footer_popover_t > 0.008
            || self.center_prompt_open()
            || self.native_am_login.open
            || self.metadata_editor.is_some()
            || self.closing_metadata_editor.is_some()
            || self.close_prompt_open_spring.value > 0.012
            || self.closing_local_playlist_dialog.is_some()
            || self.closing_local_folder_modal.is_some()
            || self.artist_picker_modal.is_some()
            || self.closing_artist_picker_modal.is_some()
            || self.context_menu.is_some()
            || self.closing_context_menu.is_some()
            || self.transfer_modal.is_some()
            || self.closing_transfer_modal.is_some()
            || self.listen_together.modal_open
            || self.lt_modal_open_spring.value > 0.012
            || self.comments_modal.open
            || self.comments_modal.open_t > 0.0
            || self.update_modal.is_some()
            || self.closing_update_modal.is_some()
            || self.whats_new_modal.is_some()
            || self.closing_whats_new_modal.is_some()
            || self.banner_text.is_some()
            || self.closing_banner_toast.is_some()
            || self.tooltip.is_visible()
    }

    /// How a dialog looks at `t` while it opens or closes. Glass that belongs to a button grows out
    /// of it; everything else fades in and grows a little.
    pub(in crate::app_ui) fn dialog_frame(
        &self,
        target: RectF,
        anchor: RectF,
        radius: f32,
        t: f32,
        is_closing: bool,
    ) -> LiquidGlassMorePose {
        if (!is_closing && t == 1.0) || (!self.glass_off() && anchor.w > 4.0) {
            return glass_menu_pose(target, anchor, radius, t, is_closing, f32::from(is_closing));
        }
        let shape = plain_menu_shape(t, is_closing);
        plain_menu_pose(target, (target.center_x(), target.center_y()), radius, shape)
    }

    /// Clips the content of a menu or dialog to its outline and puts it in its place, out of focus
    /// if need be, while it opens or closes.
    pub(in crate::app_ui) fn begin_liquid_glass_more_content(
        &self,
        r: &mut D2DRenderer,
        target: RectF,
        pose: &LiquidGlassMorePose,
    ) -> MenuContent {
        if pose.is_settled || target.w <= 1.0 || target.h <= 1.0 {
            return MenuContent::Settled;
        }
        let place = windows_numerics::Matrix3x2 {
            M11: pose.content_scale,
            M12: 0.0,
            M21: 0.0,
            M22: pose.content_scale,
            M31: pose.content_offset.0,
            M32: pose.content_offset.1,
        };
        if pose.content_blur > 0.25
            && pose.content_alpha > 0.004
            && r.begin_soft_content(pose.rect, target, &place)
        {
            return MenuContent::Soft {
                rect: pose.rect,
                radius: pose.radius,
                blur: pose.content_blur,
                alpha: pose.content_alpha,
            };
        }
        let layer = r.push_rounded_opacity_layer(
            pose.rect,
            pose.radius,
            pose.content_alpha.clamp(0.0, 1.0),
        );
        r.set_transform(&place);
        MenuContent::Moving { layer }
    }

    /// Unified Liquid Glass popover entry point:
    /// - In Liquid Glass mode, drives the 16-spring `BlossomMenuSlot` + D3D11 `CASDFGlass`
    ///   smooth-union shader + zero-copy `shader_02.sksl` foreground lensing.
    /// - In FrostedGlass/Solid mode (or if GPU rendering is unavailable), preserves the existing
    ///   `compute_turned_menu_pose` + `draw_liquid_glass_more_popover` + `begin_liquid_glass_more_content` path.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn begin_unified_menu_popover(
        &mut self,
        r: &mut D2DRenderer,
        id: BlossomMenuId,
        want_open: bool,
        target: RectF,
        anchor: RectF,
        target_radius: f32,
        open_t: f32,
        is_closing: bool,
        turn: motion::MenuTurn,
        anchor_icon: Option<(SfIcon, Color)>,
    ) -> Option<(MenuContent, bool)> {
        if !self.glass_off() {
            let reduce_motion = self.settings.reduce_motion;
            let snap = {
                let slot = self.blossom_menus.slot_mut(id);
                let instant_settled =
                    reduce_motion || (!slot.was_open_at_draw() && want_open && open_t >= 0.999);
                slot.sync_draw(want_open, instant_settled, anchor, target, target_radius)
            };
            if !snap.is_active() {
                return None;
            }
            let drawn = r.draw_blossom_menu_glass(&snap, 1.0, 1.0, false);
            if drawn {
                if snap.is_open && snap.settled_open {
                    return Some((MenuContent::Settled, true));
                }
                if let Some(guard) = r.begin_blossom_menu_content(target, &snap) {
                    return Some((MenuContent::Blossom { guard, anchor_icon }, false));
                }
                let pose = compute_turned_menu_pose(
                    target,
                    anchor,
                    target_radius,
                    open_t,
                    is_closing,
                    &turn,
                );
                return Some((self.begin_liquid_glass_more_content(r, target, &pose), false));
            }
        }
        let pose =
            compute_turned_menu_pose(target, anchor, target_radius, open_t, is_closing, &turn);
        r.draw_liquid_glass_more_popover(
            pose.rect,
            pose.radius,
            pose.alpha,
            pose.shadow_scale,
            pose.blur_boost,
            self.glass_off(),
        );
        if pose.alpha <= 0.015 {
            return None;
        }
        Some((self.begin_liquid_glass_more_content(r, target, &pose), pose.is_settled))
    }

    pub(in crate::app_ui) fn end_popover_morph_content(r: &mut D2DRenderer, content: MenuContent) {
        match content {
            MenuContent::Settled => {}
            MenuContent::Moving { layer } => {
                r.reset_transform();
                if layer {
                    r.pop_layer();
                }
            }
            MenuContent::Soft { rect, radius, blur, alpha } => {
                r.end_soft_content(rect, radius, blur, alpha);
            }
            MenuContent::Blossom { guard, anchor_icon } => {
                r.end_blossom_menu_content(guard, anchor_icon);
            }
        }
    }

    pub(in crate::app_ui) const SWR_FRESH_TTL_SECS: u64 = 120;
    pub(in crate::app_ui) const DETAIL_MEM_CACHE_MAX: usize = 64;
    pub(in crate::app_ui) const DETAIL_HISTORY_CACHE_MAX: usize = 16;

    pub(in crate::app_ui) fn detail_cache_key(backend: PlaybackBackend, kind: &str, id: &str) -> String {
        format!("{backend:?}:{kind}:{id}")
    }

    pub fn detail_cache_key_for_route(
        backend: PlaybackBackend,
        route: &PageRoute,
    ) -> Option<String> {
        match route {
            PageRoute::ContainerDetail { kind, id, .. } => {
                Some(Self::detail_cache_key(backend, kind, id))
            }
            _ => None,
        }
    }

    pub fn is_detail_kind_compatible_with_backend(kind: &str, backend: PlaybackBackend) -> bool {
        backends::backend_for(backend).is_detail_kind_compatible(kind)
    }

    pub fn is_route_compatible_with_backend(route: &PageRoute, backend: PlaybackBackend) -> bool {
        match route {
            PageRoute::ContainerDetail { kind, .. } => {
                Self::is_detail_kind_compatible_with_backend(kind, backend)
            }
            _ => true,
        }
    }

    pub(in crate::app_ui) fn current_detail_extra_meta(&self) -> Option<DetailExtraMeta> {
        if self.detail_creator.is_none()
            && self.detail_extra_tags.is_empty()
            && self.detail_initial_track_index.is_none()
            && self.detail_is_subscribed.is_none()
            && self.detail_ui.about.is_empty()
        {
            None
        } else {
            Some(DetailExtraMeta {
                creator: self.detail_creator.clone(),
                extra_tags: self.detail_extra_tags.clone(),
                initial_track_index: self.detail_initial_track_index,
                is_subscribed: self.detail_is_subscribed,
                about: self.detail_ui.about.clone(),
            })
        }
    }

    pub(in crate::app_ui) fn apply_detail_extra_meta(&mut self, meta: Option<DetailExtraMeta>) {
        if let Some(meta) = meta {
            self.detail_creator = meta.creator;
            self.detail_extra_tags = meta.extra_tags;
            self.detail_initial_track_index = meta.initial_track_index;
            self.detail_is_subscribed = meta.is_subscribed;
            self.detail_ui.about = meta.about;
        } else {
            self.detail_creator = None;
            self.detail_extra_tags.clear();
            self.detail_initial_track_index = None;
            self.detail_is_subscribed = None;
            self.detail_ui.about = DetailAbout::default();
        }
    }

    pub(in crate::app_ui) fn put_detail_history_cache(
        &mut self,
        key: String,
        data: ContainerDetailData,
        meta: Option<DetailExtraMeta>,
    ) {
        if let Some(pos) = self.detail_history_cache.iter().position(|(k, _, _)| k == &key) {
            self.detail_history_cache.remove(pos);
        }
        self.detail_history_cache.push((key, data, meta));
        while self.detail_history_cache.len() > Self::DETAIL_HISTORY_CACHE_MAX {
            self.detail_history_cache.remove(0);
        }
    }

    pub(in crate::app_ui) fn get_detail_history_cache(
        &mut self,
        key: &str,
    ) -> Option<(ContainerDetailData, Option<DetailExtraMeta>)> {
        if let Some(pos) = self.detail_history_cache.iter().position(|(k, _, _)| k == key) {
            let (k, data, meta) = self.detail_history_cache.remove(pos);
            let cloned = (data.clone(), meta.clone());
            self.detail_history_cache.push((k, data, meta));
            Some(cloned)
        } else {
            None
        }
    }

    pub(in crate::app_ui) fn cache_current_detail_for_history(&mut self) {
        let PageRoute::ContainerDetail {
            ref kind, ref id, ..
        } = self.route
        else {
            return;
        };
        let Some(data) = self
            .detail_data
            .as_ref()
            .filter(|d| d.id == *id)
            .cloned()
        else {
            return;
        };
        let meta = self.current_detail_extra_meta();
        let be = self.settings.playback_backend;
        let route_key = Self::detail_cache_key(be, kind, id);
        let data_key = Self::detail_cache_key(be, &data.kind, &data.id);
        if data_key != route_key {
            if let Some(ref m) = meta {
                if self.detail_mem_cache.contains_key(&data_key) {
                    self.detail_mem_meta_cache.insert(data_key.clone(), m.clone());
                }
            }
            self.put_detail_history_cache(data_key, data.clone(), meta.clone());
        }
        if let Some(ref m) = meta {
            if self.detail_mem_cache.contains_key(&route_key) {
                self.detail_mem_meta_cache.insert(route_key.clone(), m.clone());
            }
        }
        self.put_detail_history_cache(route_key, data, meta);
    }

    pub(in crate::app_ui) fn lib_route_cache_key(backend: PlaybackBackend, route_key: &str) -> String {
        format!("{backend:?}:{route_key}")
    }

    pub(in crate::app_ui) fn route_to_lib_key(route: &PageRoute) -> Option<&'static str> {
        match route {
            PageRoute::LibRecent => Some("recent"),
            PageRoute::LibArtists => Some("artists"),
            PageRoute::LibAlbums => Some("albums"),
            PageRoute::LibSongs => Some("songs"),
            PageRoute::LibForYou => Some("foryou"),
            PageRoute::LibPlaylists => Some("playlists"),
            _ => None,
        }
    }

    pub fn put_detail_mem_cache(
        &mut self,
        backend: PlaybackBackend,
        key_kind: &str,
        key_id: &str,
        data: ContainerDetailData,
    ) {
        self.put_detail_mem_cache_arc_with_meta(
            backend,
            key_kind,
            key_id,
            std::sync::Arc::new(data),
            None,
        );
    }

    pub(in crate::app_ui) fn put_detail_mem_cache_arc_with_meta(
        &mut self,
        backend: PlaybackBackend,
        key_kind: &str,
        key_id: &str,
        data: std::sync::Arc<ContainerDetailData>,
        meta: Option<DetailExtraMeta>,
    ) {
        if !self.settings.page_cache_enabled {
            return;
        }
        let k = Self::detail_cache_key(backend, key_kind, key_id);
        self.detail_mem_lru_seq = self.detail_mem_lru_seq.wrapping_add(1);
        let seq = self.detail_mem_lru_seq;
        self.detail_mem_cache.insert(k.clone(), (data, Instant::now()));
        if let Some(m) = meta {
            self.detail_mem_meta_cache.insert(k.clone(), m);
        } else {
            self.detail_mem_meta_cache.remove(&k);
        }
        self.detail_mem_lru.insert(k, seq);
        while self.detail_mem_cache.len() > Self::DETAIL_MEM_CACHE_MAX {
            let victim = self
                .detail_mem_cache
                .keys()
                .min_by_key(|key| self.detail_mem_lru.get(*key).copied().unwrap_or(0))
                .cloned();
            if let Some(vk) = victim {
                self.detail_mem_cache.remove(&vk);
                self.detail_mem_meta_cache.remove(&vk);
                self.detail_mem_lru.remove(&vk);
            } else {
                break;
            }
        }
    }

    pub fn get_detail_mem_cache(
        &mut self,
        kind: &str,
        id: &str,
    ) -> Option<(ContainerDetailData, Instant)> {
        self.get_detail_mem_cache_with_meta(kind, id)
            .map(|(data, _, ts)| (data, ts))
    }

    pub fn get_detail_mem_cache_arc_with_meta(
        &mut self,
        kind: &str,
        id: &str,
    ) -> Option<(std::sync::Arc<ContainerDetailData>, Option<DetailExtraMeta>, Instant)> {
        let k = Self::detail_cache_key(self.settings.playback_backend, kind, id);
        if let Some((data, ts)) = self.detail_mem_cache.get(&k) {
            self.detail_mem_lru_seq = self.detail_mem_lru_seq.wrapping_add(1);
            let seq = self.detail_mem_lru_seq;
            let meta = self.detail_mem_meta_cache.get(&k).cloned();
            let out = (std::sync::Arc::clone(data), meta, *ts);
            self.detail_mem_lru.insert(k, seq);
            return Some(out);
        }
        None
    }

    pub(in crate::app_ui) fn get_detail_mem_cache_with_meta(
        &mut self,
        kind: &str,
        id: &str,
    ) -> Option<(ContainerDetailData, Option<DetailExtraMeta>, Instant)> {
        self.get_detail_mem_cache_arc_with_meta(kind, id)
            .map(|(data, meta, ts)| (data.as_ref().clone(), meta, ts))
    }

    pub fn clear_page_mem_cache(&mut self) {
        self.detail_mem_cache.clear();
        self.detail_mem_meta_cache.clear();
        self.detail_mem_lru.clear();
        self.lib_route_fetched_at.clear();
    }

    pub fn clear_source_playlist_cache(&mut self, backend: PlaybackBackend) {
        self.playlist_cache.clear_for_backend(backend);
        let matches_backend_key = |k: &str| -> bool {
            if backend.is_apple_music() {
                k.starts_with("AppleMusicNative:") || k.starts_with("AppleMusicWeb:")
            } else {
                let prefix = format!("{backend:?}:");
                k.starts_with(&prefix)
            }
        };
        self.detail_mem_cache
            .retain(|k, _| !matches_backend_key(k));
        self.detail_mem_meta_cache
            .retain(|k, _| !matches_backend_key(k));
        self.detail_mem_lru
            .retain(|k, _| !matches_backend_key(k));
        self.detail_history_cache
            .retain(|(k, _, _)| !matches_backend_key(k));
        if backend.is_apple_music() {
            for be in [
                PlaybackBackend::AppleMusicNative,
                PlaybackBackend::AppleMusicWeb,
            ] {
                self.lib_route_fetched_at
                    .remove(&Self::lib_route_cache_key(be, "playlists"));
            }
        } else {
            self.lib_route_fetched_at
                .remove(&Self::lib_route_cache_key(backend, "playlists"));
        }
        if backend == self.settings.playback_backend {
            self.lib_cards.remove("playlists");
            self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
            self.sidebar_playlists.clear();
        }
        self.save_playlist_cache_async();
    }

    /// Has a playlist read again the next time it is opened, because its songs changed.
    pub(in crate::app_ui) fn forget_playlist_page(&mut self, backend: PlaybackBackend, id: &str) {
        self.lib_route_fetched_at.remove(&Self::lib_route_cache_key(backend, "songs"));
        let (start, end) = (format!("{backend:?}:"), format!(":{id}"));
        let kinds: Vec<String> = self
            .detail_mem_cache
            .keys()
            .chain(self.detail_history_cache.iter().map(|(key, _, _)| key))
            .filter_map(|key| key.strip_prefix(&start)?.strip_suffix(&end))
            .map(str::to_string)
            .collect();
        for kind in kinds {
            self.invalidate_container_detail_cache(backend, &kind, id);
        }
        if self.playlist_cache.details.remove(id).is_some() {
            self.save_playlist_cache_async();
        }
    }

    pub(in crate::app_ui) fn invalidate_container_detail_cache(
        &mut self,
        backend: PlaybackBackend,
        kind: &str,
        id: &str,
    ) {
        let k = Self::detail_cache_key(backend, kind, id);
        self.detail_mem_cache.remove(&k);
        self.detail_mem_meta_cache.remove(&k);
        self.detail_mem_lru.remove(&k);
        self.detail_history_cache.retain(|(hk, _, _)| hk != &k);
        if let Some(ref cur) = self.detail_data {
            if cur.id == id && cur.kind != kind {
                let k2 = Self::detail_cache_key(backend, &cur.kind, &cur.id);
                self.detail_mem_cache.remove(&k2);
                self.detail_mem_meta_cache.remove(&k2);
                self.detail_mem_lru.remove(&k2);
                self.detail_history_cache.retain(|(hk, _, _)| hk != &k2);
            }
        }
        if self.playlist_cache.details.remove(id).is_some() {
            self.save_playlist_cache_async();
        }
    }

    pub(in crate::app_ui) fn sync_lyrics_queue_if_needed(&mut self, force: bool) {
        let sig = self.compute_queue_sig();
        if !force
            && self.lyrics_queue_sync_epoch == self.lyrics_queue_version
            && self.last_lyrics_queue_sig == sig
        {
            return;
        }
        let tracks = self.active_queue_tracks_cached();
        if crate::plugins::bridge::has_extension_hooks() && self.wake_hwnd != 0 {
            let cur_idx = self.smtc.adam_id.as_deref().and_then(|aid| {
                tracks
                    .iter()
                    .position(|t| t.effective_adam_id_str() == aid)
            });
            crate::plugins::bridge::emit_queue_changed_if_enabled(tracks.len(), cur_idx);
        }
        self.lyrics_view.set_queue_tracks(tracks.to_vec());
        self.lyrics_queue_sync_epoch = self.lyrics_queue_version;
        self.last_lyrics_queue_sig = self.cached_queue_sig;
    }

    pub(in crate::app_ui) fn is_counter_active(counter: &std::sync::atomic::AtomicU32) -> bool {
        counter.load(std::sync::atomic::Ordering::Acquire) > 0
    }

    pub(in crate::app_ui) fn acquire_lib_in_flight(&self, route_key: &str) -> Option<InFlightGuard> {
        self.lib_in_flight
            .get(route_key)
            .map(|c| InFlightGuard::acquire(c, self.wake_hwnd))
    }

    pub(in crate::app_ui) fn is_showing_loading_skeleton(&self) -> bool {
        if self.show_lyrics_overlay {
            return false;
        }
        let be = self.settings.playback_backend;
        match &self.route {
            PageRoute::ContainerDetail { .. } => self.detail_loading,
            PageRoute::Home if self.is_bili_video_mode() => {
                self.bili_home.feed_items.is_empty()
                    && (self.bili_home.feed_loading
                        || (self.bili_home.active_tab == BiliHomeTab::Recommend
                            && self.home_sections.is_empty()
                            && Self::is_counter_active(&self.home_in_flight)))
            }
            PageRoute::BiliDynamic => {
                self.bili_social.dyn_items.is_empty() && self.bili_social.dyn_loading
            }
            PageRoute::BiliMessages => {
                self.bili_social.msg_items.is_empty() && self.bili_social.msg_loading
            }
            PageRoute::BiliFavorites => {
                self.bili_social.fav_tracks.is_empty() && self.bili_social.fav_loading
            }
            PageRoute::Home => {
                self.home_sections.is_empty()
                    && self.home_shelves.is_empty()
                    && self.home_albums.is_empty()
                    && self.home_playlists.is_empty()
                    && Self::is_counter_active(&self.home_in_flight)
            }
            PageRoute::Browse => {
                self.browse_sections.is_empty()
                    && self.browse_shelves.is_empty()
                    && self.home_sections.is_empty()
                    && self.home_shelves.is_empty()
                    && self.home_albums.is_empty()
                    && self.home_playlists.is_empty()
                    && (Self::is_counter_active(&self.browse_in_flight)
                        || Self::is_counter_active(&self.home_in_flight))
            }
            PageRoute::Radio => {
                self.radio_shelves.is_empty()
                    && self.radio_cards.is_empty()
                    && Self::is_counter_active(&self.radio_in_flight)
            }
            PageRoute::LibSongs => {
                let needs_tok = be.is_apple_music() && !self.has_am_user_token();
                !needs_tok
                    && self.lib_songs.is_empty()
                    && self
                        .lib_in_flight
                        .get("songs")
                        .is_some_and(|c| Self::is_counter_active(c))
            }
            PageRoute::LocalMusic => self.local_songs.is_empty() && self.local_scanning,
            PageRoute::LibRecent => {
                let has_local = !self.play_history_store.entries_for(be).is_empty();
                let has_cloud = !self.recent_history_bundle.recent_tracks.is_empty()
                    || !self.recent_history_bundle.recent_containers.is_empty()
                    || !self.recent_history_bundle.top_week.is_empty()
                    || !self.recent_history_bundle.top_all_time.is_empty();
                let has_cards = self
                    .lib_cards
                    .get("recent")
                    .is_some_and(|v| !v.is_empty());
                if has_local || has_cloud || has_cards {
                    return false;
                }
                self.lib_in_flight
                    .get("recent")
                    .is_some_and(|c| Self::is_counter_active(c))
            }
            PageRoute::LibArtists
            | PageRoute::LibAlbums
            | PageRoute::LibForYou
            | PageRoute::LibPlaylists => {
                let needs_tok = (be.is_apple_music() && !self.has_am_user_token())
                    || (be == PlaybackBackend::Spotify
                        && matches!(self.route, PageRoute::LibAlbums | PageRoute::LibArtists)
                        && self.settings.spotify_token.trim().is_empty()
                        && !spotify_api::has_saved_session());
                if needs_tok {
                    return false;
                }
                let Some(rkey) = Self::route_to_lib_key(&self.route) else {
                    return false;
                };
                self.lib_cards.get(rkey).map(|v| v.is_empty()).unwrap_or(true)
                    && self
                        .lib_in_flight
                        .get(rkey)
                        .is_some_and(|c| Self::is_counter_active(c))
            }
            PageRoute::Search => {
                self.search_loading
                    && self.search_songs.is_empty()
                    && self.search_artists.is_empty()
                    && self.search_albums.is_empty()
                    && self.search_playlists.is_empty()
            }
            _ => false,
        }
    }

    /// Lightweight staggered background pre-warmer (~420ms after startup or backend switch) so
    /// switching sidebar tabs (`Browse` / `Radio` / `Playlists` / `Albums` / `Recent` / `Songs`)
    /// feels 0ms instant whenever `page_cache_enabled` is ON!
    pub fn schedule_background_prewarm(&self) {
        if !self.settings.page_cache_enabled || self.wake_hwnd == 0 {
            return;
        }
        let backend = self.settings.playback_backend;
        let sidebar_epoch = self.sidebar_epoch;
        let account_epoch = runtime_ctx::am_account_epoch();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let sf = self.settings.storefront.clone();
        let utok = self.am_user_token_opt();
        let ne_ck = self.settings.netease_cookie.clone();
        let ne_uid = self.settings.netease_uid;
        let qq_ck = self.settings.qq_cookie.clone();
        let kg_ck = self.settings.kugou_cookie.clone();
        let local_sources = self.settings.local_sources.clone();
        let bili_ck = self.settings.bili_cookie.clone();
        let sp_tok = self.settings.spotify_token.clone();
        // `dispatch_background_playlist_sync` already fetches `v1/me/library/playlists` for this
        // backend and publishes both the sidebar and the Library "playlists" route; don't repeat it.
        let sync_in_flight_for_backend = backend.is_apple_music()
            && self
                .playlist_sync_in_flight
                .load(std::sync::atomic::Ordering::Acquire)
            && super::navigation::playlist_sync_running_for(backend);
        let playlists_recently_fetched = backend.is_apple_music()
            && self
                .lib_route_fetched_at
                .get(&Self::lib_route_cache_key(backend, "playlists"))
                .is_some_and(|ts| ts.elapsed() < std::time::Duration::from_secs(30));
        let prewarm_am_playlists =
            should_prewarm_am_playlists(sync_in_flight_for_backend, playlists_recently_fetched);

        self.rt.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(900)).await;
            if get_active_playback_backend() != backend {
                return;
            }
            match backend {
                PlaybackBackend::AppleMusicNative | PlaybackBackend::AppleMusicWeb => {
                    let radio_fut = am_api::fetch_official_radio_shelves(&sf, utok.clone());
                    if let Some(tok) = utok {
                        let pl_tok = tok.clone();
                        let pl_sf = sf.clone();
                        let pl_fut = async move {
                            if !prewarm_am_playlists
                                || super::navigation::playlist_sync_running_for(backend)
                            {
                                return None;
                            }
                            Some(
                                am_api::fetch_am_paginated_data(
                                    "v1/me/library/playlists?limit=100&l=zh-Hans-CN",
                                    Some(pl_tok),
                                    Some(pl_sf),
                                    5,
                                    true,
                                )
                                .await,
                            )
                        };
                        // Keep startup prewarm bounded (2 pages recent + 2 pages albums; full
                        // library songs/artists load on-demand when the user opens those tabs so
                        // cold startup never fires a 60-100+ request pagination storm!).
                        let alb_fut = am_api::fetch_am_paginated_data(
                            "v1/me/library/albums?limit=100&l=zh-Hans-CN",
                            Some(tok.clone()),
                            Some(sf.clone()),
                            2,
                            true,
                        );
                        let rec_fut = am_api::fetch_am_paginated_data(
                            "v1/me/library/recently-added?limit=25&l=zh-Hans-CN",
                            Some(tok),
                            Some(sf.clone()),
                            2,
                            true,
                        );
                        let (r_res, pl_res, alb_res, rec_res) =
                            tokio::join!(radio_fut, pl_fut, alb_fut, rec_fut);
                        if get_active_playback_backend() != backend {
                            return;
                        }
                        if let Ok(rshelves) = r_res {
                            let _ = tx.send(AsyncMsg::RadioShelvesLoaded {
                                epoch: account_epoch,
                                shelves: rshelves,
                            });
                        }
                        if let Some(Ok(items)) = pl_res {
                            let cards = parse_media_cards_slice(&items, "library-playlists");
                            let _ = tx.send(AsyncMsg::SidebarPlaylistsLoaded {
                                backend,
                                epoch: sidebar_epoch,
                                playlists: cards.clone(),
                            });
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend,
                                epoch: sidebar_epoch,
                                route_key: "playlists".to_string(),
                                cards,
                            });
                        }
                        if let Ok(items) = alb_res {
                            let cards = parse_media_cards_slice(&items, "library-albums");
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend,
                                epoch: sidebar_epoch,
                                route_key: "albums".to_string(),
                                cards,
                            });
                        }
                        if let Ok(items) = rec_res {
                            let cards = parse_media_cards_slice(&items, "library-albums");
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend,
                                epoch: sidebar_epoch,
                                route_key: "recent".to_string(),
                                cards,
                            });
                        }
                        Self::post_ui_wake(hwnd);
                    } else if let Ok(rshelves) = radio_fut.await {
                        if get_active_playback_backend() == backend {
                            let _ = tx.send(AsyncMsg::RadioShelvesLoaded {
                                epoch: account_epoch,
                                shelves: rshelves,
                            });
                            Self::post_ui_wake(hwnd);
                        }
                    }
                }
                PlaybackBackend::NetEase => {
                    let ck_opt = non_empty_opt(&ne_ck);
                    let radio_fut = netease_api::fetch_radio_shelves(ck_opt.as_deref());
                    let songs_fut = async {
                        if !ne_ck.is_empty() {
                            netease_api::fetch_daily_songs(&ne_ck).await.ok()
                        } else {
                            netease_api::fetch_container_detail(
                                "ne-playlist",
                                "3778678",
                                "热歌榜",
                                None,
                            )
                            .await
                            .ok()
                            .map(|d| d.tracks)
                        }
                    };
                    let pls_fut = async {
                        if ne_uid > 0 && !ne_ck.is_empty() {
                            netease_api::fetch_user_playlists(ne_uid, &ne_ck).await.ok()
                        } else {
                            None
                        }
                    };
                    let (r_res, s_res, p_res) = tokio::join!(radio_fut, songs_fut, pls_fut);
                    if get_active_playback_backend() != backend {
                        return;
                    }
                    if let Ok((shelves, cards)) = r_res {
                        let mapped = cards
                            .into_iter()
                            .map(|c| MediaCardItem {
                                id: c.id,
                                kind: c.kind,
                                title: c.title,
                                subtitle: c.subtitle,
                                description: c.description,
                                artwork_url: c.artwork_url,
                                badge: c.badge,
                                track_input: c.track_input,
                            })
                            .collect();
                        let _ = tx.send(AsyncMsg::BackendRadioLoaded {
                            backend,
                            shelves,
                            cards: mapped,
                        });
                    }
                    if let Some(songs) = s_res {
                        let _ = tx.send(AsyncMsg::LibrarySongsLoaded { backend, epoch: 0, songs });
                    }
                    if let Some(pls) = p_res {
                        let mapped: Vec<MediaCardItem> = pls
                            .into_iter()
                            .map(|c| MediaCardItem {
                                id: c.id,
                                kind: c.kind,
                                title: c.title,
                                subtitle: c.subtitle,
                                description: c.description,
                                artwork_url: c.artwork_url,
                                badge: c.badge,
                                track_input: c.track_input,
                            })
                            .collect();
                        let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                            backend,
                            epoch: sidebar_epoch,
                            route_key: "playlists".to_string(),
                            cards: mapped,
                        });
                    }
                    Self::post_ui_wake(hwnd);
                }
                PlaybackBackend::QQMusic => {
                    let ck_opt = non_empty_opt(&qq_ck);
                    let radio_fut = qq_api::fetch_radio_shelves(ck_opt.as_deref());
                    let songs_fut = qq_api::fetch_container_detail(
                        "qq-toplist",
                        "26",
                        "QQ 热歌榜",
                        ck_opt.as_deref(),
                    );
                    let pls_fut = async {
                        if !qq_ck.trim().is_empty() {
                            qq_api::fetch_user_playlists(&qq_ck).await.ok()
                        } else {
                            None
                        }
                    };
                    let (r_res, s_res, p_res) = tokio::join!(radio_fut, songs_fut, pls_fut);
                    if get_active_playback_backend() != backend {
                        return;
                    }
                    if let Ok((shelves, cards)) = r_res {
                        let mapped = cards
                            .into_iter()
                            .map(|c| MediaCardItem {
                                id: c.id,
                                kind: c.kind,
                                title: c.title,
                                subtitle: c.subtitle,
                                description: c.description,
                                artwork_url: c.artwork_url,
                                badge: c.badge,
                                track_input: None,
                            })
                            .collect();
                        let _ = tx.send(AsyncMsg::BackendRadioLoaded {
                            backend,
                            shelves,
                            cards: mapped,
                        });
                    }
                    if let Ok(det) = s_res {
                        let _ = tx.send(AsyncMsg::LibrarySongsLoaded {
                            backend,
                            epoch: 0,
                            songs: det.tracks,
                        });
                    }
                    if let Some(pls) = p_res {
                        let mapped: Vec<MediaCardItem> = pls
                            .into_iter()
                            .map(|c| MediaCardItem {
                                id: c.id,
                                kind: c.kind,
                                title: c.title,
                                subtitle: c.subtitle,
                                description: c.description,
                                artwork_url: c.artwork_url,
                                badge: c.badge,
                                track_input: None,
                            })
                            .collect();
                        let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                            backend,
                            epoch: sidebar_epoch,
                            route_key: "playlists".to_string(),
                            cards: mapped,
                        });
                    }
                    Self::post_ui_wake(hwnd);
                }
                PlaybackBackend::KuGou => {
                    let ck_opt = non_empty_opt(&kg_ck);
                    let radio_fut = kugou_api::fetch_radio_stations(ck_opt.as_deref());
                    let pls_fut = async {
                        if kugou_api::parse_kugou_cookie(&kg_ck).has_auth() {
                            kugou_api::fetch_user_playlists(&kg_ck).await.ok()
                        } else {
                            None
                        }
                    };
                    let (r_res, p_res) = tokio::join!(radio_fut, pls_fut);
                    if get_active_playback_backend() != backend {
                        return;
                    }
                    if let Ok(cards) = r_res {
                        let mapped: Vec<MediaCardItem> = cards
                            .iter()
                            .map(|c| MediaCardItem {
                                id: c.id.clone(),
                                kind: c.kind.clone(),
                                title: c.title.clone(),
                                subtitle: c.subtitle.clone(),
                                description: c.description.clone(),
                                artwork_url: c.artwork_url.clone(),
                                badge: c.badge.clone(),
                                track_input: None,
                            })
                            .collect();
                        let shelf = EditorialShelf {
                            title: "酷狗推荐电台".to_string(),
                            subtitle: "点击立即播放对应电台".to_string(),
                            kind: EditorialShelfKind::RadioStationRow,
                            items: cards.iter().map(|c| c.to_editorial_item()).collect(),
                        };
                        let _ = tx.send(AsyncMsg::BackendRadioLoaded {
                            backend,
                            shelves: vec![shelf],
                            cards: mapped,
                        });
                    }
                    if let Some(pls) = p_res {
                        let mapped: Vec<MediaCardItem> = pls
                            .into_iter()
                            .map(|p| MediaCardItem {
                                id: p.id,
                                kind: "kg-playlist".to_string(),
                                title: p.name,
                                subtitle: format!("{} 首", p.count),
                                description: String::new(),
                                artwork_url: p.artwork_url,
                                badge: None,
                                track_input: None,
                            })
                            .collect();
                        let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                            backend,
                            epoch: sidebar_epoch,
                            route_key: "playlists".to_string(),
                            cards: mapped,
                        });
                    }
                    Self::post_ui_wake(hwnd);
                }
                PlaybackBackend::Local => {
                    if let Ok(tracks) = local_media::fetch_radio_tracks(&local_sources).await {
                        if get_active_playback_backend() == backend && !tracks.is_empty() {
                            let shelf = build_local_radio_shelf(&tracks);
                            let _ = tx.send(AsyncMsg::BackendRadioLoaded {
                                backend,
                                shelves: vec![shelf],
                                cards: Vec::new(),
                            });
                            Self::post_ui_wake(hwnd);
                        }
                    }
                }
                PlaybackBackend::Bilibili => {
                    let ck_opt = non_empty_opt(&bili_ck);
                    let radio_fut = bilibili_api::fetch_radio_bundle(ck_opt.as_deref());
                    let fav_fut = async {
                        if !bili_ck.trim().is_empty() {
                            bilibili_api::fetch_user_favorites(&bili_ck).await.ok()
                        } else {
                            None
                        }
                    };
                    let (r_res, f_res) = tokio::join!(radio_fut, fav_fut);
                    if get_active_playback_backend() != backend {
                        return;
                    }
                    let (station_covers, tracks) = r_res.unwrap_or_default();
                    let (shelves, cards) =
                        build_bili_radio_payload_with_covers(&tracks, &station_covers);
                    let _ = tx.send(AsyncMsg::BackendRadioLoaded {
                        backend,
                        shelves,
                        cards,
                    });
                    if let Some(favs) = f_res {
                        let mapped = build_bili_sidebar_playlists(favs);
                        let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                            backend,
                            epoch: sidebar_epoch,
                            route_key: "playlists".to_string(),
                            cards: mapped,
                        });
                    }
                    Self::post_ui_wake(hwnd);
                }
                PlaybackBackend::Spotify => {
                    if sp_tok.trim().is_empty() && !spotify_api::has_saved_session() {
                        return;
                    }
                    let radio_fut = spotify_api::fetch_radio_tracks(&sp_tok);
                    let pls_fut = spotify_api::fetch_user_library_playlists(&sp_tok);
                    let songs_fut = spotify_api::fetch_user_saved_tracks(&sp_tok);
                    let (r_res, p_res, s_res) = tokio::join!(radio_fut, pls_fut, songs_fut);
                    if get_active_playback_backend() != backend {
                        return;
                    }
                    if let Ok(tracks) = r_res {
                        if !tracks.is_empty() {
                            let shelf = build_spotify_radio_shelf(&tracks);
                            let _ = tx.send(AsyncMsg::BackendRadioLoaded {
                                backend,
                                shelves: vec![shelf],
                                cards: Vec::new(),
                            });
                        }
                    }
                    if let Ok(pls) = p_res {
                        let mapped: Vec<MediaCardItem> =
                            pls.into_iter().map(spotify_card_to_media_card).collect();
                        let _ = tx.send(AsyncMsg::SidebarPlaylistsLoaded {
                            backend,
                            epoch: sidebar_epoch,
                            playlists: mapped.clone(),
                        });
                        let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                            backend,
                            epoch: sidebar_epoch,
                            route_key: "playlists".to_string(),
                            cards: mapped,
                        });
                    }
                    if let Ok(songs) = s_res {
                        let _ = tx.send(AsyncMsg::LibrarySongsLoaded { backend, epoch: 0, songs });
                    }
                    Self::post_ui_wake(hwnd);
                }
                PlaybackBackend::CustomSource
                | PlaybackBackend::ApplePodcasts
                | PlaybackBackend::ExternalSmtc => {}
            }
        });
    }

    /// Returns `true` when any high-refresh interactive animation, spring, scroll, Lyrics, or Visualizer is active.
    pub fn has_active_ui_motion(&self) -> bool {
        self.has_settling_motion_fade || self.has_active_ui_motion_excluding_motion_fade()
    }

    pub(in crate::app_ui) fn has_active_ui_motion_excluding_motion_fade(&self) -> bool {
        self.ui_moves(true)
    }

    /// `video` tells whether a playing Bilibili video counts.
    fn ui_moves(&self, video: bool) -> bool {
        if self.playback_loading
            || self.active_drag.is_some()
            || self.playlist_diff_anim.is_some()
            || self.detail_load_fx.is_animating(
                matches!(self.route, PageRoute::ContainerDetail { .. }),
                self.detail_loading,
                self.settings.reduce_motion,
            )
            || self
                .page_scrollbar
                .is_animating(matches!(self.active_drag, Some(ActiveDrag::PageScrollbar { .. })))
            || self.sidebar_scrollbar.is_animating(false)
            || self
                .alpha_index
                .is_animating(matches!(self.active_drag, Some(ActiveDrag::AlphaIndexScrub(_))))
            || self.window_transition.is_active()
            || self.win_max_trans < 0.998
            || self.cover_launch_anim.is_some()
            || self.cover_return_anim.is_some()
            || (self.last_glass_refraction_blend > 0.004
                && self.last_glass_refraction_blend < 0.996)
            || self.detail_refresh_anim.is_active()
            || self.sidebar_refresh_anim.is_active()
            || (!self.settings.reduce_motion && self.is_showing_loading_skeleton())
        {
            return true;
        }
        if self.player_ui_moves() {
            return true;
        }
        if self.route == PageRoute::Settings
            && (self.settings_nav.is_animating()
                || scroll_is_moving(
                    self.apple_park_preview_scroll_y,
                    self.apple_park_preview_scroll_vel_y,
                    self.apple_park_preview_scroll_target_y,
                )
                || (self.settings_nav.active_detail == Some(settings_nav::SettingsDetailPage::Plugins)
                    && self.plugins_ui.has_settling_anims()))
        {
            return true;
        }
        if self.library_page_anim_active() {
            return true;
        }
        if (self.route == PageRoute::Visualizer && !self.show_lyrics_overlay)
            || self.show_lyrics_overlay
        {
            return true;
        }
        if self.route_trans < 0.998 {
            return true;
        }
        let want_lyr = if self.show_lyrics_overlay { 1.0f32 } else { 0.0f32 };
        if (self.lyrics_open_spring.value - want_lyr).abs() > 0.004
            || self.lyrics_open_spring.velocity.abs() > 0.02
        {
            return true;
        }
        if !self.sidebar_open_spring.is_settled_norm()
            || !self.sec_library_spring.is_settled_norm()
            || !self.sec_playlists_spring.is_settled_norm()
            || !self.sec_bili_seasons_spring.is_settled_norm()
            || !self.sec_ne_sub_playlists_spring.is_settled_norm()
            || !self.sidebar_edit_spring.is_settled_norm()
            || !self.sidebar_sel_y_spring.is_settled()
            || !self.sidebar_sel_alpha_spring.is_settled_norm()
            || !self.minimal_sec_discover_spring.is_settled_norm()
            || !self.minimal_sec_library_spring.is_settled_norm()
            || !self.minimal_sec_playlists_spring.is_settled_norm()
            || !self.minimal_sec_bili_seasons_spring.is_settled_norm()
            || !self.minimal_sec_ne_sub_playlists_spring.is_settled_norm()
        {
            return true;
        }
        if scroll_is_moving(
            self.minimal_scroll_y,
            self.minimal_scroll_vel_y,
            self.minimal_scroll_target_y,
        ) || self.page_scroll_is_moving()
            || self.wheel_glide.is_moving()
            || self.page_fade_pending
            || self.page_fade_t > 0.0
        {
            return true;
        }
        if self.shelves.is_animating() {
            return true;
        }
        if (self.compact_tab_init
            && (!self.compact_tab_x.is_at_rest() || !self.compact_tab_w.is_at_rest()))
            || !self.compact_tab_drag_lift.is_at_rest()
            || matches!(self.active_drag, Some(ActiveDrag::CompactTabBar { .. }))
            || self.theme_crossfade_t > 0.004
            || self.theme_crossfade_pending_capture
        {
            return true;
        }
        if self.side_scrolls_are_moving() || self.detail_ui.is_animating() {
            return true;
        }
        if self.has_active_queue_popover_scroll()
            || self.has_active_output_device_popover_scroll()
            || self.has_active_listen_together_scroll()
            || self.comments_modal.is_animating()
            || self.bili_video_stage.is_animating(
                video
                    && self.smtc.status == "Playing"
                    && (self.bili_video_engine.is_active()
                        || (self.bili_video_stage.danmaku_enabled
                            && !self.bili_video_stage.danmaku_items.is_empty())),
                self.settings.reduce_motion,
            )
            || (self.settings.playback_backend == PlaybackBackend::Bilibili
                && (self.bili_home.feed_loading
                    || self.bili_social.msg_loading
                    || self.bili_social.dyn_loading
                    || self.bili_social.fav_loading))
        {
            return true;
        }
        if self.has_settling_hover
            || self.has_settling_toggle
            || self.has_active_glass_motion
        {
            return true;
        }
        if self.settings_overlay_is_animating()
            || self.has_active_overlay_motion()
            || self.has_active_album_bg_motion()
        {
            return true;
        }
        if self
            .art_fading_until
            .is_some_and(|t| Instant::now() < t)
            || !self.pending_art_uploads.is_empty()
            || !self.pending_art_bytes.is_empty()
        {
            return true;
        }
        if (self.route == PageRoute::LibAlbums
            && self.albums_cover_flow
            && (self.cover_flow_index - (self.cover_flow_target as f32)).abs() > 0.004)
            || (self.route == PageRoute::LibPlaylists
                && self.playlists_cover_flow
                && (self.playlists_cover_flow_index - (self.playlists_cover_flow_target as f32))
                    .abs()
                    > 0.004)
        {
            return true;
        }
        false
    }

    /// Returns `(dxgi_sync_interval, resolved_hz, software_interval_ns)` for the current active page,
    /// monitor refresh rate, window focus state, and independent Visualizer/Lyrics settings.
    pub fn sync_perf_monitor_window(&mut self) {
        let on = self.settings.perf_monitor_overlay_enabled;
        crate::perf_monitor::set_enabled(on && self.wake_hwnd != 0);
        self.perf_window
            .set_visible(self.wake_hwnd, on, self.settings.language);
    }

    pub fn effective_frame_pacing(&self) -> (u32, u32, Option<u64>) {
        let pacing = self.page_frame_pacing();
        if pacing.1 < 12 && self.tooltip.wake_ms().is_some() {
            // The slowest rates would show the label of a button late.
            return (0, 12, Some(83_000_000));
        }
        pacing
    }

    fn page_frame_pacing(&self) -> (u32, u32, Option<u64>) {
        let mon = self.current_monitor_hz.clamp(30, 500);
        if self.window_transition.is_active() {
            return resolve_cap_sync_and_hz(FpsCap::VSync, mon, 120);
        }
        if self.show_lyrics_overlay || self.lyrics_open_spring.value > 0.004 {
            let focused = resolve_cap_sync_and_hz(
                self.settings.lyrics_fps_cap,
                mon,
                self.settings.lyrics_custom_fps,
            );
            // I.2: When on Lyrics page & unfocused visible (`!focused && !minimized`), ALWAYS drive
            // Present with `sync_interval = 0` and pace solely via the single monotonic high-res
            // waitable timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`) to eliminate `Present(1, 0)` +
            // `hr_timer` beat-frequency jitter, and NEVER force choppy 24 Hz stutter on paused/playing
            // animating/scrolling/motion-playing Lyrics!
            if self.comments_modal.open
                && !self.comments_modal.is_animating()
                && self.comments_modal.open_t >= 0.999
                && !self.has_active_overlay_motion()
            {
                let target_hz = focused.1.min(20).max(1);
                return (0, target_hz, Some(1_000_000_000u64 / target_hz as u64));
            }
            if !self.is_window_focused && !self.is_window_minimized {
                let target_hz = if self.settings.lyrics_limit_unfocused_fps {
                    let adap_hz = resolve_adaptive_60_72_hz(mon);
                    focused.1.min(adap_hz)
                } else {
                    focused.1
                }
                .max(30);
                let period_ns = 1_000_000_000u64 / (target_hz as u64);
                return (0, target_hz, Some(period_ns));
            }
            return focused;
        }
        if self.route == PageRoute::Visualizer {
            let pure_silent_ambient = !audio_viz::is_audio_currently_active()
                && self.smtc.status != "Playing"
                && !self.viz_state.has_settling_motion()
                && self.viz_state.ambient_blend() > 0.5;
            if self.settings.viz_fps_cap == FpsCap::VSync
                && mon > 72
                && (!self.is_window_focused || pure_silent_ambient)
            {
                let adap_hz = resolve_adaptive_60_72_hz(mon);
                return resolve_cap_sync_and_hz(FpsCap::Adaptive60_72, mon, adap_hz);
            }
            return resolve_cap_sync_and_hz(
                self.settings.viz_fps_cap,
                mon,
                self.settings.viz_custom_fps,
            );
        }
        // Without danmaku only the picture moves: each decoded frame wakes the window by itself, so
        // the page is not redrawn at the full rate of a fast monitor for a 30 fps video. At 60 Hz
        // there is little to save, and every refresh keeps a 60 fps video even.
        let picture_leads = mon > 72
            && self.bili_video_stage.open
            && !self.bili_video_stage.danmaku_on_screen
            && self.smtc.status == "Playing"
            && self.bili_video_engine.has_frame();
        if self.has_settling_motion_fade || self.ui_moves(!picture_leads) {
            return resolve_cap_sync_and_hz(FpsCap::VSync, mon, 120);
        }
        if picture_leads {
            return (0, 30, Some(33_000_000));
        }
        if self.has_active_custom_bg_animation {
            let adap_hz = resolve_adaptive_60_72_hz(mon);
            return resolve_cap_sync_and_hz(FpsCap::Adaptive60_72, mon, adap_hz);
        }
        if self.has_active_mini_player_marquee() {
            let adap_hz = resolve_adaptive_60_72_hz(mon);
            return resolve_cap_sync_and_hz(FpsCap::Adaptive60_72, mon, adap_hz);
        }
        // R4 Cadence Alignment: align settled Home playback tick to `motion_art.active_cadence_ms()`
        // (`42ms` / 24 Hz when >=5 motion slots active, `33ms` / 30 Hz when <=4 slots active)
        // instead of decoupled 30 Hz spinning against 23.8 Hz video!
        if self.route == PageRoute::Home && !self.show_lyrics_overlay {
            let motion_active = self.effective_home_motion_enabled()
                && self.is_window_focused
                && self.motion_art.has_active_playing_slots();
            if motion_active {
                let cad_ms = self.motion_art.active_cadence_ms().clamp(16, 100);
                let hz = ((1000.0 / (cad_ms as f32)).round() as u32).clamp(15, 60);
                return (0, hz, Some(cad_ms * 1_000_000));
            }
            if self.smtc.status == "Playing" {
                let sidebar_eq =
                    self.settings.live_eq_icon_spectrum && self.last_sidebar_eq_rect.is_some();
                if (sidebar_eq || !self.shelves.bars.is_empty()) && !self.settings.reduce_motion {
                    let cad_ms = self.motion_art.active_cadence_ms().clamp(33, 60);
                    let hz = ((1000.0 / (cad_ms as f32)).round() as u32).clamp(15, 60);
                    return (0, hz, Some(cad_ms * 1_000_000));
                }
                return (0, 8, Some(125_000_000));
            }
        }
        // P0-4: Non-Home settled playback cadence — avoid locked 30 FPS full-screen redraws on idle
        // Settings / Library / scrolled ContainerDetail pages when no motion video, spinner, or visible
        // animated EQ icon is active!
        if !self.show_lyrics_overlay && self.route != PageRoute::Home {
            let needs_spinner_or_fx = self.playback_loading
                || self.playlist_diff_anim.is_some()
                || self.cover_launch_anim.is_some()
                || self.cover_return_anim.is_some()
                || (self.route == PageRoute::Search
                    && self.search_loading
                    && !self.settings.reduce_motion);
            if needs_spinner_or_fx {
                return (0, 30, Some(33_000_000));
            }
            let detail_motion_visible = matches!(self.route, PageRoute::ContainerDetail { .. })
                && self.is_window_focused
                && self.settings.motion_artwork_enabled
                && !self.settings.reduce_motion
                && self.last_detail_motion_url.is_some()
                && self
                    .last_detail_hero_rect
                    .is_some_and(|hr| hr.bottom() > 0.0);
            if detail_motion_visible {
                return (0, 24, Some(42_000_000));
            }
            if self.smtc.status == "Playing" {
                let eq_visible = self.is_window_focused
                    && !self.settings.reduce_motion
                    && ((self.settings.live_eq_icon_spectrum
                        && self.last_sidebar_eq_rect.is_some())
                        || self.last_visible_playing_row_rect.is_some());
                if eq_visible {
                    return (0, 24, Some(42_000_000));
                }
                return (0, 4, Some(250_000_000));
            }
        }
        (0, 30, Some(33_000_000))
    }

    pub fn pause_motion_art_for_minimize(&mut self) {
        self.is_window_minimized = true;
        self.motion_art.set_global_enabled(false);
        self.bili_video_engine.set_hidden(true);
        // The page is a process of its own that goes on animating unless told; the next frame after
        // a restore shows it again.
        self.lyrics_webview_host.set_visible(false);
        self.update_viz_subscription();
    }

    pub fn resume_from_minimize(&mut self) {
        self.is_window_minimized = false;
        self.bili_video_engine.set_hidden(false);
        self.motion_art.set_global_enabled(
            self.effective_home_motion_enabled() || self.effective_lyrics_motion_enabled(),
        );
        self.update_viz_subscription();
    }

    /// Whether the visualizer page draws its segmented control at the moment.
    pub(in crate::app_ui) fn viz_switcher_in_view(&self) -> bool {
        self.route == PageRoute::Visualizer
            && !self.show_lyrics_overlay
            && !self.minimal_mode
            && ((self.viz_state.style.is_instrument() && !self.is_window_fullscreen)
                || self.immersive_viz_hud_alpha > 0.02)
    }

    /// The pointer hides together with the controls of the full-screen visualizer.
    pub fn should_hide_viz_cursor(&self) -> bool {
        self.route == PageRoute::Visualizer
            && !self.show_lyrics_overlay
            && self.is_window_fullscreen
            && self.immersive_viz_hud_alpha <= 0.02
            && self.mouse_pos.0 >= 0.0
    }

    pub fn needs_continuous_animation(&self) -> bool {
        self.moves_besides_playback()
            || (!self.is_window_minimized
                && (self.smtc.status == "Playing" || self.eq_bars_smooth.iter().any(|&v| v > 0.015)))
    }

    /// Anything that needs further frames, apart from the spectrum icons and playback progress.
    pub(in crate::app_ui) fn moves_besides_playback(&self) -> bool {
        if self.is_window_minimized {
            return false;
        }
        if self.window_transition.is_active()
            || self.lyrics_webview_host.is_mounting()
            || self.key_focus.is_waiting()
        {
            return true;
        }
        if self.playback_loading
            || self.playlist_diff_anim.is_some()
            || self.detail_load_fx.is_animating(
                matches!(self.route, PageRoute::ContainerDetail { .. }),
                self.detail_loading,
                self.settings.reduce_motion,
            )
            || self
                .page_scrollbar
                .is_animating(matches!(self.active_drag, Some(ActiveDrag::PageScrollbar { .. })))
            || self.sidebar_scrollbar.is_animating(false)
            || self
                .alpha_index
                .is_animating(matches!(self.active_drag, Some(ActiveDrag::AlphaIndexScrub(_))))
            || self.am_sync_running
            || self.is_playlist_transfer_in_flight()
            || self.active_playlist_transfer_progress().is_some()
            || crate::custom_sources::downloader::overall_download_progress().is_some()
            || self.update_modal.as_ref().is_some_and(|m| m.downloading)
        {
            return true;
        }
        if self.player_ui_moves() {
            return true;
        }
        if self.route == PageRoute::Settings
            && (self.settings_nav.is_animating()
                || scroll_is_moving(
                    self.apple_park_preview_scroll_y,
                    self.apple_park_preview_scroll_vel_y,
                    self.apple_park_preview_scroll_target_y,
                )
                || (self.settings_nav.active_detail == Some(settings_nav::SettingsDetailPage::Plugins)
                    && self.plugins_ui.has_settling_anims()))
        {
            return true;
        }
        if self.library_page_anim_active() {
            return true;
        }
        if self.route_trans < 0.998 {
            return true;
        }
        let want_lyr = if self.show_lyrics_overlay { 1.0f32 } else { 0.0f32 };
        if (self.lyrics_open_spring.value - want_lyr).abs() > 0.004
            || self.lyrics_open_spring.velocity.abs() > 0.02
        {
            return true;
        }
        if !self.sidebar_open_spring.is_settled_norm()
            || !self.sec_library_spring.is_settled_norm()
            || !self.sec_playlists_spring.is_settled_norm()
            || !self.sec_bili_seasons_spring.is_settled_norm()
            || !self.sec_ne_sub_playlists_spring.is_settled_norm()
            || !self.sidebar_edit_spring.is_settled_norm()
            || !self.sidebar_sel_y_spring.is_settled()
            || !self.sidebar_sel_alpha_spring.is_settled_norm()
            || !self.minimal_sec_discover_spring.is_settled_norm()
            || !self.minimal_sec_library_spring.is_settled_norm()
            || !self.minimal_sec_playlists_spring.is_settled_norm()
            || !self.minimal_sec_bili_seasons_spring.is_settled_norm()
            || !self.minimal_sec_ne_sub_playlists_spring.is_settled_norm()
        {
            return true;
        }
        if scroll_is_moving(
            self.minimal_scroll_y,
            self.minimal_scroll_vel_y,
            self.minimal_scroll_target_y,
        ) || self.page_scroll_is_moving()
            || self.wheel_glide.is_moving()
            || self.page_fade_pending
            || self.page_fade_t > 0.0
        {
            return true;
        }
        if self.shelves.is_animating() {
            return true;
        }
        if (self.compact_tab_init
            && (!self.compact_tab_x.is_at_rest() || !self.compact_tab_w.is_at_rest()))
            || !self.compact_tab_drag_lift.is_at_rest()
            || matches!(self.active_drag, Some(ActiveDrag::CompactTabBar { .. }))
            || self.theme_crossfade_t > 0.004
            || self.theme_crossfade_pending_capture
        {
            return true;
        }
        if self.side_scrolls_are_moving() || self.detail_ui.is_animating() {
            return true;
        }
        if self.has_active_queue_popover_scroll()
            || self.has_active_output_device_popover_scroll()
            || self.has_active_listen_together_scroll()
            || self.comments_modal.is_animating()
            || self.bili_video_stage.is_animating(
                self.smtc.status == "Playing"
                    && (self.bili_video_engine.is_active()
                        || (self.bili_video_stage.danmaku_enabled
                            && !self.bili_video_stage.danmaku_items.is_empty())),
                self.settings.reduce_motion,
            )
            || (self.settings.playback_backend == PlaybackBackend::Bilibili
                && (self.bili_home.feed_loading
                    || self.bili_social.msg_loading
                    || self.bili_social.dyn_loading
                    || self.bili_social.fav_loading))
        {
            return true;
        }
        if self.has_settling_hover
            || self.has_settling_toggle
            || self.has_active_glass_motion
            || self.has_active_custom_bg_animation
            || self.has_settling_motion_fade
            || {
                let ga = self.perf_policy_engine.glass_refraction_alpha();
                ga > 0.004 && ga < 0.996
            }
        {
            return true;
        }
        if self.route == PageRoute::Home
            && !self.show_lyrics_overlay
            && self.is_window_focused
            && self.effective_home_motion_enabled()
            && !self.visible_home_motion_targets.is_empty()
            && self.last_home_scroll_at.elapsed() < std::time::Duration::from_millis(90)
        {
            return true;
        }
        if self.settings_overlay_is_animating()
            || self.has_active_overlay_motion()
            || self.has_active_album_bg_motion()
        {
            return true;
        }
        if self
            .art_fading_until
            .is_some_and(|t| Instant::now() < t)
            || !self.pending_art_uploads.is_empty()
            || !self.pending_art_bytes.is_empty()
        {
            return true;
        }
        if self.detail_refresh_anim.is_active() || self.sidebar_refresh_anim.is_active() {
            return true;
        }
        if !self.show_lyrics_overlay
            && (self.sidebar_playlists_refreshing
                || self.is_showing_loading_skeleton()
                || (self.route == PageRoute::Search && self.search_loading)
                || (self.route == PageRoute::LocalMusic
                    && (self.local_scanning || self.local_cover_match_running)))
            && !self.settings.reduce_motion
        {
            return true;
        }
        if self.win_max_trans < 0.998
            || self.cover_launch_anim.is_some()
            || self.cover_return_anim.is_some()
        {
            return true;
        }
        if (self.route == PageRoute::LibAlbums
            && self.albums_cover_flow
            && (self.cover_flow_index - (self.cover_flow_target as f32)).abs() > 0.004)
            || (self.route == PageRoute::LibPlaylists
                && self.playlists_cover_flow
                && (self.playlists_cover_flow_index - (self.playlists_cover_flow_target as f32))
                    .abs()
                    > 0.004)
        {
            return true;
        }
        if self.show_lyrics_overlay {
            if !self.effective_lyrics_view_engine().is_builtin()
                && !self.settings.reduce_motion
                && (self.smtc.status == "Playing"
                    || self.lyrics_canvas_host.front().background_viz_id.is_some())
            {
                return true;
            }
            if self.should_play_lyrics_motion_cover() && self.last_lyrics_motion_url.is_some() {
                return true;
            }
            if self
                .lyrics_view
                .has_active_animation(self.lyrics_loading, self.settings.reduce_motion)
            {
                return true;
            }
            if self.lyrics_view.needs_bottom_pill_idle_timer()
                && self.last_mouse_move_at.elapsed().as_secs_f32() < 3.0
            {
                return true;
            }
            if (self.settings.lyrics_immersive_mode || self.is_window_fullscreen)
                && self.last_mouse_move_at.elapsed().as_secs_f32() < 3.0
            {
                return true;
            }
            if (self.lyrics_view.cover_scale - 0.83).abs() > 0.005 {
                return true;
            }
            // Lines only step while there are lyrics to step.
            if self.current_lyrics.is_some() && self.lyrics_view.animator.is_moving() {
                return true;
            }
        }
        if !self.show_lyrics_overlay && self.has_active_mini_player_marquee() {
            return true;
        }
        if self.route == PageRoute::Visualizer
            && !self.show_lyrics_overlay
            && (!self.viz_state.style.is_instrument() || self.is_window_fullscreen)
        {
            let idle_limit = if self.is_window_fullscreen { 6.4 } else { 3.2 };
            if (self.immersive_viz_hud_alpha > 0.004 && self.immersive_viz_hud_alpha < 0.996)
                || (self.immersive_viz_hud_alpha > 0.01
                    && (!self.settings.reduce_motion || self.is_window_fullscreen)
                    && self.last_mouse_move_at.elapsed().as_secs_f32() < idle_limit)
            {
                return true;
            }
        }
        // The segment only slides while it is drawn.
        if self.viz_switcher_in_view() && self.viz_state.has_switcher_motion() {
            return true;
        }
        if self.route == PageRoute::Visualizer
            && !self.show_lyrics_overlay
            && !(self.viz_state.style == VizStyle::AudioInspector
                && audio_viz::is_inspector_paused())
        {
            if audio_viz::is_audio_currently_active() || self.smtc.status == "Playing" {
                return true;
            }
            if self.latest_viz_snap.spectrum_32.iter().any(|&v| v > 0.008)
                || self.latest_viz_snap.peaks_64.iter().any(|&v| v > 0.01)
                || self.viz_state.has_settling_motion()
                || self.viz_state.wants_ambient_frame(self.settings.reduce_motion)
            {
                return true;
            }
        }
        false
    }

    /// The mouse cursor gets out of the way in full screen once the pointer has rested a while.
    pub fn should_hide_idle_cursor(&self) -> bool {
        self.should_hide_video_cursor()
            || self.should_hide_viz_cursor()
            || (self.show_lyrics_overlay
                && self.is_window_fullscreen
                && self.lyrics_open_spring.value > 0.99
                && self.mouse_pos.0 >= 0.0
                && self.mouse_pos.1 >= 0.0
                && self.last_mouse_move_at.elapsed().as_secs_f32() > 2.4
                && self.active_drag.is_none()
                && self.context_menu.is_none()
                && !self.has_blocking_modal_above_lyrics())
    }

    /// Returns true if `(lx, ly)` (logical DIP) hovers an interactive button, input box, or slider.
    /// Used by `WM_NCHITTEST` (so empty immersive top-bar drags window while buttons remain clickable)
    /// and `WM_SETCURSOR` (for crisp pointer cursor feedback).
    pub fn is_interactive_at(&self, lx: f32, ly: f32) -> bool {
        if self.center_prompt_open() || self.artist_picker_modal.is_some() {
            return true;
        }
        if self.comments_modal.open {
            return self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| hr.rect.contains(lx, ly))
                .is_some_and(|hr| match &hr.action {
                    UiAction::Comments(CommentsModalAction::Close) => {
                        self.comments_modal.modal_rect.contains(lx, ly)
                    }
                    UiAction::Comments(CommentsModalAction::CloseDropdown) => false,
                    UiAction::Comments(_) => true,
                    _ => false,
                });
        }
        if self.bili_video_stage.open {
            if self.bili_video_stage.player_rect.contains(lx, ly) {
                return true;
            }
            return self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| hr.rect.contains(lx, ly))
                .is_some_and(|hr| !matches!(hr.action, UiAction::SwallowClick));
        }
        if self.show_lyrics_overlay {
            if self.center_prompt_open()
                || self.artist_picker_modal.is_some()
                || self.context_menu.is_some()
                || self.listen_together.modal_open
                || self.update_modal.is_some()
                || self.whats_new_modal.is_some()
            {
                return true;
            }
            return self
                .lyrics_view
                .hit_zones
                .iter()
                .any(|hz| hz.rect.contains(lx, ly))
                || (matches!(
                    self.effective_lyrics_view_engine(),
                    crate::plugins::lyrics_canvas::LyricsViewEngine::Canvas { .. }
                ) && self.lyrics_canvas_host.is_interactive_at(lx, ly));
        }
        if self.output_device_popover_visible_in_main()
            || self.show_settings_overlay
            || self.transfer_modal.is_some()
            || self.local_folder_modal.is_some()
            || self.listen_together.modal_open
            || self.update_modal.is_some()
            || self.whats_new_modal.is_some()
        {
            return true;
        }

        if self.search_box_rect.contains(lx, ly) {
            return true;
        }
        if self.route == PageRoute::Settings && self.token_box_rect.contains(lx, ly) {
            return true;
        }
        if self.route == PageRoute::Settings
            && self.nas_editor.open
            && self.nas_editor.field_rects.iter().any(|r| r.contains(lx, ly))
        {
            return true;
        }
        if self.route == PageRoute::Visualizer
            && !self.narrow_sidebar_overlay_open
            && !self.show_queue_popover
            && !self.show_more_popover
            && !self.show_sidebar_footer_popover
        {
            if self
                .viz_state
                .hit_zones
                .iter()
                .any(|hz| !hz.is_stage_backdrop && hz.rect.contains(lx, ly))
            {
                return true;
            }
        }
        self.hit_regions
            .iter()
            .rev()
            .find(|hr| hr.rect.contains(lx, ly))
            .is_some_and(|hr| !matches!(hr.action, UiAction::SwallowClick))
    }

    /// Whether a click at `(lx, ly)` does something, for the hand cursor. Unlike
    /// `is_interactive_at`, only what lies on top counts, and not the area around a dialog.
    pub fn wants_hand_cursor_at(&self, lx: f32, ly: f32) -> bool {
        if self.show_settings_overlay && !self.settings_overlay_has_child_modal() {
            return self.settings_overlay_is_interactive_at(lx, ly);
        }
        let on_lyrics =
            self.show_lyrics_overlay && !self.has_blocking_modal() && self.context_menu.is_none();
        if on_lyrics {
            return self.is_interactive_at(lx, ly);
        }
        match self.hit_regions.iter().rev().find(|h| h.rect.contains(lx, ly)) {
            Some(h) => {
                !matches!(h.action, UiAction::SwallowClick)
                    && !(h.rect.w >= self.last_win_w - 1.0 && h.rect.h >= self.last_win_h - 1.0)
            }
            None => {
                self.route == PageRoute::Visualizer
                    && !self.bili_video_stage.open
                    && self.is_interactive_at(lx, ly)
            }
        }
    }

    /// Whether the maximise button lies at `(lx, ly)`. Windows 11 shows its snap layouts there.
    pub fn is_maximize_button_at(&self, lx: f32, ly: f32) -> bool {
        if self.show_settings_overlay || self.has_blocking_modal() || self.context_menu.is_some() {
            return false;
        }
        if self.show_lyrics_overlay {
            let top = self.lyrics_view.hit_zones.iter().rev().find(|z| z.rect.contains(lx, ly));
            return top.is_some_and(|z| matches!(z.action, LyricsHitAction::WinToggleMaximize));
        }
        let top = self.hit_regions.iter().rev().find(|h| h.rect.contains(lx, ly));
        top.is_some_and(|h| matches!(h.action, UiAction::WindowToggleMaximize))
    }

    /// Whether `(lx, ly)` lies on text that can be edited (`IDC_IBEAM`).
    pub fn is_text_cursor_at(&self, lx: f32, ly: f32) -> bool {
        if self.show_settings_overlay && !self.settings_overlay_has_child_modal() {
            let panel = self.settings_overlay_rect;
            return self
                .settings_overlay_surface
                .as_ref()
                .is_some_and(|s| s.is_text_field_at(lx - panel.x, ly - panel.y));
        }
        if self.native_am_login.open {
            let rects = &self.native_am_login.field_rects;
            if self.native_am_login.awaiting_two_factor {
                if rects[2].contains(lx, ly) {
                    return true;
                }
            } else if rects[0].contains(lx, ly) || rects[1].contains(lx, ly) {
                return true;
            }
        }
        if let Some(ref m) = self.metadata_editor {
            return m.field_rects.iter().any(|r| r.contains(lx, ly));
        }
        if self
            .local_playlist_dialog
            .as_ref()
            .is_some_and(|d| d.input_rect.contains(lx, ly))
        {
            return true;
        }
        if !self.show_lyrics_overlay
            && self
                .hit_regions
                .iter()
                .rev()
                .find(|h| h.rect.contains(lx, ly))
                .is_some_and(|h| is_text_field_action(&h.action))
        {
            return true;
        }
        if self.show_lyrics_overlay
            || self.center_prompt_open()
            || self.artist_picker_modal.is_some()
            || self.output_device_popover_visible_in_main()
        {
            return false;
        }
        if self.route == PageRoute::Settings
            && self.nas_editor.open
            && self.nas_editor.field_rects.iter().any(|r| r.contains(lx, ly))
        {
            return true;
        }
        if !self.search_box_rect.contains(lx, ly) {
            return false;
        }
        if !self.search_query.is_empty() && lx >= self.search_box_rect.right() - sidebar::SEARCH_CLEAR_W {
            return false;
        }
        lx >= self.search_box_rect.x + 28.0
    }

    pub fn has_nas_editor_focus(&self) -> bool {
        self.route == PageRoute::Settings
            && self.nas_editor.open
            && self.nas_editor.focused_field.is_some()
    }

    pub fn blur_nas_editor(&mut self) {
        self.nas_editor.focused_field = None;
    }

    #[inline]
    pub fn playhead_anchor_snapshot(&self) -> (f64, Instant) {
        (self.playhead_anchor_sec, self.playhead_anchor_inst)
    }

    #[inline]
    pub fn has_pending_artwork(&self) -> bool {
        !self.pending_art.is_empty()
    }

    pub fn record_track_motion_video_result(
        &mut self,
        track_key: String,
        video_url: Option<String>,
    ) {
        self.pending_motion_tracks.remove(&track_key);
        if self
            .track_motion_task_abort
            .as_ref()
            .is_some_and(|(k, _)| k == &track_key)
        {
            self.track_motion_task_abort = None;
        }
        if !self.can_use_track_motion_artwork() {
            return;
        }
        if self.track_motion_urls.len() >= 1024 {
            self.track_motion_urls.clear();
        }
        if !self.smtc.title.trim().is_empty() && track_key == self.current_lyrics_key {
            let meta_fallback = meta_motion_cache_key(
                &self.smtc.title,
                &self.smtc.artist,
                &self.smtc.album,
            );
            // Authoritative numeric catalog IDs always overwrite `meta_fallback`
            // (so a confirmed `None` clears any earlier pre-ID fallback hit);
            // non-numeric keys only seed `meta_fallback` when not already populated.
            if is_numeric_catalog_track_key(&track_key)
                || !self.track_motion_urls.contains_key(&meta_fallback)
            {
                self.track_motion_urls
                    .insert(meta_fallback, video_url.clone());
            }
        }
        self.track_motion_urls.insert(track_key, video_url);
    }
}

/// Regions of text boxes, apart from the main search box, whose region also covers its icon.
pub(in crate::app_ui) fn is_text_field_action(action: &UiAction) -> bool {
    matches!(
        action,
        UiAction::FocusLocalFilter
            | UiAction::FocusBiliDanmakuInput
            | UiAction::FocusTokenBox
            | UiAction::FocusNasField(_)
            | UiAction::FocusCustomSourceUrlInput
            | UiAction::PluginFocusInput(_)
            | UiAction::FocusNetworkProxyUrl(_)
            | UiAction::FocusLyricsLanguageSearch
    )
}

#[inline]
pub(in crate::app_ui) fn should_prewarm_am_playlists(
    sync_in_flight_for_backend: bool,
    playlists_recently_fetched: bool,
) -> bool {
    !sync_in_flight_for_backend && !playlists_recently_fetched
}

#[cfg(test)]
mod prewarm_dedup_tests {
    use super::*;

    #[test]
    fn prewarm_skips_am_playlists_when_sync_in_flight_or_recent() {
        assert!(!should_prewarm_am_playlists(true, false));
        assert!(!should_prewarm_am_playlists(false, true));
        assert!(!should_prewarm_am_playlists(true, true));
        assert!(should_prewarm_am_playlists(false, false));
    }

    #[test]
    fn a_banner_wakes_the_idle_window_when_its_time_is_up() {
        let mut ui = AppUi::new(0);
        assert_eq!(ui.next_idle_wake_ms(), None);
        ui.set_banner_with_duration("done".to_string(), false, 3000);
        let ms = ui.next_idle_wake_ms().expect("banner needs a wake-up");
        assert!((2000..=3016).contains(&ms), "{ms}");
        // The countdown stands still under the pointer.
        ui.banner_hovered = true;
        assert_eq!(ui.next_idle_wake_ms(), None);
    }
}
