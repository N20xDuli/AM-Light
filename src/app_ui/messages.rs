use super::*;

#[inline]
pub(crate) fn is_local_lyrics_cache_key(key: &str) -> bool {
    key.starts_with("id:local:")
        || key.starts_with("id:webdav:")
        || key.starts_with("id:subsonic:")
}

/// Decides whether arriving/corrected decoded audio duration should trigger a cache-bypassing
/// lyrics refetch. Allows local tracks carrying line-only offline fallbacks (`本地 LRC` /
/// `本地内嵌歌词` / `本地纯文本歌词`) or stale duration-unknown fetches to re-match strictly once
/// real decoded duration arrives, while preserving ID-verified Apple/AMLL lyrics, local
/// syllable-synced files (`.yrc`/`.ttml`), and explicit manual user imports.
pub(crate) fn should_refetch_lyrics_on_duration_update(
    key: &str,
    adam_id: Option<&str>,
    fetched_dur: f64,
    live_dur: f64,
    current_lyrics: Option<&lyrics::ParsedLyrics>,
    is_manual_override: bool,
) -> bool {
    if !live_dur.is_finite() || live_dur <= 5.0 || is_manual_override {
        return false;
    }
    let dur_changed_materially = fetched_dur <= 1.0
        || (is_local_lyrics_cache_key(key) && (live_dur - fetched_dur).abs() > 2.0);
    if !dur_changed_materially {
        return false;
    }
    let is_id_verified_ttml = key.starts_with("id:")
        && adam_id.is_some_and(|a| !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()))
        && current_lyrics.is_some_and(|l| {
            l.source_name.starts_with("Apple Music") || l.source_name.starts_with("AMLL")
        });
    let is_local_syllable =
        current_lyrics.is_some_and(|l| l.source_name.contains("本地") && l.is_syllable_synced);
    !is_id_verified_ttml && !is_local_syllable
}

impl AppUi {
    fn apply_sidebar_playlists_loaded(
        &mut self,
        backend: PlaybackBackend,
        epoch: u64,
        pls: Vec<MediaCardItem>,
        manual: bool,
    ) {
        if epoch != self.sidebar_epoch || backend != self.settings.playback_backend {
            return;
        }
        self.sidebar_playlists_refreshing = false;
        if !self.has_sidebar_playlist_credentials(backend) {
            self.sidebar_refresh_anim.reset();
            return;
        }
        let filtered: Vec<MediaCardItem> = pls
            .into_iter()
            .filter(|c| is_sidebar_playlist_kind_for_backend(&c.kind, backend))
            .collect();
        self.playlist_cache
            .upsert_sidebar_for(backend, &filtered, current_unix_sec());
        self.save_playlist_cache_async();
        self.lib_cards
            .insert("playlists".to_string(), filtered.clone());
        self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
        self.lib_route_fetched_at.insert(
            Self::lib_route_cache_key(backend, "playlists"),
            Instant::now(),
        );
        self.sidebar_playlists = filtered;
        if !self.search_query.trim().is_empty() {
            self.refresh_local_search_matches();
        }
        if manual {
            self.sidebar_refresh_anim
                .mark_completed(self.settings.reduce_motion);
            if let PageRoute::ContainerDetail {
                kind,
                id,
                title_hint,
            } = self.route.clone()
            {
                let is_playlist_detail = is_sidebar_playlist_kind_for_backend(&kind, backend)
                    && (kind.contains("playlist")
                        || matches!(
                            kind.as_str(),
                            "bili-fav" | "bili-toview" | "bili-history" | "bili-season" | "bili-series"
                        ))
                    && kind != "am-virtual-playlist"
                    && !am_import::is_virtual_playlist_id(&id);
                if is_playlist_detail {
                    self.detail_refresh_target_id = Some(id.clone());
                    self.detail_refresh_anim.start_spinning();
                    self.invalidate_container_detail_cache(backend, &kind, &id);
                    self.fetch_container_detail_ex(kind, id, title_hint, true);
                }
            }
        }
    }

