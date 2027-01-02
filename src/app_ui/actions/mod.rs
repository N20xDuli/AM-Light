mod handlers;

use super::*;

impl AppUi {
    pub fn execute_action(&mut self, act: UiAction) {
        crate::watchdog::record_ui_action(ui_action_label(&act));
        let _busy_action = crate::watchdog::begin_ui_busy(crate::watchdog::UiStage::Action, 0);
        if !matches!(
            &act,
            UiAction::FocusNetworkProxyUrl(_) | UiAction::SaveNetworkProxyUrl(_)
        ) {
            self.network_proxy_editor = None;
        }
        match act {
            UiAction::SwallowClick => {}
            UiAction::WindowMinimize => {
                if self.wake_hwnd != 0 {
                    unsafe {
                        let hw = windows::Win32::Foundation::HWND(
                            self.wake_hwnd as *mut std::ffi::c_void,
                        );
                        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                            Some(hw),
                            windows::Win32::UI::WindowsAndMessaging::WM_SYSCOMMAND,
                            windows::Win32::Foundation::WPARAM(
                                windows::Win32::UI::WindowsAndMessaging::SC_MINIMIZE as usize,
                            ),
                            windows::Win32::Foundation::LPARAM(0),
                        );
                    }
                }
            }
            UiAction::WindowToggleMaximize => {
                if self.is_window_fullscreen {
                    let _ = self.set_fullscreen_mode(false);
                    return;
                }
                if self.wake_hwnd != 0 {
                    unsafe {
                        let hw = windows::Win32::Foundation::HWND(
                            self.wake_hwnd as *mut std::ffi::c_void,
                        );
                        let zoomed =
                            windows::Win32::UI::WindowsAndMessaging::IsZoomed(hw).as_bool();
                        let sc = if zoomed {
                            windows::Win32::UI::WindowsAndMessaging::SC_RESTORE
                        } else {
                            windows::Win32::UI::WindowsAndMessaging::SC_MAXIMIZE
                        };
                        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                            Some(hw),
                            windows::Win32::UI::WindowsAndMessaging::WM_SYSCOMMAND,
                            windows::Win32::Foundation::WPARAM(sc as usize),
                            windows::Win32::Foundation::LPARAM(0),
                        );
                    }
                }
            }
            UiAction::WindowClose => {
                let _ = self.request_close_window();
            }
            UiAction::ToggleFullscreen => {
                let _ = self.toggle_fullscreen();
            }
            UiAction::ToggleMinimalMode => {
                self.set_minimal_mode(!self.minimal_mode);
            }
            UiAction::ExitMinimalModeAndOpenLyrics => {
                let exiting_from_narrow =
                    self.minimal_mode && self.last_win_w < Theme::WINDOW_MIN_WIDTH - 0.5;
                if self.minimal_mode {
                    self.set_minimal_mode(false);
                }
                self.pending_open_lyrics_after_minimal_exit = exiting_from_narrow;
                if !self.show_lyrics_overlay {
                    self.execute_action(UiAction::ToggleLyricsOverlay);
                }
                if self.pending_open_lyrics_after_minimal_exit {
                    // Hold the visual expand animation at 0.0 until the Win32 restore resize widens
                    // the window to its normal minimum width.
                    self.lyrics_open_spring.snap(0.0);
                }
            }
            UiAction::ToggleMinimalSectionDiscover => {
                self.minimal_sec_discover_open = !self.minimal_sec_discover_open;
                let t = if self.minimal_sec_discover_open { 1.0 } else { 0.0 };
                self.minimal_sec_discover_spring.target = t;
                if self.settings.reduce_motion {
                    self.minimal_sec_discover_spring.snap(t);
                }
            }
            UiAction::ToggleMinimalSectionLibrary => {
                self.minimal_sec_library_open = !self.minimal_sec_library_open;
                let t = if self.minimal_sec_library_open { 1.0 } else { 0.0 };
                self.minimal_sec_library_spring.target = t;
                if self.settings.reduce_motion {
                    self.minimal_sec_library_spring.snap(t);
                }
            }
            UiAction::ToggleMinimalSectionPlaylists => {
                self.minimal_sec_playlists_open = !self.minimal_sec_playlists_open;
                let t = if self.minimal_sec_playlists_open { 1.0 } else { 0.0 };
                self.minimal_sec_playlists_spring.target = t;
                if self.settings.reduce_motion {
                    self.minimal_sec_playlists_spring.snap(t);
                }
            }
            UiAction::ToggleMinimalSectionBiliSeasons => {
                self.minimal_sec_bili_seasons_open = !self.minimal_sec_bili_seasons_open;
                let t = if self.minimal_sec_bili_seasons_open { 1.0 } else { 0.0 };
                self.minimal_sec_bili_seasons_spring.target = t;
                if self.settings.reduce_motion {
                    self.minimal_sec_bili_seasons_spring.snap(t);
                }
            }
            UiAction::MinimalOpenRoute(target_route) => {
                self.minimal_open_route(target_route);
            }
            UiAction::MinimalNavigateBack => {
                self.minimal_navigate_back();
            }
            UiAction::Navigate(r) => self.navigate_to(r),
            UiAction::OpenContainerFromCard {
                kind,
                id,
                title_hint,
                artwork_url,
                motion_video_url,
                card_rect,
                card_radius,
            } => {
                if kind == "stations"
                    || kind == "station"
                    || kind == "songs"
                    || kind == "ne-station"
                    || kind == "kg-fm"
                {
                    self.execute_action(UiAction::PlayContainer {
                        kind,
                        id,
                        shuffle: false,
                    });
                    return;
                }
                if matches!(
                    &self.route,
                    PageRoute::ContainerDetail { id: cur_id, kind: cur_kind, .. }
                        if cur_id == &id && cur_kind == &kind
                ) {
                    return;
                }
                let prev_underlay_palette =
                    if matches!(self.route, PageRoute::ContainerDetail { .. }) {
                        self.album_bg_expand
                            .as_ref()
                            .filter(|ab| {
                                !ab.is_closing
                                    && ab.palette_resolved
                                    && self.album_bg_expand_spring.value > 0.05
                            })
                            .map(|ab| ab.palette)
                    } else {
                        None
                    };
                self.pending_detail_id = id.clone();
                self.pending_detail_title = title_hint.clone();
                self.pending_detail_artwork = artwork_url.clone();
                self.pending_detail_motion_url = motion_video_url;
                self.cover_return_anim = None;
                if !self.settings.reduce_motion && card_rect.w > 10.0 && card_rect.h > 10.0 {
                    self.cover_launch_anim = Some(CoverLaunchAnimState {
                        target_id: id.clone(),
                        artwork_url: artwork_url.clone(),
                        from_rect: card_rect,
                        from_radius: card_radius,
                        started_at: Instant::now(),
                        duration_sec: 0.38,
                        shown_loading_skeleton: false,
                    });
                } else {
                    self.cover_launch_anim = None;
                }
                if card_rect.w > 10.0 && card_rect.h > 10.0 {
                    let prev_underlay_derived = self
                        .album_bg_expand
                        .as_ref()
                        .filter(|a| !a.is_closing)
                        .map(|a| a.derived);
                    let initial_palette = prev_underlay_palette.unwrap_or([
                        Color::rgb(44, 34, 54),
                        Color::rgb(64, 44, 78),
                        Color::rgb(30, 26, 40),
                        Color::rgb(82, 54, 96),
                    ]);
                    let initial_derived = prev_underlay_derived
                        .unwrap_or_else(|| DerivedAlbumBackdrop::from_palette(&initial_palette));
                    self.album_bg_expand = Some(AlbumBgExpandState {
                        target_id: id.clone(),
                        artwork_url,
                        origin_rect: card_rect,
                        origin_radius: card_radius,
                        origin_from_card: true,
                        palette: initial_palette,
                        derived: initial_derived,
                        derived_palette_tag: initial_palette,
                        palette_resolved: false,
                        strength: 0.0,
                        underlay_palette: prev_underlay_palette,
                        underlay_derived: prev_underlay_derived,
                        palette_transitioning: false,
                        is_closing: false,
                    });
                    if self.settings.reduce_motion {
                        self.album_bg_expand_spring.snap(1.0);
                    } else {
                        self.album_bg_expand_spring.snap(0.0);
                        self.album_bg_expand_spring.aim(1.0, pace::PANEL);
                    }
                }
                self.navigate_to(PageRoute::ContainerDetail {
                    kind,
                    id,
                    title_hint,
                });
            }
            UiAction::CoverFlowSelect(idx) => {
                if self.route == PageRoute::LibPlaylists {
                    let count = self.playlist_cover_flow_count();
                    if count > 0 {
                        self.playlists_cover_flow_target = idx.clamp(0, (count - 1) as i32);
                        if self.settings.reduce_motion {
                            self.playlists_cover_flow_index =
                                self.playlists_cover_flow_target as f32;
                        }
                    }
                } else {
                    let count = self.lib_cards.get("albums").map(|v| v.len()).unwrap_or(0);
                    if count > 0 {
                        self.cover_flow_target = idx.clamp(0, (count - 1) as i32);
                        if self.settings.reduce_motion {
                            self.cover_flow_index = self.cover_flow_target as f32;
                        }
                    }
                }
            }
            UiAction::ToggleAlbumsCoverFlow => {
                if self.route == PageRoute::LibPlaylists {
                    self.playlists_cover_flow = !self.playlists_cover_flow;
                    if self.playlists_cover_flow {
                        let count = self.playlist_cover_flow_count();
                        let max_i = count.saturating_sub(1) as i32;
                        self.playlists_cover_flow_target =
                            self.playlists_cover_flow_target.clamp(0, max_i);
                        self.playlists_cover_flow_index =
                            self.playlists_cover_flow_target as f32;
                    }
                } else {
                    self.albums_cover_flow = !self.albums_cover_flow;
                    if self.albums_cover_flow {
                        let count = self.lib_cards.get("albums").map(|v| v.len()).unwrap_or(0);
                        let max_i = count.saturating_sub(1) as i32;
                        self.cover_flow_target = self.cover_flow_target.clamp(0, max_i);
                        self.cover_flow_index = self.cover_flow_target as f32;
                    }
                }
            }
            UiAction::NavigateBack => {
                self.handle_action_navigate_back();
            }
            UiAction::ToggleSidebar => {
                if self.last_win_w > 0.0 && self.last_win_w < Theme::SIDEBAR_AUTO_COLLAPSE_WIDTH {
                    self.narrow_sidebar_overlay_open = !self.narrow_sidebar_overlay_open;
                    if !self.narrow_sidebar_overlay_open {
                        self.show_sidebar_footer_popover = false;
                    }
                    self.sidebar_open_spring.target =
                        if self.narrow_sidebar_overlay_open { 1.0 } else { 0.0 };
                } else {
                    self.settings.sidebar_collapsed = !self.settings.sidebar_collapsed;
                    if self.settings.sidebar_collapsed {
                        self.show_sidebar_footer_popover = false;
                    }
                    self.sidebar_open_spring.target = if self.settings.sidebar_collapsed {
                        0.0
                    } else {
                        1.0
                    };
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
            }
            UiAction::CloseNarrowSidebarOverlay => {
                self.narrow_sidebar_overlay_open = false;
                self.show_sidebar_footer_popover = false;
                if self.last_win_w < Theme::SIDEBAR_AUTO_COLLAPSE_WIDTH {
                    self.sidebar_open_spring.target = 0.0;
                }
            }
            UiAction::ToggleSidebarEdit => {
                self.sidebar_edit_mode = !self.sidebar_edit_mode;
                self.sidebar_edit_spring.target = if self.sidebar_edit_mode { 1.0 } else { 0.0 };
            }
            UiAction::ToggleSidebarItemHidden(k) => {
                if let Some(pos) = self.settings.hidden_sidebar_keys.iter().position(|x| x == &k) {
                    self.settings.hidden_sidebar_keys.remove(pos);
                } else {
                    self.settings.hidden_sidebar_keys.push(k);
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleSectionLibrary => {
                self.sec_library_open = !self.sec_library_open;
                self.sec_library_spring.target = if self.sec_library_open { 1.0 } else { 0.0 };
                self.remember_sidebar_section("library", self.sec_library_open);
            }
            UiAction::ToggleSectionPlaylists => {
                self.sec_playlists_open = !self.sec_playlists_open;
                self.sec_playlists_spring.target = if self.sec_playlists_open { 1.0 } else { 0.0 };
                self.remember_sidebar_section("playlists", self.sec_playlists_open);
            }
            UiAction::ToggleSectionBiliSeasons => {
                self.sec_bili_seasons_open = !self.sec_bili_seasons_open;
                let t = if self.sec_bili_seasons_open { 1.0 } else { 0.0 };
                self.sec_bili_seasons_spring.target = t;
                if self.settings.reduce_motion {
                    self.sec_bili_seasons_spring.snap(t);
                }
                self.remember_sidebar_section("bili_seasons", self.sec_bili_seasons_open);
            }
            UiAction::ToggleSectionNeSubPlaylists => {
                self.sec_ne_sub_playlists_open = !self.sec_ne_sub_playlists_open;
                let t = if self.sec_ne_sub_playlists_open { 1.0 } else { 0.0 };
                self.sec_ne_sub_playlists_spring.target = t;
                if self.settings.reduce_motion {
                    self.sec_ne_sub_playlists_spring.snap(t);
                }
                self.remember_sidebar_section("ne_sub_playlists", self.sec_ne_sub_playlists_open);
            }
            UiAction::ToggleMinimalSectionNeSubPlaylists => {
                self.minimal_sec_ne_sub_playlists_open = !self.minimal_sec_ne_sub_playlists_open;
                let t = if self.minimal_sec_ne_sub_playlists_open { 1.0 } else { 0.0 };
                self.minimal_sec_ne_sub_playlists_spring.target = t;
                if self.settings.reduce_motion {
                    self.minimal_sec_ne_sub_playlists_spring.snap(t);
                }
            }
            UiAction::OpenNetEaseCreatePlaylist => {
                self.ne_inbox.create_playlist_open = true;
                self.ne_inbox.create_playlist_name.clear();
                self.ne_inbox.create_playlist_busy = false;
            }
            UiAction::CloseNetEaseCreatePlaylist => {
                self.ne_inbox.create_playlist_open = false;
                self.ne_inbox.create_playlist_name.clear();
                self.ne_inbox.create_playlist_busy = false;
            }
            UiAction::SubmitNetEaseCreatePlaylist => {
                let name = self.ne_inbox.create_playlist_name.trim().to_string();
                let ck = self.settings.netease_cookie.clone();
                if !name.is_empty() && netease_api::has_music_u_cookie(&ck) && !self.ne_inbox.create_playlist_busy {
                    self.ne_inbox.create_playlist_busy = true;
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let res = netease_api::create_playlist(&name, &ck).await.map(|pid| (pid, name));
                        let _ = tx.send(AsyncMsg::NetEasePlaylistCreated(res));
                        Self::post_ui_wake(hwnd);
                    });
                }
            }
            UiAction::OpenNetEaseInbox => {
                if self.ne_inbox.open {
                    self.ne_inbox.open = false;
                    self.ne_inbox.composer_focused = false;
                } else {
                    self.ne_inbox.open = true;
                    self.ne_inbox.active_thread = None;
                    self.ne_inbox.scroll_y = 0.0;
                    self.ne_inbox.composer_focused = false;
                    let tab = self.ne_inbox.active_tab;
                    self.dispatch_netease_inbox_tab_fetch(tab);
                }
            }
            UiAction::CloseNetEaseInbox => {
                self.ne_inbox.open = false;
                self.ne_inbox.composer_focused = false;
            }
            UiAction::NetEaseInboxSetTab(tab) => {
                let t = tab.min(3);
                self.ne_inbox.active_tab = t;
                self.ne_inbox.active_thread = None;
                self.ne_inbox.scroll_y = 0.0;
                self.ne_inbox.composer_focused = false;
                self.dispatch_netease_inbox_tab_fetch(t);
            }
            UiAction::NetEaseInboxOpenThread {
                peer_uid,
                nickname,
                avatar_url,
            } => {
                if let Some(c) = self.ne_inbox.conversations.iter_mut().find(|c| c.user_id == peer_uid) {
                    if c.new_msg_count > 0 {
                        self.ne_inbox.unread.private_msg = self
                            .ne_inbox
                            .unread
                            .private_msg
                            .saturating_sub(c.new_msg_count);
                        c.new_msg_count = 0;
                    }
                }
                self.ne_inbox.open_thread(peer_uid, nickname, avatar_url);
                self.dispatch_netease_inbox_thread_fetch(peer_uid);
            }
            UiAction::NetEaseInboxBackToList => {
                self.ne_inbox.active_thread = None;
                self.ne_inbox.scroll_y = 0.0;
                self.ne_inbox.composer_focused = false;
            }
            UiAction::NetEaseInboxFocusComposer => {
                self.ne_inbox.composer_focused = true;
            }
            UiAction::NetEaseInboxSend => {
                let ck = self.settings.netease_cookie.clone();
                let message = netease_api::has_music_u_cookie(&ck)
                    .then(|| self.ne_inbox.take_message())
                    .flatten();
                if let Some((peer_uid, text)) = message {
                    let account = self.ne_inbox.account;
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let res = netease_api::send_private_message(&ck, peer_uid, &text).await;
                        let _ = tx.send(AsyncMsg::NetEaseInboxSendFinished { account, peer_uid, text, res });
                        Self::post_ui_wake(hwnd);
                    });
                }
            }
            UiAction::NetEaseInboxMarkAllRead => {
                self.ne_inbox.unread = netease_api::NeMsgUnreadCounts::default();
                for c in &mut self.ne_inbox.conversations {
                    c.new_msg_count = 0;
                }
                let ck = self.settings.netease_cookie.clone();
                if netease_api::has_music_u_cookie(&ck) {
                    let account = self.ne_inbox.account;
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let res = netease_api::mark_all_messages_read(&ck).await;
                        let _ = tx.send(AsyncMsg::NetEaseInboxMarkedRead { account, res });
                        Self::post_ui_wake(hwnd);
                    });
                }
            }
            UiAction::NetEaseInboxRefresh => {
                let tab = self.ne_inbox.active_tab;
                self.dispatch_netease_inbox_tab_fetch(tab);
            }
            UiAction::FocusSearch => {
                self.search_focused = true;
                self.search_cursor = self.search_query.len();
                if self.route != PageRoute::Search {
                    // The search box is in the drawer, so that has to stay.
                    let drawer = self.narrow_sidebar_overlay_open;
                    self.navigate_to(PageRoute::Search);
                    self.narrow_sidebar_overlay_open = drawer;
                }
            }
            UiAction::ClearSearch => {
                if let Some(h) = self.search_debounce_abort.take() {
                    h.abort();
                }
                self.cancel_in_flight_search();
                self.search_query.clear();
                self.search_cursor = 0;
                self.search_sel_anchor = None;
                self.search_scroll_x = 0.0;
                self.search_char_xs = vec![(0, 0.0)];
                self.search_char_xs_query.clear();
                self.last_search_typed = None;
                self.last_dispatched_query.clear();
                self.search_completed_query.clear();
                self.search_error = None;
                self.search_artists.clear();
                self.search_albums.clear();
                self.search_playlists.clear();
                self.search_songs.clear();
                self.search_local_cards.clear();
                self.search_local_songs.clear();
                self.search_results_rev = self.search_results_rev.wrapping_add(1);
                self.search_focused = true;
            }
            UiAction::SetSearchFilter(f) => {
                self.search_filter = f;
                self.scroll_y = 0.0;
                self.scroll_target_y = 0.0;
                self.scroll_vel_y = 0.0;
            }
            UiAction::SetArtistReleaseTab(tab) => {
                let max_tab = self
                    .detail_data
                    .as_ref()
                    .map(|d| d.release_sections.len())
                    .unwrap_or(0);
                self.artist_release_tab = tab.min(max_tab);
                self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
            }
            UiAction::RunSearchQuery(q) => {
                let clean = q.trim().to_string();
                if !clean.is_empty() {
                    self.search_query = clean.clone();
                    self.search_cursor = clean.len();
                    self.search_sel_anchor = None;
                    self.search_focused = false;
                    self.dispatch_search(clean);
                    self.store_recent_searches();
                }
            }
            UiAction::ClearRecentSearches => {
                self.search_recent_queries.clear();
                self.store_recent_searches();
            }
            UiAction::RemoveRecentSearch(q) => {
                self.search_recent_queries.retain(|x| *x != q);
                self.store_recent_searches();
            }
            UiAction::PlayContainer { kind, id, shuffle } => {
                self.handle_action_play_container(kind, id, shuffle);
            }
            UiAction::PlayDetailTracks {
                start_index,
                shuffle,
            } => {
                let Some(ref detail) = self.detail_data else {
                    return;
                };
                let det_id = detail.id.clone();
                let det_kind = detail.kind.clone();
                let det_title = detail.title.clone();
                let list = self.detail_tracks_sorted();
                if list.is_empty() {
                    return;
                }
                if shuffle {
                    self.apply_shuffle_mode(true);
                }
                let idx = if (shuffle || (self.shuffle_on && start_index == 0)) && list.len() > 1 {
                    random_start_index(list.len())
                } else {
                    start_index.min(list.len() - 1)
                };
                let custom_source = self.settings.playback_backend == PlaybackBackend::CustomSource
                    || self.effective_playing_backend() == PlaybackBackend::CustomSource;
                let idx = if custom_source {
                    idx
                } else {
                    first_playable(&list, idx, self.netease_account.is_vip)
                };
                if !self.check_netease_track_play_access(&list[idx]) {
                    return;
                }
                let target_track = list[idx].clone();
                let open_bili_stage =
                    self.is_bili_video_mode() && target_track.id.starts_with("bili:");
                let origin = self.last_detail_hero_rect.or(self.last_clicked_hit_rect);
                if open_bili_stage {
                    self.smtc.title = target_track.name.clone();
                    self.smtc.artist = target_track.artist_name.clone();
                    self.smtc.album = target_track.album_name.clone();
                    self.smtc.adam_id = Some(target_track.id.clone());
                    self.smtc.artwork_url = target_track.artwork_url.clone();
                    self.smtc.duration_sec = target_track.duration_sec;
                    self.smtc.position_sec = 0.0;
                    self.smtc.backend_mode = "bilibili".to_string();
                    self.playing_backend = Some(PlaybackBackend::Bilibili);
                    crate::native_player::set_bili_video_stage_open(true);
                    crate::native_player::set_bili_video_startup_hold(true);
                }
                if Self::is_playlist_nav_source(&det_kind) {
                    self.playing_source_playlist = Some((
                        self.settings.playback_backend,
                        det_id.clone(),
                        det_title,
                        det_kind,
                    ));
                } else {
                    self.playing_source_playlist = None;
                }
                self.play_tracklist_unified(list, idx, Some(det_id));
                if open_bili_stage {
                    self.open_bili_video_stage_from(origin, target_track.artwork_url);
                }
            }
            UiAction::PlayTrackList { source, index } => {
                let is_local_music_source = matches!(source, TrackListSource::LocalMusicSongs);
                let list = self.tracks_for_list_source(source);
                if !list.is_empty() {
                    let idx = index.min(list.len() - 1);
                    let clicked = list[idx].clone();
                    if !self.check_netease_track_play_access(&clicked) {
                        return;
                    }
                    let open_bili_stage = !is_local_music_source
                        && self.is_bili_video_mode()
                        && clicked.id.starts_with("bili:");
                    let origin = self.last_clicked_hit_rect;
                    if open_bili_stage {
                        self.smtc.title = clicked.name.clone();
                        self.smtc.artist = clicked.artist_name.clone();
                        self.smtc.album = clicked.album_name.clone();
                        self.smtc.adam_id = Some(clicked.id.clone());
                        self.smtc.artwork_url = clicked.artwork_url.clone();
                        self.smtc.duration_sec = clicked.duration_sec;
                        self.smtc.position_sec = 0.0;
                        self.smtc.backend_mode = "bilibili".to_string();
                        self.playing_backend = Some(PlaybackBackend::Bilibili);
                        crate::native_player::set_bili_video_stage_open(true);
                        crate::native_player::set_bili_video_startup_hold(true);
                    }
                    if !matches!(source, TrackListSource::DetailTracks) {
                        self.playing_source_playlist = None;
                    }
                    if is_local_music_source {
                        self.play_tracks_async_for_backend(
                            list,
                            idx,
                            None,
                            Some(PlaybackBackend::Local),
                        );
                    } else {
                        self.play_tracklist_unified(list, idx, None);
                    }
                    if open_bili_stage {
                        self.open_bili_video_stage_from(origin, clicked.artwork_url);
                    }
                }
            }
            UiAction::PlaySingleTrack(tr) => {
                if !self.check_netease_track_play_access(&tr) {
                    return;
                }
                let open_bili_stage = self.is_bili_video_mode() && tr.id.starts_with("bili:");
                let origin = self.last_clicked_hit_rect;
                let art = tr.artwork_url.clone();
                if open_bili_stage {
                    self.smtc.title = tr.name.clone();
                    self.smtc.artist = tr.artist_name.clone();
                    self.smtc.album = tr.album_name.clone();
                    self.smtc.adam_id = Some(tr.id.clone());
                    self.smtc.artwork_url = tr.artwork_url.clone();
                    self.smtc.duration_sec = tr.duration_sec;
                    self.smtc.position_sec = 0.0;
                    self.smtc.backend_mode = "bilibili".to_string();
                    self.playing_backend = Some(PlaybackBackend::Bilibili);
                    crate::native_player::set_bili_video_stage_open(true);
                    crate::native_player::set_bili_video_startup_hold(true);
                }
                self.playing_source_playlist = None;
                self.play_tracks_async(vec![tr], 0);
                if open_bili_stage {
                    self.open_bili_video_stage_from(origin, art);
                }
            }
            UiAction::AddContainerToLibrary { kind, id } => {
                self.add_to_library_async(kind, id);
            }
            UiAction::AddSongToLibrary(id) => {
                self.show_more_popover = false;
                self.more_popover_artist_submenu_open = false;
                self.add_to_library_async("songs".to_string(), id);
            }
            UiAction::RemoveSongFromLibrary { id, title } => {
                self.context_menu = None;
                self.show_more_popover = false;
                self.more_popover_artist_submenu_open = false;
                self.remove_from_library_async("songs".to_string(), id, title);
            }
            UiAction::RemoveContainerFromLibrary { kind, id, title } => {
                self.context_menu = None;
                self.remove_from_library_async(kind, id, title);
            }
            UiAction::RemoveTrackFromPlaylist {
                playlist_id,
                playlist_kind,
                playlist_name,
                track,
            } => {
                self.context_menu = None;
                self.remove_track_from_playlist_async(
                    playlist_id,
                    playlist_kind,
                    playlist_name,
                    track,
                );
            }
            UiAction::TogglePlayPause => {
                self.control_player("toggle", None);
            }
            UiAction::PrevTrack => {
                self.control_player("prev", None);
            }
            UiAction::NextTrack => {
                self.control_player("next", None);
                if self.netease_personal_fm_active {
                    self.maybe_refill_netease_personal_fm();
                }
            }
            UiAction::SeekRatio(ratio) => {
                if self.smtc.duration_sec > 0.5 {
                    let sec = ratio.clamp(0.0, 1.0) * self.smtc.duration_sec;
                    self.smtc.position_sec = sec;
                    self.playhead_anchor_sec = sec;
                    self.playhead_anchor_inst = Instant::now();
                    // P2-7: Immediately fold manual wheel scroll offset & release 3.2s scroll lock on progress click seek.
                    self.lyrics_view.release_user_scroll_for_seek();
                    self.lyrics_view.animator.reset_word_clamps();
                    if self.bili_video_stage.open && self.is_playing_bilibili_track() {
                        self.on_bili_video_seek_commit(sec, None);
                    } else {
                        self.sync_bili_video_stage_track_and_clock(true);
                        self.control_player("seek", Some(sec));
                    }
                }
            }
            UiAction::SetVolumeRatio(vol) => {
                let v = if vol.is_finite() {
                    vol.clamp(0.0, 1.0)
                } else {
                    self.settings.playback_volume.clamp(0.0, 1.0)
                };
                self.settings.playback_volume = v;
                self.smtc.volume = Some(v);
                am_agent::set_saved_volume(v);
                native_player::set_saved_volume(v);
                spotify_player::set_saved_volume(v);
                crate::web_am_player::set_saved_volume(v);
                let dragging_vol = matches!(
                    self.active_drag,
                    Some(
                        ActiveDrag::LyricsVolume(_)
                            | ActiveDrag::PopoverVolume(_)
                            | ActiveDrag::VerticalVolume(_)
                    )
                );
                // On the way down to silence a drag passes values nobody chose.
                if !dragging_vol && v > 0.01 {
                    self.settings.unmuted_volume = v;
                }
                if dragging_vol {
                    mark_volume_drag_guard(self.wake_hwnd);
                } else if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.dispatch_volume_ipc(v, !dragging_vol);
            }
            UiAction::ScrubMiniPlayerSeek(bar) => {
                let ratio = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0) as f64;
                self.execute_action(UiAction::SeekRatio(ratio));
            }
            UiAction::ScrubPopoverVolume(bar) => {
                let ratio = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0) as f64;
                self.execute_action(UiAction::SetVolumeRatio(ratio));
            }
            UiAction::ScrubVerticalVolume(bar) => {
                let ratio = ((bar.bottom() - self.mouse_pos.1) / bar.h.max(1.0)).clamp(0.0, 1.0) as f64;
                self.execute_action(UiAction::SetVolumeRatio(ratio));
            }
            UiAction::ScrubPageScrollbar { track, thumb } => {
                let grab = compute_scrollbar_grab_offset(thumb, self.mouse_pos.1);
                let target = scrub_scroll_y_from_pointer(
                    track,
                    thumb.h,
                    grab,
                    self.mouse_pos.1,
                    self.max_scroll_y,
                );
                self.scroll_y = target;
                self.scroll_target_y = target;
                self.scroll_vel_y = 0.0;
                self.page_scrollbar
                    .note_scroll_activity(self.settings.reduce_motion);
            }
            UiAction::ScrubAlphaIndex(strip_rect) => {
                self.apply_alpha_index_scrub(strip_rect, self.mouse_pos.1);
            }
            UiAction::ToggleShuffleMode => {
                self.apply_shuffle_mode(!self.shuffle_on);
            }
            UiAction::ToggleRepeatMode => {
                self.apply_repeat_mode(self.repeat_mode.cycle());
            }
            UiAction::ToggleLyricsOverlay => {
                self.show_lyrics_overlay = !self.show_lyrics_overlay;
                if self.show_lyrics_overlay
                    && self.current_lyrics.is_none()
                    && !self.lyrics_loading
                    && !self.lyrics_view.show_queue
                {
                    // Snap centered cover layout immediately on idle Lyrics open (no diagonal slide jump!)
                    self.lyrics_view.center_layout_spring.snap(1.0);
                }
                self.show_queue_popover = false;
                self.show_more_popover = false;
                self.show_output_device_popover = false;
                self.show_sidebar_footer_popover = false;
                self.sync_fullscreen_eligibility();
                self.update_viz_subscription();
            }
            UiAction::ToggleSidebarFooterPopover => {
                let is_dbl_click = self.show_sidebar_footer_popover
                    && self
                        .last_sidebar_footer_click_at
                        .is_some_and(|t| t.elapsed() <= std::time::Duration::from_millis(500));
                if is_dbl_click {
                    self.last_sidebar_footer_click_at = None;
                    self.show_sidebar_footer_popover = false;
                    self.sidebar_footer_popover_t = 0.0;
                    self.execute_action(UiAction::Navigate(PageRoute::Settings));
                } else {
                    self.show_sidebar_footer_popover = !self.show_sidebar_footer_popover;
                    self.last_sidebar_footer_click_at = if self.show_sidebar_footer_popover {
                        Some(Instant::now())
                    } else {
                        None
                    };
                    if self.show_sidebar_footer_popover {
                        self.menu_nav.reset();
                        self.menu_nav.hot = self.key_focus.visible.then_some((false, 0));
                        self.show_queue_popover = false;
                        self.show_more_popover = false;
                        self.more_popover_artist_submenu_open = false;
                        self.show_output_device_popover = false;
                        self.context_menu = None;
                        self.local_more_menu_open = false;
                    }
                }
            }
            UiAction::CloseSidebarFooterPopover => {
                self.show_sidebar_footer_popover = false;
                self.last_sidebar_footer_click_at = None;
            }
            UiAction::CompactTabPress { .. } => {}
            UiAction::ToggleQueuePopover => {
                self.show_queue_popover = !self.show_queue_popover;
                self.show_more_popover = false;
                self.show_sidebar_footer_popover = false;
                if self.show_queue_popover {
                    Self::trigger_open_spring(
                        &mut self.queue_popover_open_spring,
                        self.settings.reduce_motion,
                    );
                    self.queue_fx = QueueFx::default();
                }
            }
            UiAction::ToggleMorePopover => {
                let was_artist_menu = !self.more_popover_artists_only.is_empty();
                self.more_popover_artists_only.clear();
                if !(was_artist_menu && self.show_more_popover) {
                    self.show_more_popover = !self.show_more_popover;
                }
                self.show_queue_popover = false;
                self.show_sidebar_footer_popover = false;
                if self.show_more_popover {
                    self.more_popover_artist_submenu_open = false;
                    self.more_popover_submenu_kind = MorePopoverSubmenu::GoTo;
                    self.more_popover_submenu_devices = false;
                    self.more_popover_goto_artists_expanded = false;
                    self.more_popover_submenu_scroll_y = 0.0;
                    self.more_popover_submenu_open_spring.snap(0.0);
                    self.more_popover_anim_t = if self.settings.reduce_motion { 1.0 } else { 0.0 };
                    self.refresh_output_devices_if_stale();
                    Self::trigger_open_spring(
                        &mut self.more_popover_open_spring,
                        self.settings.reduce_motion,
                    );
                } else {
                    self.more_popover_artist_submenu_open = false;
                    self.more_popover_goto_artists_expanded = false;
                }
            }
            UiAction::JumpQueueIndex(idx) => {
                let (q, insert_at, base) = self.active_queue_tracks_with_offset();
                let pn_len = self.play_next_queue.len();
                if let Some(target) = resolve_queue_jump_target(idx, insert_at, pn_len, base.len()) {
                    self.show_queue_popover = false;
                    if self.hybrid_queue_active {
                        match target {
                            QueueJumpTarget::PlayNext(pn_idx) => {
                                self.play_waiting_song(pn_idx);
                            }
                            QueueJumpTarget::Base(base_idx) => {
                                self.play_single_hybrid_track_at(base_idx, None);
                            }
                        }
                    } else {
                        let playing_be = self.effective_playing_backend();
                        match target {
                            QueueJumpTarget::PlayNext(pn_idx) => {
                                let homogeneous = q.iter().all(|t| {
                                    self.queued_track_backend(t, playing_be) == playing_be
                                });
                                // Handed over anew while shuffle is on, the list would get
                                // another order than the one shown.
                                if homogeneous && !self.shuffle_on && idx < q.len() {
                                    self.play_next_queue.clear();
                                    self.play_next_changed();
                                    self.play_tracks_async_for_backend(
                                        q,
                                        idx,
                                        None,
                                        Some(playing_be),
                                    );
                                } else {
                                    self.play_waiting_song(pn_idx);
                                }
                            }
                            QueueJumpTarget::Base(base_idx) => {
                                if pn_len > 0
                                    && !self.shuffle_on
                                    && idx < insert_at
                                    && q.iter().all(|t| {
                                        self.queued_track_backend(t, playing_be) == playing_be
                                    })
                                {
                                    self.play_next_queue.clear();
                                    self.play_next_changed();
                                    self.play_tracks_async_for_backend(
                                        q,
                                        idx,
                                        None,
                                        Some(playing_be),
                                    );
                                } else {
                                    self.jump_to_base_queue_index(base_idx, base, playing_be);
                                }
                            }
                        }
                    }
                }
            }
            UiAction::RemoveQueueIndex(idx) => self.remove_queue_row(idx),
            UiAction::ClearUpcomingQueue => self.clear_upcoming_queue(),
            UiAction::RefreshCurrentView => {
                self.failed_art.clear();
                let cur = self.route.clone();
                match cur {
                    PageRoute::Home if self.is_bili_video_mode() => {
                        let tab = self.bili_home.active_tab;
                        self.bili_home.partition_cache.remove(&tab.cache_key());
                        self.fetch_bili_home_tab(tab, false);
                        self.fetch_bili_message_unread();
                    }
                    PageRoute::BiliDynamic => self.fetch_bili_dynamic_page(false),
                    PageRoute::BiliMessages => {
                        let tab = self.bili_social.msg_tab;
                        self.fetch_bili_messages(tab);
                        self.fetch_bili_message_unread();
                    }
                    PageRoute::BiliFavorites => self.fetch_bili_favorites_overview(),
                    PageRoute::Home | PageRoute::Browse => self.fetch_home_charts(),
                    PageRoute::Radio => self.fetch_radio_mixes(),
                    PageRoute::Search => {
                        let q = self.search_query.trim().to_string();
                        if !q.is_empty() {
                            self.dispatch_search_ex(q, true);
                        }
                    }
                    PageRoute::ContainerDetail {
                        kind,
                        id,
                        title_hint,
                    } => {
                        if kind != "am-virtual-playlist" && !am_import::is_virtual_playlist_id(&id) {
                            self.detail_refresh_target_id = Some(id.clone());
                            self.detail_refresh_anim.start_spinning();
                        }
                        self.fetch_container_detail_ex(kind, id, title_hint, true);
                    }
                    PageRoute::Settings | PageRoute::Visualizer => {
                        self.fetch_home_charts();
                        self.fetch_radio_mixes();
                        self.fetch_sidebar_playlists();
                        self.refresh_devices_and_prefs(false);
                    }
                    PageRoute::LocalMusic => {
                        self.scan_local_library(true);
                        self.sync_local_library_watcher_and_lyrics_index();
                    }
                    other => self.fetch_library_route(&other),
                }
            }
            UiAction::RefreshPlaylistsManual => {
                let backend = self.settings.playback_backend;
                if !self.has_sidebar_playlist_credentials(backend) {
                    self.set_banner(
                        "请先登录当前音源".to_string(),
                        true,
                    );
                    return;
                }
                if self.sidebar_playlists_refreshing {
                    return;
                }
                if self.last_manual_playlist_refresh.is_some_and(|t| {
                    t.elapsed().as_secs_f64() < MANUAL_REFRESH_COOLDOWN_SEC
                }) {
                    if self.sidebar_refresh_anim.phase == RefreshBtnPhase::Idle {
                        self.sidebar_refresh_anim
                            .start_local_feedback(self.settings.reduce_motion);
                    }
                    return;
                }
                self.last_manual_playlist_refresh = Some(Instant::now());
                self.lib_route_fetched_at
                    .remove(&Self::lib_route_cache_key(backend, "playlists"));
                if self.fetch_sidebar_playlists_ex(true) {
                    self.sidebar_refresh_anim.start_spinning();
                }
            }
            UiAction::ClearSourcePlaylistCacheAndRefresh => {
                let backend = self.settings.playback_backend;
                if self.sidebar_playlists_refreshing {
                    return;
                }
                if self.last_manual_playlist_refresh.is_some_and(|t| {
                    t.elapsed().as_secs_f64() < MANUAL_REFRESH_COOLDOWN_SEC
                }) {
                    return;
                }
                self.clear_source_playlist_cache(backend);
                if !self.has_sidebar_playlist_credentials(backend) {
                    self.set_banner(
                        "请先登录当前音源".to_string(),
                        true,
                    );
                    return;
                }
                self.last_manual_playlist_refresh = Some(Instant::now());
                if self.fetch_sidebar_playlists_ex(true) {
                    self.sidebar_refresh_anim.start_spinning();
                    self.set_banner("正在刷新歌单…".to_string(), false);
                }
            }
            UiAction::RefreshCurrentDetail => {
                let PageRoute::ContainerDetail {
                    kind,
                    id,
                    title_hint,
                } = self.route.clone()
                else {
                    return;
                };
                if kind == "am-virtual-playlist" || am_import::is_virtual_playlist_id(&id) {
                    return;
                }
                if self.detail_refresh_anim.is_network_spinning() {
                    return;
                }
                if self.last_manual_detail_refresh.is_some_and(|t| {
                    t.elapsed().as_secs_f64() < MANUAL_REFRESH_COOLDOWN_SEC
                }) {
                    if self.detail_refresh_anim.phase == RefreshBtnPhase::Idle {
                        self.detail_refresh_target_id = Some(id);
                        self.detail_refresh_anim
                            .start_local_feedback(self.settings.reduce_motion);
                    }
                    return;
                }
                let backend = self.settings.playback_backend;
                self.last_manual_detail_refresh = Some(Instant::now());
                self.detail_refresh_target_id = Some(id.clone());
                self.detail_refresh_anim.start_spinning();
                self.invalidate_container_detail_cache(backend, &kind, &id);
                self.fetch_container_detail_ex(kind, id, title_hint, true);
            }
            UiAction::OpenDownloadsFolder => {
                let tx = self.tx.clone();
                self.rt.spawn(async move {
                    let res = tokio::task::spawn_blocking(|| {
                        let hint = am_agent::get_cached_library_url();
                        downloads::open_media_folder(hint.as_deref())
                    })
                    .await;
                    if let Ok(Err(e)) = res {
                        let _ = tx.send(AsyncMsg::BannerError(e));
                    }
                });
            }
            UiAction::FocusCustomSourceUrlInput => {
                self.search_focused = false;
                self.token_box_focused = false;
                self.plugins_ui.focused_input = None;
                self.custom_source_ui.url_focused = true;
                self.custom_source_ui.custom_quality_focused = false;
                self.custom_source_ui.dl_custom_quality_focused = false;
            }
            UiAction::FocusCustomSourceQualityInput => {
                self.search_focused = false;
                self.token_box_focused = false;
                self.plugins_ui.focused_input = None;
                self.custom_source_ui.url_focused = false;
                self.custom_source_ui.custom_quality_focused = true;
                self.custom_source_ui.dl_custom_quality_focused = false;
            }
            UiAction::FocusDownloadCustomSourceQualityInput => {
                self.search_focused = false;
                self.token_box_focused = false;
                self.plugins_ui.focused_input = None;
                self.custom_source_ui.url_focused = false;
                self.custom_source_ui.custom_quality_focused = false;
                self.custom_source_ui.dl_custom_quality_focused = true;
            }
            act @ (UiAction::PluginFocusInput(_)
            | UiAction::PluginImportUrl
            | UiAction::PluginImportFile
            | UiAction::PluginImportFolder
            | UiAction::PluginRescan
            | UiAction::PluginOpenDir
            | UiAction::PluginOpenItemDir(_)
            | UiAction::PluginOpenConfigFile(_)
            | UiAction::PluginOpenEntryFile(_)
            | UiAction::PluginSetEnabled { .. }
            | UiAction::PluginToggleExpand(_)
            | UiAction::PluginTrust(_)
            | UiAction::PluginResetBreaker(_)
            | UiAction::PluginReloadOne(_)
            | UiAction::PluginRemove(_)
            | UiAction::PluginSetConfigBool { .. }
            | UiAction::PluginSetConfigNumber { .. }
            | UiAction::PluginScrubSlider { .. }
            | UiAction::PluginSetConfigString { .. }
            | UiAction::PluginSaveSecret { .. }
            | UiAction::PluginDeleteSecret { .. }
            | UiAction::PluginPickFolderField { .. }
            | UiAction::PluginClearFolderField { .. }
            | UiAction::PluginInvokeSchemaAction { .. }
            | UiAction::PluginInvokeMenuAction { .. }
            | UiAction::PluginSchemaAction { .. }
            | UiAction::SelectPluginBackend(_)
            | UiAction::LayoutOpenFile
            | UiAction::LayoutReload
            | UiAction::LayoutResetDefault) => {
                self.execute_plugin_action(act);
            }
            UiAction::ToggleCompanionGateway => {
                self.settings.companion_gateway_enabled = !self.settings.companion_gateway_enabled;
                if self.is_plugins_live_io_allowed() {
                    self.sync_companion_gateway();
                    self.save_settings();
                } else {
                    self.plugins_ui.bump_rev();
                }
                let (msg, is_err) = if let Some(ref err) = self.plugins_ui.companion_error {
                    (err.clone(), true)
                } else if self.settings.companion_gateway_enabled {
                    let port = if self.settings.companion_gateway_port == 0 {
                        crate::plugins::companion_gateway::DEFAULT_COMPANION_PORT
                    } else {
                        self.settings.companion_gateway_port
                    };
                    (format!("已开启本地挂件网关 (127.0.0.1:{port})"), false)
                } else {
                    ("已关闭本地挂件网关".to_string(), false)
                };
                self.set_banner(msg, is_err);
            }
            UiAction::CopyCompanionToken => {
                if self.is_plugins_live_io_allowed() {
                    match self.resolve_or_create_companion_token() {
                        Ok((mut tok, created)) => {
                            if created {
                                self.save_settings();
                            }
                            let copied = write_clipboard_unicode_text(&tok);
                            unsafe {
                                crate::plugins::secret_store::zeroize_bytes(tok.as_bytes_mut());
                            }
                            self.plugins_ui.bump_rev();
                            if copied {
                                self.set_banner("已复制本地挂件访问令牌".to_string(), false);
                            } else {
                                self.set_banner("写入剪贴板失败".to_string(), true);
                            }
                        }
                        Err(err) => {
                            self.plugins_ui.companion_error = Some(err.clone());
                            self.plugins_ui.bump_rev();
                            self.set_banner(err, true);
                        }
                    }
                }
            }
            UiAction::ResetCompanionToken => {
                if self.is_plugins_live_io_allowed() {
                    use crate::plugins::companion_gateway as gw;
                    let mut tok = gw::generate_token();
                    match gw::protect_token(&tok) {
                        Ok(enc) => {
                            self.settings.companion_gateway_token_enc = Some(enc);
                            self.plugins_ui.companion_token_masked = Some(gw::mask_token(&tok));
                            self.plugins_ui.companion_error = None;
                            if self.settings.companion_gateway_enabled && gw::is_running() {
                                gw::reset_token_with(tok.clone());
                            }
                            unsafe {
                                crate::plugins::secret_store::zeroize_bytes(tok.as_bytes_mut());
                            }
                            self.save_settings();
                            self.plugins_ui.bump_rev();
                            self.set_banner("已重置访问令牌，现有挂件连接已断开".to_string(), false);
                        }
                        Err(err) => {
                            unsafe {
                                crate::plugins::secret_store::zeroize_bytes(tok.as_bytes_mut());
                            }
                            self.plugins_ui.companion_error = Some(err.clone());
                            self.plugins_ui.bump_rev();
                            self.set_banner(err, true);
                        }
                    }
                }
            }
            UiAction::CustomSourceImportUrl => {
                let url = self.custom_source_ui.url_input.trim().to_string();
                if url.is_empty() {
                    let msg = "请先输入在线 .js 音源脚本链接 (http:// 或 https://)".to_string();
                    self.custom_source_ui.status_msg = Some((msg.clone(), true));
                    self.set_banner(msg, true);
                } else if !self.custom_source_ui.importing {
                    self.custom_source_ui.importing = true;
                    self.custom_source_ui.status_msg = None;
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let res = crate::custom_sources::import_from_url(&url).await;
                        let _ = tx.send(AsyncMsg::CustomSourceImported(res));
                        Self::post_ui_wake(hwnd);
                    });
                }
            }
            UiAction::CustomSourceImportLocalFile => {
                if !self.custom_source_ui.importing
                    && FILE_DIALOG_OPEN
                        .compare_exchange(
                            false,
                            true,
                            std::sync::atomic::Ordering::AcqRel,
                            std::sync::atomic::Ordering::Acquire,
                        )
                        .is_ok()
                {
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let picked = tokio::task::spawn_blocking(
                            page_custom_sources::pick_custom_source_js_file_dialog,
                        )
                        .await
                        .ok()
                        .flatten();
                        FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
                        if let Some(path) = picked {
                            let res = tokio::task::spawn_blocking(move || {
                                crate::custom_sources::import_from_local_file(&path)
                            })
                            .await
                            .map_err(|e| format!("导入线程失败: {e}"))
                            .and_then(|r| r);
                            let _ = tx.send(AsyncMsg::CustomSourceImported(res));
                            Self::post_ui_wake(hwnd);
                        }
                    });
                }
            }
            UiAction::CustomSourceSetActive(id) => {
                match crate::custom_sources::set_active_source(&id) {
                    Ok(reg) => {
                        self.custom_source_ui.registry = reg;
                        let prev_playing = self.effective_playing_backend();
                        let handed_over =
                            self.try_handover_queue_to_custom_source(prev_playing, true);
                        if let Some(act) = self.custom_source_ui.registry.active_source() {
                            let msg = format!("已切换当前音源为「{}」", act.meta.name);
                            self.custom_source_ui.status_msg = Some((msg.clone(), false));
                            if !handed_over {
                                self.set_banner(msg, false);
                            }
                        }
                    }
                    Err(e) => {
                        self.custom_source_ui.status_msg = Some((e.clone(), true));
                        self.set_banner(e, true);
                    }
                }
            }
            UiAction::CustomSourceToggleEnabled(id, enabled) => {
                match crate::custom_sources::set_source_enabled(&id, enabled) {
                    Ok(reg) => {
                        self.custom_source_ui.registry = reg;
                        let handed_over = if enabled {
                            let prev_playing = self.effective_playing_backend();
                            self.try_handover_queue_to_custom_source(prev_playing, true)
                        } else {
                            false
                        };
                        let msg = if enabled {
                            "已启用自定义音源".to_string()
                        } else {
                            "已停用自定义音源".to_string()
                        };
                        self.custom_source_ui.status_msg = Some((msg.clone(), false));
                        if !handed_over {
                            self.set_banner(msg, false);
                        }
                    }
                    Err(e) => {
                        self.custom_source_ui.status_msg = Some((e.clone(), true));
                        self.set_banner(e, true);
                    }
                }
            }
            UiAction::CustomSourceRefreshOnline(id) => {
                if self.custom_source_ui.refreshing_id.is_none() {
                    self.custom_source_ui.refreshing_id = Some(id.clone());
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let res = crate::custom_sources::refresh_online_source(&id).await;
                        let _ = tx.send(AsyncMsg::CustomSourceRefreshed { id, res });
                        Self::post_ui_wake(hwnd);
                    });
                }
            }
            UiAction::CustomSourceRefreshCatalog(id) => {
                if self.custom_source_ui.catalog_refreshing_id.is_none() {
                    self.custom_source_ui.catalog_refreshing_id = Some(id.clone());
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let res = crate::custom_sources::refresh_source_catalog(&id).await;
                        let _ = tx.send(AsyncMsg::CustomSourceCatalogRefreshed { id, res });
                        Self::post_ui_wake(hwnd);
                    });
                }
            }
            UiAction::CustomSourceDelete(id) => {
                match crate::custom_sources::delete_source(&id) {
                    Ok(reg) => {
                        self.custom_source_ui.registry = reg;
                        let msg = "已移除自定义音源".to_string();
                        self.custom_source_ui.status_msg = Some((msg.clone(), false));
                        self.set_banner(msg, false);
                    }
                    Err(e) => {
                        self.custom_source_ui.status_msg = Some((e.clone(), true));
                        self.set_banner(e, true);
                    }
                }
            }
            UiAction::SetCustomSourceQuality(q) => {
                let norm = crate::custom_sources::normalize_custom_quality_key(&q);
                self.settings.custom_source_quality = norm.clone();
                sync_backend_runtime_globals(&self.settings);
                self.save_settings();
                let lbl = self
                    .custom_source_ui
                    .registry
                    .active_source()
                    .map(|s| s.meta.quality_display_label(&norm))
                    .unwrap_or_else(|| crate::custom_sources::custom_quality_label(&norm));
                self.set_banner(format!("自定义音源音质已设为：{lbl}"), false);
            }
            UiAction::SetCustomSourcePlatformQuality(plat, opt_q) => {
                let key = crate::custom_sources::canonical_platform_key(&plat);
                let plat_lbl = crate::custom_sources::custom_quality_platform_label(&key);
                match opt_q {
                    Some(q) if !q.trim().is_empty() => {
                        let norm = crate::custom_sources::normalize_custom_quality_key(&q);
                        self.settings
                            .custom_source_platform_qualities
                            .insert(key, norm.clone());
                        let q_lbl = self
                            .custom_source_ui
                            .registry
                            .active_source()
                            .map(|s| s.meta.quality_display_label(&norm))
                            .unwrap_or_else(|| crate::custom_sources::custom_quality_label(&norm));
                        self.set_banner(format!("{plat_lbl} 音质已设为：{q_lbl}"), false);
                    }
                    _ => {
                        self.settings
                            .custom_source_platform_qualities
                            .remove(&key);
                        self.set_banner(format!("{plat_lbl} 音质已恢复跟随统一"), false);
                    }
                }
                sync_backend_runtime_globals(&self.settings);
                self.save_settings();
            }
            UiAction::ToggleCustomSourcePerPlatformExpanded => {
                self.custom_source_ui.per_platform_expanded =
                    !self.custom_source_ui.per_platform_expanded;
            }
            UiAction::SelectCustomSourceQualityTargetPlatform(target) => {
                self.custom_source_ui.custom_quality_target_platform = target;
            }
            UiAction::ApplyCustomSourceQualityInput => {
                let raw = self.custom_source_ui.custom_quality_input.trim().to_string();
                if raw.is_empty() {
                    self.set_banner(
                        "请输入自定义音质代码（例如 master、jymaster、atmos_plus）".to_string(),
                        true,
                    );
                } else {
                    self.custom_source_ui.custom_quality_focused = false;
                    let target = self.custom_source_ui.custom_quality_target_platform.clone();
                    self.custom_source_ui.custom_quality_input.clear();
                    match target {
                        Some(plat) => self.execute_action(
                            UiAction::SetCustomSourcePlatformQuality(plat, Some(raw)),
                        ),
                        None => self.execute_action(UiAction::SetCustomSourceQuality(raw)),
                    }
                }
            }
            UiAction::SetDownloadQualitySettingsBackend(be) => {
                self.download_quality_settings_backend = Some(if be.is_apple_music() {
                    PlaybackBackend::AppleMusicNative
                } else {
                    be
                });
            }
            UiAction::SetDownloadAppleMusicQuality(q) => {
                self.settings.download_apple_music_quality = q;
                self.save_settings();
                self.set_banner(format!("下载音质已设为：{}", q.label()), false);
            }
            UiAction::SetDownloadNetEaseQuality(q) => {
                self.settings.download_netease_quality = q;
                self.save_settings();
                self.set_banner(format!("下载音质已设为：{}", q.label()), false);
            }
            UiAction::SetDownloadQQQuality(q) => {
                self.settings.download_qq_quality = q;
                self.save_settings();
                self.set_banner(format!("下载音质已设为：{}", q.label()), false);
            }
            UiAction::SetDownloadKuGouQuality(q) => {
                self.settings.download_kugou_quality = q;
                self.save_settings();
                self.set_banner(format!("下载音质已设为：{}", q.label()), false);
            }
            UiAction::SetDownloadBiliQuality(q) => {
                self.settings.download_bili_quality = q;
                self.save_settings();
                self.set_banner(format!("下载音质已设为：{}", q.label()), false);
            }
            UiAction::SetDownloadSpotifyQuality(q) => {
                self.settings.download_spotify_quality = q;
                self.save_settings();
                self.set_banner(format!("下载音质已设为：{}", q.label()), false);
            }
            UiAction::SetDownloadCustomSourceQuality(q) => {
                let norm = crate::custom_sources::normalize_custom_quality_key(&q);
                self.settings.download_custom_source_quality = norm.clone();
                self.save_settings();
                let lbl = self
                    .custom_source_ui
                    .registry
                    .active_source()
                    .map(|s| s.meta.quality_display_label(&norm))
                    .unwrap_or_else(|| crate::custom_sources::custom_quality_label(&norm));
                self.set_banner(format!("下载音质已设为：{lbl}"), false);
            }
            UiAction::SetDownloadCustomSourcePlatformQuality(plat, opt_q) => {
                let key = crate::custom_sources::canonical_platform_key(&plat);
                let plat_lbl = crate::custom_sources::custom_quality_platform_label(&key);
                match opt_q {
                    Some(q) if !q.trim().is_empty() => {
                        let norm = crate::custom_sources::normalize_custom_quality_key(&q);
                        self.settings
                            .download_custom_source_platform_qualities
                            .insert(key, norm.clone());
                        let q_lbl = self
                            .custom_source_ui
                            .registry
                            .active_source()
                            .map(|s| s.meta.quality_display_label(&norm))
                            .unwrap_or_else(|| crate::custom_sources::custom_quality_label(&norm));
                        self.set_banner(format!("{plat_lbl} 下载音质已设为：{q_lbl}"), false);
                    }
                    _ => {
                        self.settings
                            .download_custom_source_platform_qualities
                            .remove(&key);
                        self.set_banner(format!("{plat_lbl} 下载音质已恢复跟随统一"), false);
                    }
                }
                self.save_settings();
            }
            UiAction::ToggleDownloadCustomSourcePerPlatformExpanded => {
                self.custom_source_ui.dl_per_platform_expanded =
                    !self.custom_source_ui.dl_per_platform_expanded;
            }
            UiAction::SelectDownloadCustomSourceQualityTargetPlatform(target) => {
                self.custom_source_ui.dl_custom_quality_target_platform = target;
            }
            UiAction::ApplyDownloadCustomSourceQualityInput => {
                let raw = self
                    .custom_source_ui
                    .dl_custom_quality_input
                    .trim()
                    .to_string();
                if raw.is_empty() {
                    self.set_banner(
                        "请输入自定义音质代码（例如 master、jymaster、atmos_plus）".to_string(),
                        true,
                    );
                } else {
                    self.custom_source_ui.dl_custom_quality_focused = false;
                    let target = self
                        .custom_source_ui
                        .dl_custom_quality_target_platform
                        .clone();
                    self.custom_source_ui.dl_custom_quality_input.clear();
                    match target {
                        Some(plat) => self.execute_action(
                            UiAction::SetDownloadCustomSourcePlatformQuality(plat, Some(raw)),
                        ),
                        None => self.execute_action(UiAction::SetDownloadCustomSourceQuality(raw)),
                    }
                }
            }
            UiAction::DownloadTrack(tr) => {
                self.context_menu = None;
                self.show_more_popover = false;
                self.more_popover_artist_submenu_open = false;
                self.enqueue_track_download(tr);
            }
            UiAction::CancelDownloadTask(task_id) => {
                if crate::custom_sources::downloader::cancel_download_task(task_id) {
                    self.sync_custom_download_tasks();
                    self.set_banner("已取消该下载任务".to_string(), false);
                }
            }
            UiAction::RetryDownloadTask(task_id) => {
                let hwnd = self.wake_hwnd;
                if crate::custom_sources::downloader::retry_download_task(
                    self.rt.handle(),
                    task_id,
                    move || Self::post_ui_wake(hwnd),
                )
                .is_some()
                {
                    self.sync_custom_download_tasks();
                    self.set_banner("已重新加入下载队列".to_string(), false);
                }
            }
            UiAction::ClearFinishedDownloads => {
                let removed = crate::custom_sources::downloader::clear_finished_downloads();
                self.sync_custom_download_tasks();
                if removed > 0 {
                    self.set_banner(format!("已清理 {removed} 条已完成下载记录"), false);
                }
            }
            UiAction::ToggleDownloadEmbedTags => {
                self.settings.download_embed_tags = !self.settings.download_embed_tags;
                self.save_settings();
                self.set_banner(
                    if self.settings.download_embed_tags {
                        "已开启下载时自动内嵌标签与封面"
                    } else {
                        "已关闭下载时自动内嵌标签与封面"
                    }
                    .to_string(),
                    false,
                );
            }
            UiAction::ToggleDownloadEmbedLyrics => {
                self.settings.download_embed_lyrics = !self.settings.download_embed_lyrics;
                self.save_settings();
                self.set_banner(
                    if self.settings.download_embed_lyrics {
                        "已开启下载时同时内嵌同步歌词"
                    } else {
                        "已关闭下载时同时内嵌同步歌词"
                    }
                    .to_string(),
                    false,
                );
            }
            UiAction::ToggleDownloadExportLrc => {
                self.settings.download_export_lrc = !self.settings.download_export_lrc;
                self.save_settings();
                self.set_banner(
                    if self.settings.download_export_lrc {
                        "已开启同步保存 .lrc 歌词文件"
                    } else {
                        "已关闭同步保存 .lrc 歌词文件"
                    }
                    .to_string(),
                    false,
                );
            }
            UiAction::PickDownloadDir => {
                if FILE_DIALOG_OPEN
                    .compare_exchange(
                        false,
                        true,
                        std::sync::atomic::Ordering::AcqRel,
                        std::sync::atomic::Ordering::Acquire,
                    )
                    .is_ok()
                {
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let picked = tokio::task::spawn_blocking(pick_local_folder_dialog)
                            .await
                            .ok()
                            .flatten();
                        FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
                        if let Some(dir) = picked {
                            let _ = tx.send(AsyncMsg::CustomSourceDownloadDirPicked(dir));
                            Self::post_ui_wake(hwnd);
                        }
                    });
                }
            }
            UiAction::OpenTrackDownloadDir => {
                let dir_cfg = self.settings.download_dir.clone();
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = tokio::task::spawn_blocking(move || {
                        crate::custom_sources::downloader::open_download_directory(&dir_cfg)
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
                    if let Err(e) = res {
                        let _ = tx.send(AsyncMsg::BannerError(e));
                        Self::post_ui_wake(hwnd);
                    }
                });
            }
            UiAction::RevealDownloadedFile(path) => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = tokio::task::spawn_blocking(move || {
                        downloads::reveal_in_explorer(&path)
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
                    if let Err(e) = res {
                        let _ = tx.send(AsyncMsg::BannerError(e));
                        Self::post_ui_wake(hwnd);
                    }
                });
            }
            UiAction::OpenLogsFolder => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = tokio::task::spawn_blocking(crate::logger::open_logs_folder)
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r);
                    if let Err(e) = res {
                        let _ = tx.send(AsyncMsg::BannerError(e));
                        Self::post_ui_wake(hwnd);
                    }
                });
            }
            UiAction::TogglePauseDownloads(pause) => {
                self.downloads_paused = pause;
                let tx = self.tx.clone();
                self.rt.spawn(async move {
                    if let Ok(Err(e)) =
                        tokio::task::spawn_blocking(move || am_agent::control_downloads_queue(pause))
                            .await
                    {
                        let _ = tx.send(AsyncMsg::BannerError(e));
                    }
                });
            }
            UiAction::PlayDownload(p) => {
                let _ = self.tx.send(AsyncMsg::LocalAudioFilesPicked(vec![PathBuf::from(p)]));
                Self::post_ui_wake(self.wake_hwnd);
            }
            UiAction::RevealDownload(p) => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = tokio::task::spawn_blocking(move || downloads::reveal_in_explorer(&p))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r);
                    if let Err(e) = res {
                        let _ = tx.send(AsyncMsg::BannerError(e));
                        Self::post_ui_wake(hwnd);
                    }
                });
            }
            UiAction::DeleteDownload(p) => {
                let name = Path::new(&p)
                    .file_name()
                    .map_or_else(|| p.clone(), |n| n.to_string_lossy().into_owned());
                self.open_confirm_prompt(ConfirmPrompt {
                    title: "将此项目移到回收站？",
                    subject: name,
                    note: "可从 Windows 回收站还原。",
                    confirm_label: "移到回收站",
                    destructive: true,
                    action: ConfirmAction::RecycleDownload(p),
                });
            }
            UiAction::ConfirmPromptAccept => {
                if !self.close_prompt_open {
                    return;
                }
                self.close_prompt_open = false;
                match self.confirm_prompt.as_ref().map(|c| c.action.clone()) {
                    Some(ConfirmAction::RecycleDownload(p)) => self.recycle_download_async(p),
                    Some(ConfirmAction::AddLocalFolders(dirs)) => self.add_local_folder_sources(dirs),
                    Some(ConfirmAction::Run(action)) => self.execute_action(*action),
                    None => {}
                }
            }
            UiAction::SetPlaybackBackend(next) => {
                if next != PlaybackBackend::Bilibili {
                    self.bili_video_engine.cancel_portrait_preload(true);
                }
                self.switch_playback_backend(next);
            }
            UiAction::StartWebAmLogin => {
                self.open_native_am_login_dialog();
            }
            UiAction::NativeAmLoginSubmit => {
                self.native_am_login_submit();
            }
            UiAction::NativeAmLoginCancel => {
                self.native_am_login_cancel();
            }
            UiAction::NativeAmLogout => {
                self.native_am_logout();
            }
            UiAction::StartSpotifyLogin => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.set_banner(
                    "请在打开的窗口中登录 Spotify".to_string(),
                    false,
                );
                self.rt.spawn(async move {
                    match spotify_player::start_login_window().await {
                        Ok(st) => {
                            let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(st));
                            let _ = tx.send(AsyncMsg::BannerNotice(
                                "请在打开的窗口中登录 Spotify".to_string(),
                            ));
                        }
                        Err(e) => {
                            let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(
                                spotify_player::get_status(),
                            ));
                            let _ = tx.send(AsyncMsg::BannerError(e));
                        }
                    }
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::ToggleSpotifyWindow => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    match spotify_player::toggle_window_visibility_async().await {
                        Ok(_) => {
                            let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(
                                spotify_player::get_status(),
                            ));
                        }
                        Err(e) => {
                            let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(
                                spotify_player::get_status(),
                            ));
                            let _ = tx.send(AsyncMsg::BannerError(e));
                        }
                    }
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::SyncSpotifyToken => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                let st_now = spotify_player::get_status();
                if !st_now.running && !st_now.window_visible && !st_now.logged_in {
                    self.set_banner(
                        "请先登录 Spotify".to_string(),
                        true,
                    );
                    return;
                }
                self.rt.spawn(async move {
                    let _ = spotify_player::poll_and_sync_state().await;
                    let st = spotify_player::get_status();
                    let captured = st.token_captured || st.logged_in;
                    let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(st));
                    if captured {
                        let _ = tx.send(AsyncMsg::BannerNotice(
                            "已同步登录状态".to_string(),
                        ));
                    } else {
                        let _ = tx.send(AsyncMsg::BannerNotice(
                            "未获取到登录状态，请在网页窗口中登录后重试".to_string(),
                        ));
                    }
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::PasteSpotifyToken => {
                if let Some(clip) = read_clipboard_unicode_text() {
                    if !self.apply_pasted_spotify_token(&clip) {
                        self.set_banner(
                            "剪贴板中没有有效的 Spotify 令牌".to_string(),
                            true,
                        );
                    }
                } else {
                    self.set_banner("剪贴板为空".to_string(), true);
                }
            }
            UiAction::VerifySpotifyAccount => {
                if self.settings.spotify_token.trim().is_empty() && !spotify_api::has_saved_session() {
                    self.set_banner(
                        "请先登录 Spotify".to_string(),
                        true,
                    );
                } else {
                    self.set_banner("正在验证账号…".to_string(), false);
                    self.verify_spotify_account_async(self.settings.spotify_token.clone(), true);
                }
            }
            UiAction::ShutdownSpotify => {
                self.spotify_status.running = false;
                self.spotify_status.window_visible = false;
                if self.wake_hwnd != 0 {
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        spotify_player::shutdown_async().await;
                        let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(
                            spotify_player::get_status(),
                        ));
                        let _ = tx.send(AsyncMsg::BannerNotice(
                            "已停止 Spotify".to_string(),
                        ));
                        Self::post_ui_wake(hwnd);
                    });
                } else {
                    spotify_player::shutdown();
                    self.spotify_status = spotify_player::get_status();
                    self.set_banner("已停止 Spotify".to_string(), false);
                }
            }
            UiAction::LogoutSpotify => {
                self.settings.spotify_token.clear();
                self.settings.spotify_user_id.clear();
                self.settings.spotify_display_name.clear();
                self.settings.spotify_avatar_url.clear();
                self.settings.spotify_is_premium = false;
                self.bump_sidebar_epoch();
                self.spotify_auth_epoch = self.spotify_auth_epoch.wrapping_add(1);
                sync_backend_runtime_globals(&self.settings);
                self.save_settings();
                self.spotify_account = None;
                self.spotify_status.running = false;
                self.spotify_status.logged_in = false;
                self.spotify_status.token_captured = false;
                self.spotify_status.window_visible = false;
                self.playlist_cache.clear_sidebar_for(PlaybackBackend::Spotify);
                self.save_playlist_cache_async();
                if self.settings.playback_backend == PlaybackBackend::Spotify {
                    self.sidebar_playlists.clear();
                    self.recent_history_bundle = PlayHistoryBundle::default();
                    self.recent_history_rev = self.recent_history_rev.wrapping_add(1);
                }
                if self.wake_hwnd != 0 {
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        spotify_player::logout_async().await;
                        let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(
                            spotify_player::get_status(),
                        ));
                        Self::post_ui_wake(hwnd);
                    });
                } else {
                    spotify_player::logout();
                    self.spotify_status = spotify_player::get_status();
                }
                self.set_banner("已退出登录".to_string(), false);
            }
            UiAction::SetSpotifyQuality(q) => {
                self.settings.spotify_quality = q;
                sync_backend_runtime_globals(&self.settings);
                self.save_settings();
            }
            UiAction::StartNetEaseQrLogin => {
                use std::sync::atomic::Ordering::Relaxed;
                let seq = self.netease_qr_seq.fetch_add(1, Relaxed).wrapping_add(1);
                let active_seq = std::sync::Arc::clone(&self.netease_qr_seq);
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.set_banner("正在生成二维码…".to_string(), false);
                self.rt.spawn(async move {
                    let started = netease_api::start_qr_login().await;
                    if active_seq.load(Relaxed) != seq {
                        return;
                    }
                    match started {
                        Ok(qr) => {
                            let key = qr.unikey.clone();
                            let _ = tx.send(AsyncMsg::NetEaseQrStarted(qr));
                            Self::post_ui_wake(hwnd);
                            // Poll QR status cleanly in background (up to ~120s)
                            for _ in 0..75 {
                                tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
                                let polled = netease_api::poll_qr_login(&key).await;
                                if active_seq.load(Relaxed) != seq {
                                    return;
                                }
                                match polled {
                                    Ok(res) => {
                                        let done = res.code == 800 || res.code == 803;
                                        let _ = tx.send(AsyncMsg::NetEaseQrPolled {
                                            unikey: key.clone(),
                                            code: res.code,
                                            message: res.message,
                                            cookie: res.cookie,
                                        });
                                        Self::post_ui_wake(hwnd);
                                        if done {
                                            return;
                                        }
                                    }
                                    Err(_) => {}
                                }
                            }
                            // Nobody asks about this code any more, so it must not look usable.
                            let _ = tx.send(AsyncMsg::NetEaseQrPolled {
                                unikey: key,
                                code: 800,
                                message: "二维码已过期，请点击刷新".to_string(),
                                cookie: None,
                            });
                            Self::post_ui_wake(hwnd);
                        }
                        Err(e) => {
                            let _ = tx.send(AsyncMsg::BannerError(e));
                            Self::post_ui_wake(hwnd);
                        }
                    }
                });
            }
            UiAction::OpenQrZoomModal => {
                if self.has_active_account_qr() {
                    self.qr_zoom_open = true;
                }
            }
            UiAction::CloseQrZoomModal => {
                self.qr_zoom_open = false;
            }
            UiAction::CancelNetEaseQrLogin => {
                self.end_netease_qr();
                self.qr_zoom_open = false;
            }
            UiAction::PasteNetEaseCookie => {
                if let Some(clip) = read_clipboard_unicode_text() {
                    if !self.apply_pasted_netease_cookie(&clip) {
                        self.set_banner("剪贴板中没有有效的网易云音乐 Cookie".to_string(), true);
                    }
                } else {
                    self.set_banner("剪贴板为空".to_string(), true);
                }
            }
            UiAction::ClearNetEaseAuth => {
                self.settings.netease_cookie.clear();
                self.ne_inbox.reset();
                self.settings.netease_uid = 0;
                self.settings.netease_nickname.clear();
                self.settings.netease_avatar_url.clear();
                self.settings.netease_vip_label.clear();
                self.settings.netease_vip_level = 0;
                self.settings.netease_is_vip = false;
                self.netease_liked_ids.clear();
                self.bump_sidebar_epoch();
                self.save_settings();
                self.end_netease_qr();
                self.netease_account = netease_api::NetEaseAccountInfo {
                    logged_in: false,
                    message: "已退出登录".to_string(),
                    ..Default::default()
                };
                self.stop_listen_together_poller();
                self.listen_together.in_room = false;
                self.listen_together.room_id.clear();
                self.listen_together.users.clear();
                self.listen_together.room_tracks.clear();
                self.listen_together.mutual_friends.clear();
                self.listen_together.inbox_invites.clear();
                self.listen_together.vip_warning = None;
                self.playlist_cache.clear_sidebar_for(PlaybackBackend::NetEase);
                self.save_playlist_cache_async();
                if self.settings.playback_backend == PlaybackBackend::NetEase {
                    self.sidebar_playlists.clear();
                }
                self.set_banner("已退出登录".to_string(), false);
            }
            UiAction::SetNetEaseQuality(q) => {
                self.settings.netease_quality = q;
                self.save_settings();
            }
            UiAction::ToggleNetEaseScrobble => {
                self.settings.netease_scrobble = !self.settings.netease_scrobble;
                self.save_settings();
            }
            UiAction::OpenWebNetEase => {
                open_external_browser("https://music.163.com/");
            }
            UiAction::OpenWebQQMusic => {
                open_external_browser("https://y.qq.com/");
            }
            UiAction::StartQQQrLogin(mode) => {
                self.qq_qr_create_seq = self.qq_qr_create_seq.wrapping_add(1);
                let create_seq = self.qq_qr_create_seq;
                self.qq_qr_session = None;
                self.qq_qr_art_key = None;
                self.qq_qr_poll_in_flight = false;
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.set_banner(
                    match mode {
                        qq_api::QQQrLoginMode::QQ => "正在生成二维码…",
                        qq_api::QQQrLoginMode::WeChat => "正在生成二维码…",
                    }
                    .to_string(),
                    false,
                );
                self.rt.spawn(async move {
                    let res = qq_api::create_qq_qr_session(mode).await;
                    let _ = tx.send(AsyncMsg::QQQrSessionCreated(create_seq, res));
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::CancelQQQrLogin => {
                self.qq_qr_create_seq = self.qq_qr_create_seq.wrapping_add(1);
                self.qq_qr_session = None;
                self.qq_qr_art_key = None;
                self.qq_qr_poll_in_flight = false;
                self.qr_zoom_open = false;
            }
            UiAction::PasteQQCookie => {
                if let Some(clip) = read_clipboard_unicode_text() {
                    if clip.trim().is_empty() {
                        self.set_banner("剪贴板为空".to_string(), true);
                    } else {
                        let _ = self.apply_pasted_qq_cookie(&clip);
                    }
                } else {
                    self.set_banner("剪贴板为空".to_string(), true);
                }
            }
            UiAction::ClearQQAuth => {
                self.settings.qq_cookie.clear();
                self.settings.qq_uin.clear();
                self.settings.qq_nickname.clear();
                self.settings.qq_avatar_url.clear();
                self.bump_sidebar_epoch();
                sync_backend_runtime_globals(&self.settings);
                self.save_settings();
                self.qq_qr_create_seq = self.qq_qr_create_seq.wrapping_add(1);
                self.qq_qr_session = None;
                self.qq_qr_art_key = None;
                self.qq_qr_poll_in_flight = false;
                self.qq_account = qq_api::QQAccountInfo {
                    logged_in: false,
                    message: "已退出登录".to_string(),
                    ..Default::default()
                };
                self.playlist_cache.clear_sidebar_for(PlaybackBackend::QQMusic);
                self.save_playlist_cache_async();
                if self.settings.playback_backend == PlaybackBackend::QQMusic {
                    self.sidebar_playlists.clear();
                }
                self.set_banner("已退出登录".to_string(), false);
            }
            UiAction::SetQQQuality(q) => {
                self.settings.qq_quality = q;
                self.save_settings();
            }
            UiAction::PickLocalFolder => {
                self.spawn_sta_file_dialog(|tx, _hwnd| {
                    if let Some(folder) = pick_local_folder_dialog() {
                        let _ = tx.send(AsyncMsg::LocalFolderPicked(folder));
                    }
                });
            }
            UiAction::PickLyricsLibraryDir => {
                self.spawn_sta_file_dialog(|tx, _hwnd| {
                    if let Some(folder) = pick_local_folder_dialog() {
                        let _ = tx.send(AsyncMsg::LyricsLibraryDirPicked(folder));
                    }
                });
            }
            UiAction::RemoveLyricsLibraryDir(dir) => {
                let prev_len = self.settings.lyrics_library_dirs.len();
                self.settings
                    .lyrics_library_dirs
                    .retain(|d| !d.eq_ignore_ascii_case(&dir));
                if self.settings.lyrics_library_dirs.len() != prev_len {
                    self.save_settings();
                    lyrics::invalidate_local_lyrics_cache();
                    self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
                    self.sync_local_library_watcher_and_lyrics_index();
                    self.set_banner("已移除歌词文件夹".to_string(), false);
                }
            }
            UiAction::SetLocalMusicSubTab(tab) => {
                if self.local_music_subtab != tab {
                    self.local_music_subtab = tab;
                    self.local_more_menu_open = false;
                    self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
                    self.scroll_y = 0.0;
                    self.scroll_target_y = 0.0;
                    self.scroll_vel_y = 0.0;
                    self.local_master_scroll_y = 0.0;
                    self.local_master_scroll_target_y = 0.0;
                    self.local_master_scroll_vel_y = 0.0;
                }
            }
            UiAction::SetLocalMusicTab(tab) => {
                let target_sub = tab.to_subtab();
                if self.local_music_subtab != target_sub {
                    self.local_music_subtab = target_sub;
                    self.local_more_menu_open = false;
                    self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
                    self.scroll_y = 0.0;
                    self.scroll_target_y = 0.0;
                    self.scroll_vel_y = 0.0;
                    self.local_master_scroll_y = 0.0;
                    self.local_master_scroll_target_y = 0.0;
                    self.local_master_scroll_vel_y = 0.0;
                    if tab == LocalMusicTab::Downloads {
                        self.fetch_library_route(&PageRoute::LibDownloads);
                        self.refresh_am_auto_add_pending_count_async();
                    }
                    self.reveal_local_rows();
                }
            }
            UiAction::OpenLocalMusicDownloadsTab => {
                self.local_music_subtab = LocalMusicSubTab::Downloads;
                self.local_more_menu_open = false;
                self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
                if self.route != PageRoute::LocalMusic {
                    self.navigate_to(PageRoute::LocalMusic);
                }
                self.local_music_subtab = LocalMusicSubTab::Downloads;
                self.scroll_y = 0.0;
                self.scroll_target_y = 0.0;
                self.scroll_vel_y = 0.0;
                self.fetch_library_route(&PageRoute::LibDownloads);
                self.refresh_am_auto_add_pending_count_async();
                self.reveal_local_rows();
            }
            UiAction::SelectLocalMasterGroup { tab, key } => {
                self.local_more_menu_open = false;
                let slot = match tab {
                    LocalMusicTab::Artists => Some(&mut self.local_selected_artist_key),
                    LocalMusicTab::Albums => Some(&mut self.local_selected_album_key),
                    LocalMusicTab::Folders => Some(&mut self.local_selected_folder_key),
                    LocalMusicTab::Default | LocalMusicTab::Downloads => None,
                };
                if let Some(s) = slot {
                    if s.as_deref() != Some(key.as_str()) {
                        *s = Some(key);
                        self.scroll_y = 0.0;
                        self.scroll_target_y = 0.0;
                        self.scroll_vel_y = 0.0;
                        self.reveal_local_rows();
                    }
                }
            }
            UiAction::PlayLocalVisibleTracks { index } => {
                let (mx, my) = self.mouse_pos;
                if self.local_batch.rows_rect.contains(mx, my) {
                    let (ctrl, shift) = selection_modifiers();
                    if ctrl || shift {
                        self.handle_local_row_select(index, shift);
                        return;
                    }
                }
                self.local_more_menu_open = false;
                let list = self.current_local_visible_tracks();
                if !list.is_empty() {
                    let idx = index.min(list.len().saturating_sub(1));
                    self.play_tracks_async_for_backend(
                        list,
                        idx,
                        None,
                        Some(PlaybackBackend::Local),
                    );
                }
            }
            UiAction::OpenLocalVisibleTrackContextMenu { index, anchor } => {
                if let Some(track) = self.local_visible_track_at(index) {
                    self.execute_action(UiAction::OpenTrackContextMenu { track, anchor });
                }
            }
            UiAction::CycleLocalSortColumn(col) => {
                self.handle_local_cycle_sort_column(col);
            }
            UiAction::SetLocalSortMode(mode) => {
                self.handle_local_set_sort_mode(mode);
            }
            UiAction::EnterLocalBatchMode => {
                self.handle_local_enter_batch_mode();
            }
            UiAction::ExitLocalBatchMode => {
                self.handle_local_exit_batch_mode();
            }
            UiAction::LocalBatchToggleTrack(track_id) => {
                let visible = self.current_local_visible_tracks_arc();
                match visible.iter().position(|t| t.id == track_id) {
                    Some(index) if selection_modifiers().1 => {
                        self.handle_local_row_select(index, true)
                    }
                    _ => self.handle_local_batch_toggle_track(track_id),
                }
            }
            UiAction::LocalBatchToggleSelectAll => {
                self.handle_local_batch_toggle_select_all();
            }
            UiAction::LocalBatchPlaySelected => {
                self.handle_local_batch_play_selected();
            }
            UiAction::LocalBatchQueueNextSelected => {
                self.handle_local_batch_queue_next_selected();
            }
            UiAction::LocalBatchTogglePlaylistMenu => {
                self.handle_local_batch_toggle_playlist_menu();
            }
            UiAction::LocalBatchClosePlaylistMenu => {
                self.local_batch.playlist_menu_open = false;
            }
            UiAction::LocalBatchAddToPlaylist {
                playlist_id,
                playlist_name,
            } => {
                self.handle_local_batch_add_to_playlist(playlist_id, playlist_name);
            }
            UiAction::LocalBatchRemoveSelected => {
                self.handle_local_batch_remove_selected();
            }
            UiAction::LocalPlaylist(action) => self.handle_local_playlist_action(action),
            UiAction::PlayLocalMusicShuffled => {
                self.local_more_menu_open = false;
                let list = self.current_local_visible_tracks();
                if !list.is_empty() {
                    self.apply_shuffle_mode(true);
                    let idx = if list.len() > 1 {
                        random_start_index(list.len())
                    } else {
                        0
                    };
                    self.play_tracks_async_for_backend(
                        list,
                        idx,
                        None,
                        Some(PlaybackBackend::Local),
                    );
                }
            }
            UiAction::FocusLocalFilter => {
                self.local_more_menu_open = false;
                self.local_filter_focused = true;
                self.search_focused = false;
                self.token_box_focused = false;
                self.nas_editor.focused_field = None;
            }
            UiAction::ClearLocalFilter => {
                self.local_filter_query.clear();
                self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
            }
            UiAction::ToggleLocalSourcesChips => {
                self.local_sources_panel_open = !self.local_sources_panel_open;
                self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
            }
            UiAction::ToggleLocalMoreMenu => {
                self.local_more_menu_open = !self.local_more_menu_open;
                self.local_more_menu_first = 0;
            }
            UiAction::CloseLocalMoreMenu => {
                self.local_more_menu_open = false;
            }
            UiAction::BatchMatchLocalMetadata => {
                self.local_more_menu_open = false;
                self.sync_local_library_watcher_and_lyrics_index();
                self.execute_action(UiAction::RematchAllLocalCovers);
            }
            UiAction::OpenLocalFolderPickerModal => {
                self.local_more_menu_open = false;
                self.local_filter_focused = false;
                self.local_folder_modal = Some(self.build_local_folder_picker_modal_state());
            }
            UiAction::CloseLocalFolderPickerModal => {
                self.local_folder_modal = None;
            }
            UiAction::ToggleLocalFolderModalEntry(idx) => {
                if let Some(ref mut modal) = self.local_folder_modal {
                    if let Some(entry) = modal.entries.get_mut(idx) {
                        entry.checked = !entry.checked;
                    }
                }
            }
            UiAction::AddFolderInLocalFolderModal => {
                self.spawn_sta_file_dialog(|tx, _hwnd| {
                    if let Some(folder) = pick_local_folder_dialog() {
                        let _ = tx.send(AsyncMsg::LocalFolderPicked(folder));
                    }
                });
            }
            UiAction::ConfirmLocalFolderPickerModal => {
                if let Some(modal) = self.local_folder_modal.take() {
                    let changed = Self::apply_local_folder_modal_entries(
                        &mut self.settings.local_sources,
                        &modal.entries,
                    );
                    sync_backend_runtime_globals(&self.settings);
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                    self.clear_page_mem_cache();
                    self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
                    let any_enabled = self.settings.local_sources.iter().any(|s| s.enabled);
                    if !any_enabled {
                        self.local_songs.clear();
                        self.local_track_file_sizes.clear();
                        self.local_track_folder_paths.clear();
                        self.local_albums.clear();
                        self.local_artists.clear();
                        self.local_folders.clear();
                        self.local_playlists.clear();
                        self.local_home_summary.clear();
                        self.sync_local_library_watcher_and_lyrics_index();
                        self.set_banner("未选择文件夹".to_string(), false);
                    } else if changed {
                        self.sync_local_library_watcher_and_lyrics_index();
                        self.scan_local_library(true);
                        self.set_banner("正在扫描…".to_string(), false);
                    } else {
                        self.sync_local_library_watcher_and_lyrics_index();
                        self.scan_local_library(true);
                    }
                }
            }
            UiAction::RevealLocalTrackInExplorer(track_id) => {
                self.context_menu = None;
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = tokio::task::spawn_blocking(move || {
                        let Some(path) = local_media::find_local_track_path(&track_id) else {
                            return Err("找不到此歌曲的文件".to_string());
                        };
                        let p_str = path.to_string_lossy().to_string();
                        downloads::reveal_in_explorer(&p_str)
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
                    if let Err(e) = res {
                        let _ = tx.send(AsyncMsg::BannerError(e));
                        Self::post_ui_wake(hwnd);
                    }
                });
            }
            UiAction::PickLocalAudioFiles => {
                self.local_more_menu_open = false;
                self.spawn_sta_file_dialog(|tx, _hwnd| {
                    let paths = pick_local_audio_files_dialog();
                    if !paths.is_empty() {
                        let _ = tx.send(AsyncMsg::LocalAudioFilesPicked(paths));
                    }
                });
            }
            UiAction::ToggleNasEditor => {
                self.nas_editor.open = !self.nas_editor.open;
                if self.nas_editor.open {
                    if self.nas_editor.kind == LocalSourceKind::LocalFolder {
                        self.nas_editor.kind = LocalSourceKind::SmbShare;
                    }
                    self.nas_editor.focused_field = Some(0);
                    self.nas_editor.test_result = None;
                } else {
                    self.nas_editor.focused_field = None;
                }
            }
            UiAction::SetNasEditorKind(kind) => {
                self.nas_editor.kind = kind;
                self.nas_editor.test_result = None;
            }
            UiAction::FocusNasField(idx) => {
                self.nas_editor.open = true;
                self.nas_editor.focused_field = Some(idx.min(2));
                self.search_focused = false;
                self.token_box_focused = false;
            }
            UiAction::TestNasConnection => {
                let path_or_url = self.nas_editor.path_or_url.trim().to_string();
                if path_or_url.is_empty() {
                    self.set_banner("请输入路径或地址".to_string(), true);
                    return;
                }
                let kind = self.nas_editor.kind;
                let source = LocalNasSource {
                    id: local_media::make_source_id(kind, &path_or_url),
                    name: infer_nas_source_name(kind, &path_or_url),
                    kind,
                    path_or_url,
                    username: self.nas_editor.username.trim().to_string(),
                    password: self.nas_editor.password.clone(),
                    enabled: true,
                    recursive: true,
                };
                self.nas_editor.testing = true;
                self.nas_editor.test_result = None;
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.set_banner("正在连接…".to_string(), false);
                self.rt.spawn(async move {
                    let (ok, message) = match local_media::test_source_connection(&source).await {
                        Ok(msg) => (true, msg),
                        Err(err) => (false, err),
                    };
                    let _ = tx.send(AsyncMsg::LocalSourceTested { ok, message });
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::SaveNasSource => {
                let path_or_url = self.nas_editor.path_or_url.trim().to_string();
                if path_or_url.is_empty() {
                    self.set_banner("请输入路径或地址".to_string(), true);
                    return;
                }
                let kind = self.nas_editor.kind;
                let id = local_media::make_source_id(kind, &path_or_url);
                let new_src = LocalNasSource {
                    id: id.clone(),
                    name: infer_nas_source_name(kind, &path_or_url),
                    kind,
                    path_or_url,
                    username: self.nas_editor.username.trim().to_string(),
                    password: self.nas_editor.password.clone(),
                    enabled: true,
                    recursive: true,
                };
                if let Some(existing) = self.settings.local_sources.iter_mut().find(|s| s.id == id) {
                    *existing = new_src;
                } else {
                    self.settings.local_sources.push(new_src);
                }
                sync_backend_runtime_globals(&self.settings);
                self.save_settings();
                self.nas_editor.open = false;
                self.nas_editor.focused_field = None;
                self.nas_editor.path_or_url.clear();
                self.nas_editor.username.clear();
                self.nas_editor.password.clear();
                self.nas_editor.test_result = None;
                self.set_banner("正在扫描…".to_string(), false);
                self.sync_local_library_watcher_and_lyrics_index();
                self.scan_local_library(true);
            }
            UiAction::RemoveLocalSource(id) => {
                let prev_len = self.settings.local_sources.len();
                self.settings.local_sources.retain(|s| s.id != id);
                if self.settings.local_sources.len() != prev_len {
                    self.bump_sidebar_epoch();
                    sync_backend_runtime_globals(&self.settings);
                    self.save_settings();
                    self.clear_page_mem_cache();
                    self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
                    if self.settings.local_sources.is_empty() {
                        self.local_songs.clear();
                        self.local_albums.clear();
                        self.local_artists.clear();
                        self.local_folders.clear();
                        self.local_playlists.clear();
                        self.local_home_summary.clear();
                        self.playlist_cache.clear_sidebar_for(PlaybackBackend::Local);
                        self.save_playlist_cache_async();
                        if self.settings.playback_backend == PlaybackBackend::Local {
                            self.home_shelves.clear();
                            self.browse_shelves.clear();
                            self.home_albums.clear();
                            self.home_playlists.clear();
                            self.home_songs.clear();
                            self.lib_cards.clear();
                            self.lib_songs.clear();
                            self.sidebar_playlists.clear();
                        }
                    }
                    self.sync_local_library_watcher_and_lyrics_index();
                    self.set_banner("已移除音乐文件夹".to_string(), false);
                    if !self.settings.local_sources.is_empty() {
                        self.scan_local_library(true);
                    }
                }
            }
            UiAction::RescanLocalLibrary | UiAction::RescanLocalMedia => {
                self.local_more_menu_open = false;
                if self.settings.local_sources.is_empty() {
                    self.set_banner("请先添加音乐文件夹".to_string(), true);
                } else {
                    self.clear_page_mem_cache();
                    self.set_banner("正在扫描…".to_string(), false);
                    self.sync_local_library_watcher_and_lyrics_index();
                    self.scan_local_library(true);
                }
            }
            UiAction::OpenSettingsForLocalNas => {
                self.settings_scroll_to_local_nas = true;
                self.execute_action(UiAction::OpenSettingsSubpage(
                    settings_nav::SettingsSectionId::Library,
                ));
                self.nas_editor.open = true;
                if self.nas_editor.kind == LocalSourceKind::LocalFolder {
                    self.nas_editor.kind = LocalSourceKind::SmbShare;
                }
                self.nas_editor.focused_field = Some(0);
            }
            UiAction::StartKuGouQrLogin(mode) => {
                use std::sync::atomic::Ordering::Relaxed;
                self.kugou_qr_mode = mode;
                let seq = self.kugou_qr_seq.fetch_add(1, Relaxed).wrapping_add(1);
                let active_seq = std::sync::Arc::clone(&self.kugou_qr_seq);
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.set_banner("正在生成二维码…".to_string(), false);
                self.rt.spawn(async move {
                    let started = kugou_api::generate_qr_login_with_mode(mode).await;
                    if active_seq.load(Relaxed) != seq {
                        return;
                    }
                    match started {
                        Ok(qr) => {
                            let key = qr.unikey.clone();
                            let _ = tx.send(AsyncMsg::KuGouQrStarted(qr));
                            Self::post_ui_wake(hwnd);
                            for _ in 0..90 {
                                tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
                                let polled = kugou_api::poll_qr_login_with_mode(&key, mode).await;
                                if active_seq.load(Relaxed) != seq {
                                    return;
                                }
                                if let Ok(res) = polled {
                                    let done = res.code == 4 || res.code == 0;
                                    let _ = tx.send(AsyncMsg::KuGouQrPolled {
                                        unikey: key.clone(),
                                        res,
                                    });
                                    Self::post_ui_wake(hwnd);
                                    if done {
                                        return;
                                    }
                                }
                            }
                            let _ = tx.send(AsyncMsg::KuGouQrPolled {
                                unikey: key,
                                res: kugou_api::KuGouQrPollResult {
                                    code: 0,
                                    message: "二维码已过期，请点击刷新".to_string(),
                                    ..Default::default()
                                },
                            });
                            Self::post_ui_wake(hwnd);
                        }
                        Err(e) => {
                            let _ = tx.send(AsyncMsg::BannerError(e));
                            Self::post_ui_wake(hwnd);
                        }
                    }
                });
            }
            UiAction::CancelKuGouQrLogin => {
                self.end_kugou_qr();
                self.qr_zoom_open = false;
            }
            UiAction::PasteKuGouCookie => {
                if let Some(clip) = read_clipboard_unicode_text() {
                    if !self.apply_pasted_kugou_cookie(&clip) {
                        self.set_banner(
                            "剪贴板中没有有效的酷狗音乐 Cookie".to_string(),
                            true,
                        );
                    }
                } else {
                    self.set_banner("剪贴板为空".to_string(), true);
                }
            }
            UiAction::VerifyKuGouAccount => {
                if self.settings.kugou_cookie.trim().is_empty() {
                    self.set_banner("请先登录酷狗音乐".to_string(), true);
                } else {
                    self.set_banner("正在验证账号…".to_string(), false);
                    self.verify_kugou_account_async(self.settings.kugou_cookie.clone(), true);
                }
            }
            UiAction::ClearKuGouAuth => {
                if kugou_api::parse_kugou_cookie(&self.settings.kugou_cookie).is_lite() {
                    self.settings.kugou_dfid.clear();
                }
                self.settings.kugou_cookie.clear();
                self.settings.kugou_uid = 0;
                self.settings.kugou_nickname.clear();
                self.settings.kugou_avatar_url.clear();
                self.bump_sidebar_epoch();
                sync_backend_runtime_globals(&self.settings);
                self.save_settings();
                self.end_kugou_qr();
                self.kugou_account = kugou_api::KuGouAccountInfo {
                    logged_in: false,
                    message: "已退出登录".to_string(),
                    ..Default::default()
                };
                self.playlist_cache.clear_sidebar_for(PlaybackBackend::KuGou);
                self.save_playlist_cache_async();
                if self.settings.playback_backend == PlaybackBackend::KuGou {
                    self.sidebar_playlists.clear();
                }
                self.set_banner("已退出登录".to_string(), false);
            }
            UiAction::SetKuGouQuality(q) => {
                if self.settings.kugou_quality != q {
                    self.settings.kugou_quality = q;
                    sync_backend_runtime_globals(&self.settings);
                    self.save_settings();
                }
            }
            UiAction::OpenWebKuGou => {
                self.rt.spawn(async move {
                    let _ = tokio::task::spawn_blocking(|| {
                        open_external_browser("https://www.kugou.com/");
                    })
                    .await;
                });
            }
            UiAction::StartBiliQrLogin => {
                let seq = self
                    .bili_qr_seq
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    .wrapping_add(1);
                let active_seq = std::sync::Arc::clone(&self.bili_qr_seq);
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.set_banner("正在生成二维码…".to_string(), false);
                self.rt.spawn(async move {
                    match bilibili_api::generate_qr_login().await {
                        Ok(qr) => {
                            if active_seq.load(std::sync::atomic::Ordering::Relaxed) != seq {
                                return;
                            }
                            let key = qr.unikey.clone();
                            let _ = tx.send(AsyncMsg::BiliQrStarted(qr));
                            Self::post_ui_wake(hwnd);
                            let mut consecutive_errs = 0u32;
                            for _ in 0..90 {
                                tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
                                if active_seq.load(std::sync::atomic::Ordering::Relaxed) != seq {
                                    return;
                                }
                                match bilibili_api::poll_qr_login(&key).await {
                                    Ok(res) => {
                                        if active_seq.load(std::sync::atomic::Ordering::Relaxed)
                                            != seq
                                        {
                                            return;
                                        }
                                        consecutive_errs = 0;
                                        let done = res.code == 0 || res.code == 86038;
                                        let _ = tx.send(AsyncMsg::BiliQrPolled {
                                            unikey: key.clone(),
                                            code: res.code,
                                            message: res.message,
                                            cookie: res.cookie,
                                        });
                                        Self::post_ui_wake(hwnd);
                                        if done {
                                            break;
                                        }
                                    }
                                    Err(e) => {
                                        if active_seq.load(std::sync::atomic::Ordering::Relaxed)
                                            != seq
                                        {
                                            return;
                                        }
                                        consecutive_errs += 1;
                                        crate::logger::warn(
                                            "bili",
                                            &format!(
                                                "Bilibili QR poll error ({consecutive_errs}/6): {e}"
                                            ),
                                        );
                                        if consecutive_errs >= 6 {
                                            let _ = tx.send(AsyncMsg::BiliQrPolled {
                                                unikey: key.clone(),
                                                code: -1,
                                                message: format!("轮询登录状态失败：{e}"),
                                                cookie: None,
                                            });
                                            Self::post_ui_wake(hwnd);
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            if active_seq.load(std::sync::atomic::Ordering::Relaxed) != seq {
                                return;
                            }
                            let _ = tx.send(AsyncMsg::BannerError(e));
                            Self::post_ui_wake(hwnd);
                        }
                    }
                });
            }
            UiAction::CancelBiliQrLogin => {
                self.bili_qr_seq
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.bili_qr = None;
                self.qr_zoom_open = false;
            }
            UiAction::PasteBiliCookie => {
                if let Some(clip) = read_clipboard_unicode_text() {
                    if !self.apply_pasted_bili_cookie(&clip) {
                        self.set_banner(
                            "剪贴板中没有有效的 B 站 Cookie".to_string(),
                            true,
                        );
                    }
                } else {
                    self.set_banner("剪贴板为空".to_string(), true);
                }
            }
            UiAction::VerifyBiliAccount => {
                if self.settings.bili_cookie.trim().is_empty() {
                    self.set_banner("请先登录 B 站".to_string(), true);
                } else {
                    self.set_banner("正在验证账号…".to_string(), false);
                    self.verify_bili_account_async(self.settings.bili_cookie.clone(), true);
                }
            }
            UiAction::ClearBiliAuth => {
                self.settings.bili_cookie.clear();
                self.settings.bili_nickname.clear();
                self.settings.bili_avatar_url.clear();
                self.settings.bili_uid = 0;
                self.bump_sidebar_epoch();
                sync_backend_runtime_globals(&self.settings);
                self.save_settings();
                self.bili_qr_seq
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.bili_qr = None;
                self.bili_social = BiliSocialUiState {
                    msg_epoch: self.bili_social.msg_epoch.wrapping_add(1),
                    dyn_epoch: self.bili_social.dyn_epoch.wrapping_add(1),
                    fav_epoch: self.bili_social.fav_epoch.wrapping_add(1),
                    ..Default::default()
                };
                self.bili_video_stage.is_favored = false;
                self.bili_video_stage.fav_busy = false;
                self.bili_account = bilibili_api::BiliAccountInfo {
                    logged_in: false,
                    message: "已退出登录".to_string(),
                    ..Default::default()
                };
                self.playlist_cache.clear_sidebar_for(PlaybackBackend::Bilibili);
                self.save_playlist_cache_async();
                if self.settings.playback_backend == PlaybackBackend::Bilibili {
                    self.sidebar_playlists.clear();
                }
                self.set_banner("已退出登录".to_string(), false);
            }
            UiAction::SetBiliQuality(q) => {
                self.settings.bili_quality = q;
                sync_backend_runtime_globals(&self.settings);
                self.save_settings();
            }
            UiAction::SetBiliCdnPref(pref) => {
                self.settings.bili_cdn_pref = pref;
                sync_backend_runtime_globals(&self.settings);
                self.save_settings();
            }
            UiAction::ToggleBiliPreferDolby => {
                self.settings.bili_prefer_dolby = !self.settings.bili_prefer_dolby;
                sync_backend_runtime_globals(&self.settings);
                self.save_settings();
                if self.settings.bili_prefer_dolby {
                    self.set_banner("需要系统已安装杜比解码器".to_string(), false);
                }
            }
            UiAction::ToggleBiliReportHistory => {
                self.settings.bili_report_history = !self.settings.bili_report_history;
                self.save_settings();
            }
            UiAction::ToggleHomeShelfExpand(shelf_id) => {
                let open = !self.expanded_shelf_ids.remove(&shelf_id);
                self.shelves.fold(&shelf_id, open);
                if open {
                    self.expanded_shelf_ids.insert(shelf_id);
                }
                self.expanded_shelves_rev = self.expanded_shelves_rev.wrapping_add(1);
            }
            UiAction::PageShelf { key, forward } => self.shelves.page_by(key, forward),
            UiAction::OpenShelfMore(target) => match target {
                ShelfMoreTarget::None => {}
                ShelfMoreTarget::ExpandInline => {}
                ShelfMoreTarget::OpenContainer { kind, id, title } => {
                    self.navigate_to(PageRoute::ContainerDetail {
                        kind,
                        id,
                        title_hint: title,
                    });
                }
                ShelfMoreTarget::OpenRoute(tab) => {
                    let route = match tab {
                        LibraryTabKind::RecentHistory => PageRoute::LibRecent,
                        LibraryTabKind::Playlists => PageRoute::LibPlaylists,
                        LibraryTabKind::Albums => PageRoute::LibAlbums,
                        LibraryTabKind::Artists => PageRoute::LibArtists,
                        LibraryTabKind::Songs => PageRoute::LibSongs,
                        LibraryTabKind::ForYou => PageRoute::LibForYou,
                    };
                    self.navigate_to(route);
                }
            },
            UiAction::PlayShelfTrack {
                from_browse,
                section_index,
                track_index,
            } => {
                let sec_opt = if from_browse {
                    self.browse_sections.get(section_index)
                } else {
                    self.home_sections.get(section_index)
                };
                let tracks = sec_opt.map(resolve_section_tracks).unwrap_or_default();
                if !tracks.is_empty() {
                    let idx = track_index.min(tracks.len() - 1);
                    self.play_tracklist_unified(tracks, idx, None);
                }
            }
            UiAction::SetPlayHistoryTab(tab) => {
                if self.active_history_tab != tab {
                    self.active_history_tab = tab;
                    self.shelves.reveal(self.settings.reduce_motion);
                    self.recent_history_rev = self.recent_history_rev.wrapping_add(1);
                    self.scroll_y = 0.0;
                    self.scroll_target_y = 0.0;
                    self.scroll_vel_y = 0.0;
                }
            }
            UiAction::ClearLocalPlayHistory => {
                let be = self.settings.playback_backend;
                self.play_history_store.clear_backend(be);
                self.recent_history_rev = self.recent_history_rev.wrapping_add(1);
                self.save_play_history_async();
                self.set_banner("已清空听歌记录".to_string(), false);
            }
            UiAction::PlayHistoryTrackList { tab, index } => {
                let list = self.history_tab_tracks(tab);
                if !list.is_empty() {
                    let idx = index.min(list.len() - 1);
                    self.play_tracklist_unified(list, idx, None);
                }
            }
            UiAction::OpenWebBilibili => {
                open_external_browser("https://www.bilibili.com/");
            }
            UiAction::SetSleepTimer(mins_code) => {
                self.set_sleep_timer(mins_code);
            }
            UiAction::SetStorefront(sf) => {
                self.settings.storefront = sf;
                self.settings.storefront_customized = true;
                self.save_settings();
                self.fetch_home_charts();
            }
            UiAction::SyncOfficialClientAccount => {
                if self.wake_hwnd != 0 {
                    let need_legacy = self.settings.user_token.is_empty();
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.set_banner("正在同步账号…".to_string(), false);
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
                        let _ = tx.send(AsyncMsg::OfficialAccountDetected {
                            official,
                            legacy_token,
                            legacy_storefront,
                            show_banner: true,
                        });
                        Self::post_ui_wake(hwnd);
                    });
                } else {
                    self.official_account = am_api::detect_official_am_account();
                    if let Some(ref off_sf) = self.official_account.storefront {
                        self.settings.storefront = off_sf.clone();
                        self.settings.storefront_customized = false;
                    }
                }
            }
            UiAction::CheckDrmHealth => {
                self.refresh_drm_health_async(true);
            }
            UiAction::RunDrmRepair => {
                if self.drm_repair_running {
                    return;
                }
                self.drm_repair_running = true;
                self.set_banner("正在请求管理员权限并执行 DRM 修复（自动备份）...".to_string(), false);
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let banner = match tokio::task::spawn_blocking(|| {
                        let _ = am_agent::disconnect_agent();
                        drm_fix::run_elevated_drm_repair_blocking()
                    })
                    .await
                    {
                        Ok(Ok(msg)) => Some((msg, false)),
                        Ok(Err(e)) => Some((e, true)),
                        Err(e) => Some((format!("修复任务异常: {e}"), true)),
                    };
                    let report = tokio::task::spawn_blocking(drm_fix::check_apple_music_drm_health)
                        .await
                        .unwrap_or_default();
                    let _ = tx.send(AsyncMsg::DrmDiagUpdated { report, banner });
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::OpenDrmFixRepo => {
                open_external_browser(drm_fix::DRM_FIX_REPO_URL);
            }
            UiAction::OpenSettingsToDiagnostics => {
                if self.route == PageRoute::Settings {
                    self.refresh_amp_compat_async(false);
                    if self.recent_playback_mismatches.is_empty() {
                        self.recent_playback_mismatches = am_agent::recent_playback_mismatches();
                    }
                }
                self.execute_action(UiAction::OpenSettingsDetail(
                    settings_nav::SettingsDetailPage::Diagnostics,
                ));
            }
            UiAction::VerifyAmpCommandTable => {
                if self.amp_compat_checking {
                    return;
                }
                self.amp_compat_checking = true;
                self.set_banner(
                    "正在检测…".to_string(),
                    false,
                );
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let connect_if_needed = am_agent::is_agent_connected();
                    let res = tokio::task::spawn_blocking(move || {
                        am_agent::inspect_and_log_command_table(connect_if_needed)
                    })
                    .await;
                    match res {
                        Ok(Ok(report)) => {
                            let banner = Some(Self::format_amp_compat_verify_banner(&report));
                            let _ = tx.send(AsyncMsg::AmpCompatUpdated { report, banner });
                        }
                        Ok(Err(e)) => {
                            let fallback =
                                tokio::task::spawn_blocking(amp_compat::detect_and_resolve_offline)
                                    .await
                                    .unwrap_or_else(|_| amp_compat::detect_and_resolve_offline());
                            let _ = tx.send(AsyncMsg::AmpCompatUpdated {
                                report: fallback,
                                banner: Some((format!("检测失败：{e}"), true)),
                            });
                        }
                        Err(e) => {
                            let fallback = amp_compat::detect_and_resolve_offline();
                            let _ = tx.send(AsyncMsg::AmpCompatUpdated {
                                report: fallback,
                                banner: Some((format!("检测失败：{e}"), true)),
                            });
                        }
                    }
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::OpenAppleMusicStore => {
                open_external_browser(amp_compat::APPLE_MUSIC_MS_STORE_URI);
            }
            UiAction::ClearPlaybackMismatchErrors => {
                self.playback_mismatch_unread_count = 0;
                self.recent_playback_mismatches.clear();
                am_agent::clear_playback_mismatches();
                self.settled_home_baseline_valid = false;
                self.set_banner(
                    "已清除记录".to_string(),
                    false,
                );
            }
            UiAction::FocusTokenBox => {
                self.token_box_focused = true;
                self.search_focused = false;
            }
            UiAction::PasteUserToken => {
                if self.settings.playback_backend == PlaybackBackend::AppleMusicWeb {
                    let _ = self.apply_pasted_user_token("");
                    return;
                }
                if let Some(clip) = read_clipboard_unicode_text() {
                    if !am_api::could_be_media_user_token(&clip) {
                        self.set_banner(
                            "剪贴板中没有有效的 Media-User-Token".to_string(),
                            true,
                        );
                    } else {
                        let _ = self.apply_pasted_user_token(&clip);
                    }
                } else {
                    self.set_banner("剪贴板为空".to_string(), true);
                }
            }
            UiAction::OpenWebAppleMusic => {
                let url = format!("https://music.apple.com/{}/browse", self.settings.storefront);
                open_external_browser(&url);
            }
            UiAction::VerifyUserToken => {
                if self.settings.playback_backend == PlaybackBackend::AppleMusicWeb {
                    self.set_banner("网页模式请通过 Apple ID 原生登录授权".to_string(), true);
                    return;
                }
                let utok = self.am_user_token_opt();
                let sf = Some(self.settings.storefront.clone());
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    match am_api::verify_am_auth(utok, sf).await {
                        Ok(res) => {
                            let _ = tx.send(AsyncMsg::AuthVerified(res));
                        }
                        Err(e) => {
                            let _ = tx.send(AsyncMsg::BannerError(e));
                        }
                    }
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::ClearUserToken => {
                if self.settings.playback_backend == PlaybackBackend::AppleMusicNative
                    && runtime_ctx::native_media_token().is_some()
                {
                    // The token box only manages the legacy pasted token; an
                    // active Apple ID native token is cleared by signing out
                    // through the account flow, not from this control.
                    return;
                }
                crate::am_native::store_playback::clear_resolved_cache();
                self.settings.user_token.clear();
                self.settings.token_cleared_by_user = true;
                self.save_settings();
                self.clear_am_account_caches();
                self.refresh_native_am_pages();
                self.auth_result = None;
                self.set_banner("已清除授权".to_string(), false);
            }
            UiAction::SetUseBuiltinService(v) => {
                self.settings.use_builtin_service = v;
                self.save_settings();
            }
            UiAction::DisconnectBuiltinService => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let _ = tokio::task::spawn_blocking(am_agent::disconnect_agent).await;
                    let st = tokio::task::spawn_blocking(am_agent::get_agent_status)
                        .await
                        .unwrap_or_default();
                    let _ = tx.send(AsyncMsg::AgentStatusUpdated(st));
                    let _ = tx.send(AsyncMsg::BannerNotice("已断开连接".to_string()));
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::SetStreamingQuality { lossless, quality } => {
                let mut next = self.audio_prefs.clone();
                next.lossless_enabled = lossless;
                next.streaming_audio_quality = quality;
                next.download_audio_quality = quality;
                self.save_audio_prefs_async(next);
            }
            UiAction::SetAtmosMode(m) => {
                let mut next = self.audio_prefs.clone();
                next.dolby_atmos_setting = m;
                self.save_audio_prefs_async(next);
            }
            UiAction::ToggleSoundCheck => {
                let mut next = self.audio_prefs.clone();
                next.sound_check_enabled = !next.sound_check_enabled;
                self.save_audio_prefs_async(next);
            }
            UiAction::ToggleCrossfade => {
                let mut next = self.audio_prefs.clone();
                next.crossfade_songs_enabled = !next.crossfade_songs_enabled;
                self.save_audio_prefs_async(next);
            }
            UiAction::ToggleSmtcPublish => {
                self.settings.smtc_publish_enabled = !self.settings.smtc_publish_enabled;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_smtc_publisher(true);
            }
            UiAction::ToggleGlobalHotkeys => {
                self.settings.global_hotkeys_enabled = !self.settings.global_hotkeys_enabled;
                if !self.settings.global_hotkeys_enabled {
                    self.recording_global_hotkey = None;
                    self.global_hotkey_conflicts = [false; GlobalHotkeySlot::COUNT];
                    self.global_hotkey_fallback_active = [false; GlobalHotkeySlot::COUNT];
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
                }
            }
            UiAction::StartRecordGlobalHotkey(slot) => {
                self.selected_global_hotkey = slot;
                if self.recording_global_hotkey == Some(slot) {
                    self.recording_global_hotkey = None;
                } else {
                    self.recording_global_hotkey = Some(slot);
                }
                if self.wake_hwnd != 0 {
                    Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
                }
            }
            UiAction::ResetGlobalHotkeys => {
                self.recording_global_hotkey = None;
                self.global_hotkey_conflicts = [false; GlobalHotkeySlot::COUNT];
                self.global_hotkey_fallback_active = [false; GlobalHotkeySlot::COUNT];
                self.selected_global_hotkey = GlobalHotkeySlot::PlayPause;
                self.global_hotkey_editor_layer = HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT;
                self.settings.reset_global_hotkeys();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
                }
                self.set_banner("已恢复默认快捷键".to_string(), false);
            }
            UiAction::RestartCurrentTrack => {
                self.smtc.position_sec = 0.0;
                self.playhead_anchor_sec = 0.0;
                self.playhead_anchor_inst = Instant::now();
                self.lyrics_view.release_user_scroll_for_seek();
                self.lyrics_view.animator.reset_word_clamps();
                if self.bili_video_stage.open && self.is_playing_bilibili_track() {
                    self.on_bili_video_seek_commit(0.0, None);
                } else {
                    self.control_player("seek", Some(0.0));
                }
            }
            UiAction::AdjustVolumeStep(delta) => {
                let cur = self
                    .smtc
                    .volume
                    .unwrap_or(self.settings.playback_volume)
                    .clamp(0.0, 1.0);
                let next = (cur + delta).clamp(0.0, 1.0);
                self.execute_action(UiAction::SetVolumeRatio(next));
            }
            UiAction::ToggleMute => {
                let cur = self
                    .smtc
                    .volume
                    .unwrap_or(self.settings.playback_volume)
                    .clamp(0.0, 1.0);
                if cur > 0.005 {
                    self.settings.unmuted_volume = cur;
                    self.execute_action(UiAction::SetVolumeRatio(0.0));
                } else {
                    let known = self.settings.unmuted_volume;
                    let restore = if known > 0.0 { known.clamp(0.05, 1.0) } else { 0.8 };
                    self.execute_action(UiAction::SetVolumeRatio(restore));
                }
            }
            UiAction::LikeCurrentTrack => {
                self.toggle_like_current_track();
            }
            UiAction::ToggleNetEaseTrackLike(tr) => {
                self.toggle_netease_like_by_id(&tr.id);
            }
            UiAction::ToggleTrackFavorite(tr) => {
                if self.is_netease_track(&tr.id, tr.kind.as_deref(), false) {
                    self.toggle_netease_like_by_id(&tr.id);
                } else {
                    self.toggle_am_favorite_by_track(&tr);
                }
            }
            UiAction::ToggleMainWindowVisibility => {
                if self.wake_hwnd != 0 {
                    Self::post_win_msg(self.wake_hwnd, WM_APP_TRAY_TOGGLE_WINDOW);
                }
            }
            UiAction::SelectGlobalHotkeySlot(slot) => {
                self.selected_global_hotkey = slot;
                if self.recording_global_hotkey.is_some() {
                    self.recording_global_hotkey = None;
                    if self.wake_hwnd != 0 {
                        Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
                    }
                }
                let mods = self.settings.global_hotkey_for(slot).modifiers;
                let ca = HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT;
                let cas = HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT | HOTKEY_MOD_SHIFT;
                if mods == ca || mods == cas {
                    self.global_hotkey_editor_layer = mods;
                }
            }
            UiAction::SetGlobalHotkeyEditorLayer(layer) => {
                let ca = HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT;
                let cas = HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT | HOTKEY_MOD_SHIFT;
                self.global_hotkey_editor_layer = if layer == cas { cas } else { ca };
            }
            UiAction::BindGlobalHotkeyFromKey {
                slot,
                modifiers,
                vk,
            } => {
                if let Some(binding) = GlobalHotkeyBinding::from_capture(
                    vk,
                    (modifiers & HOTKEY_MOD_CONTROL) != 0,
                    (modifiers & HOTKEY_MOD_ALT) != 0,
                    (modifiers & HOTKEY_MOD_SHIFT) != 0,
                    (modifiers & HOTKEY_MOD_WIN) != 0,
                ) {
                    for other in GlobalHotkeySlot::ALL {
                        if other != slot && self.settings.global_hotkey_for(other) == binding {
                            self.settings
                                .set_global_hotkey_for(other, GlobalHotkeyBinding::unbound());
                            self.global_hotkey_conflicts[other.index()] = false;
                            self.global_hotkey_fallback_active[other.index()] = false;
                        }
                    }
                    self.settings.set_global_hotkey_for(slot, binding);
                    self.selected_global_hotkey = slot;
                    self.recording_global_hotkey = None;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                        Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
                    }
                }
            }
            UiAction::ClearGlobalHotkey(slot) => {
                self.settings
                    .set_global_hotkey_for(slot, GlobalHotkeyBinding::unbound());
                self.global_hotkey_conflicts[slot.index()] = false;
                self.global_hotkey_fallback_active[slot.index()] = false;
                if self.recording_global_hotkey == Some(slot) {
                    self.recording_global_hotkey = None;
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
                }
            }
            UiAction::ToggleGlobalHotkeySlotEnabled(slot) => {
                let next_on = !self.settings.is_global_hotkey_slot_enabled(slot);
                self.settings.set_global_hotkey_slot_enabled(slot, next_on);
                if !next_on {
                    self.global_hotkey_conflicts[slot.index()] = false;
                    self.global_hotkey_fallback_active[slot.index()] = false;
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
                }
            }
            UiAction::ToggleAmExclusiveMode => {
                let next_on = !self.settings.am_exclusive_enabled;
                self.settings.am_exclusive_enabled = next_on;
                self.sync_am_exclusive_config();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLocalBitPerfect => {
                let next_on = !self.settings.local_bitperfect_enabled;
                self.settings.local_bitperfect_enabled = next_on;
                crate::native_player::set_bitperfect_enabled(next_on);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetAmExclusiveHardwareBufferMs(ms) => {
                let clamped = crate::am_exclusive::clamp_hardware_buffer_ms(ms);
                self.settings.am_exclusive_hardware_buffer_ms = clamped;
                self.sync_am_exclusive_config();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleAmExclusiveAllowResampling => {
                self.settings.am_exclusive_allow_resampling =
                    !self.settings.am_exclusive_allow_resampling;
                self.sync_am_exclusive_config();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SelectOutputDevice(dev_id) => {
                if audio_viz::is_follow_system_default_device_id(&dev_id) {
                    self.execute_action(UiAction::SelectFollowSystemDefaultOutput);
                    return;
                }
                self.settings.follow_system_default_output = false;
                self.settings.preferred_output_device_id = dev_id.clone();
                self.show_output_device_popover = false;
                audio_viz::set_preferred_output_device_id(Some(dev_id.clone()));
                native_player::notify_output_device_changed();
                if self.wake_hwnd == 0 {
                    return;
                }
                self.save_settings();
                let own_output = self.effective_playing_backend().uses_native_stream_player();
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = tokio::task::spawn_blocking(move || {
                        if own_output {
                            // The app's own player follows the preference set above; the
                            // system default device is not touched.
                            audio_viz::list_output_devices()
                        } else {
                            audio_viz::set_output_device(&dev_id)
                        }
                    })
                    .await;
                    match res {
                        Ok(Ok(devs)) => {
                            let _ = tx.send(AsyncMsg::DevicesLoaded(devs));
                        }
                        Ok(Err(e)) => {
                            let _ = tx.send(AsyncMsg::BannerError(e));
                        }
                        _ => {}
                    }
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::ToggleOutputDevicePopover => {
                self.show_output_device_popover = !self.show_output_device_popover;
                if self.show_output_device_popover {
                    self.show_queue_popover = false;
                    self.show_more_popover = false;
                    self.show_sidebar_footer_popover = false;
                    self.context_menu = None;
                    self.output_device_scroll_y = 0.0;
                    self.output_device_scroll_target_y = 0.0;
                    self.output_device_scroll_vel_y = 0.0;
                    Self::trigger_open_spring(
                        &mut self.output_device_popover_open_spring,
                        self.settings.reduce_motion,
                    );
                    self.refresh_output_devices_if_stale();
                }
            }
            UiAction::CloseOutputDevicePopover => {
                self.show_output_device_popover = false;
            }
            UiAction::SelectFollowSystemDefaultOutput => {
                self.settings.follow_system_default_output = true;
                self.settings.preferred_output_device_id.clear();
                self.show_output_device_popover = false;
                audio_viz::set_preferred_output_device_id(None);
                native_player::notify_output_device_changed();
                if self.wake_hwnd == 0 {
                    return;
                }
                self.save_settings();
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = tokio::task::spawn_blocking(audio_viz::apply_follow_system_default_output)
                        .await;
                    match res {
                        Ok(Ok(devs)) => {
                            let _ = tx.send(AsyncMsg::DevicesLoaded(devs));
                        }
                        Ok(Err(e)) => {
                            let _ = tx.send(AsyncMsg::BannerError(e));
                        }
                        _ => {}
                    }
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::SetCloseWindowAction(act) => {
                self.settings.close_window_action = act;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    self.flush_pending_disk_writes_sync();
                }
            }
            UiAction::ClosePromptToggleRemember => {
                self.close_prompt_remember = !self.close_prompt_remember;
            }
            UiAction::ClosePromptChoose(choice) => {
                self.close_prompt_open = false;
                if self.close_prompt_remember {
                    self.settings.close_window_action = choice;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                        self.flush_pending_disk_writes_sync();
                    }
                }
                match choice {
                    CloseWindowAction::MinimizeToTray => {
                        self.close_prompt_open_spring.snap(0.0);
                        Self::post_win_msg(self.wake_hwnd, WM_APP_TRAY_HIDE_WINDOW);
                    }
                    CloseWindowAction::Exit => {
                        Self::post_win_msg(self.wake_hwnd, WM_APP_TRAY_FORCE_EXIT);
                    }
                    CloseWindowAction::Ask => {}
                }
            }
            UiAction::ClosePromptCancel => {
                self.close_prompt_open = false;
            }
            UiAction::StartNetEaseHeartbeatMode {
                song_id,
                playlist_id,
            } => {
                self.handle_action_start_netease_heartbeat(song_id, playlist_id);
            }
            UiAction::SetVizFpsCap(cap) => {
                self.settings.viz_fps_cap = cap;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsFpsCap(cap) => {
                self.settings.lyrics_fps_cap = cap;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetVizCustomFps(fps) => {
                self.settings.viz_fps_cap = FpsCap::Custom;
                self.settings.viz_custom_fps = fps.clamp(30, 360);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubVizCustomFps(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                self.settings.viz_fps_cap = FpsCap::Custom;
                self.settings.viz_custom_fps = ((30.0 + t * 330.0).round() as u32).clamp(30, 360);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsCustomFps(fps) => {
                self.settings.lyrics_fps_cap = FpsCap::Custom;
                self.settings.lyrics_custom_fps = fps.clamp(30, 360);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubLyricsCustomFps(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                self.settings.lyrics_fps_cap = FpsCap::Custom;
                self.settings.lyrics_custom_fps = ((30.0 + t * 330.0).round() as u32).clamp(30, 360);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsLimitUnfocusedFps => {
                self.settings.lyrics_limit_unfocused_fps = !self.settings.lyrics_limit_unfocused_fps;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetWindowCornerRadius(rad) => {
                self.settings.window_corner_radius = rad.clamp(0.0, 28.0).round();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubWindowCornerRadius(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                self.settings.window_corner_radius = (t * 28.0).round();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetAnimationSpeed(v) => {
                self.settings.animation_speed = (clamp_animation_speed(v) * 10.0).round() / 10.0;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
            }
            UiAction::ScrubAnimationSpeed(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                self.settings.animation_speed = (((0.5 + t * 1.5) * 10.0).round() / 10.0).clamp(0.5, 2.0);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
            }
            UiAction::ToggleLiquidGlass => {
                let next = match self.surface_style() {
                    UiSurfaceStyle::LiquidGlass => UiSurfaceStyle::FrostedGlass,
                    UiSurfaceStyle::FrostedGlass | UiSurfaceStyle::Solid => {
                        UiSurfaceStyle::LiquidGlass
                    }
                };
                self.settings.set_surface_style(next);
                self.settings.liquid_glass_v2_migrated = true;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetUiSurfaceStyle(style) => {
                self.settings.set_surface_style(style);
                self.settings.liquid_glass_v2_migrated = true;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetFrostedGlassOpacity(opacity) => {
                self.settings.frosted_glass_opacity = clamp_frosted_glass_opacity(opacity);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubFrostedGlassOpacity(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let span = d2d_renderer::MAX_FROSTED_GLASS_OPACITY
                    - d2d_renderer::MIN_FROSTED_GLASS_OPACITY;
                let raw = d2d_renderer::MIN_FROSTED_GLASS_OPACITY + t * span;
                let snapped = (raw * 100.0).round() / 100.0;
                self.settings.frosted_glass_opacity = clamp_frosted_glass_opacity(snapped);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetFrostedGlassResolution(resolution) => {
                self.settings.frosted_glass_resolution = clamp_frosted_glass_resolution(resolution);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetFrostedGlassBorderLightInDark(light) => {
                if self.settings.frosted_glass_border_light_in_dark != light {
                    self.settings.frosted_glass_border_light_in_dark = light;
                    self.backdrop_fp.valid = false;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
            }
            UiAction::SetFrostedGlassBorderLightInLight(light) => {
                if self.settings.frosted_glass_border_light_in_light != light {
                    self.settings.frosted_glass_border_light_in_light = light;
                    self.backdrop_fp.valid = false;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
            }
            UiAction::ScrubFrostedGlassResolution(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let span = d2d_renderer::MAX_FROSTED_GLASS_RESOLUTION
                    - d2d_renderer::MIN_FROSTED_GLASS_RESOLUTION;
                let raw = d2d_renderer::MIN_FROSTED_GLASS_RESOLUTION + t * span;
                let snapped = (raw * 20.0).round() / 20.0;
                self.settings.frosted_glass_resolution = clamp_frosted_glass_resolution(snapped);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLiquidGlassStyle(style) => {
                self.settings.liquid_glass_style = style;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubLiquidGlassRefraction(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = ((t * 1.8) * 20.0).round() / 20.0;
                self.settings.liquid_glass_refraction = v.clamp(0.0, 1.8);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubLiquidGlassDispersion(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = ((t * 2.0) * 20.0).round() / 20.0;
                self.settings.liquid_glass_dispersion = v.clamp(0.0, 2.0);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLiquidGlassOpacity(opacity) => {
                self.settings.liquid_glass_opacity = clamp_liquid_glass_opacity(opacity);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubLiquidGlassOpacity(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let snapped = (t * 100.0).round() / 100.0;
                self.settings.liquid_glass_opacity = clamp_liquid_glass_opacity(snapped);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLiquidGlassBlur(blur) => {
                self.settings.liquid_glass_blur = clamp_liquid_glass_blur(blur);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubLiquidGlassBlur(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let snapped = ((t * 2.0) * 20.0).round() / 20.0;
                self.settings.liquid_glass_blur = clamp_liquid_glass_blur(snapped);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLiquidGlassScatter => {
                self.settings.liquid_glass_scatter = !self.settings.liquid_glass_scatter;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::DragAppleParkPreview(_) => {}
            UiAction::SetCustomBgMode(mode) => {
                self.settings.custom_bg_mode = mode;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetCustomBgColor(rgb) => {
                self.set_active_custom_bg_stop_rgb(rgb);
                self.settings.custom_bg_mode = CustomBgMode::SolidColor;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleCustomBgGradient => {
                self.settings.custom_bg_gradient_enabled =
                    !self.settings.custom_bg_gradient_enabled;
                self.settings.custom_bg_mode = CustomBgMode::SolidColor;
                if !self.settings.custom_bg_gradient_enabled {
                    self.active_custom_bg_stop = CustomBgGradientStop::Start;
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetCustomBgGradientStop(stop) => {
                self.active_custom_bg_stop = stop;
            }
            UiAction::ToggleCustomBgGradientMid => {
                if self.settings.custom_bg_gradient_mid_color.is_some() {
                    self.settings.custom_bg_gradient_mid_color = None;
                    if self.active_custom_bg_stop == CustomBgGradientStop::Mid {
                        self.active_custom_bg_stop = CustomBgGradientStop::Start;
                    }
                } else {
                    let s = self.settings.custom_bg_color;
                    let e = self.settings.custom_bg_gradient_end_color;
                    let mid = [
                        ((s[0] as u16 + e[0] as u16) / 2) as u8,
                        ((s[1] as u16 + e[1] as u16) / 2) as u8,
                        ((s[2] as u16 + e[2] as u16) / 2) as u8,
                    ];
                    self.settings.custom_bg_gradient_mid_color = Some(mid);
                    self.active_custom_bg_stop = CustomBgGradientStop::Mid;
                }
                self.settings.custom_bg_mode = CustomBgMode::SolidColor;
                self.settings.custom_bg_gradient_enabled = true;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetCustomBgGradientAngle(deg) => {
                self.settings.custom_bg_gradient_angle_deg = if deg.is_finite() {
                    deg.rem_euclid(360.0)
                } else {
                    default_custom_bg_gradient_angle_deg()
                };
                self.settings.custom_bg_mode = CustomBgMode::SolidColor;
                self.settings.custom_bg_gradient_enabled = true;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubCustomBgGradientAngle(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let deg = (t * 360.0).round().clamp(0.0, 360.0);
                self.settings.custom_bg_gradient_angle_deg = if deg >= 360.0 { 0.0 } else { deg };
                self.settings.custom_bg_mode = CustomBgMode::SolidColor;
                self.settings.custom_bg_gradient_enabled = true;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubCustomBgRed(bar) => {
                let x = self.mouse_pos.0;
                self.apply_custom_bg_stop_channel(RgbChannel::R, bar, x, true);
            }
            UiAction::ScrubCustomBgGreen(bar) => {
                let x = self.mouse_pos.0;
                self.apply_custom_bg_stop_channel(RgbChannel::G, bar, x, true);
            }
            UiAction::ScrubCustomBgBlue(bar) => {
                let x = self.mouse_pos.0;
                self.apply_custom_bg_stop_channel(RgbChannel::B, bar, x, true);
            }
            UiAction::ScrubCustomBgDim(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = ((t * 0.85) * 100.0).round() / 100.0;
                self.settings.custom_bg_dim = v.clamp(0.0, 0.85);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubCustomBgBlur(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = (t * 24.0).round();
                self.settings.custom_bg_blur = v.clamp(0.0, 24.0);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetCustomBgFitMode(mode) => {
                self.settings.custom_bg_fit_mode = mode;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubCustomBgScale(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let raw = crate::custom_bg::CUSTOM_BG_SCALE_MIN
                    + t * (crate::custom_bg::CUSTOM_BG_SCALE_MAX - crate::custom_bg::CUSTOM_BG_SCALE_MIN);
                self.settings.custom_bg_scale = (raw * 100.0).round() / 100.0;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubCustomBgOffsetX(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let raw = -crate::custom_bg::CUSTOM_BG_OFFSET_MAX
                    + t * (2.0 * crate::custom_bg::CUSTOM_BG_OFFSET_MAX);
                self.settings.custom_bg_offset_x = (raw * 100.0).round() / 100.0;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubCustomBgOffsetY(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let raw = -crate::custom_bg::CUSTOM_BG_OFFSET_MAX
                    + t * (2.0 * crate::custom_bg::CUSTOM_BG_OFFSET_MAX);
                self.settings.custom_bg_offset_y = (raw * 100.0).round() / 100.0;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubSidebarTransparency(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                self.settings.sidebar_transparency = (t * 100.0).round() / 100.0;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ApplyThemePreset(idx) => {
                self.settings.clear_active_theme_pack_overrides();
                self.handle_action_apply_theme_preset(idx);
            }
            UiAction::SetActiveThemeRole(role) => {
                self.active_theme_role = role;
            }
            UiAction::SetThemeColor(target, rgb) => {
                if matches!(
                    target,
                    ThemeColorTarget::Accent
                        | ThemeColorTarget::Canvas
                        | ThemeColorTarget::Surface
                        | ThemeColorTarget::Text
                ) {
                    self.settings.clear_active_theme_pack_overrides();
                }
                self.handle_action_set_theme_color(target, rgb);
            }
            UiAction::ToggleThemeColorRgb(target) => {
                self.handle_action_toggle_theme_color_rgb(target);
            }
            UiAction::ScrubThemeColorChannel(target, ch, bar) => {
                let x = self.mouse_pos.0;
                self.apply_theme_color_channel(target, ch, bar, x, true);
            }
            UiAction::ScrubLiquidGlassTintAlpha(bar) => {
                let x = self.mouse_pos.0;
                self.apply_liquid_glass_tint_alpha(bar, x, true);
            }
            UiAction::PickCustomBgFile => {
                if self.wake_hwnd != 0 {
                    self.spawn_pick_custom_bg_dialog();
                }
            }
            UiAction::ClearCustomBgFile => {
                self.settings.custom_bg_path.clear();
                if self.settings.custom_bg_mode == CustomBgMode::CustomMedia {
                    self.settings.custom_bg_mode = CustomBgMode::Default;
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.set_banner("已恢复默认背景".to_string(), false);
            }
            UiAction::TogglePageCache => {
                self.settings.page_cache_enabled = !self.settings.page_cache_enabled;
                if !self.settings.page_cache_enabled {
                    self.clear_page_mem_cache();
                } else {
                    self.schedule_background_prewarm();
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::NudgeLyricsOffset(delta) => {
                self.handle_lyrics_action(LyricsHitAction::NudgeLyricsOffset(delta));
            }
            UiAction::ResetLyricsOffset => {
                self.handle_lyrics_action(LyricsHitAction::ResetLyricsOffset);
            }
            UiAction::ToggleLyricsLeftEnlarged => {
                self.settings.lyrics_left_enlarged = !self.settings.lyrics_left_enlarged;
                self.lyrics_view.left_enlarged = self.settings.lyrics_left_enlarged;
                self.lyrics_view.invalidate_layout_cache();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsCenterAxis => {
                self.settings.lyrics_center_axis = !self.settings.lyrics_center_axis;
                self.lyrics_view.center_axis = self.settings.lyrics_center_axis;
                self.lyrics_view.invalidate_layout_cache();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsAutoHideTradZhTranslation => {
                self.settings.lyrics_auto_hide_trad_zh_translation =
                    !self.settings.lyrics_auto_hide_trad_zh_translation;
                self.lyrics_view.auto_hide_trad_zh_translation =
                    self.settings.lyrics_auto_hide_trad_zh_translation;
                self.lyrics_view.translation_track_override = None;
                self.lyrics_view.invalidate_layout_cache();
                self.sync_desktop_lyrics();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsShowTranslation => {
                if self.lyrics_view.toggle_translation_from_button() {
                    self.settings.lyrics_show_translation = self.lyrics_view.show_translation;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                self.sync_desktop_lyrics();
            }
            UiAction::ToggleLyricsShowRomaji => {
                self.settings.lyrics_show_romaji = !self.settings.lyrics_show_romaji;
                self.lyrics_view.show_romaji = self.settings.lyrics_show_romaji;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                self.sync_desktop_lyrics();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsShowFurigana
                if !self.settings.lyrics_show_furigana && crate::furigana::reader_missing() =>
            {
                self.set_banner("需要先在 Windows 设置的“语言和区域”中添加日语".to_string(), true);
            }
            UiAction::ToggleLyricsShowFurigana => {
                self.settings.lyrics_show_furigana = !self.settings.lyrics_show_furigana;
                self.lyrics_view.show_furigana = self.settings.lyrics_show_furigana;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsFontScale(scale) => {
                let snapped = (scale * 20.0).round() / 20.0;
                self.settings.lyrics_font_style.lyrics_font_scale = snapped.clamp(
                    d2d_renderer::LYRICS_FONT_SCALE_MIN,
                    d2d_renderer::LYRICS_FONT_SCALE_MAX,
                );
                self.settings.lyrics_font_style = self.settings.lyrics_font_style.normalized();
                self.lyrics_view.invalidate_layout_cache();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ScrubLyricsFontScale(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let raw = d2d_renderer::LYRICS_FONT_SCALE_MIN
                    + t * (d2d_renderer::LYRICS_FONT_SCALE_MAX
                        - d2d_renderer::LYRICS_FONT_SCALE_MIN);
                self.execute_action(UiAction::SetLyricsFontScale(raw));
            }
            UiAction::SetLyricsFontWeight(preset) => {
                self.settings.lyrics_font_style.set_weight_preset(preset);
                self.settings.lyrics_font_style = self.settings.lyrics_font_style.normalized();
                self.lyrics_view.invalidate_layout_cache();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsFontItalic => {
                self.settings.lyrics_font_style.lyrics_font_italic =
                    !self.settings.lyrics_font_style.lyrics_font_italic;
                self.lyrics_view.invalidate_layout_cache();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            action @ (UiAction::ImportLyricsCustomFont
                | UiAction::ImportLyricsLatinCustomFont
                | UiAction::ImportLyricsLanguageCustomFont(_)) => {
                if FILE_DIALOG_OPEN
                    .compare_exchange(
                        false,
                        true,
                        std::sync::atomic::Ordering::AcqRel,
                        std::sync::atomic::Ordering::Acquire,
                    )
                    .is_err()
                {
                    return;
                }
                let tx = self.tx.clone();
                let owner = self.dialog_owner();
                let wake_hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let result = tokio::task::spawn_blocking(move || {
                        let picked = d2d_renderer::pick_custom_font_file(owner);
                        restore_foreground_window_best_effort(owner);
                        picked.map(|path| d2d_renderer::import_custom_font_file(&path))
                    })
                    .await
                    .unwrap_or_else(|e| Some(Err(format!("无法导入字体：{e}"))));
                    FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
                    let Some(result) = result else { return };
                    let msg = match action {
                        UiAction::ImportLyricsLanguageCustomFont(language_tag) => {
                            AsyncMsg::LyricsLanguageCustomFontImported { language_tag, result }
                        }
                        UiAction::ImportLyricsLatinCustomFont => AsyncMsg::LyricsLatinCustomFontImported(result),
                        _ => AsyncMsg::LyricsCustomFontImported(result),
                    };
                    let _ = tx.send(msg);
                    Self::post_ui_wake(wake_hwnd);
                });
            }
            UiAction::ResetLyricsCustomFont => {
                self.settings.lyrics_font_style.lyrics_custom_font_path.clear();
                self.settings.lyrics_font_style.lyrics_custom_font_family.clear();
                self.lyrics_view.invalidate_layout_cache();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.set_banner("已恢复默认字体".to_string(), false);
            }
            UiAction::ResetLyricsLatinCustomFont => {
                self.settings
                    .lyrics_font_style
                    .lyrics_latin_custom_font_path
                    .clear();
                self.settings
                    .lyrics_font_style
                    .lyrics_latin_custom_font_family
                    .clear();
                self.lyrics_view.invalidate_layout_cache();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.set_banner("已恢复默认字体".to_string(), false);
            }
            UiAction::ToggleLyricsLanguageFontPicker => {
                if self.settings_nav.lyrics_font_language_picker_open {
                    self.settings_nav.close_language_picker();
                } else {
                    self.settings_nav.lyrics_font_language_picker_open = true;
                    self.settings_nav.lyrics_font_language_search_focused = true;
                }
            }
            UiAction::ToggleAllLyricsLanguages => {
                self.settings_nav.lyrics_font_show_all = !self.settings_nav.lyrics_font_language_query.is_empty()
                    || !self.settings_nav.lyrics_font_show_all;
                self.settings_nav.lyrics_font_language_query.clear();
                self.settings_nav.lyrics_font_language_search_focused = true;
            }
            UiAction::FocusLyricsLanguageSearch => {
                self.settings_nav.lyrics_font_language_picker_open = true;
                self.settings_nav.lyrics_font_language_search_focused = true;
            }
            UiAction::SelectLyricsFontLanguage(language_tag) => {
                self.settings_nav.lyrics_font_language_tag = language_tag;
                self.settings_nav.close_language_picker();
            }
            UiAction::ResetLyricsLanguageCustomFont(language_tag) => {
                self.settings.lyrics_font_style.language_fonts.retain(|font| {
                    !font.language_tag.eq_ignore_ascii_case(&language_tag)
                });
                self.lyrics_view.invalidate_layout_cache();
                self.save_settings();
                self.set_banner("已恢复默认字体".to_string(), false);
            }
            UiAction::CycleLyricsSourceFromMenu => {
                self.handle_lyrics_action(LyricsHitAction::CycleLyricsSource);
            }
            UiAction::SelectLyricsSourceFromMenu(pref) => {
                self.apply_lyrics_source_pref(pref);
            }
            UiAction::ToggleLyricsLatinByWord => {
                self.settings.lyrics_latin_by_word = !self.settings.lyrics_latin_by_word;
                self.lyrics_view.animator.latin_by_word = self.settings.lyrics_latin_by_word;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsNonEmphasisEffect(fx) => {
                self.settings.lyrics_non_emphasis_effect = fx;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsAutoEmphasis => {
                self.settings.lyrics_auto_emphasis = !self.settings.lyrics_auto_emphasis;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsEmphasisFx {
                auto_detected,
                effect,
            } => {
                let fx = if auto_detected {
                    &mut self.settings.lyrics_auto_emphasis_fx
                } else {
                    &mut self.settings.lyrics_tagged_emphasis_fx
                };
                match effect {
                    0 => fx.glow = !fx.glow,
                    1 => fx.scale = !fx.scale,
                    2 => fx.float_lift = !fx.float_lift,
                    _ => {}
                }
                self.lyrics_view.tagged_emphasis_fx = self.settings.lyrics_tagged_emphasis_fx;
                self.lyrics_view.auto_emphasis_fx = self.settings.lyrics_auto_emphasis_fx;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsAudioQualityBadge => {
                self.settings.lyrics_audio_quality_badge.enabled =
                    !self.settings.lyrics_audio_quality_badge.enabled;
                self.lyrics_view.audio_quality_badge_cfg =
                    self.settings.lyrics_audio_quality_badge;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsQualityField(field) => {
                let cfg = &mut self.settings.lyrics_audio_quality_badge;
                match field {
                    0 => cfg.show_codec = !cfg.show_codec,
                    1 => cfg.show_spec = !cfg.show_spec,
                    2 => cfg.show_bitrate = !cfg.show_bitrate,
                    _ => {}
                }
                self.lyrics_view.audio_quality_badge_cfg = *cfg;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsLosslessIconStyle(style) => {
                self.settings.lyrics_audio_quality_badge.lossless_icon_style = style;
                self.lyrics_view.audio_quality_badge_cfg =
                    self.settings.lyrics_audio_quality_badge;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsHiResIconStyle(style) => {
                self.settings.lyrics_audio_quality_badge.hires_icon_style = style;
                self.lyrics_view.audio_quality_badge_cfg =
                    self.settings.lyrics_audio_quality_badge;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsHiResIconGold => {
                self.settings.lyrics_audio_quality_badge.hires_icon_gold =
                    !self.settings.lyrics_audio_quality_badge.hires_icon_gold;
                self.lyrics_view.audio_quality_badge_cfg =
                    self.settings.lyrics_audio_quality_badge;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsQualityShowIcon => {
                self.settings.lyrics_audio_quality_badge.show_icon =
                    !self.settings.lyrics_audio_quality_badge.show_icon;
                self.lyrics_view.audio_quality_badge_cfg =
                    self.settings.lyrics_audio_quality_badge;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsQualityShowBorder => {
                self.settings.lyrics_audio_quality_badge.show_border =
                    !self.settings.lyrics_audio_quality_badge.show_border;
                self.lyrics_view.audio_quality_badge_cfg =
                    self.settings.lyrics_audio_quality_badge;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsQualityFillOpacity(pct) => {
                self.settings.lyrics_audio_quality_badge.fill_opacity_pct = pct.min(80);
                self.lyrics_view.audio_quality_badge_cfg =
                    self.settings.lyrics_audio_quality_badge;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsQualityFillColor(col) => {
                self.settings.lyrics_audio_quality_badge.fill_color = col;
                self.lyrics_view.audio_quality_badge_cfg =
                    self.settings.lyrics_audio_quality_badge;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleAmNativeGuideExpanded => {
                self.am_native_guide_expanded = !self.am_native_guide_expanded;
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
            }
            UiAction::ToggleLyricsLatinLongWordFloat => {
                self.settings.lyrics_latin_long_word_float =
                    !self.settings.lyrics_latin_long_word_float;
                self.lyrics_view.latin_long_word_float =
                    self.settings.lyrics_latin_long_word_float;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsLatinLetterSpacing(spacing) => {
                if self.settings.lyrics_latin_letter_spacing != spacing {
                    self.settings.lyrics_latin_letter_spacing = spacing;
                    self.lyrics_view.latin_letter_spacing = spacing;
                    self.lyrics_view.invalidate_layout_cache();
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
            }
            UiAction::SetLyricsLiftDistance(dist) => {
                if self.settings.lyrics_lift_distance != dist {
                    self.settings.lyrics_lift_distance = dist;
                    self.lyrics_view.lift_distance = dist;
                    self.lyrics_view.animator.lift_distance_scale = dist.scale();
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
            }
            UiAction::ToggleLyricsBlossomMotion => {
                self.settings.lyrics_blossom_motion = !self.settings.lyrics_blossom_motion;
                self.settings.lyrics_motion_v2_migrated = true;
                let cfg = self.settings.blossom_motion_config();
                self.lyrics_view.blossom_cfg = cfg;
                self.lyrics_view.animator.blossom_cfg = cfg;
                self.lyrics_view.animator.reset_word_clamps();
                self.lyrics_view.invalidate_layout_cache();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsBlossomLiftLevel(level) => {
                let clamped = level.min(crate::lyrics_blossom::BLOSSOM_LIFT_LEVEL_MAX);
                if self.settings.lyrics_blossom_lift_level != clamped {
                    self.settings.lyrics_blossom_lift_level = clamped;
                    let cfg = self.settings.blossom_motion_config();
                    self.lyrics_view.blossom_cfg = cfg;
                    self.lyrics_view.animator.blossom_cfg = cfg;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
            }
            UiAction::SetLyricsBlossomEmphasisVersion(ver) => {
                if self.settings.lyrics_blossom_emphasis_version != ver {
                    self.settings.lyrics_blossom_emphasis_version = ver;
                    let cfg = self.settings.blossom_motion_config();
                    self.lyrics_view.blossom_cfg = cfg;
                    self.lyrics_view.animator.blossom_cfg = cfg;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
            }
            UiAction::ScrubLyricsBlossomGlowBoost(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let val = (t * crate::lyrics_blossom::BLOSSOM_GLOW_BOOST_MAX * 10.0).round() / 10.0;
                self.settings.lyrics_blossom_glow_boost =
                    crate::lyrics_blossom::clamp_glow_boost(val);
                let cfg = self.settings.blossom_motion_config();
                self.lyrics_view.blossom_cfg = cfg;
                self.lyrics_view.animator.blossom_cfg = cfg;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsBlossomBaseGlow => {
                self.settings.lyrics_blossom_base_glow = !self.settings.lyrics_blossom_base_glow;
                let cfg = self.settings.blossom_motion_config();
                self.lyrics_view.blossom_cfg = cfg;
                self.lyrics_view.animator.blossom_cfg = cfg;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsBlossomEchoMode(mode) => {
                if self.settings.lyrics_blossom_echo_mode != mode {
                    self.settings.lyrics_blossom_echo_mode = mode;
                    let cfg = self.settings.blossom_motion_config();
                    self.lyrics_view.blossom_cfg = cfg;
                    self.lyrics_view.animator.blossom_cfg = cfg;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
            }
            UiAction::ToggleLyricsFrontierWave => {
                self.settings.lyrics_frontier_wave = !self.settings.lyrics_frontier_wave;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsCjkWaveShear => {
                self.settings.lyrics_cjk_wave_shear = !self.settings.lyrics_cjk_wave_shear;
                self.lyrics_view.cjk_wave_shear = self.settings.lyrics_cjk_wave_shear;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsEndHoldGlow => {
                self.settings.lyrics_end_hold_glow = !self.settings.lyrics_end_hold_glow;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsDisableBlur => {
                self.settings.lyrics_disable_blur = !self.settings.lyrics_disable_blur;
                self.lyrics_view.animator.disable_blur = self.settings.lyrics_disable_blur;
                self.lyrics_view.invalidate_layout_cache();
                self.settled_home_baseline_valid = false;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsBlurDownsample => {
                self.settings.lyrics_blur_downsample = !self.settings.lyrics_blur_downsample;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsCoverClarity(mode) => {
                if self.settings.lyrics_cover_clarity != mode {
                    self.settings.lyrics_cover_clarity = mode;
                    self.save_settings();
                    self.flush_pending_disk_writes_sync();
                }
            }
            UiAction::SetPerfPolicyMode(mode) => {
                self.settings.perf_policy.mode = mode;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ResetPerfPolicyParams => {
                self.settings.perf_policy = PerfPolicyConfig {
                    mode: self.settings.perf_policy.mode,
                    ..PerfPolicyConfig::default()
                };
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleMotionArtwork => {
                self.settings.motion_artwork_enabled = !self.settings.motion_artwork_enabled;
                self.motion_art.set_global_enabled(
                    self.effective_home_motion_enabled() || self.effective_lyrics_motion_enabled(),
                );
                if self.settings.motion_artwork_enabled
                    && self.can_use_track_motion_artwork()
                    && self.wake_hwnd != 0
                {
                    let cur_key = self.current_lyrics_key.clone();
                    if !cur_key.is_empty()
                        && !self.track_motion_urls.contains_key(&cur_key)
                        && self.pending_motion_tracks.insert(cur_key.clone())
                    {
                        let sf = self.settings.storefront.clone();
                        let aid = self
                            .smtc
                            .adam_id
                            .as_deref()
                            .filter(|a| !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()))
                            .map(|s| s.to_string());
                        let tt = self.smtc.title.clone();
                        let ar = self.smtc.artist.clone();
                        let al = self.smtc.album.clone();
                        let tx = self.tx.clone();
                        let hwnd = self.wake_hwnd;
                        self.abort_pending_track_motion_probe();
                        let probe_key = cur_key.clone();
                        let handle = self.rt.spawn(async move {
                            let vurl = am_api::fetch_track_motion_video_url(
                                &sf,
                                aid.as_deref(),
                                &tt,
                                &ar,
                                &al,
                            )
                            .await;
                            let _ = tx.send(AsyncMsg::TrackMotionVideoResolved {
                                track_key: cur_key,
                                video_url: vurl,
                            });
                            Self::post_ui_wake(hwnd);
                        });
                        self.track_motion_task_abort = Some((probe_key, handle.abort_handle()));
                    }
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::CheckForUpdates => {
                self.trigger_update_check_async(true);
            }
            UiAction::TogglePlaybackProxy => {
                let enable = !self.settings.playback_proxy_enabled;
                if enable && self.settings.playback_proxy_url.trim().is_empty() {
                    self.execute_action(UiAction::FocusNetworkProxyUrl(
                        NetworkProxyTarget::Playback,
                    ));
                    return;
                }
                self.settings.playback_proxy_enabled = enable;
                match self.apply_network_proxy_settings() {
                    Ok(()) => {
                        if self.wake_hwnd != 0 {
                            self.save_settings();
                        }
                    }
                    Err(error) => {
                        self.settings.playback_proxy_enabled = !enable;
                        self.set_banner(error, true);
                    }
                }
            }
            UiAction::ToggleUpdateProxy => {
                let enable = !self.settings.update_proxy_enabled;
                if enable && self.settings.update_proxy_url.trim().is_empty() {
                    self.execute_action(UiAction::FocusNetworkProxyUrl(
                        NetworkProxyTarget::Updates,
                    ));
                    return;
                }
                self.settings.update_proxy_enabled = enable;
                match self.apply_network_proxy_settings() {
                    Ok(()) => {
                        if self.wake_hwnd != 0 {
                            self.save_settings();
                        }
                    }
                    Err(error) => {
                        self.settings.update_proxy_enabled = !enable;
                        self.set_banner(error, true);
                    }
                }
            }
            UiAction::FocusNetworkProxyUrl(target) => {
                if self.network_proxy_editor.as_ref().is_some_and(|(t, _)| *t == target) {
                    return;
                }
                let url = match target {
                    NetworkProxyTarget::Playback => &self.settings.playback_proxy_url,
                    NetworkProxyTarget::Updates => &self.settings.update_proxy_url,
                };
                let url = url.clone();
                self.field_edit.select_all(TextFieldId::Proxy(target), &url);
                self.network_proxy_editor = Some((target, url));
                self.set_banner(
                    "按 Enter 保存，Esc 取消。".to_string(),
                    false,
                );
            }
            UiAction::SaveNetworkProxyUrl(target) => {
                let Some((editing_target, url)) = self.network_proxy_editor.as_ref() else {
                    return;
                };
                if *editing_target != target {
                    return;
                }
                let url = url.trim().to_string();
                let previous_url = match target {
                    NetworkProxyTarget::Playback => {
                        std::mem::replace(&mut self.settings.playback_proxy_url, url)
                    }
                    NetworkProxyTarget::Updates => {
                        std::mem::replace(&mut self.settings.update_proxy_url, url)
                    }
                };
                match self.apply_network_proxy_settings() {
                    Ok(()) => {
                        self.network_proxy_editor = None;
                        if self.wake_hwnd != 0 {
                            self.save_settings();
                        }
                    }
                    Err(error) => {
                        match target {
                            NetworkProxyTarget::Playback => {
                                self.settings.playback_proxy_url = previous_url
                            }
                            NetworkProxyTarget::Updates => {
                                self.settings.update_proxy_url = previous_url
                            }
                        }
                        self.set_banner(error, true);
                    }
                }
            }
            UiAction::ToggleAutoCheckUpdates => {
                self.settings.auto_check_updates = !self.settings.auto_check_updates;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetUpdateChannel(channel) => {
                if self.settings.update_channel != channel {
                    self.settings.update_channel = channel;
                    self.latest_release_info = None;
                    self.update_latest_url = None;
                    self.update_status_msg = None;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
            }
            UiAction::ToggleAutoDownloadSilentInstall => {
                self.settings.auto_download_silent_install =
                    !self.settings.auto_download_silent_install;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::OpenUpdateAvailableModal => {
                if let Some(info) = self.latest_release_info.clone() {
                    let staged = if self.wake_hwnd != 0 {
                        updater::find_staged_installer_for_version(&info.version)
                    } else {
                        None
                    };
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
            UiAction::CloseUpdateModal => {
                if self.update_modal.as_ref().is_some_and(|m| m.downloading) {
                    self.cancel_update_download();
                }
                if let Some(m) = self.update_modal.take() {
                    self.closing_update_modal = Some(m);
                }
            }
            UiAction::StartAutoUpdateNow => {
                let Some((already_downloading, info, staged_opt)) =
                    self.update_modal.as_ref().map(|m| {
                        (
                            m.downloading,
                            m.info.clone(),
                            m.staged_installer_path.clone(),
                        )
                    })
                else {
                    return;
                };
                if already_downloading {
                    return;
                }
                let staged = staged_opt.or_else(|| {
                    if self.wake_hwnd != 0 {
                        updater::find_staged_installer_for_version(&info.version)
                    } else {
                        None
                    }
                });
                if let Some(staged_path) = staged {
                    if let Some(ref mut m) = self.update_modal {
                        m.staged_installer_path = Some(staged_path.clone());
                        m.download_progress = 1.0;
                        m.error_msg = None;
                        m.status_text = Some("正在准备静默更新并重启...".to_string());
                    }
                    if self.wake_hwnd != 0 {
                        match updater::launch_installer_silent_now(&staged_path, None, Some(&info))
                        {
                            Ok(()) => {
                                self.flush_pending_disk_writes_sync();
                                Self::post_win_msg(self.wake_hwnd, WM_APP_TRAY_FORCE_EXIT);
                            }
                            Err(e) => {
                                if let Some(ref mut m) = self.update_modal {
                                    m.error_msg = Some(e);
                                    m.status_text = None;
                                }
                            }
                        }
                    }
                    return;
                }
                if let Some(ref mut m) = self.update_modal {
                    m.downloading = true;
                    m.error_msg = None;
                    m.status_text = Some("正在下载更新安装包...".to_string());
                }
                if self.wake_hwnd != 0 {
                    self.start_update_download_async(info, true);
                }
            }
            UiAction::SkipThisUpdateVersion => {
                if let Some(modal) = self.update_modal.take() {
                    if modal.downloading {
                        self.cancel_update_download();
                    }
                    self.settings.skipped_update_version = modal.info.tag.clone();
                    self.closing_update_modal = Some(modal);
                    self.save_settings();
                }
            }
            UiAction::DisableAutoCheckUpdates => {
                self.cancel_update_download();
                if let Some(m) = self.update_modal.take() {
                    self.closing_update_modal = Some(m);
                }
                self.settings.auto_check_updates = false;
                self.save_settings();
            }
            UiAction::OpenWhatsNewModal => {
                self.open_whats_new_history_modal();
            }
            UiAction::DismissWhatsNewModal => {
                if let Some(wn) = self.whats_new_modal.take() {
                    self.closing_whats_new_modal = Some(wn);
                }
                self.settings.last_seen_version = APP_VERSION.to_string();
                self.save_settings();
            }
            UiAction::OpenUrl(url) => {
                if url.starts_with("https://") || url.starts_with("http://") {
                    open_external_browser(&url);
                }
            }
            UiAction::ToggleLiveEqIconSpectrum => {
                self.settings.live_eq_icon_spectrum = !self.settings.live_eq_icon_spectrum;
                self.update_viz_subscription();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleAggressiveMemoryRelease => {
                self.settings.aggressive_memory_release = !self.settings.aggressive_memory_release;
                self.pending_heavy_mem_trim = self.settings.aggressive_memory_release;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::TogglePerfMonitorOverlay => {
                self.settings.perf_monitor_overlay_enabled =
                    !self.settings.perf_monitor_overlay_enabled;
                self.sync_perf_monitor_window();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::CycleLyricsBackdropStyle => {
                let next = self.settings.lyrics_backdrop_style.next();
                self.execute_action(UiAction::SetLyricsBackdropStyle(next));
            }
            UiAction::ToggleLyricsLightweightBackdrop => {
                let next = if self.settings.lyrics_backdrop_style == LyricsBackdropStyle::Lightweight {
                    match self.settings.lyrics_backdrop_prev_rich_style {
                        LyricsBackdropStyle::Lightweight => LyricsBackdropStyle::Blossom,
                        other => other,
                    }
                } else {
                    LyricsBackdropStyle::Lightweight
                };
                self.execute_action(UiAction::SetLyricsBackdropStyle(next));
            }
            UiAction::SetLyricsBackdropStyle(style) => {
                if style != LyricsBackdropStyle::Lightweight {
                    self.settings.lyrics_backdrop_prev_rich_style = style;
                }
                if self.settings.lyrics_backdrop_style != style {
                    self.settings.lyrics_backdrop_style = style;
                    self.lyrics_view.backdrop_style = style;
                    if style == LyricsBackdropStyle::Lightweight {
                        self.lyrics_view.live_beat_pulse = 0.0;
                    }
                    if let Some(preset) = style.cloudy_preset() {
                        crate::viz_shaders_gpu::VizShadersGpu::enqueue_backdrop_ps_nonblocking(
                            preset,
                        );
                    }
                    self.update_viz_subscription();
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                        Self::post_ui_wake(self.wake_hwnd);
                    }
                }
            }
            UiAction::ToggleLyricsBackdropAudio => {
                let on = !self.settings.lyrics_backdrop.audio_reactivity;
                self.settings.lyrics_backdrop.audio_reactivity = on;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                self.lyrics_view.audiolink_enabled = on;
                if !on {
                    self.lyrics_view.live_beat_pulse = 0.0;
                }
                self.update_viz_subscription();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ToggleLyricsBackdropVolumeNorm => {
                self.settings.lyrics_backdrop.volume_norm =
                    !self.settings.lyrics_backdrop.volume_norm;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ScrubLyricsBackdropSensitivity(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let lo = crate::lyrics_backdrop_gpu::SENSITIVITY_MIN;
                let hi = crate::lyrics_backdrop_gpu::SENSITIVITY_MAX;
                let raw = lo + t * (hi - lo);
                self.settings.lyrics_backdrop.sensitivity = (raw / 0.05).round() * 0.05;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::SetLyricsBackdropPreset(preset) => {
                let next = preset.min(crate::lyrics_backdrop_gpu::MESH_PRESET_COUNT as u8);
                if self.settings.lyrics_backdrop.mesh_preset != next {
                    self.settings.lyrics_backdrop.mesh_preset = next;
                    self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                    self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                        Self::post_ui_wake(self.wake_hwnd);
                    }
                }
            }
            UiAction::CycleLyricsBackdropPreset => {
                let count = (crate::lyrics_backdrop_gpu::MESH_PRESET_COUNT as u8) + 1;
                let next = (self.settings.lyrics_backdrop.mesh_preset + 1) % count;
                self.settings.lyrics_backdrop.mesh_preset = next;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ScrubLyricsBackdropSpeed(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let lo = crate::lyrics_backdrop_gpu::SPEED_MUL_MIN;
                let hi = crate::lyrics_backdrop_gpu::SPEED_MUL_MAX;
                let raw = lo + t * (hi - lo);
                self.settings.lyrics_backdrop.speed_mul = (raw / 0.05).round() * 0.05;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ScrubLyricsBackdropSaturation(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let lo = crate::lyrics_backdrop_gpu::BASE_SAT_MIN;
                let hi = crate::lyrics_backdrop_gpu::BASE_SAT_MAX;
                let raw = lo + t * (hi - lo);
                self.settings.lyrics_backdrop.base_saturation = (raw / 0.05).round() * 0.05;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ToggleLyricsBackdropAutoScrim => {
                self.settings.lyrics_backdrop.auto_scrim =
                    !self.settings.lyrics_backdrop.auto_scrim;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ScrubLyricsBackdropManualScrim(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let lo = crate::lyrics_backdrop_gpu::MANUAL_SCRIM_MIN;
                let hi = crate::lyrics_backdrop_gpu::MANUAL_SCRIM_MAX;
                let raw = lo + t * (hi - lo);
                self.settings.lyrics_backdrop.manual_scrim = (raw / 0.01).round() * 0.01;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ToggleLyricsBackdropAutoBlur => {
                self.settings.lyrics_backdrop.auto_blur =
                    !self.settings.lyrics_backdrop.auto_blur;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ScrubLyricsBackdropManualBlur(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let lo = crate::lyrics_backdrop_gpu::MANUAL_BLUR_MIN;
                let hi = crate::lyrics_backdrop_gpu::MANUAL_BLUR_MAX;
                let raw = lo + t * (hi - lo);
                self.settings.lyrics_backdrop.manual_blur = (raw / 0.5).round() * 0.5;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ToggleLyricsBackdropRetro => {
                self.settings.lyrics_backdrop.retro_style =
                    !self.settings.lyrics_backdrop.retro_style;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ToggleLyricsBackdropReduceMotion => {
                self.settings.lyrics_backdrop.reduce_motion =
                    !self.settings.lyrics_backdrop.reduce_motion;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                self.update_viz_subscription();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ToggleLyricsBackdropPortraitScrim => {
                self.settings.lyrics_backdrop.portrait_scrim =
                    !self.settings.lyrics_backdrop.portrait_scrim;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::ToggleLyricsBackdropWireframe => {
                self.settings.lyrics_backdrop.wireframe =
                    !self.settings.lyrics_backdrop.wireframe;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::SetLyricsBackdropStage(stage) => {
                if self.settings.lyrics_backdrop.stage != stage {
                    self.settings.lyrics_backdrop.stage = stage;
                    self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                    self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                        Self::post_ui_wake(self.wake_hwnd);
                    }
                }
            }
            UiAction::ResetLyricsBackdropDefaults => {
                let def = LyricsBackdropConfig::default();
                self.settings.lyrics_backdrop = def;
                self.lyrics_view.backdrop_config = def;
                self.lyrics_view.audiolink_enabled = def.audio_reactivity;
                if !def.audio_reactivity {
                    self.lyrics_view.live_beat_pulse = 0.0;
                }
                self.update_viz_subscription();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_ui_wake(self.wake_hwnd);
                }
            }
            UiAction::SetVisualRenderTier(tier) => {
                if self.settings.visual_render_tier != tier {
                    self.settings.visual_render_tier = tier;
                    self.settled_home_baseline_valid = false;
                    self.backdrop_fp.valid = false;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                        Self::post_ui_wake(self.wake_hwnd);
                    }
                }
            }
            UiAction::ToggleLyricsImmersiveMode => {
                self.settings.lyrics_immersive_mode = !self.settings.lyrics_immersive_mode;
                self.lyrics_view.immersive_mode = self.settings.lyrics_immersive_mode;
                self.last_mouse_move_at = Instant::now();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleDesktopLyrics => {
                self.settings.desktop_lyrics_enabled = !self.settings.desktop_lyrics_enabled;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
                if self.settings.desktop_lyrics_enabled && self.settings.desktop_lyrics_locked {
                    self.set_banner(
                        "桌面歌词已锁定，可在托盘菜单或设置中解锁".to_string(),
                        false,
                    );
                }
            }
            UiAction::ToggleDesktopLyricsLocked => {
                let next = !self.settings.desktop_lyrics_locked;
                self.execute_action(UiAction::SetDesktopLyricsLocked(next));
            }
            UiAction::SetDesktopLyricsLocked(locked) => {
                if self.settings.desktop_lyrics_locked != locked {
                    self.settings.desktop_lyrics_locked = locked;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
                self.sync_desktop_lyrics();
                if locked {
                    self.set_banner("已锁定，可在托盘菜单或设置中解锁".to_string(), false);
                }
            }
            UiAction::SetDesktopLyricsFontSize(size) => {
                let clamped = crate::desktop_lyrics::clamp_font_size(size);
                if (self.settings.desktop_lyrics_font_size - clamped).abs() > 0.01 {
                    self.settings.desktop_lyrics_font_size = clamped;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                    self.sync_desktop_lyrics();
                }
            }
            UiAction::ResetDesktopLyricsPos => {
                self.settings.desktop_lyrics_pos = None;
                self.desktop_lyrics.bump_pos_epoch();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
            }
            UiAction::ToggleDesktopLyricsShowTranslation => {
                self.settings.desktop_lyrics_show_translation =
                    !self.settings.desktop_lyrics_show_translation;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
            }
            UiAction::ToggleDesktopLyricsAboveTaskbar => {
                self.settings.desktop_lyrics_above_taskbar =
                    !self.settings.desktop_lyrics_above_taskbar;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
            }
            UiAction::ToggleDesktopLyricsFloat => {
                self.settings.desktop_lyrics_float_enabled =
                    !self.settings.desktop_lyrics_float_enabled;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
            }
            UiAction::ToggleDesktopLyricsGlow => {
                self.settings.desktop_lyrics_glow_enabled =
                    !self.settings.desktop_lyrics_glow_enabled;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
            }
            UiAction::SetDesktopLyricsGlowIntensity(v) => {
                let clamped = crate::desktop_lyrics::clamp_glow_intensity(v);
                if (self.settings.desktop_lyrics_glow_intensity - clamped).abs() > 0.004 {
                    self.settings.desktop_lyrics_glow_intensity = clamped;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                    self.sync_desktop_lyrics();
                }
            }
            UiAction::ScrubDesktopLyricsGlowIntensity(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let snapped = (t * 20.0).round() / 20.0;
                self.settings.desktop_lyrics_glow_intensity =
                    crate::desktop_lyrics::clamp_glow_intensity(snapped);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
            }
            UiAction::ToggleDesktopLyricsMultiVocal => {
                self.settings.desktop_lyrics_multi_vocal_enabled =
                    !self.settings.desktop_lyrics_multi_vocal_enabled;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
            }
            UiAction::SetDesktopLyricsSingleLine(single) => {
                if self.settings.desktop_lyrics_single_line != single {
                    self.settings.desktop_lyrics_single_line = single;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                    self.sync_desktop_lyrics();
                }
            }
            UiAction::SetDesktopLyricsAlign(align) => {
                if self.settings.desktop_lyrics_align != align {
                    self.settings.desktop_lyrics_align = align;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                    self.sync_desktop_lyrics();
                }
            }
            UiAction::SetDesktopLyricsFontWeight(weight) => {
                let norm = crate::desktop_lyrics::clamp_font_weight(weight);
                if self.settings.desktop_lyrics_font_weight != norm {
                    self.settings.desktop_lyrics_font_weight = norm;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                    self.sync_desktop_lyrics();
                }
            }
            UiAction::SetDesktopLyricsOpacity(opacity) => {
                let clamped = crate::desktop_lyrics::clamp_opacity(opacity);
                if (self.settings.desktop_lyrics_opacity - clamped).abs() > 0.004 {
                    self.settings.desktop_lyrics_opacity = clamped;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                    self.sync_desktop_lyrics();
                }
            }
            UiAction::ScrubDesktopLyricsOpacity(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let raw = crate::desktop_lyrics::OPACITY_MIN
                    + t * (crate::desktop_lyrics::OPACITY_MAX - crate::desktop_lyrics::OPACITY_MIN);
                let snapped = (raw * 20.0).round() / 20.0;
                self.settings.desktop_lyrics_opacity = crate::desktop_lyrics::clamp_opacity(snapped);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
            }
            UiAction::ToggleDesktopLyricsOutline => {
                self.settings.desktop_lyrics_outline_enabled =
                    !self.settings.desktop_lyrics_outline_enabled;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                self.sync_desktop_lyrics();
            }
            UiAction::SetDesktopLyricsLineTransition(mode) => {
                if self.settings.desktop_lyrics_line_transition != mode {
                    self.settings.desktop_lyrics_line_transition = mode;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                    self.sync_desktop_lyrics();
                }
            }
            UiAction::ToggleLiquidGlassShadow => {
                self.settings.liquid_glass_shadow_enabled =
                    !self.settings.liquid_glass_shadow_enabled;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLiquidGlassButtonHover => {
                self.settings.liquid_glass_button_hover_enabled =
                    !self.settings.liquid_glass_button_hover_enabled;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }

            UiAction::ToggleSidebarButtonsRecessed => {
                self.settings.sidebar_buttons_recessed = !self.settings.sidebar_buttons_recessed;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleSidebarFooterShowUserProfile => {
                self.settings.sidebar_footer_show_user_profile =
                    !self.settings.sidebar_footer_show_user_profile;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleSidebarFooterCapsuleButton => {
                self.settings.sidebar_footer_capsule_button =
                    !self.settings.sidebar_footer_capsule_button;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::TogglePlayerBarShowProgressTime => {
                self.settings.player_bar_show_progress_time =
                    !self.settings.player_bar_show_progress_time;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::TogglePlayerBarVolumeExpanded => {
                self.settings.player_bar_volume_expanded =
                    !self.settings.player_bar_volume_expanded;
                if self.settings.player_bar_volume_expanded {
                    self.show_volume_popover = false;
                    self.volume_popover_leave_sec = 0.0;
                    self.volume_popover_anim_t = 0.0;
                    self.volume_popover_open_spring.snap(0.0);
                }
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::TogglePlayerBarToggleGlow => {
                self.settings.player_bar_toggle_glow = !self.settings.player_bar_toggle_glow;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleUseStarLikeIcon => {
                self.settings.use_star_like_icon = !self.settings.use_star_like_icon;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleTaskbarAlbumArtPreview => {
                self.settings.taskbar_album_art_preview =
                    !self.settings.taskbar_album_art_preview;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleLyricsAntialiasing => {
                self.settings.lyrics_antialiasing_enabled =
                    !self.settings.lyrics_antialiasing_enabled;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetLyricsAntialiasingMode(mode) => {
                self.settings.lyrics_antialiasing_mode = mode;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetBrowseCategoryFilter(filter) => {
                let max_tab = if self.settings.playback_backend == PlaybackBackend::NetEase {
                    (page_netease::NE_BROWSE_TABS.len() - 1) as u8
                } else {
                    4
                };
                let next = filter.min(max_tab);
                if self.settings.playback_backend == PlaybackBackend::NetEase
                    && self.route != PageRoute::Browse
                {
                    self.navigate_to(PageRoute::Browse);
                }
                if self.browse_category_filter != next {
                    self.browse_category_filter = next;
                    self.shelves.reveal(self.settings.reduce_motion);
                }
                if self.settings.playback_backend == PlaybackBackend::NetEase && next >= 4 {
                    let cat = page_netease::NE_BROWSE_TABS[next as usize];
                    if !self.ne_browse_cat_cards.contains_key(cat) {
                        self.ne_browse_cat_cards.insert(cat.to_string(), Vec::new());
                        let cat_s = cat.to_string();
                        let ck = non_empty_opt(&self.settings.netease_cookie);
                        let tx = self.tx.clone();
                        let hwnd = self.wake_hwnd;
                        self.rt.spawn(async move {
                            let res =
                                netease_api::fetch_category_playlists(&cat_s, ck.as_deref(), 24)
                                    .await;
                            let _ = tx.send(AsyncMsg::NetEaseBrowseCategoryLoaded {
                                category: cat_s,
                                res,
                            });
                            Self::post_ui_wake(hwnd);
                        });
                    }
                }
                self.scroll_y = 0.0;
                self.scroll_target_y = 0.0;
                self.scroll_vel_y = 0.0;
                self.backdrop_fp.valid = false;
            }
            UiAction::ToggleSearchBarGlass => {
                self.settings.search_bar_glass_enabled = !self.settings.search_bar_glass_enabled;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleSearchBarRecessed => {
                self.settings.search_bar_recessed = !self.settings.search_bar_recessed;
                self.backdrop_fp.valid = false;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::RefreshCacheStats => {
                self.request_cache_stats_refresh(true);
            }
            UiAction::ClearPlatformCache(category_id) => {
                if category_id == "shaders_mem" || category_id == "all" {
                    self.clear_page_mem_cache();
                }
                let mem = self.collect_cache_mem_counts();
                let tx = self.tx.clone();
                let wake = self.wake_hwnd;
                self.cache_overview.scanning = true;
                self.rt.spawn(async move {
                    let (freed_bytes, snapshot) = tokio::task::spawn_blocking(move || {
                        let freed = cache_stats::clear_platform_cache_blocking(category_id);
                        let snap = cache_stats::scan_all_platform_caches_blocking(mem);
                        (freed, snap)
                    })
                    .await
                    .unwrap_or_else(|_| (0, CacheOverviewSnapshot::default()));
                    let _ = tx.send(AsyncMsg::PlatformCacheCleared {
                        category_id,
                        freed_bytes,
                        snapshot,
                    });
                    Self::post_ui_wake(wake);
                });
            }
            UiAction::CloseSettingsOverlay => {
                self.close_settings_overlay();
            }
            UiAction::SetAppLanguage(lang) => {
                self.settings.language = lang;
                i18n::set_active_language(lang);
                self.sync_perf_monitor_window();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    if self.settings.playback_backend.is_apple_music() {
                        // Invalidate cached localized Apple Music editorial shelves so next visit refetches in new locale
                        self.home_shelves.clear();
                        self.radio_shelves.clear();
                    }
                }
            }
            UiAction::SetThemeMode(mode) => {
                self.apply_theme_mode(mode);
            }
            UiAction::OpenTrackContextMenu { track, anchor } => {
                self.show_more_popover = false;
                self.show_queue_popover = false;
                self.show_sidebar_footer_popover = false;
                if crate::plugins::bridge::has_extension_hooks() && self.is_plugins_live_io_allowed() {
                    crate::plugins::bridge::refresh_menu_items_with_context_async(
                        crate::plugins::js_host::PluginMenuTarget::Track,
                        serde_json::json!({
                            "id": track.id,
                            "title": track.name,
                            "artist": track.artist_name,
                            "album": track.album_name,
                        }),
                        self.wake_hwnd,
                    );
                }
                self.context_menu = Some(ContextMenuState::new(
                    anchor,
                    ContextMenuTarget::Track(track),
                    false,
                ));
                self.context_submenu_open_spring.snap(0.0);
                Self::trigger_open_spring(
                    &mut self.context_menu_open_spring,
                    self.settings.reduce_motion,
                );
            }
            UiAction::OpenDetailContextMenu { anchor } => {
                self.show_more_popover = false;
                self.more_popover_artist_submenu_open = false;
                self.show_queue_popover = false;
                self.show_sidebar_footer_popover = false;
                let hybrid_tracks = self.detail_tracks_with_hybrid();
                if let Some(ref det) = self.detail_data {
                    self.context_menu = Some(ContextMenuState::new(
                        anchor,
                        ContextMenuTarget::Container {
                            kind: det.kind.clone(),
                            id: det.id.clone(),
                            title: det.title.clone(),
                            subtitle: det.subtitle.clone(),
                            artwork_url: det.artwork_url.clone(),
                            tracks: std::sync::Arc::from(hybrid_tracks.as_slice()),
                        },
                        false,
                    ));
                    self.context_submenu_open_spring.snap(0.0);
                    Self::trigger_open_spring(
                        &mut self.context_menu_open_spring,
                        self.settings.reduce_motion,
                    );
                }
            }
            UiAction::OpenPlaylistCardContextMenu { card, anchor } => {
                self.show_more_popover = false;
                self.more_popover_artist_submenu_open = false;
                self.show_queue_popover = false;
                self.show_sidebar_footer_popover = false;
                let backend = Self::infer_backend_for_container_kind(
                    &card.kind,
                    self.settings.playback_backend,
                );
                self.context_menu = Some(ContextMenuState::new(
                    anchor,
                    ContextMenuTarget::PlaylistCard { backend, card },
                    false,
                ));
                self.context_submenu_open_spring.snap(0.0);
                Self::trigger_open_spring(
                    &mut self.context_menu_open_spring,
                    self.settings.reduce_motion,
                );
            }
            UiAction::ExportCurrentDetailJson => {
                self.context_menu = None;
                self.export_current_detail_json_async();
            }
            UiAction::ExportPlaylistCardJson { backend, card } => {
                self.context_menu = None;
                self.export_playlist_card_json_async(backend, card);
            }
            UiAction::CloseContextMenu => {
                self.context_menu = None;
            }
            UiAction::ToggleContextSortSubmenu => self.toggle_context_submenu(1),
            UiAction::ToggleContextArtistSubmenu => self.toggle_context_submenu(2),
            UiAction::ToggleContextDisplaySubmenu => self.toggle_context_submenu(3),
            UiAction::ToggleContextPlaylistSubmenu => self.toggle_context_submenu(4),
            UiAction::ToggleContextLyricsSubmenu => self.toggle_context_submenu(5),
            UiAction::ToggleContextLyricsSourceExpanded => {
                if let Some(ref mut cm) = self.context_menu {
                    cm.lyrics_source_expanded = !cm.lyrics_source_expanded;
                }
            }
            UiAction::ToggleContextGotoSubmenu => self.toggle_context_submenu(6),
            UiAction::ToggleContextGotoArtistsExpanded => {
                if let Some(ref mut cm) = self.context_menu {
                    cm.goto_artists_expanded = !cm.goto_artists_expanded;
                }
            }
            UiAction::GoToPlayingSourcePlaylist => {
                self.context_menu = None;
                self.show_more_popover = false;
                self.more_popover_artist_submenu_open = false;
                self.show_lyrics_overlay = false;
                if let Some((be, id, title, kind)) = self.playing_source_playlist.clone() {
                    if self.settings.playback_backend != be {
                        self.execute_action(UiAction::SetPlaybackBackend(be));
                    }
                    self.navigate_to(PageRoute::ContainerDetail {
                        kind,
                        id,
                        title_hint: title,
                    });
                } else if self.settings.playback_backend == PlaybackBackend::Local {
                    self.navigate_to(PageRoute::LocalMusic);
                } else {
                    self.navigate_to(PageRoute::LibPlaylists);
                }
            }
            UiAction::ToggleMorePopoverArtistSubmenu
            | UiAction::ToggleMorePopoverGotoSubmenu
            | UiAction::ToggleMorePopoverAddToSubmenu
            | UiAction::ToggleMorePopoverSleepSubmenu
            | UiAction::ToggleMorePopoverDevicesSubmenu => {
                let kind = match act {
                    UiAction::ToggleMorePopoverDevicesSubmenu => MorePopoverSubmenu::Devices,
                    UiAction::ToggleMorePopoverSleepSubmenu => MorePopoverSubmenu::SleepTimer,
                    UiAction::ToggleMorePopoverAddToSubmenu => MorePopoverSubmenu::AddTo,
                    _ => MorePopoverSubmenu::GoTo,
                };
                if self.more_popover_artist_submenu_open && self.more_popover_submenu_kind == kind {
                    self.more_popover_artist_submenu_open = false;
                } else {
                    self.open_more_popover_submenu_kind(kind);
                }
            }
            UiAction::ToggleMorePopoverGotoArtistsExpanded => {
                self.more_popover_goto_artists_expanded = !self.more_popover_goto_artists_expanded;
            }
            UiAction::SetDetailSortField(field) => {
                if self.detail_sort_mode.field != field {
                    self.detail_sort_mode.field = field;
                    self.persist_current_detail_sort();
                    self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                }
            }
            UiAction::CycleDetailSort(field) => {
                self.detail_sort_mode = self.detail_sort_mode.cycled(field);
                self.persist_current_detail_sort();
                self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
            }
            UiAction::ToggleDetailDescription => {
                self.detail_ui.desc_open = !self.detail_ui.desc_open;
                self.detail_desc_scroll_target_y = 0.0;
            }
            UiAction::ToggleAllTopSongs => {
                self.detail_ui.all_top_songs = !self.detail_ui.all_top_songs;
            }
            UiAction::SetDetailSortDescending(desc) => {
                if self.detail_sort_mode.descending != desc {
                    self.detail_sort_mode.descending = desc;
                    self.persist_current_detail_sort();
                    self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                }
            }
            UiAction::PlayNextTrack(track) => {
                self.context_menu = None;
                self.lyrics_queue_version = self.lyrics_queue_version.wrapping_add(1);
                let tname = track.name.clone();
                let track_be = track_playback_backend(&track, self.settings.playback_backend);
                if !self.can_queue(&track) {
                    self.set_banner("外置 SMTC 模式下请在原播放器中选择歌曲".to_string(), false);
                    return;
                }
                let playing_be = self.effective_playing_backend();
                if self.smtc.title.is_empty() {
                    self.play_tracks_async(vec![track], 0);
                } else if !self.hybrid_queue_active
                    // Songs already waiting here play first, so a newer one has to join them.
                    && self.play_next_queue.is_empty()
                    && playing_be == PlaybackBackend::AppleMusicNative
                    && track_be == PlaybackBackend::AppleMusicNative
                    && self.settings.use_builtin_service
                {
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let res = tokio::task::spawn_blocking(move || {
                            am_agent::queue_next_track(track)
                        })
                        .await;
                        match res {
                            Ok(Ok(st)) => {
                                let _ = tx.send(AsyncMsg::PlaybackUpdated(st));
                                let _ = tx.send(AsyncMsg::BannerNotice(format!(
                                    "将在下一首播放《{tname}》"
                                )));
                            }
                            Ok(Err(e)) => {
                                let _ = tx.send(AsyncMsg::BannerError(e));
                            }
                            Err(e) => {
                                let _ = tx.send(AsyncMsg::BannerError(e.to_string()));
                            }
                        }
                        Self::post_ui_wake(hwnd);
                    });
                } else if !self.hybrid_queue_active
                    && self.play_next_queue.is_empty()
                    && playing_be == track_be
                    && track_be.uses_native_stream_player()
                {
                    if !native_player::insert_next_in_queue(track.clone()) {
                        self.play_tracks_async(vec![track], 0);
                    } else {
                        self.set_banner(format!("将在下一首播放《{tname}》"), false);
                    }
                } else {
                    self.play_next_queue.push_front(track);
                    self.play_next_changed();
                    self.set_banner(format!("将在下一首播放《{tname}》"), false);
                }
            }
            UiAction::QueueNextContainerTracks { title, tracks } => {
                self.context_menu = None;
                self.queue_next_tracks(title, tracks.to_vec());
            }
            UiAction::QueueNextContainer {
                kind,
                id,
                title_hint,
            } => {
                self.context_menu = None;
                self.handle_action_queue_next_container(kind, id, title_hint);
            }
            UiAction::AddTrackToPlaylist {
                playlist_id,
                playlist_name,
                track,
            } => {
                self.show_more_popover = false;
                self.more_popover_artist_submenu_open = false;
                self.handle_action_add_track_to_playlist(playlist_id, playlist_name, track);
            }
            UiAction::GoToArtistByName(artist_name) => {
                self.context_menu = None;
                self.show_more_popover = false;
                self.more_popover_artist_submenu_open = false;
                let parsed = backends::split_artist_names(&artist_name, None);
                if parsed.len() >= 2 {
                    self.artist_picker_modal = Some(ArtistPickerModal {
                        artists: parsed,
                        source_title: String::new(),
                        scroll_y: 0.0,
                        max_scroll_y: 0.0,
                    });
                } else if let Some(single) = parsed.into_iter().next() {
                    self.navigate_to_artist_exact(single);
                } else {
                    self.navigate_to_artist_exact(artist_name);
                }
            }
            UiAction::OpenArtistMenu { artists } => {
                if artists.len() >= 2 {
                    self.context_menu = None;
                    self.show_queue_popover = false;
                    self.show_sidebar_footer_popover = false;
                    self.show_output_device_popover = false;
                    self.more_popover_artist_submenu_open = false;
                    self.more_popover_submenu_devices = false;
                    self.more_popover_submenu_scroll_y = 0.0;
                    self.more_popover_artists_only = artists;
                    self.more_popover_anchor = self.player_bar_artist_hit;
                    self.show_more_popover = true;
                    self.more_popover_anim_t = if self.settings.reduce_motion { 1.0 } else { 0.0 };
                    Self::trigger_open_spring(
                        &mut self.more_popover_open_spring,
                        self.settings.reduce_motion,
                    );
                } else if let Some(single) = artists.into_iter().next() {
                    self.navigate_to_artist_exact(single);
                }
            }
            UiAction::GoToArtistExact(artist_name) => {
                self.navigate_to_artist_exact(artist_name);
            }
            UiAction::OpenArtistPicker {
                artists,
                source_title,
            } => {
                self.context_menu = None;
                self.show_more_popover = false;
                self.more_popover_artist_submenu_open = false;
                self.show_queue_popover = false;
                self.show_output_device_popover = false;
                if artists.len() == 1 {
                    self.navigate_to_artist_exact(artists[0].clone());
                } else if artists.len() >= 2 {
                    self.artist_picker_modal = Some(ArtistPickerModal {
                        artists,
                        source_title,
                        scroll_y: 0.0,
                        max_scroll_y: 0.0,
                    });
                }
            }
            UiAction::CloseArtistPicker => {
                if let Some(ap) = self.artist_picker_modal.take() {
                    self.closing_artist_picker_modal = Some(ap);
                }
            }
            UiAction::GoToAlbumByName {
                album_name,
                artist_name,
            } => {
                self.handle_action_go_to_album_by_name(album_name, artist_name);
            }
            UiAction::OpenPlaylistTransferModal => {
                self.context_menu = None;
                self.show_more_popover = false;
                if let Some(bg) = self.bg_playlist_transfer.take() {
                    self.closing_transfer_modal = None;
                    self.transfer_modal = Some(bg);
                    Self::trigger_open_spring(
                        &mut self.transfer_modal_open_spring,
                        self.settings.reduce_motion,
                    );
                    return;
                }
                let hybrid_tracks = self.detail_tracks_with_hybrid();
                let snap = self
                    .detail_data
                    .as_ref()
                    .map(|det| (det.title.clone(), det.kind.clone(), hybrid_tracks));
                if let Some((source_title, source_kind, source_tracks)) = snap {
                    if source_tracks.is_empty() {
                        self.set_banner("没有可复制的歌曲".to_string(), true);
                        return;
                    }
                    let default_target = if self.settings.playback_backend.is_apple_music() {
                        PlaybackBackend::NetEase
                    } else {
                        PlaybackBackend::AppleMusicNative
                    };
                    let total = source_tracks.len();
                    self.cancel_playlist_transfer();
                    self.transfer_modal = Some(PlaylistTransferState {
                        source_title,
                        source_kind,
                        source_tracks,
                        target_backend: default_target,
                        fallback_download_to_am_library: self.settings.transfer_fallback_am_upload,
                        fallback_download_to_netease_cloud: self
                            .settings
                            .transfer_fallback_netease_cloud,
                        running: false,
                        done: false,
                        completed: 0,
                        matched: 0,
                        fallback_imported: 0,
                        fallback_failed: 0,
                        fallback_cloud_uploaded: 0,
                        used_fallback_sync: false,
                        total,
                        phase_label: String::new(),
                        current_track_name: String::new(),
                        result_msg: None,
                        error_msg: None,
                        created_playlist_id: None,
                        matched_tracks: Vec::new(),
                        unmatched_tracks: Vec::new(),
                        unmatched_scroll_y: 0.0,
                        unmatched_max_scroll_y: 0.0,
                    });
                }
            }
            UiAction::MinimizePlaylistTransferModal => {
                if let Some(tm) = self.transfer_modal.take() {
                    if tm.running {
                        self.bg_playlist_transfer = Some(tm.clone());
                    }
                    self.closing_transfer_modal = Some(tm);
                }
            }
            UiAction::ReopenPlaylistTransferModal => {
                if let Some(tm) = self.bg_playlist_transfer.take() {
                    self.closing_transfer_modal = None;
                    self.transfer_modal = Some(tm);
                    Self::trigger_open_spring(
                        &mut self.transfer_modal_open_spring,
                        self.settings.reduce_motion,
                    );
                }
            }
            UiAction::CancelPlaylistTransfer => {
                self.cancel_playlist_transfer();
                if let Some(tm) = self.transfer_modal.take() {
                    self.closing_transfer_modal = Some(tm);
                }
            }
            UiAction::ClosePlaylistTransferModal => {
                if self.transfer_modal.as_ref().is_some_and(|tm| tm.running) {
                    if let Some(tm) = self.transfer_modal.take() {
                        self.bg_playlist_transfer = Some(tm.clone());
                        self.closing_transfer_modal = Some(tm);
                    }
                } else {
                    self.bg_playlist_transfer = None;
                    if let Some(tm) = self.transfer_modal.take() {
                        self.closing_transfer_modal = Some(tm);
                    }
                }
            }
            UiAction::SelectTransferTarget(be) => {
                if let Some(ref mut tm) = self.transfer_modal {
                    if !tm.running {
                        tm.target_backend = be;
                        tm.done = false;
                        tm.completed = 0;
                        tm.matched = 0;
                        tm.fallback_imported = 0;
                        tm.fallback_failed = 0;
                        tm.fallback_cloud_uploaded = 0;
                        tm.used_fallback_sync = false;
                        tm.phase_label.clear();
                        tm.result_msg = None;
                        tm.error_msg = None;
                        tm.matched_tracks.clear();
                        tm.unmatched_tracks.clear();
                        tm.unmatched_scroll_y = 0.0;
                        tm.unmatched_max_scroll_y = 0.0;
                    }
                }
            }
            UiAction::ToggleTransferFallbackUpload => {
                if let Some(ref mut tm) = self.transfer_modal {
                    if !tm.running {
                        tm.fallback_download_to_am_library = !tm.fallback_download_to_am_library;
                        self.settings.transfer_fallback_am_upload =
                            tm.fallback_download_to_am_library;
                        if self.wake_hwnd != 0 {
                            self.save_settings();
                        }
                    }
                }
            }
            UiAction::ToggleTransferNetEaseCloudUpload => {
                if let Some(ref mut tm) = self.transfer_modal {
                    if !tm.running {
                        tm.fallback_download_to_netease_cloud =
                            !tm.fallback_download_to_netease_cloud;
                        self.settings.transfer_fallback_netease_cloud =
                            tm.fallback_download_to_netease_cloud;
                        if self.wake_hwnd != 0 {
                            self.save_settings();
                        }
                    }
                }
            }
            UiAction::StartTransferFallbackForUnmatched => {
                self.handle_action_start_transfer_fallback_for_unmatched();
            }
            UiAction::OpenAmAutoAddFolder => {
                let hint = self.audio_prefs.library_location_url.clone();
                self.rt.spawn(async move {
                    let _ = tokio::task::spawn_blocking(move || {
                        let dir = am_import::resolve_am_auto_add_dir(hint.as_deref());
                        let _ = fs::create_dir_all(&dir);
                        let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
                    })
                    .await;
                });
            }
            UiAction::UploadLocalFilesToAmLibrary => {
                if self.local_am_upload_running {
                    self.set_banner("正在上传…".to_string(), false);
                    return;
                }
                self.spawn_sta_file_dialog(|tx, _hwnd| {
                    let paths = pick_am_upload_audio_files_dialog();
                    if !paths.is_empty() {
                        let _ = tx.send(AsyncMsg::AmUploadAudioFilesPicked {
                            target_playlist_id: None,
                            paths,
                        });
                    }
                });
            }
            UiAction::SyncStagedFilesToAppleMusic => {
                self.sync_am_library_and_verify_async(None);
            }
            UiAction::SyncAmLibraryAndVerify { playlist_id } => {
                self.sync_am_library_and_verify_async(playlist_id);
            }
            UiAction::CancelAmLibrarySync => {
                self.cancel_am_library_sync(true);
            }
            UiAction::RetrySyncSinglePendingTrack(entry_id) => {
                self.context_menu = None;
                self.sync_am_library_and_verify_async_scoped(None, Some(entry_id));
            }
            UiAction::RemovePendingTrackFromPlaylist {
                entry_id,
                playlist_id,
            } => {
                self.context_menu = None;
                if am_import::remove_pending_entry_from_playlist(
                    &mut self.am_pending_sync,
                    &entry_id,
                    &playlist_id,
                ) {
                    sync_am_pending_runtime_paths(&self.am_pending_sync);
                    self.save_pending_sync_if_live();
                    self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                    self.lib_songs_rev = self.lib_songs_rev.wrapping_add(1);
                    self.downloads_rev = self.downloads_rev.wrapping_add(1);
                    self.set_banner("已从播放列表中移除".to_string(), false);
                }
            }
            UiAction::DeletePendingSyncEntry(entry_id) => {
                self.context_menu = None;
                if am_import::delete_pending_entry(&mut self.am_pending_sync, &entry_id) {
                    sync_am_pending_runtime_paths(&self.am_pending_sync);
                    self.save_pending_sync_if_live();
                    self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                    self.lib_songs_rev = self.lib_songs_rev.wrapping_add(1);
                    self.downloads_rev = self.downloads_rev.wrapping_add(1);
                    self.refresh_am_auto_add_pending_count_async();
                    self.set_banner("已移除".to_string(), false);
                }
            }
            UiAction::DeleteVirtualPlaylist(playlist_id) => {
                self.context_menu = None;
                if am_import::delete_virtual_playlist(
                    &mut self.am_virtual_playlists,
                    &mut self.am_pending_sync,
                    &playlist_id,
                ) {
                    self.save_virtual_playlists_if_live();
                    self.save_pending_sync_if_live();
                    self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
                    self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                    if matches!(&self.route, PageRoute::ContainerDetail { id, .. } if id == &playlist_id) {
                        self.navigate_to(PageRoute::LibPlaylists);
                    }
                    self.set_banner("已删除播放列表".to_string(), false);
                }
            }
            UiAction::ImportTrackToAmLibrary {
                track,
                target_playlist,
            } => {
                self.context_menu = None;
                self.import_track_to_am_library_async(track, target_playlist);
            }
            UiAction::StartPlaylistTransfer => {
                self.handle_action_start_playlist_transfer();
            }
            UiAction::PlayTransferMatchedTracks => {
                self.cancel_playlist_transfer();
                if let Some(tm) = self.transfer_modal.take() {
                    if !tm.matched_tracks.is_empty() {
                        if self.settings.playback_backend != tm.target_backend {
                            self.switch_playback_backend(tm.target_backend);
                        }
                        self.play_tracks_async(tm.matched_tracks, 0);
                    }
                }
            }
            UiAction::OpenListenTogetherModal => {
                self.context_menu = None;
                self.show_more_popover = false;
                self.show_queue_popover = false;
                self.listen_together.modal_open = true;
                self.listen_together.modal_scroll_y = 0.0;
                self.listen_together.modal_scroll_target_y = 0.0;
                self.listen_together.modal_scroll_vel_y = 0.0;
                Self::trigger_open_spring(
                    &mut self.lt_modal_open_spring,
                    self.settings.reduce_motion,
                );
                if self.netease_account.logged_in && !self.settings.netease_cookie.is_empty() {
                    self.execute_action(UiAction::LtFetchInboxInvites);
                    if self.listen_together.mutual_friends.is_empty() {
                        self.execute_action(UiAction::LtFetchMutualFriends);
                    }
                    self.execute_action(UiAction::LtRefreshStatus);
                }
            }
            UiAction::CloseListenTogetherModal => {
                self.listen_together.modal_open = false;
            }
            UiAction::OpenCommentsModal => {
                self.handle_open_comments_modal();
            }
            UiAction::Comments(act) => {
                self.handle_comments_modal_action(act);
            }
            UiAction::SearchSetPage(target_page) => {
                let q = if !self.search_completed_query.trim().is_empty() {
                    self.search_completed_query.clone()
                } else {
                    self.search_query.trim().to_string()
                };
                if !q.is_empty() {
                    let max_p = self.search_num_pages.max(1);
                    let clamped = target_page.clamp(1, max_p);
                    if clamped != self.search_page {
                        self.scroll_y = 0.0;
                        self.scroll_target_y = 0.0;
                        self.dispatch_search_page(q, clamped, false);
                    }
                }
            }
            UiAction::SearchPrevPage => {
                if self.search_page > 1 {
                    let prev = self.search_page - 1;
                    self.execute_action(UiAction::SearchSetPage(prev));
                }
            }
            UiAction::SearchNextPage => {
                if self.search_page < self.search_num_pages.max(1) || self.search_has_more {
                    let next = self.search_page.saturating_add(1);
                    self.execute_action(UiAction::SearchSetPage(next));
                }
            }
            UiAction::ToggleBiliVideoStage => {
                self.toggle_bili_video_stage();
            }
            UiAction::OpenBiliVideoStage => {
                let origin = self.last_clicked_hit_rect;
                let art = self.smtc.artwork_url.clone();
                self.open_bili_video_stage_from(origin, art);
            }
            UiAction::CloseBiliVideoStage => {
                self.close_bili_video_stage_ex(true);
            }
            UiAction::RetryBiliVideoStage => {
                self.retry_bili_video_stage();
            }
            UiAction::ToggleBiliDanmaku => {
                self.bili_video_stage.danmaku_enabled = !self.bili_video_stage.danmaku_enabled;
                self.bili_video_stage.danmaku_config.enabled =
                    self.bili_video_stage.danmaku_enabled;
            }
            UiAction::SwitchBiliVideoToLyrics => {
                self.close_bili_video_stage_ex(false);
                if !self.show_lyrics_overlay {
                    self.show_lyrics_overlay = true;
                    self.update_viz_subscription();
                }
            }
            UiAction::ToggleBiliVideoHwAccel => {
                self.settings.bili_video_hw_accel = !self.settings.bili_video_hw_accel;
                self.bili_video_engine.set_decode_preferences(
                    self.settings.bili_video_hw_accel,
                    self.settings.bili_video_codec_pref,
                    self.settings.bili_video_max_height,
                );
                self.save_settings();
                if self.bili_video_stage.open
                    && !self.bili_video_engine.has_frame()
                    && !self.bili_video_engine.is_active()
                {
                    self.retry_bili_video_stage();
                }
                self.set_banner(
                    if self.settings.bili_video_hw_accel {
                        "已开启 B 站视频硬件加速优先（不可用时自动软解）".to_string()
                    } else {
                        "已切换为 B 站视频纯软件解码".to_string()
                    },
                    false,
                );
            }
            UiAction::SetBiliVideoCodecPref(pref) => {
                self.settings.bili_video_codec_pref = pref;
                self.bili_video_stage.active_popover = None;
                self.bili_video_engine.set_decode_preferences(
                    self.settings.bili_video_hw_accel,
                    self.settings.bili_video_codec_pref,
                    self.settings.bili_video_max_height,
                );
                self.save_settings();
                if self.bili_video_stage.open {
                    if self.bili_video_engine.has_frame() || self.bili_video_engine.is_active() {
                        self.switch_bili_video_quality_seamless();
                    } else {
                        self.retry_bili_video_stage();
                    }
                }
                self.set_banner(format!("B 站视频编码偏好已设为：{}", pref.label()), false);
            }
            UiAction::SetBiliVideoMaxHeight(h) => {
                let norm_h = if h == 0 { 1080 } else { h.clamp(144, 4320) };
                self.settings.bili_video_max_height = norm_h;
                self.bili_video_stage.active_popover = None;
                self.bili_video_engine.set_decode_preferences(
                    self.settings.bili_video_hw_accel,
                    self.settings.bili_video_codec_pref,
                    self.settings.bili_video_max_height,
                );
                self.save_settings();
                if self.bili_video_stage.open {
                    if self.bili_video_engine.has_frame() || self.bili_video_engine.is_active() {
                        self.switch_bili_video_quality_seamless();
                    } else {
                        self.retry_bili_video_stage();
                    }
                }
            }
            UiAction::ToggleBiliVideoPopover(pop) => {
                if self.bili_video_stage.active_popover == Some(pop) {
                    if pop == BiliVideoPopover::Volume
                        && self.bili_video_stage.volume_popover_opened_by_hover
                    {
                        self.bili_video_stage.volume_popover_opened_by_hover = false;
                    } else {
                        self.bili_video_stage.active_popover = None;
                        self.bili_video_stage.volume_popover_opened_by_hover = false;
                        self.bili_video_stage.dm_block_focused = false;
                    }
                } else {
                    self.bili_video_stage.active_popover = Some(pop);
                    self.bili_video_stage.volume_popover_opened_by_hover = false;
                    // The same menu reopened while it fades out turns round where it is.
                    let from = if self.bili_video_stage.popover_shown == Some(pop) {
                        self.bili_video_stage.popover_open_t
                    } else {
                        0.0
                    };
                    self.bili_video_stage.popover_open_t =
                        if self.settings.reduce_motion { 1.0 } else { from };
                    self.bili_video_stage.danmaku_focused = false;
                    if pop != BiliVideoPopover::DanmakuSettings {
                        self.bili_video_stage.dm_block_focused = false;
                    }
                }
            }
            UiAction::CloseBiliVideoPopover => {
                self.bili_video_stage.active_popover = None;
                self.bili_video_stage.volume_popover_opened_by_hover = false;
                self.bili_video_stage.dm_block_focused = false;
            }
            UiAction::ExpandBiliPiP => {
                self.bili_video_stage.left_scroll_target_y = 0.0;
                self.bili_video_stage.pip_active = false;
                self.bili_video_stage.pip_info_scroll_y = 0.0;
                self.bili_video_stage.pip_info_scroll_target_y = 0.0;
                self.bili_video_stage.pip_info_scroll_vel_y = 0.0;
                if self.settings.reduce_motion {
                    self.bili_video_stage.left_scroll_y = 0.0;
                    self.bili_video_stage.left_scroll_vel_y = 0.0;
                    self.bili_video_stage.pip_visual_t = 0.0;
                    self.bili_video_stage.comment_scroll_shrink_t = 0.0;
                }
            }
            UiAction::ScrubBiliDanmakuOpacity(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = (0.20 + t * 0.80).clamp(0.20, 1.0);
                self.execute_action(UiAction::SetBiliDanmakuOpacity(v));
            }
            UiAction::ScrubBiliDanmakuFontScale(bar) => {
                let t = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = (0.65 + t * 0.95).clamp(0.65, 1.60);
                self.execute_action(UiAction::SetBiliDanmakuFontScale(v));
            }
            UiAction::SetBiliDanmakuOpacity(v) => {
                self.settings.bili_danmaku_opacity = v.clamp(0.20, 1.0);
                self.bili_video_stage.danmaku_config = self
                    .settings
                    .to_bili_danmaku_config(self.bili_video_stage.danmaku_enabled);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetBiliDanmakuFontScale(v) => {
                self.settings.bili_danmaku_font_scale = v.clamp(0.65, 1.60);
                self.bili_video_stage.danmaku_config = self
                    .settings
                    .to_bili_danmaku_config(self.bili_video_stage.danmaku_enabled);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetBiliDanmakuArea(v) => {
                self.settings.bili_danmaku_area = v.clamp(0.25, 0.95);
                self.bili_video_stage.danmaku_config = self
                    .settings
                    .to_bili_danmaku_config(self.bili_video_stage.danmaku_enabled);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetBiliDanmakuSpeed(v) => {
                self.settings.bili_danmaku_speed = v.clamp(0.6, 1.6);
                self.bili_video_stage.danmaku_config = self
                    .settings
                    .to_bili_danmaku_config(self.bili_video_stage.danmaku_enabled);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetBiliDanmakuMaxVisible(n) => {
                self.settings.bili_danmaku_max_visible = n.clamp(8, 96);
                self.bili_video_stage.danmaku_config = self
                    .settings
                    .to_bili_danmaku_config(self.bili_video_stage.danmaku_enabled);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleBiliDanmakuFilter(idx) => {
                match idx {
                    0 => self.settings.bili_danmaku_show_scroll = !self.settings.bili_danmaku_show_scroll,
                    1 => self.settings.bili_danmaku_show_top = !self.settings.bili_danmaku_show_top,
                    2 => self.settings.bili_danmaku_show_bottom = !self.settings.bili_danmaku_show_bottom,
                    3 => self.settings.bili_danmaku_show_color = !self.settings.bili_danmaku_show_color,
                    4 => self.settings.bili_danmaku_show_advanced = !self.settings.bili_danmaku_show_advanced,
                    5 => self.settings.bili_danmaku_prevent_overlap_hud = !self.settings.bili_danmaku_prevent_overlap_hud,
                    _ => {}
                }
                self.bili_video_stage.danmaku_config = self
                    .settings
                    .to_bili_danmaku_config(self.bili_video_stage.danmaku_enabled);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ResetBiliDanmakuSettings => {
                self.settings.bili_danmaku_opacity = default_bili_danmaku_opacity();
                self.settings.bili_danmaku_font_scale = default_bili_danmaku_font_scale();
                self.settings.bili_danmaku_area = default_bili_danmaku_area();
                self.settings.bili_danmaku_speed = default_bili_danmaku_speed();
                self.settings.bili_danmaku_max_visible = default_bili_danmaku_max_visible();
                self.settings.bili_danmaku_show_scroll = true;
                self.settings.bili_danmaku_show_top = true;
                self.settings.bili_danmaku_show_bottom = true;
                self.settings.bili_danmaku_show_color = true;
                self.settings.bili_danmaku_show_advanced = true;
                self.settings.bili_danmaku_prevent_overlap_hud = true;
                self.bili_video_stage.danmaku_config = self
                    .settings
                    .to_bili_danmaku_config(self.bili_video_stage.danmaku_enabled);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::SetBiliVideoAspectMode(mode) => {
                self.settings.bili_video_aspect_mode = mode;
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleBiliPortraitScrollMode => {
                self.settings.bili_portrait_scroll_volume =
                    !self.settings.bili_portrait_scroll_volume;
                let msg = if self.settings.bili_portrait_scroll_volume {
                    "已切换为滚轮调音量"
                } else {
                    "已切换为滑动切视频"
                };
                self.show_bili_shortcut_osd(msg);
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::BiliPortraitStepVideo(delta) => {
                self.step_bili_portrait_video(delta);
            }
            UiAction::OpenCommentLink(target) => {
                use crate::comments::CommentLinkTarget;
                match target {
                    CommentLinkTarget::Timestamp(sec) => {
                        if self.comments_modal.open {
                            self.comments_modal.close();
                        }
                        let dur = self.smtc.duration_sec;
                        let clamped = if dur > 0.5 {
                            sec.clamp(0.0, (dur - 0.05).max(0.0))
                        } else {
                            sec.max(0.0)
                        };
                        let total = clamped.floor() as u64;
                        let h = total / 3600;
                        let m = (total % 3600) / 60;
                        let s = total % 60;
                        let ts_lbl = if h > 0 {
                            format!("跳转至 {h}:{m:02}:{s:02}")
                        } else {
                            format!("跳转至 {m:02}:{s:02}")
                        };
                        if self.bili_video_stage.open && self.is_playing_bilibili_track() {
                            self.on_bili_video_seek_commit(clamped, None);
                            self.show_bili_shortcut_osd(ts_lbl);
                        } else if dur > 0.5 {
                            self.smtc.position_sec = clamped;
                            self.playhead_anchor_sec = clamped;
                            self.playhead_anchor_inst = Instant::now();
                            self.control_player("seek", Some(clamped));
                            self.set_banner(ts_lbl, false);
                        }
                    }
                    CommentLinkTarget::BiliVideo(vid) => {
                        if self.comments_modal.open {
                            self.comments_modal.close();
                        }
                        let tr = AgentTrackInput {
                            id: format!("bili:{vid}"),
                            catalog_id: Some(vid.clone()),
                            kind: Some("bili-video".to_string()),
                            name: vid,
                            artist_name: String::new(),
                            album_name: String::new(),
                            duration_sec: 0.0,
                            artwork_url: None,
                            audio_traits: Vec::new(),
                        };
                        self.last_clicked_hit_rect = None;
                        self.execute_action(UiAction::PlayBiliVideo {
                            track: tr,
                            open_stage: true,
                        });
                    }
                    CommentLinkTarget::Url(url) => {
                        let trimmed = url.trim();
                        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
                            if self.wake_hwnd != 0 {
                                open_external_browser(trimmed);
                            } else {
                                self.set_banner(format!("已打开链接：{trimmed}"), false);
                            }
                        }
                    }
                    CommentLinkTarget::Mention(name) => {
                        if self.comments_modal.open {
                            self.comments_modal.close();
                        }
                        if self.bili_video_stage.open {
                            self.close_bili_video_stage_ex(false);
                        }
                        let q = name.trim().to_string();
                        if !q.is_empty() {
                            self.search_query = q.clone();
                            self.navigate_to(PageRoute::Search);
                            if self.wake_hwnd != 0 {
                                self.dispatch_search(q);
                            }
                        }
                    }
                }
            }
            UiAction::ToggleBiliVideoStats => {
                self.bili_video_stage.show_video_stats = !self.bili_video_stage.show_video_stats;
            }
            UiAction::ToggleBiliLoopSingle => {
                let next = if self.repeat_mode == RepeatMode::One {
                    RepeatMode::Off
                } else {
                    RepeatMode::One
                };
                self.apply_repeat_mode(next);
            }
            UiAction::ToggleBiliMute => {
                self.execute_action(UiAction::ToggleMute);
            }
            UiAction::ToggleBiliVideoFavorite => {
                let bvid = self.bili_video_stage.active_bvid.clone();
                if bvid.is_empty() || self.bili_video_stage.fav_busy {
                    return;
                }
                let Some(ck) = non_empty_opt(&self.settings.bili_cookie) else {
                    self.set_banner("请先在设置中登录 B 站账号后再收藏".to_string(), true);
                    return;
                };
                if self.wake_hwnd == 0 {
                    self.bili_video_stage.is_favored = !self.bili_video_stage.is_favored;
                    return;
                }
                self.bili_video_stage.fav_busy = true;
                let prev_fav = self.bili_video_stage.is_favored;
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    match bilibili_api::check_video_fav_folders(&bvid, &ck).await {
                        Ok(folders) if !folders.is_empty() => {
                            let containing: Vec<(String, String)> = folders
                                .iter()
                                .filter(|f| f.contains_video)
                                .map(|f| (f.id.to_string(), f.title.clone()))
                                .collect();
                            if containing.len() > 1 {
                                let _ = tx.send(AsyncMsg::BiliVideoFavRemoveAsk {
                                    bvid,
                                    folders: containing,
                                });
                                Self::post_ui_wake(hwnd);
                                return;
                            }
                            let was_in = !containing.is_empty();
                            let (target_id, target_title) = containing
                                .into_iter()
                                .next()
                                .unwrap_or_else(|| (folders[0].id.to_string(), folders[0].title.clone()));
                            let target = [target_id];
                            let (add, del): (&[String], &[String]) =
                                if was_in { (&[], &target) } else { (&target, &[]) };
                            let res = bilibili_api::deal_favorite_video(&bvid, add, del, &ck).await;
                            match res {
                                Ok(()) => {
                                    let _ = tx.send(AsyncMsg::BiliVideoFavStatusLoaded {
                                        bvid,
                                        favored: !was_in,
                                    });
                                    let _ = tx.send(AsyncMsg::BannerNotice(if was_in {
                                        format!("已从收藏夹「{target_title}」移除")
                                    } else {
                                        format!("已加入收藏夹「{target_title}」")
                                    }));
                                }
                                Err(e) => {
                                    let _ = tx.send(AsyncMsg::BiliVideoFavStatusLoaded {
                                        bvid,
                                        favored: was_in,
                                    });
                                    let _ = tx.send(AsyncMsg::BannerError(format!("收藏操作失败: {e}")));
                                }
                            }
                        }
                        Ok(_) => {
                            let _ = tx.send(AsyncMsg::BiliVideoFavStatusLoaded {
                                bvid,
                                favored: false,
                            });
                            let _ = tx.send(AsyncMsg::BannerError("未找到可用的收藏夹".to_string()));
                        }
                        Err(e) => {
                            let _ = tx.send(AsyncMsg::BiliVideoFavStatusLoaded {
                                bvid,
                                favored: prev_fav,
                            });
                            let _ = tx.send(AsyncMsg::BannerError(format!("读取收藏夹失败: {e}")));
                        }
                    }
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::SelectBiliHomeTab(tab) => {
                if self.route != PageRoute::Home {
                    self.navigate_to(PageRoute::Home);
                }
                let changed = self.bili_home.active_tab != tab;
                self.bili_home.active_tab = tab;
                let key = tab.cache_key();
                if let Some(cached) = self.bili_home.partition_cache.get(&key).cloned() {
                    if !cached.is_empty() {
                        self.bili_home.feed_items = cached;
                        self.bili_home.feed_error = None;
                        self.bili_home.carousel_idx = 0;
                        self.bili_home.has_more =
                            matches!(tab, BiliHomeTab::Recommend | BiliHomeTab::Popular);
                        self.scroll_y = 0.0;
                        self.scroll_target_y = 0.0;
                        if changed {
                            // A load still running for the previous tab must not land here.
                            self.bili_home.feed_epoch = self.bili_home.feed_epoch.wrapping_add(1);
                            self.bili_home.feed_loading = false;
                            return;
                        }
                    }
                }
                self.bili_home.feed_items.clear();
                self.scroll_y = 0.0;
                self.scroll_target_y = 0.0;
                self.fetch_bili_home_tab(tab, false);
            }
            UiAction::RefreshBiliHomeFeed => {
                let tab = self.bili_home.active_tab;
                self.bili_home.partition_cache.remove(&tab.cache_key());
                self.fetch_bili_home_tab(tab, false);
            }
            UiAction::LoadMoreBiliHomeFeed => {
                let tab = self.bili_home.active_tab;
                let append = matches!(tab, BiliHomeTab::Recommend | BiliHomeTab::Popular);
                self.fetch_bili_home_tab(tab, append);
            }
            UiAction::BiliCarouselStep(delta) => {
                let count = self.bili_home.feed_items.len().min(5).max(1);
                let cur = self.bili_home.carousel_idx % count;
                self.bili_home.carousel_idx =
                    (cur as i64 + delta as i64).rem_euclid(count as i64) as usize;
                self.bili_home.carousel_last_advance = Instant::now();
            }
            UiAction::BiliCarouselSelect(idx) => {
                let count = self.bili_home.feed_items.len().min(5).max(1);
                self.bili_home.carousel_idx = idx % count;
                self.bili_home.carousel_last_advance = Instant::now();
            }
            UiAction::PlayBiliVideo { track, open_stage } => {
                let origin = self.last_clicked_hit_rect;
                let art = track.artwork_url.clone();
                self.smtc.title = track.name.clone();
                self.smtc.artist = track.artist_name.clone();
                self.smtc.album = track.album_name.clone();
                self.smtc.adam_id = Some(track.id.clone());
                self.smtc.artwork_url = track.artwork_url.clone();
                self.smtc.duration_sec = track.duration_sec;
                self.smtc.position_sec = 0.0;
                self.smtc.backend_mode = "bilibili".to_string();
                self.playing_backend = Some(PlaybackBackend::Bilibili);
                if open_stage {
                    crate::native_player::set_bili_video_stage_open(true);
                    crate::native_player::set_bili_video_startup_hold(true);
                }
                self.play_tracks_async(vec![track.clone()], 0);
                self.fetch_bili_following_parts(track);
                if open_stage {
                    self.open_bili_video_stage_from(origin, art);
                }
            }
            UiAction::PlayBiliVideoQueue { tracks, index } => {
                if let Some(track) = tracks.get(index).or_else(|| tracks.first()).cloned() {
                    let origin = self.last_clicked_hit_rect;
                    let art = track.artwork_url.clone();
                    let clamped_idx = index.min(tracks.len().saturating_sub(1));
                    self.smtc.title = track.name.clone();
                    self.smtc.artist = track.artist_name.clone();
                    self.smtc.album = track.album_name.clone();
                    self.smtc.adam_id = Some(track.id.clone());
                    self.smtc.artwork_url = track.artwork_url.clone();
                    self.smtc.duration_sec = track.duration_sec;
                    self.smtc.position_sec = 0.0;
                    self.smtc.backend_mode = "bilibili".to_string();
                    self.playing_backend = Some(PlaybackBackend::Bilibili);
                    if self.is_bili_video_mode() || self.bili_video_stage.open {
                        crate::native_player::set_bili_video_stage_open(true);
                        crate::native_player::set_bili_video_startup_hold(true);
                    }
                    self.play_tracks_async(tracks.to_vec(), clamped_idx);
                    if self.is_bili_video_mode() || self.bili_video_stage.open {
                        self.open_bili_video_stage_from(origin, art);
                    }
                }
            }
            UiAction::PlayBiliVideoEpisode { parts, index } => {
                let tracks: Vec<AgentTrackInput> = self
                    .bili_video_stage
                    .page_info
                    .as_ref()
                    .map(|info| if parts { &info.parts } else { &info.collection_episodes })
                    .into_iter()
                    .flatten()
                    .map(|e| e.track_input.clone())
                    .collect();
                if index < tracks.len() {
                    self.last_clicked_hit_rect = None;
                    self.execute_action(UiAction::PlayBiliVideoQueue {
                        tracks: std::sync::Arc::new(tracks),
                        index,
                    });
                }
            }
            UiAction::ToggleBiliUiMode => {
                let next_mode = match self.settings.bili_ui_mode {
                    BiliUiMode::Video => BiliUiMode::Music,
                    BiliUiMode::Music => BiliUiMode::Video,
                };
                self.settings.bili_ui_mode = next_mode;
                self.scroll_y = 0.0;
                self.scroll_target_y = 0.0;
                self.scroll_vel_y = 0.0;
                if next_mode == BiliUiMode::Music {
                    self.bili_video_engine.cancel_portrait_preload(true);
                    if self.bili_video_stage.open {
                        self.close_bili_video_stage();
                    }
                    if matches!(
                        self.route,
                        PageRoute::BiliDynamic | PageRoute::BiliMessages | PageRoute::BiliFavorites
                    ) {
                        self.navigate_to(PageRoute::Home);
                    } else if self.route == PageRoute::Home
                        && self.home_sections.is_empty()
                        && self.home_albums.is_empty()
                        && self.home_playlists.is_empty()
                    {
                        self.fetch_home_charts();
                    }
                    self.set_banner("已切换至纯音乐播放器模式".to_string(), false);
                } else {
                    if self.route == PageRoute::Home && self.bili_home.feed_items.is_empty() {
                        let tab = self.bili_home.active_tab;
                        self.fetch_bili_home_tab(tab, false);
                    }
                    self.set_banner("已切换至 B 站视频模式".to_string(), false);
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleBiliCommentExpand(id) => {
                let open = &mut self.bili_video_stage.expanded_comments;
                if !open.remove(&id) {
                    open.insert(id);
                }
            }
            UiAction::RetryBiliVideoComments => {
                let sort = self.bili_video_stage.comments_sort;
                let track_id = self.bili_video_stage.active_track_id.clone();
                if !track_id.is_empty() {
                    self.dispatch_bili_video_comments(track_id, sort);
                }
            }
            UiAction::ToggleBiliVideoDesc => {
                self.bili_video_stage.desc_expanded = !self.bili_video_stage.desc_expanded;
            }
            UiAction::ToggleBiliVideoCollectionExpand => {
                self.bili_video_stage.collection_expanded =
                    !self.bili_video_stage.collection_expanded;
            }
            UiAction::ToggleBiliVideoPartsExpand => {
                self.bili_video_stage.parts_expanded = !self.bili_video_stage.parts_expanded;
            }
            UiAction::ToggleBiliVideoDislike => {
                let next = !self.bili_video_stage.disliked;
                self.bili_video_stage.disliked = next;
                if next {
                    self.bili_video_stage.liked = false;
                }
            }
            UiAction::ToggleBiliVideoLike => {
                let bvid = self.bili_video_stage.active_bvid.clone();
                if bvid.is_empty() || self.bili_video_stage.like_busy {
                    return;
                }
                let next_like = !self.bili_video_stage.liked;
                if self.wake_hwnd == 0 {
                    self.bili_video_stage.liked = next_like;
                    if next_like {
                        self.bili_video_stage.disliked = false;
                    }
                    if let Some(ref mut info) = self.bili_video_stage.page_info {
                        if next_like {
                            info.like = info.like.saturating_add(1);
                        } else {
                            info.like = info.like.saturating_sub(1);
                        }
                    }
                    return;
                }
                let Some(ck) = non_empty_opt(&self.settings.bili_cookie) else {
                    self.set_banner("请先在设置中登录 B 站账号后再点赞".to_string(), true);
                    return;
                };
                self.bili_video_stage.like_busy = true;
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = bilibili_api::like_video(&bvid, next_like, &ck).await;
                    let _ = tx.send(AsyncMsg::BiliVideoLikeResult {
                        bvid,
                        liked: next_like,
                        err: res.err(),
                    });
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::CoinBiliVideo => {
                let bvid = self.bili_video_stage.active_bvid.clone();
                if bvid.is_empty() || self.bili_video_stage.coin_busy {
                    return;
                }
                let cookie = non_empty_opt(&self.settings.bili_cookie);
                if cookie.is_none() && self.wake_hwnd != 0 {
                    self.set_banner("请先在设置中登录 B 站账号后再投币".to_string(), true);
                    return;
                }
                match self.bili_video_stage.coined {
                    Some(true) => {
                        self.set_banner("已为该视频投过币".to_string(), false);
                    }
                    Some(false) if self.bili_video_stage.confirm.is_some() => {}
                    Some(false) => {
                        self.bili_video_stage.active_popover = None;
                        self.bili_video_stage.confirm = Some(BiliVideoConfirm::Coin);
                    }
                    None => {
                        // Never spend a coin before knowing whether one was given already.
                        self.bili_video_stage.coin_busy = true;
                        let (Some(ck), true) = (cookie, self.wake_hwnd != 0) else {
                            return;
                        };
                        let tx = self.tx.clone();
                        let hwnd = self.wake_hwnd;
                        self.rt.spawn(async move {
                            let res = bilibili_api::fetch_video_coined(&bvid, &ck).await;
                            let _ = tx.send(AsyncMsg::BiliVideoCoinStateLoaded { bvid, res });
                            Self::post_ui_wake(hwnd);
                        });
                    }
                }
            }
            UiAction::CancelBiliVideoConfirm => {
                self.bili_video_stage.confirm = None;
            }
            UiAction::AcceptBiliVideoConfirm => {
                let bvid = self.bili_video_stage.active_bvid.clone();
                let Some(confirm) = self.bili_video_stage.confirm.take() else {
                    return;
                };
                let cookie = non_empty_opt(&self.settings.bili_cookie);
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                match confirm {
                    BiliVideoConfirm::Coin => {
                        if bvid.is_empty()
                            || self.bili_video_stage.coin_busy
                            || self.bili_video_stage.coined != Some(false)
                        {
                            return;
                        }
                        if self.wake_hwnd == 0 {
                            self.bili_video_stage.coined = Some(true);
                            if let Some(ref mut info) = self.bili_video_stage.page_info {
                                info.coin = info.coin.saturating_add(1);
                            }
                            return;
                        }
                        let Some(ck) = cookie else {
                            return;
                        };
                        self.bili_video_stage.coin_busy = true;
                        self.rt.spawn(async move {
                            let res = bilibili_api::coin_video(&bvid, 1, &ck).await;
                            let _ = tx.send(AsyncMsg::BiliVideoCoinResult {
                                bvid,
                                coined: res.is_ok(),
                                err: res.err(),
                            });
                            Self::post_ui_wake(hwnd);
                        });
                    }
                    BiliVideoConfirm::RemoveFavorites(folders) => {
                        if bvid.is_empty() || self.bili_video_stage.fav_busy {
                            return;
                        }
                        if self.wake_hwnd == 0 {
                            self.bili_video_stage.is_favored = false;
                            return;
                        }
                        let Some(ck) = cookie else {
                            return;
                        };
                        self.bili_video_stage.fav_busy = true;
                        self.rt.spawn(async move {
                            let del: Vec<String> = folders.into_iter().map(|(id, _)| id).collect();
                            let res = bilibili_api::deal_favorite_video(&bvid, &[], &del, &ck).await;
                            let _ = tx.send(AsyncMsg::BiliVideoFavStatusLoaded {
                                bvid,
                                favored: res.is_err(),
                            });
                            let _ = tx.send(match res {
                                Ok(()) => AsyncMsg::BannerNotice(format!(
                                    "已从 {} 个收藏夹移除",
                                    del.len()
                                )),
                                Err(e) => AsyncMsg::BannerError(format!("收藏操作失败: {e}")),
                            });
                            Self::post_ui_wake(hwnd);
                        });
                    }
                }
            }
            UiAction::ShareBiliVideo => {
                let url = if !self.bili_video_stage.active_bvid.trim().is_empty() {
                    format!(
                        "https://www.bilibili.com/video/{}",
                        self.bili_video_stage.active_bvid.trim()
                    )
                } else {
                    self.smtc.title.clone()
                };
                if !url.is_empty() {
                    if self.wake_hwnd != 0 {
                        let _ = write_clipboard_unicode_text(&url);
                    }
                    if let Some(ref mut info) = self.bili_video_stage.page_info {
                        info.share = info.share.saturating_add(1);
                    }
                    self.set_banner(format!("已复制分享链接: {url}"), false);
                }
            }
            UiAction::ToggleBiliFollowUp => {
                let Some(mid) = self
                    .bili_video_stage
                    .page_info
                    .as_ref()
                    .map(|p| p.owner_mid)
                    .filter(|&m| m > 0)
                else {
                    return;
                };
                if self.bili_video_stage.follow_busy {
                    return;
                }
                let next_follow = !self.bili_video_stage.followed_up;
                if self.wake_hwnd == 0 {
                    self.bili_video_stage.followed_up = next_follow;
                    if let Some(ref mut info) = self.bili_video_stage.page_info {
                        info.is_following = next_follow;
                    }
                    return;
                }
                let Some(ck) = non_empty_opt(&self.settings.bili_cookie) else {
                    self.set_banner("请先在设置中登录 B 站账号后再关注 UP 主".to_string(), true);
                    return;
                };
                self.bili_video_stage.follow_busy = true;
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = bilibili_api::modify_up_relation(mid, next_follow, &ck).await;
                    let _ = tx.send(AsyncMsg::BiliUpFollowResult {
                        mid,
                        followed: next_follow,
                        err: res.err(),
                    });
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::ToggleBiliVideoCommentSort => {
                let next = self.bili_video_stage.comments_sort.other();
                self.bili_video_stage.comments_sort = next;
                let track_id = self.bili_video_stage.active_track_id.clone();
                if !track_id.is_empty() {
                    self.dispatch_bili_video_comments(track_id, next);
                }
            }
            UiAction::LoadMoreBiliVideoComments => {
                self.dispatch_bili_video_comments_more();
            }
            UiAction::UndoBiliSponsorSkip => {
                self.undo_bili_sponsor_skip();
            }
            UiAction::AcceptBiliSponsorSkip => {
                self.accept_bili_sponsor_skip();
            }
            UiAction::DismissBiliSponsorPrompt => {
                if let Some(seg) = self.bili_video_stage.sponsor_prompt_seg.take() {
                    self.bili_video_stage.sponsor_skipped_uuids.insert(seg.uuid);
                }
            }
            UiAction::ToggleBiliSponsorBlock => {
                self.settings.bili_sponsorblock_enabled =
                    !self.settings.bili_sponsorblock_enabled;
                if !self.settings.bili_sponsorblock_enabled {
                    self.bili_video_stage.sponsor_prompt_seg = None;
                    self.bili_video_stage.sponsor_undo_toast = None;
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleBiliSponsorBlockAutoSkip => {
                self.settings.bili_sponsorblock_auto_skip =
                    !self.settings.bili_sponsorblock_auto_skip;
                if self.settings.bili_sponsorblock_auto_skip {
                    self.bili_video_stage.sponsor_prompt_seg = None;
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleBiliSponsorBlockCategory(cat) => {
                use crate::bili_sponsorblock::SponsorBlockCategory;
                match cat {
                    SponsorBlockCategory::Sponsor => {
                        self.settings.bili_sponsorblock_skip_sponsor =
                            !self.settings.bili_sponsorblock_skip_sponsor;
                    }
                    SponsorBlockCategory::SelfPromo => {
                        self.settings.bili_sponsorblock_skip_selfpromo =
                            !self.settings.bili_sponsorblock_skip_selfpromo;
                    }
                    SponsorBlockCategory::Intro => {
                        self.settings.bili_sponsorblock_skip_intro =
                            !self.settings.bili_sponsorblock_skip_intro;
                    }
                    SponsorBlockCategory::Outro => {
                        self.settings.bili_sponsorblock_skip_outro =
                            !self.settings.bili_sponsorblock_skip_outro;
                    }
                    SponsorBlockCategory::Interaction => {
                        self.settings.bili_sponsorblock_skip_interaction =
                            !self.settings.bili_sponsorblock_skip_interaction;
                    }
                }
                if self
                    .bili_video_stage
                    .sponsor_prompt_seg
                    .as_ref()
                    .is_some_and(|s| s.category == cat)
                    && !self.settings.bili_sponsorblock_category_enabled(cat)
                {
                    self.bili_video_stage.sponsor_prompt_seg = None;
                }
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::ToggleBiliDanmakuBlocklist => {
                self.settings.bili_danmaku_blocklist_enabled =
                    !self.settings.bili_danmaku_blocklist_enabled;
                self.sync_bili_danmaku_blocklist_cache();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            UiAction::AddBiliDanmakuBlockRule => {
                self.add_bili_danmaku_block_rule_from_input();
            }
            UiAction::RemoveBiliDanmakuBlockRule(idx) => {
                if idx < self.settings.bili_danmaku_blocklist.len() {
                    self.settings.bili_danmaku_blocklist.remove(idx);
                    self.sync_bili_danmaku_blocklist_cache();
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
            }
            UiAction::SyncBiliDanmakuCloudFilters => {
                self.dispatch_bili_cloud_dm_filters_sync();
            }
            UiAction::FocusBiliDanmakuBlockInput => {
                self.search_focused = false;
                self.search_sel_anchor = None;
                self.bili_video_stage.danmaku_focused = false;
                self.bili_video_stage.dm_block_focused = true;
            }
            UiAction::SetBiliDanmakuSettingsTab(tab) => {
                self.bili_video_stage.dm_settings_tab = tab.min(1);
                if self.bili_video_stage.dm_settings_tab != 1 {
                    self.bili_video_stage.dm_block_focused = false;
                }
            }
            UiAction::FocusBiliDanmakuInput => {
                self.search_focused = false;
                self.search_sel_anchor = None;
                self.bili_video_stage.danmaku_focused = true;
            }
            UiAction::SubmitBiliDanmaku => {
                let msg = self.bili_video_stage.danmaku_input.trim().to_string();
                if msg.is_empty() || self.bili_video_stage.danmaku_sending {
                    return;
                }
                let cid = self.bili_video_stage.active_cid;
                let aid = self
                    .bili_video_stage
                    .page_info
                    .as_ref()
                    .map(|p| p.aid)
                    .unwrap_or(0);
                let pos_sec = self.smtc.position_sec.max(0.0);
                let now_ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let dm_item = crate::bili_danmaku::DanmakuItem {
                    time_sec: pos_sec,
                    mode: crate::bili_danmaku::DanmakuMode::Scroll,
                    font_size: 25.0,
                    color_rgb: 0xFFFFFF,
                    timestamp: now_ts,
                    text: msg.clone(),
                    advanced: None,
                    own: true,
                };
                if self.wake_hwnd == 0 {
                    crate::bili_danmaku::insert_danmaku_sorted(
                        &mut self.bili_video_stage.danmaku_items,
                        dm_item,
                    );
                    self.bili_video_stage.danmaku_rev =
                        self.bili_video_stage.danmaku_rev.wrapping_add(1);
                    self.bili_video_stage.danmaku_enabled = true;
                    self.bili_video_stage.danmaku_input.clear();
                    self.bili_video_stage.danmaku_focused = false;
                    return;
                }
                let Some(ck) = non_empty_opt(&self.settings.bili_cookie) else {
                    self.set_banner("请先在设置中登录 B 站账号后再发弹幕".to_string(), true);
                    return;
                };
                if cid == 0 {
                    self.set_banner("视频尚未就绪，暂时无法发送弹幕".to_string(), true);
                    return;
                }
                self.bili_video_stage.danmaku_sending = true;
                let progress_ms = (pos_sec * 1000.0).round() as u64;
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    match bilibili_api::post_bili_danmaku(aid, cid, &msg, progress_ms, &ck).await {
                        Ok(()) => {
                            let _ = tx.send(AsyncMsg::BiliDanmakuSent {
                                cid,
                                item: Some(dm_item),
                                err: None,
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(AsyncMsg::BiliDanmakuSent {
                                cid,
                                item: None,
                                err: Some(e),
                            });
                        }
                    }
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::AddBiliToView(bvid) => {
                let Some(ck) = non_empty_opt(&self.settings.bili_cookie) else {
                    self.set_banner("请先在设置中登录 B 站账号后再加入稍后再看".to_string(), true);
                    return;
                };
                if self.wake_hwnd == 0 {
                    self.set_banner("已加入稍后再看".to_string(), false);
                    return;
                }
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    match bilibili_api::add_toview(&bvid, &ck).await {
                        Ok(()) => {
                            let _ = tx.send(AsyncMsg::BannerNotice("已加入稍后再看".to_string()));
                        }
                        Err(e) => {
                            let _ = tx.send(AsyncMsg::BannerError(format!("加入稍后再看失败: {e}")));
                        }
                    }
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::SelectBiliMessageTab(tab) => {
                self.bili_social.msg_tab = tab;
                self.bili_social.msg_items.clear();
                self.fetch_bili_messages(tab);
            }
            UiAction::RefreshBiliMessages => {
                let tab = self.bili_social.msg_tab;
                self.fetch_bili_messages(tab);
                self.fetch_bili_message_unread();
            }
            UiAction::SelectBiliDynamicFilter(filter) => {
                if self.bili_social.dyn_filter != filter {
                    self.bili_social.dyn_filter = filter;
                    self.bili_social.dyn_items.clear();
                    self.bili_social.dyn_offset = None;
                    self.fetch_bili_dynamic_page(false);
                }
            }
            UiAction::SelectBiliDynamicUp(mid) => {
                let next_mid = if mid.is_some() && self.bili_social.dyn_selected_mid == mid {
                    None
                } else {
                    mid
                };
                if self.bili_social.dyn_selected_mid != next_mid {
                    self.bili_social.dyn_selected_mid = next_mid;
                    self.bili_social.dyn_items.clear();
                    self.bili_social.dyn_offset = None;
                    self.fetch_bili_dynamic_page(false);
                }
            }
            UiAction::StepBiliDynamicUpStrip(dir) => {
                let vis = self.bili_social.dyn_up_visible_slots.max(1);
                let step = vis.saturating_sub(1).max(1);
                let max_off = self.bili_social.dyn_ups.len().saturating_sub(vis);
                let next_off = if dir > 0 {
                    self.bili_social.dyn_up_page_offset.saturating_add(step).min(max_off)
                } else {
                    self.bili_social.dyn_up_page_offset.saturating_sub(step)
                };
                self.bili_social.dyn_up_page_offset = next_off;
            }
            UiAction::LoadMoreBiliDynamic => {
                if !self.bili_social.dyn_loading && self.bili_social.dyn_has_more {
                    self.fetch_bili_dynamic_page(true);
                }
            }
            UiAction::RefreshBiliDynamic => {
                self.fetch_bili_dynamic_page(false);
            }
            UiAction::SelectBiliFavoriteFolder(fid) => {
                if self.bili_social.fav_selected_id != fid || self.bili_social.fav_tracks.is_empty()
                {
                    self.bili_social.fav_tracks.clear();
                    self.fetch_bili_favorite_tracks(fid);
                }
            }
            UiAction::LoadMoreBiliFavorites => {
                if let (false, Some(page)) =
                    (self.bili_social.fav_loading, self.bili_social.fav_next_page)
                {
                    let fid = self.bili_social.fav_selected_id.clone();
                    self.fetch_bili_favorite_tracks_from(fid, page);
                }
            }
            UiAction::LoadMoreBiliFavDetail => {
                let Some((folder_id, shown, page)) = self.detail_data.as_ref().and_then(|d| {
                    self.bili_fav_detail_next_page(d).map(|p| (d.id.clone(), d.tracks.len(), p))
                }) else {
                    return;
                };
                self.fetch_bili_fav_detail_more(folder_id, shown, page);
            }
            UiAction::RefreshBiliFavorites => {
                self.fetch_bili_favorites_overview();
            }
            UiAction::LtCreateRoom => {
                if self.settings.netease_cookie.trim().is_empty() {
                    self.set_banner("请先在「设置 -> 网易云音乐」登录账号后再开启一起听".to_string(), true);
                    return;
                }
                self.listen_together.busy = true;
                self.listen_together.status_text = "正在创建一起听房间...".to_string();
                let cookie = self.settings.netease_cookie.clone();
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = listen_together::create_room(&cookie).await;
                    let _ = tx.send(AsyncMsg::ListenTogetherCreated(res));
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::LtJoinFromClipboard => {
                let Some(clip) = read_clipboard_unicode_text() else {
                    self.set_banner("剪贴板为空，请先复制好友发来的网易云「一起听」邀请口令或链接".to_string(), true);
                    return;
                };
                if !self.join_listen_together_from_text(&clip) {
                    self.set_banner(
                        "未在剪贴板中识别到一起听邀请口令或房间号（支持 https://163cn.tv/...、完整分享链接或 房间号:邀请者ID）".to_string(),
                        true,
                    );
                }
            }
            UiAction::LtJoinInvite {
                room_id,
                inviter_id,
            } => {
                if self.settings.netease_cookie.trim().is_empty() {
                    self.set_banner("请先在「设置 -> 网易云音乐」登录账号后再加入房间".to_string(), true);
                    return;
                }
                self.listen_together.busy = true;
                self.listen_together.status_text = format!("正在加入房间 {room_id}...");
                let cookie = self.settings.netease_cookie.clone();
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = async {
                        let st = listen_together::accept_invitation(&room_id, inviter_id, &cookie).await?;
                        let tracks = listen_together::fetch_room_playlist(&st.room_id, &cookie)
                            .await
                            .unwrap_or_default();
                        Ok::<_, String>((st, tracks))
                    }
                    .await;
                    let _ = tx.send(AsyncMsg::ListenTogetherJoined(res));
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::LtRefreshStatus => {
                if self.settings.netease_cookie.trim().is_empty() {
                    return;
                }
                let cookie = self.settings.netease_cookie.clone();
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = listen_together::fetch_status(&cookie).await;
                    let _ = tx.send(AsyncMsg::ListenTogetherStatusPolled(res));
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::LtForceResync => {
                if self.settings.netease_cookie.trim().is_empty() {
                    return;
                }
                if !self.listen_together.in_room || self.listen_together.room_id.is_empty() {
                    self.execute_action(UiAction::LtRefreshStatus);
                    return;
                }
                self.listen_together.busy = true;
                self.listen_together.status_text = "正在与对方校准播放进度...".to_string();
                let room_id = self.listen_together.room_id.clone();
                let cookie = self.settings.netease_cookie.clone();
                let snap = native_player::get_playback_state();
                let sid = snap.adam_id.unwrap_or_else(|| "0".to_string());
                let play_st = if snap.status == "Playing" { "PLAY" } else { "PAUSE" };
                let prog_ms = (snap.position_sec.max(0.0) * 1000.0).round() as i64;
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = listen_together::poll_room_sync(
                        &room_id,
                        &sid,
                        play_st,
                        prog_ms,
                        true,
                        true,
                        &cookie,
                    )
                    .await;
                    let _ = tx.send(AsyncMsg::ListenTogetherStatusPolled(res));
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::LtFetchInboxInvites => {
                if self.settings.netease_cookie.trim().is_empty() {
                    return;
                }
                self.listen_together.busy = true;
                let cookie = self.settings.netease_cookie.clone();
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = listen_together::fetch_inbox_invites(&cookie).await;
                    let _ = tx.send(AsyncMsg::ListenTogetherInvitesLoaded(res));
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::LtFetchMutualFriends => {
                if self.settings.netease_cookie.trim().is_empty() || self.settings.netease_uid == 0 {
                    return;
                }
                let uid = self.settings.netease_uid;
                let cookie = self.settings.netease_cookie.clone();
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = listen_together::fetch_mutual_friends(uid, &cookie).await;
                    let _ = tx.send(AsyncMsg::ListenTogetherMutualFriendsLoaded(res));
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::LtInviteFriend {
                friend_uid,
                friend_name,
            } => {
                if self.settings.netease_cookie.trim().is_empty() {
                    self.set_banner("请先在「设置 -> 网易云音乐」登录账号后再邀请好友".to_string(), true);
                    return;
                }
                self.listen_together.busy = true;
                self.listen_together.status_text = format!("正在邀请「{friend_name}」一起听...");
                let in_room = self.listen_together.in_room && !self.listen_together.room_id.is_empty();
                let existing_room_id = self.listen_together.room_id.clone();
                let my_uid = self.listen_together.creator_id.max(self.settings.netease_uid);
                let cur_sid = self.smtc.adam_id.clone();
                let cookie = self.settings.netease_cookie.clone();
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = if in_room {
                        listen_together::send_room_invite_to_friend(
                            friend_uid,
                            &existing_room_id,
                            my_uid,
                            cur_sid.as_deref(),
                            &cookie,
                        )
                        .await
                        .map(|_| None)
                    } else {
                        async {
                            let st = listen_together::create_room(&cookie).await?;
                            let inviter = if st.creator_id != 0 {
                                st.creator_id
                            } else {
                                my_uid
                            };
                            let sent = listen_together::send_room_invite_to_friend(
                                friend_uid,
                                &st.room_id,
                                inviter,
                                cur_sid.as_deref(),
                                &cookie,
                            )
                            .await;
                            if let Err(e) = sent {
                                // The room exists all the same, and its link can be sent by hand.
                                let _ = tx.send(AsyncMsg::ListenTogetherCreated(Ok(st)));
                                return Err(e);
                            }
                            Ok::<_, String>(Some(st))
                        }
                        .await
                    };
                    let _ = tx.send(AsyncMsg::ListenTogetherFriendInvited {
                        friend_uid,
                        friend_name,
                        res,
                    });
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::LtSetModalTab(tab) => {
                self.listen_together.modal_tab = tab;
                self.listen_together.modal_scroll_y = 0.0;
                self.listen_together.modal_scroll_target_y = 0.0;
                self.listen_together.modal_scroll_vel_y = 0.0;
                if tab == 1 && self.listen_together.inbox_invites.is_empty() {
                    self.execute_action(UiAction::LtFetchInboxInvites);
                } else if tab == 0 && self.listen_together.mutual_friends.is_empty() {
                    self.execute_action(UiAction::LtFetchMutualFriends);
                }
            }
            UiAction::LtCopyShareUrl => {
                if !self.listen_together.room_id.is_empty() {
                    let url = listen_together::build_share_url(
                        &self.listen_together.room_id,
                        self.listen_together.creator_id.max(self.settings.netease_uid),
                        self.smtc.adam_id.as_deref(),
                    );
                    self.listen_together.share_url = url.clone();
                    if write_clipboard_unicode_text(&url) {
                        self.set_banner("已复制一起听邀请链接，发给好友用网易云打开即可加入".to_string(), false);
                    } else {
                        self.set_banner("复制失败，请重试".to_string(), true);
                    }
                }
            }
            UiAction::LtSyncRoomPlaylist => {
                if !self.listen_together.in_room || self.settings.netease_cookie.trim().is_empty() {
                    return;
                }
                self.listen_together.busy = true;
                self.listen_together.list_requested_at = Some(Instant::now());
                let room_id = self.listen_together.room_id.clone();
                let cookie = self.settings.netease_cookie.clone();
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = listen_together::fetch_room_playlist(&room_id, &cookie).await;
                    let _ = tx.send(AsyncMsg::ListenTogetherPlaylistLoaded(res));
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::LtPlayRoomTrack(idx) => {
                let tracks = self.listen_together.room_tracks.clone();
                if idx < tracks.len() {
                    self.play_tracks_async(tracks, idx);
                }
            }
            UiAction::LtEndOrLeaveRoom => {
                let room_id = self.listen_together.room_id.clone();
                let cookie = self.settings.netease_cookie.clone();
                self.stop_listen_together_poller();
                if room_id.is_empty() || cookie.trim().is_empty() {
                    self.listen_together.in_room = false;
                    self.listen_together.room_id.clear();
                    self.listen_together.users.clear();
                    self.listen_together.room_tracks.clear();
                    return;
                }
                self.listen_together.busy = true;
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let mut res = listen_together::end_room(&room_id, &cookie).await;
                    for _ in 0..2 {
                        if res.is_ok() {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        res = listen_together::end_room(&room_id, &cookie).await;
                    }
                    let _ = tx.send(AsyncMsg::ListenTogetherEnded(res));
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::ImportLocalLyricsFromMenu => {
                self.context_menu = None;
                self.spawn_pick_local_lyrics_dialog();
            }
            UiAction::RematchLocalTrackCover(tr) => {
                self.context_menu = None;
                self.enriched_adam_ids.remove(&format!("local_cover:{}", tr.id));
                self.local_viewport_cover_enqueued.remove(&tr.id);
                let title = tr.name.clone();
                if self.wake_hwnd == 0 {
                    local_media::clear_cover_cache_for_track(
                        &tr.name,
                        &tr.artist_name,
                        &tr.album_name,
                        Some(&tr.id),
                    );
                    self.set_banner(format!("将重新匹配《{title}》的封面"), false);
                } else {
                    self.set_banner(format!("正在匹配《{title}》的封面…"), false);
                    let tid = tr.id.clone();
                    let tt = tr.name.clone();
                    let ar = tr.artist_name.clone();
                    let al = tr.album_name.clone();
                    let dur = tr.duration_sec;
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let url = local_media::force_rematch_online_cover_for_local_track(
                            &tid, &tt, &ar, &al, dur,
                        )
                        .await;
                        let _ = tx.send(AsyncMsg::LocalTrackCoverRematched {
                            track_id: tid,
                            artwork_url: url,
                            title: tt,
                        });
                        Self::post_ui_wake(hwnd);
                    });
                }
            }
            UiAction::RematchAllLocalCovers => {
                self.context_menu = None;
                self.local_viewport_cover_pending.clear();
                self.local_viewport_cover_enqueued.clear();
                self.local_viewport_cover_inflight = false;
                let missing: Vec<AgentTrackInput> = self
                    .local_songs
                    .iter()
                    .filter(|t| t.artwork_url.is_none())
                    .cloned()
                    .collect();
                if missing.is_empty() {
                    self.set_banner("所有歌曲都有封面".to_string(), false);
                } else if self.wake_hwnd == 0 {
                    local_media::clear_negative_cover_cache();
                    self.set_banner("将重新匹配缺失的封面".to_string(), false);
                } else {
                    self.local_cover_match_running = true;
                    self.set_banner(
                        format!("正在匹配 {} 首歌曲的封面…", missing.len()),
                        false,
                    );
                    let tx = self.tx.clone();
                    let tx_done = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        local_media::clear_negative_cover_cache();
                        let total = local_media::match_online_covers_for_tracks_streaming(
                            &missing,
                            160,
                            move |batch| {
                                if !batch.is_empty() {
                                    let _ = tx.send(AsyncMsg::LocalCoversMatched(batch));
                                    Self::post_ui_wake(hwnd);
                                }
                            },
                        )
                        .await;
                        let _ = tx_done.send(AsyncMsg::LocalCoversBatchRematchFinished {
                            matched_count: total.len(),
                        });
                        Self::post_ui_wake(hwnd);
                    });
                }
            }
            UiAction::RematchCurrentLyrics => {
                self.context_menu = None;
                if self.smtc.title.trim().is_empty() {
                    self.set_banner("未在播放".to_string(), true);
                } else {
                    lyrics::invalidate_lyrics_cache_for_track(
                        self.smtc.adam_id.as_deref(),
                        &self.smtc.title,
                        &self.smtc.artist,
                    );
                    self.set_lyrics_offset(0.0);
                    self.attach_current_lyrics(None);
                    self.lyrics_view.invalidate_layout_cache();
                    let key = lyrics::make_lyrics_cache_key(
                        self.smtc.adam_id.as_deref(),
                        &self.smtc.title,
                        &self.smtc.artist,
                    );
                    self.current_lyrics_key = key.clone();
                    self.dispatch_lyrics_fetch(
                        key,
                        self.smtc.adam_id.clone(),
                        self.smtc.title.clone(),
                        self.smtc.artist.clone(),
                        self.smtc.album.clone(),
                        self.smtc.duration_sec,
                        true,
                    );
                    self.set_banner("正在匹配歌词…".to_string(), false);
                }
            }
            UiAction::RematchLocalTrackLyrics(tr) => {
                self.context_menu = None;
                lyrics::invalidate_lyrics_cache_for_track(Some(&tr.id), &tr.name, &tr.artist_name);
                let is_playing_this = self
                    .smtc
                    .adam_id
                    .as_deref()
                    .is_some_and(|aid| aid == tr.id);
                if is_playing_this {
                    self.set_lyrics_offset(0.0);
                    self.attach_current_lyrics(None);
                    self.lyrics_view.invalidate_layout_cache();
                    let key = lyrics::make_lyrics_cache_key(
                        Some(&tr.id),
                        &tr.name,
                        &tr.artist_name,
                    );
                    self.current_lyrics_key = key.clone();
                    self.dispatch_lyrics_fetch(
                        key,
                        Some(tr.id.clone()),
                        tr.name.clone(),
                        tr.artist_name.clone(),
                        tr.album_name.clone(),
                        if self.smtc.duration_sec > 1.0 {
                            self.smtc.duration_sec
                        } else {
                            tr.duration_sec
                        },
                        true,
                    );
                    self.set_banner("正在匹配歌词…".to_string(), false);
                } else {
                    self.set_banner(
                        format!("将在下次播放《{}》时重新匹配歌词", tr.name),
                        false,
                    );
                }
            }
            UiAction::WriteLocalTrackTags(tr) => {
                self.context_menu = None;
                let resolved_path = local_media::find_local_track_path(&tr.id).or_else(|| {
                    tr.id
                        .strip_prefix("local:")
                        .filter(|p| !p.contains("#cue:"))
                        .map(std::path::PathBuf::from)
                });
                let Some(audio_path) = resolved_path.filter(|p| p.is_file()) else {
                    self.set_banner(format!("未找到《{}》对应的本地音频文件", tr.name), true);
                    return;
                };
                let title = tr.name.clone();
                if self.wake_hwnd == 0 {
                    self.set_banner(format!("将为《{title}》写入音频标签"), false);
                    return;
                }
                let tag_cfg = self.current_download_tag_config();
                let export_lrc = tag_cfg.export_lrc;
                let lyrics_pref = tag_cfg.lyrics_pref;
                let storefront = tag_cfg.storefront.clone();
                let user_token = tag_cfg.user_token.clone();
                self.set_banner(format!("正在为《{title}》补全并写入音频标签…"), false);
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let cover_fut = async {
                        let initial_url = tr.artwork_url.clone().filter(|u| {
                            u.starts_with("http://") || u.starts_with("https://")
                        });
                        let url_opt = if initial_url.is_some() {
                            initial_url
                        } else {
                            local_media::match_online_cover_for_local_track(
                                &tr.id,
                                &tr.name,
                                &tr.artist_name,
                                &tr.album_name,
                                tr.duration_sec,
                            )
                            .await
                        };
                        crate::audio_tags::fetch_artwork_bytes(url_opt.as_deref()).await
                    };
                    let lyrics_fut = async {
                        if tr.name.trim().is_empty() {
                            return None;
                        }
                        let parsed = tokio::time::timeout(
                            std::time::Duration::from_secs(8),
                            lyrics::fetch_lyrics_with_pref(
                                lyrics_pref,
                                Some(tr.id.clone()),
                                tr.name.clone(),
                                tr.artist_name.clone(),
                                tr.album_name.clone(),
                                tr.duration_sec,
                                storefront,
                                user_token,
                                false,
                            ),
                        )
                        .await
                        .ok()??;
                        let lrc = parsed.to_lrc_string(true);
                        if lrc.trim().is_empty() {
                            None
                        } else {
                            Some(lrc)
                        }
                    };
                    let (cover_opt, lyrics_opt) = tokio::join!(cover_fut, lyrics_fut);
                    let (cover_bytes, cover_mime) = match cover_opt {
                        Some((b, m)) => (Some(b), Some(m.to_string())),
                        None => (None, None),
                    };
                    let meta = crate::audio_tags::AudioTagMetadata {
                        title: Some(tr.name.clone()),
                        artist: Some(tr.artist_name.clone()),
                        album: Some(tr.album_name.clone()),
                        album_artist: Some(tr.artist_name.clone()),
                        lyrics: lyrics_opt.clone(),
                        cover_bytes,
                        cover_mime,
                        ..Default::default()
                    };
                    let path_for_write = audio_path.clone();
                    let outcome = tokio::task::spawn_blocking(move || {
                        let mut out = crate::audio_tags::write_audio_tags_atomic(
                            &path_for_write,
                            &meta,
                            &crate::audio_tags::TagWriteOptions {
                                preserve_existing: true,
                            },
                        )?;
                        // Lyrics the user already keeps beside the song stay theirs.
                        if export_lrc && !path_for_write.with_extension("lrc").exists() {
                            if let Some(ref lrc_text) = lyrics_opt {
                                match crate::audio_tags::write_sidecar_lrc(
                                    &path_for_write,
                                    lrc_text,
                                ) {
                                    Ok(lrc_path) => out.wrote_lrc_path = Some(lrc_path),
                                    Err(e) => crate::logger::warn(
                                        "TAGS",
                                        &format!("sidecar .lrc export skipped: {e}"),
                                    ),
                                }
                            }
                        }
                        Ok(out)
                    })
                    .await
                    .map_err(|e| format!("标签写入任务异常: {e}"))
                    .and_then(|r| r);
                    let _ = tx.send(AsyncMsg::LocalTrackTagsWritten {
                        track_id: tr.id,
                        title: tr.name,
                        outcome,
                    });
                    Self::post_ui_wake(hwnd);
                });
            }
            UiAction::OpenMetadataEditor(tr) => {
                self.open_metadata_editor_for_track(&tr);
            }
            UiAction::CloseMetadataEditor => {
                self.close_metadata_editor();
            }
            UiAction::MetadataEditorPickCover => {
                self.metadata_editor_pick_cover();
            }
            UiAction::MetadataEditorToggleRematch => {
                if let Some(m) = self.metadata_editor.as_mut() {
                    if !m.saving {
                        m.rematch_after_save = !m.rematch_after_save;
                    }
                }
            }
            UiAction::MetadataEditorSave => {
                self.submit_metadata_editor_save();
            }
            UiAction::FocusMetadataField(idx) => {
                self.metadata_editor_focus_field(idx);
            }
            UiAction::TogglePodcastSubscription(show) => {
                match crate::podcasts_api::toggle_podcast_subscription(*show) {
                    Ok((subscribed, _)) => {
                        let cid = self
                            .detail_data
                            .as_ref()
                            .filter(|d| d.kind == "podcast-show")
                            .map(|d| d.id.clone());
                        if cid.is_some() {
                            self.detail_is_subscribed = Some(subscribed);
                        }
                        if self.settings.playback_backend == PlaybackBackend::ApplePodcasts {
                            self.playlist_cache
                                .clear_sidebar_for(PlaybackBackend::ApplePodcasts);
                            self.fetch_sidebar_playlists();
                            self.fetch_home_charts();
                        }
                        self.set_banner(
                            if subscribed {
                                "已订阅播客".to_string()
                            } else {
                                "已取消订阅".to_string()
                            },
                            false,
                        );
                    }
                    Err(err) => {
                        self.set_banner(format!("更新播客订阅失败：{err}"), true);
                    }
                }
            }
            UiAction::ToggleReduceMotion => {
                self.settings.toggle_reduce_motion();
                self.update_viz_subscription();
                self.save_settings();
                self.sync_desktop_lyrics();
            }
            UiAction::ToggleReduceTransparency => {
                let next = if self.surface_style() == UiSurfaceStyle::Solid {
                    UiSurfaceStyle::LiquidGlass
                } else {
                    UiSurfaceStyle::Solid
                };
                self.settings.set_surface_style(next);
                self.save_settings();
            }
            UiAction::ToggleWebAmDolbyBinaural => {
                let next = !self.settings.web_am_dolby_binaural;
                self.settings.web_am_dolby_binaural = next;
                runtime_ctx::set_dolby_binaural_enabled(next);
                runtime_ctx::sync_dolby_output_mode(&self.settings);
                crate::native_player::clear_dolby_status_now();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                if next && self.settings.playback_backend != PlaybackBackend::AppleMusicWeb {
                    self.set_banner(
                        "杜比全景声仅适用于 Apple Music 网页/内置".to_string(),
                        false,
                    );
                } else if next {
                    self.set_banner("杜比全景声已开启，下一首起生效".to_string(), false);
                } else {
                    self.set_banner("杜比全景声已关闭".to_string(), false);
                }
            }
            UiAction::SetDolbyOutputMode(mode) => {
                self.settings.web_am_dolby_speaker_mode = mode == 1;
                self.settings.web_am_dolby_passthrough = mode == 2;
                self.settings.web_am_dolby_headphone_spatial = mode == 3;
                runtime_ctx::sync_dolby_output_mode(&self.settings);
                crate::native_player::clear_dolby_status_now();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                let message = match mode {
                    1 => "已切换为杜比扬声器模式（7.1.4），下一首起生效",
                    2 => "已切换为杜比直通（HDMI），下一首起生效",
                    3 => "已切换为耳机空间音频直通（AirPods / Windows 空间音效），下一首起生效",
                    _ => "已切换为杜比双耳渲染，下一首起生效",
                };
                self.set_banner(message.to_string(), false);
            }
            UiAction::DismissBanner => {
                self.banner_text = None;
                self.banner_hovered = false;
                self.banner_can_expand = false;
                self.banner_hover_last_at = None;
            }
            UiAction::SettingsJumpSection(section) => {
                if self.request_settings_window(Some(section)) {
                    return;
                }
                self.prepare_settings_page(section, None);
                self.settings_nav.open_subpage(
                    section,
                    &mut self.scroll_y,
                    &mut self.scroll_target_y,
                    &mut self.scroll_vel_y,
                    self.settings.reduce_motion,
                );
                self.backdrop_fp.valid = false;
            }
            UiAction::SettingsNavigateRoot => {
                self.plugins_ui.focused_input = None;
                self.plugins_ui.active_slider_drag = None;
                if self.settings_nav.navigate_root(
                    &mut self.scroll_y,
                    &mut self.scroll_target_y,
                    &mut self.scroll_vel_y,
                    self.settings.reduce_motion,
                ) {
                    self.backdrop_fp.valid = false;
                }
            }
            UiAction::OpenSettingsSubpage(section) => {
                self.show_sidebar_footer_popover = false;
                self.context_menu = None;
                self.listen_together.modal_open = false;
                if self.request_settings_window(Some(section)) {
                    return;
                }
                self.prepare_settings_page(section, None);
                if self.route == PageRoute::Settings {
                    self.settings_nav.open_subpage(
                        section,
                        &mut self.scroll_y,
                        &mut self.scroll_target_y,
                        &mut self.scroll_vel_y,
                        self.settings.reduce_motion,
                    );
                } else {
                    self.navigate_to(PageRoute::Settings);
                    self.settings_nav.open_subpage_instant(section);
                    self.scroll_y = 0.0;
                    self.scroll_target_y = 0.0;
                    self.scroll_vel_y = 0.0;
                }
                self.backdrop_fp.valid = false;
            }
            // --- Phase 3 Theme & Lyrics Presets ---
            UiAction::ApplyDefaultThemePack => {
                self.settings.apply_default_theme_pack();
                self.backdrop_fp.valid = false;
                self.settled_home_baseline_valid = false;
                self.plugins_ui.bump_rev();
                self.sync_desktop_lyrics();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_WINDOW_THEME);
                }
                self.set_banner("已恢复默认主题包".to_string(), false);
            }
            UiAction::OpenSettingsDetail(page) => {
                self.show_sidebar_footer_popover = false;
                self.context_menu = None;
                self.listen_together.modal_open = false;
                self.pending_settings_detail = Some(page);
                if self.request_settings_window(Some(page.parent())) {
                    return;
                }
                self.pending_settings_detail = None;
                if self.route != PageRoute::Settings {
                    self.navigate_to(PageRoute::Settings);
                }
                SettingsSurface::reset_focus(self);
                self.prepare_settings_page(page.parent(), Some(page));
                self.settings_nav.open_detail(page, self.scroll_y);
                self.scroll_y = 0.0;
                self.scroll_target_y = 0.0;
                self.scroll_vel_y = 0.0;
                self.backdrop_fp.valid = false;
            }
            UiAction::CloseSettingsDetail => {
                if let Some(scroll) = self.settings_nav.close_detail() {
                    SettingsSurface::reset_focus(self);
                    self.scroll_y = scroll;
                    self.scroll_target_y = scroll;
                    self.scroll_vel_y = 0.0;
                    self.backdrop_fp.valid = false;
                }
            }
            UiAction::AskBefore(action) => {
                if let Some(prompt) = self.settings_confirm_prompt(&action) {
                    self.open_confirm_prompt(prompt);
                } else {
                    self.execute_action(*action);
                }
            }
            UiAction::RefreshSupporters => {
                self.request_supporters_refresh(true);
            }
            UiAction::ImportThemePackFile => {
                if FILE_DIALOG_OPEN
                    .compare_exchange(
                        false,
                        true,
                        std::sync::atomic::Ordering::AcqRel,
                        std::sync::atomic::Ordering::Acquire,
                    )
                    .is_err()
                {
                    return;
                }
                let tx = self.tx.clone();
                let hwnd = self.dialog_owner();
                let wake_hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let picked = tokio::task::spawn_blocking(move || {
                        let res = crate::plugins::theme_and_presets::pick_open_theme_pack_dialog(hwnd);
                        restore_foreground_window_best_effort(hwnd);
                        res
                    })
                    .await
                    .ok()
                    .flatten();
                    FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
                    let Some(path) = picked else {
                        return;
                    };
                    let loaded = tokio::task::spawn_blocking(move || {
                        crate::plugins::theme_and_presets::load_theme_pack_from_file(&path)
                            .map(|pack| (pack, path))
                    })
                    .await
                    .map_err(|e| format!("读取主题包任务异常: {e}"))
                    .and_then(|r| r);
                    let _ = tx.send(AsyncMsg::ThemePackImported(loaded));
                    Self::post_ui_wake(wake_hwnd);
                });
            }
            UiAction::ExportThemePackFile => {
                if FILE_DIALOG_OPEN
                    .compare_exchange(
                        false,
                        true,
                        std::sync::atomic::Ordering::AcqRel,
                        std::sync::atomic::Ordering::Acquire,
                    )
                    .is_err()
                {
                    return;
                }
                let meta = crate::plugins::theme_and_presets::ThemePackMeta {
                    id: self
                        .settings
                        .active_theme_pack_id
                        .clone()
                        .unwrap_or_else(|| "local.custom-theme".to_string()),
                    name: self
                        .settings
                        .active_theme_pack_name
                        .clone()
                        .unwrap_or_else(|| "自定义主题".to_string()),
                    ..Default::default()
                };
                let pack = self.settings.export_theme_pack_v2(meta);
                let tx = self.tx.clone();
                let hwnd = self.dialog_owner();
                let wake_hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let picked = tokio::task::spawn_blocking(move || {
                        let res = crate::plugins::theme_and_presets::pick_save_theme_pack_dialog(
                            hwnd,
                            "custom-theme.amtheme.json",
                        );
                        restore_foreground_window_best_effort(hwnd);
                        res
                    })
                    .await
                    .ok()
                    .flatten();
                    FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
                    let Some(raw_path) = picked else {
                        return;
                    };
                    let out_path =
                        crate::plugins::theme_and_presets::ensure_suffix(raw_path, ".amtheme.json");
                    let saved = tokio::task::spawn_blocking(move || {
                        crate::plugins::theme_and_presets::save_theme_pack_to_file(&out_path, &pack)
                            .map(|()| out_path)
                    })
                    .await
                    .map_err(|e| format!("导出主题包任务异常: {e}"))
                    .and_then(|r| r);
                    let _ = tx.send(AsyncMsg::ThemePackExported(saved));
                    Self::post_ui_wake(wake_hwnd);
                });
            }
            UiAction::ApplyDiscoveredThemePlugin(id) => {
                let Some(summary) = self.plugins_ui.plugins.iter().find(|p| p.id == id).cloned()
                else {
                    self.set_banner(format!("未找到主题包插件：{id}"), true);
                    return;
                };
                match crate::plugins::theme_and_presets::load_theme_pack_from_plugin(&summary) {
                    Ok(mut pack) => {
                        pack.id = summary.id;
                        self.apply_loaded_theme_pack(&pack);
                    }
                    Err(e) => self.set_banner(format!("加载主题包失败：{e}"), true),
                }
            }
            UiAction::ImportLyricsPresetFile => {
                if FILE_DIALOG_OPEN
                    .compare_exchange(
                        false,
                        true,
                        std::sync::atomic::Ordering::AcqRel,
                        std::sync::atomic::Ordering::Acquire,
                    )
                    .is_err()
                {
                    return;
                }
                let tx = self.tx.clone();
                let hwnd = self.dialog_owner();
                let wake_hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let picked = tokio::task::spawn_blocking(move || {
                        let res =
                            crate::plugins::theme_and_presets::pick_open_lyrics_preset_dialog(hwnd);
                        restore_foreground_window_best_effort(hwnd);
                        res
                    })
                    .await
                    .ok()
                    .flatten();
                    FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
                    let Some(path) = picked else {
                        return;
                    };
                    let loaded = tokio::task::spawn_blocking(move || {
                        crate::plugins::theme_and_presets::load_lyrics_preset_from_file(&path)
                            .map(|preset| (preset, path))
                    })
                    .await
                    .map_err(|e| format!("读取歌词预设任务异常: {e}"))
                    .and_then(|r| r);
                    let _ = tx.send(AsyncMsg::LyricsPresetImported(loaded));
                    Self::post_ui_wake(wake_hwnd);
                });
            }
            UiAction::ExportLyricsPresetFile => {
                if FILE_DIALOG_OPEN
                    .compare_exchange(
                        false,
                        true,
                        std::sync::atomic::Ordering::AcqRel,
                        std::sync::atomic::Ordering::Acquire,
                    )
                    .is_err()
                {
                    return;
                }
                let preset = self.settings.export_lyrics_preset(
                    crate::plugins::theme_and_presets::LyricsPresetMeta::default(),
                );
                let tx = self.tx.clone();
                let hwnd = self.dialog_owner();
                let wake_hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let picked = tokio::task::spawn_blocking(move || {
                        let res = crate::plugins::theme_and_presets::pick_save_lyrics_preset_dialog(
                            hwnd,
                            "custom-lyrics.amlyrics.json",
                        );
                        restore_foreground_window_best_effort(hwnd);
                        res
                    })
                    .await
                    .ok()
                    .flatten();
                    FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
                    let Some(raw_path) = picked else {
                        return;
                    };
                    let out_path = crate::plugins::theme_and_presets::ensure_suffix(
                        raw_path,
                        ".amlyrics.json",
                    );
                    let saved = tokio::task::spawn_blocking(move || {
                        crate::plugins::theme_and_presets::save_lyrics_preset_to_file(
                            &out_path, &preset,
                        )
                        .map(|()| out_path)
                    })
                    .await
                    .map_err(|e| format!("导出歌词预设任务异常: {e}"))
                    .and_then(|r| r);
                    let _ = tx.send(AsyncMsg::LyricsPresetExported(saved));
                    Self::post_ui_wake(wake_hwnd);
                });
            }
            UiAction::ApplyDiscoveredLyricsPlugin(id) => {
                let Some(summary) = self.plugins_ui.plugins.iter().find(|p| p.id == id).cloned()
                else {
                    crate::logger::warn("lyrics", &format!("preset plugin not found: {id}"));
                    self.set_banner("未找到歌词预设".to_string(), true);
                    return;
                };
                match crate::plugins::theme_and_presets::load_lyrics_preset_from_plugin(&summary) {
                    Ok((preset, preset_dir)) => {
                        self.apply_loaded_lyrics_preset(&preset, Some(&preset_dir), None);
                    }
                    Err(e) => self.set_banner(format!("无法应用歌词预设：{e}"), true),
                }
            }
            UiAction::SetLyricsViewEngine(engine) => {
                use crate::plugins::lyrics_canvas::{invalidate_engine_list_cache, LyricsViewEngine};
                let changed = self.settings.lyrics_view_engine != engine;
                if matches!(engine, LyricsViewEngine::Builtin | LyricsViewEngine::WebView { .. }) {
                    self.lyrics_canvas_host.unload_active();
                    self.lyrics_canvas_host.release_gpu_resources();
                } else if changed {
                    self.lyrics_canvas_host.reset_scroll();
                }
                if !matches!(engine, LyricsViewEngine::WebView { .. }) || changed {
                    self.lyrics_webview_host.unmount();
                    self.webview_fallback_notified = None;
                    self.webview_last_track_key.clear();
                    self.webview_last_lyrics_key.clear();
                    self.webview_last_theme_fp = 0;
                    self.webview_last_clock_push = None;
                    self.webview_last_audio_push = None;
                }
                self.settings.lyrics_view_engine = engine.clone();
                invalidate_engine_list_cache();
                self.plugins_ui.bump_rev();
                self.backdrop_fp.valid = false;
                self.lyrics_view.invalidate_layout_cache();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                let safe_mode = self
                    .plugins_ui
                    .effective_safe_mode()
                    .bypass_third_party_plugins;
                if safe_mode && !engine.is_builtin() {
                    self.set_banner(
                        "安全模式下使用内置原生，设置已保存".to_string(),
                        false,
                    );
                }
            }
        }
    }

    pub(in crate::app_ui) fn apply_loaded_theme_pack(
        &mut self,
        pack: &crate::plugins::theme_and_presets::AmThemePackV2,
    ) {
        match self.settings.apply_theme_pack_v2(pack) {
            Ok(hints) => {
                self.backdrop_fp.valid = false;
                self.settled_home_baseline_valid = false;
                self.plugins_ui.bump_rev();
                self.sync_desktop_lyrics();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                    Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_WINDOW_THEME);
                }
                if hints.is_empty() {
                    self.set_banner(format!("已应用主题包「{}」", pack.name), false);
                } else {
                    self.set_banner(
                        format!(
                            "已应用主题包「{}」（{} 项对比度提示，已保留作者原色）",
                            pack.name,
                            hints.len()
                        ),
                        false,
                    );
                }
            }
            Err(e) => self.set_banner(format!("应用主题包失败：{e}"), true),
        }
    }

    pub(in crate::app_ui) fn apply_loaded_lyrics_preset(
        &mut self,
        preset: &crate::plugins::theme_and_presets::AmLyricsPreset,
        preset_dir: Option<&std::path::Path>,
        renderer: Option<&mut D2DRenderer>,
    ) {
        match self.settings.apply_lyrics_preset(preset, preset_dir) {
            Ok(outcome) => {
                self.lyrics_view.immersive_mode = self.settings.lyrics_immersive_mode;
                self.lyrics_view.left_enlarged = self.settings.lyrics_left_enlarged;
                self.lyrics_view.center_axis = self.settings.lyrics_center_axis;
                self.lyrics_view.cjk_wave_shear = self.settings.lyrics_cjk_wave_shear;
                self.lyrics_view.latin_long_word_float = self.settings.lyrics_latin_long_word_float;
                self.lyrics_view.latin_letter_spacing = self.settings.lyrics_latin_letter_spacing;
                self.lyrics_view.lift_distance = self.settings.lyrics_lift_distance;
                self.lyrics_view.tagged_emphasis_fx = self.settings.lyrics_tagged_emphasis_fx;
                self.lyrics_view.auto_emphasis_fx = self.settings.lyrics_auto_emphasis_fx;
                self.lyrics_view.animator.lift_distance_scale =
                    self.settings.lyrics_lift_distance.scale();
                self.lyrics_view.animator.latin_by_word = self.settings.lyrics_latin_by_word;
                self.lyrics_view.auto_hide_trad_zh_translation =
                    self.settings.lyrics_auto_hide_trad_zh_translation;
                self.lyrics_view.show_translation = self.settings.lyrics_show_translation;
                if let Some(r) = renderer {
                    let _ = r.set_lyrics_font_style(&self.settings.lyrics_font_style);
                }
                self.lyrics_view.invalidate_layout_cache();
                self.backdrop_fp.valid = false;
                self.settled_home_baseline_valid = false;
                self.sync_desktop_lyrics();
                if self.wake_hwnd != 0 {
                    self.save_settings();
                }
                match outcome.main_font {
                    crate::plugins::theme_and_presets::FontResolution::Fallback { reason } => {
                        self.set_banner(
                            format!(
                                "已应用“{}”，部分字体使用默认：{reason}",
                                preset.name
                            ),
                            false,
                        );
                    }
                    _ => {
                        self.set_banner(format!("已应用“{}”", preset.name), false);
                    }
                }
            }
            Err(e) => self.set_banner(format!("无法应用歌词预设：{e}"), true),
        }
    }

    pub(crate) fn dialog_owner(&self) -> usize {
        if self.settings_window_view && self.settings_hwnd != 0 {
            self.settings_hwnd
        } else {
            self.wake_hwnd
        }
    }
}

#[cfg(test)]
mod visual_render_tier_action_tests {
    use super::*;

    #[test]
    fn set_visual_render_tier_action_updates_settings_and_marks_ui_dirty() {
        let mut ui = AppUi::new(0);
        assert_eq!(ui.settings.visual_render_tier, VisualRenderTier::Eco);

        // Switching to Lossless updates setting and clears settled/backdrop caches.
        ui.settled_home_baseline_valid = true;
        ui.backdrop_fp.valid = true;
        ui.execute_action(UiAction::SetVisualRenderTier(VisualRenderTier::Lossless));
        assert_eq!(ui.settings.visual_render_tier, VisualRenderTier::Lossless);
        assert!(!ui.settled_home_baseline_valid);
        assert!(!ui.backdrop_fp.valid);

        // Re-selecting same tier is a no-op (keeps caches intact).
        ui.settled_home_baseline_valid = true;
        ui.backdrop_fp.valid = true;
        ui.execute_action(UiAction::SetVisualRenderTier(VisualRenderTier::Lossless));
        assert!(ui.settled_home_baseline_valid);
        assert!(ui.backdrop_fp.valid);

        // Switching to Balanced and back to Eco updates setting cleanly.
        ui.execute_action(UiAction::SetVisualRenderTier(VisualRenderTier::Balanced));
        assert_eq!(ui.settings.visual_render_tier, VisualRenderTier::Balanced);
        assert!(!ui.settled_home_baseline_valid);
        assert!(!ui.backdrop_fp.valid);

        ui.execute_action(UiAction::SetVisualRenderTier(VisualRenderTier::Eco));
        assert_eq!(ui.settings.visual_render_tier, VisualRenderTier::Eco);
    }

    #[test]
    fn toggle_lyrics_emphasis_fx_and_am_native_guide_actions_update_state() {
        let mut ui = AppUi::new(0);
        assert_eq!(
            ui.settings.lyrics_tagged_emphasis_fx,
            LyricsEmphasisEffectConfig::all_on()
        );
        assert_eq!(
            ui.settings.lyrics_auto_emphasis_fx,
            LyricsEmphasisEffectConfig::glow_only()
        );
        assert!(!ui.am_native_guide_expanded);

        // Toggle tagged scale off, auto scale on, auto float_lift on, auto glow off
        ui.execute_action(UiAction::ToggleLyricsEmphasisFx {
            auto_detected: false,
            effect: 1,
        });
        assert!(ui.settings.lyrics_tagged_emphasis_fx.glow);
        assert!(!ui.settings.lyrics_tagged_emphasis_fx.scale);
        assert!(ui.settings.lyrics_tagged_emphasis_fx.float_lift);
        assert_eq!(
            ui.lyrics_view.tagged_emphasis_fx,
            ui.settings.lyrics_tagged_emphasis_fx
        );

        ui.execute_action(UiAction::ToggleLyricsEmphasisFx {
            auto_detected: true,
            effect: 1,
        });
        ui.execute_action(UiAction::ToggleLyricsEmphasisFx {
            auto_detected: true,
            effect: 2,
        });
        ui.execute_action(UiAction::ToggleLyricsEmphasisFx {
            auto_detected: true,
            effect: 0,
        });
        assert!(!ui.settings.lyrics_auto_emphasis_fx.glow);
        assert!(ui.settings.lyrics_auto_emphasis_fx.scale);
        assert!(ui.settings.lyrics_auto_emphasis_fx.float_lift);
        assert_eq!(
            ui.lyrics_view.auto_emphasis_fx,
            ui.settings.lyrics_auto_emphasis_fx
        );

        // Toggle AM Native setup guide expanded/collapsed
        ui.settled_home_baseline_valid = true;
        ui.backdrop_fp.valid = true;
        ui.execute_action(UiAction::ToggleAmNativeGuideExpanded);
        assert!(ui.am_native_guide_expanded);
        assert!(!ui.settled_home_baseline_valid);
        assert!(!ui.backdrop_fp.valid);

        ui.execute_action(UiAction::ToggleAmNativeGuideExpanded);
        assert!(!ui.am_native_guide_expanded);
    }
}