    pub fn drain_messages(&mut self, renderer: &mut D2DRenderer) -> bool {
        let mut changed = false;

        let playing_be = self.effective_playing_backend();

        // Same-frame (<4ms) direct pull whenever AMPLibraryAgent emits a state/track/duration callback
        // STRICTLY gated on the active playing engine being `AppleMusicNative`!
        let cur_agent_seq = am_agent::state_seq();
        if cur_agent_seq != self.last_agent_seq {
            self.last_agent_seq = cur_agent_seq;
            if playing_be == PlaybackBackend::AppleMusicNative {
                let shown = self.steady_playback();
                let st = am_agent::get_playback_state();
                self.on_playback_state_changed(st);
                changed |= shown.is_none() || shown != self.steady_playback();
            }
        }
        if playing_be == PlaybackBackend::AppleMusicNative {
            let pending_mismatches = am_agent::take_pending_playback_mismatches();
            if self.ingest_playback_mismatches(pending_mismatches) {
                changed = true;
            }
        }
        let cur_ex_rev = crate::am_exclusive::state_rev();
        if cur_ex_rev != self.last_am_exclusive_rev {
            self.last_am_exclusive_rev = cur_ex_rev;
            let next_ex = crate::am_exclusive::status_snapshot();
            if next_ex != self.am_exclusive_status {
                self.am_exclusive_status = next_ex;
                changed = true;
            }
        }

        if self.sync_custom_download_tasks() {
            changed = true;
        }
        // Same-frame (<4ms) direct pull whenever native MF+WASAPI stream player emits updates
        // (works across NetEase, QQ Music, Local/NAS, Bilibili, and AM pending staged playback!)
        let cur_native_seq = native_player::state_seq();
        if cur_native_seq != self.last_native_seq {
            self.last_native_seq = cur_native_seq;
            if playing_be.uses_native_stream_player() && native_player::is_active() {
                let shown = self.steady_playback();
                let st = native_player::get_playback_state();
                self.on_playback_state_changed(st);
                changed |= shown.is_none() || shown != self.steady_playback();
            }
        }
        if let Some(fault) = native_player::take_last_fault() {
            self.on_native_playback_fault(fault);
            changed = true;
        }
        if let Some(notice) = native_player::take_output_notice() {
            self.set_banner(notice.to_string(), false);
            changed = true;
        }
        self.step_hidden_bili_video();
        self.save_queue_if_due();
        if self.netease_personal_fm_active {
            self.maybe_refill_netease_personal_fm();
        }

        // Same-frame (<4ms) direct pull whenever Spotify audio micro-host emits playback events
        let cur_spotify_seq = spotify_player::state_seq();
        if cur_spotify_seq != self.last_spotify_seq {
            self.last_spotify_seq = cur_spotify_seq;
            if playing_be == PlaybackBackend::Spotify && spotify_player::is_active() {
                let shown = self.steady_playback();
                let st = spotify_player::get_playback_state();
                self.on_playback_state_changed(st);
                changed |= shown.is_none() || shown != self.steady_playback();
            }
        }

        // Sync live Spotify engine status & passively captured Bearer/DPAPI sessions immediately
        if let Some(st) = spotify_player::take_status_if_changed() {
            let became_logged_in = st.logged_in && !self.spotify_status.logged_in;
            let new_err = st
                .last_error
                .as_deref()
                .map(str::trim)
                .filter(|e| !e.is_empty())
                .filter(|e| self.spotify_status.last_error.as_deref().map(str::trim) != Some(*e))
                .map(str::to_string);
            self.spotify_status = st;
            if let Some(err) = new_err {
                if self.effective_playing_backend() == PlaybackBackend::Spotify {
                    self.clear_playback_loading();
                }
                self.set_banner(err, true);
            }
            if became_logged_in && self.wake_hwnd != 0 {
                self.verify_spotify_account_async(self.settings.spotify_token.clone(), false);
                if self.settings.playback_backend == PlaybackBackend::Spotify {
                    self.fetch_sidebar_playlists();
                    self.fetch_home_charts();
                    self.fetch_radio_mixes();
                }
            }
            changed = true;
        }
        if let Some(tok) = spotify_player::take_captured_bearer_token() {
            if self.apply_captured_spotify_token(&tok) {
                changed = true;
            }
        }

        // Immediate non-blocking snapshot pull on WinRT SMTC rollover / media events (only when playing AM Native or ExternalSmtc)
        let cur_smtc_seq = smtc::smtc_event_seq();
        if cur_smtc_seq != self.last_smtc_event_seq {
            let allow_smtc_pull = matches!(
                playing_be,
                PlaybackBackend::AppleMusicNative | PlaybackBackend::ExternalSmtc
            );
            let agent_active_now =
                playing_be == PlaybackBackend::AppleMusicNative && am_agent::is_agent_active();
            if !allow_smtc_pull || self.wake_hwnd == 0 || agent_active_now {
                self.last_smtc_event_seq = cur_smtc_seq;
            } else if !self
                .smtc_event_pull_in_flight
                .swap(true, std::sync::atomic::Ordering::AcqRel)
            {
                self.last_smtc_event_seq = cur_smtc_seq;
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                let inflight = self.smtc_event_pull_in_flight.clone();
                self.rt.spawn(async move {
                    let snap = tokio::task::spawn_blocking(unified_playback_snapshot)
                        .await
                        .unwrap_or_default();
                    inflight.store(false, std::sync::atomic::Ordering::Release);
                    let _ = tx.send(AsyncMsg::PlaybackUpdated(snap));
                    Self::post_ui_wake(hwnd);
                });
            }
        }

        // Handle incoming Windows SMTC media button / seek commands (Win+A card, keyboard keys, Bluetooth headsets, Lyricify)
        let smtc_cmds = smtc::drain_published_commands();
        if !smtc_cmds.is_empty()
            && self.settings.smtc_publish_enabled
            && playing_be != PlaybackBackend::ExternalSmtc
            && self.smtc.backend_mode != "smtc"
        {
            changed = true;
            for cmd in smtc_cmds {
                match cmd {
                    smtc::SmtcPublishedCommand::Play => {
                        if self.smtc.status != "Playing" {
                            self.control_player("play", None);
                        }
                    }
                    // A headset taken off while the next song loads must keep it from starting.
                    smtc::SmtcPublishedCommand::Pause => {
                        if self.smtc.status == "Playing" || self.playback_loading {
                            self.control_player("pause", None);
                        }
                    }
                    smtc::SmtcPublishedCommand::Stop => {
                        if self.smtc.status == "Playing" || self.playback_loading {
                            self.control_player("pause", None);
                        }
                    }
                    smtc::SmtcPublishedCommand::Next => {
                        self.control_player("next", None);
                    }
                    smtc::SmtcPublishedCommand::Previous => {
                        self.control_player("prev", None);
                    }
                    smtc::SmtcPublishedCommand::SeekSec(sec) => {
                        if sec.is_finite() && self.smtc.duration_sec > 0.5 {
                            let clamped = sec.clamp(0.0, self.smtc.duration_sec);
                            self.smtc.position_sec = clamped;
                            self.control_player("seek", Some(clamped));
                        }
                    }
                    smtc::SmtcPublishedCommand::Shuffle(on) => {
                        if self.shuffle_on != on {
                            self.apply_shuffle_mode(on);
                        }
                    }
                    smtc::SmtcPublishedCommand::Repeat(mode) => {
                        if self.repeat_mode != mode {
                            self.apply_repeat_mode(mode);
                        }
                    }
                }
            }
        }

        let drain_start = Instant::now();
        let mut drain_budget_hit = false;
        while let Ok(msg) = self.rx.try_recv() {
            // The regular position report changes nothing but the progress line.
            let shown = match msg {
                AsyncMsg::PlaybackUpdated(_) => self.steady_playback(),
                _ => None,
            };
            changed |= shown.is_none();
            match msg {
                AsyncMsg::HomeLoaded {
                    epoch,
                    albums,
                    playlists,
                    songs,
                } => {
                    if epoch != runtime_ctx::am_account_epoch() {
                        continue;
                    }
                    if self.settings.playback_backend.is_apple_music() {
                        self.home_albums = albums;
                        self.home_playlists = playlists;
                        self.home_songs = songs;
                        self.home_fallback_rev = self.home_fallback_rev.wrapping_add(1);
                        self.lib_route_fetched_at.insert(
                            Self::lib_route_cache_key(self.settings.playback_backend, "home"),
                            Instant::now(),
                        );
                    }
                }
                AsyncMsg::RadioLoaded { epoch, cards } => {
                    if epoch != runtime_ctx::am_account_epoch() {
                        continue;
                    }
                    if self.settings.playback_backend.is_apple_music() {
                        self.radio_cards = cards;
                        self.radio_cards_rev = self.radio_cards_rev.wrapping_add(1);
                        self.lib_route_fetched_at.insert(
                            Self::lib_route_cache_key(self.settings.playback_backend, "radio"),
                            Instant::now(),
                        );
                    }
                }
                // --- Phase 3 Theme & Lyrics Presets ---
                AsyncMsg::ThemePackImported(res) => match res {
                    Ok((pack, _path)) => self.apply_loaded_theme_pack(&pack),
                    Err(e) => self.set_banner(format!("导入主题包失败：{e}"), true),
                },
                AsyncMsg::ThemePackExported(res) => match res {
                    Ok(path) => {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string());
                        self.set_banner(format!("已导出主题包：{name}"), false);
                    }
                    Err(e) => self.set_banner(format!("导出主题包失败：{e}"), true),
                },
                AsyncMsg::LyricsPresetImported(res) => match res {
                    Ok((preset, path)) => {
                        self.apply_loaded_lyrics_preset(&preset, path.parent(), Some(renderer));
                    }
                    Err(e) => self.set_banner(format!("无法导入歌词预设：{e}"), true),
                },
                AsyncMsg::LyricsPresetExported(res) => match res {
                    Ok(path) => {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string());
                        self.set_banner(format!("已导出歌词预设：{name}"), false);
                    }
                    Err(e) => self.set_banner(format!("无法导出歌词预设：{e}"), true),
                },
                AsyncMsg::HomeShelvesLoaded { epoch, shelves } => {
                    if self.settings.playback_backend.is_apple_music()
                        && epoch == runtime_ctx::am_account_epoch()
                    {
                        self.home_sections = shelves
                            .iter()
                            .cloned()
                            .map(HomeSection::from_editorial_shelf)
                            .collect();
                        self.home_shelves = shelves;
                        self.home_shelves_rev = self.home_shelves_rev.wrapping_add(1);
                        self.lib_route_fetched_at.insert(
                            Self::lib_route_cache_key(self.settings.playback_backend, "home"),
                            Instant::now(),
                        );
                    }
                }
                AsyncMsg::BrowseShelvesLoaded { epoch, shelves } => {
                    if self.settings.playback_backend.is_apple_music()
                        && epoch == runtime_ctx::am_account_epoch()
                    {
                        self.browse_sections = shelves
                            .iter()
                            .cloned()
                            .map(HomeSection::from_editorial_shelf)
                            .collect();
                        self.browse_shelves = shelves;
                        self.browse_shelves_rev = self.browse_shelves_rev.wrapping_add(1);
                        self.lib_route_fetched_at.insert(
                            Self::lib_route_cache_key(self.settings.playback_backend, "browse"),
                            Instant::now(),
                        );
                    }
                }
                AsyncMsg::RadioShelvesLoaded { epoch, shelves } => {
                    if self.settings.playback_backend.is_apple_music()
                        && epoch == runtime_ctx::am_account_epoch()
                    {
                        self.radio_shelves = shelves;
                        self.radio_shelves_rev = self.radio_shelves_rev.wrapping_add(1);
                        self.lib_route_fetched_at.insert(
                            Self::lib_route_cache_key(self.settings.playback_backend, "radio"),
                            Instant::now(),
                        );
                    }
                }
                AsyncMsg::TrackMotionVideoResolved {
                    track_key,
                    video_url,
                } => {
                    self.record_track_motion_video_result(track_key, video_url);
                }
                AsyncMsg::UpdateCheckResult {
                    latest_tag,
                    release_url,
                    release_info,
                    message,
                    is_newer,
                    manual,
                } => {
                    self.handle_update_check_result(
                        release_info,
                        latest_tag,
                        release_url,
                        message,
                        is_newer,
                        manual,
                    );
                }
                AsyncMsg::UpdateDownloadProgress {
                    tag,
                    downloaded,
                    total,
                } => {
                    if let Some(ref mut modal) = self.update_modal {
                        if modal.info.tag == tag {
                            modal.downloading = true;
                            modal.downloaded_bytes = downloaded;
                            modal.total_bytes = total;
                            modal.download_progress = match total {
                                Some(t) if t > 0 => (downloaded as f32 / t as f32).clamp(0.0, 1.0),
                                _ => (modal.download_progress + 0.02).min(0.95),
                            };
                        }
                    }
                }
                AsyncMsg::UpdateDownloadFinished {
                    tag,
                    info,
                    auto_launch,
                    result,
                } => {
                    if self.update_download_tag.as_deref() == Some(tag.as_str()) {
                        self.update_download_tag = None;
                        self.update_download_abort = None;
                        self.update_download_cancel = None;
                        self.update_download_auto_launch
                            .store(false, std::sync::atomic::Ordering::Release);
                    }
                    match result {
                        Ok(manifest) => {
                            let staged_path = PathBuf::from(&manifest.installer_path);
                            if let Some(ref mut modal) = self.update_modal {
                                if modal.info.tag == tag {
                                    modal.downloading = false;
                                    modal.download_progress = 1.0;
                                    modal.staged_installer_path = Some(staged_path.clone());
                                    modal.error_msg = None;
                                    modal.status_text = Some(if auto_launch {
                                        "正在准备静默更新并重启...".to_string()
                                    } else {
                                        "已下载就绪，点击「自动更新」立即静默安装".to_string()
                                    });
                                }
                            }
                            if auto_launch && self.wake_hwnd != 0 {
                                match updater::launch_installer_silent_now(
                                    &staged_path,
                                    None,
                                    Some(&info),
                                ) {
                                    Ok(()) => {
                                        self.flush_pending_disk_writes_sync();
                                        Self::post_win_msg(self.wake_hwnd, WM_APP_TRAY_FORCE_EXIT);
                                    }
                                    Err(e) => {
                                        if let Some(ref mut modal) = self.update_modal {
                                            if modal.info.tag == tag {
                                                modal.error_msg = Some(e.clone());
                                                modal.status_text = None;
                                            }
                                        }
                                        self.set_banner(e, true);
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            if let Some(ref mut modal) = self.update_modal {
                                if modal.info.tag == tag {
                                    modal.downloading = false;
                                    modal.status_text = None;
                                    if auto_launch {
                                        modal.error_msg = Some(e);
                                    }
                                }
                            }
                        }
                    }
                }
                AsyncMsg::BackendHomeLoaded {
                    backend,
                    home_shelves,
                    browse_shelves,
                    albums,
                    playlists,
                    songs,
                } => {
                    if backend == self.settings.playback_backend {
                        let now_ts = Instant::now();
                        if self.settings.page_cache_enabled {
                            // Never clobber `lib_cards["artists"]` with albums or `lib_cards["recent"]` with playlists!
                            if !albums.is_empty()
                                && self.lib_cards.get("albums").map(|v| v.is_empty()).unwrap_or(true)
                            {
                                self.lib_cards.insert("albums".to_string(), albums.clone());
                                self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
                                self.lib_route_fetched_at
                                    .insert(Self::lib_route_cache_key(backend, "albums"), now_ts);
                            }
                            if !playlists.is_empty()
                                && backend != PlaybackBackend::KuGou
                                && self.lib_cards.get("foryou").map(|v| v.is_empty()).unwrap_or(true)
                            {
                                self.lib_cards.insert("foryou".to_string(), playlists.clone());
                                self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
                                self.lib_route_fetched_at
                                    .insert(Self::lib_route_cache_key(backend, "foryou"), now_ts);
                            }
                        }
                        self.home_sections = home_shelves
                            .iter()
                            .cloned()
                            .map(HomeSection::from_editorial_shelf)
                            .collect();
                        self.browse_sections = browse_shelves
                            .iter()
                            .cloned()
                            .map(HomeSection::from_editorial_shelf)
                            .collect();
                        self.home_shelves = home_shelves;
                        self.browse_shelves = browse_shelves;
                        self.home_albums = albums;
                        self.home_playlists = playlists;
                        self.home_songs = songs;
                        self.home_shelves_rev = self.home_shelves_rev.wrapping_add(1);
                        self.browse_shelves_rev = self.browse_shelves_rev.wrapping_add(1);
                        self.home_fallback_rev = self.home_fallback_rev.wrapping_add(1);
                        self.lib_route_fetched_at
                            .insert(Self::lib_route_cache_key(backend, "home"), now_ts);
                        self.lib_route_fetched_at
                            .insert(Self::lib_route_cache_key(backend, "browse"), now_ts);
                    }
                }
                AsyncMsg::BackendRadioLoaded {
                    backend,
                    shelves,
                    cards,
                } => {
                    if backend == self.settings.playback_backend {
                        self.radio_shelves = shelves;
                        self.radio_cards = cards;
                        self.radio_shelves_rev = self.radio_shelves_rev.wrapping_add(1);
                        self.radio_cards_rev = self.radio_cards_rev.wrapping_add(1);
                        self.lib_route_fetched_at.insert(
                            Self::lib_route_cache_key(backend, "radio"),
                            Instant::now(),
                        );
                    }
                }
                AsyncMsg::SearchDebounceDue { gen } => {
                    if gen == self.search_debounce_gen {
                        self.last_search_typed = None;
                        self.search_debounce_abort = None;
                        let q = self.search_query.trim().to_string();
                        if !q.is_empty() && q != self.last_dispatched_query {
                            self.dispatch_typed_search(q);
                        }
                    }
                }
                AsyncMsg::SearchCompleted {
                    seq,
                    backend,
                    cache_key,
                    query,
                    res,
                } => match res {
                    Ok(payload) => {
                        self.put_search_cache(cache_key, payload.clone());
                        if seq == self.search_req_seq && backend == self.settings.playback_backend {
                            self.search_loading = false;
                            self.search_error = None;
                            self.search_task_abort = None;
                            self.search_completed_query = query;
                            self.search_artists = payload.artists;
                            self.search_albums = payload.albums;
                            self.search_playlists = payload.playlists;
                            self.search_songs = payload.songs;
                            self.search_page = payload.page.max(1);
                            self.search_num_pages = payload.num_pages.max(self.search_page);
                            self.search_total_results = payload.total_results;
                            self.search_has_more = payload.has_more;
                            self.search_results_rev = self.search_results_rev.wrapping_add(1);
                            if backend.is_apple_music() {
                                let tracks = self.search_songs.clone();
                                self.fetch_am_favorites_for_tracks(&tracks);
                            }
                        }
                    }
                    Err(e) => {
                        if seq == self.search_req_seq && backend == self.settings.playback_backend {
                            self.search_loading = false;
                            self.search_task_abort = None;
                            self.search_error = Some(e);
                            if self.search_completed_query != self.last_dispatched_query {
                                self.clear_search_results();
                            }
                        }
                    }
                },
                AsyncMsg::NetEaseAccountVerified { cookie, info } => {
                    if !netease_api::has_music_u_cookie(&self.settings.netease_cookie)
                        || self.settings.netease_cookie != cookie
                    {
                        continue;
                    }
                    if info.logged_in {
                        let identity_changed = self.settings.netease_uid != info.uid
                            || self.settings.netease_is_vip != info.is_vip;
                        let settings_changed = identity_changed
                            || self.settings.netease_nickname != info.nickname
                            || self.settings.netease_avatar_url != info.avatar_url
                            || self.settings.netease_vip_label != info.vip_label
                            || self.settings.netease_vip_level != info.vip_level;
                        self.settings.netease_uid = info.uid;
                        self.settings.netease_nickname = info.nickname.clone();
                        if !info.avatar_url.trim().is_empty() {
                            self.settings.netease_avatar_url = info.avatar_url.clone();
                        }
                        self.settings.netease_vip_label = info.vip_label.clone();
                        self.settings.netease_vip_level = info.vip_level;
                        self.settings.netease_is_vip = info.is_vip;
                        if settings_changed {
                            self.save_settings();
                        }
                        if identity_changed {
                            self.search_cache.clear();
                            self.netease_liked_ids.clear();
                        }
                        if info.uid > 0 && (identity_changed || self.netease_liked_ids.is_empty()) {
                            let tx = self.tx.clone();
                            let hwnd = self.wake_hwnd;
                            let ck = cookie.clone();
                            let uid = info.uid;
                            self.rt.spawn(async move {
                                if let Ok(ids) = netease_api::fetch_liked_song_ids(uid, &ck).await {
                                    let _ = tx.send(AsyncMsg::NetEaseLikedIdsLoaded(ids));
                                    Self::post_ui_wake(hwnd);
                                }
                            });
                        }
                        if self.settings.playback_backend == PlaybackBackend::NetEase {
                            let missing_sidebar = self.sidebar_playlists.is_empty();
                            let missing_home =
                                self.home_shelves.is_empty() && self.home_sections.is_empty();
                            if identity_changed || missing_sidebar {
                                self.fetch_sidebar_playlists();
                            }
                            if identity_changed || missing_home {
                                self.fetch_home_charts();
                            }
                        }
                    } else {
                        self.netease_liked_ids.clear();
                    }
                    self.netease_account = info;
                    if self.listen_together.in_room {
                        self.refresh_listen_together_vip_warning();
                    }
                }
                AsyncMsg::NetEaseQrStarted(qr) => {
                    self.netease_qr = Some(qr);
                }
                AsyncMsg::NetEaseQrPolled {
                    unikey,
                    code,
                    message,
                    cookie,
                } => {
                    let Some(qr) = self.netease_qr.as_mut().filter(|qr| qr.unikey == unikey) else {
                        continue;
                    };
                    qr.status_code = code;
                    qr.status_text = message;
                    if code == 803 {
                        self.netease_qr = None;
                        if let Some(ck) = cookie {
                            let norm = netease_api::normalize_netease_cookie(&ck);
                            if netease_api::has_music_u_cookie(&norm) {
                                self.settings.netease_cookie = norm.clone();
                                self.ne_inbox.reset();
                                self.bump_sidebar_epoch();
                                self.netease_account.logged_in = true;
                                self.netease_account.message =
                                    "正在同步账号…".to_string();
                                self.save_settings();
                                self.verify_netease_account_async(norm);
                                self.set_banner(
                                    "已登录".to_string(),
                                    false,
                                );
                            } else {
                                self.set_banner(
                                    "登录失败，请重试或粘贴 Cookie".to_string(),
                                    true,
                                );
                            }
                        } else {
                            self.set_banner(
                                "登录失败，请重试或粘贴 Cookie".to_string(),
                                true,
                            );
                        }
                    }
                }
                AsyncMsg::QQAccountVerified { cookie, info } => {
                    if self.settings.qq_cookie.trim().is_empty()
                        || self.settings.qq_cookie != cookie
                    {
                        continue;
                    }
                    let was_logged_in = self.qq_account.logged_in;
                    let uin_changed = info.logged_in && self.settings.qq_uin != info.uin;
                    if info.logged_in {
                        let next_av = info.avatar_url.clone().unwrap_or_default();
                        let settings_changed = uin_changed
                            || self.settings.qq_nickname != info.nickname
                            || (!next_av.is_empty() && self.settings.qq_avatar_url != next_av);
                        self.settings.qq_uin = info.uin.clone();
                        self.settings.qq_nickname = info.nickname.clone();
                        if !next_av.is_empty() {
                            self.settings.qq_avatar_url = next_av;
                        }
                        sync_backend_runtime_globals(&self.settings);
                        if settings_changed {
                            self.save_settings();
                        }
                    }
                    self.qq_account = info;
                    if self.qq_account.logged_in && !was_logged_in {
                        self.detail_history_cache
                            .retain(|(k, _, _)| !k.starts_with("QQMusic:"));
                        self.search_cache.clear();
                        if self.settings.playback_backend == PlaybackBackend::QQMusic {
                            self.home_sections.clear();
                            self.home_shelves.clear();
                            self.home_songs.clear();
                            self.detail_data = None;
                            self.lib_cards.clear();
                            self.recent_history_bundle = PlayHistoryBundle::default();
                            self.clear_page_mem_cache();
                            self.home_shelves_rev = self.home_shelves_rev.wrapping_add(1);
                            self.home_fallback_rev = self.home_fallback_rev.wrapping_add(1);
                            self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                            self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
                            self.recent_history_rev = self.recent_history_rev.wrapping_add(1);
                            self.fetch_sidebar_playlists();
                            self.fetch_home_charts();
                            self.fetch_radio_mixes();
                            let cur_route = self.route.clone();
                            if matches!(
                                cur_route,
                                PageRoute::LibRecent
                                    | PageRoute::LibArtists
                                    | PageRoute::LibAlbums
                                    | PageRoute::LibSongs
                                    | PageRoute::LibForYou
                                    | PageRoute::LibPlaylists
                            ) {
                                self.fetch_library_route(&cur_route);
                            }
                        }
                    } else if self.qq_account.logged_in
                        && self.settings.playback_backend == PlaybackBackend::QQMusic
                        && (uin_changed || self.sidebar_playlists.is_empty())
                    {
                        self.fetch_sidebar_playlists();
                    }
                }
                AsyncMsg::QQQrSessionCreated(create_seq, res) => {
                    if create_seq == self.qq_qr_create_seq {
                        match res {
                            Ok(session) => {
                                self.qq_qr_art_seq = self.qq_qr_art_seq.wrapping_add(1);
                                let art_key = format!("qq_qr://session_{}", self.qq_qr_art_seq);
                                renderer.insert_artwork_bytes(
                                    art_key.clone(),
                                    &session.qr_png_bytes,
                                    true,
                                );
                                self.qq_qr_art_key = Some(art_key);
                                self.qq_qr_session = Some(session);
                                self.qq_qr_poll_in_flight = false;
                                self.qq_qr_last_poll = Instant::now();
                                if self.wake_hwnd != 0 {
                                    let hwnd = self.wake_hwnd;
                                    self.rt.spawn(async move {
                                        tokio::time::sleep(std::time::Duration::from_millis(2050))
                                            .await;
                                        Self::post_ui_wake(hwnd);
                                    });
                                }
                            }
                            Err(e) => {
                                self.qq_qr_session = None;
                                self.qq_qr_art_key = None;
                                self.qq_qr_poll_in_flight = false;
                                crate::logger::warn("qq", &format!("QR code failed: {e}"));
                                    self.set_banner("无法生成二维码，请重试".to_string(), true);
                            }
                        }
                    }
                }
                AsyncMsg::QQQrPolled(qrsig, res) => {
                    let matches_active = self
                        .qq_qr_session
                        .as_ref()
                        .is_some_and(|s| s.qrsig == qrsig);
                    if matches_active {
                        self.qq_qr_poll_in_flight = false;
                        match res {
                            Ok(poll_res) => {
                                if let Some(ref mut sess) = self.qq_qr_session {
                                    sess.apply_poll_result(&poll_res);
                                }
                                self.qq_qr_last_poll = Instant::now();
                                match poll_res.status {
                                    qq_api::QQQrStatus::Confirmed => {
                                        self.qq_qr_session = None;
                                        self.qq_qr_art_key = None;
                                        self.qq_qr_poll_in_flight = false;
                                        if let Some(ck) =
                                            poll_res.cookie.filter(|c| !c.trim().is_empty())
                                        {
                                            let (uin, _) = qq_api::parse_qq_cookie_fields(&ck);
                                            self.settings.qq_cookie = ck.clone();
                                            if !uin.is_empty() {
                                                self.settings.qq_uin = uin;
                                            }
                                            if let Some(nick) =
                                                poll_res.nickname.filter(|n| !n.trim().is_empty())
                                            {
                                                self.settings.qq_nickname = nick;
                                            }
                                            self.bump_sidebar_epoch();
                                            sync_backend_runtime_globals(&self.settings);
                                            self.save_settings();
                                            self.qq_account.logged_in = false;
                                            self.qq_account.message =
                                                "正在同步账号…"
                                                    .to_string();
                                            self.verify_qq_account_async(ck, true);
                                            self.set_banner(
                                                "已登录"
                                                    .to_string(),
                                                false,
                                            );
                                        } else {
                                            self.set_banner(
                                                "登录失败，请重试或粘贴 Cookie"
                                                    .to_string(),
                                                true,
                                            );
                                        }
                                    }
                                    qq_api::QQQrStatus::Waiting | qq_api::QQQrStatus::Scanned => {
                                        if self.wake_hwnd != 0 {
                                            let hwnd = self.wake_hwnd;
                                            self.rt.spawn(async move {
                                                tokio::time::sleep(
                                                    std::time::Duration::from_millis(2050),
                                                )
                                                .await;
                                                Self::post_ui_wake(hwnd);
                                            });
                                        }
                                    }
                                    qq_api::QQQrStatus::Expired | qq_api::QQQrStatus::Error => {}
                                }
                            }
                            Err(e) => {
                                self.qq_qr_last_poll = Instant::now();
                                crate::logger::warn("qq", &format!("QR status poll failed: {e}"));
                                if let Some(ref mut sess) = self.qq_qr_session {
                                    sess.status_text = "连接失败，正在重试…".to_string();
                                }
                                if self.wake_hwnd != 0 {
                                    let hwnd = self.wake_hwnd;
                                    self.rt.spawn(async move {
                                        tokio::time::sleep(std::time::Duration::from_millis(2500))
                                            .await;
                                        Self::post_ui_wake(hwnd);
                                    });
                                }
                            }
                        }
                    }
                }
                AsyncMsg::LocalScanFailed(error) => {
                    self.local_scanning = false;
                    self.set_banner(format!("无法扫描资料库：{error}"), true);
                    self.run_queued_local_rescan();
                }
                AsyncMsg::LocalHomeLoaded(bundle) => {
                    self.local_scanning = false;
                    self.retry_failed_local_covers();
                    self.run_queued_local_rescan();
                    if self.settings.local_sources.is_empty() {
                        continue;
                    }
                    self.local_home_summary = bundle.summary_note;
                    let albums: Vec<MediaCardItem> =
                        bundle.albums.into_iter().map(local_card_to_media_card).collect();
                    let artists: Vec<MediaCardItem> =
                        bundle.artists.into_iter().map(local_card_to_media_card).collect();
                    let folders: Vec<MediaCardItem> =
                        bundle.folders.into_iter().map(local_card_to_media_card).collect();
                    let playlists_raw: Vec<MediaCardItem> =
                        bundle.playlists.into_iter().map(local_card_to_media_card).collect();

                    // Always update decoupled standalone Local Music collections regardless of active streaming backend!
                    self.local_songs = bundle.songs.clone();
                    self.local_track_file_sizes = bundle.track_file_sizes;
                    self.local_track_folder_paths = bundle.track_folder_paths;
                    self.local_albums = albums.clone();
                    self.local_artists = artists.clone();
                    self.local_folders = folders.clone();
                    self.local_playlists = playlists_raw.clone();
                    self.local_lib_rev = self.local_lib_rev.wrapping_add(1);

                    if self.settings.playback_backend == PlaybackBackend::Local {
                        let now_ts = Instant::now();
                        self.home_sections = bundle
                            .shelves
                            .iter()
                            .cloned()
                            .map(HomeSection::from_editorial_shelf)
                            .collect();
                        self.browse_sections = bundle
                            .browse_shelves
                            .iter()
                            .cloned()
                            .map(HomeSection::from_editorial_shelf)
                            .collect();
                        self.home_shelves = bundle.shelves;
                        self.browse_shelves = bundle.browse_shelves;
                        self.home_albums = albums.clone();
                        self.home_playlists = playlists_raw.clone();
                        self.home_songs = bundle.songs.clone();
                        self.lib_songs = bundle.songs;
                        let local_sidebar: Vec<MediaCardItem> = playlists_raw
                            .iter()
                            .filter(|c| {
                                is_sidebar_playlist_kind_for_backend(
                                    &c.kind,
                                    PlaybackBackend::Local,
                                )
                            })
                            .cloned()
                            .collect();
                        self.playlist_cache.upsert_sidebar_for(
                            PlaybackBackend::Local,
                            &local_sidebar,
                            current_unix_sec(),
                        );
                        self.save_playlist_cache_async();
                        self.sidebar_playlists = local_sidebar;

                        self.lib_cards.insert("albums".to_string(), albums.clone());
                        self.lib_cards.insert("artists".to_string(), artists);
                        self.lib_cards.insert("playlists".to_string(), playlists_raw);
                        self.lib_cards.insert(
                            "recent".to_string(),
                            if !albums.is_empty() { albums.clone() } else { folders.clone() },
                        );
                        self.lib_cards.insert(
                            "foryou".to_string(),
                            if !folders.is_empty() { folders } else { albums },
                        );

                        self.home_shelves_rev = self.home_shelves_rev.wrapping_add(1);
                        self.browse_shelves_rev = self.browse_shelves_rev.wrapping_add(1);
                        self.home_fallback_rev = self.home_fallback_rev.wrapping_add(1);
                        self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
                        self.lib_songs_rev = self.lib_songs_rev.wrapping_add(1);
                        for rk in ["home", "browse", "albums", "artists", "playlists", "recent", "foryou", "songs"] {
                            self.lib_route_fetched_at.insert(
                                Self::lib_route_cache_key(PlaybackBackend::Local, rk),
                                now_ts,
                            );
                        }
                    }
                    if !self.search_query.trim().is_empty() {
                        self.refresh_local_search_matches();
                    }
                    // Progressive streaming online cover matching for coverless local tracks
                    // (initial 160 unique keys streamed incrementally in small batches + viewport on-demand fill!)
                    self.local_viewport_cover_pending.clear();
                    self.local_viewport_cover_enqueued.clear();
                    self.local_viewport_cover_inflight = false;
                    if self.wake_hwnd != 0
                        && self.local_songs.iter().any(|t| t.artwork_url.is_none())
                    {
                        let tracks_for_match = self.local_songs.clone();
                        let tx = self.tx.clone();
                        let hwnd = self.wake_hwnd;
                        self.rt.spawn(async move {
                            let _ = local_media::match_online_covers_for_tracks_streaming(
                                &tracks_for_match,
                                160,
                                move |batch| {
                                    if !batch.is_empty() {
                                        let _ = tx.send(AsyncMsg::LocalCoversMatched(batch));
                                        Self::post_ui_wake(hwnd);
                                    }
                                },
                            )
                            .await;
                        });
                    }
                }
                AsyncMsg::LocalCoversMatched(matched) => {
                    self.apply_local_covers_matched(&matched);
                }
                AsyncMsg::LocalViewportCoversFinished => {
                    self.local_viewport_cover_inflight = false;
                }
                AsyncMsg::LocalTrackCoverRematched {
                    track_id,
                    artwork_url,
                    title,
                } => {
                    if let Some(url) = artwork_url {
                        self.retry_failed_local_covers();
                        let mut one = HashMap::with_capacity(1);
                        one.insert(track_id, url);
                        self.apply_local_covers_matched_ex(&one, true);
                        self.set_banner(format!("已更新《{title}》的封面"), false);
                    } else {
                        self.set_banner(format!("未找到《{title}》的封面"), true);
                    }
                }
                AsyncMsg::LocalCoversBatchRematchFinished { matched_count } => {
                    self.local_cover_match_running = false;
                    if matched_count > 0 {
                        self.set_banner(
                            format!("已补全 {matched_count} 首歌曲的封面"),
                            false,
                        );
                    } else {
                        self.set_banner("未找到新的封面".to_string(), false);
                    }
                }
                AsyncMsg::LocalTrackTagsWritten {
                    track_id: _,
                    title,
                    outcome,
                } => match outcome {
                    Ok(out) => {
                        if let Some(badge) = crate::audio_tags::format_tag_outcome_badge(&out) {
                            self.set_banner(format!("已为《{title}》写入音频标签（{badge}）"), false);
                        } else {
                            self.set_banner(format!("《{title}》的标签已是最新，无需更新"), false);
                        }
                    }
                    Err(err) => {
                        self.set_banner(format!("写入《{title}》标签失败：{err}"), true);
                    }
                },
                AsyncMsg::MetadataEditorCoverPicked(res) => {
                    self.apply_metadata_editor_cover_picked(res);
                }
                AsyncMsg::MetadataEditorSaved {
                    track_id,
                    file_path,
                    title,
                    artist,
                    album,
                    album_artist,
                    year,
                    track_number,
                    cover_changed,
                    cover_rev,
                    cover_bytes,
                    rematch_after_save,
                    outcome,
                } => {
                    self.apply_metadata_editor_saved(
                        track_id,
                        file_path,
                        title,
                        artist,
                        album,
                        album_artist,
                        year,
                        track_number,
                        cover_changed,
                        cover_rev,
                        cover_bytes,
                        rematch_after_save,
                        outcome,
                    );
                }
                AsyncMsg::PlayingLocalTrackCoverMatched {
                    track_id,
                    artwork_url,
                } => {
                    if self.smtc.adam_id.as_deref() == Some(track_id.as_str())
                        && self.smtc.artwork_url.is_none()
                    {
                        self.smtc.artwork_url = Some(artwork_url.clone());
                    }
                    let mut one = HashMap::with_capacity(1);
                    one.insert(track_id, artwork_url);
                    self.apply_local_covers_matched(&one);
                }
                AsyncMsg::LyricsLibraryIndexed {
                    count,
                    refetch_playing,
                } => {
                    self.local_lyrics_indexed_count = count;
                    self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
                    if refetch_playing {
                        lyrics::invalidate_local_lyrics_cache();
                        if !self.smtc.title.trim().is_empty() {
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
                        }
                    }
                }
                AsyncMsg::LyricsLibraryDirPicked(path) => {
                    let path_str = path.to_string_lossy().trim().to_string();
                    if !path_str.is_empty() {
                        if self
                            .settings
                            .lyrics_library_dirs
                            .iter()
                            .any(|d| d.eq_ignore_ascii_case(&path_str))
                        {
                            self.set_banner("此文件夹已添加，正在刷新…".to_string(), false);
                        } else {
                            self.settings.lyrics_library_dirs.push(path_str);
                            self.save_settings();
                            self.set_banner("正在读取歌词…".to_string(), false);
                        }
                        lyrics::invalidate_local_lyrics_cache();
                        self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
                        self.sync_local_library_watcher_and_lyrics_index();
                    }
                }
                AsyncMsg::BackOnline => self.on_back_online(),
                AsyncMsg::LocalFoldersUnwatched => {
                    self.sync_local_library_watcher_and_lyrics_index();
                }
                AsyncMsg::LocalLibraryWatchTriggered(ev) => {
                    if ev.audio_changed && !self.settings.local_sources.is_empty() {
                        if self.local_scanning {
                            self.local_rescan_queued = true;
                        } else {
                            self.start_local_scan(local_media::LocalScan::Folders);
                        }
                    }
                    if ev.lyrics_changed {
                        let sources = self.settings.local_sources.clone();
                        let lyrics_dirs = self.settings.lyrics_library_dirs.clone();
                        let tx = self.tx.clone();
                        let hwnd = self.wake_hwnd;
                        self.rt.spawn(async move {
                            let count = tokio::task::spawn_blocking(move || {
                                lyrics::refresh_lyrics_library_index(&sources, &lyrics_dirs)
                            })
                            .await
                            .unwrap_or(0);
                            // Wait for index rebuild to finish BEFORE invalidating cache and refetching
                            // currently playing lyrics so newly added files are guaranteed to be indexed!
                            let _ = tx.send(AsyncMsg::LyricsLibraryIndexed {
                                count,
                                refetch_playing: true,
                            });
                            Self::post_ui_wake(hwnd);
                        });
                    }
                }
                AsyncMsg::LocalSourceTested { ok, message } => {
                    self.nas_editor.testing = false;
                    self.nas_editor.test_result = Some((ok, message.clone()));
                    self.set_banner(message, !ok);
                }
                AsyncMsg::LocalFolderPicked(path) => {
                    let path_str = path.to_string_lossy().trim().to_string();
                    if !path_str.is_empty() {
                        if let Some(ref mut modal) = self.local_folder_modal {
                            Self::upsert_folder_modal_entry(modal, &path_str);
                            self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
                        } else {
                            let id = local_media::make_source_id(LocalSourceKind::LocalFolder, &path_str);
                            if self.settings.local_sources.iter().any(|s| s.id == id) {
                                self.set_banner("正在扫描…".to_string(), false);
                            } else {
                                let name = path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .filter(|s| !s.trim().is_empty())
                                    .map(|s| s.to_string())
                                    .unwrap_or_else(|| path_str.clone());
                                self.settings.local_sources.push(LocalNasSource {
                                    id,
                                    name,
                                    kind: LocalSourceKind::LocalFolder,
                                    path_or_url: path_str,
                                    username: String::new(),
                                    password: String::new(),
                                    enabled: true,
                                    recursive: true,
                                });
                                sync_backend_runtime_globals(&self.settings);
                                self.save_settings();
                                self.set_banner("正在扫描…".to_string(), false);
                            }
                            self.sync_local_library_watcher_and_lyrics_index();
                            self.scan_local_library(true);
                        }
                    }
                }
                AsyncMsg::LocalAudioFilesPicked(paths) => {
                    if !paths.is_empty() {
                        let tx = self.tx.clone();
                        let hwnd = self.wake_hwnd;
                        self.rt.spawn(async move {
                            let tracks = tokio::task::spawn_blocking(move || {
                                local_media::tracks_from_local_file_paths(&paths)
                            })
                            .await
                            .unwrap_or_default();
                            let _ = tx.send(AsyncMsg::LocalAudioTracksResolved {
                                tracks,
                                from_drop: false,
                            });
                            Self::post_ui_wake(hwnd);
                        });
                    }
                }
                AsyncMsg::LocalAudioTracksResolved { tracks, from_drop } => {
                    if tracks.is_empty() {
                        if from_drop {
                            self.set_banner(
                                "请先切换到 Apple Music 音源，再拖入 .ncm 文件"
                                    .to_string(),
                                true,
                            );
                        } else {
                            self.set_banner("不支持所选文件的格式".to_string(), true);
                        }
                    } else {
                        let mut added_to_local = false;
                        for tr in &tracks {
                            if let Some(sz) = local_media::find_local_track_file_size(&tr.id) {
                                self.local_track_file_sizes.insert(tr.id.clone(), sz);
                            }
                            if let Some(fp) = local_media::find_local_track_folder_path(&tr.id) {
                                self.local_track_folder_paths.insert(tr.id.clone(), fp);
                            }
                            if !self.local_songs.iter().any(|existing| existing.id == tr.id) {
                                self.local_songs.push(tr.clone());
                                added_to_local = true;
                            }
                        }
                        if added_to_local {
                            self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
                        }
                        // Never force-switch `settings.playback_backend` when opening/dropping local audio:
                        // play seamlessly via `PlaybackBackend::Local` while preserving the user's active source!
                        self.play_tracks_async_for_backend(
                            tracks,
                            0,
                            None,
                            Some(PlaybackBackend::Local),
                        );
                    }
                }
                AsyncMsg::LocalLyricsFilePicked { path, song } => {
                    let _ = self.import_lyrics_for_song(&path, song);
                }
                AsyncMsg::CustomBgFilePicked(path) => {
                    let path_str = path.to_string_lossy().to_string();
                    if !path_str.trim().is_empty() {
                        self.settings.custom_bg_path = path_str;
                        self.settings.custom_bg_mode = CustomBgMode::CustomMedia;
                        if self.wake_hwnd != 0 {
                            self.save_settings();
                        }
                        self.set_banner("已应用自定义背景文件".to_string(), false);
                    }
                }
                AsyncMsg::LocalLyricsFileParsed { song, res } => match res {
                    Ok(_) if !self.is_lyrics_song_current(&song) => {
                        self.set_banner(format!("已为《{}》保存歌词", song.title), false);
                    }
                    Ok(parsed) => {
                        self.lyrics_view.source_pref = lyrics::LyricsSourcePref::Auto;
                        self.attach_manual_lyrics(parsed);
                        self.show_lyrics_overlay = true;
                        self.update_viz_subscription();
                        self.set_banner("已载入歌词".to_string(), false);
                    }
                    Err(err_msg) => {
                        self.set_banner(err_msg, true);
                    }
                },
                AsyncMsg::LyricsCustomFontImported(res) => match res {
                    Ok((managed_path, family)) => {
                        self.settings.lyrics_font_style.lyrics_custom_font_path =
                            managed_path.to_string_lossy().to_string();
                        self.settings.lyrics_font_style.lyrics_custom_font_family = family.clone();
                        self.settings.lyrics_font_style =
                            self.settings.lyrics_font_style.normalized();
                        let _ = renderer.set_lyrics_font_style(&self.settings.lyrics_font_style);
                        self.lyrics_view.invalidate_layout_cache();
                        self.save_settings();
                        self.set_banner(format!("已导入字体“{family}”"), false);
                    }
                    Err(err_msg) => {
                        self.set_banner(format!("无法导入字体：{err_msg}"), true);
                    }
                },
                AsyncMsg::LyricsLatinCustomFontImported(res) => match res {
                    Ok((managed_path, family)) => {
                        self.settings
                            .lyrics_font_style
                            .lyrics_latin_custom_font_path =
                            managed_path.to_string_lossy().to_string();
                        self.settings
                            .lyrics_font_style
                            .lyrics_latin_custom_font_family = family.clone();
                        self.settings.lyrics_font_style =
                            self.settings.lyrics_font_style.normalized();
                        let _ = renderer.set_lyrics_font_style(&self.settings.lyrics_font_style);
                        self.lyrics_view.invalidate_layout_cache();
                        self.save_settings();
                        self.set_banner(format!("已导入字体“{family}”"), false);
                    }
                    Err(err_msg) => {
                        self.set_banner(format!("无法导入字体：{err_msg}"), true);
                    }
                },
                AsyncMsg::LyricsLanguageCustomFontImported {
                    language_tag,
                    result,
                } => match result {
                    Ok((managed_path, family)) => {
                        let profile = crate::d2d_renderer::LanguageLyricsFont {
                            language_tag: language_tag.clone(),
                            font_path: managed_path.to_string_lossy().into_owned(),
                            font_family: family.clone(),
                        };
                        let fonts = &mut self.settings.lyrics_font_style.language_fonts;
                        if let Some(existing) = fonts.iter_mut().find(|font| {
                            font.language_tag.eq_ignore_ascii_case(&language_tag)
                        }) {
                            *existing = profile;
                        } else {
                            fonts.push(profile);
                        }
                        self.settings.lyrics_font_style =
                            self.settings.lyrics_font_style.normalized();
                        let _ = renderer.set_lyrics_font_style(&self.settings.lyrics_font_style);
                        self.lyrics_view.invalidate_layout_cache();
                        self.save_settings();
                        self.set_banner(format!("已导入字体“{family}”"), false);
                    }
                    Err(error) => {
                        self.set_banner(format!("无法导入字体：{error}"), true);
                    }
                },
                AsyncMsg::AmUploadAudioFilesPicked {
                    target_playlist_id: _,
                    paths,
                } => {
                    if !paths.is_empty() {
                        self.upload_local_audio_files_to_am_library(paths);
                    }
                }
                AsyncMsg::UnseenDiagLogDetected { mtime, is_hang } => {
                    if mtime > self.settings.last_seen_diag_log_mtime {
                        self.settings.last_seen_diag_log_mtime = mtime;
                        self.save_settings();
                        let msg = if is_hang {
                            "上次运行时异常退出，可在设置中查看日志"
                        } else {
                            "上次运行时异常退出，可在设置中查看日志"
                        };
                        self.set_banner_with_duration(
                            msg.to_string(),
                            true,
                            BANNER_MISMATCH_DURATION_MS,
                        );
                    }
                }
                AsyncMsg::ClearPlaybackLoading => {
                    self.playback_loading = false;
                    self.playback_loading_started = None;
                    self.playback_loading_track_id = None;
                    self.playback_loading_container_id = None;
                }
                AsyncMsg::BiliAccountVerified { cookie, info } => {
                    if self.settings.bili_cookie.trim().is_empty()
                        || self.settings.bili_cookie != cookie
                    {
                        continue;
                    }
                    if info.logged_in {
                        let uid_changed = self.settings.bili_uid != info.uid;
                        let next_av = info.avatar_url.clone().unwrap_or_default();
                        let settings_changed = uid_changed
                            || self.settings.bili_nickname != info.nickname
                            || (!next_av.is_empty() && self.settings.bili_avatar_url != next_av);
                        self.settings.bili_uid = info.uid;
                        self.settings.bili_nickname = info.nickname.clone();
                        if !next_av.is_empty() {
                            self.settings.bili_avatar_url = next_av;
                        }
                        if settings_changed {
                            self.save_settings();
                        }
                        if self.settings.playback_backend == PlaybackBackend::Bilibili {
                            let missing_sidebar = self.sidebar_playlists.is_empty();
                            let missing_home =
                                self.home_shelves.is_empty() && self.home_sections.is_empty();
                            if uid_changed || missing_sidebar {
                                self.fetch_sidebar_playlists();
                            }
                            if uid_changed || missing_home {
                                self.fetch_home_charts();
                            }
                            self.fetch_bili_message_unread();
                        }
                    }
                    self.bili_account = info;
                }
                AsyncMsg::BiliQrStarted(qr) => {
                    self.bili_qr = Some(qr);
                }
                AsyncMsg::BiliQrPolled {
                    unikey,
                    code,
                    message,
                    cookie,
                } => {
                    let matches_active = self
                        .bili_qr
                        .as_ref()
                        .is_some_and(|qr| qr.unikey == unikey);
                    if !matches_active {
                        continue;
                    }
                    if let Some(ref mut qr) = self.bili_qr {
                        qr.status_code = code;
                        qr.status_text = message.clone();
                    }
                    if code == 0 {
                        self.bili_qr_seq
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        self.bili_qr = None;
                        if let Some(ck) = cookie.filter(|s| !s.trim().is_empty()) {
                            self.settings.bili_cookie = ck.clone();
                            self.bump_sidebar_epoch();
                            sync_backend_runtime_globals(&self.settings);
                            self.bili_account.logged_in = true;
                            self.bili_account.message = "正在同步账号…".to_string();
                            self.save_settings();
                            self.verify_bili_account_async(ck, true);
                            self.set_banner("已登录".to_string(), false);
                        } else {
                            let err_msg = if !message.trim().is_empty() {
                                message
                            } else {
                                "登录失败，请重试或粘贴 Cookie".to_string()
                            };
                            self.set_banner(err_msg, true);
                        }
                    } else if code == -1 {
                        self.set_banner(message, true);
                    }
                }
                AsyncMsg::KuGouAccountVerified { cookie, mut info } => {
                    if self.settings.kugou_cookie.trim().is_empty()
                        || self.settings.kugou_cookie != cookie
                    {
                        continue;
                    }
                    if !info.dfid.is_empty() && info.dfid != "-" {
                        self.settings.kugou_dfid = info.dfid.clone();
                    }
                    if !info.mid.is_empty() {
                        self.settings.kugou_mid = info.mid.clone();
                    }
                    if info.logged_in {
                        let uid_changed = self.settings.kugou_uid != info.uid;
                        let cookie_updated = info
                            .updated_cookie
                            .take()
                            .filter(|c| !c.trim().is_empty() && *c != self.settings.kugou_cookie);
                        let settings_changed = uid_changed
                            || cookie_updated.is_some()
                            || self.settings.kugou_nickname != info.nickname
                            || (!info.avatar_url.trim().is_empty()
                                && self.settings.kugou_avatar_url != info.avatar_url)
                            || !info.dfid.is_empty();
                        if let Some(updated) = cookie_updated {
                            self.settings.kugou_cookie = updated;
                        }
                        self.settings.kugou_uid = info.uid;
                        self.settings.kugou_nickname = info.nickname.clone();
                        if !info.avatar_url.trim().is_empty() {
                            self.settings.kugou_avatar_url = info.avatar_url.clone();
                        }
                        sync_backend_runtime_globals(&self.settings);
                        if settings_changed {
                            self.save_settings();
                        }
                        if uid_changed {
                            self.detail_history_cache
                                .retain(|(k, _, _)| !k.starts_with("KuGou:"));
                        }
                        if self.settings.playback_backend == PlaybackBackend::KuGou {
                            let missing_sidebar = self.sidebar_playlists.is_empty();
                            let missing_home =
                                self.home_shelves.is_empty() && self.home_sections.is_empty();
                            if uid_changed || missing_sidebar {
                                self.fetch_sidebar_playlists();
                            }
                            if uid_changed || missing_home {
                                self.fetch_home_charts();
                            }
                        }
                    }
                    self.kugou_account = info;
                }
                AsyncMsg::KuGouQrStarted(qr) => {
                    self.kugou_qr = Some(qr);
                }
                AsyncMsg::KuGouQrPolled { unikey, res } => {
                    let Some(qr) = self.kugou_qr.as_mut().filter(|qr| qr.unikey == unikey) else {
                        continue;
                    };
                    qr.status_code = res.code;
                    qr.status_text = res.message.clone();
                    if res.code == 4 {
                        self.kugou_qr = None;
                        if let Some(ck) = res.cookie.filter(|s| !s.trim().is_empty()) {
                            self.settings.kugou_cookie = ck.clone();
                            if res.uid > 0 {
                                self.settings.kugou_uid = res.uid;
                            }
                            if !res.nickname.is_empty() {
                                self.settings.kugou_nickname = res.nickname.clone();
                            }
                            if !res.dfid.is_empty() {
                                self.settings.kugou_dfid = res.dfid.clone();
                            }
                            if !res.mid.is_empty() {
                                self.settings.kugou_mid = res.mid.clone();
                            }
                            self.bump_sidebar_epoch();
                            sync_backend_runtime_globals(&self.settings);
                            self.kugou_account.logged_in = true;
                            self.kugou_account.uid = res.uid;
                            if !res.nickname.is_empty() {
                                self.kugou_account.nickname = res.nickname;
                            }
                            self.kugou_account.message =
                                "正在同步账号…".to_string();
                            self.save_settings();
                            self.verify_kugou_account_async(ck, true);
                            self.set_banner(
                                "已登录".to_string(),
                                false,
                            );
                        } else {
                            self.set_banner(
                                "登录失败，请重试或粘贴 Cookie".to_string(),
                                true,
                            );
                        }
                    }
                }
                AsyncMsg::BiliDirectDetailOpened {
                    seq,
                    backend,
                    detail,
                    extra_meta,
                } => {
                    if seq == self.search_req_seq && backend == self.settings.playback_backend {
                        self.search_loading = false;
                        self.search_error = None;
                        self.search_task_abort = None;
                        let det_kind = detail.kind.clone();
                        let det_id = detail.id.clone();
                        let det_title = detail.title.clone();
                        self.put_detail_mem_cache_arc_with_meta(
                            backend,
                            &det_kind,
                            &det_id,
                            std::sync::Arc::new(detail.clone()),
                            extra_meta.clone(),
                        );
                        self.put_detail_history_cache(
                            Self::detail_cache_key(backend, &det_kind, &det_id),
                            detail.clone(),
                            extra_meta.clone(),
                        );
                        self.pending_detail_id = det_id.clone();
                        self.pending_detail_title = det_title.clone();
                        self.pending_detail_artwork = detail.artwork_url.clone();
                        self.pending_detail_motion_url = None;
                        self.navigate_to(PageRoute::ContainerDetail {
                            kind: det_kind,
                            id: det_id,
                            title_hint: det_title,
                        });
                        self.abort_pending_detail_fetch();
                        self.detail_loading = false;
                        self.detail_data = Some(detail);
                        self.apply_detail_extra_meta(extra_meta);
                        self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                    }
                }
                AsyncMsg::SleepTimerCheckDue { gen } => {
                    if gen == self.sleep_timer_gen {
                        self.check_sleep_timer_tick();
                    }
                }
                AsyncMsg::WebAmStatusUpdated(st) => {
                    if let Some(tok) = web_am_player::take_captured_user_token() {
                        if !self.has_am_user_token() && !self.settings.token_cleared_by_user {
                            let _ = self.apply_pasted_user_token(&tok);
                        }
                    }
                    if let Some(notice) = web_am_player::take_auto_hidden_notice() {
                        self.set_banner(notice, false);
                    }
                    self.web_am_status = st;
                }
                AsyncMsg::SpotifyStatusUpdated(st) => {
                    let prev_logged_in = self.spotify_status.logged_in;
                    let new_err = st
                        .last_error
                        .as_deref()
                        .map(str::trim)
                        .filter(|e| !e.is_empty())
                        .filter(|e| {
                            self.spotify_status.last_error.as_deref().map(str::trim) != Some(*e)
                        })
                        .map(str::to_string);
                    let mut triggered_verify = false;
                    if let Some(tok) = spotify_player::take_captured_bearer_token() {
                        if self.apply_captured_spotify_token(&tok) && self.wake_hwnd != 0 {
                            triggered_verify = true;
                        }
                    }
                    let became_logged_in = !prev_logged_in && st.logged_in;
                    self.spotify_status = st;
                    if let Some(err) = new_err {
                        if self.effective_playing_backend() == PlaybackBackend::Spotify {
                            self.clear_playback_loading();
                        }
                        self.set_banner(err, true);
                    }
                    if became_logged_in && self.wake_hwnd != 0 {
                        if !triggered_verify {
                            self.verify_spotify_account_async(self.settings.spotify_token.clone(), false);
                        }
                        if self.settings.playback_backend == PlaybackBackend::Spotify {
                            self.fetch_sidebar_playlists();
                            self.fetch_home_charts();
                            self.fetch_radio_mixes();
                        }
                    }
                }
                AsyncMsg::SpotifyAccountVerified {
                    token,
                    auth_epoch,
                    info,
                } => {
                    if auth_epoch != self.spotify_auth_epoch {
                        continue;
                    }
                    if info.logged_in {
                        let creds_still_valid = if token.trim().is_empty()
                            || Self::is_spotify_cookie_secret(&token)
                        {
                            !self.settings.spotify_token.trim().is_empty()
                                || spotify_api::has_saved_session()
                        } else {
                            self.settings.spotify_token.trim() == token.trim()
                        };
                        if !creds_still_valid {
                            continue;
                        }
                        let resolved_uid = if !info.user_id.trim().is_empty() {
                            info.user_id.clone()
                        } else {
                            spotify_api::cached_account_user_id().unwrap_or_default()
                        };
                        let identity_changed = self.settings.spotify_user_id != resolved_uid
                            || self.settings.spotify_is_premium != info.is_premium;
                        let next_av = info.avatar_url.clone().unwrap_or_default();
                        let mut settings_changed = identity_changed
                            || self.settings.spotify_display_name != info.display_name
                            || (!next_av.is_empty() && self.settings.spotify_avatar_url != next_av);
                        self.settings.spotify_user_id = resolved_uid;
                        self.settings.spotify_display_name = info.display_name.clone();
                        if !next_av.is_empty() {
                            self.settings.spotify_avatar_url = next_av;
                        }
                        self.settings.spotify_is_premium = info.is_premium;
                        // Once sealed in Windows DPAPI vault, avoid retaining plaintext `sp_dc` cookies (incl. bare `AQ...`) in settings.json
                        if spotify_api::has_saved_session()
                            && Self::is_spotify_cookie_secret(&self.settings.spotify_token)
                        {
                            self.settings.spotify_token.clear();
                            sync_backend_runtime_globals(&self.settings);
                            settings_changed = true;
                        }
                        if settings_changed {
                            self.save_settings();
                        }
                        if self.settings.playback_backend == PlaybackBackend::Spotify {
                            let missing_sidebar = self.sidebar_playlists.is_empty();
                            let missing_home =
                                self.home_shelves.is_empty() && self.home_sections.is_empty();
                            if identity_changed || missing_sidebar {
                                self.fetch_sidebar_playlists();
                            }
                            if identity_changed || missing_home {
                                self.fetch_home_charts();
                                self.fetch_radio_mixes();
                            }
                        }
                    }
                    self.spotify_account = Some(info);
                }
                AsyncMsg::SpotifyDirectDetailOpened {
                    seq,
                    backend,
                    detail,
                } => {
                    if seq == self.search_req_seq && backend == self.settings.playback_backend {
                        self.search_loading = false;
                        self.search_error = None;
                        self.search_task_abort = None;
                        let det_kind = detail.kind.clone();
                        let det_id = detail.id.clone();
                        let det_title = detail.title.clone();
                        self.put_detail_mem_cache(backend, &det_kind, &det_id, detail.clone());
                        self.put_detail_history_cache(
                            Self::detail_cache_key(backend, &det_kind, &det_id),
                            detail.clone(),
                            None,
                        );
                        self.pending_detail_id = det_id.clone();
                        self.pending_detail_title = det_title.clone();
                        self.pending_detail_artwork = detail.artwork_url.clone();
                        self.pending_detail_motion_url = None;
                        self.navigate_to(PageRoute::ContainerDetail {
                            kind: det_kind,
                            id: det_id,
                            title_hint: det_title,
                        });
                        self.abort_pending_detail_fetch();
                        self.detail_loading = false;
                        self.detail_data = Some(detail);
                        self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                    }
                }
                AsyncMsg::LibraryCardsLoaded {
                    backend,
                    epoch,
                    route_key,
                    cards,
                } => {
                    if epoch == self.sidebar_epoch && backend == self.settings.playback_backend {
                        self.lib_route_fetched_at.insert(
                            Self::lib_route_cache_key(backend, &route_key),
                            Instant::now(),
                        );
                        if route_key == "playlists"
                            && !cards.is_empty()
                            && self.has_sidebar_playlist_credentials(backend)
                        {
                            let sidebar_cards: Vec<MediaCardItem> = cards
                                .iter()
                                .filter(|c| {
                                    is_sidebar_playlist_kind_for_backend(&c.kind, backend)
                                })
                                .cloned()
                                .collect();
                            let bili_has_builtins = backend != PlaybackBackend::Bilibili
                                || sidebar_cards.iter().any(|c| c.kind == "bili-toview");
                            if !sidebar_cards.is_empty() && bili_has_builtins {
                                self.playlist_cache.upsert_sidebar_for(
                                    backend,
                                    &sidebar_cards,
                                    current_unix_sec(),
                                );
                                self.save_playlist_cache_async();
                                self.sidebar_playlists = sidebar_cards;
                            }
                        }
                        // Pre-warm top 24 visible cards' artwork immediately into decode/GPU pipeline
                        let prewarm_urls: Vec<String> = cards
                            .iter()
                            .take(24)
                            .filter_map(|c| c.artwork_url.clone())
                            .filter(|u| {
                                !u.is_empty()
                                    && (self.wake_hwnd != 0
                                        || u.starts_with("http://127.0.0.1")
                                        || u.starts_with("local-art://"))
                            })
                            .collect();
                        if route_key == "artists" {
                            if self.artist_name_id_cache.len() > 512 {
                                self.artist_name_id_cache.clear();
                            }
                            for c in &cards {
                                if is_artist_media_kind(&c.kind)
                                    && !c.id.is_empty()
                                    && !c.title.trim().is_empty()
                                {
                                    self.artist_name_id_cache.insert(
                                        (backend, c.title.trim().to_lowercase()),
                                        (
                                            c.kind.clone(),
                                            c.id.clone(),
                                            c.title.clone(),
                                            c.artwork_url.clone(),
                                        ),
                                    );
                                }
                            }
                        }
                        self.lib_cards.insert(route_key, cards);
                        self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
                        for u in &prewarm_urls {
                            self.request_artwork_sized_ex(renderer, u, false, 384, true);
                        }
                        if !self.search_query.trim().is_empty() {
                            self.refresh_local_search_matches();
                        }
                    }
                }
                AsyncMsg::LibrarySongsLoaded {
                    backend,
                    epoch,
                    songs,
                } => {
                    if backend == self.settings.playback_backend
                        && (!backend.is_apple_music()
                            || epoch == runtime_ctx::am_account_epoch())
                    {
                        self.lib_route_fetched_at.insert(
                            Self::lib_route_cache_key(backend, "songs"),
                            Instant::now(),
                        );
                        if backend.is_apple_music() && !self.am_pending_sync.is_empty() {
                            let reconciled = am_import::reconcile_pending_entries_with_cloud_tracks(
                                &mut self.am_pending_sync,
                                None,
                                &songs,
                            );
                            if reconciled > 0 {
                                sync_am_pending_runtime_paths(&self.am_pending_sync);
                                self.save_pending_sync_if_live();
                                self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                                self.downloads_rev = self.downloads_rev.wrapping_add(1);
                            }
                        }
                        self.lib_songs = songs;
                        self.lib_songs_rev = self.lib_songs_rev.wrapping_add(1);
                        if backend.is_apple_music() {
                            let tracks = self.lib_songs.clone();
                            self.fetch_am_favorites_for_tracks(&tracks);
                        }
                        if !self.search_query.trim().is_empty() {
                            self.refresh_local_search_matches();
                        }
                    }
                }
                AsyncMsg::SidebarPlaylistsLoaded {
                    backend,
                    epoch,
                    playlists: pls,
                } => {
                    self.apply_sidebar_playlists_loaded(backend, epoch, pls, false);
                }
                AsyncMsg::SidebarPlaylistsRefreshDone {
                    backend,
                    epoch,
                    res,
                } => {
                    if epoch == self.sidebar_epoch && backend == self.settings.playback_backend {
                        self.sidebar_playlists_refreshing = false;
                        match res {
                            Ok(pls) => {
                                self.apply_sidebar_playlists_loaded(backend, epoch, pls, true);
                            }
                            Err(err) => {
                                self.sidebar_refresh_anim.reset();
                                self.set_banner(format!("无法刷新歌单：{err}"), true);
                            }
                        }
                    }
                }
                AsyncMsg::ContainerLoaded {
                    seq,
                    backend,
                    req_kind,
                    expected_id,
                    res,
                    extra_meta,
                } => {
                    if backend.is_apple_music() && seq != self.detail_req_seq {
                        continue;
                    }
                    if seq == self.detail_req_seq {
                        self.detail_task_abort = None;
                    }
                    let is_current = seq == self.detail_req_seq
                        && backend == self.settings.playback_backend
                        && matches!(
                            &self.route,
                            PageRoute::ContainerDetail { id, .. } if id == &expected_id
                        );
                    match res {
                        Ok(data) => {
                            if backend == self.settings.playback_backend {
                                let data_hist_key =
                                    Self::detail_cache_key(backend, &data.kind, &data.id);
                                self.put_detail_history_cache(
                                    data_hist_key,
                                    data.clone(),
                                    extra_meta.clone(),
                                );
                                if req_kind != data.kind || expected_id != data.id {
                                    let req_hist_key =
                                        Self::detail_cache_key(backend, &req_kind, &expected_id);
                                    self.put_detail_history_cache(
                                        req_hist_key,
                                        data.clone(),
                                        extra_meta.clone(),
                                    );
                                }
                                if self.settings.page_cache_enabled {
                                    let shared = std::sync::Arc::new(data.clone());
                                    self.put_detail_mem_cache_arc_with_meta(
                                        backend,
                                        &data.kind,
                                        &data.id,
                                        std::sync::Arc::clone(&shared),
                                        extra_meta.clone(),
                                    );
                                    if req_kind != data.kind || expected_id != data.id {
                                        self.put_detail_mem_cache_arc_with_meta(
                                            backend,
                                            &req_kind,
                                            &expected_id,
                                            shared,
                                            extra_meta.clone(),
                                        );
                                    }
                                }
                                if is_current {
                                    let had_tracks = !data.tracks.is_empty();
                                    self.detail_loading = false;
                                    self.detail_error = None;
                                    self.apply_detail_extra_meta(extra_meta);
                                    self.apply_loaded_container_detail(data);
                                    let has_tracks_now = had_tracks
                                        || self
                                            .detail_data
                                            .as_ref()
                                            .is_some_and(|d| !d.tracks.is_empty());
                                    self.detail_load_fx.on_loading_finished(
                                        has_tracks_now,
                                        self.settings.reduce_motion,
                                    );
                                    self.detail_refresh_anim
                                        .mark_completed(self.settings.reduce_motion);
                                } else if data.kind.contains("playlist") {
                                    self.playlist_cache
                                        .upsert_detail(&data, current_unix_sec());
                                    self.save_playlist_cache_async();
                                }
                            }
                        }
                        Err(e) => {
                            if is_current {
                                self.detail_loading = false;
                                self.detail_refresh_anim.reset();
                                self.detail_refresh_target_id = None;
                                self.detail_error = Some(e.clone());
                                self.detail_load_fx
                                    .on_loading_finished(false, self.settings.reduce_motion);
                                let recent_manual = self
                                    .last_manual_detail_refresh
                                    .is_some_and(|t| t.elapsed().as_secs_f64() < 20.0);
                                if self.detail_data.is_none() || recent_manual {
                                    self.set_banner(e, true);
                                }
                            }
                        }
                    }
                }
                AsyncMsg::ArtistViewsExpanded {
                    seq,
                    backend,
                    req_kind,
                    expected_id,
                    data,
                } => {
                    if backend.is_apple_music() && seq != self.detail_req_seq {
                        continue;
                    }
                    if backend == self.settings.playback_backend {
                        let data_hist_key = Self::detail_cache_key(backend, &data.kind, &data.id);
                        self.put_detail_history_cache(data_hist_key, data.clone(), None);
                        if req_kind != data.kind || expected_id != data.id {
                            let req_hist_key =
                                Self::detail_cache_key(backend, &req_kind, &expected_id);
                            self.put_detail_history_cache(req_hist_key, data.clone(), None);
                        }
                        if self.settings.page_cache_enabled {
                            let shared = std::sync::Arc::new(data.clone());
                            self.put_detail_mem_cache_arc_with_meta(
                                backend,
                                &data.kind,
                                &data.id,
                                std::sync::Arc::clone(&shared),
                                None,
                            );
                            if req_kind != data.kind || expected_id != data.id {
                                self.put_detail_mem_cache_arc_with_meta(
                                    backend,
                                    &req_kind,
                                    &expected_id,
                                    shared,
                                    None,
                                );
                            }
                        }
                        let is_current = seq == self.detail_req_seq
                            && matches!(
                                &self.route,
                                PageRoute::ContainerDetail { id, .. } if id == &expected_id
                            );
                        if data.kind == "ne-liked" {
                            for tr in &data.tracks {
                                let clean = tr.id.trim().strip_prefix("ne:").unwrap_or(tr.id.trim());
                                if !clean.is_empty() {
                                    self.netease_liked_ids.insert(clean.to_string());
                                }
                            }
                        }
                        if is_current {
                            self.artist_release_tab =
                                self.artist_release_tab.min(data.release_sections.len());
                            self.detail_data = Some(data);
                            self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                        }
                    }
                }
                AsyncMsg::PlaylistBackgroundUpdated {
                    backend,
                    epoch,
                    data,
                } => {
                    if backend == self.settings.playback_backend
                        && (!backend.is_apple_music()
                            || epoch == runtime_ctx::am_account_epoch())
                    {
                        if self.settings.page_cache_enabled {
                            self.put_detail_mem_cache(backend, &data.kind, &data.id, data.clone());
                        }
                        let is_open = matches!(
                            self.route,
                            PageRoute::ContainerDetail { ref id, .. } if id == &data.id
                        ) && self
                            .detail_data
                            .as_ref()
                            .is_some_and(|d| d.id == data.id);
                        if is_open {
                            self.apply_loaded_container_detail(data);
                        } else if data.kind.contains("playlist") {
                            self.playlist_cache
                                .upsert_detail(&data, current_unix_sec());
                            self.save_playlist_cache_async();
                        }
                    }
                }
                AsyncMsg::PeriodicPlaylistSyncDue => {
                    self.playlist_sync_in_flight
                        .store(false, std::sync::atomic::Ordering::Release);
                    if self.settings.playback_backend.is_apple_music()
                        && self.has_am_user_token()
                    {
                        self.dispatch_background_playlist_sync();
                    }
                }
                AsyncMsg::DownloadsLoaded(res) => match res {
                    Ok(info) => {
                        self.downloads_info = info;
                        self.downloads_rev = self.downloads_rev.wrapping_add(1);
                    }
                    Err(e) => self.set_banner(e, true),
                },
                AsyncMsg::CustomSourceImported(res) => {
                    self.custom_source_ui.importing = false;
                    match res {
                        Ok(rec) => {
                            self.reload_custom_source_registry();
                            self.custom_source_ui.url_input.clear();
                            self.custom_source_ui.url_focused = false;
                            let msg = format!(
                                "已导入自定义音源「{}」({})",
                                rec.meta.name,
                                rec.meta.format.badge_label()
                            );
                            self.custom_source_ui.status_msg = Some((msg.clone(), false));
                            self.set_banner(msg, false);
                        }
                        Err(e) => {
                            self.custom_source_ui.status_msg = Some((e.clone(), true));
                            self.set_banner(e, true);
                        }
                    }
                }
                AsyncMsg::CustomSourceRefreshed { id, res } => {
                    if self.custom_source_ui.refreshing_id.as_deref() == Some(id.as_str()) {
                        self.custom_source_ui.refreshing_id = None;
                    }
                    match res {
                        Ok(rec) => {
                            self.reload_custom_source_registry();
                            let msg = format!("已更新在线音源「{}」", rec.meta.name);
                            self.custom_source_ui.status_msg = Some((msg.clone(), false));
                            self.set_banner(msg, false);
                        }
                        Err(e) => {
                            self.custom_source_ui.status_msg = Some((e.clone(), true));
                            self.set_banner(e, true);
                        }
                    }
                }
                AsyncMsg::CustomSourceCatalogRefreshed { id, res } => {
                    if self.custom_source_ui.catalog_refreshing_id.as_deref() == Some(id.as_str()) {
                        self.custom_source_ui.catalog_refreshing_id = None;
                    }
                    match res {
                        Ok(rec) => {
                            self.reload_custom_source_registry();
                            let q_cnt = rec.meta.aggregate_catalog_qualities().len();
                            let p_cnt = rec.meta.catalog_platforms().len();
                            let msg = format!(
                                "已刷新「{}」音质目录：{} 个平台、{} 项音质",
                                rec.meta.name, p_cnt, q_cnt
                            );
                            self.custom_source_ui.status_msg = Some((msg.clone(), false));
                            self.set_banner(msg, false);
                        }
                        Err(e) => {
                            self.custom_source_ui.status_msg = Some((e.clone(), true));
                            self.set_banner(e, true);
                        }
                    }
                }
                AsyncMsg::CustomSourceDownloadDirPicked(dir) => {
                    let s = dir.to_string_lossy().to_string();
                    self.settings.download_dir = s.clone();
                    self.save_settings();
                    self.set_banner(format!("下载目录已更改为：{s}"), false);
                }
                AsyncMsg::PluginsReloaded {
                    plugins,
                    configs,
                    secret_present,
                    announce,
                } => {
                    self.handle_plugins_reloaded(plugins, configs, secret_present, announce);
                }
                AsyncMsg::PluginImported(res) => {
                    self.handle_plugin_imported(res);
                }
                AsyncMsg::PluginFolderFieldPicked { id, key, path } => {
                    let path_str = path.to_string_lossy().to_string();
                    self.set_plugin_config_string(&id, &key, path_str, true);
                }
                AsyncMsg::PluginActionResult {
                    plugin_id: _,
                    message,
                    is_error,
                } => {
                    self.plugins_ui.status_msg = Some((message.clone(), is_error));
                    self.plugins_ui.bump_rev();
                    self.set_banner(message, is_error);
                }
                AsyncMsg::PluginRuntimeSynced => {
                    self.plugins_ui.bump_rev();
                }
                AsyncMsg::WebViewCoverBytes { url, bytes } => {
                    if self.lyrics_webview_host.is_mounted()
                        && self.smtc.artwork_url.as_deref() == Some(url.as_str())
                    {
                        self.lyrics_webview_host.set_cover(bytes, "image/jpeg");
                    }
                }
                AsyncMsg::PlaybackUpdated(mut st) => {
                    // Monotonic native-stream guard: never let an out-of-order/stale async snapshot
                    // (e.g. intermediate `"Paused"` from `control("next")` or older track) clobber
                    // the live authoritative `native_player` state!
                    if is_native_player_tag(&st.backend_mode) && native_player::is_active() {
                        let cur_seq = native_player::state_seq();
                        let live = native_player::get_playback_state();
                        let same_live_track = (!st.title.is_empty()
                            && st.title == live.title
                            && st.artist == live.artist)
                            || (st.adam_id.is_some() && st.adam_id == live.adam_id);
                        let user_pause_active = self
                            .optimistic_pause_until
                            .is_some_and(|u| Instant::now() < u);
                        let stale_paused_vs_live_playing = st.status == "Paused"
                            && live.status == "Playing"
                            && same_live_track
                            && !user_pause_active;
                        let stale_old_track =
                            !same_live_track && live.active && !live.title.is_empty();
                        let allow_live_promote = !user_pause_active || live.status == "Paused";
                        let stale_older_epoch = same_live_track
                            && allow_live_promote
                            && st.timeline_updated_univ > 0
                            && live.timeline_updated_univ > st.timeline_updated_univ;
                        let stale_uncalibrated = same_live_track
                            && allow_live_promote
                            && st.status == live.status
                            && !st.position_is_calibrated
                            && live.position_is_calibrated;
                        if (cur_seq > self.last_native_seq && allow_live_promote)
                            || stale_paused_vs_live_playing
                            || stale_old_track
                            || stale_older_epoch
                            || stale_uncalibrated
                        {
                            self.last_native_seq = cur_seq;
                            st = live;
                        }
                    }
                    let prev_ne_id = self
                        .smtc
                        .adam_id
                        .as_deref()
                        .map(netease_api::strip_ne_id)
                        .unwrap_or_default();
                    if st.artwork_url.is_none() {
                        if let Some(ref b64) = st.thumbnail_base64 {
                            let smtc_key =
                                make_smtc_artwork_key(&st.title, &st.artist, &st.album, b64);
                            if !renderer.has_artwork(&smtc_key, true) {
                                use base64::{engine::general_purpose, Engine as _};
                                if let Ok(raw) = general_purpose::STANDARD.decode(b64) {
                                    renderer.insert_artwork_bytes(smtc_key.clone(), &raw, true);
                                }
                            }
                            if renderer.has_artwork(&smtc_key, true) {
                                st.artwork_url = Some(smtc_key);
                            }
                        }
                    }
                    self.on_playback_state_changed(st);
                    if self.effective_playing_backend() == PlaybackBackend::NetEase
                        && self.listen_together.in_room
                        && !self
                            .smtc
                            .adam_id
                            .as_deref()
                            .unwrap_or_default()
                            .starts_with(am_import::AM_PENDING_ID_PREFIX)
                    {
                        let new_ne_id = self
                            .smtc
                            .adam_id
                            .as_deref()
                            .map(netease_api::strip_ne_id)
                            .unwrap_or_default();
                        let remote_guard_active = self
                            .listen_together
                            .remote_loading_song_id
                            .as_ref()
                            .is_some_and(|(_, at)| at.elapsed() < std::time::Duration::from_secs(12))
                            || Instant::now() < self.listen_together.remote_apply_guard_until;
                        if !remote_guard_active
                            && !new_ne_id.is_empty()
                            && new_ne_id.chars().all(|c| c.is_ascii_digit())
                        {
                            if new_ne_id != prev_ne_id
                                && new_ne_id != self.listen_together.last_synced_song_id
                                && (self.listen_together.pending_local_track_broadcast
                                    || (!prev_ne_id.is_empty()
                                        && self.smtc.status == "Playing"
                                        && !self.playback_loading))
                            {
                                self.listen_together.pending_local_track_broadcast = false;
                                self.report_listen_together_local_track_switch(
                                    &new_ne_id,
                                    &prev_ne_id,
                                );
                            } else if self.listen_together.pending_local_track_broadcast
                                && self.smtc.status == "Playing"
                                && self.smtc.position_sec < 2.2
                            {
                                // Pressing Prev past 4s restarts the same track from 0:00 -> sync seek 0!
                                self.listen_together.pending_local_track_broadcast = false;
                                self.report_listen_together_local_control("seek", Some(0.0));
                            }
                        }
                        self.refresh_listen_together_vip_warning();
                    }
                }
                AsyncMsg::AgentStatusUpdated(st) => {
                    self.agent_status = st;
                }
                AsyncMsg::NativeAmMediaTokenUpdated {
                    epoch,
                    account_id,
                    token,
                    warning,
                } => {
                    let current_account = self
                        .native_am_login
                        .current_account()
                        .map(|account| account.id.clone());
                    if epoch != runtime_ctx::am_account_epoch()
                        || (account_id.is_some()
                            && current_account.as_deref() != account_id.as_deref())
                        || (account_id.is_none() && current_account.is_some())
                    {
                        continue;
                    }
                    runtime_ctx::set_native_media_token(token.clone());
                    if let Some(warning) = warning {
                        if self.settings.playback_backend.is_apple_music() {
                            self.set_banner(
                                format!("已登录 Apple ID，但令牌获取失败：{warning}"),
                                true,
                            );
                        }
                    } else {
                        self.clear_token_failure_banner();
                    }
                    if self.settings.playback_backend.is_apple_music() {
                        // Bump sidebar/library epochs first so the playlist sync
                        // launched below captures the new epoch and its results
                        // are not discarded as stale.
                        self.refresh_native_am_pages();
                        if token.is_some() {
                            self.dispatch_background_playlist_sync();
                        }
                    }
                }
                AsyncMsg::AudioPrefsLoaded(p) => {
                    if self.settings.playback_backend == PlaybackBackend::AppleMusicWeb {
                        continue;
                    }
                    let tier_changed = self.audio_prefs.lossless_enabled != p.lossless_enabled
                        || self.audio_prefs.streaming_audio_quality != p.streaming_audio_quality
                        || self.audio_prefs.dolby_atmos_setting != p.dolby_atmos_setting;
                    self.audio_prefs = p;
                    runtime_ctx::set_audio_prefs(&self.audio_prefs);
                    runtime_ctx::persist_audio_prefs(&self.audio_prefs);
                    if tier_changed {
                        self.smtc_catalog_cache.clear();
                        self.enriched_adam_ids.retain(|k| !k.starts_with("smtc:"));
                    }
                    // Refresh pending auto-add count once custom `library_location_url` is loaded!
                    self.refresh_am_auto_add_pending_count_async();
                }
                AsyncMsg::DevicesLoaded(devs) => {
                    self.devices = devs;
                    self.last_devices_refreshed_at = Some(Instant::now());
                }
                AsyncMsg::AuthVerified(res) => {
                    if res.has_user_token && !self.has_am_user_token() {
                        continue;
                    }
                    let msg = res.message.clone();
                    let is_err = !res.dev_token_ok || (res.has_user_token && !res.user_token_ok);
                    if res.user_token_ok {
                        if let Some(ref det_sf) = res.detected_storefront {
                            if !det_sf.is_empty() && det_sf != &self.settings.storefront {
                                self.settings.storefront = det_sf.clone();
                                self.save_settings();
                                self.fetch_home_charts();
                            }
                        }
                        self.dispatch_background_playlist_sync();
                    }
                    self.auth_result = Some(res);
                    self.set_banner(msg, is_err);
                }
                AsyncMsg::ArtworkBytes { url, hero, bytes } => {
                    let stem = am_api::artwork_canonical_stem(&url);
                    self.pending_art.remove(&format!("{hero}:{stem}"));
                    // Defer synchronous WIC decoding into a bounded queue (max 4/frame) so startup
                    // or album-grid bursts never stall `UiStage::Drain`.
                    if hero {
                        self.pending_art_bytes.push_front((url, hero, bytes));
                    } else {
                        self.pending_art_bytes.push_back((url, hero, bytes));
                    }
                }
                AsyncMsg::ArtworkDecoded {
                    req_key,
                    url,
                    hero,
                    priority,
                    req_epoch,
                    decoded,
                } => {
                    self.pending_art.remove(&req_key);
                    let cur_epoch = self.art_epoch.load(std::sync::atomic::Ordering::Acquire);
                    let keep_clicked_stem = !hero
                        && req_epoch != cur_epoch
                        && self.pending_detail_artwork.as_deref().is_some_and(|pa| {
                            !pa.is_empty()
                                && am_api::artwork_canonical_stem_ref(pa)
                                    == am_api::artwork_canonical_stem_ref(&url)
                        });
                    if !hero && req_epoch != cur_epoch && !keep_clicked_stem {
                        continue;
                    }
                    let upload_epoch = if keep_clicked_stem { cur_epoch } else { req_epoch };
                    // Prioritize hero & visible viewport covers ahead of offscreen lookahead decodes!
                    if hero || priority || keep_clicked_stem {
                        self.pending_art_uploads
                            .push_front((req_key, url, hero, upload_epoch, decoded));
                    } else {
                        self.pending_art_uploads
                            .push_back((req_key, url, hero, upload_epoch, decoded));
                    }
                }
                AsyncMsg::DetailPrefetched {
                    backend,
                    epoch,
                    req_kind,
                    expected_id,
                    res,
                } => {
                    if backend.is_apple_music() && epoch != runtime_ctx::am_account_epoch() {
                        continue;
                    }
                    let key = Self::detail_cache_key(backend, &req_kind, &expected_id);
                    if self
                        .hover_prefetch_in_flight
                        .as_ref()
                        .is_some_and(|(k, _)| *k == key)
                    {
                        self.hover_prefetch_in_flight = None;
                    }
                    let is_waiting_current = backend == self.settings.playback_backend
                        && self.detail_loading
                        && matches!(
                            &self.route,
                            PageRoute::ContainerDetail { id, .. } if id == &expected_id
                        );
                    match res {
                        Ok((data, extra_meta)) => {
                            if backend == self.settings.playback_backend
                                && self.settings.page_cache_enabled
                            {
                                let shared = std::sync::Arc::new(data.clone());
                                self.put_detail_mem_cache_arc_with_meta(
                                    backend,
                                    &shared.kind.clone(),
                                    &shared.id.clone(),
                                    std::sync::Arc::clone(&shared),
                                    extra_meta.clone(),
                                );
                                if req_kind != shared.kind || expected_id != shared.id {
                                    self.put_detail_mem_cache_arc_with_meta(
                                        backend,
                                        &req_kind,
                                        &expected_id,
                                        shared,
                                        extra_meta.clone(),
                                    );
                                }
                            }
                            if is_waiting_current {
                                let had_tracks = !data.tracks.is_empty();
                                self.detail_loading = false;
                                self.detail_error = None;
                                self.apply_detail_extra_meta(extra_meta);
                                self.apply_loaded_container_detail(data);
                                self.detail_load_fx.on_loading_finished(
                                    had_tracks,
                                    self.settings.reduce_motion,
                                );
                                self.detail_refresh_anim
                                    .mark_completed(self.settings.reduce_motion);
                            }
                        }
                        Err(e) => {
                            if is_waiting_current {
                                self.detail_loading = false;
                                self.detail_refresh_anim.reset();
                                self.detail_refresh_target_id = None;
                                self.detail_error = Some(e.clone());
                                self.detail_load_fx
                                    .on_loading_finished(false, self.settings.reduce_motion);
                                self.set_banner(e, true);
                            }
                        }
                    }
                }
                AsyncMsg::ArtworkFailed { req_key } => {
                    self.pending_art.remove(&req_key);
                    if self.failed_art.len() >= 256 {
                        self.failed_art.clear();
                    }
                    self.failed_art.insert(req_key);
                }
                AsyncMsg::ArtworkCancelled { req_key } => {
                    self.pending_art.remove(&req_key);
                }
                AsyncMsg::OfficialAccountDetected {
                    official,
                    legacy_token,
                    legacy_storefront,
                    show_banner,
                } => {
                    self.official_account = official;
                    let mut dirty = false;
                    let mut sf_changed = false;
                    let mut tok_restored = false;
                    let mut synced_parts = Vec::new();
                    if let Some(ref off_sf) = self.official_account.storefront {
                        if !off_sf.is_empty() {
                            if show_banner {
                                if self.settings.storefront != *off_sf {
                                    sf_changed = true;
                                }
                                self.settings.storefront = off_sf.clone();
                                self.settings.storefront_customized = false;
                                dirty = true;
                                let region =
                                    crate::am_native::storefront::region_from_storefront(off_sf);
                                if !region.is_empty() {
                                    synced_parts.push(format!("{} 区", region.to_uppercase()));
                                }
                            } else if !self.settings.storefront_customized
                                && self.settings.storefront != *off_sf
                            {
                                self.settings.storefront = off_sf.clone();
                                sf_changed = true;
                                dirty = true;
                            }
                        }
                    }
                    if show_banner {
                        if let Some(ref name) = self.official_account.display_name {
                            synced_parts.push(format!("账号 {name}"));
                        }
                    }
                    if !self.has_am_user_token()
                        && (show_banner || !self.settings.token_cleared_by_user)
                    {
                        if let Some(tok) = legacy_token {
                            if !tok.is_empty() {
                                self.settings.user_token = tok;
                                self.settings.token_cleared_by_user = false;
                                self.bump_sidebar_epoch();
                                tok_restored = true;
                                dirty = true;
                                synced_parts.push("已恢复授权".to_string());
                            }
                        }
                        if !show_banner
                            && !self.settings.storefront_customized
                            && self.official_account.storefront.is_none()
                        {
                            if let Some(leg_sf) = legacy_storefront {
                                if !leg_sf.is_empty() && self.settings.storefront != leg_sf {
                                    self.settings.storefront = leg_sf;
                                    sf_changed = true;
                                    dirty = true;
                                }
                            }
                        }
                    }
                    if dirty {
                        self.save_settings();
                    }
                    if show_banner || sf_changed {
                        self.fetch_home_charts();
                    }
                    if (show_banner || tok_restored)
                        && self.has_am_user_token()
                        && self.settings.playback_backend.is_apple_music()
                    {
                        self.dispatch_background_playlist_sync();
                    }
                    if show_banner {
                        if synced_parts.is_empty() && !self.official_account.signed_in {
                            self.set_banner("未在 Apple Music 应用中检测到登录账号".to_string(), true);
                        } else {
                            let notice = if synced_parts.is_empty() {
                                "已连接 Apple Music 应用".to_string()
                            } else {
                                format!("已同步账号：{}", synced_parts.join(" · "))
                            };
                            self.set_banner(notice, false);
                        }
                    }
                }
                AsyncMsg::SmtcCatalogEnriched {
                    meta_key,
                    adam_id,
                    artwork_url,
                    audio_quality,
                    stream_specs,
                    validated_with_dur,
                } => {
                    if self.smtc_catalog_cache.len() >= 32 {
                        self.smtc_catalog_cache.clear();
                    }
                    self.smtc_catalog_cache.insert(
                        meta_key.clone(),
                        CachedSmtcEnrichment {
                            adam_id: adam_id.clone(),
                            artwork_url: artwork_url.clone(),
                            audio_quality: audio_quality.clone(),
                            stream_specs: stream_specs.clone(),
                            validated_with_dur,
                        },
                    );
                    let cur_mk = smtc_catalog_cache_key(
                        &self.smtc.title,
                        &self.smtc.artist,
                        &self.smtc.album,
                    );
                    let playing_be = self.effective_playing_backend();
                    let allow_am_enrich = playing_be.is_apple_music()
                        || playing_be == PlaybackBackend::ExternalSmtc;
                    if allow_am_enrich && cur_mk == meta_key {
                        let mut updated = self.smtc.clone();
                        if !adam_id.is_empty() && (updated.adam_id.is_none() || validated_with_dur) {
                            updated.adam_id = Some(adam_id);
                        }
                        if let Some(art) = artwork_url {
                            let is_low_res_smtc = updated
                                .artwork_url
                                .as_deref()
                                .is_none_or(|u| u.starts_with("smtc://"));
                            if is_low_res_smtc || validated_with_dur {
                                updated.artwork_url = Some(art);
                            }
                        }
                        if updated.audio_quality.is_none() || validated_with_dur {
                            if audio_quality.is_some() {
                                updated.audio_quality = audio_quality;
                            }
                        }
                        if updated.stream_specs.is_none() || validated_with_dur {
                            if stream_specs.is_some() {
                                updated.stream_specs = stream_specs;
                            }
                        }
                        self.on_playback_state_changed(updated);
                    }
                }
                AsyncMsg::SmtcThumbnailBytesReady { track_key, bytes } => {
                    if self.should_publish_smtc() {
                        let _ = smtc::set_publisher_thumbnail_bytes(&track_key, &bytes);
                    }
                }
                AsyncMsg::LyricsFetched { key, seq, lyrics } => {
                    if key == self.current_lyrics_key && seq == self.lyrics_req_seq {
                        self.lyrics_loading = false;
                        self.attach_current_lyrics(lyrics);
                        self.lyrics_view.invalidate_layout_cache();
                        if !self.smtc.title.trim().is_empty() && self.smtc.duration_sec > 5.0 {
                            let is_manual = !self.lyrics_manual_override_key.is_empty()
                                && self.lyrics_manual_override_key == key;
                            if should_refetch_lyrics_on_duration_update(
                                &key,
                                self.smtc.adam_id.as_deref(),
                                self.lyrics_fetched_with_dur,
                                self.smtc.duration_sec,
                                self.current_lyrics.as_ref(),
                                is_manual,
                            ) {
                                self.dispatch_lyrics_fetch(
                                    key,
                                    self.smtc.adam_id.clone(),
                                    self.smtc.title.clone(),
                                    self.smtc.artist.clone(),
                                    self.smtc.album.clone(),
                                    self.smtc.duration_sec,
                                    true,
                                );
                            } else if self.lyrics_fetched_with_dur <= 1.0
                                || (is_local_lyrics_cache_key(&key)
                                    && (self.smtc.duration_sec - self.lyrics_fetched_with_dur).abs()
                                        > 2.0)
                            {
                                self.lyrics_fetched_with_dur = self.smtc.duration_sec;
                            }
                        }
                    }
                }
                AsyncMsg::BannerNotice(s) => self.set_banner(s, false),
                AsyncMsg::QueueNextContainerLoaded { title, tracks } => {
                    self.queue_next_tracks(title, tracks);
                }
                AsyncMsg::AmLibraryItemAdded => {
                    // The library pages read their lists anew the next time they are opened.
                    for be in [PlaybackBackend::AppleMusicNative, PlaybackBackend::AppleMusicWeb] {
                        for key in ["recent", "artists", "albums", "songs", "playlists"] {
                            self.lib_route_fetched_at
                                .remove(&Self::lib_route_cache_key(be, key));
                        }
                    }
                    self.set_banner("已添加到资料库".to_string(), false);
                }
                AsyncMsg::PlaylistTracksAdded { backend, playlist_id, notice } => {
                    self.forget_playlist_page(backend, &playlist_id);
                    self.set_banner(notice, false);
                    if let PageRoute::ContainerDetail { kind, id, title_hint } = self.route.clone() {
                        if id == playlist_id && backend == self.settings.playback_backend {
                            self.fetch_container_detail_ex(kind, id, title_hint, true);
                        }
                    }
                }
                AsyncMsg::TrackRemovedFromPlaylist {
                    playlist_id,
                    track_id,
                    playlist_name,
                } => {
                    let mut invalid_kind: Option<String> = None;
                    if let Some(ref mut det) = self.detail_data {
                        if det.id == playlist_id {
                            let before = det.tracks.len();
                            det.tracks.retain(|t| t.id != track_id);
                            if det.tracks.len() != before {
                                self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                            }
                            invalid_kind = Some(det.kind.clone());
                        }
                    }
                    let be = self.settings.playback_backend;
                    if let Some(ref k) = invalid_kind {
                        if k == "ne-liked" {
                            let clean = track_id.trim().strip_prefix("ne:").unwrap_or(track_id.trim());
                            self.netease_liked_ids.remove(clean);
                        }
                        self.invalidate_container_detail_cache(be, k, &playlist_id);
                    }
                    self.set_banner(format!("已从“{playlist_name}”移除"), false);
                }
                AsyncMsg::LibraryItemRemoved {
                    backend,
                    kind,
                    id,
                    title: _,
                } => {
                    for key in ["recent", "artists", "albums", "songs", "playlists"] {
                        self.lib_route_fetched_at
                            .remove(&Self::lib_route_cache_key(backend, key));
                    }
                    if kind == "songs" {
                        let before = self.lib_songs.len();
                        self.lib_songs.retain(|t| t.id != id);
                        if self.lib_songs.len() != before {
                            self.lib_songs_rev = self.lib_songs_rev.wrapping_add(1);
                        }
                        if let Some(ref mut det) = self.detail_data {
                            if matches!(det.kind.as_str(), "ne-liked" | "qq-liked" | "sp-liked") {
                                let d_before = det.tracks.len();
                                det.tracks.retain(|t| t.id != id);
                                if det.tracks.len() != d_before {
                                    self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                                }
                                let dk = det.kind.clone();
                                let did = det.id.clone();
                                self.invalidate_container_detail_cache(backend, &dk, &did);
                            }
                        }
                    } else {
                        let matches_card = |c: &MediaCardItem| {
                            c.id == id
                                && (c.kind == kind
                                    || matches!(
                                        kind.as_str(),
                                        "library-albums" | "library-playlists"
                                    ))
                        };
                        let sb_before = self.sidebar_playlists.len();
                        if backend == self.settings.playback_backend {
                            self.sidebar_playlists.retain(|c| !matches_card(c));
                        }
                        let mut cards_changed = self.sidebar_playlists.len() != sb_before;
                        for cards in self.lib_cards.values_mut() {
                            let before = cards.len();
                            cards.retain(|c| !matches_card(c));
                            cards_changed |= cards.len() != before;
                        }
                        if cards_changed {
                            self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
                            if self.sidebar_playlists.len() != sb_before {
                                self.playlist_cache.clear_sidebar_for(backend);
                                self.save_playlist_cache_async();
                            }
                        }
                        self.invalidate_container_detail_cache(backend, &kind, &id);
                        if self
                            .detail_data
                            .as_ref()
                            .is_some_and(|d| d.id == id && d.kind == kind)
                        {
                            self.detail_is_subscribed = Some(false);
                        }
                        if matches!(
                            &self.route,
                            PageRoute::ContainerDetail { id: cur_id, kind: cur_kind, .. }
                                if cur_id == &id && cur_kind == &kind
                        ) {
                            if kind.contains("album") {
                                self.navigate_to(PageRoute::LibAlbums);
                            } else if kind.contains("playlist") {
                                self.navigate_to(PageRoute::LibPlaylists);
                            }
                        }
                    }
                    self.set_banner("已从资料库移除".to_string(), false);
                }
                // Says nothing about a song being started: that is `TrackStartFailed`.
                AsyncMsg::BannerError(s) => {
                    if let PageRoute::ContainerDetail { ref id, .. } = self.route {
                        if id.starts_with("resolving:") && s.starts_with("未找到艺人") {
                            self.detail_loading = false;
                            self.detail_error = Some(s.clone());
                        }
                    }
                    self.set_banner(s, true);
                }
                AsyncMsg::TrackStartFailed { request, error, auto } => {
                    self.on_track_start_failed(request, error, auto);
                }
                AsyncMsg::SavedQueueLoaded(saved) => self.restore_saved_queue(*saved),
                AsyncMsg::PlaybackControlRejected { error, refresh } => {
                    self.optimistic_pause_until = None;
                    self.seek_antibounce_lock = None;
                    self.smtc_optimistic_seek = None;
                    self.native_seek_wait_seq = 0;
                    self.set_banner(error, true);
                    if let Some(st) = refresh {
                        self.on_playback_state_changed(st);
                    }
                }
                AsyncMsg::DrmDiagUpdated { report, banner } => {
                    self.drm_repair_running = false;
                    self.drm_diag = report;
                    if let Some((msg, is_err)) = banner {
                        self.set_banner(msg, is_err);
                    }
                }
                AsyncMsg::AmpCompatUpdated { report, banner } => {
                    self.amp_compat_checking = false;
                    self.amp_compat = Some(report);
                    if let Some((msg, is_err)) = banner {
                        self.set_banner(msg, is_err);
                    }
                }
                AsyncMsg::ResolvedArtistNav {
                    backend,
                    kind,
                    id,
                    name,
                } => {
                    let is_local_detail = kind.starts_with("local-")
                        || kind.starts_with("webdav-")
                        || kind.starts_with("subsonic-");
                    if backend == self.settings.playback_backend || is_local_detail {
                        if self.show_lyrics_overlay {
                            self.show_lyrics_overlay = false;
                            self.sync_fullscreen_eligibility();
                            self.update_viz_subscription();
                        }
                        self.context_menu = None;
                        self.show_more_popover = false;
                        if let Some(ap) = self.artist_picker_modal.take() {
                            self.closing_artist_picker_modal = Some(ap);
                        }
                        if self.artist_name_id_cache.len() > 512 {
                            self.artist_name_id_cache.clear();
                        }
                        self.artist_name_id_cache.insert(
                            (backend, name.trim().to_lowercase()),
                            (kind.clone(), id.clone(), name.clone(), None),
                        );
                        let replacing_pending = matches!(
                            &self.route,
                            PageRoute::ContainerDetail { id: cur_id, .. } if cur_id.starts_with("resolving:")
                        );
                        self.pending_detail_id = id.clone();
                        self.pending_detail_title = name.clone();
                        self.pending_detail_artwork = None;
                        self.pending_detail_motion_url = None;
                        if replacing_pending {
                            self.navigate_to_internal(
                                PageRoute::ContainerDetail {
                                    kind,
                                    id,
                                    title_hint: name,
                                },
                                false,
                            );
                        } else {
                            self.navigate_to(PageRoute::ContainerDetail {
                                kind,
                                id,
                                title_hint: name,
                            });
                        }
                    }
                }
                AsyncMsg::ResolvedArtistNavFailed { backend, name } => {
                    if backend == self.settings.playback_backend {
                        let target = format!("resolving:{name}");
                        if matches!(
                            &self.route,
                            PageRoute::ContainerDetail { id: cur_id, .. } if cur_id == &target
                        ) {
                            self.detail_loading = false;
                            self.detail_error = Some(format!("未找到艺人“{name}”"));
                        }
                    }
                }
                AsyncMsg::ResolvedAlbumNav {
                    backend,
                    kind,
                    id,
                    name,
                } => {
                    let is_local_detail = kind.starts_with("local-")
                        || kind.starts_with("webdav-")
                        || kind.starts_with("subsonic-");
                    if backend == self.settings.playback_backend || is_local_detail {
                        if self.show_lyrics_overlay {
                            self.show_lyrics_overlay = false;
                            self.sync_fullscreen_eligibility();
                            self.update_viz_subscription();
                        }
                        self.context_menu = None;
                        self.show_more_popover = false;
                        if let Some(ap) = self.artist_picker_modal.take() {
                            self.closing_artist_picker_modal = Some(ap);
                        }
                        self.pending_detail_id = id.clone();
                        self.pending_detail_title = name.clone();
                        self.pending_detail_artwork = None;
                        self.pending_detail_motion_url = None;
                        self.navigate_to(PageRoute::ContainerDetail {
                            kind,
                            id,
                            title_hint: name,
                        });
                    }
                }
                AsyncMsg::PlaylistTransferProgress {
                    gen,
                    completed,
                    matched,
                    fallback_imported,
                    fallback_failed,
                    fallback_cloud_uploaded,
                    total,
                    phase_label,
                    current_name,
                } => {
                    if gen == self.playlist_transfer_gen {
                        let slot = self
                            .transfer_modal
                            .as_mut()
                            .or(self.bg_playlist_transfer.as_mut());
                        if let Some(tm) = slot {
                            tm.completed = completed;
                            tm.matched = matched;
                            tm.fallback_imported = fallback_imported;
                            tm.fallback_failed = fallback_failed;
                            tm.fallback_cloud_uploaded = fallback_cloud_uploaded;
                            tm.total = total;
                            tm.phase_label = phase_label;
                            tm.current_track_name = current_name;
                        }
                    }
                }
                AsyncMsg::PlaylistTransferDone {
                    gen,
                    ok,
                    message,
                    target_backend,
                    created_playlist_id,
                    matched_tracks,
                    unmatched_tracks,
                    fallback_imported,
                    fallback_failed,
                    fallback_cloud_uploaded,
                    used_fallback_sync,
                } => {
                    if gen != self.playlist_transfer_gen {
                        continue;
                    }
                    self.playlist_transfer_abort = None;
                    self.playlist_transfer_cancel = None;
                    if self.transfer_modal.is_none() {
                        if let Some(bg) = self.bg_playlist_transfer.take() {
                            self.closing_transfer_modal = None;
                            self.transfer_modal = Some(bg);
                            Self::trigger_open_spring(
                                &mut self.transfer_modal_open_spring,
                                self.settings.reduce_motion,
                            );
                        }
                    } else {
                        self.bg_playlist_transfer = None;
                    }
                    let created = created_playlist_id.is_some();
                    if target_backend == PlaybackBackend::NetEase {
                        // The songs of a second pass go into the playlist of the first.
                        if let Some(id) = &created_playlist_id {
                            self.forget_playlist_page(target_backend, id);
                        }
                    }
                    if let Some(ref mut tm) = self.transfer_modal {
                        tm.running = false;
                        tm.done = true;
                        tm.completed = tm.total;
                        tm.matched = matched_tracks.len();
                        tm.fallback_imported = fallback_imported;
                        tm.fallback_failed = fallback_failed;
                        tm.fallback_cloud_uploaded = fallback_cloud_uploaded;
                        tm.used_fallback_sync = used_fallback_sync;
                        tm.phase_label.clear();
                        tm.created_playlist_id = created_playlist_id;
                        tm.matched_tracks = matched_tracks;
                        tm.unmatched_tracks = unmatched_tracks;
                        tm.unmatched_scroll_y = 0.0;
                        tm.unmatched_max_scroll_y = 0.0;
                        if ok {
                            tm.result_msg = Some(message.clone());
                            tm.error_msg = None;
                        } else {
                            tm.error_msg = Some(message.clone());
                        }
                    }
                    if ok || created {
                        if target_backend == self.settings.playback_backend {
                            self.fetch_sidebar_playlists();
                        } else if target_backend.is_apple_music() {
                            // Always refresh Apple Music sidebar playlists cache even when browsing
                            // NetEase/QQ/Local so switching back to Apple Music shows the new playlist!
                            self.refresh_am_sidebar_playlists_cache_async();
                        }
                    }
                    self.set_banner(message, !ok);
                }
                AsyncMsg::ListenTogetherCreated(res) => {
                    self.listen_together.busy = false;
                    match res {
                        Ok(st) => {
                            let inviter_id = if st.creator_id != 0 {
                                st.creator_id
                            } else {
                                self.settings.netease_uid
                            };
                            let cur_sid = self.smtc.adam_id.as_deref();
                            let share_url =
                                listen_together::build_share_url(&st.room_id, inviter_id, cur_sid);
                            self.listen_together.in_room = true;
                            self.listen_together.room_id = st.room_id.clone();
                            self.listen_together.creator_id = inviter_id;
                            self.listen_together.share_url = share_url.clone();
                            self.listen_together.users = st.users;
                            self.listen_together.last_applied_remote_seq = 0;
                            self.listen_together.last_local_cmd_seq = 0;
                            self.listen_together.last_synced_list_version = 0;
                            self.listen_together.remote_loading_song_id = None;
                            self.listen_together.remote_failed_retry = None;
                            self.listen_together.invited_friend_ids.clear();
                            self.listen_together.vip_warning = None;
                            self.listen_together.last_vip_warned_song_id.clear();
                            self.listen_together.modal_tab = 0;
                            self.listen_together.status_text =
                                format!("房间已创建 ({}) · 等待好友加入", st.room_id);
                            self.listen_together.last_local_cmd_at = Instant::now();
                            let copied = write_clipboard_unicode_text(&share_url);
                            self.start_listen_together_poller();
                            // If already playing a NetEase track, immediately push current queue & song to the new room
                            let cur_q = native_player::get_queue_tracks();
                            if !cur_q.is_empty() {
                                let cur_id = self.smtc.adam_id.clone().unwrap_or_default();
                                let idx = cur_q
                                    .iter()
                                    .position(|t| {
                                        netease_api::strip_ne_id(&t.effective_adam_id())
                                            == netease_api::strip_ne_id(&cur_id)
                                    })
                                    .unwrap_or(0);
                                self.report_listen_together_local_play(&cur_q, idx);
                            }
                            self.refresh_listen_together_vip_warning();
                            self.set_banner(
                                if copied {
                                    "已创建一起听房间，邀请链接已自动复制到剪贴板！".to_string()
                                } else {
                                    format!("已创建一起听房间：{}", st.room_id)
                                },
                                false,
                            );
                        }
                        Err(e) => {
                            self.listen_together.status_text = e.clone();
                            self.set_banner(e, true);
                        }
                    }
                }
                AsyncMsg::ListenTogetherJoined(res) => {
                    self.listen_together.busy = false;
                    match res {
                        Ok((st, room_tracks)) => {
                            for u in &st.users {
                                if let Some(ref av) = u.avatar_url {
                                    self.request_artwork_sized(renderer, av, false, 160);
                                }
                            }
                            let inviter_id = if st.creator_id != 0 {
                                st.creator_id
                            } else {
                                self.settings.netease_uid
                            };
                            let share_url = listen_together::build_share_url(
                                &st.room_id,
                                inviter_id,
                                st.remote_song_id.as_deref(),
                            );
                            self.listen_together.in_room = true;
                            self.listen_together.room_id = st.room_id.clone();
                            self.listen_together.creator_id = inviter_id;
                            self.listen_together.share_url = share_url;
                            self.listen_together.users = st.users.clone();
                            self.listen_together.room_tracks = room_tracks;
                            self.listen_together.last_applied_remote_seq = 0;
                            self.listen_together.last_local_cmd_seq = 0;
                            self.listen_together.last_synced_list_version = st.remote_list_version;
                            self.listen_together.remote_loading_song_id = None;
                            self.listen_together.remote_failed_retry = None;
                            self.listen_together.vip_warning = None;
                            self.listen_together.last_vip_warned_song_id.clear();
                            self.listen_together.modal_tab = 0;
                            self.listen_together.status_text =
                                format!("已加入一起听房间 · {} 人在线", self.listen_together.users.len().max(1));
                            // Allow immediate initial sync to partner's current track
                            self.listen_together.last_local_cmd_at =
                                Instant::now() - std::time::Duration::from_secs(10);
                            self.start_listen_together_poller();
                            self.apply_listen_together_remote_status(st, renderer);
                            self.set_banner("已加入网易云「一起听」房间，正在同步播放状态".to_string(), false);
                        }
                        Err(e) => {
                            self.listen_together.status_text = e.clone();
                            self.set_banner(e, true);
                        }
                    }
                }
                AsyncMsg::ListenTogetherStatusPolled(res) => {
                    self.listen_together.busy = false;
                    match res {
                        Ok(st) => {
                            if !self.listen_together.in_room && st.in_room && !st.room_id.is_empty() {
                                // Discovered an existing active room (e.g. started on phone!)
                                let inviter_id = if st.creator_id != 0 {
                                    st.creator_id
                                } else {
                                    self.settings.netease_uid
                                };
                                self.listen_together.in_room = true;
                                self.listen_together.room_id = st.room_id.clone();
                                self.listen_together.creator_id = inviter_id;
                                self.listen_together.share_url = listen_together::build_share_url(
                                    &st.room_id,
                                    inviter_id,
                                    st.remote_song_id.as_deref(),
                                );
                                self.listen_together.last_applied_remote_seq = 0;
                                self.listen_together.last_synced_list_version =
                                    st.remote_list_version;
                                self.listen_together.last_local_cmd_at =
                                    Instant::now() - std::time::Duration::from_secs(10);
                                self.start_listen_together_poller();
                                self.execute_action(UiAction::LtSyncRoomPlaylist);
                                self.set_banner("已同步你当前活跃的一起听房间".to_string(), false);
                            }
                            if self.listen_together.in_room {
                                self.apply_listen_together_remote_status(st, renderer);
                            } else {
                                self.listen_together.status_text =
                                    "当前未在任何一起听房间中".to_string();
                            }
                        }
                        Err(e) => {
                            if self.listen_together.modal_open {
                                self.listen_together.status_text = e;
                            }
                        }
                    }
                }
                AsyncMsg::ListenTogetherPlaylistLoaded(res) => {
                    self.listen_together.busy = false;
                    match res {
                        Ok(tracks) => {
                            let n = tracks.len();
                            self.listen_together.room_tracks = tracks;
                            self.refresh_listen_together_vip_warning();
                            if n > 0 {
                                self.set_banner(format!("已同步一起听房间歌单（共 {n} 首）"), false);
                            }
                        }
                        Err(e) => {
                            self.set_banner(e, true);
                        }
                    }
                }
                AsyncMsg::ListenTogetherInvitesLoaded(res) => {
                    self.listen_together.busy = false;
                    match res {
                        Ok(invites) => {
                            for inv in &invites {
                                if let Some(ref av) = inv.inviter_avatar {
                                    self.request_artwork_sized(renderer, av, false, 160);
                                }
                            }
                            let n = invites.len();
                            self.listen_together.inbox_invites = invites;
                            if !self.listen_together.in_room {
                                self.listen_together.status_text = if n > 0 {
                                    format!("在私信中发现 {n} 条一起听邀请")
                                } else {
                                    "暂未发现新的私信一起听邀请（可直接粘贴口令/短链或邀请互关好友）".to_string()
                                };
                            }
                        }
                        Err(e) => {
                            if !self.listen_together.in_room {
                                self.listen_together.status_text = e;
                            }
                        }
                    }
                }
                AsyncMsg::ListenTogetherMutualFriendsLoaded(res) => {
                    match res {
                        Ok(friends) => {
                            for f in &friends {
                                if let Some(ref av) = f.avatar_url {
                                    self.request_artwork_sized(renderer, av, false, 160);
                                }
                            }
                            self.listen_together.mutual_friends = friends;
                        }
                        Err(e) => {
                            if self.listen_together.mutual_friends.is_empty()
                                && self.listen_together.modal_open
                                && !self.listen_together.in_room
                            {
                                self.listen_together.status_text = e;
                            }
                        }
                    }
                }
                AsyncMsg::ListenTogetherFriendInvited {
                    friend_uid,
                    friend_name,
                    res,
                } => {
                    self.listen_together.busy = false;
                    match res {
                        Ok(created_room_opt) => {
                            if let Some(st) = created_room_opt {
                                let inviter_id = if st.creator_id != 0 {
                                    st.creator_id
                                } else {
                                    self.settings.netease_uid
                                };
                                let cur_sid = self.smtc.adam_id.as_deref();
                                let share_url = listen_together::build_share_url(
                                    &st.room_id,
                                    inviter_id,
                                    cur_sid,
                                );
                                self.listen_together.in_room = true;
                                self.listen_together.room_id = st.room_id.clone();
                                self.listen_together.creator_id = inviter_id;
                                self.listen_together.share_url = share_url;
                                self.listen_together.users = st.users;
                                self.listen_together.last_applied_remote_seq = 0;
                                self.listen_together.last_local_cmd_seq = 0;
                                self.listen_together.last_synced_list_version = 0;
                                self.listen_together.remote_loading_song_id = None;
                                self.listen_together.remote_failed_retry = None;
                                self.listen_together.vip_warning = None;
                                self.listen_together.last_vip_warned_song_id.clear();
                                self.listen_together.last_local_cmd_at = Instant::now();
                                self.start_listen_together_poller();
                                let cur_q = native_player::get_queue_tracks();
                                if !cur_q.is_empty() {
                                    let cur_id = self.smtc.adam_id.clone().unwrap_or_default();
                                    let idx = cur_q
                                        .iter()
                                        .position(|t| {
                                            netease_api::strip_ne_id(&t.effective_adam_id())
                                                == netease_api::strip_ne_id(&cur_id)
                                        })
                                        .unwrap_or(0);
                                    self.report_listen_together_local_play(&cur_q, idx);
                                }
                            }
                            self.listen_together.invited_friend_ids.insert(friend_uid);
                            self.listen_together.status_text =
                                format!("已向「{friend_name}」发送一起听私信邀请");
                            self.set_banner(
                                format!("已向互关好友「{friend_name}」发送一起听私信邀请"),
                                false,
                            );
                            self.refresh_listen_together_vip_warning();
                        }
                        Err(e) => {
                            self.listen_together.status_text = e.clone();
                            self.set_banner(e, true);
                        }
                    }
                }
                AsyncMsg::ListenTogetherShortLinkResolved(res) => {
                    self.listen_together.busy = false;
                    match res {
                        Ok(parsed) => {
                            self.execute_action(UiAction::LtJoinInvite {
                                room_id: parsed.room_id,
                                inviter_id: parsed.inviter_id,
                            });
                        }
                        Err(e) => {
                            self.listen_together.status_text = e.clone();
                            self.set_banner(e, true);
                        }
                    }
                }
                AsyncMsg::ListenTogetherEnded(_res) => {
                    self.listen_together.busy = false;
                    self.stop_listen_together_poller();
                    self.listen_together.in_room = false;
                    self.listen_together.room_id.clear();
                    self.listen_together.share_url.clear();
                    self.listen_together.users.clear();
                    self.listen_together.room_tracks.clear();
                    self.listen_together.invited_friend_ids.clear();
                    self.listen_together.vip_warning = None;
                    self.listen_together.last_vip_warned_song_id.clear();
                    self.listen_together.last_applied_remote_seq = 0;
                    self.listen_together.last_local_cmd_seq = 0;
                    self.listen_together.last_synced_list_version = 0;
                    self.listen_together.remote_loading_song_id = None;
                    self.listen_together.remote_failed_retry = None;
                    self.listen_together.pending_local_track_broadcast = false;
                    self.listen_together.last_synced_song_id.clear();
                    self.listen_together.status_text = "已退出一起听房间".to_string();
                    self.set_banner("已退出网易云一起听房间".to_string(), false);
                }
                AsyncMsg::ListenTogetherRemoteLoadSettled {
                    song_id,
                    remote_seq,
                    ok,
                    error,
                } => {
                    if self
                        .listen_together
                        .remote_loading_song_id
                        .as_ref()
                        .is_some_and(|(lid, _)| lid == &song_id)
                    {
                        self.listen_together.remote_loading_song_id = None;
                    }
                    if ok {
                        self.listen_together.remote_failed_retry = None;
                        self.listen_together.remote_apply_guard_until =
                            Instant::now() + std::time::Duration::from_millis(1800);
                    } else {
                        self.listen_together.remote_failed_retry = Some((
                            song_id,
                            remote_seq,
                            Instant::now() + std::time::Duration::from_secs(15),
                        ));
                        if let Some(msg) = error {
                            if self.listen_together.modal_open {
                                self.listen_together.status_text = msg;
                            }
                        }
                    }
                }
                AsyncMsg::ListenTogetherCommandError { code, message } => {
                    if code == 488 && self.listen_together.in_room {
                        self.stop_listen_together_poller();
                        self.listen_together.in_room = false;
                        self.listen_together.room_id.clear();
                        self.listen_together.share_url.clear();
                        self.listen_together.users.clear();
                        self.listen_together.room_tracks.clear();
                        self.listen_together.vip_warning = None;
                        self.listen_together.last_vip_warned_song_id.clear();
                        self.listen_together.last_applied_remote_seq = 0;
                        self.listen_together.last_local_cmd_seq = 0;
                        self.listen_together.last_synced_list_version = 0;
                        self.listen_together.status_text = "对方已结束一起听房间".to_string();
                        self.set_banner("对方已结束网易云一起听房间".to_string(), false);
                    } else if self.listen_together.modal_open {
                        self.listen_together.status_text = message;
                    }
                }
                AsyncMsg::NetEaseBrowseCategoryLoaded { category, res } => {
                    match res {
                        Ok(cards) if !cards.is_empty() => {
                            self.ne_browse_cat_cards.insert(category, cards);
                        }
                        other => {
                            if let Err(e) = other {
                                crate::logger::warn("netease", &format!("Category failed: {e}"));
                            }
                            self.ne_browse_cat_cards.remove(&category);
                        }
                    }
                }
                AsyncMsg::NetEaseInboxMarkedRead { account, res } => {
                    if account != self.ne_inbox.account {
                        continue;
                    }
                    match res {
                        Ok(()) => {
                            self.set_banner("已将所有网易云消息标为已读".to_string(), false)
                        }
                        Err(e) => {
                            // The counts were cleared at once; they come back with the next poll.
                            self.ne_inbox.last_unread_poll = None;
                            self.set_banner(e, true);
                        }
                    }
                }
                AsyncMsg::NetEaseInboxUnreadLoaded { account, counts } => {
                    if account == self.ne_inbox.account {
                        self.ne_inbox.unread = counts;
                    }
                }
                AsyncMsg::NetEaseInboxConversationsLoaded { account, res } => {
                    if account != self.ne_inbox.account {
                        continue;
                    }
                    let res = res.map(|list| self.ne_inbox.conversations = list);
                    self.ne_inbox.finish_tab_load(0, res);
                }
                AsyncMsg::NetEaseInboxThreadLoaded { account, peer_uid, res } => {
                    if account != self.ne_inbox.account || !self.ne_inbox.is_open_thread(peer_uid) {
                        continue;
                    }
                    self.ne_inbox.thread_loading = false;
                    match res {
                        Ok(msgs) => {
                            self.ne_inbox.thread_messages = msgs;
                            self.ne_inbox.scroll_to_end = true;
                        }
                        Err(e) => {
                            self.set_banner(format!("加载私信失败：{e}"), true);
                        }
                    }
                }
                AsyncMsg::NetEaseInboxSendFinished { account, peer_uid, text, res } => {
                    if account != self.ne_inbox.account {
                        continue;
                    }
                    self.ne_inbox.sending = false;
                    match res {
                        Ok(()) => {
                            let now_ms = (current_unix_sec() as i64) * 1000;
                            if self.ne_inbox.is_open_thread(peer_uid) {
                                self.ne_inbox.thread_messages.push(netease_api::NePrivateMessageItem {
                                    id: now_ms as u64,
                                    from_uid: self.settings.netease_uid,
                                    to_uid: peer_uid,
                                    text: text.clone(),
                                    time_ms: now_ms,
                                    is_self: true,
                                    invite_room_id: listen_together::parse_invite_input(&text).map(|i| i.room_id),
                                });
                                self.ne_inbox.scroll_to_end = true;
                            }
                            if let Some(conv) = self.ne_inbox.conversations.iter_mut().find(|c| c.user_id == peer_uid) {
                                conv.last_msg_preview = text;
                                conv.last_msg_time_ms = now_ms;
                            }
                        }
                        Err(e) => {
                            self.ne_inbox.give_back_message(peer_uid, text);
                            self.set_banner(format!("发送私信失败：{e}"), true);
                        }
                    }
                }
                AsyncMsg::NetEaseInboxNoticesLoaded { account, tab, res } => {
                    if account != self.ne_inbox.account {
                        continue;
                    }
                    let res = res.map(|list| match tab {
                        1 => self.ne_inbox.comments = list,
                        2 => self.ne_inbox.mentions = list,
                        _ => self.ne_inbox.notices = list,
                    });
                    self.ne_inbox.finish_tab_load(tab, res);
                }
                AsyncMsg::NetEasePlaylistCreated(res) => {
                    self.ne_inbox.create_playlist_busy = false;
                    match res {
                        Ok((_pid, name)) => {
                            self.ne_inbox.create_playlist_open = false;
                            self.ne_inbox.create_playlist_name.clear();
                            self.set_banner(format!("已创建歌单“{name}”"), false);
                            self.dispatch_sidebar_playlists_fetch(true);
                        }
                        Err(e) => {
                            self.set_banner(format!("创建歌单失败：{e}"), true);
                            // It may exist all the same when only the answer was lost.
                            self.dispatch_sidebar_playlists_fetch(true);
                        }
                    }
                }
                AsyncMsg::NetEaseLikedIdsLoaded(ids) => {
                    self.netease_liked_ids = ids;
                }
                AsyncMsg::NetEaseLikeFailed {
                    song_id,
                    revert_to,
                    error,
                } => {
                    if revert_to {
                        self.netease_liked_ids.insert(song_id);
                    } else {
                        self.netease_liked_ids.remove(&song_id);
                    }
                    self.set_banner(error, true);
                }
                AsyncMsg::AmFavoritedIdsLoaded(ids) => {
                    self.am_favorited_ids.extend(ids);
                }
                AsyncMsg::AmFavoriteFailed {
                    song_id,
                    revert_to,
                    error,
                } => {
                    if revert_to {
                        self.am_favorited_ids.insert(song_id.clone());
                        self.liked_track_ids_optimistic.insert(song_id);
                    } else {
                        self.am_favorited_ids.remove(&song_id);
                        self.liked_track_ids_optimistic.remove(&song_id);
                    }
                    self.set_banner(error, true);
                }
                AsyncMsg::AmAutoAddPendingCountUpdated(cnt) => {
                    self.am_auto_add_pending_count = cnt;
                }
                AsyncMsg::AmPendingSyncUpserted(entry) => {
                    am_import::upsert_pending_sync_entry(&mut self.am_pending_sync, entry);
                    sync_am_pending_runtime_paths(&self.am_pending_sync);
                    self.save_pending_sync_if_live();
                    self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                    self.lib_songs_rev = self.lib_songs_rev.wrapping_add(1);
                    self.downloads_rev = self.downloads_rev.wrapping_add(1);
                    self.refresh_am_auto_add_pending_count_async();
                }
                AsyncMsg::AmVirtualPlaylistCreated(vpl) => {
                    if !self.am_virtual_playlists.iter().any(|p| p.id == vpl.id) {
                        self.am_virtual_playlists.push(vpl);
                        self.save_virtual_playlists_if_live();
                        self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
                    }
                }
                AsyncMsg::AmPlaylistTracksMutated {
                    playlist_id,
                    notice,
                } => {
                    self.invalidate_am_library_caches(std::slice::from_ref(&playlist_id), false);
                    self.set_banner(notice, false);
                    if let PageRoute::ContainerDetail {
                        ref kind,
                        ref id,
                        ref title_hint,
                    } = self.route
                    {
                        if id == &playlist_id && !am_import::is_virtual_playlist_id(id) {
                            let (k, i, t) = (kind.clone(), id.clone(), title_hint.clone());
                            self.fetch_container_detail_ex(k, i, t, true);
                        }
                    }
                }
                AsyncMsg::AmSidebarPlaylistsCacheRefreshed { epoch, cards } => {
                    if self.has_am_user_token()
                        && epoch == runtime_ctx::am_account_epoch()
                    {
                        let filtered: Vec<MediaCardItem> = cards
                            .into_iter()
                            .filter(|c| {
                                is_sidebar_playlist_kind_for_backend(
                                    &c.kind,
                                    PlaybackBackend::AppleMusicNative,
                                )
                            })
                            .collect();
                        if !filtered.is_empty() {
                            self.playlist_cache.upsert_sidebar_for(
                                PlaybackBackend::AppleMusicNative,
                                &filtered,
                                current_unix_sec(),
                            );
                            self.save_playlist_cache_async();
                            if self.settings.playback_backend.is_apple_music() {
                                self.lib_cards
                                    .insert("playlists".to_string(), filtered.clone());
                                self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
                                self.sidebar_playlists = filtered;
                            }
                        }
                    }
                }
                AsyncMsg::AmSyncEntryStatusUpdated {
                    entry_id,
                    status,
                    synced_lib_id,
                    linked_playlist_ids,
                    auto_add_filename,
                    last_error,
                } => {
                    let mut affected_pls: Vec<String> = Vec::new();
                    let mut verified_now = false;
                    if let Some(ent) = self.am_pending_sync.iter_mut().find(|e| e.id == entry_id) {
                        if synced_lib_id.is_some() {
                            ent.synced_lib_id = synced_lib_id;
                        }
                        if let Some(fname) = auto_add_filename {
                            if !fname.trim().is_empty() {
                                ent.auto_add_filename = fname;
                            }
                        }
                        if let Some(err) = last_error {
                            ent.last_error = err;
                        } else if status != am_import::AmSyncVerifyStatus::PendingLocal
                            && !matches!(status, am_import::AmSyncVerifyStatus::VerifyFailed(_))
                        {
                            ent.last_error.clear();
                        }
                        for lpid in &linked_playlist_ids {
                            ent.mark_playlist_linked(lpid);
                            affected_pls.push(lpid.clone());
                        }
                        // Merge by key without wiping live `target_playlists` added mid-sync!
                        // Never mark `VerifiedSynced` if any live cloud playlist is still unlinked!
                        if status == am_import::AmSyncVerifyStatus::VerifiedSynced
                            && !ent.all_cloud_playlists_linked()
                        {
                            ent.status = am_import::AmSyncVerifyStatus::LocalIngestedAwaitingCloud;
                        } else {
                            ent.status = status;
                        }
                        if ent.status == am_import::AmSyncVerifyStatus::VerifiedSynced {
                            verified_now = true;
                            for (pid, _) in &ent.target_playlists {
                                affected_pls.push(pid.clone());
                            }
                            let has_virtual_targets = ent
                                .target_playlists
                                .iter()
                                .any(|(p, _)| am_import::is_virtual_playlist_id(p));
                            if !has_virtual_targets && !ent.staged_path.trim().is_empty() {
                                let staged_to_remove = ent.staged_path.clone();
                                self.rt.spawn(async move {
                                    let _ = tokio::task::spawn_blocking(move || {
                                        let _ = am_import::remove_staging_file_if_owned(
                                            &staged_to_remove,
                                        );
                                    })
                                    .await;
                                });
                            }
                        }
                    }
                    self.am_pending_sync.retain(|e| {
                        let has_virtual_targets = e
                            .target_playlists
                            .iter()
                            .any(|(p, _)| am_import::is_virtual_playlist_id(p));
                        !(e.status == am_import::AmSyncVerifyStatus::VerifiedSynced
                            && e.all_cloud_playlists_linked()
                            && !has_virtual_targets)
                    });
                    sync_am_pending_runtime_paths(&self.am_pending_sync);
                    self.save_pending_sync_if_live();
                    self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                    self.lib_songs_rev = self.lib_songs_rev.wrapping_add(1);
                    self.downloads_rev = self.downloads_rev.wrapping_add(1);
                    if verified_now || !affected_pls.is_empty() {
                        self.invalidate_am_library_caches(&affected_pls, verified_now);
                    }
                }
                AsyncMsg::AmSyncVerifyProgress { status_text } => {
                    self.am_sync_status_text = Some(status_text.clone());
                    self.set_banner(status_text, false);
                }
                AsyncMsg::AmSyncVerifyFinished {
                    verified_count,
                    local_only_count: _,
                    failed_count: _,
                    playlist_linked_count,
                    playlist_id,
                    mut affected_playlist_ids,
                    summary,
                    is_err,
                } => {
                    self.am_sync_running = false;
                    self.am_sync_abort = None;
                    self.am_sync_cancel = None;
                    self.am_sync_status_text = None;
                    self.am_sync_last_report = Some((summary.clone(), !is_err));
                    // Defensively ensure no entry remains stranded in `Syncing` after any sync exit path
                    for e in &mut self.am_pending_sync {
                        if e.status == am_import::AmSyncVerifyStatus::Syncing {
                            e.status = am_import::AmSyncVerifyStatus::PendingLocal;
                        }
                    }
                    self.am_pending_sync.retain(|e| {
                        let has_virtual_targets = e
                            .target_playlists
                            .iter()
                            .any(|(p, _)| am_import::is_virtual_playlist_id(p));
                        !(e.status == am_import::AmSyncVerifyStatus::VerifiedSynced
                            && e.all_cloud_playlists_linked()
                            && !has_virtual_targets)
                    });
                    sync_am_pending_runtime_paths(&self.am_pending_sync);
                    self.save_pending_sync_if_live();
                    self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                    self.lib_songs_rev = self.lib_songs_rev.wrapping_add(1);
                    self.downloads_rev = self.downloads_rev.wrapping_add(1);
                    self.refresh_am_auto_add_pending_count_async();
                    self.set_banner(summary, is_err);

                    if let Some(ref pid) = playlist_id {
                        if !affected_playlist_ids.iter().any(|x| x == pid) {
                            affected_playlist_ids.push(pid.clone());
                        }
                    }
                    if verified_count > 0 || playlist_linked_count > 0 {
                        self.invalidate_am_library_caches(&affected_playlist_ids, true);
                        if self.route == PageRoute::LibDownloads {
                            self.fetch_library_route(&PageRoute::LibDownloads);
                        } else if self.route == PageRoute::LibSongs {
                            self.fetch_library_route(&PageRoute::LibSongs);
                        } else if let PageRoute::ContainerDetail {
                            ref kind,
                            ref id,
                            ref title_hint,
                        } = self.route
                        {
                            if !am_import::is_virtual_playlist_id(id)
                                && (affected_playlist_ids.iter().any(|p| p == id)
                                    || kind.contains("playlist"))
                            {
                                let (k, i, t) = (kind.clone(), id.clone(), title_hint.clone());
                                self.fetch_container_detail_ex(k, i, t, true);
                            }
                        }
                    }
                }
                AsyncMsg::LocalAmUploadDone {
                    ok_count,
                    fail_count,
                    skipped_existing_count,
                    first_title,
                    err_summary,
                } => {
                    self.local_am_upload_running = false;
                    self.refresh_am_auto_add_pending_count_async();
                    if ok_count == 0 && skipped_existing_count > 0 {
                        self.set_banner(
                            "所选歌曲已在资料库中".to_string(),
                            false,
                        );
                    } else if ok_count == 0 {
                        let msg = err_summary.unwrap_or_else(|| "上传失败".to_string());
                        self.set_banner(msg, true);
                    } else {
                        let exist_note = if skipped_existing_count > 0 {
                            format!("，{skipped_existing_count} 首已存在")
                        } else {
                            String::new()
                        };
                        let label = if ok_count == 1 && !first_title.is_empty() {
                            format!(
                                "《{first_title}》已就绪，在“已下载”中同步后可用{exist_note}"
                            )
                        } else if fail_count > 0 {
                            format!(
                                "{ok_count} 首已就绪，{fail_count} 首失败，在“已下载”中同步后可用{exist_note}"
                            )
                        } else {
                            format!(
                                "{ok_count} 首已就绪，在“已下载”中同步后可用{exist_note}"
                            )
                        };
                        self.set_banner(label, false);
                    }
                }
                AsyncMsg::NetEasePersonalFmBatchLoaded {
                    gen,
                    is_initial,
                    result,
                } => {
                    self.apply_personal_fm_batch_loaded(gen, is_initial, result);
                }
                AsyncMsg::LocalPlayHistoryLoaded(store) => {
                    // Merge any entries already recorded in the current session ahead of disk entries
                    for (tag, disk_entries) in store.by_backend {
                        let cur = self.play_history_store.by_backend.entry(tag).or_default();
                        if cur.is_empty() {
                            *cur = disk_entries;
                        } else {
                            let existing = std::mem::take(cur);
                            *cur = merge_play_history_entries(
                                existing,
                                &disk_entries,
                                PLAY_HISTORY_MAX_PER_BACKEND,
                            );
                        }
                    }
                    self.recent_history_rev = self.recent_history_rev.wrapping_add(1);
                }
                AsyncMsg::PlayHistoryLoaded { backend, bundle } => {
                    if backend == self.settings.playback_backend {
                        self.recent_history_bundle = bundle;
                        self.recent_history_rev = self.recent_history_rev.wrapping_add(1);
                        self.lib_route_fetched_at.insert(
                            Self::lib_route_cache_key(backend, "recent"),
                            Instant::now(),
                        );
                    }
                }
                AsyncMsg::BackendHomeSectionsLoaded { backend, data } => {
                    if backend == self.settings.playback_backend {
                        let now_ts = Instant::now();
                        let albums: Vec<MediaCardItem> = data
                            .albums
                            .into_iter()
                            .map(platform_card_to_media_card)
                            .collect();
                        let playlists: Vec<MediaCardItem> = data
                            .playlists
                            .into_iter()
                            .map(platform_card_to_media_card)
                            .collect();
                        if self.settings.page_cache_enabled {
                            // Seed empty library slots for instant SWR visual, without marking them fresh
                            // so visiting LibAlbums / LibForYou still fetches real subscribed/personalized items.
                            if !albums.is_empty()
                                && self.lib_cards.get("albums").map(|v| v.is_empty()).unwrap_or(true)
                            {
                                self.lib_cards.insert("albums".to_string(), albums.clone());
                                self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
                            }
                            if !playlists.is_empty()
                                && backend != PlaybackBackend::KuGou
                                && self.lib_cards.get("foryou").map(|v| v.is_empty()).unwrap_or(true)
                            {
                                self.lib_cards.insert("foryou".to_string(), playlists.clone());
                                self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
                            }
                        }
                        self.home_shelves = data
                            .home_sections
                            .iter()
                            .map(HomeSection::to_editorial_shelf)
                            .collect();
                        self.browse_shelves = data
                            .browse_sections
                            .iter()
                            .map(HomeSection::to_editorial_shelf)
                            .collect();
                        self.home_sections = data.home_sections;
                        self.browse_sections = data.browse_sections;
                        self.home_albums = albums;
                        self.home_playlists = playlists;
                        self.home_songs = data.songs;
                        self.home_shelves_rev = self.home_shelves_rev.wrapping_add(1);
                        self.browse_shelves_rev = self.browse_shelves_rev.wrapping_add(1);
                        self.home_fallback_rev = self.home_fallback_rev.wrapping_add(1);
                        self.lib_route_fetched_at
                            .insert(Self::lib_route_cache_key(backend, "home"), now_ts);
                        self.lib_route_fetched_at
                            .insert(Self::lib_route_cache_key(backend, "browse"), now_ts);
                    }
                }
                AsyncMsg::CommentsLoaded {
                    epoch,
                    track_key,
                    result,
                } => {
                    self.comments_modal.ingest(epoch, &track_key, result);
                }
                AsyncMsg::BiliVideoMetaLoaded {
                    epoch,
                    track_id,
                    seamless,
                    res,
                } => {
                    if self.bili_video_stage.open
                        && epoch == self.bili_video_stage.resolve_epoch
                        && track_id == self.bili_video_stage.active_track_id
                    {
                        match res {
                            Ok(meta) => {
                                self.bili_video_stage.active_bvid = meta.bvid.clone();
                                self.bili_video_stage.active_cid = meta.cid;
                                self.drop_other_parts_sponsor_segments();
                                self.bili_video_stage.available_heights =
                                    meta.available_heights.clone();
                                let launch_blocking =
                                    self.bili_video_stage.is_launch_anim_active();
                                let is_playing = self.smtc.status == "Playing"
                                    && !self.playback_loading
                                    && !launch_blocking
                                    && !self.bili_video_stage.awaiting_startup_video_ready;
                                if seamless && self.bili_video_engine.has_frame() {
                                    self.bili_video_engine.switch_stream_seamless(&self.rt, meta);
                                } else {
                                    self.bili_video_engine.start_stream(
                                        &self.rt,
                                        meta,
                                        self.smtc.position_sec,
                                        is_playing,
                                    );
                                }
                            }
                            Err(err) => {
                                if seamless && self.bili_video_engine.has_frame() {
                                    self.set_banner(format!("切换清晰度/编码失败：{err}"), true);
                                } else {
                                    self.bili_video_stage.danmaku_loading = false;
                                    self.bili_video_engine.mark_unavailable(err);
                                }
                            }
                        }
                    }
                }
                AsyncMsg::BiliDanmakuLoaded { epoch, cid, res } => {
                    if epoch == self.bili_video_stage.resolve_epoch
                        && (self.bili_video_stage.active_cid == 0
                            || self.bili_video_stage.active_cid == cid)
                    {
                        self.bili_video_stage.danmaku_loading = false;
                        match res {
                            Ok(items) => {
                                self.bili_video_stage.danmaku_items = items;
                                self.bili_video_stage.danmaku_rev =
                                    self.bili_video_stage.danmaku_rev.wrapping_add(1);
                                self.bili_video_stage.danmaku_error = None;
                            }
                            Err(err) => {
                                self.bili_video_stage.danmaku_error = Some(err);
                            }
                        }
                    }
                }
                AsyncMsg::CacheOverviewLoaded(snapshot) => {
                    self.cache_scan_in_flight = false;
                    self.cache_overview = snapshot;
                }
                AsyncMsg::PlatformCacheCleared {
                    category_id,
                    freed_bytes,
                    snapshot,
                } => {
                    self.cache_scan_in_flight = false;
                    self.cache_overview = snapshot;
                    let freed_str = cache_stats::format_cache_bytes(freed_bytes);
                    let msg = if category_id == "all" {
                        format!("已清理 {freed_str}")
                    } else {
                        format!("已清理 {freed_str}")
                    };
                    self.set_banner(msg, false);
                }
                AsyncMsg::SupportersLoaded(res) => {
                    self.supporters.loading = false;
                    self.supporters.fetched_at = Some(Instant::now());
                    match res {
                        Ok(items) => {
                            self.supporters.items = items;
                            self.supporters.error = None;
                        }
                        Err(err) => {
                            self.supporters.error = Some(err);
                        }
                    }
                }
                AsyncMsg::SupporterAvatarLoaded { key, bytes } => {
                    const MAX_SUPPORTER_AVATARS: usize = 64;
                    if !self.supporters.avatar_bytes.contains_key(&key)
                        && self.supporters.avatar_bytes.len() >= MAX_SUPPORTER_AVATARS
                    {
                        if let Some(evict) = self.supporters.avatar_bytes.keys().next().cloned() {
                            self.supporters.avatar_bytes.remove(&evict);
                        }
                    }
                    self.supporters.avatar_bytes.insert(key.clone(), bytes.clone());
                    if renderer.insert_artwork_bytes(key, &bytes, false)
                        && renderer.has_fading_artwork()
                    {
                        self.art_fading_until =
                            Some(Instant::now() + std::time::Duration::from_millis(210));
                    }
                    if self.settings_hwnd != 0 {
                        unsafe {
                            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                                Some(windows::Win32::Foundation::HWND(
                                    self.settings_hwnd as *mut _,
                                )),
                                None,
                                false,
                            );
                        }
                    }
                }
                AsyncMsg::SupporterAvatarFailed { key } => {
                    self.supporters.requested_avatars.remove(&key);
                }
                AsyncMsg::BiliHomeSeeded { items } => {
                    if !items.is_empty() {
                        let key = BiliHomeTab::Recommend.cache_key();
                        if !self.bili_home.partition_cache.contains_key(&key) {
                            self.bili_home.partition_cache.insert(key, items.clone());
                        }
                        if self.bili_home.active_tab == BiliHomeTab::Recommend
                            && self.bili_home.feed_items.is_empty()
                        {
                            self.bili_home.feed_items = items;
                            self.bili_home.carousel_idx = 0;
                            self.bili_home.carousel_last_advance = Instant::now();
                        }
                    }
                }
                AsyncMsg::BiliHomeFeedLoaded {
                    epoch,
                    tab,
                    append,
                    res,
                } => {
                    if epoch == self.bili_home.feed_epoch && tab == self.bili_home.active_tab {
                        self.bili_home.feed_loading = false;
                        match res {
                            Ok(items) => {
                                self.bili_home.feed_error = None;
                                if matches!(tab, BiliHomeTab::Popular) {
                                    self.bili_home.popular_page =
                                        if append { self.bili_home.popular_page + 1 } else { 1 };
                                }
                                if append {
                                    let mut seen: HashSet<String> = self
                                        .bili_home
                                        .feed_items
                                        .iter()
                                        .map(|v| v.bvid.clone())
                                        .collect();
                                    let mut added = 0usize;
                                    for it in items {
                                        if seen.insert(it.bvid.clone()) {
                                            self.bili_home.feed_items.push(it);
                                            added += 1;
                                        }
                                    }
                                    if added == 0 && matches!(tab, BiliHomeTab::Popular) {
                                        self.bili_home.has_more = false;
                                    }
                                } else {
                                    self.bili_home.has_more = matches!(
                                        tab,
                                        BiliHomeTab::Recommend | BiliHomeTab::Popular
                                    ) && !items.is_empty();
                                    self.bili_home.feed_items = items;
                                    self.bili_home.carousel_idx = 0;
                                    self.bili_home.carousel_last_advance = Instant::now();
                                }
                                let key = tab.cache_key();
                                self.bili_home
                                    .partition_cache
                                    .insert(key, self.bili_home.feed_items.clone());
                            }
                            Err(err) => {
                                self.bili_home.feed_error = Some(err);
                            }
                        }
                    }
                }
                AsyncMsg::BiliMessageUnreadLoaded(unread) => {
                    self.bili_social.unread = unread;
                }
                AsyncMsg::BiliMessagesLoaded { epoch, tab, res } => {
                    if epoch == self.bili_social.msg_epoch && tab == self.bili_social.msg_tab {
                        self.bili_social.msg_loading = false;
                        match res {
                            Ok(items) => {
                                self.bili_social.msg_error = None;
                                self.bili_social.msg_items = items;
                            }
                            Err(err) => {
                                self.bili_social.msg_error = Some(err);
                            }
                        }
                    }
                }
                AsyncMsg::BiliDynamicLoaded { epoch, append, res } => {
                    if epoch == self.bili_social.dyn_epoch {
                        self.bili_social.dyn_loading = false;
                        match res {
                            Ok(page) => {
                                self.bili_social.dyn_error = None;
                                if !page.ups.is_empty() {
                                    self.bili_social.dyn_ups = page.ups;
                                    let vis = self.bili_social.dyn_up_visible_slots.max(1);
                                    let max_off = self.bili_social.dyn_ups.len().saturating_sub(vis);
                                    self.bili_social.dyn_up_page_offset =
                                        self.bili_social.dyn_up_page_offset.min(max_off);
                                }
                                self.bili_social.dyn_offset = page.next_offset;
                                self.bili_social.dyn_has_more = page.has_more;
                                if append {
                                    let mut seen: HashSet<String> = self
                                        .bili_social
                                        .dyn_items
                                        .iter()
                                        .map(|d| d.id.clone())
                                        .collect();
                                    for d in page.items {
                                        if seen.insert(d.id.clone()) {
                                            self.bili_social.dyn_items.push(d);
                                        }
                                    }
                                } else {
                                    self.bili_social.dyn_items = page.items;
                                }
                            }
                            Err(err) => {
                                self.bili_social.dyn_error = Some(err);
                            }
                        }
                    }
                }
                AsyncMsg::BiliFavoriteFoldersLoaded { epoch, res } => {
                    if epoch == self.bili_social.fav_epoch {
                        match res {
                            Ok(folders) => {
                                self.bili_social.fav_error = None;
                                let selected = if !self.bili_social.fav_selected_id.is_empty()
                                    && folders
                                        .iter()
                                        .any(|f| f.id == self.bili_social.fav_selected_id)
                                {
                                    Some(self.bili_social.fav_selected_id.clone())
                                } else {
                                    folders.first().map(|f| f.id.clone())
                                };
                                self.bili_social.fav_folders = folders;
                                if let Some(fid) = selected {
                                    self.fetch_bili_favorite_tracks(fid);
                                } else {
                                    self.bili_social.fav_loading = false;
                                    self.bili_social.fav_tracks.clear();
                                }
                            }
                            Err(err) => {
                                self.bili_social.fav_loading = false;
                                self.bili_social.fav_error = Some(err);
                            }
                        }
                    }
                }
                AsyncMsg::BiliFavoriteTracksLoaded {
                    epoch,
                    folder_id,
                    append,
                    res,
                } => {
                    if epoch == self.bili_social.fav_epoch
                        && folder_id == self.bili_social.fav_selected_id
                    {
                        self.bili_social.fav_loading = false;
                        match res {
                            Ok((tracks, next_page)) => {
                                self.bili_social.fav_error = None;
                                self.bili_social.fav_next_page = next_page;
                                if append {
                                    let known: HashSet<String> = self
                                        .bili_social
                                        .fav_tracks
                                        .iter()
                                        .map(|t| t.id.clone())
                                        .collect();
                                    self.bili_social
                                        .fav_tracks
                                        .extend(tracks.into_iter().filter(|t| !known.contains(&t.id)));
                                } else {
                                    self.bili_social.fav_tracks = tracks;
                                }
                            }
                            Err(err) => {
                                self.bili_social.fav_error = Some(err);
                            }
                        }
                    }
                }
                AsyncMsg::BiliVideoFavStatusLoaded { bvid, favored } => {
                    if self.bili_video_stage.active_bvid == bvid {
                        self.bili_video_stage.is_favored = favored;
                        self.bili_video_stage.fav_busy = false;
                    }
                }
                AsyncMsg::BiliFavDetailMoreLoaded { folder_id, shown, res } => {
                    if self.bili_social.fav_detail_more.folder_id == folder_id {
                        self.bili_social.fav_detail_more.loading = false;
                        self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                    }
                    match res {
                        Ok((tracks, next_page)) => {
                            let open = self.detail_data.as_mut().filter(|d| {
                                d.kind == "bili-fav" && d.id == folder_id && d.tracks.len() == shown
                            });
                            if let Some(detail) = open {
                                let known: HashSet<String> =
                                    detail.tracks.iter().map(|t| t.id.clone()).collect();
                                detail
                                    .tracks
                                    .extend(tracks.into_iter().filter(|t| !known.contains(&t.id)));
                                self.bili_social.fav_detail_more = BiliFavDetailMore {
                                    folder_id,
                                    shown: detail.tracks.len(),
                                    next_page,
                                    loading: false,
                                };
                            }
                        }
                        Err(e) => self.set_banner(e, true),
                    }
                }
                AsyncMsg::BiliFollowingPartsLoaded { track_id, parts } => {
                    // An answer for an earlier card must not replace the current one's.
                    if self.smtc.adam_id.as_deref().is_none_or(|id| fetch::same_bili_video(id, &track_id)) {
                        self.bili_pending_parts = Some((track_id, parts));
                    }
                }
                AsyncMsg::BiliVideoFavRemoveAsk { bvid, folders } => {
                    if self.bili_video_stage.open && self.bili_video_stage.active_bvid == bvid {
                        self.bili_video_stage.is_favored = true;
                        self.bili_video_stage.fav_busy = false;
                        if self.bili_video_stage.confirm.is_none() {
                            self.bili_video_stage.active_popover = None;
                            self.bili_video_stage.confirm =
                                Some(BiliVideoConfirm::RemoveFavorites(folders));
                        }
                    }
                }
                AsyncMsg::BiliVideoPageInfoLoaded { epoch, bvid, res } => {
                    if self.bili_video_stage.open
                        && epoch == self.bili_video_stage.resolve_epoch
                        && (self.bili_video_stage.active_bvid.is_empty()
                            || self.bili_video_stage.active_bvid == bvid)
                    {
                        self.bili_video_stage.page_info_loading = false;
                        match res {
                            Ok(info) => {
                                self.bili_video_stage.followed_up = info.is_following;
                                self.bili_video_stage.liked = info.is_liked;
                                if info.is_coined.is_some() {
                                    self.bili_video_stage.coined = info.is_coined;
                                }
                                if info.is_favored {
                                    self.bili_video_stage.is_favored = true;
                                }
                                if info.video_width > 0 && info.video_height > 0 {
                                    self.bili_video_stage.active_aspect_class =
                                        page_bili_video::classify_bili_video_aspect(
                                            info.video_width,
                                            info.video_height,
                                        );
                                }
                                self.bili_video_stage.page_info = Some(info);
                                self.bili_video_stage.page_info_error = None;
                                self.maybe_schedule_portrait_preload();
                            }
                            Err(err) => {
                                self.bili_video_stage.page_info_error = Some(err);
                            }
                        }
                    }
                }
                AsyncMsg::BiliVideoCommentsLoaded {
                    epoch,
                    sort,
                    append,
                    res,
                } => {
                    if self.bili_video_stage.open
                        && epoch == self.bili_video_stage.comments_epoch
                        && sort == self.bili_video_stage.comments_sort
                    {
                        if !append {
                            self.bili_video_stage.comments_loading = false;
                            self.bili_video_stage.comments_loading_more = false;
                            self.bili_video_stage.comments_more_error = None;
                            self.bili_video_stage.comments_total = res
                                .tab_total(sort)
                                .or(res.hot_total)
                                .or(res.latest_total);
                            self.bili_video_stage.comments_next_offset = res.bili_next_offset;
                            self.bili_video_stage.comments_has_more = res.has_more;
                            self.bili_video_stage.comments_resolved_oid =
                                (!res.resolved_song_id.is_empty()).then_some(res.resolved_song_id);
                            self.bili_video_stage.comments_page = res.page.max(1);
                            self.bili_video_stage.comments = res.items;
                            self.bili_video_stage.comments_error = res.error;
                        } else {
                            self.bili_video_stage.comments_loading_more = false;
                            if let Some(err) = res.error {
                                self.bili_video_stage.comments_more_error = Some(err);
                            } else {
                                self.bili_video_stage.comments_more_error = None;
                                if let Some(tot) = res
                                    .tab_total(sort)
                                    .or(res.hot_total)
                                    .or(res.latest_total)
                                {
                                    self.bili_video_stage.comments_total = Some(tot);
                                }
                                if !res.resolved_song_id.is_empty() {
                                    self.bili_video_stage.comments_resolved_oid =
                                        Some(res.resolved_song_id);
                                }
                                self.bili_video_stage.comments_next_offset = res.bili_next_offset;
                                let mut seen_ids: HashSet<String> = self
                                    .bili_video_stage
                                    .comments
                                    .iter()
                                    .filter(|c| !c.id.is_empty())
                                    .map(|c| c.id.clone())
                                    .collect();
                                let mut added = 0usize;
                                for item in res.items {
                                    if !item.id.is_empty() && !seen_ids.insert(item.id.clone()) {
                                        continue;
                                    }
                                    self.bili_video_stage.comments.push(item);
                                    added += 1;
                                }
                                self.bili_video_stage.comments_page = self
                                    .bili_video_stage
                                    .comments_page
                                    .saturating_add(1)
                                    .max(res.page);
                                self.bili_video_stage.comments_has_more = res.has_more
                                    && added > 0
                                    && self.bili_video_stage.comments.len() < 500;
                            }
                        }
                    }
                }
                AsyncMsg::BiliVideoLikeResult { bvid, liked, err } => {
                    self.bili_video_stage.like_busy = false;
                    if let Some(e) = err {
                        self.set_banner(e, true);
                    } else if self.bili_video_stage.active_bvid == bvid {
                        let prev = self.bili_video_stage.liked;
                        self.bili_video_stage.liked = liked;
                        if liked {
                            self.bili_video_stage.disliked = false;
                        }
                        if prev != liked {
                            if let Some(ref mut info) = self.bili_video_stage.page_info {
                                if liked {
                                    info.like = info.like.saturating_add(1);
                                } else {
                                    info.like = info.like.saturating_sub(1);
                                }
                            }
                        }
                        self.set_banner(
                            if liked { "已点赞" } else { "已取消点赞" }.to_string(),
                            false,
                        );
                    }
                }
                AsyncMsg::BiliVideoCoinStateLoaded { bvid, res } => {
                    if self.bili_video_stage.open && self.bili_video_stage.active_bvid == bvid {
                        self.bili_video_stage.coin_busy = false;
                        match res {
                            Ok(coined) => {
                                self.bili_video_stage.coined = Some(coined);
                                self.execute_action(UiAction::CoinBiliVideo);
                            }
                            Err(e) => {
                                self.set_banner(format!("获取投币状态失败，未投币：{e}"), true);
                            }
                        }
                    }
                }
                AsyncMsg::BiliVideoCoinResult { bvid, coined, err } => {
                    let is_active = self.bili_video_stage.active_bvid == bvid;
                    if is_active {
                        self.bili_video_stage.coin_busy = false;
                    }
                    if let Some(e) = err {
                        // The coin may still have been taken, so ask again before the next try.
                        if is_active {
                            self.bili_video_stage.coined = None;
                        }
                        self.set_banner(e, true);
                    } else if is_active {
                        if coined && self.bili_video_stage.coined != Some(true) {
                            if let Some(ref mut info) = self.bili_video_stage.page_info {
                                info.coin = info.coin.saturating_add(1);
                            }
                        }
                        self.bili_video_stage.coined = Some(coined);
                        self.set_banner("已投币支持".to_string(), false);
                    }
                }
                AsyncMsg::BiliUpFollowResult { mid, followed, err } => {
                    self.bili_video_stage.follow_busy = false;
                    if let Some(e) = err {
                        self.set_banner(e, true);
                    } else {
                        if let Some(ref mut info) = self.bili_video_stage.page_info {
                            if info.owner_mid == mid {
                                self.bili_video_stage.followed_up = followed;
                                info.is_following = followed;
                            }
                        }
                        self.set_banner(
                            if followed { "已关注 UP 主" } else { "已取消关注" }.to_string(),
                            false,
                        );
                    }
                }
                AsyncMsg::BiliDanmakuSent { cid, item, err } => {
                    self.bili_video_stage.danmaku_sending = false;
                    if let Some(e) = err {
                        self.set_banner(e, true);
                    } else {
                        if let Some(dm) = item {
                            if self.bili_video_stage.active_cid == cid {
                                crate::bili_danmaku::insert_danmaku_sorted(
                                    &mut self.bili_video_stage.danmaku_items,
                                    dm,
                                );
                                self.bili_video_stage.danmaku_rev =
                                    self.bili_video_stage.danmaku_rev.wrapping_add(1);
                                self.bili_video_stage.danmaku_enabled = true;
                                self.bili_video_stage.danmaku_input.clear();
                            }
                        }
                        self.set_banner("弹幕发送成功".to_string(), false);
                    }
                }
                AsyncMsg::BiliSponsorSegmentsLoaded {
                    epoch,
                    bvid,
                    cid,
                    segments,
                } => {
                    if self.bili_video_stage.open
                        && epoch == self.bili_video_stage.resolve_epoch
                        && (self.bili_video_stage.active_bvid.is_empty()
                            || self.bili_video_stage.active_bvid == bvid)
                        && (cid == 0
                            || self.bili_video_stage.active_cid == 0
                            || self.bili_video_stage.active_cid == cid)
                    {
                        self.bili_video_stage.sponsor_segments = segments;
                        self.drop_other_parts_sponsor_segments();
                    }
                }
                AsyncMsg::BiliCloudDanmakuFiltersLoaded(res) => {
                    self.bili_video_stage.dm_cloud_sync_busy = false;
                    match res {
                        Ok(rules) => {
                            let mut existing: HashSet<String> = self
                                .settings
                                .bili_danmaku_blocklist
                                .iter()
                                .cloned()
                                .collect();
                            for rule in rules {
                                let trimmed = rule.trim().to_string();
                                if !trimmed.is_empty() && existing.insert(trimmed.clone()) {
                                    self.settings.bili_danmaku_blocklist.push(trimmed);
                                }
                            }
                            self.sync_bili_danmaku_blocklist_cache();
                            if self.wake_hwnd != 0 {
                                self.save_settings();
                            }
                            self.set_banner("已同步云端弹幕屏蔽词".to_string(), false);
                        }
                        Err(e) => {
                            self.set_banner(e, true);
                        }
                    }
                }
            }
            changed |= shown.is_some() && shown != self.steady_playback();
            // Enforce a 10ms per-frame soft budget after processing at least 1 message so heavy
            // async bursts never hold `UiStage::Drain` across frames.
            if drain_start.elapsed() >= std::time::Duration::from_millis(10) {
                drain_budget_hit = true;
                break;
            }
        }
        if drain_budget_hit && self.wake_hwnd != 0 {
            Self::post_ui_wake(self.wake_hwnd);
        }

        // Budget synchronous WIC decoding for `ArtworkBytes` to max 4 decodes/frame (hero prioritized)
        let mut sync_art_decodes = 0usize;
        while sync_art_decodes < 4 {
            if sync_art_decodes > 0
                && drain_start.elapsed() >= std::time::Duration::from_millis(10)
            {
                break;
            }
            let Some((url, hero, bytes)) = self.pending_art_bytes.pop_front() else {
                break;
            };
            sync_art_decodes += 1;
            changed = true;
            if renderer.insert_artwork_bytes(url, &bytes, hero) && renderer.has_fading_artwork() {
                self.art_fading_until =
                    Some(Instant::now() + std::time::Duration::from_millis(210));
            }
        }
        if !self.pending_art_bytes.is_empty() && self.wake_hwnd != 0 {
            Self::post_ui_wake(self.wake_hwnd);
        }

        // Poll active QQ / WeChat QR login session every ~2s while awaiting confirmation
        if self.wake_hwnd != 0 && !self.qq_qr_poll_in_flight {
            if let Some(ref sess) = self.qq_qr_session {
                if matches!(
                    sess.status,
                    qq_api::QQQrStatus::Waiting | qq_api::QQQrStatus::Scanned
                ) && self.qq_qr_last_poll.elapsed() >= std::time::Duration::from_secs(2)
                {
                    self.qq_qr_poll_in_flight = true;
                    self.qq_qr_last_poll = Instant::now();
                    let sess_clone = sess.clone();
                    let qrsig = sess.qrsig.clone();
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let res = qq_api::poll_qq_qr_session(&sess_clone).await;
                        let _ = tx.send(AsyncMsg::QQQrPolled(qrsig, res));
                        Self::post_ui_wake(hwnd);
                    });
                }
            }
        }

        // Time-budgeted GPU artwork texture upload burst: at least 4/frame, up to 12/frame while
        // elapsed upload time stays under 3.5ms (drains visible 24-card grids in ~2 frames!)
        let cur_art_epoch = self.art_epoch.load(std::sync::atomic::Ordering::Acquire);
        let upload_budget_start = Instant::now();
        let mut uploads_this_frame = 0usize;
        while uploads_this_frame < 12
            && (uploads_this_frame < 4
                || upload_budget_start.elapsed() < std::time::Duration::from_micros(3500))
        {
            let Some((req_key, url, hero, req_epoch, decoded)) =
                self.pending_art_uploads.pop_front()
            else {
                break;
            };
            if req_epoch != cur_art_epoch {
                let is_pinned_hero = hero && {
                    let stem = am_api::artwork_canonical_stem_ref(&url);
                    self.smtc.artwork_url.as_deref().is_some_and(|u| {
                        !u.is_empty() && am_api::artwork_canonical_stem_ref(u) == stem
                    }) || self.pending_detail_artwork.as_deref().is_some_and(|u| {
                        !u.is_empty() && am_api::artwork_canonical_stem_ref(u) == stem
                    })
                };
                if !is_pinned_hero {
                    continue;
                }
            }
            uploads_this_frame += 1;
            changed = true;
            // Record requested tier dim so natively smaller JPEGs never re-fetch in a loop
            if let Some(dim_str) = req_key.split(':').nth(1) {
                if let Ok(req_dim) = dim_str.parse::<u32>() {
                    if self.art_attempted_dims.len() >= 2048 {
                        self.art_attempted_dims.clear();
                    }
                    let stem = am_api::artwork_canonical_stem_ref(&url);
                    let entry = self
                        .art_attempted_dims
                        .entry(stem.to_string())
                        .or_insert(0);
                    if req_dim > *entry {
                        *entry = req_dim;
                    }
                }
            }
            if renderer.upload_decoded_artwork(url, decoded, hero) && renderer.has_fading_artwork() {
                self.art_fading_until =
                    Some(Instant::now() + std::time::Duration::from_millis(210));
            }
        }
        if !self.pending_art_uploads.is_empty() && self.wake_hwnd != 0 {
            Self::post_ui_wake(self.wake_hwnd);
        }

        // Fallback debounced live search check (primary trigger is async `SearchDebounceDue` timer with 0% idle redraws)
        if let Some(typed_at) = self.last_search_typed {
            if typed_at.elapsed() >= std::time::Duration::from_millis(220) {
                self.last_search_typed = None;
                self.search_debounce_abort = None;
                let q = self.search_query.trim().to_string();
                if !q.is_empty() && q != self.last_dispatched_query {
                    self.dispatch_typed_search(q);
                }
            }
        }

        // Auto-expire banner after configured duration; freeze countdown while hovered.
        if let Some((_, _, at)) = &mut self.banner_text {
            if self.banner_hovered {
                let now = Instant::now();
                if let Some(prev) = self.banner_hover_last_at.replace(now) {
                    if let Some(delta) = now.checked_duration_since(prev) {
                        if let Some(shifted) = at.checked_add(delta) {
                            *at = shifted;
                        }
                    }
                }
            } else {
                self.banner_hover_last_at = None;
                let dur_ms = self.banner_duration_ms.max(1500);
                if at.elapsed() >= std::time::Duration::from_millis(dur_ms) {
                    self.banner_text = None;
                    changed = true;
                }
            }
        } else {
            self.banner_hover_last_at = None;
        }

        // Surface any re-entrant lock, lock timeout, or poisoned lock fault immediately as a red banner
        while let Some(fault_msg) = crate::sync_guard::take_lock_fault_banner() {
            if self.playback_loading {
                self.playback_loading = false;
                self.playback_loading_started = None;
                self.playback_loading_track_id = None;
                self.playback_loading_container_id = None;
            }
            self.set_banner(fault_msg, true);
            changed = true;
        }

        self.append_bili_following_parts();
        self.sync_desktop_lyrics();

        changed
    }

    pub fn set_banner(&mut self, msg: String, is_err: bool) {
        self.set_banner_with_duration(msg, is_err, BANNER_DEFAULT_DURATION_MS);
    }

    fn clear_token_failure_banner(&mut self) {
        let is_token_failure = self.banner_text.as_ref().is_some_and(|(msg, is_err, _)| {
            *is_err && msg.starts_with("已登录 Apple ID，但令牌获取失败")
        });
        if is_token_failure {
            self.banner_text = None;
            self.banner_hovered = false;
            self.banner_can_expand = false;
            self.banner_hover_last_at = None;
        }
    }

    pub(in crate::app_ui) fn set_banner_with_duration(&mut self, msg: String, is_err: bool, duration_ms: u64) {
        self.banner_duration_ms = duration_ms.max(1500);
        let replaces = self
            .banner_text
            .as_ref()
            .is_some_and(|(old, old_err, _)| *old != msg || *old_err != is_err);
        if replaces && !self.settings.reduce_motion && self.banner_toast_spring.value > 0.5 {
            self.banner_swap_t = 0.0;
        }
        self.banner_text = Some((msg, is_err, Instant::now()));
        self.banner_hovered = false;
        self.banner_can_expand = false;
        self.banner_hover_last_at = None;
        self.banner_expand_spring.snap(0.0);
    }

    /// Ingests newly recorded Apple Music playback command/state mismatch events.
    /// Strictly pops top warning banners only for the first 3 occurrences per session;
    /// from the 4th occurrence onward, only updates the unread badge & Settings diagnostic panel.
    pub fn ingest_playback_mismatches(&mut self, events: Vec<PlaybackMismatchEvent>) -> bool {
        if events.is_empty() {
            return false;
        }
        for ev in events {
            if ev.id != 0 {
                if let Some(pos) = self
                    .recent_playback_mismatches
                    .iter()
                    .position(|existing| existing.id == ev.id)
                {
                    self.recent_playback_mismatches.remove(pos);
                }
            }
            self.recent_playback_mismatches.push(ev.clone());
            if self.recent_playback_mismatches.len() > 10 {
                let excess = self.recent_playback_mismatches.len() - 10;
                self.recent_playback_mismatches.drain(0..excess);
            }
            self.playback_mismatch_unread_count =
                self.playback_mismatch_unread_count.saturating_add(1);
            if self.playback_mismatch_toast_count < PLAYBACK_MISMATCH_MAX_TOASTS {
                self.playback_mismatch_toast_count += 1;
                let msg = Self::format_playback_mismatch_banner(&ev);
                self.set_banner_with_duration(msg, true, BANNER_MISMATCH_DURATION_MS);
            }
        }
        self.settled_home_baseline_valid = false;
        true
    }

    pub(in crate::app_ui) fn format_playback_mismatch_banner(ev: &PlaybackMismatchEvent) -> String {
        if ev.is_agent_outdated {
            "播放异常，建议更新 Apple Music".to_string()
        } else if ev.kind == "play_track_mismatch" {
            "播放的歌曲与所选不一致".to_string()
        } else if ev.kind == "skip_noop" {
            "未能切换歌曲，请重试".to_string()
        } else if ev.err_code != 0 {
            format!("播放失败，请重试（{}）", ev.err_code)
        } else {
            "播放异常，请重试".to_string()
        }
    }

    pub(in crate::app_ui) fn format_amp_compat_verify_banner(report: &AmpCompatReport) -> (String, bool) {
        if !report.installed {
            return (
                "未安装 Apple Music".to_string(),
                true,
            );
        }
        if report.package_version.is_none() && report.agent_file_version.is_none() {
            return ("无法识别 Apple Music 版本，已使用兼容模式".to_string(), false);
        }
        let ver = report
            .package_version
            .map(|v| format!("Apple Music {v}"))
            .unwrap_or_else(|| report.version_display());
        let msg = if report.is_outdated {
            format!("{ver} 版本较旧，已使用兼容模式。建议更新至 1.1792 或更高版本")
        } else {
            format!("{ver}，兼容性正常")
        };
        (msg, false)
    }

    pub(in crate::app_ui) fn format_track_id_pair(title: &str, adam_id: &str) -> String {
        let t = title.trim();
        let id = adam_id.trim();
        match (!t.is_empty(), !id.is_empty()) {
            (true, true) => format!("{t} (ID: {id})"),
            (true, false) => t.to_string(),
            (false, true) => format!("ID: {id}"),
            (false, false) => "—".to_string(),
        }
    }

    pub fn reset_playhead_startup_floor(&mut self, arm_now: bool) {
        self.playhead_startup_floor_sec = 0.0;
        self.track_started_at = arm_now.then(Instant::now);
    }

    pub fn apply_playhead_startup_monotonic_floor(
        &mut self,
        incoming_pos: f64,
        is_playing: bool,
    ) -> f64 {
        let pos = if incoming_pos.is_finite() {
            incoming_pos.max(0.0)
        } else {
            0.0
        };
        if !is_playing {
            return pos;
        }
        let Some(started) = self.track_started_at else {
            return pos;
        };
        if started.elapsed() >= std::time::Duration::from_millis(3500) {
            self.track_started_at = None;
            self.playhead_startup_floor_sec = 0.0;
            return pos;
        }
        if pos < self.playhead_startup_floor_sec
            && (self.playhead_startup_floor_sec - pos) < 1.8
        {
            self.playhead_startup_floor_sec
        } else {
            if pos > self.playhead_startup_floor_sec {
                self.playhead_startup_floor_sec = pos;
            }
            pos
        }
    }

    pub fn begin_optimistic_playback_loading(
        &mut self,
        track: Option<&AgentTrackInput>,
        container_id: Option<String>,
    ) {
        if !self.playback_loading {
            self.loading_replaces = Some((
                smtc_meta_key(&self.smtc.title, &self.smtc.artist),
                self.live_position(),
            ));
        }
        self.playback_loading = true;
        self.playback_loading_started = Some(Instant::now());
        self.playback_loading_container_id = container_id;
        self.loading_cmd_epoch = if self.settings.playback_backend == PlaybackBackend::AppleMusicWeb {
            am_agent::current_play_cmd_epoch()
        } else {
            am_agent::prepare_optimistic_play_epoch()
        };
        self.smtc_optimistic_seek = None;
        self.seek_antibounce_lock = None;
        self.native_seek_wait_seq = 0;
        self.optimistic_pause_until = None;
        self.post_resume_sync_until = None;
        self.smtc_anchor_calibrated = false;
        self.last_smtc_timeline_univ = 0;
        self.reset_playhead_startup_floor(true);
        if let Some(tr) = track {
            let aid = if tr.id.starts_with("ne:")
                || tr.id.starts_with("qq:")
                || tr.id.starts_with("kg:")
                || tr.id.starts_with(am_import::AM_PENDING_ID_PREFIX)
                || tr.id.starts_with("local:")
                || tr.id.starts_with("webdav:")
                || tr.id.starts_with("subsonic:")
                || tr.id.starts_with("bili:")
            {
                tr.id.clone()
            } else {
                tr.effective_adam_id()
            };
            self.playback_loading_track_id = if aid.is_empty() {
                None
            } else {
                Some(aid.clone())
            };
            self.smtc.adam_id = if aid.is_empty() { None } else { Some(aid) };
            let same_song = smtc_meta_key(&self.smtc.title, &self.smtc.artist)
                == smtc_meta_key(&tr.name, &tr.artist_name);
            self.smtc.title = tr.name.clone();
            self.smtc.artist = tr.artist_name.clone();
            self.smtc.album = tr.album_name.clone();
            // Always replace cover & clear stale SMTC thumbnail bytes immediately on optimistic switch
            // so a new track lacking artwork NEVER displays the outgoing song's cover!
            self.smtc.artwork_url = tr.artwork_url.clone();
            self.smtc.thumbnail_base64 = None;
            self.smtc_pub_thumb_key.clear();
            self.smtc.duration_sec = tr.duration_sec;
            self.smtc.position_sec = 0.0;
            self.smtc.status = "Paused".to_string();
            self.smtc.backend_mode = if tr.id.starts_with(am_import::AM_PENDING_ID_PREFIX) {
                "am-pending".to_string()
            } else {
                self.effective_playing_backend().mode_tag().to_string()
            };
            self.playhead_anchor_sec = 0.0;
            self.playhead_anchor_inst = Instant::now();

            // Pre-fetch synced lyrics in parallel with audio stream buffering (`prepare_optimistic_play_epoch`
            // ensures `get_store_lyrics_via_agent` waits briefly for cold-start AMPLibraryAgent Command 5023 TTML!)
            let new_key = lyrics::make_lyrics_cache_key(
                self.smtc.adam_id.as_deref(),
                &self.smtc.title,
                &self.smtc.artist,
            );
            if !self.smtc.title.is_empty() && new_key != self.current_lyrics_key {
                self.current_lyrics_key = new_key.clone();
                self.apply_remembered_lyrics_offset(&new_key, !same_song);
                self.latch_lyrics_cover_clarity_for_track(&new_key);
                self.dispatch_lyrics_fetch(
                    new_key,
                    self.smtc.adam_id.clone(),
                    self.smtc.title.clone(),
                    self.smtc.artist.clone(),
                    self.smtc.album.clone(),
                    self.smtc.duration_sec,
                    false,
                );
            }
        } else {
            self.playback_loading_track_id = None;
            if self.bili_video_stage.open || native_player::is_bili_video_hold_audio() {
                self.smtc.status = "Paused".to_string();
                self.smtc.position_sec = 0.0;
                self.playhead_anchor_sec = 0.0;
                self.playhead_anchor_inst = Instant::now();
            }
        }
    }

    /// What the window shows of the current song apart from its position. `None` unless it is
    /// simply playing.
    fn steady_playback(&self) -> Option<SmtcState> {
        (self.smtc.status == "Playing" && !self.playback_loading).then(|| SmtcState {
            position_sec: 0.0,
            timeline_updated_univ: 0,
            position_is_calibrated: false,
            ..self.smtc.clone()
        })
    }

    pub fn on_playback_state_changed(&mut self, mut st: SmtcState) {
        // Strictly accept updates ONLY from the currently active playing engine (not the browse view!),
        // so playing NetEase/Local inline under Apple Music OR switching browse source never drops updates!
        let active_be = self.effective_playing_backend();
        if !st.backend_mode.is_empty() {
            let mode_matches = match active_be {
                PlaybackBackend::AppleMusicNative => {
                    matches!(st.backend_mode.as_str(), "agent" | "smtc" | "")
                }
                PlaybackBackend::AppleMusicWeb => st.backend_mode == "web-am",
                PlaybackBackend::NetEase => st.backend_mode == "netease",
                PlaybackBackend::QQMusic => st.backend_mode == "qqmusic",
                PlaybackBackend::KuGou => st.backend_mode == "kugou",
                PlaybackBackend::Local => matches!(st.backend_mode.as_str(), "local" | "am-pending"),
                PlaybackBackend::Bilibili => st.backend_mode == "bilibili",
                PlaybackBackend::Spotify => st.backend_mode == "spotify",
                PlaybackBackend::CustomSource => st.backend_mode == "custom-source",
                PlaybackBackend::ApplePodcasts => st.backend_mode == "podcasts",
                PlaybackBackend::ExternalSmtc => {
                    matches!(st.backend_mode.as_str(), "smtc" | "")
                }
            };
            if !mode_matches {
                return;
            }
        }
        if self.pending_hybrid_start.is_some() && !self.playback_loading {
            // The engine reports its own idle or previous song, not the one waiting to be started.
            if st.status != "Playing" {
                return;
            }
            self.pending_hybrid_start = None;
            self.hybrid_queue_active = false;
            self.hybrid_queue_ver = self.hybrid_queue_ver.wrapping_add(1);
        }
        let was_loading = self.playback_loading;

        let now_entry = Instant::now();
        if self.optimistic_pause_until.is_some_and(|u| now_entry >= u) {
            self.optimistic_pause_until = None;
        }
        if self.post_resume_sync_until.is_some_and(|u| now_entry >= u) {
            self.post_resume_sync_until = None;
        }
        let prev_mk = smtc_meta_key(&self.smtc.title, &self.smtc.artist);
        let cur_mk = smtc_meta_key(&st.title, &st.artist);
        let track_meta_changed =
            !st.title.is_empty() && !self.smtc.title.is_empty() && cur_mk != prev_mk;
        let same_song = !track_meta_changed && !self.smtc.title.is_empty() && cur_mk == prev_mk;
        if track_meta_changed {
            self.optimistic_pause_until = None;
            self.post_resume_sync_until = None;
        }

        let live_agent = if active_be == PlaybackBackend::AppleMusicNative {
            am_agent::get_live_agent_playhead_ext()
        } else {
            None
        };
        if self.playback_loading {
            let elapsed_ms = self
                .playback_loading_started
                .map(|t| t.elapsed().as_millis())
                .unwrap_or(9999);

            if elapsed_ms < 5200
                && matches!(st.backend_mode.as_str(), "web-am" | "spotify")
                && self.loading_replaces.as_ref().is_some_and(|(song, at)| {
                    // The same song started over reports from 0:00 again.
                    *song == cur_mk && *at > 2.0 && st.position_sec > *at - 1.0
                })
            {
                return;
            }

            // Adopt resolved `storeAdamID` immediately once `resolved_epoch >= loading_cmd_epoch`
            // (eliminates the 5.2s `0.00s` freeze on `i.xxxx` library tracks & regional store aliases!)
            if let Some((ref agent_aid, _, _, _, resolved_ep)) = live_agent {
                if resolved_ep > 0 && resolved_ep >= self.loading_cmd_epoch {
                    if st.backend_mode == "agent" && st.adam_id != *agent_aid {
                        st = am_agent::get_playback_state();
                    }
                    if let Some(ref resolved_id) = agent_aid {
                        if !resolved_id.is_empty()
                            && st.adam_id.as_deref() == Some(resolved_id.as_str())
                        {
                            self.playback_loading_track_id = Some(resolved_id.clone());
                            self.smtc.adam_id = Some(resolved_id.clone());
                        }
                    }
                } else if elapsed_ms < 5200 {
                    let want_match = self
                        .playback_loading_track_id
                        .as_deref()
                        .is_some_and(|w| st.adam_id.as_deref() == Some(w));
                    if !want_match {
                        return;
                    }
                }
            }

            if let Some(ref want_aid) = self.playback_loading_track_id {
                let epoch_resolved = live_agent
                    .as_ref()
                    .is_some_and(|(_, _, _, _, ep)| *ep > 0 && *ep >= self.loading_cmd_epoch);
                let is_native_or_managed = is_native_player_tag(&st.backend_mode)
                    || matches!(st.backend_mode.as_str(), "web-am" | "spotify");
                let got_match = st.adam_id.as_deref() == Some(want_aid.as_str())
                    || (epoch_resolved && st.backend_mode == "agent")
                    || (is_native_or_managed
                        && (st.status == "Playing"
                            || (st.status == "Paused" && st.position_is_calibrated)));
                let settled_playing =
                    st.status == "Playing" && (st.position_sec > 0.02 || st.position_is_calibrated);
                let settled_paused =
                    is_native_or_managed && st.status == "Paused" && st.position_is_calibrated;
                if got_match && (settled_playing || settled_paused) {
                    self.playback_loading = false;
                    self.playback_loading_started = None;
                    self.playback_loading_track_id = None;
                    self.playback_loading_container_id = None;
                } else if !got_match && elapsed_ms < 5200 {
                    // Ignore stale previous-track polling snapshot while new track is still buffering!
                    return;
                }
            } else if (st.status == "Playing"
                && (st.position_sec > 0.02 || st.position_is_calibrated))
                || (st.status == "Paused" && st.position_is_calibrated)
            {
                self.playback_loading = false;
                self.playback_loading_started = None;
                self.playback_loading_container_id = None;
            }
        }

        // Suppress stale in-flight pre-pause `Playing` polls while the user's optimistic pause window is active.
        let suppress_stale_playing_on_pause =
            same_song && self.optimistic_pause_until.is_some() && st.status == "Playing";
        if suppress_stale_playing_on_pause {
            st.status = "Paused".to_string();
            st.position_sec = self.playhead_anchor_sec;
        }

        let eff_dur = if st.duration_sec > 0.5 {
            st.duration_sec
        } else {
            self.smtc.duration_sec
        };
        let prev_pos = self.smtc.position_sec.max(self.playhead_anchor_sec);
        // Never misclassify pausing near the start of a song (`<= 1.2s`) as natural EOF:
        // when `eff_dur > 4.0`, require the previous playhead to have been near the end (`>= eff_dur - 3.0`)
        // or the incoming position itself to be at the tail (`>= eff_dur - 2.4`).
        let near_end_of = |dur: f64, pos: f64| {
            if dur > 4.0 {
                pos >= dur - 3.0
            } else {
                dur > 0.5 && pos >= dur - 0.5
            }
        };
        // An engine that goes on by itself reports the next song: whether the last one had ended
        // depends on its own length and playhead, not on those of the new song.
        let prev_playhead = if self.smtc.status == "Playing" {
            self.playhead_anchor_sec + self.playhead_anchor_inst.elapsed().as_secs_f64()
        } else {
            0.0
        };
        let prev_ended = near_end_of(self.smtc.duration_sec, prev_pos.max(prev_playhead));
        let ended_by_itself = prev_ended
            && !was_loading
            && self.smtc.status == "Playing"
            && self
                .last_user_nav
                .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(4));
        let advanced_naturally = track_meta_changed && ended_by_itself;
        // Repeat one: a seek to the start would have moved the playhead first.
        let started_over =
            same_song && ended_by_itself && st.status == "Playing" && st.position_sec < 3.0;
        let near_end_cur = if active_be.uses_native_stream_player() && native_player::is_active() {
            // The player knows; a pause close to the end is not an end.
            native_player::ended_naturally()
        } else if track_meta_changed {
            prev_ended
        } else if eff_dur > 4.0 {
            st.position_sec >= eff_dur - 2.4 || prev_pos >= eff_dur - 3.0
        } else {
            eff_dur > 0.5
                && (st.position_sec >= (eff_dur - 0.5).max(0.0)
                    || prev_pos >= (eff_dur - 0.5).max(0.0))
        };

        // Sleep Timer: End-Of-Track trigger (runs BEFORE play_next_queue, hybrid auto-advance, and repeat!)
        let mut sleep_end_of_track_fired = false;
        if let SleepTimerMode::EndOfTrack { ref mut armed_track_key } = self.sleep_timer {
            let new_key = if let Some(ref aid) = st.adam_id {
                if !aid.is_empty() {
                    aid.clone()
                } else {
                    smtc_meta_key(&st.title, &st.artist)
                }
            } else {
                smtc_meta_key(&st.title, &st.artist)
            };
            if armed_track_key.is_empty() {
                if !new_key.is_empty() && st.status == "Playing" {
                    *armed_track_key = new_key;
                }
            } else if !self.playback_loading {
                let ended_naturally = self.optimistic_pause_until.is_none()
                    && self.smtc.status == "Playing"
                    && st.status != "Playing"
                    && near_end_cur;
                if advanced_naturally || started_over || ended_naturally {
                    sleep_end_of_track_fired = true;
                } else if !new_key.is_empty() && new_key != *armed_track_key {
                    // The user went to another song: the timer now waits for the end of that one.
                    *armed_track_key = new_key;
                    native_player::set_stop_after_current(true);
                }
            }
        }
        if sleep_end_of_track_fired {
            self.sleep_timer = SleepTimerMode::Off;
            native_player::set_stop_after_current(false);
            if let Some(h) = self.sleep_timer_abort.take() {
                h.abort();
            }
            self.control_player("pause", None);
            if st.status == "Playing" {
                // The player that went on by itself has yet to hear of the pause.
                st.status = "Paused".to_string();
            }
            self.set_banner("定时关闭：已暂停播放".to_string(), false);
        }

        let natural_eof = !sleep_end_of_track_fired
            && self.optimistic_pause_until.is_none()
            && self.smtc.status == "Playing"
            && st.status != "Playing"
            && !self.playback_loading
            && !self.smtc.title.is_empty()
            && near_end_cur;

        // Handle "下一首播放" priority queue when current track finishes (supports cross-source tracks too!)
        // An engine that already went on to its own next song is interrupted; `self.smtc` still
        // names the song that ended, so the list resumes behind it.
        let engine_went_on = advanced_naturally
            && !sleep_end_of_track_fired
            && active_be != PlaybackBackend::ExternalSmtc;
        if (natural_eof || engine_went_on) && self.auto_start(|ui| ui.play_queued_next()) {
            return;
        }

        // Unified multi-source hybrid queue auto-advance across playback engines!
        if self.hybrid_queue_active && natural_eof {
            if self.repeat_mode.is_one() {
                if self.hybrid_queue_index < self.hybrid_queue.len() {
                    let idx = self.hybrid_queue_index;
                    self.auto_start(|ui| ui.play_single_hybrid_track_at(idx, None));
                    return;
                }
            } else if self.auto_start(|ui| ui.advance_hybrid_queue(1)) {
                return;
            }
        }

        // Repeat queue/track fallback when natural end of playback is reached
        // (`native_player` and `spotify_player` handle repeat internally; hybrid queue handles repeat above!)
        let effective_repeat = if self.repeat_mode != RepeatMode::Off {
            self.repeat_mode
        } else if self.repeat_on {
            RepeatMode::All
        } else {
            RepeatMode::Off
        };
        if !sleep_end_of_track_fired
            && self.optimistic_pause_until.is_none()
            && !self.hybrid_queue_active
            && effective_repeat.is_active()
            && !active_be.uses_native_stream_player()
            && active_be != PlaybackBackend::Spotify
            && self.smtc.status == "Playing"
            && st.status != "Playing"
            && !self.smtc.title.is_empty()
            && self
                .last_repeat_trigger
                .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(2))
        {
            if near_end_cur {
                self.last_repeat_trigger = Some(Instant::now());
                if effective_repeat.is_one() {
                    self.control_player("seek", Some(0.0));
                    self.control_player("play", None);
                } else if active_be == PlaybackBackend::AppleMusicNative {
                    let q = am_agent::get_queue_tracks();
                    if !q.is_empty() && (am_agent::is_agent_active() || am_agent::is_agent_connected()) {
                        self.auto_start(|ui| {
                            ui.play_tracks_async_for_backend(q, 0, None, Some(active_be))
                        });
                    } else {
                        self.control_player("seek", Some(0.0));
                        self.control_player("play", None);
                    }
                } else {
                    self.control_player("seek", Some(0.0));
                    self.control_player("play", None);
                }
            }
        }

        let is_managed_backend = is_native_player_tag(&st.backend_mode)
            || matches!(st.backend_mode.as_str(), "agent" | "web-am" | "spotify");
        let is_external_smtc = live_agent.is_none() && !is_managed_backend;

        // Compensate sample age accurately across BOTH managed backends (`native_player`,
        // `spotify_player`, `web_am_player`, `agent`) and external SMTC whenever playing & calibrated.
        if let Some(sampled) = st.sampled_at.take() {
            if st.status == "Playing" && (st.position_is_calibrated || st.position_sec > 0.02) {
                let age = sampled.elapsed().as_secs_f64().clamp(0.0, 10.0);
                st.position_sec += age;
                if st.duration_sec > 0.0 {
                    st.position_sec = st.position_sec.min(st.duration_sec);
                }
            }
        }

        // Clamp stale previous-track external SMTC timeline BEFORE catalog/lyrics lookup!
        let mut is_stale_prev_timeline = false;
        if is_external_smtc {
            if track_meta_changed {
                self.smtc_optimistic_seek = None;
                self.native_seek_wait_seq = 0;
                self.smtc_anchor_calibrated = false;
                if self.last_smtc_timeline_univ != 0
                    && st.timeline_updated_univ == self.last_smtc_timeline_univ
                {
                    self.smtc_stale_prev_univ = Some(st.timeline_updated_univ);
                } else {
                    self.smtc_stale_prev_univ = None;
                }
            } else if self
                .smtc_stale_prev_univ
                .is_some_and(|u| st.timeline_updated_univ != u)
            {
                self.smtc_stale_prev_univ = None;
            }

            is_stale_prev_timeline = self
                .smtc_stale_prev_univ
                .is_some_and(|u| u != 0 && st.timeline_updated_univ == u);
            if is_stale_prev_timeline
                || (track_meta_changed
                    && st.timeline_updated_univ == 0
                    && st.position_sec > 2.5
                    && (st.position_sec - self.smtc.position_sec).abs() < 2.0)
            {
                st.position_sec = 0.0;
                st.duration_sec = 0.0;
                st.position_is_calibrated = false;
                is_stale_prev_timeline = true;
            }
        }

        // Enrich HLS stream specs & high-res artwork automatically when playing via built-in AM service
        // (strictly gated to numeric Apple Music catalog adam IDs so NetEase/QQ IDs never hit AM catalog!)
        let allow_am_catalog_enrich =
            active_be.is_apple_music() || active_be == PlaybackBackend::ExternalSmtc;
        if let Some(ref aid) = st.adam_id {
            let is_numeric_am_id =
                !aid.is_empty() && aid.chars().all(|c| c.is_ascii_digit());
            if active_be.is_apple_music()
                && st.backend_mode == "agent"
                && is_numeric_am_id
                && (st.stream_specs.is_none() || st.artwork_url.is_none())
            {
                if self.enriched_adam_ids.len() >= 2048 {
                    self.enriched_adam_ids.clear();
                }
                if self.enriched_adam_ids.insert(aid.clone()) {
                    let aid_c = aid.clone();
                    let sf = self.settings.storefront.clone();
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        enrich_track_hls_and_meta(&aid_c, &sf).await;
                        let snap = tokio::task::spawn_blocking(unified_playback_snapshot)
                            .await
                            .unwrap_or_default();
                        let _ = tx.send(AsyncMsg::PlaybackUpdated(snap));
                        Self::post_ui_wake(hwnd);
                    });
                }
            }
        } else if allow_am_catalog_enrich && !st.title.is_empty() {
            // External SMTC session (e.g. Apple Music desktop app): enrich adam_id + Enhanced HLS specs from catalog
            // strictly gated by `lyrics::strict_catalog_match_score` (and re-verified once real `duration_sec > 5.0` arrives!)
            let mk = smtc_catalog_cache_key(&st.title, &st.artist, &st.album);
            let has_real_dur = st.duration_sec > 5.0;
            let mut need_dur_reverify = false;
            if let Some(cached) = self.smtc_catalog_cache.get(&mk) {
                if !cached.adam_id.is_empty() {
                    st.adam_id = Some(cached.adam_id.clone());
                }
                if let Some(ref art) = cached.artwork_url {
                    if st.artwork_url.as_deref().is_none_or(|u| u.starts_with("smtc://")) {
                        st.artwork_url = Some(art.clone());
                    }
                }
                if st.audio_quality.is_none() {
                    st.audio_quality = cached.audio_quality.clone();
                }
                if st.stream_specs.is_none() {
                    st.stream_specs = cached.stream_specs.clone();
                }
                if has_real_dur && !cached.validated_with_dur {
                    need_dur_reverify = true;
                }
            }
            let enrich_tag = if has_real_dur {
                format!("smtc:{mk}:dur")
            } else {
                format!("smtc:{mk}:init")
            };
            if (st.adam_id.is_none() || need_dur_reverify) && self.wake_hwnd != 0 {
                if self.enriched_adam_ids.len() >= 2048 {
                    self.enriched_adam_ids.clear();
                }
                if self.enriched_adam_ids.insert(enrich_tag) {
                    let title_q = st.title.clone();
                    let artist_q = st.artist.clone();
                    let album_q = st.album.clone();
                    let dur_q = st.duration_sec;
                    let sf = self.settings.storefront.clone();
                    let utok = self.am_user_token_opt();
                    let prefs = self.audio_prefs.clone();
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        if let Some((aid, art, badge, specs)) = lookup_smtc_track_in_catalog(
                            &title_q, &artist_q, &album_q, dur_q, &sf, utok, &prefs,
                        )
                        .await
                        {
                            let _ = tx.send(AsyncMsg::SmtcCatalogEnriched {
                                meta_key: mk,
                                adam_id: aid,
                                artwork_url: art,
                                audio_quality: badge,
                                stream_specs: specs,
                                validated_with_dur: dur_q > 5.0,
                            });
                            Self::post_ui_wake(hwnd);
                        }
                    });
                }
            }
        }

        // Check if current track changed -> reset forensic envelope (when auto-reset enabled) & fetch Synced Lyrics!
        let new_key = lyrics::make_lyrics_cache_key(
            st.adam_id.as_deref(),
            &st.title,
            &st.artist,
        );
        if !st.title.is_empty() && new_key != self.current_lyrics_key {
            if !self.current_lyrics_key.is_empty() && track_meta_changed {
                audio_viz::trigger_tempo_reset();
                if audio_viz::is_auto_reset_silence() {
                    audio_viz::trigger_inspector_reset();
                }
            }
            // Preserve currently displayed lyrics smoothly while upgrading key (`meta:` -> `id:` or `i.xxx` -> `storeAdamID`) on the same song
            let saved_same_song_lyrics = if !track_meta_changed
                && !self.smtc.title.is_empty()
                && self.current_lyrics.is_some()
            {
                self.current_lyrics.clone()
            } else {
                None
            };
            self.current_lyrics_key = new_key.clone();
            self.apply_remembered_lyrics_offset(&new_key, track_meta_changed);
            if self.latched_lyrics_clarity_track_key.is_empty() || track_meta_changed {
                self.latch_lyrics_cover_clarity_for_track(&new_key);
            } else {
                // Same song upgrading key (`meta:` -> `id:`): preserve mid-track latched clarity.
                self.latched_lyrics_clarity_track_key = new_key.clone();
            }
            self.dispatch_lyrics_fetch(
                new_key.clone(),
                st.adam_id.clone(),
                st.title.clone(),
                st.artist.clone(),
                st.album.clone(),
                st.duration_sec,
                false,
            );
            let is_local_coverless = st.artwork_url.is_none()
                && (st.backend_mode == "local"
                    || st.adam_id.as_deref().is_some_and(|id| {
                        id.starts_with("local:")
                            || id.starts_with("webdav:")
                            || id.starts_with("subsonic:")
                    }));
            if is_local_coverless && self.wake_hwnd != 0 {
                let tid = st
                    .adam_id
                    .clone()
                    .unwrap_or_else(|| format!("local:{}", smtc_meta_key(&st.title, &st.artist)));
                let cover_tag = format!("local_cover:{tid}");
                if self.enriched_adam_ids.len() >= 2048 {
                    self.enriched_adam_ids.clear();
                }
                if self.enriched_adam_ids.insert(cover_tag) {
                    let tt = st.title.clone();
                    let ar = st.artist.clone();
                    let al = st.album.clone();
                    let dur = st.duration_sec;
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        if let Some(url) = local_media::match_online_cover_for_local_track(
                            &tid, &tt, &ar, &al, dur,
                        )
                        .await
                        {
                            let _ = tx.send(AsyncMsg::PlayingLocalTrackCoverMatched {
                                track_id: tid,
                                artwork_url: url,
                            });
                            Self::post_ui_wake(hwnd);
                        }
                    });
                }
            }
            self.abort_pending_track_motion_probe();
            let allow_track_motion = active_be.supports_motion_artwork()
                || (active_be == PlaybackBackend::ExternalSmtc
                    && st
                        .adam_id
                        .as_deref()
                        .is_some_and(|a| !a.is_empty() && a.chars().all(|c| c.is_ascii_digit())));
            if self.settings.motion_artwork_enabled
                && allow_track_motion
                && self.wake_hwnd != 0
                && !self.track_motion_urls.contains_key(&new_key)
                && self.pending_motion_tracks.insert(new_key.clone())
            {
                let sf = self.settings.storefront.clone();
                let aid = st
                    .adam_id
                    .as_deref()
                    .filter(|a| !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()))
                    .map(|s| s.to_string());
                let tt = st.title.clone();
                let ar = st.artist.clone();
                let al = st.album.clone();
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                let probe_key = new_key.clone();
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
                        track_key: new_key,
                        video_url: vurl,
                    });
                    Self::post_ui_wake(hwnd);
                });
                self.track_motion_task_abort = Some((probe_key, handle.abort_handle()));
            }
            if let Some(existing) = saved_same_song_lyrics {
                if self.current_lyrics.is_none() {
                    self.attach_current_lyrics(Some(existing));
                }
            }
        } else if !self.lyrics_loading
            && !st.title.is_empty()
            && new_key == self.current_lyrics_key
            && st.duration_sec > 5.0
            && (self.lyrics_fetched_with_dur <= 1.0
                || (is_local_lyrics_cache_key(&new_key)
                    && (st.duration_sec - self.lyrics_fetched_with_dur).abs() > 2.0))
        {
            // P0-4 + Local duration update: initial fetch completed before real decoded duration
            // arrived (or local header estimate drifted > 2.0s from real decoded duration);
            // re-dispatch bypassing cache unless we already have ID-verified Apple/AMLL lyrics,
            // local syllable-synced lyrics (`.yrc`/`.ttml`), or a user manual import!
            let is_manual = !self.lyrics_manual_override_key.is_empty()
                && self.lyrics_manual_override_key == new_key;
            if should_refetch_lyrics_on_duration_update(
                &new_key,
                st.adam_id.as_deref(),
                self.lyrics_fetched_with_dur,
                st.duration_sec,
                self.current_lyrics.as_ref(),
                is_manual,
            ) {
                self.dispatch_lyrics_fetch(
                    new_key,
                    st.adam_id.clone(),
                    st.title.clone(),
                    st.artist.clone(),
                    st.album.clone(),
                    st.duration_sec,
                    true,
                );
            } else {
                self.lyrics_fetched_with_dur = st.duration_sec;
            }
        }

        // Preserve live scrub thumb position while user is actively dragging a seek bar;
        // next enforce unified 450ms async seek anti-bounce lock across ALL 5 playback backends
        // (Apple Music Native, Web AM, External SMTC, NetEase, QQ) so stale polls never snap back!
        let now = Instant::now();
        let mut handled_by_unified_seek_lock = false;
        let mut native_seek_just_settled = false;
        if !matches!(
            self.active_drag,
            Some(ActiveDrag::LyricsSeek(_) | ActiveDrag::MiniPlayerSeek(_))
        ) {
            let settled_native_epoch = if !track_meta_changed
                && active_be.uses_native_stream_player()
                && self.native_seek_wait_seq > 0
            {
                native_player::settled_seek_epoch_for(self.native_seek_wait_seq)
            } else {
                None
            };
            if let Some(settled_ep) = settled_native_epoch.filter(|&ep| {
                st.timeline_updated_univ >= ep
                    && (st.position_is_calibrated || st.status != "Playing")
            }) {
                // Native WASAPI render worker finished post-seek timestamp alignment and real
                // audible onset (or paused settle) at `settled_ep`: release both seek locks
                // immediately without ever accepting stale pre-seek snapshots!
                let _ = settled_ep;
                self.seek_antibounce_lock = None;
                self.smtc_optimistic_seek = None;
                self.native_seek_wait_seq = 0;
                self.playhead_anchor_sec = st.position_sec;
                self.playhead_anchor_inst = now;
                self.smtc_anchor_calibrated = st.position_is_calibrated && st.status == "Playing";
                if st.timeline_updated_univ != 0 {
                    self.last_smtc_timeline_univ = st.timeline_updated_univ;
                }
                native_seek_just_settled = true;
            } else if let Some((lock_target, lock_inst)) = self.seek_antibounce_lock {
                let lock_elapsed = lock_inst.elapsed();
                if !track_meta_changed
                    && lock_elapsed < std::time::Duration::from_millis(UNIFIED_SEEK_ANTIBOUNCE_MS)
                {
                    let expected = if st.status == "Playing" {
                        lock_target + lock_elapsed.as_secs_f64()
                    } else {
                        lock_target
                    };
                    let expected_clamped = if st.duration_sec > 0.0 {
                        expected.min(st.duration_sec)
                    } else {
                        expected
                    };
                    st.position_sec = expected_clamped;
                    if st.status != "Playing" {
                        self.playhead_anchor_sec = expected_clamped;
                        self.playhead_anchor_inst = now;
                    }
                    handled_by_unified_seek_lock = true;
                } else {
                    self.seek_antibounce_lock = None;
                }
            }
        }

        let pause_back_tol = if matches!(
            active_be,
            PlaybackBackend::Spotify | PlaybackBackend::ExternalSmtc
        ) {
            2.50
        } else {
            1.50
        };

        if matches!(
            self.active_drag,
            Some(ActiveDrag::LyricsSeek(_) | ActiveDrag::MiniPlayerSeek(_))
        ) {
            st.position_sec = self.smtc.position_sec;
        } else if handled_by_unified_seek_lock || native_seek_just_settled {
            // Position & monotonic anchor held cleanly by unified anti-bounce lock or snapped to settled native onset!
        } else if let Some((agent_aid, agent_status, live_pos, live_dur, resolved_ep)) = live_agent
        {
            let epoch_ready =
                !self.playback_loading || (resolved_ep > 0 && resolved_ep >= self.loading_cmd_epoch);
            if epoch_ready && agent_aid.is_some() && st.adam_id != agent_aid {
                st.adam_id = agent_aid.clone();
            }
            if epoch_ready && (agent_aid == st.adam_id || st.adam_id.is_none()) {
                if live_dur > 0.5 && st.duration_sec <= 0.5 {
                    st.duration_sec = live_dur;
                }
                if same_song && self.optimistic_pause_until.is_some() && agent_status == "Playing" {
                    // Suppress stale live-agent `Playing` during the user's optimistic pause window.
                    st.status = "Paused".to_string();
                    st.position_sec = self.playhead_anchor_sec;
                } else if same_song && agent_status != "Playing" {
                    st.status = agent_status;
                    if self.smtc.status == "Playing" {
                        let pred = self.playhead_anchor_sec
                            + self.playhead_anchor_inst.elapsed().as_secs_f64();
                        let pred_clamped = if st.duration_sec > 0.0 {
                            pred.min(st.duration_sec)
                        } else {
                            pred
                        };
                        let clamped_pos =
                            if live_pos < pred_clamped && (pred_clamped - live_pos) <= 1.50 {
                                pred_clamped
                            } else {
                                live_pos
                            };
                        st.position_sec = clamped_pos;
                        self.playhead_anchor_sec = clamped_pos;
                        self.playhead_anchor_inst = now;
                    } else if st.status == "Paused" {
                        let back_drop = self.playhead_anchor_sec - live_pos;
                        if self.optimistic_pause_until.is_some()
                            && back_drop > 0.35
                            && back_drop <= 1.50
                        {
                            // Reject sudden post-pause backward lag while still allowing exact
                            // <= 0.35s hardware settlement so pause/resume never drifts.
                            st.position_sec = self.playhead_anchor_sec;
                        } else {
                            self.optimistic_pause_until = None;
                            st.position_sec = live_pos;
                            self.playhead_anchor_sec = live_pos;
                            self.playhead_anchor_inst = now;
                        }
                    } else if (live_pos - self.playhead_anchor_sec).abs() <= 1.50 {
                        st.position_sec = self.playhead_anchor_sec;
                    } else {
                        self.optimistic_pause_until = None;
                        st.position_sec = live_pos;
                        self.playhead_anchor_sec = live_pos;
                        self.playhead_anchor_inst = now;
                    }
                } else {
                    st.position_sec = live_pos;
                    st.status = agent_status;
                    self.playhead_anchor_sec = live_pos;
                    self.playhead_anchor_inst = now;
                }
            } else {
                self.playhead_anchor_sec = st.position_sec;
                self.playhead_anchor_inst = now;
            }
        } else {
            // External SMTC (`#6` P1-3 & P1-4 + `#7` Section 1):
            // 1) Suppress pre-seek SMTC snapback during `smtc_optimistic_seek` (up to 2.5s until `timeline_updated_univ` updates near target)
            // 2) Leave `(playhead_anchor_sec, playhead_anchor_inst)` untouched when `timeline_updated_univ == last_smtc_timeline_univ` (zero 420ms sawtooth!)
            let mut handled_by_seek_guard = false;
            if let Some((seek_target, seek_inst)) = self.smtc_optimistic_seek {
                let seek_elapsed = seek_inst.elapsed().as_secs_f64();
                if seek_elapsed < 2.5 {
                    let expected = if st.status == "Playing" {
                        seek_target + seek_elapsed
                    } else {
                        seek_target
                    };
                    let expected_clamped = if st.duration_sec > 0.0 {
                        expected.min(st.duration_sec)
                    } else {
                        expected
                    };
                    let univ_updated = !is_stale_prev_timeline
                        && st.timeline_updated_univ != 0
                        && st.timeline_updated_univ != self.smtc_seek_pre_univ;
                    let tol = if st.position_is_calibrated { 0.55 } else { 1.15 };
                    let accept_native_calibrated =
                        active_be.uses_native_stream_player() && st.position_is_calibrated && univ_updated;
                    if accept_native_calibrated
                        || (univ_updated && (st.position_sec - expected_clamped).abs() <= tol)
                    {
                        self.smtc_optimistic_seek = None;
                        if st.position_is_calibrated {
                            self.playhead_anchor_sec = st.position_sec;
                            self.playhead_anchor_inst = now;
                            self.smtc_anchor_calibrated = st.status == "Playing";
                        } else {
                            st.position_sec = expected_clamped;
                            self.playhead_anchor_sec = expected_clamped;
                            self.playhead_anchor_inst = now;
                        }
                        if st.timeline_updated_univ != 0 {
                            self.last_smtc_timeline_univ = st.timeline_updated_univ;
                        }
                        handled_by_seek_guard = true;
                    } else {
                        st.position_sec = expected_clamped;
                        if st.status != "Playing" {
                            self.playhead_anchor_sec = expected_clamped;
                            self.playhead_anchor_inst = now;
                        }
                        handled_by_seek_guard = true;
                    }
                } else {
                    self.smtc_optimistic_seek = None;
                }
            }

            if !handled_by_seek_guard {
                if is_stale_prev_timeline {
                    st.position_sec = 0.0;
                    self.playhead_anchor_sec = 0.0;
                    self.playhead_anchor_inst = now;
                } else if suppress_stale_playing_on_pause {
                    st.status = "Paused".to_string();
                    st.position_sec = self.playhead_anchor_sec;
                } else if same_song && st.status == "Playing" && self.smtc.status == "Playing" {
                    if st.position_sec <= 0.02
                        && !st.position_is_calibrated
                        && (self.playback_loading
                            || (!self.smtc_anchor_calibrated && self.playhead_anchor_sec <= 0.02))
                    {
                        // Startup buffering snapshot at `0.0s` before calibrated audio onset:
                        // hold playhead & anchor cleanly at `0.0` without wall-clock extrapolation.
                        st.position_sec = 0.0;
                        self.playhead_anchor_sec = 0.0;
                        self.playhead_anchor_inst = now;
                        self.smtc_anchor_calibrated = false;
                    } else {
                        let pred =
                            self.playhead_anchor_sec + self.playhead_anchor_inst.elapsed().as_secs_f64();
                        let pred_clamped = if st.duration_sec > 0.0 {
                            pred.min(st.duration_sec)
                        } else {
                            pred
                        };
                        let stale_older_univ = st.timeline_updated_univ != 0
                            && self.last_smtc_timeline_univ != 0
                            && st.timeline_updated_univ < self.last_smtc_timeline_univ;
                        let needs_calibration =
                            st.position_is_calibrated && !self.smtc_anchor_calibrated;
                        if stale_older_univ
                            || (!needs_calibration
                                && st.timeline_updated_univ != 0
                                && st.timeline_updated_univ == self.last_smtc_timeline_univ)
                        {
                            // Identical or strictly older timeline epoch -> leave monotonic anchor untouched
                            // (while allowing uncalibrated -> calibrated promotion so playback never stalls at 0:00!).
                            st.position_sec = pred_clamped;
                        } else {
                            let err = st.position_sec - pred;
                            if st.position_is_calibrated {
                                let post_resume_active =
                                    self.post_resume_sync_until.is_some_and(|u| now < u);
                                if !self.smtc_anchor_calibrated || post_resume_active {
                                    self.playhead_anchor_sec = st.position_sec;
                                    self.playhead_anchor_inst = now;
                                    self.smtc_anchor_calibrated = true;
                                    self.post_resume_sync_until = None;
                                } else if err.abs() <= 0.012 {
                                    st.position_sec = pred_clamped;
                                } else if (active_be == PlaybackBackend::Bilibili
                                    && err.abs() > 0.04)
                                    || (active_be.uses_native_stream_player()
                                        && crate::native_player::live_audio_clock().active)
                                {
                                    // Video and live native-player audio clocks lock directly to
                                    // audio (matching `render_loop.rs`); non-live/external backends
                                    // ease small errors away.
                                    self.playhead_anchor_sec = st.position_sec;
                                    self.playhead_anchor_inst = now;
                                } else if err.abs() <= 0.65 {
                                    let nudged = (pred + err * 0.45)
                                        .clamp(pred - 0.12, pred + 0.12)
                                        .max(0.0);
                                    st.position_sec = nudged;
                                    self.playhead_anchor_sec = nudged;
                                    self.playhead_anchor_inst = now;
                                } else {
                                    self.playhead_anchor_sec = st.position_sec;
                                    self.playhead_anchor_inst = now;
                                }
                            } else if self.smtc_anchor_calibrated && err.abs() <= 1.50 {
                                st.position_sec = pred_clamped;
                            } else if err.abs() <= 0.50 {
                                st.position_sec = pred_clamped;
                            } else if err.abs() <= 1.35 {
                                let nudged = (pred + err * 0.25).max(0.0);
                                st.position_sec = nudged;
                                self.playhead_anchor_sec = nudged;
                                self.playhead_anchor_inst = now;
                            } else {
                                self.playhead_anchor_sec = st.position_sec;
                                self.playhead_anchor_inst = now;
                                self.smtc_anchor_calibrated = false;
                            }
                            if st.timeline_updated_univ != 0 {
                                self.last_smtc_timeline_univ = st.timeline_updated_univ;
                            }
                        }
                    }
                } else if same_song && self.smtc.status == "Playing" && st.status != "Playing" {
                    let pred =
                        self.playhead_anchor_sec + self.playhead_anchor_inst.elapsed().as_secs_f64();
                    let pred_clamped = if st.duration_sec > 0.0 {
                        pred.min(st.duration_sec)
                    } else {
                        pred
                    };
                    if st.position_sec < pred_clamped
                        && (pred_clamped - st.position_sec) <= pause_back_tol
                    {
                        st.position_sec = pred_clamped;
                    }
                    self.playhead_anchor_sec = st.position_sec;
                    self.playhead_anchor_inst = now;
                    self.smtc_anchor_calibrated = false;
                    if st.timeline_updated_univ != 0 {
                        self.last_smtc_timeline_univ = st.timeline_updated_univ;
                    }
                } else if same_song && self.smtc.status != "Playing" && st.status == "Playing" {
                    if !st.position_is_calibrated
                        && (st.position_sec - self.playhead_anchor_sec).abs() <= 1.15
                    {
                        st.position_sec = self.playhead_anchor_sec;
                        self.smtc_anchor_calibrated = false;
                        self.post_resume_sync_until =
                            Some(now + std::time::Duration::from_millis(2500));
                    } else if st.position_is_calibrated {
                        self.playhead_anchor_sec = st.position_sec;
                        self.smtc_anchor_calibrated = true;
                        self.post_resume_sync_until = None;
                    } else {
                        self.playhead_anchor_sec = st.position_sec;
                        self.smtc_anchor_calibrated = false;
                        self.post_resume_sync_until =
                            Some(now + std::time::Duration::from_millis(2500));
                    }
                    self.playhead_anchor_inst = now;
                    if st.timeline_updated_univ != 0 {
                        self.last_smtc_timeline_univ = st.timeline_updated_univ;
                    }
                } else if same_song && st.status != "Playing" && self.smtc.status != "Playing" {
                    let stale_older_univ = st.timeline_updated_univ != 0
                        && self.last_smtc_timeline_univ != 0
                        && st.timeline_updated_univ < self.last_smtc_timeline_univ;
                    let same_pre_pause_univ = self.optimistic_pause_until.is_some()
                        && st.timeline_updated_univ != 0
                        && st.timeline_updated_univ == self.last_smtc_timeline_univ;
                    if stale_older_univ || same_pre_pause_univ {
                        // Ignore strictly older or pre-Stop() same-epoch paused snapshots so
                        // clicking Pause never rewinds to a stale anchor.
                        st.position_sec = self.playhead_anchor_sec;
                    } else if is_managed_backend
                        && st.status == "Paused"
                        && st.position_is_calibrated
                    {
                        // Managed backends (`native_player`, `spotify_player`, `web_am_player`) publish
                        // authoritative calibrated paused timestamps once hardware Stop() settles —
                        // accept directly so pause/resume never drifts, while never allowing a Paused
                        // snapshot to arm `smtc_anchor_calibrated = true` for future `Playing`
                        // wall-clock extrapolation.
                        let incoming_playing = st.status == "Playing";
                        self.optimistic_pause_until = None;
                        self.playhead_anchor_sec = st.position_sec;
                        self.playhead_anchor_inst = now;
                        self.smtc_anchor_calibrated = st.position_is_calibrated && incoming_playing;
                        if st.timeline_updated_univ != 0 {
                            self.last_smtc_timeline_univ = st.timeline_updated_univ;
                        }
                    } else {
                        let delta = st.position_sec - self.playhead_anchor_sec;
                        let same_smtc_univ = self.last_smtc_timeline_univ != 0
                            && st.timeline_updated_univ == self.last_smtc_timeline_univ;
                        let small_backward_during_pause_confirm =
                            self.optimistic_pause_until.is_some()
                                && delta <= 0.0
                                && (-delta) <= pause_back_tol;
                        if same_smtc_univ
                            || delta.abs() <= 1.50
                            || small_backward_during_pause_confirm
                        {
                            st.position_sec = self.playhead_anchor_sec;
                        } else {
                            let incoming_playing = st.status == "Playing";
                            self.optimistic_pause_until = None;
                            self.playhead_anchor_sec = st.position_sec;
                            self.playhead_anchor_inst = now;
                            self.smtc_anchor_calibrated =
                                st.position_is_calibrated && incoming_playing;
                        }
                        if st.timeline_updated_univ != 0 && !same_smtc_univ {
                            self.last_smtc_timeline_univ = st.timeline_updated_univ;
                        }
                    }
                } else {
                    let incoming_playing = st.status == "Playing";
                    self.playhead_anchor_sec = st.position_sec;
                    self.playhead_anchor_inst = now;
                    self.smtc_anchor_calibrated = st.position_is_calibrated && incoming_playing;
                    self.reset_playhead_startup_floor(st.position_sec <= 1.5);
                    if st.position_sec > 0.0 && st.position_sec <= 1.5 {
                        self.playhead_startup_floor_sec = st.position_sec;
                    }
                    if st.timeline_updated_univ != 0 {
                        self.last_smtc_timeline_univ = st.timeline_updated_univ;
                    }
                }
            }
            if !handled_by_seek_guard
                && !handled_by_unified_seek_lock
                && self.smtc_optimistic_seek.is_none()
                && st.status == "Playing"
            {
                if active_be.uses_native_stream_player() && st.position_is_calibrated {
                    self.playhead_startup_floor_sec = 0.0;
                } else {
                    let floored = self.apply_playhead_startup_monotonic_floor(st.position_sec, true);
                    if floored > st.position_sec {
                        st.position_sec = floored;
                        self.playhead_anchor_sec = floored;
                        self.playhead_anchor_inst = now;
                    }
                }
            }
        }

        if (matches!(
            self.active_drag,
            Some(
                ActiveDrag::LyricsVolume(_)
                    | ActiveDrag::PopoverVolume(_)
                    | ActiveDrag::VerticalVolume(_)
            )
        ) || is_volume_drag_guarded(self.wake_hwnd))
            && self.smtc.volume.is_some()
        {
            st.volume = self.smtc.volume;
        } else if st.volume.is_none() {
            st.volume = Some(self.settings.playback_volume.clamp(0.0, 1.0));
        }

        // Only invalidate cached queue / lyrics queue on real track, status, or backend transitions
        // (avoids deep-cloning 10k+ local queues every 360ms steady-state poll tick!).
        let queue_same_song = (self.smtc.title.is_empty() && st.title.is_empty())
            || (same_song
                && (self.smtc.adam_id.is_none()
                    || st.adam_id.is_none()
                    || self.smtc.adam_id == st.adam_id));
        let status_changed = self.smtc.status != st.status;
        if same_song && (self.smtc.status == "Playing") != (st.status == "Playing") {
            self.lyrics_view.reset_on_pause_resume();
        }
        let queue_bumped =
            !queue_same_song || status_changed || self.last_queue_backend != Some(active_be);
        if queue_bumped {
            self.lyrics_queue_version = self.lyrics_queue_version.wrapping_add(1);
            self.last_queue_backend = Some(active_be);
        }

        let prev_plugin_snap =
            if crate::plugins::bridge::has_extension_hooks() && self.wake_hwnd != 0 {
                let prev_track = (!self.smtc.title.trim().is_empty()).then(|| {
                    crate::plugins::js_host::PluginTrack {
                        id: self.smtc.adam_id.clone().unwrap_or_default(),
                        title: self.smtc.title.clone(),
                        artist: self.smtc.artist.clone(),
                        album: self.smtc.album.clone(),
                        duration_ms: (self.smtc.duration_sec.max(0.0) * 1000.0).round() as u64,
                        artwork_url: self.smtc.artwork_url.clone(),
                        qualities: Vec::new(),
                        source_platform: Some(active_be.mode_tag().to_string()),
                        opaque_json: None,
                    }
                });
                let prev_played_sec = self
                    .active_play_session
                    .as_ref()
                    .map(|s| s.accumulated_sec)
                    .unwrap_or(0.0);
                Some((
                    prev_track,
                    self.smtc.status == "Playing",
                    self.smtc.position_sec,
                    self.smtc.duration_sec,
                    prev_played_sec,
                ))
            } else {
                None
            };

        self.smtc = st;
        if self.bili_video_stage.open
            && self.is_playing_bilibili_track()
            && !(self.bili_video_stage.awaiting_startup_video_ready && self.wake_hwnd != 0)
        {
            self.sync_bili_video_stage_track_and_clock(false);
        }
        if self.smtc.status == "Playing" && !self.playback_loading {
            if self.smtc.position_sec > 1.0 {
                self.consecutive_play_failures = 0;
            }
            if self.optimistic_pause_until.is_none() {
                // Playback was resumed, maybe outside this app.
                self.paused_by_user = false;
            }
            if let Some(at) = self.resume_seek_sec.take() {
                self.control_player("seek", Some(at));
            }
        }
        self.update_active_play_session(active_be);

        if let Some((prev_track, prev_playing, prev_pos, prev_dur, prev_played)) = prev_plugin_snap
        {
            let cur_track = (!self.smtc.title.trim().is_empty()).then(|| {
                crate::plugins::js_host::PluginTrack {
                    id: self.smtc.adam_id.clone().unwrap_or_default(),
                    title: self.smtc.title.clone(),
                    artist: self.smtc.artist.clone(),
                    album: self.smtc.album.clone(),
                    duration_ms: (self.smtc.duration_sec.max(0.0) * 1000.0).round() as u64,
                    artwork_url: self.smtc.artwork_url.clone(),
                    qualities: Vec::new(),
                    source_platform: Some(active_be.mode_tag().to_string()),
                    opaque_json: None,
                }
            });
            let backend_tag = get_active_playing_backend_id().to_string();
            let track_changed_or_cleared = !same_song
                && (prev_track.is_some() || cur_track.is_some());
            crate::plugins::bridge::notify_playback_transition(
                prev_track,
                prev_playing,
                prev_pos,
                prev_dur,
                prev_played,
                cur_track,
                self.smtc.status == "Playing",
                self.smtc.position_sec,
                !track_changed_or_cleared,
                &backend_tag,
            );
            if queue_bumped {
                let q = self.active_queue_tracks_cached();
                let cur_idx = self.smtc.adam_id.as_deref().and_then(|aid| {
                    q.iter().position(|t| t.effective_adam_id_str() == aid)
                });
                crate::plugins::bridge::emit_queue_changed_if_enabled(q.len(), cur_idx);
            }
        }
        if self.smtc.title != self.last_tray_tooltip_title {
            self.last_tray_tooltip_title = self.smtc.title.clone();
            Self::post_win_msg(self.wake_hwnd, WM_APP_TRAY_UPDATE_TOOLTIP);
        }
        self.update_viz_subscription();
        self.sync_smtc_publisher(false);
        if self.netease_personal_fm_active {
            self.maybe_refill_netease_personal_fm();
        }
    }
}

#[cfg(test)]
mod lyrics_duration_refetch_tests {
    use super::*;

    #[test]
    fn local_line_only_allows_duration_refetch_while_local_syllable_and_manual_skip() {
        let local_lrc = lyrics::parse_lrc_lyrics("[00:01.00]Line only\n", None, "本地 LRC 歌词")
            .expect("local lrc");
        let local_yrc = lyrics::parse_yrc_lyrics(
            "[1000,1500](1000,700,0)逐(1700,800,0)字\n",
            None,
        )
        .map(|mut p| {
            p.source_name = "本地 YRC 逐字歌词".to_string();
            p
        })
        .expect("local yrc");

        // 1. Local line-only fetched before duration arrived (`0.0 -> 269.4`) MUST refetch!
        assert!(should_refetch_lyrics_on_duration_update(
            "id:local:abc",
            Some("local:abc"),
            0.0,
            269.4,
            Some(&local_lrc),
            false,
        ));

        // 2. Local line-only whose header duration drifted > 2.0s from decoded duration MUST refetch!
        assert!(should_refetch_lyrics_on_duration_update(
            "id:local:abc",
            Some("local:abc"),
            210.0,
            269.4,
            Some(&local_lrc),
            false,
        ));

        // 3. Small duration jitter (<= 2.0s) does NOT cause spurious refetch
        assert!(!should_refetch_lyrics_on_duration_update(
            "id:local:abc",
            Some("local:abc"),
            269.0,
            269.4,
            Some(&local_lrc),
            false,
        ));

        // 4. Local syllable-synced `.yrc`/`.ttml` skips duration refetch
        assert!(!should_refetch_lyrics_on_duration_update(
            "id:local:abc",
            Some("local:abc"),
            0.0,
            269.4,
            Some(&local_yrc),
            false,
        ));

        // 5. Explicit user manual import skips duration refetch
        assert!(!should_refetch_lyrics_on_duration_update(
            "id:local:abc",
            Some("local:abc"),
            0.0,
            269.4,
            Some(&local_lrc),
            true,
        ));
    }
}
